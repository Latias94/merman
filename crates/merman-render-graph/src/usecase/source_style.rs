use merman_model::css_color;
use merman_render_core::{
    Error, Result, layout_work::OperationLayoutWorkControl, mermaid_style::ParsedStyleDeclaration,
    resources::PreparedTextRetainedReservation,
};
use std::{mem::size_of, sync::Arc};

pub(super) struct PreparedSourceStyle {
    pub(super) css: String,
    pub(super) retained: Option<Arc<PreparedTextRetainedReservation>>,
}

impl PreparedSourceStyle {
    pub(super) fn unmetered(css: String) -> Self {
        Self {
            css,
            retained: None,
        }
    }

    fn with_capacity(
        bytes: usize,
        metered: bool,
        work: &OperationLayoutWorkControl,
    ) -> Result<Self> {
        let retained = if metered && bytes > 0 {
            let owner = size_of::<PreparedTextRetainedReservation>() + 2 * size_of::<usize>();
            Some(work.reserve_prepared_text_retained_bytes(work.checked_add(bytes, owner)?)?)
        } else {
            None
        };
        let mut css = String::new();
        check_style_allocation(css.try_reserve_exact(bytes), work)?;
        Ok(Self {
            css,
            retained: retained.map(Arc::new),
        })
    }

    #[cfg(feature = "layout-dagre")]
    pub(super) fn copy(
        css: &str,
        metered: bool,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        if metered {
            work.charge_adapter(css.len().div_ceil(64))?;
        }
        let mut copy = Self::with_capacity(css.len(), metered, work)?;
        copy.css.push_str(css);
        work.checkpoint()?;
        Ok(copy)
    }
}

const SHAPE_PROPERTIES: [(&str, &str, bool); 19] = [
    ("fill", "black", true),
    ("stroke", "none", true),
    ("fill-opacity", "1", true),
    ("stroke-opacity", "1", true),
    ("stroke-width", "1", true),
    ("stroke-dasharray", "none", true),
    ("stroke-dashoffset", "0", true),
    ("stroke-linecap", "butt", true),
    ("stroke-linejoin", "miter", true),
    ("stroke-miterlimit", "4", true),
    ("fill-rule", "nonzero", true),
    ("opacity", "1", false),
    ("display", "inline", false),
    ("visibility", "visible", true),
    ("filter", "none", false),
    ("mask", "none", false),
    ("clip-path", "none", false),
    ("transform", "none", false),
    ("mix-blend-mode", "normal", false),
];
const IMPORTANCE_SUFFIX: &str = " !important;";
const DEFAULT_STROKE_WIDTH: f64 = 1.0;

type CascadeOrder = (bool, usize);

#[derive(Clone, Copy)]
struct ShapeDeclaration<'a> {
    property: &'a str,
    value: &'a str,
    order: CascadeOrder,
}

impl ShapeDeclaration<'_> {
    fn append(self, css: &mut String) {
        css.push_str(self.property);
        css.push(':');
        css.push_str(self.value);
        css.push_str(IMPORTANCE_SUFFIX);
    }

    fn len(self) -> usize {
        self.property.len() + 1 + self.value.len() + IMPORTANCE_SUFFIX.len()
    }
}

#[derive(Clone, Copy)]
enum ShapeReset {
    Initial,
    Inherit,
    Unset,
}

impl ShapeReset {
    fn parse(keyword: Option<&str>) -> Option<Self> {
        match keyword {
            Some("initial") => Some(Self::Initial),
            Some("inherit") => Some(Self::Inherit),
            Some("unset") => Some(Self::Unset),
            _ => None,
        }
    }

    fn value(self, initial: &'static str, inherited: bool) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Unset if inherited => "inherit",
            Self::Initial | Self::Unset => initial,
        }
    }
}

#[derive(Default)]
pub(super) struct OrderedShapeStyle<'a> {
    known: [Option<ShapeDeclaration<'a>>; SHAPE_PROPERTIES.len()],
    passthrough: Vec<ShapeDeclaration<'a>>,
    passthrough_reservation: Option<PreparedTextRetainedReservation>,
    reset: Option<(CascadeOrder, ShapeReset)>,
    stroke_width: Option<(CascadeOrder, f64)>,
    ordinal: usize,
}

impl<'a> OrderedShapeStyle<'a> {
    pub(super) fn push(
        &mut self,
        declaration: &ParsedStyleDeclaration<'a>,
        work: &OperationLayoutWorkControl,
    ) -> Result<()> {
        // Measurement charges each source declaration before parsing and reaching this counter.
        let order = (declaration.important(), self.ordinal);
        self.ordinal += 1;

        if self.stroke_width.is_none_or(|(prior, _)| prior < order)
            && let Some(width) = stroke_width_candidate(declaration)
        {
            self.stroke_width = Some((order, width));
        }
        if declaration.property() == "all"
            && let Some(reset) = ShapeReset::parse(declaration.analysis().single_ident())
        {
            if self.reset.is_none_or(|(prior, _)| prior < order) {
                self.reset = Some((order, reset));
            }
            return Ok(());
        }

        let entry = ShapeDeclaration {
            property: declaration.property_css(),
            value: declaration.value(),
            order,
        };
        if let Some(index) = SHAPE_PROPERTIES.iter().position(|&(property, initial, _)| {
            property == declaration.property() && can_coalesce(declaration, initial)
        }) {
            let winner = &mut self.known[index];
            if winner.is_none_or(|prior| prior.order < order) {
                *winner = Some(entry);
            }
        } else {
            self.reserve_passthrough(work)?;
            self.passthrough.push(entry);
        }
        Ok(())
    }

    fn reserve_passthrough(&mut self, work: &OperationLayoutWorkControl) -> Result<()> {
        let capacity = self.passthrough.capacity();
        if self.passthrough.len() < capacity {
            return Ok(());
        }
        let next_capacity = work.checked_mul(capacity.max(1), 2)?;
        let bytes = work.checked_mul(next_capacity, size_of::<ShapeDeclaration<'_>>())?;
        let reservation = work.reserve_prepared_text_retained_bytes(bytes)?;
        check_style_allocation(
            self.passthrough.try_reserve_exact(next_capacity - capacity),
            work,
        )?;
        self.passthrough_reservation = Some(reservation);
        Ok(())
    }

    pub(super) fn stroke_width(&self) -> f64 {
        self.stroke_width_or(DEFAULT_STROKE_WIDTH)
    }

    pub(super) fn stroke_width_or(&self, default: f64) -> f64 {
        self.stroke_width.map_or(default, |(_, width)| width)
    }

    pub(super) fn finish(
        mut self,
        work: &OperationLayoutWorkControl,
    ) -> Result<PreparedSourceStyle> {
        if let Some((order, reset)) = self.reset {
            for (winner, (property, initial, inherited)) in
                self.known.iter_mut().zip(SHAPE_PROPERTIES)
            {
                if winner.is_none_or(|prior| prior.order < order) {
                    *winner = Some(ShapeDeclaration {
                        property,
                        value: reset.value(initial, inherited),
                        order,
                    });
                }
            }
        }
        let bytes = self
            .known
            .iter()
            .flatten()
            .chain(&self.passthrough)
            .try_fold(0, |bytes, declaration| {
                work.checked_add(bytes, declaration.len())
            })?;
        let mut style = PreparedSourceStyle::with_capacity(bytes, true, work)?;

        // SVG promotes every declaration to important. Keep the original cascade order after
        // that promotion, including the positions of shorthands and other opaque declarations.
        self.known
            .sort_by_key(|entry| entry.map(|entry| entry.order));
        let mut known = self.known.into_iter().flatten().peekable();
        for important in [false, true] {
            for entry in self
                .passthrough
                .iter()
                .filter(|entry| entry.order.0 == important)
            {
                work.checkpoint()?;
                while let Some(winner) = known.next_if(|winner| winner.order < entry.order) {
                    winner.append(&mut style.css);
                }
                entry.append(&mut style.css);
            }
        }
        for winner in known {
            winner.append(&mut style.css);
        }
        work.checkpoint()?;
        debug_assert_eq!(style.css.len(), bytes);
        Ok(style)
    }
}

// Leave unknown grammar, dynamic values and fallbacks in their original order. A recognized
// replacement can discard earlier declarations only when both values are known to be valid.
fn can_coalesce(declaration: &ParsedStyleDeclaration<'_>, initial: &str) -> bool {
    let analysis = declaration.analysis();
    let keyword = analysis.single_ident();
    let value = declaration.value();
    if ShapeReset::parse(keyword).is_some() || keyword == Some(initial) || value == initial {
        return true;
    }
    match declaration.property() {
        "fill" | "stroke" => {
            matches!(keyword, Some("none" | "currentcolor"))
                || ((value.starts_with('#') || keyword.is_some())
                    && css_color::parse(value).is_some())
        }
        "stroke-width" | "stroke-dasharray" | "stroke-dashoffset" => {
            analysis.absolute_length_or_number_px().is_some()
        }
        "opacity" | "fill-opacity" | "stroke-opacity" => {
            analysis.is_single_component() && value.parse::<f64>().is_ok_and(f64::is_finite)
        }
        "stroke-miterlimit" => {
            analysis.is_single_component()
                && value
                    .parse::<f64>()
                    .is_ok_and(|value| value.is_finite() && value >= 1.0)
        }
        "stroke-linecap" => matches!(keyword, Some("round" | "square")),
        "stroke-linejoin" => matches!(keyword, Some("round" | "bevel")),
        "fill-rule" => keyword == Some("evenodd"),
        "display" => matches!(keyword, Some("none" | "block")),
        "visibility" => matches!(keyword, Some("hidden" | "collapse")),
        _ => false,
    }
}

fn stroke_width_candidate(declaration: &ParsedStyleDeclaration<'_>) -> Option<f64> {
    let property = declaration.property();
    if !matches!(property, "stroke-width" | "all") {
        return None;
    }
    let analysis = declaration.analysis();
    let keyword = analysis.single_ident();
    if ShapeReset::parse(keyword).is_some()
        || matches!(keyword, Some("revert" | "revert-layer"))
        || analysis.has_dynamic_reference_function()
    {
        return Some(DEFAULT_STROKE_WIDTH);
    }
    if property == "all" {
        return None;
    }
    analysis.absolute_length_or_number_px().or_else(|| {
        // Host-relative lengths are preserved for paint. Use the standard inset until their
        // computed value is available, and let invalid declarations leave the prior winner intact.
        (keyword.is_none() && matches!(declaration.html_box_length_px(), Ok(None)))
            .then_some(DEFAULT_STROKE_WIDTH)
    })
}

pub(super) fn check_style_allocation<E>(
    allocation: std::result::Result<(), E>,
    work: &OperationLayoutWorkControl,
) -> Result<()> {
    if allocation.is_err() {
        work.checkpoint()?;
        return Err(Error::LayoutAllocationFailed { backend: "usecase" });
    }
    Ok(())
}

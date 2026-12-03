//! Root viewport planning and document emission shared by built-in SVG families.

use crate::number_format::canonical_number as fmt;
use crate::resources::OperationWorkMeter;
use crate::svg_css::SvgId;
use crate::svg_output::{BoundedSvgOutput, SVG_TYPOGRAPHY_DEFAULTS, SvgOutput};
use crate::xml::escape_attr_into;
use crate::{Error, Result};
use merman_model::family::DiagramFamilyId;
use std::borrow::Cow;
use std::fmt::Write as _;
use std::ops::Range;

const DEFERRED_ROOT_ATTRIBUTE_VALUE: &str = "";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiagramBounds {
    pub min_x: f64,
    pub min_y: f64,
    pub width: f64,
    pub height: f64,
}

impl DiagramBounds {
    pub fn from_view_box(min_x: f64, min_y: f64, width: f64, height: f64) -> Self {
        Self {
            min_x,
            min_y,
            width,
            height,
        }
    }

    pub fn from_extents(min_x: f64, min_y: f64, max_x: f64, max_y: f64, padding: f64) -> Self {
        let padding = if padding.is_finite() {
            padding.max(0.0)
        } else {
            padding
        };
        Self::from_view_box(
            min_x - padding,
            min_y - padding,
            max_x - min_x + 2.0 * padding,
            max_y - min_y + 2.0 * padding,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewBox {
    pub min_x: f64,
    pub min_y: f64,
    pub width: f64,
    pub height: f64,
}

impl ViewBox {
    pub fn new(min_x: f64, min_y: f64, width: f64, height: f64) -> Self {
        Self {
            min_x,
            min_y,
            width,
            height,
        }
    }

    fn from_bounds(bounds: DiagramBounds, padding: f64) -> Result<Self> {
        let min_x = checked_svg_coordinate(bounds.min_x - padding, "viewBox min-x")?;
        let min_y = checked_svg_coordinate(bounds.min_y - padding, "viewBox min-y")?;
        let width = checked_viewport_dimension(bounds.width, "viewBox width")? + 2.0 * padding;
        let height = checked_viewport_dimension(bounds.height, "viewBox height")? + 2.0 * padding;
        checked_svg_coordinate(min_x + width, "viewBox max-x")?;
        checked_svg_coordinate(min_y + height, "viewBox max-y")?;
        Ok(Self::new(min_x, min_y, width, height))
    }

    pub fn attr(self) -> String {
        format!(
            "{} {} {} {}",
            fmt(self.min_x),
            fmt(self.min_y),
            fmt(self.width),
            fmt(self.height)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RootMaxWidth {
    ViewBox,
    SvgNumber(f64),
    CssSixSignificant(f64),
    Precision { value: f64, significant_digits: u8 },
}

impl RootMaxWidth {
    fn format(self, view_box: Option<ViewBox>, extra_width: f64) -> Result<String> {
        let value = match self {
            Self::ViewBox => {
                view_box
                    .ok_or_else(|| Error::InvalidModel {
                        message: "root max-width requested without a viewBox".to_string(),
                    })?
                    .width
            }
            Self::SvgNumber(value)
            | Self::CssSixSignificant(value)
            | Self::Precision { value, .. } => {
                checked_viewport_dimension(value, "root max-width")? + extra_width
            }
        };
        let value = checked_viewport_dimension(value, "root max-width")?;
        Ok(match self {
            Self::ViewBox | Self::SvgNumber(_) => fmt_string(value),
            Self::CssSixSignificant(_) => format_css_max_width(value),
            Self::Precision {
                significant_digits, ..
            } => format_precision_fixed(value, significant_digits),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum RootSizing {
    Responsive,
    Mermaid { use_max_width: bool },
    MermaidOrIntrinsic { use_max_width: bool },
    MermaidWithResponsiveHeight { use_max_width: bool, height: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RootViewportSpec {
    view_box: Option<DiagramBounds>,
    max_width: RootMaxWidth,
    sizing: RootSizing,
    fixed_size: Option<(f64, f64)>,
}

impl RootViewportSpec {
    pub fn responsive(bounds: DiagramBounds) -> Self {
        Self {
            view_box: Some(bounds),
            max_width: RootMaxWidth::ViewBox,
            sizing: RootSizing::Responsive,
            fixed_size: None,
        }
    }

    pub fn responsive_without_view_box(max_width: f64) -> Self {
        Self {
            view_box: None,
            max_width: RootMaxWidth::SvgNumber(max_width),
            sizing: RootSizing::Responsive,
            fixed_size: None,
        }
    }

    pub fn mermaid(bounds: DiagramBounds, use_max_width: bool) -> Self {
        Self {
            sizing: RootSizing::Mermaid { use_max_width },
            ..Self::responsive(bounds)
        }
    }

    pub fn mermaid_or_intrinsic(bounds: DiagramBounds, use_max_width: bool) -> Self {
        Self {
            sizing: RootSizing::MermaidOrIntrinsic { use_max_width },
            ..Self::responsive(bounds)
        }
    }

    pub fn with_max_width(mut self, max_width: RootMaxWidth) -> Self {
        self.max_width = max_width;
        self
    }

    pub fn with_mermaid_responsive_height(mut self, use_max_width: bool, height: f64) -> Self {
        self.sizing = RootSizing::MermaidWithResponsiveHeight {
            use_max_width,
            height,
        };
        self
    }

    pub fn with_fixed_size(mut self, width: f64, height: f64) -> Self {
        self.fixed_size = Some((width, height));
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootStylePlacement {
    Viewport,
    AfterRoleDescription,
    Tail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootResponsiveHeightPlacement {
    BeforeExtraAttrs,
    AfterExtraAttrs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootDomProfile {
    pub style_viewbox_order: SvgRootStyleViewBoxOrder,
    pub fixed_height_placement: SvgRootFixedHeightPlacement,
    pub aria_attr_order: SvgRootAriaAttrOrder,
    pub responsive_style_placement: RootStylePlacement,
    pub fixed_style_placement: RootStylePlacement,
    pub responsive_height_placement: RootResponsiveHeightPlacement,
    pub trailing_newline: bool,
}

impl Default for RootDomProfile {
    fn default() -> Self {
        Self {
            style_viewbox_order: SvgRootStyleViewBoxOrder::StyleThenViewBox,
            fixed_height_placement: SvgRootFixedHeightPlacement::BeforeXmlns,
            aria_attr_order: SvgRootAriaAttrOrder::DescribedbyThenLabelledby,
            responsive_style_placement: RootStylePlacement::Viewport,
            fixed_style_placement: RootStylePlacement::Viewport,
            responsive_height_placement: RootResponsiveHeightPlacement::BeforeExtraAttrs,
            trailing_newline: true,
        }
    }
}

#[derive(Clone, Copy)]
pub enum RootDiagramId<'a> {
    Projected(SvgId<'a>),
    Raw(&'a str),
}

impl<'a> RootDiagramId<'a> {
    fn as_str(self) -> &'a str {
        match self {
            Self::Projected(diagram_id) => diagram_id.semantic_str(),
            Self::Raw(diagram_id) => diagram_id,
        }
    }

    fn write_escaped(self, out: &mut impl SvgOutput) {
        match self {
            Self::Projected(diagram_id) => {
                let _ = write!(out, "{diagram_id}");
            }
            Self::Raw(diagram_id) => escape_attr_into(out, diagram_id),
        }
    }
}

impl std::fmt::Debug for RootDiagramId<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("RootDiagramId")
            .field(&self.as_str())
            .finish()
    }
}

impl std::fmt::Display for RootDiagramId<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl PartialEq for RootDiagramId<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for RootDiagramId<'_> {}

impl<'a> From<SvgId<'a>> for RootDiagramId<'a> {
    fn from(diagram_id: SvgId<'a>) -> Self {
        Self::Projected(diagram_id)
    }
}

impl<'a> From<&'a str> for RootDiagramId<'a> {
    fn from(diagram_id: &'a str) -> Self {
        Self::Raw(diagram_id)
    }
}

pub struct RootChrome<'a> {
    pub diagram_id: RootDiagramId<'a>,
    pub class: Option<&'a str>,
    pub extra_attrs: &'a [(&'a str, &'a str)],
    pub aria_roledescription: &'a str,
    pub aria_labelledby: Option<&'a str>,
    pub aria_describedby: Option<&'a str>,
    pub after_roledescription_attrs: &'a [(&'a str, &'a str)],
    pub tail_attrs: &'a [(&'a str, &'a str)],
    pub custom_properties: &'a [(&'a str, &'a str)],
    pub dom: RootDomProfile,
}

impl<'a> RootChrome<'a> {
    pub fn new(diagram_id: impl Into<RootDiagramId<'a>>, aria_roledescription: &'a str) -> Self {
        Self {
            diagram_id: diagram_id.into(),
            class: None,
            extra_attrs: &[],
            aria_roledescription,
            aria_labelledby: None,
            aria_describedby: None,
            after_roledescription_attrs: &[],
            tail_attrs: &[],
            custom_properties: &[],
            dom: RootDomProfile::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeferredRootSpec {
    sizing: RootSizing,
}

impl DeferredRootSpec {
    pub fn responsive() -> Self {
        Self {
            sizing: RootSizing::Responsive,
        }
    }

    pub fn mermaid(use_max_width: bool) -> Self {
        Self {
            sizing: RootSizing::Mermaid { use_max_width },
        }
    }

    pub fn mermaid_or_intrinsic(use_max_width: bool) -> Self {
        Self {
            sizing: RootSizing::MermaidOrIntrinsic { use_max_width },
        }
    }
}

#[derive(Debug)]
enum RootDocumentState {
    Deferred {
        view_box_range: Range<usize>,
        max_width_range: Option<Range<usize>>,
        dimension_ranges: Option<(Range<usize>, Range<usize>)>,
        responsive: bool,
        root_open_snapshot: String,
        root_open_end: usize,
    },
    Ready {
        root_open: String,
        view_box: Option<ViewBox>,
    },
}

#[derive(Debug)]
pub struct RootDocument {
    family: DiagramFamilyId,
    diagram_id: String,
    state: RootDocumentState,
}

/// A complete built-in SVG whose root was emitted and finalized by this module.
///
/// The field is intentionally private: sibling family modules may return this type, but only the
/// Root Viewport protocol can construct or unwrap it.
#[derive(Debug)]
pub struct RootedSvg {
    svg: String,
    family: DiagramFamilyId,
    diagram_id: String,
    root_open_end: usize,
    view_box: Option<ViewBox>,
}

#[derive(Debug, Clone)]
pub struct RootViewportContext<'a> {
    family: DiagramFamilyId,
    diagram_id: RootDiagramId<'a>,
    canvas_padding: f64,
    fit_width: Option<f64>,
    isolate_typography: bool,
}

impl<'a> RootViewportContext<'a> {
    pub fn new(family: DiagramFamilyId, diagram_id: impl Into<RootDiagramId<'a>>) -> Self {
        Self {
            family,
            diagram_id: diagram_id.into(),
            canvas_padding: 0.0,
            fit_width: None,
            isolate_typography: false,
        }
    }

    pub fn with_canvas_padding(mut self, padding: f64) -> Self {
        self.canvas_padding = padding;
        self
    }

    /// Records the width requested by the admitted FitWidth layout policy.
    pub fn with_fit_width(mut self, fit_width: Option<f64>) -> Self {
        self.fit_width = fit_width;
        self
    }

    /// Width available to painted content inside both diagram and canvas padding.
    pub fn fit_ink_width(&self, diagram_padding: f64) -> Option<f64> {
        self.fit_width
            .map(|width| (width - 2.0 * (diagram_padding + self.canvas_padding)).max(1.0))
    }

    /// Resets inherited properties that can change the geometry of premeasured native labels.
    pub fn with_isolated_typography(mut self) -> Self {
        self.isolate_typography = true;
        self
    }

    fn root_style<'style>(
        &self,
        style: Option<&'style str>,
        properties: &[(&str, &str)],
    ) -> Result<Option<Cow<'style, str>>> {
        let style = with_custom_properties(style, properties)?;
        if !self.isolate_typography {
            return Ok(style);
        }
        let mut style = style.unwrap_or_default();
        style.to_mut().push_str(SVG_TYPOGRAPHY_DEFAULTS);
        Ok(Some(style))
    }

    pub fn begin_document(
        &self,
        out: &mut impl SvgOutput,
        spec: DeferredRootSpec,
        chrome: RootChrome<'_>,
    ) -> Result<RootDocument> {
        self.require_empty_document(out)?;
        if chrome.diagram_id != self.diagram_id {
            return Err(Error::InvalidModel {
                message: "deferred root chrome belongs to a different render context".to_string(),
            });
        }
        let responsive = match spec.sizing {
            RootSizing::Responsive
            | RootSizing::Mermaid {
                use_max_width: true,
            } => true,
            RootSizing::MermaidOrIntrinsic {
                use_max_width: true,
            } => true,
            RootSizing::MermaidOrIntrinsic {
                use_max_width: false,
            } => false,
            RootSizing::Mermaid {
                use_max_width: false,
            } => false,
            RootSizing::MermaidWithResponsiveHeight { .. } => {
                return Err(Error::InvalidModel {
                    message: "unsupported deferred root sizing mode".to_string(),
                });
            }
        };
        let intrinsic_dimensions = matches!(
            spec.sizing,
            RootSizing::Mermaid {
                use_max_width: false
            }
        );
        let fixed_style = if responsive {
            None
        } else {
            self.root_style(None, chrome.custom_properties)?
        };
        let deferred_style_suffix = self
            .root_style(Some("px;"), chrome.custom_properties)?
            .unwrap_or_default();
        let style_placement = if responsive {
            chrome.dom.responsive_style_placement
        } else {
            chrome.dom.fixed_style_placement
        };
        let tracked_ranges = push_svg_root_open(
            out,
            SvgRootAttrs {
                diagram_id: chrome.diagram_id,
                class: chrome.class,
                width: if responsive {
                    SvgRootWidth::Percent100
                } else if intrinsic_dimensions {
                    SvgRootWidth::Fixed(DEFERRED_ROOT_ATTRIBUTE_VALUE)
                } else {
                    SvgRootWidth::None
                },
                height_attr: intrinsic_dimensions.then_some(DEFERRED_ROOT_ATTRIBUTE_VALUE),
                style_attr: if responsive {
                    Some(SvgRootAttributeValue::tracked(
                        "max-width: ",
                        DEFERRED_ROOT_ATTRIBUTE_VALUE,
                        &deferred_style_suffix,
                    ))
                } else {
                    fixed_style.as_deref().map(SvgRootAttributeValue::plain)
                },
                viewbox_attr: Some(SvgRootAttributeValue::tracked(
                    "",
                    DEFERRED_ROOT_ATTRIBUTE_VALUE,
                    "",
                )),
                style_viewbox_order: chrome.dom.style_viewbox_order,
                style_placement,
                responsive_height_placement: chrome.dom.responsive_height_placement,
                extra_attrs: chrome.extra_attrs,
                aria_roledescription: chrome.aria_roledescription,
                aria_labelledby: chrome.aria_labelledby,
                aria_describedby: chrome.aria_describedby,
                after_roledescription_attrs: chrome.after_roledescription_attrs,
                tail_attrs: chrome.tail_attrs,
                fixed_height_placement: chrome.dom.fixed_height_placement,
                trailing_newline: chrome.dom.trailing_newline,
                aria_attr_order: chrome.dom.aria_attr_order,
            },
        );
        out.checkpoint()?;
        let view_box_range = tracked_ranges.view_box.ok_or_else(|| Error::InvalidModel {
            message: "deferred SVG root is missing its viewBox placeholder".to_string(),
        })?;
        let max_width_range = if responsive {
            Some(
                tracked_ranges
                    .max_width
                    .ok_or_else(|| Error::InvalidModel {
                        message: "deferred SVG root is missing its max-width placeholder"
                            .to_string(),
                    })?,
            )
        } else {
            None
        };
        let dimension_ranges = if intrinsic_dimensions {
            Some((
                tracked_ranges.width.ok_or_else(|| Error::InvalidModel {
                    message: "deferred SVG root is missing its width placeholder".to_string(),
                })?,
                tracked_ranges.height.ok_or_else(|| Error::InvalidModel {
                    message: "deferred SVG root is missing its height placeholder".to_string(),
                })?,
            ))
        } else {
            None
        };

        Ok(RootDocument {
            family: self.family,
            diagram_id: self.diagram_id.as_str().to_string(),
            state: RootDocumentState::Deferred {
                view_box_range,
                max_width_range,
                dimension_ranges,
                responsive,
                root_open_snapshot: out.as_str().to_string(),
                root_open_end: out.len(),
            },
        })
    }

    pub fn finish_document(
        &self,
        out: &mut impl SvgOutput,
        document: RootDocument,
        spec: RootViewportSpec,
    ) -> Result<RootDocument> {
        if document.family != self.family || document.diagram_id != self.diagram_id.as_str() {
            return Err(Error::InvalidModel {
                message: "deferred root document belongs to a different render context".to_string(),
            });
        }
        let RootDocumentState::Deferred {
            view_box_range,
            max_width_range,
            dimension_ranges,
            responsive,
            root_open_snapshot,
            mut root_open_end,
        } = document.state
        else {
            return Err(Error::InvalidModel {
                message: "root document viewport was already finalized".to_string(),
            });
        };
        let plan = self.plan(spec)?;
        if plan.responsive != responsive || plan.height.is_some() != dimension_ranges.is_some() {
            return Err(Error::InvalidModel {
                message: "deferred root sizing changed between open and finalize".to_string(),
            });
        }
        let view_box = plan.view_box.ok_or_else(|| Error::InvalidModel {
            message: "deferred root viewport did not resolve a viewBox".to_string(),
        })?;
        if out.as_str().get(..root_open_end) != Some(root_open_snapshot.as_str())
            || out.as_str().get(view_box_range.clone()) != Some(DEFERRED_ROOT_ATTRIBUTE_VALUE)
            || max_width_range.as_ref().is_some_and(|range| {
                out.as_str().get(range.clone()) != Some(DEFERRED_ROOT_ATTRIBUTE_VALUE)
            })
            || dimension_ranges.as_ref().is_some_and(|(width, height)| {
                [width, height].into_iter().any(|range| {
                    out.as_str().get(range.clone()) != Some(DEFERRED_ROOT_ATTRIBUTE_VALUE)
                })
            })
        {
            return Err(Error::InvalidModel {
                message: "deferred root document was mutated before viewport finalize".to_string(),
            });
        }
        let mut replacements = vec![(view_box_range, view_box.attr())];
        match (max_width_range, plan.responsive) {
            (Some(range), true) => replacements.push((range, plan.max_width.clone())),
            (None, false) => {}
            _ => {
                return Err(Error::InvalidModel {
                    message: "deferred root max-width state changed during finalize".to_string(),
                });
            }
        }
        if let Some((width_range, height_range)) = dimension_ranges {
            let width = plan.width.ok_or_else(|| Error::InvalidModel {
                message: "deferred root viewport did not resolve its width".to_string(),
            })?;
            let height = plan.height.ok_or_else(|| Error::InvalidModel {
                message: "deferred root viewport did not resolve its height".to_string(),
            })?;
            replacements.extend([(width_range, width), (height_range, height)]);
        }
        replacements.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        for (range, replacement) in replacements {
            root_open_end = root_open_end
                .checked_add(replacement.len())
                .and_then(|end| end.checked_sub(range.len()))
                .ok_or_else(|| Error::InvalidModel {
                    message: "deferred root attribute replacement overflowed".to_string(),
                })?;
            out.replace_range(range, replacement.as_str())?;
        }
        let root_open = out
            .as_str()
            .get(..root_open_end)
            .ok_or_else(|| Error::InvalidModel {
                message: "deferred root document was truncated before viewport finalize"
                    .to_string(),
            })?
            .to_string();
        Ok(RootDocument {
            family: self.family,
            diagram_id: self.diagram_id.as_str().to_string(),
            state: RootDocumentState::Ready {
                root_open,
                view_box: Some(view_box),
            },
        })
    }

    pub fn write_open(
        &self,
        out: &mut impl SvgOutput,
        spec: RootViewportSpec,
        chrome: RootChrome<'_>,
    ) -> Result<RootDocument> {
        if chrome.diagram_id != self.diagram_id {
            return Err(Error::InvalidModel {
                message: format!(
                    "root viewport diagram id '{}' does not match root chrome id '{}'",
                    self.diagram_id, chrome.diagram_id
                ),
            });
        }
        let plan = self.plan(spec)?;
        self.write_plan(out, &plan, chrome)
    }

    pub fn write_plan(
        &self,
        out: &mut impl SvgOutput,
        plan: &RootViewportPlan,
        chrome: RootChrome<'_>,
    ) -> Result<RootDocument> {
        self.require_empty_document(out)?;
        if plan.family != self.family
            || plan.diagram_id != self.diagram_id.as_str()
            || chrome.diagram_id != self.diagram_id
        {
            return Err(Error::InvalidModel {
                message: "root viewport plan belongs to a different render context".to_string(),
            });
        }
        let viewbox_attr = plan.view_box.map(ViewBox::attr);
        let style = self.root_style(plan.style.as_deref(), chrome.custom_properties)?;
        let width = match plan.width.as_deref() {
            None => SvgRootWidth::None,
            Some("100%") => SvgRootWidth::Percent100,
            Some(width) => SvgRootWidth::Fixed(width),
        };
        let style_placement = if plan.responsive {
            chrome.dom.responsive_style_placement
        } else {
            chrome.dom.fixed_style_placement
        };

        push_svg_root_open(
            out,
            SvgRootAttrs {
                diagram_id: chrome.diagram_id,
                class: chrome.class,
                width,
                height_attr: plan.height.as_deref(),
                style_attr: style.as_deref().map(SvgRootAttributeValue::plain),
                viewbox_attr: viewbox_attr.as_deref().map(SvgRootAttributeValue::plain),
                style_viewbox_order: chrome.dom.style_viewbox_order,
                style_placement,
                responsive_height_placement: chrome.dom.responsive_height_placement,
                extra_attrs: chrome.extra_attrs,
                aria_roledescription: chrome.aria_roledescription,
                aria_labelledby: chrome.aria_labelledby,
                aria_describedby: chrome.aria_describedby,
                after_roledescription_attrs: chrome.after_roledescription_attrs,
                tail_attrs: chrome.tail_attrs,
                fixed_height_placement: chrome.dom.fixed_height_placement,
                trailing_newline: chrome.dom.trailing_newline,
                aria_attr_order: chrome.dom.aria_attr_order,
            },
        );
        out.checkpoint()?;
        Ok(RootDocument {
            family: self.family,
            diagram_id: self.diagram_id.as_str().to_string(),
            state: RootDocumentState::Ready {
                root_open: out.as_str().to_string(),
                view_box: plan.view_box,
            },
        })
    }

    fn complete_document(&self, out: String, document: RootDocument) -> Result<RootedSvg> {
        if document.family != self.family || document.diagram_id != self.diagram_id.as_str() {
            return Err(Error::InvalidModel {
                message: "root document belongs to a different render context".to_string(),
            });
        }
        let RootDocumentState::Ready {
            root_open,
            view_box,
        } = document.state
        else {
            return Err(Error::InvalidModel {
                message: "root document viewport was not finalized".to_string(),
            });
        };
        if !out.starts_with(&root_open) {
            return Err(Error::InvalidModel {
                message: "family mutated operation-owned SVG root attributes".to_string(),
            });
        }
        if !out.trim_end().ends_with("</svg>") {
            return Err(Error::InvalidModel {
                message: "family returned an incomplete SVG root document".to_string(),
            });
        }
        Ok(RootedSvg {
            svg: out,
            family: self.family,
            diagram_id: self.diagram_id.as_str().to_string(),
            root_open_end: root_open.len(),
            view_box,
        })
    }

    fn require_empty_document(&self, out: &impl SvgOutput) -> Result<()> {
        if out.is_empty() {
            return Ok(());
        }
        Err(Error::InvalidModel {
            message: "root SVG emission must begin with an empty document buffer".to_string(),
        })
    }

    pub fn plan(&self, spec: RootViewportSpec) -> Result<RootViewportPlan> {
        let padding = spec.view_box.map_or(0.0, |_| self.canvas_padding);
        let view_box = spec
            .view_box
            .map(|bounds| ViewBox::from_bounds(bounds, padding))
            .transpose()?;
        let extra_size = 2.0 * padding;
        let max_width = spec.max_width.format(view_box, extra_size)?;

        let fixed_dimensions = || {
            if let Some((width, height)) = spec.fixed_size {
                return Ok::<_, Error>((
                    fmt_string(checked_viewport_dimension(width, "fixed root width")? + extra_size),
                    fmt_string(
                        checked_viewport_dimension(height, "fixed root height")? + extra_size,
                    ),
                ));
            }
            let view_box = view_box.ok_or_else(|| Error::InvalidModel {
                message: format!(
                    "fixed root sizing for {} diagram '{}' requires a viewBox",
                    self.family, self.diagram_id
                ),
            })?;
            Ok::<_, Error>((fmt_string(view_box.width), fmt_string(view_box.height)))
        };
        let (responsive, width, height) = match spec.sizing {
            RootSizing::Responsive => (true, Some("100%".to_string()), None),
            RootSizing::Mermaid {
                use_max_width: true,
            } => (true, Some("100%".to_string()), None),
            RootSizing::MermaidOrIntrinsic {
                use_max_width: true,
            } => (true, Some("100%".to_string()), None),
            RootSizing::MermaidWithResponsiveHeight {
                use_max_width: true,
                height,
            } => (
                true,
                Some("100%".to_string()),
                Some(fmt_string(
                    checked_viewport_dimension(height, "responsive root height")? + extra_size,
                )),
            ),
            RootSizing::Mermaid {
                use_max_width: false,
            } => {
                let (width, height) = fixed_dimensions()?;
                (false, Some(width), Some(height))
            }
            RootSizing::MermaidWithResponsiveHeight {
                use_max_width: false,
                ..
            } => {
                let (width, height) = fixed_dimensions()?;
                (false, Some(width), Some(height))
            }
            RootSizing::MermaidOrIntrinsic {
                use_max_width: false,
            } => (false, None, None),
        };
        let style = responsive.then(|| format!("max-width: {max_width}px;"));

        Ok(RootViewportPlan {
            family: self.family,
            diagram_id: self.diagram_id.as_str().to_string(),
            view_box,
            width,
            height,
            style,
            responsive,
            max_width,
        })
    }
}

impl RootedSvg {
    pub fn as_str(&self) -> &str {
        &self.svg
    }

    pub const fn family(&self) -> DiagramFamilyId {
        self.family
    }

    pub const fn view_box(&self) -> Option<ViewBox> {
        self.view_box
    }

    /// Inserts a trusted fragment at the start of the existing root body under the same budget.
    /// The writer receives the original root ID and resolved viewport, and may only append text.
    pub fn prepend_body(
        mut self,
        work_meter: &OperationWorkMeter,
        write: impl FnOnce(&mut dyn std::fmt::Write, &str, Option<ViewBox>) -> Result<()>,
    ) -> Result<Self> {
        let mut out = BoundedSvgOutput::resume(self.svg, work_meter);
        out.write_deferred_at(self.root_open_end, |out| {
            write(out, &self.diagram_id, self.view_box)?;
            out.checkpoint()
        })?;
        self.svg = out.finish()?;
        Ok(self)
    }

    pub fn into_string_for(self, expected_family: DiagramFamilyId) -> Result<String> {
        if self.family != expected_family {
            return Err(Error::InvalidModel {
                message: format!(
                    "{} root document '{}' was returned for {expected_family}",
                    self.family, self.diagram_id
                ),
            });
        }
        Ok(self.svg)
    }
}

impl std::ops::Deref for RootedSvg {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.svg
    }
}

impl std::fmt::Display for RootedSvg {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.svg)
    }
}

impl RootDocument {
    /// Completes root provenance for finished output, not its final SVG policy admission.
    pub fn complete(self, out: String) -> Result<RootedSvg> {
        let family = self.family;
        let diagram_id = self.diagram_id.clone();
        RootViewportContext::new(family, diagram_id.as_str()).complete_document(out, self)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RootViewportPlan {
    family: DiagramFamilyId,
    diagram_id: String,
    view_box: Option<ViewBox>,
    width: Option<String>,
    height: Option<String>,
    style: Option<String>,
    responsive: bool,
    max_width: String,
}

impl RootViewportPlan {
    pub fn view_box(&self) -> Option<ViewBox> {
        self.view_box
    }
}

fn with_custom_properties<'a>(
    style: Option<&'a str>,
    properties: &[(&str, &str)],
) -> Result<Option<Cow<'a, str>>> {
    if properties.is_empty() {
        return Ok(style.filter(|style| !style.is_empty()).map(Cow::Borrowed));
    }
    let mut style = style.unwrap_or_default().to_owned();
    for (key, value) in properties {
        let declaration = format!("{key}:{value}");
        if !key.starts_with("--")
            || crate::mermaid_style::parse_safe_style_decl(&declaration).is_none()
        {
            return Err(Error::InvalidModel {
                message: format!("invalid SVG root custom property {key}"),
            });
        }
        if !style.is_empty() {
            style.push(' ');
        }
        let _ = write!(style, "{key}: {value};");
    }
    Ok((!style.is_empty()).then_some(Cow::Owned(style)))
}

fn fmt_string(value: f64) -> String {
    fmt(value).to_string()
}

fn format_css_max_width(value: f64) -> String {
    if !value.is_finite() || value.abs() < 0.0005 {
        return "0".to_string();
    }
    let exponent = value.abs().max(0.0005).log10().floor() as i32;
    let decimals = (5 - exponent).clamp(0, 6) as usize;
    let scale = 10f64.powi(decimals as i32);
    let mut rounded = round_ties_to_even(value * scale) / scale;
    if rounded.abs() < 0.0005 {
        rounded = 0.0;
    }
    let mut formatted = format!("{rounded:.decimals$}");
    if formatted.contains('.') {
        while formatted.ends_with('0') {
            formatted.pop();
        }
        if formatted.ends_with('.') {
            formatted.pop();
        }
    }
    formatted
}

fn round_ties_to_even(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    let sign = if value.is_sign_negative() { -1.0 } else { 1.0 };
    let absolute = value.abs();
    let floor = absolute.floor();
    let fraction = absolute - floor;
    let rounded = if fraction < 0.5 {
        floor
    } else if fraction > 0.5 {
        floor + 1.0
    } else if (floor as i64) % 2 == 0 {
        floor
    } else {
        floor + 1.0
    };
    sign * rounded
}

fn format_precision_fixed(value: f64, significant_digits: u8) -> String {
    let precision = i32::from(significant_digits.max(1));
    if !value.is_finite() {
        return "0".to_string();
    }
    if value == 0.0 {
        return format!("{:.*}", (precision - 1) as usize, 0.0);
    }
    let exponent = value.abs().log10().floor() as i32;
    let decimals = (precision - exponent - 1).max(0) as usize;
    format!("{value:.decimals$}")
}

fn checked_svg_coordinate(value: f64, field: &str) -> Result<f64> {
    if value.is_finite() {
        return Ok(value);
    }
    Err(Error::InvalidModel {
        message: format!("root SVG {field} must be finite"),
    })
}

fn checked_viewport_dimension(value: f64, field: &str) -> Result<f64> {
    Ok(checked_svg_coordinate(value, field)?.max(1.0))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SvgRootWidth<'a> {
    None,
    Percent100,
    Fixed(&'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvgRootStyleViewBoxOrder {
    StyleThenViewBox,
    ViewBoxThenStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvgRootAriaAttrOrder {
    DescribedbyThenLabelledby,
    LabelledbyThenDescribedby,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvgRootFixedHeightPlacement {
    BeforeXmlns,
    AfterXmlns,
    AfterClass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SvgRootAttributeValue<'a> {
    Plain(&'a str),
    Tracked {
        prefix: &'a str,
        value: &'a str,
        suffix: &'a str,
    },
}

impl<'a> SvgRootAttributeValue<'a> {
    const fn plain(value: &'a str) -> Self {
        Self::Plain(value)
    }

    const fn tracked(prefix: &'a str, value: &'a str, suffix: &'a str) -> Self {
        Self::Tracked {
            prefix,
            value,
            suffix,
        }
    }

    fn write_escaped(self, out: &mut impl SvgOutput) -> Option<Range<usize>> {
        match self {
            Self::Plain(value) => {
                escape_attr_into(out, value);
                None
            }
            Self::Tracked {
                prefix,
                value,
                suffix,
            } => {
                escape_attr_into(out, prefix);
                let start = out.len();
                escape_attr_into(out, value);
                let end = out.len();
                escape_attr_into(out, suffix);
                Some(start..end)
            }
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct SvgRootTrackedRanges {
    view_box: Option<Range<usize>>,
    max_width: Option<Range<usize>>,
    width: Option<Range<usize>>,
    height: Option<Range<usize>>,
}

struct SvgRootAttrs<'a> {
    diagram_id: RootDiagramId<'a>,
    class: Option<&'a str>,
    width: SvgRootWidth<'a>,
    height_attr: Option<&'a str>,
    style_attr: Option<SvgRootAttributeValue<'a>>,
    viewbox_attr: Option<SvgRootAttributeValue<'a>>,
    style_viewbox_order: SvgRootStyleViewBoxOrder,
    style_placement: RootStylePlacement,
    responsive_height_placement: RootResponsiveHeightPlacement,
    extra_attrs: &'a [(&'a str, &'a str)],
    aria_roledescription: &'a str,
    aria_labelledby: Option<&'a str>,
    aria_describedby: Option<&'a str>,
    after_roledescription_attrs: &'a [(&'a str, &'a str)],
    tail_attrs: &'a [(&'a str, &'a str)],
    fixed_height_placement: SvgRootFixedHeightPlacement,
    trailing_newline: bool,
    aria_attr_order: SvgRootAriaAttrOrder,
}

fn push_svg_root_attribute(
    out: &mut impl SvgOutput,
    name: &str,
    value: SvgRootAttributeValue<'_>,
) -> Option<Range<usize>> {
    out.push(' ');
    out.push_str(name);
    out.push_str(r#"=""#);
    let tracked_range = value.write_escaped(out);
    out.push('"');
    tracked_range
}

fn push_svg_root_open(out: &mut impl SvgOutput, attrs: SvgRootAttrs<'_>) -> SvgRootTrackedRanges {
    let SvgRootAttrs {
        diagram_id,
        class,
        width,
        height_attr,
        style_attr,
        viewbox_attr,
        style_viewbox_order,
        style_placement,
        responsive_height_placement,
        extra_attrs,
        aria_roledescription,
        aria_labelledby,
        aria_describedby,
        after_roledescription_attrs,
        tail_attrs,
        fixed_height_placement,
        trailing_newline,
        aria_attr_order,
    } = attrs;

    // Keep attribute order stable (helps strict-mode diffs) and match existing renderers:
    // id, width/height (with configurable fixed-height placement), xmlns, class?,
    // style?/viewBox (configurable), extra-attrs..., role, aria-roledescription, aria-*, tail-attrs..., >\n?
    let mut deferred_height_after_class: Option<&str> = None;
    let mut tracked_ranges = SvgRootTrackedRanges::default();
    out.push_str(r#"<svg id=""#);
    diagram_id.write_escaped(out);
    out.push('"');
    let responsive_height_attr = matches!(width, SvgRootWidth::Percent100)
        .then_some(height_attr)
        .flatten();
    match width {
        SvgRootWidth::None => {
            out.push_str(
                r#" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#,
            );
        }
        SvgRootWidth::Percent100 => {
            out.push_str(
                r#" width="100%" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#,
            );
        }
        SvgRootWidth::Fixed(w) => {
            tracked_ranges.width =
                push_svg_root_attribute(out, "width", SvgRootAttributeValue::tracked("", w, ""));
            match fixed_height_placement {
                SvgRootFixedHeightPlacement::BeforeXmlns => {
                    tracked_ranges.height = push_svg_root_attribute(
                        out,
                        "height",
                        SvgRootAttributeValue::tracked("", height_attr.unwrap_or("0"), ""),
                    );
                    out.push_str(
                        r#" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#,
                    );
                }
                SvgRootFixedHeightPlacement::AfterXmlns => {
                    out.push_str(
                        r#" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#,
                    );
                    tracked_ranges.height = push_svg_root_attribute(
                        out,
                        "height",
                        SvgRootAttributeValue::tracked("", height_attr.unwrap_or("0"), ""),
                    );
                }
                SvgRootFixedHeightPlacement::AfterClass => {
                    out.push_str(
                        r#" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#,
                    );
                    deferred_height_after_class = Some(height_attr.unwrap_or("0"));
                }
            }
        }
    }

    if let Some(class) = class {
        out.push_str(r#" class=""#);
        escape_attr_into(out, class);
        out.push('"');
    }
    if let Some(h) = deferred_height_after_class.take() {
        tracked_ranges.height =
            push_svg_root_attribute(out, "height", SvgRootAttributeValue::tracked("", h, ""));
    }
    match style_viewbox_order {
        SvgRootStyleViewBoxOrder::StyleThenViewBox => {
            if style_placement == RootStylePlacement::Viewport
                && let Some(style_attr) = style_attr
            {
                tracked_ranges.max_width = push_svg_root_attribute(out, "style", style_attr);
            }
            if let Some(viewbox_attr) = viewbox_attr {
                tracked_ranges.view_box = push_svg_root_attribute(out, "viewBox", viewbox_attr);
            }
        }
        SvgRootStyleViewBoxOrder::ViewBoxThenStyle => {
            if let Some(viewbox_attr) = viewbox_attr {
                tracked_ranges.view_box = push_svg_root_attribute(out, "viewBox", viewbox_attr);
            }
            if style_placement == RootStylePlacement::Viewport
                && let Some(style_attr) = style_attr
            {
                tracked_ranges.max_width = push_svg_root_attribute(out, "style", style_attr);
            }
        }
    }
    if responsive_height_placement == RootResponsiveHeightPlacement::BeforeExtraAttrs
        && let Some(height_attr) = responsive_height_attr
    {
        out.push_str(r#" height=""#);
        escape_attr_into(out, height_attr);
        out.push('"');
    }
    for (k, v) in extra_attrs {
        out.push(' ');
        out.push_str(k);
        out.push_str(r#"=""#);
        escape_attr_into(out, v);
        out.push('"');
    }
    if responsive_height_placement == RootResponsiveHeightPlacement::AfterExtraAttrs
        && let Some(height_attr) = responsive_height_attr
    {
        out.push_str(r#" height=""#);
        escape_attr_into(out, height_attr);
        out.push('"');
    }

    out.push_str(r#" role="graphics-document document" aria-roledescription=""#);
    escape_attr_into(out, aria_roledescription);
    out.push('"');
    if style_placement == RootStylePlacement::AfterRoleDescription
        && let Some(style_attr) = style_attr
    {
        tracked_ranges.max_width = push_svg_root_attribute(out, "style", style_attr);
    }
    for (k, v) in after_roledescription_attrs {
        out.push(' ');
        out.push_str(k);
        out.push_str(r#"=""#);
        escape_attr_into(out, v);
        out.push('"');
    }
    match aria_attr_order {
        SvgRootAriaAttrOrder::DescribedbyThenLabelledby => {
            if let Some(v) = aria_describedby {
                out.push_str(r#" aria-describedby=""#);
                escape_attr_into(out, v);
                out.push('"');
            }
            if let Some(v) = aria_labelledby {
                out.push_str(r#" aria-labelledby=""#);
                escape_attr_into(out, v);
                out.push('"');
            }
        }
        SvgRootAriaAttrOrder::LabelledbyThenDescribedby => {
            if let Some(v) = aria_labelledby {
                out.push_str(r#" aria-labelledby=""#);
                escape_attr_into(out, v);
                out.push('"');
            }
            if let Some(v) = aria_describedby {
                out.push_str(r#" aria-describedby=""#);
                escape_attr_into(out, v);
                out.push('"');
            }
        }
    }

    if style_placement == RootStylePlacement::Tail
        && let Some(style_attr) = style_attr
    {
        tracked_ranges.max_width = push_svg_root_attribute(out, "style", style_attr);
    }
    for (k, v) in tail_attrs {
        out.push(' ');
        out.push_str(k);
        out.push_str(r#"=""#);
        escape_attr_into(out, v);
        out.push('"');
    }

    out.push('>');
    if trailing_newline {
        out.push('\n');
    }
    tracked_ranges
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::RenderResourcePolicy;

    fn computed_context(family: DiagramFamilyId, diagram_id: &str) -> RootViewportContext<'_> {
        RootViewportContext::new(family, diagram_id)
    }

    #[test]
    fn root_plan_rejects_non_finite_viewbox_geometry() {
        let err = computed_context(DiagramFamilyId::VENN, "root-id")
            .plan(RootViewportSpec::mermaid(
                DiagramBounds::from_view_box(-2.0, f64::NAN, -42.5, f64::INFINITY),
                false,
            ))
            .unwrap_err();

        assert!(
            err.to_string().contains("viewBox min-y must be finite"),
            "{err}"
        );
    }

    #[test]
    fn responsive_root_emits_declared_dom_order() {
        let context = computed_context(DiagramFamilyId::JOURNEY, "root-id");
        let extra_attrs = [("preserveAspectRatio", "xMinYMin meet")];
        let mut chrome = RootChrome::new("root-id", "journey");
        chrome.extra_attrs = &extra_attrs;
        chrome.dom = RootDomProfile {
            style_viewbox_order: SvgRootStyleViewBoxOrder::ViewBoxThenStyle,
            responsive_height_placement: RootResponsiveHeightPlacement::AfterExtraAttrs,
            trailing_newline: false,
            ..RootDomProfile::default()
        };
        let mut out = String::new();
        context
            .write_open(
                &mut out,
                RootViewportSpec::responsive(DiagramBounds::from_view_box(-2.0, 0.0, 42.0, 24.0))
                    .with_mermaid_responsive_height(true, 30.0),
                chrome,
            )
            .unwrap();

        assert!(out.starts_with(r#"<svg id="root-id" width="100%""#));
        assert!(out.contains(
            r#"viewBox="-2 0 42 24" style="max-width: 42px;" preserveAspectRatio="xMinYMin meet" height="30""#
        ));
        assert!(out.contains(r#"style="max-width: 42px;""#));
        assert!(!out.contains("background-color"));
    }

    #[test]
    fn responsive_root_can_omit_viewbox() {
        let context = computed_context(DiagramFamilyId::INFO, "info");
        let mut chrome = RootChrome::new("info", "info");
        chrome.dom.trailing_newline = false;
        let mut out = String::new();
        context
            .write_open(
                &mut out,
                RootViewportSpec::responsive_without_view_box(400.0),
                chrome,
            )
            .unwrap();

        assert!(out.contains(r#"width="100%""#));
        assert!(out.contains(r#"style="max-width: 400px;""#));
        assert!(!out.contains("viewBox="));
    }

    #[test]
    fn bounded_root_open_admits_the_exact_size_and_rejects_before_excess_retention() {
        let context = computed_context(DiagramFamilyId::INFO, "info");
        let spec = RootViewportSpec::responsive_without_view_box(400.0);
        let mut expected = String::new();
        context
            .write_open(&mut expected, spec, RootChrome::new("info", "info"))
            .unwrap();

        let exact_policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(
                crate::resources::ResourceLimitId::MaxSvgBytes,
                expected.len(),
            )
            .unwrap();
        let exact_meter = crate::resources::OperationWorkMeter::new(exact_policy);
        let mut exact = BoundedSvgOutput::new(&exact_meter);
        context
            .write_open(&mut exact, spec, RootChrome::new("info", "info"))
            .unwrap();
        assert_eq!(exact.finish().unwrap(), expected);

        let short_policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(
                crate::resources::ResourceLimitId::MaxSvgBytes,
                expected.len() - 1,
            )
            .unwrap();
        let short_meter = crate::resources::OperationWorkMeter::new(short_policy);
        let mut short = BoundedSvgOutput::new(&short_meter);
        let error = context
            .write_open(&mut short, spec, RootChrome::new("info", "info"))
            .unwrap_err();
        assert!(matches!(error, Error::ResourceLimitExceeded(_)));
        assert!(short.as_str().len() < expected.len());
    }

    #[test]
    fn root_chrome_escapes_every_dynamic_attribute_once() {
        let diagram_id = r#"root" onload="alert(1)&"#;
        let context = computed_context(DiagramFamilyId::INFO, diagram_id);
        let extra_attrs = [("data-note", r#""<&"#)];
        let mut chrome = RootChrome::new(diagram_id, r#"info" aria-hidden="true"#);
        chrome.class = Some(r#"diagram" injected="yes"#);
        chrome.extra_attrs = &extra_attrs;
        chrome.aria_labelledby = Some(r#"title" autofocus="true"#);
        chrome.dom.trailing_newline = false;
        let mut out = String::new();
        context
            .write_open(
                &mut out,
                RootViewportSpec::responsive_without_view_box(400.0),
                chrome,
            )
            .unwrap();

        assert!(out.contains(r#"id="root&quot; onload=&quot;alert(1)&amp;""#));
        assert!(out.contains(r#"class="diagram&quot; injected=&quot;yes""#));
        assert!(out.contains(r#"data-note="&quot;&lt;&amp;""#));
        assert!(out.contains(r#"aria-roledescription="info&quot; aria-hidden=&quot;true""#));
        assert!(out.contains(r#"aria-labelledby="title&quot; autofocus=&quot;true""#));
        assert!(!out.contains(r#" onload="alert(1)""#));
        assert!(!out.contains(r#" injected="yes""#));
    }

    #[test]
    fn completed_root_document_carries_family_provenance() {
        let context = computed_context(DiagramFamilyId::INFO, "root-id");
        let mut chrome = RootChrome::new("root-id", "info");
        chrome.dom.trailing_newline = false;
        let mut out = String::new();
        let document = context
            .write_open(
                &mut out,
                RootViewportSpec::responsive_without_view_box(400.0),
                chrome,
            )
            .unwrap();
        out.push_str("</svg>");

        let svg = document
            .complete(out)
            .unwrap()
            .into_string_for(DiagramFamilyId::INFO)
            .unwrap();

        assert!(svg.starts_with(r#"<svg id="root-id""#));
        assert!(svg.ends_with("</svg>"));
    }

    #[test]
    fn completed_root_document_rejects_root_attribute_mutation() {
        let context = computed_context(DiagramFamilyId::INFO, "root-id");
        let mut chrome = RootChrome::new("root-id", "info");
        chrome.dom.trailing_newline = false;
        let mut out = String::new();
        let document = context
            .write_open(
                &mut out,
                RootViewportSpec::responsive_without_view_box(400.0),
                chrome,
            )
            .unwrap();
        out = out.replacen(r#"id="root-id""#, r#"id="forged""#, 1);
        out.push_str("</svg>");

        let error = document.complete(out).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("mutated operation-owned SVG root attributes")
        );
    }

    #[test]
    fn completed_root_document_rejects_incomplete_and_wrong_family_outputs() {
        let context = computed_context(DiagramFamilyId::INFO, "root-id");
        let mut chrome = RootChrome::new("root-id", "info");
        chrome.dom.trailing_newline = false;
        let mut incomplete = String::new();
        let incomplete_document = context
            .write_open(
                &mut incomplete,
                RootViewportSpec::responsive_without_view_box(400.0),
                chrome,
            )
            .unwrap();
        let error = incomplete_document.complete(incomplete).unwrap_err();
        assert!(error.to_string().contains("incomplete SVG root document"));

        let mut complete = String::new();
        let complete_document = context
            .write_open(
                &mut complete,
                RootViewportSpec::responsive_without_view_box(400.0),
                RootChrome::new("root-id", "info"),
            )
            .unwrap();
        complete.push_str("</svg>");
        let error = complete_document
            .complete(complete)
            .unwrap()
            .into_string_for(DiagramFamilyId::VENN)
            .unwrap_err();
        assert!(error.to_string().contains("was returned for venn"));
    }

    #[test]
    fn deferred_document_finalizes_computed_root_without_leaking_markers() {
        let diagram_id = "stress_state_accdescr_block_and_markdown_labels_049";
        let context = RootViewportContext::new(DiagramFamilyId::STATE, diagram_id);
        let mut chrome = RootChrome::new(diagram_id, "stateDiagram");
        chrome.dom.trailing_newline = false;
        let mut out = String::new();
        let document = context
            .begin_document(&mut out, DeferredRootSpec::responsive(), chrome)
            .unwrap();
        out.push_str("<g/></svg>");
        let document = context
            .finish_document(
                &mut out,
                document,
                RootViewportSpec::responsive(DiagramBounds::from_view_box(0.0, 0.0, 10.0, 10.0))
                    .with_max_width(RootMaxWidth::CssSixSignificant(10.0)),
            )
            .unwrap();

        let rooted = document.complete(out.clone()).unwrap();
        assert_eq!(rooted.family, DiagramFamilyId::STATE);
        assert!(out.contains(r#"viewBox="0 0 10 10""#));
        assert!(out.contains("max-width: 10px"));
        assert!(!out.contains("__MERMAN_ROOT_"));
    }

    #[test]
    fn deferred_mermaid_root_matches_resolved_dimensions_and_attribute_order() {
        let diagram_id = "state___MERMAN_ROOT_VIEW_BOX___";
        let context = RootViewportContext::new(DiagramFamilyId::STATE, diagram_id);
        let properties = [("--marker-text", "__MERMAN_ROOT_MAX_WIDTH__")];
        for use_max_width in [false, true] {
            for placement in [
                SvgRootFixedHeightPlacement::BeforeXmlns,
                SvgRootFixedHeightPlacement::AfterXmlns,
                SvgRootFixedHeightPlacement::AfterClass,
            ] {
                let chrome = || {
                    let mut chrome = RootChrome::new(diagram_id, "stateDiagram");
                    chrome.class = Some("statediagram");
                    chrome.custom_properties = &properties;
                    chrome.dom.fixed_height_placement = placement;
                    chrome.dom.trailing_newline = false;
                    chrome
                };
                let spec = RootViewportSpec::mermaid(
                    DiagramBounds::from_view_box(-8.0, 2.0, 152.0, 51.0),
                    use_max_width,
                )
                .with_max_width(RootMaxWidth::CssSixSignificant(152.0));
                let mut deferred = String::new();
                let document = context
                    .begin_document(
                        &mut deferred,
                        DeferredRootSpec::mermaid(use_max_width),
                        chrome(),
                    )
                    .unwrap();
                deferred.push_str("<g/>");
                let document = context
                    .finish_document(&mut deferred, document, spec)
                    .unwrap();
                deferred.push_str("</svg>");
                let deferred = document.complete(deferred).unwrap();

                let mut resolved = String::new();
                let document = context.write_open(&mut resolved, spec, chrome()).unwrap();
                resolved.push_str("<g/></svg>");
                let resolved = document.complete(resolved).unwrap();
                assert_eq!(deferred.svg, resolved.svg);
            }
        }
    }

    #[test]
    fn native_typography_defaults_survive_deferred_sizing_and_custom_properties() {
        let diagram_id = "reactive-diagram";
        let context =
            computed_context(DiagramFamilyId::FLOWCHART, diagram_id).with_isolated_typography();
        for use_max_width in [false, true] {
            let chrome = || {
                let mut chrome = RootChrome::new(diagram_id, "flowchart");
                chrome.custom_properties = &[("--label-tone", "black")];
                chrome
            };
            let spec = RootViewportSpec::mermaid(
                DiagramBounds::from_view_box(0.0, 0.0, 80.0, 40.0),
                use_max_width,
            );
            let mut deferred = String::new();
            let document = context
                .begin_document(
                    &mut deferred,
                    DeferredRootSpec::mermaid(use_max_width),
                    chrome(),
                )
                .unwrap();
            context
                .finish_document(&mut deferred, document, spec)
                .unwrap();

            let mut resolved = String::new();
            context.write_open(&mut resolved, spec, chrome()).unwrap();
            assert_eq!(deferred, resolved);
            assert!(resolved.contains(
                r#"--label-tone: black;letter-spacing:normal;word-spacing:normal;text-transform:none;direction:ltr;""#
            ));
            assert_eq!(resolved.contains("max-width: 80px;"), use_max_width);
        }
    }

    #[test]
    fn bounded_deferred_root_admits_the_exact_final_size() {
        for use_max_width in [true, false] {
            let diagram_id = "state";
            let context = RootViewportContext::new(DiagramFamilyId::STATE, diagram_id);
            let final_spec = RootViewportSpec::mermaid(
                DiagramBounds::from_view_box(0.0, 0.0, 10.0, 10.0),
                use_max_width,
            )
            .with_max_width(RootMaxWidth::CssSixSignificant(10.0));

            let mut expected = String::new();
            let expected_document = context
                .begin_document(
                    &mut expected,
                    DeferredRootSpec::mermaid(use_max_width),
                    RootChrome::new(diagram_id, "stateDiagram"),
                )
                .unwrap();
            expected.push_str("<g/>");
            let expected_document = context
                .finish_document(&mut expected, expected_document, final_spec)
                .unwrap();
            expected.push_str("</svg>");
            let expected = expected_document.complete(expected).unwrap().svg;

            let exact_policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(
                    crate::resources::ResourceLimitId::MaxSvgBytes,
                    expected.len(),
                )
                .unwrap();
            let exact_meter = crate::resources::OperationWorkMeter::new(exact_policy);
            let mut exact = BoundedSvgOutput::new(&exact_meter);
            let exact_document = context
                .begin_document(
                    &mut exact,
                    DeferredRootSpec::mermaid(use_max_width),
                    RootChrome::new(diagram_id, "stateDiagram"),
                )
                .unwrap();
            exact.push_str("<g/>");
            let exact_document = context
                .finish_document(&mut exact, exact_document, final_spec)
                .unwrap();
            exact.push_str("</svg>");
            let exact = exact.finish().unwrap();
            assert_eq!(exact_document.complete(exact).unwrap().svg, expected);

            let short_policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(
                    crate::resources::ResourceLimitId::MaxSvgBytes,
                    expected.len() - 1,
                )
                .unwrap();
            let short_meter = crate::resources::OperationWorkMeter::new(short_policy);
            let mut short = BoundedSvgOutput::new(&short_meter);
            let short_document = context
                .begin_document(
                    &mut short,
                    DeferredRootSpec::mermaid(use_max_width),
                    RootChrome::new(diagram_id, "stateDiagram"),
                )
                .unwrap();
            short.push_str("<g/>");
            context
                .finish_document(&mut short, short_document, final_spec)
                .unwrap();
            short.push_str("</svg>");
            let error = short.finish().unwrap_err();
            assert!(matches!(error, Error::ResourceLimitExceeded(_)));
            assert!(short_meter.projected_svg_bytes() == 0);
        }
    }

    #[test]
    fn deferred_document_tracks_root_attributes_when_a_valid_id_matches_markers() {
        let diagram_id =
            "valid___MERMAN_ROOT_VIEW_BOX_____MERMAN_ROOT_MAX_WIDTH___diagram".to_string();
        let context = RootViewportContext::new(DiagramFamilyId::STATE, diagram_id.as_str());
        let mut chrome = RootChrome::new(diagram_id.as_str(), "stateDiagram");
        let properties = [
            ("--font-family", "\"Arial\", sans-serif"),
            ("--marker-text", "__MERMAN_ROOT_MAX_WIDTH__"),
        ];
        chrome.custom_properties = &properties;
        chrome.dom.trailing_newline = false;
        let mut out = String::new();
        let document = context
            .begin_document(&mut out, DeferredRootSpec::responsive(), chrome)
            .unwrap();
        out.push_str("</svg>");
        let document = context
            .finish_document(
                &mut out,
                document,
                RootViewportSpec::responsive(DiagramBounds::from_view_box(1.0, 2.0, 30.0, 40.0))
                    .with_max_width(RootMaxWidth::CssSixSignificant(30.0)),
            )
            .unwrap();

        let rooted = document.complete(out).unwrap();
        let document = roxmltree::Document::parse(&rooted).unwrap();
        let root = document.root_element();
        assert_eq!(root.attribute("id"), Some(diagram_id.as_str()));
        assert_eq!(root.attribute("viewBox"), Some("1 2 30 40"));
        assert_eq!(
            root.attribute("style"),
            Some(
                "max-width: 30px; --font-family: \"Arial\", sans-serif; --marker-text: __MERMAN_ROOT_MAX_WIDTH__;"
            )
        );
    }

    #[test]
    fn deferred_document_rejects_prefix_mutation_instead_of_patching_wrong_range() {
        let context = computed_context(DiagramFamilyId::STATE, "state");
        let mut chrome = RootChrome::new("state", "stateDiagram");
        chrome.dom.trailing_newline = false;
        let mut out = String::new();
        let document = context
            .begin_document(&mut out, DeferredRootSpec::responsive(), chrome)
            .unwrap();
        out.insert_str(0, "prefix");

        let error = context
            .finish_document(
                &mut out,
                document,
                RootViewportSpec::responsive(DiagramBounds::from_view_box(0.0, 0.0, 10.0, 10.0)),
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("mutated before viewport finalize")
        );
    }

    #[test]
    fn deferred_document_rejects_untracked_root_attribute_insertion() {
        let context = computed_context(DiagramFamilyId::STATE, "state");
        let mut chrome = RootChrome::new("state", "stateDiagram");
        chrome.dom.trailing_newline = false;
        let mut out = String::new();
        let document = context
            .begin_document(&mut out, DeferredRootSpec::responsive(), chrome)
            .unwrap();
        let root_open_end = out.rfind('>').expect("root open delimiter");
        out.insert_str(root_open_end, r#" data-forged="true""#);

        let error = context
            .finish_document(
                &mut out,
                document,
                RootViewportSpec::responsive(DiagramBounds::from_view_box(0.0, 0.0, 10.0, 10.0)),
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("mutated before viewport finalize")
        );
    }

    #[test]
    fn deferred_document_rejects_same_length_root_tail_mutation() {
        let context = computed_context(DiagramFamilyId::STATE, "state");
        let mut chrome = RootChrome::new("state", "stateDiagram");
        chrome.dom.trailing_newline = false;
        let mut out = String::new();
        let document = context
            .begin_document(&mut out, DeferredRootSpec::responsive(), chrome)
            .unwrap();
        let start = out
            .find("stateDiagram")
            .expect("root aria role description");
        out.replace_range(start..start + "stateDiagram".len(), "stateDiagrax");

        let error = context
            .finish_document(
                &mut out,
                document,
                RootViewportSpec::responsive(DiagramBounds::from_view_box(0.0, 0.0, 10.0, 10.0)),
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("mutated before viewport finalize")
        );
    }

    #[test]
    fn css_max_width_uses_mermaid_six_significant_digit_format() {
        assert_eq!(format_css_max_width(1184.88), "1184.88");
        assert_eq!(format_css_max_width(2019.2), "2019.2");
        assert_eq!(format_css_max_width(658.6762084960938), "658.676");
    }

    #[test]
    fn extents_apply_non_negative_padding_and_support_large_negative_origins() {
        let bounds = DiagramBounds::from_extents(-1_000_000.0, -20.0, 50.0, 80.0, 8.0);
        assert_eq!(
            bounds,
            DiagramBounds::from_view_box(-1_000_008.0, -28.0, 1_000_066.0, 116.0)
        );
    }

    #[test]
    fn root_plan_preserves_f64_get_bbox_extents_and_padding() {
        let (min_x, min_y) = (1.123_456_789, 2.123_456_789);
        let (max_x, max_y) = (111.987_654_321, 222.987_654_321);
        let padding = 40.0;
        let bounds = DiagramBounds::from_extents(min_x, min_y, max_x, max_y, padding);
        let plan = computed_context(DiagramFamilyId::ARCHITECTURE, "architecture")
            .plan(RootViewportSpec::responsive(bounds))
            .unwrap();

        assert_eq!(
            plan.view_box(),
            Some(ViewBox::new(
                min_x - padding,
                min_y - padding,
                max_x - min_x + 2.0 * padding,
                max_y - min_y + 2.0 * padding,
            ))
        );
    }
}

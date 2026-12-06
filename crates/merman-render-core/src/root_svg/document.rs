//! Mermaid-compatible document chrome and deferred root emission.

use super::*;
use crate::resources::OperationWorkMeter;
use crate::svg_output::{BoundedSvgOutput, SVG_TYPOGRAPHY_DEFAULTS, SvgOutput};
use crate::xml::escape_attr_into;
use std::borrow::Cow;
use std::fmt::Write as _;
use std::ops::Range;

const DEFERRED_ROOT_ATTRIBUTE_VALUE: &str = "";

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
        canvas_height: Option<f64>,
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
    canvas_height: Option<f64>,
}

impl RootDiagramId<'_> {
    fn write_escaped(self, out: &mut impl SvgOutput) {
        match self {
            Self::Projected(diagram_id) => {
                let _ = write!(out, "{diagram_id}");
            }
            Self::Raw(diagram_id) => escape_attr_into(out, diagram_id),
        }
    }
}

impl RootViewportContext<'_> {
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
        let canvas_height = plan
            .height
            .as_deref()
            .and_then(|value| {
                value
                    .strip_suffix("px")
                    .unwrap_or(value)
                    .parse::<f64>()
                    .ok()
            })
            .filter(|height| height.is_finite() && *height > 0.0);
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
                canvas_height,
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
        let canvas_height = plan
            .height
            .as_deref()
            .and_then(|value| {
                value
                    .strip_suffix("px")
                    .unwrap_or(value)
                    .parse::<f64>()
                    .ok()
            })
            .filter(|height| height.is_finite() && *height > 0.0);
        Ok(RootDocument {
            family: self.family,
            diagram_id: self.diagram_id.as_str().to_string(),
            state: RootDocumentState::Ready {
                root_open: out.as_str().to_string(),
                view_box: plan.view_box,
                canvas_height,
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
            canvas_height,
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
            canvas_height,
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

    pub const fn canvas_height(&self) -> Option<f64> {
        self.canvas_height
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

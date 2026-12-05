//! Root viewport planning and document emission shared by built-in SVG families.

use crate::number_format::canonical_number as fmt;
use crate::svg_css::SvgId;
use crate::{Error, Result};
use merman_model::family::DiagramFamilyId;
#[cfg(feature = "root-svg")]
mod document;
#[cfg(feature = "root-svg")]
pub use document::*;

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

#[derive(Debug, Clone)]
pub struct RootViewportContext<'a> {
    family: DiagramFamilyId,
    diagram_id: RootDiagramId<'a>,
    canvas_padding: f64,
    fit_width: Option<f64>,
    #[cfg(feature = "root-svg")]
    isolate_typography: bool,
}

impl<'a> RootViewportContext<'a> {
    pub fn new(family: DiagramFamilyId, diagram_id: impl Into<RootDiagramId<'a>>) -> Self {
        Self {
            family,
            diagram_id: diagram_id.into(),
            canvas_padding: 0.0,
            fit_width: None,
            #[cfg(feature = "root-svg")]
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

#[cfg(all(test, feature = "root-svg"))]
mod tests {
    use super::*;
    use crate::resources::RenderResourcePolicy;
    use crate::svg_output::{BoundedSvgOutput, SvgOutput};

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
        assert_eq!(rooted.family(), DiagramFamilyId::STATE);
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
                assert_eq!(deferred.as_str(), resolved.as_str());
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
            let expected = expected_document
                .complete(expected)
                .unwrap()
                .into_string_for(DiagramFamilyId::STATE)
                .unwrap();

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
            assert_eq!(
                exact_document.complete(exact).unwrap().as_str(),
                expected.as_str()
            );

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

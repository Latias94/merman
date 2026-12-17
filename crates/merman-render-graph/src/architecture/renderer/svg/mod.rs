//! Complete SVG emission from the paired Architecture semantic and layout artifacts.

#[cfg(feature = "layout-shoal")]
use merman_model::runtime::OperationContext;
use merman_render_core::icon_registry::IconRegistry;
use merman_render_core::{
    Result,
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    svg_css::SvgId as SvgDiagramId,
    svg_output::{SvgOutput, timing::RenderTiming},
    text::TextMeasurer,
    xml::{escape_attr_into, escape_xml_into},
};
#[cfg(feature = "layout-shoal")]
use merman_theme_contract::v2::Color;

#[cfg(feature = "layout-shoal")]
mod canonical;
#[cfg(all(feature = "native-compact", feature = "layout-shoal"))]
mod compact;
mod edges;
#[cfg(all(feature = "native-compact", feature = "layout-shoal"))]
pub use compact::with_native_compact_scene;
#[cfg(test)]
mod foreign_object;
mod geometry;
mod icons;
mod labels;
mod nodes;
mod render;
mod root;
mod settings;
mod viewport;

#[cfg(feature = "layout-shoal")]
pub use canonical::{
    ArchitectureCanonicalEdge, ArchitectureCanonicalGroup, ArchitectureCanonicalSvg,
    ArchitecturePlacedText,
};
pub use render::render_architecture_diagram_svg_typed_with_config;

/// Host-owned context for a single Architecture render. The viewport and diagram ID share the
/// same operation projection.
pub struct ArchitectureSvgContext<'a> {
    diagram_id: SvgDiagramId<'a>,
    viewport: RootViewportContext<'a>,
    work_meter: &'a OperationWorkMeter,
    text_measurer: &'a dyn TextMeasurer,
    icon_registry: Option<&'a IconRegistry>,
    timing: RenderTiming,
    #[cfg(feature = "layout-shoal")]
    shoal: Option<ArchitectureShoalSvgContext<'a>>,
    frontmatter_title: Option<&'a str>,
    title_viewport_width: Option<f64>,
}

#[cfg(feature = "layout-shoal")]
struct ArchitectureShoalSvgContext<'a> {
    geometry: &'a dyn ArchitectureCanonicalSvg,
    operation: &'a OperationContext,
    canvas_background: Option<Color>,
}

impl<'a> ArchitectureSvgContext<'a> {
    pub const fn new(
        diagram_id: SvgDiagramId<'a>,
        viewport: RootViewportContext<'a>,
        work_meter: &'a OperationWorkMeter,
        text_measurer: &'a dyn TextMeasurer,
        icon_registry: Option<&'a IconRegistry>,
        timing: RenderTiming,
    ) -> Self {
        Self {
            diagram_id,
            viewport,
            work_meter,
            text_measurer,
            icon_registry,
            timing,
            #[cfg(feature = "layout-shoal")]
            shoal: None,
            frontmatter_title: None,
            title_viewport_width: None,
        }
    }

    #[cfg(feature = "layout-shoal")]
    pub fn with_shoal(
        mut self,
        geometry: &'a dyn ArchitectureCanonicalSvg,
        operation: &'a OperationContext,
        canvas_background: Option<Color>,
    ) -> Self {
        self.shoal = Some(ArchitectureShoalSvgContext {
            geometry,
            operation,
            canvas_background,
        });
        self
    }

    /// Supplies the frontmatter fallback for a native diagram title.
    pub fn with_diagram_title(mut self, frontmatter_title: Option<&'a str>) -> Self {
        self.frontmatter_title = frontmatter_title;
        self
    }

    /// Supplies the frontmatter fallback and the FitWidth viewport inside the theme canvas.
    #[cfg(feature = "layout-shoal")]
    pub fn with_shoal_title(
        mut self,
        frontmatter_title: Option<&'a str>,
        viewport_width_inside_canvas: Option<f64>,
    ) -> Self {
        self.frontmatter_title = frontmatter_title;
        self.title_viewport_width = viewport_width_inside_canvas;
        self
    }
}

/// Non-billing terminal replay shared by Architecture SVG emission passes.
#[derive(Clone, Copy)]
struct ArchitectureEmitCheckpoints<'a> {
    work_meter: &'a OperationWorkMeter,
}

impl<'a> ArchitectureEmitCheckpoints<'a> {
    const fn new(work_meter: &'a OperationWorkMeter) -> Self {
        Self { work_meter }
    }

    fn checkpoint(self) -> Result<()> {
        self.work_meter
            .checkpoint(merman_model::OperationPhase::Emit)
            .map_err(Into::into)
    }
}

fn fmt_string(v: f64) -> String {
    let mut out = String::new();
    fmt_into(&mut out, v);
    out
}

fn fmt_into(out: &mut impl SvgOutput, v: f64) {
    let _ = write!(out, "{}", fmt(v));
}

#[cfg(feature = "layout-shoal")]
fn write_geometry_attrs(out: &mut impl SvgOutput, kind: &str, id: &str) {
    let _ = write!(out, r#" data-et="{kind}" data-id=""#);
    escape_attr_into(out, id);
    out.push('"');
}

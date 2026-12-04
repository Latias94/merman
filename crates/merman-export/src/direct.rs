//! Native export input for a renderer-owned, already admitted compact paint scene.

use merman_model::OperationControl;
use merman_render::text::{FontCatalog, FontSourcePolicy};
use usvg::merman_builder::{BuildError, Builder, Limits, Viewport};

use crate::operation::export_checkpoint;
use crate::viewport::{RootSvgMetadata, svg_usvg_options};
use crate::{ExportError, ParsedExportSvg, Result, SvgConversionLimits, SvgExportFonts};

/// Identifies the input projection used to build the export tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportTreeSource {
    /// Converted from terminally validated SVG markup.
    SealedSvg,
    /// Built from the compact renderer's typed paint primitives.
    DirectPaint,
}

/// Metadata and policy for a scene the renderer admitted for native export.
///
/// The renderer must resolve every effect before supplying the paint callback. In particular,
/// callers must route scenes requiring authored CSS or custom postprocessing through sealed SVG.
#[doc(hidden)]
#[derive(Debug)]
pub struct DirectPaintScene<'a> {
    pub viewport: Viewport,
    pub root_id: Option<&'a str>,
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
    pub has_text: bool,
    pub font_catalog: &'a FontCatalog,
    pub font_source_policy: &'a FontSourcePolicy,
    pub limits: Limits,
}

impl DirectPaintScene<'_> {
    pub(crate) fn root_metadata(&self) -> RootSvgMetadata {
        RootSvgMetadata {
            has_view_box: true,
            has_explicit_size: true,
            root_id: self.root_id.map(str::to_owned),
            ..RootSvgMetadata::default()
        }
    }

    pub(crate) fn build(
        &self,
        limits: &usvg::ParseLimits,
        fonts: SvgExportFonts<'_>,
        conversion_limits: SvgConversionLimits,
        control: &OperationControl,
        paint: impl FnOnce(&mut Builder<'_>) -> std::result::Result<(), BuildError>,
    ) -> Result<ParsedExportSvg> {
        export_checkpoint(control)?;
        let mut options = svg_usvg_options(&RootSvgMetadata::default());
        let configured = fonts.configure(self.has_text, &mut options, control)?;
        let tree = usvg::merman_builder::build(self.viewport, &options, limits, self.limits, paint);
        #[cfg(feature = "native-fonts")]
        if let Some(context) = &configured.context {
            context.check()?;
        }
        export_checkpoint(control)?;
        crate::finish_export_tree(
            tree.map_err(ExportError::svg_parse)?,
            configured,
            conversion_limits,
            control,
        )
    }
}

pub(crate) type PaintCallback<'a> =
    Box<dyn FnOnce(&mut Builder<'_>) -> std::result::Result<(), BuildError> + Send + 'a>;

pub(crate) enum ExportInput<'a> {
    Svg(&'a merman_render::svg::ResvgCompatibleSvg),
    Direct(&'a DirectPaintScene<'a>, PaintCallback<'a>),
}

impl<'a> ExportInput<'a> {
    pub(crate) fn source(&self) -> ExportTreeSource {
        match self {
            Self::Svg(_) => ExportTreeSource::SealedSvg,
            Self::Direct(..) => ExportTreeSource::DirectPaint,
        }
    }

    pub(crate) fn root_metadata(&self, control: &OperationControl) -> Result<RootSvgMetadata> {
        match self {
            Self::Svg(svg) => crate::viewport::parse_root_svg_metadata(svg.as_str(), control),
            Self::Direct(scene, _) => Ok(scene.root_metadata()),
        }
    }

    #[cfg(any(feature = "pdf", feature = "outlined-svg"))]
    pub(crate) fn labels(&self) -> impl FnOnce() -> (Option<String>, Option<String>) + use<'a> {
        let (svg, labels) = match self {
            Self::Svg(svg) => (Some(svg.as_str()), (None, None)),
            Self::Direct(scene, _) => (None, (scene.title, scene.description)),
        };
        move || {
            svg.map_or_else(
                || (labels.0.map(str::to_owned), labels.1.map(str::to_owned)),
                merman_render::svg::extract_svg_root_metadata,
            )
        }
    }

    pub(crate) fn data_plan(
        &self,
        limit: crate::EmbeddedImageLimit,
        control: &OperationControl,
    ) -> Result<crate::EmbeddedDataPlan> {
        let svg = match self {
            Self::Svg(svg) => Some(*svg),
            Self::Direct(..) => None,
        };
        crate::conversion::plan_embedded_data_resource_bytes(
            svg.into_iter().flat_map(|svg| svg.inline_raster_sources()),
            limit,
            control,
        )
    }

    pub(crate) fn fallback_css_residual(&self) -> bool {
        match self {
            Self::Svg(svg) => svg.finalization_report().fallback_css_residual(),
            Self::Direct(..) => false,
        }
    }

    pub(crate) fn into_tree(
        self,
        metadata: &RootSvgMetadata,
        limits: &usvg::ParseLimits,
        fonts: SvgExportFonts<'_>,
        conversion_limits: SvgConversionLimits,
        control: &OperationControl,
    ) -> Result<ParsedExportSvg> {
        match self {
            Self::Svg(svg) => crate::parse_svg_tree(
                svg.as_str(),
                svg_usvg_options(metadata),
                limits,
                fonts,
                conversion_limits,
                control,
            ),
            Self::Direct(scene, paint) => {
                scene.build(limits, fonts, conversion_limits, control, paint)
            }
        }
    }
}

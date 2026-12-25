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
        let (configured, resolver) = fonts.configure(self.has_text, &mut options, control)?;
        let resolvers = crate::viewport::svg_usvg_resolvers(resolver.as_ref());
        let tree = usvg::merman_builder::build(
            self.viewport,
            &options,
            &resolvers,
            limits,
            self.limits,
            paint,
        );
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

#[cfg(all(test, feature = "png"))]
mod tests {
    use usvg::merman_builder::{
        Command, Limits, Marker, MarkerOrient, MarkerPart, PathPaint, Shape, SolidFill,
        SolidStroke, Viewport, build,
    };

    #[test]
    fn degenerate_cubic_start_marker_matches_svg_and_points_90_deg() {
        let viewport = Viewport {
            view_box: usvg::NonZeroRect::from_xywh(-20.0, -20.0, 60.0, 60.0).unwrap(),
            size: usvg::Size::from_wh(60.0, 60.0).unwrap(),
            canvas: Some(SolidFill {
                color: usvg::Color::white(),
                opacity: usvg::Opacity::ONE,
                rule: usvg::FillRule::NonZero,
            }),
        };
        let marker_commands = [
            Command::MoveTo([0.0, -3.0]),
            Command::LineTo([12.0, 0.0]),
            Command::LineTo([0.0, 3.0]),
            Command::Close,
        ];
        let red_fill = PathPaint {
            fill: Some(SolidFill {
                color: usvg::Color::new_rgb(220, 0, 0),
                opacity: usvg::Opacity::ONE,
                rule: usvg::FillRule::NonZero,
            }),
            stroke: None,
        };
        let black_stroke = PathPaint {
            fill: None,
            stroke: Some(SolidStroke {
                color: usvg::Color::black(),
                opacity: usvg::Opacity::ONE,
                width: usvg::StrokeWidth::new(1.0).unwrap(),
                cap: usvg::LineCap::Butt,
                join: usvg::LineJoin::Miter,
                miter_limit: usvg::StrokeMiterlimit::default(),
                dashes: &[],
                dash_offset: 0.0,
            }),
        };
        let cubic = [
            Command::MoveTo([0.0, 0.0]),
            Command::CubicTo([0.0, 0.0], [0.0, 10.0], [10.0, 10.0]),
        ];
        let options = usvg::Options::default();
        let resolvers = usvg::Resolvers::default();
        let direct_tree = build(
            viewport,
            &options,
            &resolvers,
            &usvg::ParseLimits::default(),
            Limits::default(),
            |builder| {
                let parts = [MarkerPart {
                    shape: Shape::Path(&marker_commands),
                    paint: red_fill,
                }];
                let start_marker = Marker {
                    size: usvg::Size::from_wh(14.0, 10.0).unwrap(),
                    reference: [0.0, 0.0],
                    view_box: None,
                    orient: MarkerOrient::Auto,
                    scale_with_stroke: false,
                    overflow_visible: true,
                    parts: &parts,
                };
                builder.path(&cubic, black_stroke, 1.0, Some(start_marker), None)
            },
        )
        .unwrap();

        let mut direct_pixmap = tiny_skia::Pixmap::new(60, 60).unwrap();
        resvg::render(
            &direct_tree,
            tiny_skia::Transform::identity(),
            &mut direct_pixmap.as_mut(),
        );

        // SVG with the exact same degenerate cubic and marker should render identically.
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-20 -20 60 60" width="60" height="60">
            <rect x="-20" y="-20" width="60" height="60" fill="#ffffff"/>
            <defs>
                <marker id="arr" markerWidth="14" markerHeight="10" refX="0" refY="0"
                        orient="auto" markerUnits="userSpaceOnUse" overflow="visible">
                    <path d="M 0 -3 L 12 0 L 0 3 Z" fill="#dc0000"/>
                </marker>
            </defs>
            <path d="M 0 0 C 0 0 0 10 10 10" fill="none" stroke="#000000" stroke-width="1" marker-start="url(#arr)"/>
        </svg>"##;
        let svg_tree = usvg::Tree::from_str(svg, &options, &resolvers).unwrap();
        let mut svg_pixmap = tiny_skia::Pixmap::new(60, 60).unwrap();
        resvg::render(
            &svg_tree,
            tiny_skia::Transform::identity(),
            &mut svg_pixmap.as_mut(),
        );
        assert_eq!(direct_pixmap.data(), svg_pixmap.data());

        // Marker pointing 90° (+y) places red tip near scene (0, 8) -> pixel (20, 28),
        // NOT at 45° diagonal scene (6, 6) -> pixel (26, 26).
        let at_90 = direct_pixmap.pixel(20, 28).unwrap();
        let at_45 = direct_pixmap.pixel(26, 26).unwrap();
        assert!(
            at_90.red() > 180 && at_90.green() < 40 && at_90.blue() < 40,
            "expected red arrow ink along +y (90°), got {at_90:?}"
        );
        assert!(
            at_45.red() > 240 && at_45.green() > 240 && at_45.blue() > 240,
            "expected white background at 45° diagonal, got {at_45:?}"
        );
    }
}

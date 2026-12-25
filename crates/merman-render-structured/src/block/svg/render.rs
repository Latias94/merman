use std::{borrow::Cow, collections::HashSet, fmt::Write as _};

use base64::Engine as _;
use kurbo::Rect;
#[cfg(feature = "layout-shoal")]
use kurbo::{Point, Vec2};
use merman_model::families::block::BlockEdgeThickness;
use merman_render_core::theme_svg::edge_label_background::literal_fill;
use merman_render_core::{
    Bounds, Error, Result,
    config::DiagramLook,
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    root_svg,
    svg_bounds::svg_emitted_bounds_from_svg,
    svg_css::{SvgId as SvgDiagramId, available_local_svg_id, write_mermaid_base_css_root_rule},
    svg_edge_parity::{
        curve,
        edge_path::PaintedShaft,
        markers::{self, BaseEdgeMarkerKind},
        path_numbers::json_stringify_points,
    },
    svg_output::{BoundedSvgOutput, SvgOutput, XmlTextOutput},
    text::{literal_label::flowchart_non_markdown_svg_plain_text, svg_label as label},
    theme_svg::viewport::ViewportSolver,
    xml::{escape_attr, escape_attr_into, is_xml_1_0_char},
};
#[cfg(feature = "layout-shoal")]
use merman_render_core::{
    svg_output::cutout,
    theme_svg::edge_label_background::{adaptive_text_ink, text_ink_style},
};
#[cfg(feature = "layout-shoal")]
use merman_theme_contract::v2::Color;
use merman_theme_contract::v2::EdgeStyle;

#[cfg(feature = "layout-shoal")]
use super::super::SHOAL_CAPTION_OUTSET;
use super::super::{
    BlockCssThemeBinding, BlockDiagramLayout, BlockNodeBindings, BlockNodeSource,
    BlockOrthogonalRoute, BlockPreparedLabels, BlockRectangleKind, BlockShapeBoundary,
    BlockShapeGeometry, BlockSvgRoutes, BlockTypographyThemePlan,
    SVG_EDGE_LABEL_BACKGROUND_PADDING, block_label_is_effectively_empty,
    block_render_marked_edge_points, edge_geometry::native_stroke_width,
};
#[cfg(feature = "rough-svg")]
use super::super::{BlockEdgeMarkerGeometry, SHOAL_ROUGH_SHAFT_OUTSET};
use super::BlockSvgContext;
use super::markers::{BlockMarkerReference, write_marker_definitions, write_marker_references};
use super::{
    markers::{CASING_OUTSET, canonical_bounds, contrast_casing},
    surface_ink::{CompositeSurface, CompositeSurfaces},
};
#[cfg(feature = "rough-svg")]
use merman_render_core::{
    LayoutPoint,
    rough_svg::{
        closed_path_d_from_points, constrained_rough_edge_path,
        constrained_rough_edge_path_in_corridor, element_randomness, operation_randomness,
        paths::roughjs_paths_for_svg_path,
    },
};

// Mermaid's Block renderer expands the visible group bounds by a fixed five pixels. Block has no
// `diagramPadding` configuration field, so this must not be driven by an opaque config key.
const BLOCK_ROOT_VIEWBOX_PADDING: f64 = 5.0;

#[cfg(feature = "layout-shoal")]
fn canvas_caption_footprint(label: Rect) -> Rect {
    label.inflate(SHOAL_CAPTION_OUTSET, SHOAL_CAPTION_OUTSET)
}

fn union_block_bounds(bounds: &mut (f64, f64, f64, f64), candidate: (f64, f64, f64, f64)) {
    bounds.0 = bounds.0.min(candidate.0);
    bounds.1 = bounds.1.min(candidate.1);
    bounds.2 = bounds.2.max(candidate.2);
    bounds.3 = bounds.3.max(candidate.3);
}

fn charge_polygon(
    shape: &BlockShapeGeometry,
    passes: usize,
    meter: &OperationWorkMeter,
) -> Result<()> {
    if let BlockShapeBoundary::Polygon { points, .. } = &shape.boundary {
        meter.charge_emit_work(points.len().saturating_mul(passes))?;
    }
    Ok(())
}

fn serialized_local_id(id: &str) -> Result<Cow<'_, str>> {
    let Some((start, _)) = id.char_indices().find(|&(_, ch)| !is_xml_1_0_char(ch)) else {
        return Ok(Cow::Borrowed(id));
    };
    let mut normalized = String::new();
    normalized
        .try_reserve_exact(id.len())
        .map_err(super::super::allocation_failed)?;
    normalized.push_str(&id[..start]);
    normalized.extend(id[start..].chars().filter(|&ch| is_xml_1_0_char(ch)));
    Ok(Cow::Owned(normalized))
}

enum BlockViewport<'a> {
    Paint(ViewportSolver<'a>),
    Compatibility((f64, f64, f64, f64)),
}

impl BlockViewport<'_> {
    fn include(&mut self, rect: Rect, stroke_outset: f64) -> Result<()> {
        match self {
            Self::Paint(viewport) => viewport.include(
                Bounds {
                    min_x: rect.x0,
                    min_y: rect.y0,
                    max_x: rect.x1,
                    max_y: rect.y1,
                },
                stroke_outset,
            ),
            Self::Compatibility(bounds) => {
                union_block_bounds(bounds, (rect.x0, rect.y0, rect.x1, rect.y1));
                Ok(())
            }
        }
    }
}

fn write_important_declaration(out: &mut impl SvgOutput, key: &str, value: &str) -> Result<()> {
    let _ = write!(out, "{key}:{value}!important;");
    out.checkpoint()
}

fn write_important_declarations<'a>(
    out: &mut impl SvgOutput,
    declarations: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<()> {
    for (key, value) in declarations {
        write_important_declaration(out, key, value)?;
    }
    Ok(())
}

pub fn render_block_diagram_svg_model_with_theme(
    layout: &BlockDiagramLayout,
    model: &merman_model::families::block::BlockDiagramRenderModel,
    node_bindings: &BlockNodeBindings,
    edge_routes: &[Option<BlockOrthogonalRoute>],
    typography_theme: &BlockTypographyThemePlan,
    prepared_labels: &BlockPreparedLabels,
    options: &BlockSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    render_block_diagram_svg_model_with_route_paint(
        layout,
        model,
        node_bindings,
        BlockSvgRoutes::new(edge_routes),
        typography_theme,
        prepared_labels,
        options,
    )
}

pub fn render_block_diagram_svg_model_with_route_paint(
    layout: &BlockDiagramLayout,
    model: &merman_model::families::block::BlockDiagramRenderModel,
    node_bindings: &BlockNodeBindings,
    edge_routes: BlockSvgRoutes<'_>,
    typography_theme: &BlockTypographyThemePlan,
    prepared_labels: &BlockPreparedLabels,
    options: &BlockSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    fn decode_block_label_html(raw: &str) -> String {
        // Mermaid's block diagram labels are rendered via an HTML foreignObject label helper,
        // which decodes HTML entities (notably `&nbsp;`).
        raw.replace("&nbsp;", "\u{00A0}")
    }

    #[cfg(feature = "rough-svg")]
    fn block_stadium_points(width: f64, height: f64) -> Vec<LayoutPoint> {
        fn circle_points(
            center_x: f64,
            center_y: f64,
            radius: f64,
            count: usize,
            start_deg: f64,
            end_deg: f64,
        ) -> Vec<LayoutPoint> {
            let start = start_deg.to_radians();
            let step = (end_deg.to_radians() - start) / (count.saturating_sub(1).max(1) as f64);
            (0..count)
                .map(|index| {
                    let angle = start + index as f64 * step;
                    // Mermaid's generateCirclePoints() negates generated coordinates.
                    LayoutPoint {
                        x: -(center_x + radius * angle.cos()),
                        y: -(center_y + radius * angle.sin()),
                    }
                })
                .collect()
        }

        let radius = height / 2.0;
        let mut points = vec![
            LayoutPoint {
                x: -width / 2.0 + radius,
                y: -height / 2.0,
            },
            LayoutPoint {
                x: width / 2.0 - radius,
                y: -height / 2.0,
            },
        ];
        points.extend(circle_points(
            -width / 2.0 + radius,
            0.0,
            radius,
            50,
            90.0,
            270.0,
        ));
        points.push(LayoutPoint {
            x: width / 2.0 - radius,
            y: height / 2.0,
        });
        points.extend(circle_points(
            width / 2.0 - radius,
            0.0,
            radius,
            50,
            270.0,
            450.0,
        ));
        points
    }

    #[cfg(feature = "rough-svg")]
    struct RoughPathRenderOptions<'a> {
        style: &'a str,
        fill: &'a str,
        stroke: &'a str,
        stroke_width: f32,
        randomness: &'a roughr::core::RoughRandomness,
        transform: Option<(f64, f64)>,
    }

    #[cfg(feature = "rough-svg")]
    fn emit_rough_paths(
        out: &mut impl SvgOutput,
        path_data: &str,
        options: RoughPathRenderOptions<'_>,
        work_meter: &OperationWorkMeter,
    ) -> bool {
        if let Some((fill_d, stroke_d)) = roughjs_paths_for_svg_path(
            path_data,
            options.stroke_width,
            "0 0",
            work_meter,
            options.randomness,
        ) {
            if let Some((tx, ty)) = options.transform {
                let _ = write!(
                    out,
                    r#"<g class="basic label-container outer-path" transform="translate({},{})">"#,
                    fmt(tx),
                    fmt(ty)
                );
            } else {
                let _ = write!(out, r#"<g class="basic label-container outer-path">"#);
            }
            let _ = write!(
                out,
                r#"<path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/>"#,
                escape_attr(&fill_d),
                escape_attr(options.fill),
                escape_attr(options.style)
            );
            let _ = write!(
                out,
                r#"<path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/>"#,
                escape_attr(&stroke_d),
                escape_attr(options.stroke),
                fmt(options.stroke_width as f64),
                escape_attr(options.style)
            );
            out.push_str("</g>");
            true
        } else {
            false
        }
    }

    fn dom_id(diagram_id: SvgDiagramId<'_>, raw_id: &str) -> String {
        if diagram_id.semantic_str().is_empty() {
            raw_id.to_string()
        } else {
            format!("{diagram_id}-{raw_id}")
        }
    }

    fn write_block_class_css(
        out: &mut impl SvgOutput,
        diagram_id: SvgDiagramId<'_>,
        theme: &BlockCssThemeBinding,
        native_paint: bool,
        options: &BlockSvgContext<'_>,
    ) -> Result<()> {
        fn declarations(values: &[(String, String)]) -> impl Iterator<Item = (&str, &str)> {
            values
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
        }
        for class_def in theme.class_definitions.values() {
            options.checkpoint_emit()?;
            let class = merman_render_core::svg_css::escape_css_identifier(&class_def.id);
            let mut shape_declarations = declarations(&class_def.shape);
            if let Some((key, value)) = shape_declarations.next() {
                let _ = write!(out, r#"#{diagram_id} .{class}>*{{"#);
                out.checkpoint()?;

                write_important_declaration(out, key, value)?;
                for (key, value) in shape_declarations {
                    write_important_declaration(out, key, value)?;
                }

                let _ = write!(out, r#"}}#{diagram_id} .{class} span{{"#);
                out.checkpoint()?;
                write_important_declarations(out, declarations(&class_def.shape))?;
                out.push('}');
                out.checkpoint()?;
            }
            if native_paint {
                // Both rings set explicit paint on the primitive. Opacity belongs
                // to their group so it is applied once to the combined silhouette.
                let mut paint = declarations(&class_def.shape).filter(|(key, _)| {
                    super::super::node_binding::is_box_style_key(&key.to_ascii_lowercase())
                        && !key.eq_ignore_ascii_case("opacity")
                });
                if let Some((key, value)) = paint.next() {
                    let _ = write!(out, "#{diagram_id} .{class}>g.label-container>circle{{");
                    write_important_declaration(out, key, value)?;
                    write_important_declarations(out, paint)?;
                    out.push('}');
                    out.checkpoint()?;
                }
            }

            let mut text_declarations = declarations(&class_def.text);
            if let Some((key, value)) = text_declarations.next() {
                let _ = write!(out, r#"#{diagram_id} .{class} tspan{{"#);
                out.checkpoint()?;
                write_important_declaration(out, key, value)?;
                write_important_declarations(out, text_declarations)?;
                out.push('}');
                out.checkpoint()?;
            }
            options.checkpoint_emit()?;
        }
        Ok(())
    }

    fn write_block_css(
        out: &mut impl SvgOutput,
        diagram_id: SvgDiagramId<'_>,
        typography_theme: &BlockTypographyThemePlan,
        cutout_labels: bool,
        options: &BlockSvgContext<'_>,
    ) -> Result<()> {
        let theme = typography_theme.css_binding();
        let font_family = typography_theme.font_family_css();
        let font_size = typography_theme.font_size_px();
        let font_size_css = fmt(font_size);
        let text_color = theme.text_color.as_str();
        let node_text_color = theme.node_text_color.as_str();
        let title_color = theme.title_color.as_str();
        let main_bkg = theme.main_bkg.as_str();
        let node_border = theme.node_border.as_str();
        let line_color = theme.line_color.as_str();
        let arrowhead_color = theme.arrowhead_color.as_str();
        let stroke_width = theme.stroke_width_css();
        let edge_label_background = if cutout_labels {
            "transparent"
        } else {
            theme.edge_label_background.as_str()
        };
        let cluster_bkg = theme.cluster_bkg.as_str();
        let cluster_border = theme.cluster_border.as_str();
        let label_plate = if options.shoal {
            "rect.background"
        } else {
            "rect"
        };
        let native = typography_theme.native();
        let connector_width = native.map(|style| style.form.connector_width.to_string());
        let connector_width = connector_width.as_deref().unwrap_or("2.0");
        let (cluster_stroke_width, label_opacity) = if native.is_some() {
            (stroke_width.as_ref(), "1")
        } else {
            ("1px", "0.5")
        };

        let _ = write!(
            out,
            r#"#{}{{font-family:{};font-size:{}px;fill:{};}}"#,
            diagram_id, font_family, font_size_css, node_text_color
        );
        out.checkpoint()?;
        let _ = write!(
            out,
            r#"#{} .edge-thickness-normal{{stroke-width:{};}}#{} .edge-thickness-thick{{stroke-width:3.5px;}}#{} .edge-pattern-solid{{stroke-dasharray:0;}}#{} .edge-thickness-invisible{{stroke-width:0;fill:none;}}#{} .edge-pattern-dashed{{stroke-dasharray:3;}}#{} .edge-pattern-dotted{{stroke-dasharray:2;}}"#,
            diagram_id, stroke_width, diagram_id, diagram_id, diagram_id, diagram_id, diagram_id
        );
        out.checkpoint()?;
        if native.is_none() {
            super::palette::write_palette_css(out, diagram_id, theme, options)?;
        }
        let _ = write!(
            out,
            r#"#{} .label{{font-family:{};color:{};}}#{} p{{margin:0;}}#{} .label text,#{} span"#,
            diagram_id, font_family, node_text_color, diagram_id, diagram_id, diagram_id
        );
        // A paragraph in a Shoal node label inherits the resolved span's ink.
        if !options.shoal {
            let _ = write!(out, ",#{diagram_id} p");
        }
        let _ = write!(out, "{{fill:{node_text_color};color:{node_text_color};}}");
        if !options.shoal && native.is_some_and(|style| style.node_palette.is_some()) {
            let _ = write!(
                out,
                "#{diagram_id} .nodeLabel.merman-block-ordinal-ink p{{color:inherit;}}"
            );
        }
        out.checkpoint()?;
        let _ = write!(
            out,
            r#"#{} .cluster-label text{{fill:{};}}#{} .cluster-label span,#{} .cluster-label p{{color:{};}}"#,
            diagram_id, title_color, diagram_id, diagram_id, title_color
        );
        out.checkpoint()?;
        let _ = write!(
            out,
            r#"#{} .node rect,#{} .node circle,#{} .node ellipse,#{} .node polygon,#{} .node path{{fill:{};stroke:{};stroke-width:{};}}#{} .flowchart-label text{{text-anchor:middle;}}#{} .node .label{{text-align:center;}}#{} .node.clickable{{cursor:pointer;}}"#,
            diagram_id,
            diagram_id,
            diagram_id,
            diagram_id,
            diagram_id,
            main_bkg,
            node_border,
            stroke_width,
            diagram_id,
            diagram_id,
            diagram_id
        );
        out.checkpoint()?;
        let _ = write!(
            out,
            r#"#{} .arrowheadPath,#{} .arrowMarkerPath{{fill:{};stroke:{};}}#{} .edgePaths .path{{stroke:{};stroke-width:{connector_width}px;}}#{} .flowchart-link{{stroke:{};fill:none;}}"#,
            diagram_id,
            diagram_id,
            arrowhead_color,
            line_color,
            diagram_id,
            line_color,
            diagram_id,
            line_color
        );
        out.checkpoint()?;
        if let Some(style) = native {
            let connector = fmt(native_stroke_width(
                style.form.connector_width,
                BlockEdgeThickness::Normal,
            ));
            let thick = fmt(native_stroke_width(
                style.form.connector_width,
                BlockEdgeThickness::Thick,
            ));
            let weight = typography_theme
                .text_style()
                .font_weight
                .as_deref()
                .unwrap_or_default();
            let _ = write!(
                out,
                r#"#{diagram_id}{{font-weight:{weight};}}#{diagram_id} .flowchart-link{{stroke-width:{connector}px;}}#{diagram_id} .flowchart-link.edge-thickness-thick{{stroke-width:{thick}px;}}"#,
            );
            out.checkpoint()?;
        }
        let _ = write!(
            out,
            r#"#{} .edgeLabel{{background-color:{};text-align:center;}}#{} .edgeLabel p{{margin:0;padding:0;display:inline;}}#{} .edgeLabel {label_plate}{{opacity:{label_opacity};background-color:{};fill:{};}}#{} .labelBkg{{background-color:{}}}"#,
            diagram_id,
            edge_label_background,
            diagram_id,
            diagram_id,
            edge_label_background,
            edge_label_background,
            diagram_id,
            edge_label_background
        );
        out.checkpoint()?;
        let _ = write!(
            out,
            r#"#{} .node .cluster{{fill:{};stroke:{};stroke-width:{cluster_stroke_width};}}#{} .cluster text{{fill:{};}}#{} .cluster span,#{} .cluster p{{color:{};}}#{} .flowchartTitleText{{text-anchor:middle;font-size:18px;fill:{};}}"#,
            diagram_id,
            cluster_bkg,
            cluster_border,
            diagram_id,
            title_color,
            diagram_id,
            diagram_id,
            title_color,
            diagram_id,
            text_color,
        );
        let _ = write_mermaid_base_css_root_rule(out, diagram_id, &theme.root_font_family);
        out.checkpoint()?;
        write_block_class_css(
            out,
            diagram_id,
            theme,
            options.shoal || native.is_some(),
            options,
        )?;
        Ok(())
    }

    let diagram_id = options.diagram_id;
    let native = typography_theme.native();
    let native_paint = options.shoal || native.is_some();
    let marker_theme = typography_theme.edge_marker_theme();
    let palette_size = typography_theme.css_binding().palette.len();
    let look = DiagramLook::from_raw(Some(&typography_theme.css_binding().look));
    let edge_style = native.map(|style| style.form.edge_style);
    merman_render_core::require_rough_svg(
        "block",
        look.is_hand_drawn() || edge_style == Some(EdgeStyle::Sketch),
    )?;
    #[cfg(feature = "rough-svg")]
    let hand_drawn_shapes = native_paint && look.is_hand_drawn();
    #[cfg(feature = "rough-svg")]
    let hand_drawn_seed = operation_randomness(
        options.operation,
        typography_theme
            .css_binding()
            .hand_drawn_seed
            .unwrap_or(0.0),
        "render.block.roughjs",
    );
    let node_theme = typography_theme.css_binding();
    let surface_ink =
        if native_paint && !model.edges.is_empty() && !model.class_defs.contains_key("block") {
            let opaque =
                |ink: &str| literal_fill(ink).is_some_and(|color| color.channels()[3] == 255);
            typography_theme
                .surface_ink(options.canvas_background)
                .filter(|_| opaque(&node_theme.line_color))
                .map(|mut ink| {
                    ink.markers &= opaque(&node_theme.arrowhead_color);
                    ink
                })
        } else {
            None
        };
    let mut surface_layers = Vec::new();
    #[cfg(feature = "layout-shoal")]
    let default_node_ink = options
        .shoal
        .then(|| literal_fill(&node_theme.node_text_color))
        .flatten();
    #[cfg(feature = "layout-shoal")]
    let cutout_labels =
        options.shoal && typography_theme.transparent_edge_labels(options.canvas_background);
    #[cfg(not(feature = "layout-shoal"))]
    let cutout_labels = false;
    #[cfg(feature = "layout-shoal")]
    let canvas_caption = options
        .shoal
        .then(|| typography_theme.canvas_caption(options.canvas_background))
        .flatten();
    #[cfg(feature = "layout-shoal")]
    let caption_surfaces = cutout_labels || canvas_caption.is_some();
    #[cfg(not(feature = "layout-shoal"))]
    let caption_surfaces = false;
    let html_labels = node_theme.html_labels;
    #[cfg(feature = "rough-svg")]
    let node_fill_color = node_theme.main_bkg.as_str();
    #[cfg(feature = "rough-svg")]
    let node_stroke_color = node_theme.node_border.as_str();
    // RoughJS uses 1.3px as its default node stroke width in Mermaid's handDrawnShapeStyles.
    // Keep this independent from the configured CSS stroke width used by ordinary shapes.
    let node_stroke_width = native.map_or(1.3, |style| style.form.stroke_width as f32);

    let layout_bounds = layout.bounds.clone().unwrap_or(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 100.0,
        max_y: 100.0,
    });
    // Mermaid derives Block's root viewport from the rendered node group (`getBBox()`), not the
    // grid slots used during layout.  Use the shared shape geometry so circles, arrows, and
    // slanted shapes that extend beyond their slots remain inside the root viewBox.
    let legacy_rendered_bounds = || -> Result<_> {
        layout
            .shape_geometries
            .iter()
            .try_fold(None, |bounds: Option<_>, geometry| -> Result<_> {
                charge_polygon(geometry, 1, options.work_meter)?;
                let extents = geometry.rendered_extents();
                let mut bounds = bounds.unwrap_or(extents);
                union_block_bounds(&mut bounds, extents);
                Ok(Some(bounds))
            })
            .map(|bounds| {
                bounds.unwrap_or((
                    layout_bounds.min_x,
                    layout_bounds.min_y,
                    layout_bounds.max_x,
                    layout_bounds.max_y,
                ))
            })
    };

    let mut out = BoundedSvgOutput::new(options.work_meter);
    let mut root_chrome = root_svg::RootChrome::new(diagram_id, "block");
    root_chrome.dom.trailing_newline = false;
    let root_context = &options.viewport;
    let root_document = root_context.begin_document(
        &mut out,
        root_svg::DeferredRootSpec::responsive(),
        root_chrome,
    )?;
    prepared_labels.validate(model, layout, html_labels, options.work_meter)?;
    options
        .work_meter
        .charge_emit_work(layout.nodes.len().saturating_add(layout.edges.len()))?;
    let mut shape_geometries_by_id = std::collections::HashMap::new();
    shape_geometries_by_id
        .try_reserve(layout.shape_geometries.len())
        .map_err(super::super::allocation_failed)?;
    shape_geometries_by_id.extend(
        layout
            .shape_geometries
            .iter()
            .map(|shape| (shape.id.as_str(), shape)),
    );
    let mut edge_ids = std::collections::HashMap::new();
    if !options.shoal {
        edge_ids
            .try_reserve(layout.edges.len())
            .map_err(super::super::allocation_failed)?;
        edge_ids.extend(
            layout
                .edge_occurrences
                .iter()
                .zip(&layout.edges)
                .map(|(&index, edge)| (edge.id.as_str(), index)),
        );
    }
    let mut used_local_ids = HashSet::<Cow<'_, str>>::new();
    used_local_ids
        .try_reserve(layout.nodes.len().saturating_add(layout.edges.len()))
        .map_err(super::super::allocation_failed)?;
    let depth_style = native
        .filter(|style| !matches!(style.elevation, merman_theme_contract::v2::Elevation::Flat));
    let is_definition_id = |id: &str| {
        node_theme
            .look_defs
            .as_ref()
            .is_some_and(|defs| defs.defines_local_id(id, true))
            || (depth_style.is_some()
                && id
                    .strip_prefix("block-depth-")
                    .and_then(|id| id.split_once("-merman-depth-"))
                    .is_some_and(|(node, layer)| {
                        node.parse::<usize>()
                            .is_ok_and(|node| node < layout.nodes.len())
                            && layer.parse::<usize>().is_ok()
                    }))
    };
    options.checkpoint_emit()?;
    out.push_str("<style>");
    out.checkpoint()?;
    write_block_css(
        &mut XmlTextOutput::new(&mut out),
        diagram_id,
        typography_theme,
        cutout_labels,
        options,
    )?;
    out.push_str("</style><g/>");
    out.checkpoint()?;

    if let Some(look_defs) = &node_theme.look_defs {
        look_defs.write_shadow_defs(&mut out, diagram_id)?;
        if options.shoal && look_defs.uses_gradient() {
            out.push_str("<defs>");
            look_defs.write_gradient(&mut out, diagram_id)?;
            out.push_str("</defs>");
        } else {
            look_defs.write_gradient(&mut out, diagram_id)?;
        }
    }
    let mut used_markers = native_paint.then(Vec::new);
    if !native_paint {
        let mut base_edge_markers = String::new();
        markers::push_base_edge_markers(&mut base_edge_markers, diagram_id, "block");
        out.push_str(&base_edge_markers);
        options.checkpoint_emit()?;
    }

    out.push_str(r#"<g class="block">"#);
    out.checkpoint()?;

    // Only the Mermaid parity renderer needs the historical emitted-group scan.
    let legacy_bounds_start = (!native_paint).then(|| out.len());
    let mut viewport = if native_paint {
        BlockViewport::Paint(ViewportSolver::new(options.work_meter))
    } else {
        BlockViewport::Compatibility(legacy_rendered_bounds()?)
    };
    let mut legacy_marker_bounds: Option<(f64, f64, f64, f64)> = None;
    let mut has_rough_path = false;
    let mut has_rendered_edge = false;
    let css_stroke_width = node_theme.edge_stroke_width_px.map(f64::abs).unwrap_or(1.0);
    let default_node_stroke_width = typography_theme.default_node_stroke_width();

    if let Some(style) = depth_style {
        let mut depth_filters = merman_render_core::theme_svg::elevation::DepthFilters::default();
        for (index, geometry) in layout.shape_geometries.iter().enumerate() {
            options.checkpoint_emit()?;
            charge_polygon(geometry, 2, options.work_meter)?;
            let id = format!("{diagram_id}-block-depth-{index}");
            if let Some(bounds) = super::native::write_node_depth(
                &mut out,
                &mut depth_filters,
                style,
                &id,
                geometry,
                options,
            )? {
                viewport.include(bounds, 0.0)?;
            }
        }
    }

    let root = model.root.or_else(|| {
        model
            .blocks_flat
            .iter()
            .position(|node| node.id == "root" && node.block_type == "composite")
    });
    let mut next_ordinal = 0usize;
    for (node_index, ((&record, n), geometry)) in layout
        .node_records
        .iter()
        .zip(&layout.nodes)
        .zip(&layout.shape_geometries)
        .enumerate()
    {
        let ordinal = (Some(record) != root
            && !matches!(
                model.blocks_flat[record].block_type.as_str(),
                "composite" | "space"
            ))
        .then(|| {
            let slot = next_ordinal;
            next_ordinal += 1;
            slot
        });
        let node = BlockNodeSource::for_record(model, record, ordinal);
        let binding = node_bindings
            .get(node_index)
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing prepared Block terminal binding for `{}`", n.id),
            })?;
        let class_str = if node.classes.is_empty() {
            "default flowchart-label".to_owned()
        } else {
            format!("{} flowchart-label", node.classes.join(" "))
        };
        let base_box_style = if native.is_none()
            && matches!(node.block_type, "square" | "default" | "group" | "round")
        {
            &binding.classic_box_style
        } else {
            &binding.box_style
        };
        let palette = native
            .and_then(|style| style.node_palette.as_ref())
            .zip(node.ordinal);
        let ordinal_shell = palette.map(|(palette, slot)| {
            [
                palette.fill(slot).to_string(),
                palette.ink(slot).to_string(),
            ]
        });
        let node_box_style = ordinal_shell
            .as_ref()
            .map(|[fill, stroke]| format!("fill:{fill};stroke:{stroke};{base_box_style}"));
        let node_box_style = node_box_style.as_deref().unwrap_or(base_box_style);
        #[cfg(feature = "rough-svg")]
        let (node_fill_color, node_stroke_color) = ordinal_shell
            .as_ref()
            .map_or((node_fill_color, node_stroke_color), |[fill, stroke]| {
                (fill.as_str(), stroke.as_str())
            });
        let ordinal_ink = if let Some((palette, slot)) = palette
            && binding
                .surface_styles(node.classes, &model.class_defs, options.work_meter, true)?
                .is_some_and(|[fill, ..]| fill.is_none())
        {
            Some(palette.fill_ink(slot))
        } else {
            None
        };
        let ordinal_html = ordinal_ink
            .filter(|_| html_labels)
            .map(|ink| format!("color:{ink};{}", binding.text_style));
        let ordinal_svg = ordinal_ink
            .filter(|_| !html_labels)
            .map(|ink| format!("fill:{ink};{}", binding.svg_text_style));
        let node_text_style = ordinal_html.as_deref().unwrap_or(&binding.text_style);
        let node_svg_text_style = ordinal_svg.as_deref().unwrap_or(&binding.svg_text_style);
        let node_div_style_prefix = &binding.div_style_prefix;
        #[cfg(feature = "layout-shoal")]
        let (adaptive_html, adaptive_svg);
        #[cfg(feature = "layout-shoal")]
        let (node_text_style, node_svg_text_style) = if let Some(ink) = default_node_ink {
            let ink =
                binding.adaptive_ink(ink, node.classes, &model.class_defs, options.work_meter)?;
            if html_labels {
                adaptive_html = text_ink_style(node_text_style, ink, true);
                (adaptive_html.as_ref(), node_svg_text_style)
            } else {
                adaptive_svg = text_ink_style(node_svg_text_style, ink, false);
                (node_text_style, adaptive_svg.as_ref())
            }
        } else {
            (node_text_style, node_svg_text_style)
        };

        if (surface_ink.is_some() || caption_surfaces)
            && let Some(surface) = CompositeSurface::prepare(
                geometry,
                &node,
                binding,
                &model.class_defs,
                node_theme,
                options.work_meter,
            )?
        {
            surface_layers
                .try_reserve(1)
                .map_err(|_| Error::LayoutAllocationFailed { backend: "block" })?;
            surface_layers.push(surface);
        }
        options.work_meter.charge_emit_work(n.id.len())?;
        let node_id = if options.shoal {
            Cow::Borrowed(n.id.as_str())
        } else {
            serialized_local_id(&n.id)?
        };
        let rename = !options.shoal
            && (!std::ptr::eq(shape_geometries_by_id[n.id.as_str()], geometry)
                || is_definition_id(&node_id)
                || used_local_ids.contains(node_id.as_ref()));
        let local_id = if options.shoal {
            Cow::Owned(format!("block-node-{node_index}"))
        } else if rename {
            Cow::Owned(available_local_svg_id(
                format!("block-node-{node_index}"),
                shape_geometries_by_id
                    .len()
                    .saturating_add(layout.edges.len()),
                |id| {
                    used_local_ids.contains(id)
                        || is_definition_id(id)
                        || shape_geometries_by_id.contains_key(id)
                        || id
                            .strip_prefix(diagram_id.semantic_str())
                            .and_then(|suffix| suffix.strip_prefix('-'))
                            .is_some_and(|edge_id| edge_ids.contains_key(edge_id))
                },
                options.work_meter,
            )?)
        } else {
            node_id
        };
        let mut id_attr = format!(r#" id="{}""#, escape_attr(&dom_id(diagram_id, &local_id)));
        used_local_ids.insert(local_id);
        if options.shoal || rename {
            let _ = write!(
                id_attr,
                r#" data-et="node" data-id="{}""#,
                escape_attr(&n.id)
            );
        }
        options.checkpoint_emit()?;
        let _ = write!(
            &mut out,
            r#"<g class="node {}"{} transform="translate({}, {})" data-look="{}""#,
            escape_attr(&class_str),
            id_attr,
            fmt(geometry.allocated.x),
            fmt(geometry.allocated.y),
            escape_attr(look.as_str())
        );
        if options.shoal && matches!(geometry.boundary, BlockShapeBoundary::Stadium { .. }) {
            out.push_str(r#" data-merman-shape="stadium""#);
        }
        if palette_size > 0
            && let Some(index) = node.color_index
        {
            let _ = write!(out, r#" data-color-id="color-{}""#, index % palette_size);
        }
        if options.shoal && node.block_type == "block_arrow" {
            out.push_str(r#" stroke-linejoin="round""#);
        }
        out.push('>');

        #[cfg(feature = "rough-svg")]
        let sketch = if hand_drawn_shapes {
            charge_polygon(geometry, 2, options.work_meter)?;
            super::native::hand_drawn_shape_path(geometry, &hand_drawn_seed, options)?
        } else {
            None
        };
        if native_paint {
            charge_polygon(geometry, 1, options.work_meter)?;
            let (x0, y0, x1, y1) = geometry.rendered_extents();
            let body = Rect::new(x0, y0, x1, y1);
            #[cfg(feature = "rough-svg")]
            let body = if let Some(rough) = &sketch {
                let bounds = rough.bounds;
                body.union(Rect::new(
                    geometry.allocated.x + bounds.min_x,
                    geometry.allocated.y + bounds.min_y,
                    geometry.allocated.x + bounds.max_x,
                    geometry.allocated.y + bounds.max_y,
                ))
            } else {
                body
            };
            let default_stroke = if native.is_none()
                && matches!(
                    geometry.boundary,
                    BlockShapeBoundary::Rectangle {
                        kind: BlockRectangleKind::Composite,
                        ..
                    }
                ) {
                1.0
            } else {
                default_node_stroke_width
            };
            let stroke = typography_theme
                .authored_node_stroke_width(&model.blocks_flat[record])
                .unwrap_or(default_stroke);
            viewport.include(body, stroke / 2.0)?;
        }
        match &geometry.boundary {
            #[cfg(feature = "rough-svg")]
            boundary if let Some(rough) = &sketch => {
                let class = match boundary {
                    BlockShapeBoundary::Rectangle {
                        kind: BlockRectangleKind::Composite,
                        ..
                    } => "basic cluster composite label-container",
                    _ => "basic label-container outer-path",
                };
                let _ = write!(
                    out,
                    r#"<path d="{}" class="{class}" style="{}"/>"#,
                    escape_attr(&rough.d),
                    escape_attr(node_box_style),
                );
            }
            BlockShapeBoundary::Rectangle {
                width,
                height,
                radius,
                kind,
            } => {
                let class = match kind {
                    BlockRectangleKind::Basic => "basic label-container",
                    BlockRectangleKind::Composite => "basic cluster composite label-container",
                };
                let _ = write!(
                    &mut out,
                    r#"<rect class="{}" rx="{}" ry="{}" style="{}" x="{}" y="{}" width="{}" height="{}"/>"#,
                    class,
                    fmt(*radius),
                    fmt(*radius),
                    escape_attr(node_box_style),
                    fmt(-width / 2.0),
                    fmt(-height / 2.0),
                    fmt(*width),
                    fmt(*height)
                );
            }
            BlockShapeBoundary::Circle { radius, .. } => {
                let _ = write!(
                    &mut out,
                    r#"<circle class="basic label-container" style="{}" r="{}" cx="0" cy="0"/>"#,
                    escape_attr(node_box_style),
                    fmt(*radius),
                );
            }
            BlockShapeBoundary::DoubleCircle {
                outer_radius,
                inner_radius,
                ..
            } => {
                let circle_style = if native_paint {
                    let mut style = String::new();
                    merman_render_core::mermaid_style::visit_parsed_style_declarations(
                        node_box_style,
                        |decl| {
                            if decl.property() != "opacity" {
                                let _ = write!(
                                    style,
                                    "{}:{};",
                                    decl.property_source(),
                                    decl.source_value()
                                );
                            }
                        },
                    );
                    Cow::Owned(style)
                } else {
                    Cow::Borrowed(node_box_style)
                };
                let circle_style = escape_attr(&circle_style);
                let _ = write!(
                    &mut out,
                    r#"<g class="basic label-container" style="{}"><circle class="outer-circle" style="{}" r="{}" cx="0" cy="0"/><circle class="inner-circle" style="{}" r="{}" cx="0" cy="0"/></g>"#,
                    escape_attr(node_box_style),
                    circle_style,
                    fmt(*outer_radius),
                    circle_style,
                    fmt(*inner_radius),
                );
            }
            BlockShapeBoundary::Stadium { width, height } if native_paint && width < height => {
                let _ = write!(
                    out,
                    r#"<ellipse class="basic label-container" style="{}" cx="0" cy="0" rx="{}" ry="{}"/>"#,
                    escape_attr(node_box_style),
                    fmt(width / 2.0),
                    fmt(height / 2.0),
                );
            }
            BlockShapeBoundary::Stadium { width, height } => {
                let rough_emitted = if native_paint {
                    false
                } else {
                    #[cfg(not(feature = "rough-svg"))]
                    return Err(merman_render_core::missing_rough_svg_capability("block"));
                    #[cfg(feature = "rough-svg")]
                    {
                        let points = block_stadium_points(*width, *height);
                        let path_data = closed_path_d_from_points(
                            &points
                                .iter()
                                .map(|point| (point.x, point.y))
                                .collect::<Vec<_>>(),
                        );
                        emit_rough_paths(
                            &mut out,
                            &path_data,
                            RoughPathRenderOptions {
                                style: &binding.box_style,
                                fill: node_fill_color,
                                stroke: node_stroke_color,
                                stroke_width: node_stroke_width,
                                randomness: &hand_drawn_seed,
                                transform: None,
                            },
                            options.work_meter,
                        )
                    }
                };
                if rough_emitted {
                    has_rough_path = true;
                } else {
                    let radius = height / 2.0;
                    let _ = write!(
                        &mut out,
                        r#"<rect class="basic label-container" style="{}" x="{}" y="{}" width="{}" height="{}" rx="{}" ry="{}"/>"#,
                        escape_attr(node_box_style),
                        fmt(-width / 2.0),
                        fmt(-height / 2.0),
                        fmt(*width),
                        fmt(*height),
                        fmt(radius),
                        fmt(radius)
                    );
                }
            }
            BlockShapeBoundary::Cylinder {
                width,
                body_height,
                radius_x,
                radius_y,
            } => {
                let _ = write!(
                    &mut out,
                    r#"<path d="{}" class="basic label-container outer-path" style="{}" transform="translate({}, {})"/>"#,
                    super::native::cylinder_path(*width, *body_height, *radius_x, *radius_y),
                    escape_attr(node_box_style),
                    fmt(-width / 2.0),
                    fmt(-(body_height / 2.0 + radius_y))
                );
            }
            BlockShapeBoundary::Polygon {
                points,
                translation,
            } => {
                let odd_shape =
                    !native_paint && matches!(node.block_type, "odd" | "rect_left_inv_arrow");
                charge_polygon(geometry, 1 + usize::from(odd_shape), options.work_meter)?;
                let rough_emitted = if odd_shape {
                    #[cfg(not(feature = "rough-svg"))]
                    return Err(merman_render_core::missing_rough_svg_capability("block"));
                    #[cfg(feature = "rough-svg")]
                    {
                        let mut points_as_tuples = super::super::try_vec(points.len())?;
                        points_as_tuples.extend(points.iter().map(|point| (point.x, point.y)));
                        let path_data = closed_path_d_from_points(&points_as_tuples);
                        emit_rough_paths(
                            &mut out,
                            &path_data,
                            RoughPathRenderOptions {
                                style: &binding.box_style,
                                fill: node_fill_color,
                                stroke: node_stroke_color,
                                stroke_width: node_stroke_width,
                                randomness: &hand_drawn_seed,
                                transform: Some((translation.x, translation.y)),
                            },
                            options.work_meter,
                        )
                    }
                } else {
                    false
                };
                if rough_emitted {
                    has_rough_path = true;
                    // The odd shape is always emitted through RoughJS in Mermaid 11.17.2,
                    // including the default look (roughness is simply zero there).
                } else {
                    out.push_str(r#"<polygon points=""#);
                    for (index, point) in points.iter().enumerate() {
                        if index > 0 {
                            out.push(' ');
                        }
                        let _ = write!(&mut out, "{},{}", fmt(point.x), fmt(point.y));
                    }
                    let _ = write!(
                        &mut out,
                        r#"" class="label-container" style="{}" transform="translate({},{})"/>"#,
                        escape_attr(node_box_style),
                        fmt(translation.x),
                        fmt(translation.y)
                    );
                }
            }
        }
        out.checkpoint()?;
        let label = decode_block_label_html(node.label);
        let prepared_label = prepared_labels.node_label(record);
        let label_effectively_empty =
            node.label.is_empty() || block_label_is_effectively_empty(&label);
        let (label_tx, label_ty, label_w, label_h) = if label_effectively_empty {
            (0.0, 0.0, 0.0, 0.0)
        } else {
            let label_w = n.label_width.unwrap_or(0.0).max(0.0);
            let label_h = n.label_height.unwrap_or(0.0).max(0.0);
            let offset = geometry.label_offset(
                node.block_type,
                label_h,
                options.shoal.then(|| typography_theme.padding()),
            );
            (
                offset.x - label_w / 2.0,
                offset.y - label_h / 2.0,
                label_w,
                label_h,
            )
        };
        if label_w > 0.0 && label_h > 0.0 {
            viewport.include(
                Rect::new(
                    geometry.allocated.x + label_tx,
                    geometry.allocated.y + label_ty,
                    geometry.allocated.x + label_tx + label_w,
                    geometry.allocated.y + label_ty + label_h,
                ),
                0.0,
            )?;
        }
        if html_labels {
            let ink_class = if ordinal_html.is_some() && !options.shoal {
                " merman-block-ordinal-ink"
            } else {
                ""
            };
            let span_style_attr = if node_text_style.is_empty() {
                String::new()
            } else {
                format!(r#" style="{}""#, escape_attr(node_text_style))
            };
            let label_markup = prepared_label.xhtml().ok_or_else(|| Error::InvalidModel {
                message: format!("missing prepared Block HTML label for node `{}`", n.id),
            })?;
            let _ = write!(
                &mut out,
                r#"<g class="label" style="{}" transform="translate({}, {})"><rect/><foreignObject width="{}" height="{}"><div xmlns="http://www.w3.org/1999/xhtml" style="{}display: table-cell; white-space: nowrap; line-height: 1.5;"><span class="nodeLabel{ink_class}"{}>{}</span></div></foreignObject></g>"#,
                escape_attr(node_text_style),
                fmt(label_tx),
                fmt(label_ty),
                fmt(label_w),
                fmt(label_h),
                escape_attr(node_div_style_prefix),
                span_style_attr,
                label_markup
            );
        } else {
            let label_text = flowchart_non_markdown_svg_plain_text(&label);
            let _ = write!(
                &mut out,
                r#"<g class="label" style="{}" transform="translate({}, {})"><rect/>"#,
                escape_attr(node_text_style),
                fmt(label_tx + label_w / 2.0),
                fmt(label_ty),
            );
            let _ = label::write_svg_text_centered_with_style(
                &mut out,
                &label_text,
                node_svg_text_style,
            );
            out.push_str("</g>");
        }

        out.checkpoint()?;
        out.push_str("</g>");
        out.checkpoint()?;
    }

    let mut composite_surfaces = if let Some(ink) = surface_ink {
        CompositeSurfaces::prepare(&surface_layers, ink.canvas, options.work_meter)?
    } else {
        None
    };
    #[cfg(feature = "layout-shoal")]
    let cutouts = if caption_surfaces {
        options.work_meter.charge_emit_work(layout.edges.len())?;
        Some(cutout::CaptionCutouts::new(
            layout
                .edge_occurrences
                .iter()
                .zip(&layout.edges)
                .filter_map(|(&occurrence, layout_edge)| {
                    let edge = &model.edges[occurrence];
                    let label = layout_edge.label.as_ref()?;
                    let rect =
                        Rect::from_center_size((label.x, label.y), (label.width, label.height));
                    (!edge.label.trim().is_empty() && rect.is_finite() && rect.area() > 0.0)
                        .then(|| canvas_caption.map_or(rect, |_| canvas_caption_footprint(rect)))
                }),
            options.work_meter,
        )?)
    } else {
        None
    };
    for (&edge_index, le) in layout.edge_occurrences.iter().zip(&layout.edges) {
        let e = &model.edges[edge_index];
        let fallback_points;
        let fallback_d;
        let route = edge_routes.edges.get(edge_index).and_then(Option::as_ref);
        let mut marker_references = [
            BaseEdgeMarkerKind::from_arrow(e.arrow_type_start.as_deref(), true),
            BaseEdgeMarkerKind::from_arrow(e.arrow_type_end.as_deref(), false),
        ]
        .map(|kind| kind.map(|kind| BlockMarkerReference::new(kind, e.thickness, marker_theme)));
        let (d, points, marker_positions, mut path_bounds) = 'geometry: {
            if let Some(route) = route {
                let b = &route.bounds;
                break 'geometry (
                    route.path.as_str(),
                    le.points.as_slice(),
                    [Some(&route.marker_refs[0]), Some(&route.marker_refs[1])],
                    Some(Rect::new(b.min_x, b.min_y, b.max_x, b.max_y)),
                );
            }
            fallback_points = block_render_marked_edge_points(
                e,
                le,
                &shape_geometries_by_id,
                edge_style,
                marker_theme,
            );
            for (marker, suppressed) in marker_references
                .iter_mut()
                .zip(fallback_points.suppressed_markers)
            {
                if suppressed {
                    *marker = None;
                }
            }
            let (d, bounds) = match edge_style {
                None | Some(EdgeStyle::Curved) => {
                    curve::curve_basis_path_d_and_bounds(&fallback_points.rendered_points)
                }
                Some(EdgeStyle::Straight | EdgeStyle::Orthogonal | EdgeStyle::Sketch) => {
                    curve::curve_linear_path_d_and_bounds(&fallback_points.rendered_points)
                }
            };
            fallback_d = d;
            (
                fallback_d.as_str(),
                fallback_points.data_points.as_slice(),
                [
                    fallback_points.rendered_points.first(),
                    fallback_points.rendered_points.last(),
                ],
                bounds.map(|b| Rect::new(b.min_x, b.min_y, b.max_x, b.max_y)),
            )
        };
        if native_paint && d.is_empty() {
            marker_references = [None; 2];
        }
        #[cfg(feature = "rough-svg")]
        let sketch =
            edge_style == Some(EdgeStyle::Sketch) || (hand_drawn_shapes && route.is_some());
        #[cfg(feature = "rough-svg")]
        let rough_d = if sketch && points.len() >= 2 && !d.is_empty() {
            let markers = route.map_or_else(
                || {
                    let [start, end] = [true, false].map(|start| {
                        marker_references[usize::from(!start)]
                            .and_then(|_| BlockEdgeMarkerGeometry::for_edge(e, start, marker_theme))
                            .map(|geometry| geometry.routing)
                            .unwrap_or_default()
                    });
                    (start, end)
                },
                |route| route.markers,
            );
            let element = options.shoal.then(|| {
                element_randomness(
                    &hand_drawn_seed,
                    "block.edge",
                    (edge_index as u64).to_le_bytes(),
                )
            });
            let randomness = element.as_ref().unwrap_or(&hand_drawn_seed);
            Some(if cfg!(feature = "layout-shoal") && options.shoal {
                constrained_rough_edge_path_in_corridor(
                    d,
                    markers,
                    options.work_meter,
                    randomness,
                    SHOAL_ROUGH_SHAFT_OUTSET,
                )?
            } else {
                constrained_rough_edge_path(d, markers, options.work_meter, randomness)?
            })
        } else {
            None
        };
        #[cfg(not(feature = "rough-svg"))]
        let rough_d: Option<String> = None;
        #[cfg(feature = "rough-svg")]
        let centerline = (options.shoal && rough_d.is_some()).then_some(d);
        let d = rough_d.as_deref().unwrap_or(d);
        let marker_specs =
            marker_references.map(|marker| marker.and_then(|marker| marker.spec(marker_theme)));
        let stroke_width = match native {
            Some(style) => native_stroke_width(style.form.connector_width, e.thickness),
            None if e.thickness == BlockEdgeThickness::Thick => 3.5,
            None => css_stroke_width,
        };
        let canonical_markers = marker_specs.iter().any(Option::is_some);
        let use_painted_bounds = rough_d.is_some() || canonical_markers;
        let sample_shaft = if let Some(surfaces) = &composite_surfaces {
            options.work_meter.charge_emit_work(1)?;
            let outset = stroke_width / 2.0;
            outset > 0.0
                && path_bounds.is_some_and(|bounds| {
                    surfaces.near_authored_surface(bounds.inflate(outset, outset))
                })
        } else {
            false
        };
        #[cfg(feature = "layout-shoal")]
        let recorded = if rough_d.is_none() && route.is_some() {
            edge_routes
                .shafts
                .get(edge_index)
                .map_or(&[][..], Vec::as_slice)
        } else {
            &[]
        };
        #[cfg(not(feature = "layout-shoal"))]
        let recorded = &[] as &[kurbo::PathSeg];
        #[cfg(feature = "layout-shoal")]
        let needs_cutout_shaft = cutouts.as_ref().is_some_and(|cutouts| !cutouts.is_empty());
        #[cfg(not(feature = "layout-shoal"))]
        let needs_cutout_shaft = false;
        let shaft = if use_painted_bounds
            || (sample_shaft && !d.is_empty())
            || (needs_cutout_shaft && !recorded.is_empty())
        {
            Some(
                PaintedShaft::prepare(d, recorded, options.work_meter)?.ok_or_else(|| {
                    Error::InvalidModel {
                        message: format!("invalid painted Block shaft geometry for `{}`", e.id),
                    }
                })?,
            )
        } else {
            None
        };
        if use_painted_bounds && let Some(shaft) = &shaft {
            path_bounds = shaft.bounds(options.work_meter)?;
        }
        let shaft_ink = if (sample_shaft || rough_d.is_some() && stroke_width > 0.0)
            && let (Some(surfaces), Some(bounds), Some(shaft)) =
                (&mut composite_surfaces, path_bounds, &shaft)
        {
            let outset = stroke_width / 2.0;
            surfaces.ink(
                &node_theme.line_color,
                bounds.inflate(outset, outset),
                |rect| shaft.touches(rect, outset, options.work_meter),
            )?
        } else {
            None
        };
        let stroke = shaft_ink
            .map(|(color, _)| color)
            .filter(|&color| color != node_theme.line_color);
        let shaft_outline = shaft_ink.and_then(|(_, outline)| outline);
        let shaft_outset = stroke_width / 2.0 + shaft_outline.map_or(0.0, |_| CASING_OUTSET);
        if let Some(b) = path_bounds {
            viewport.include(b, shaft_outset)?;
        }
        let contacts = if canonical_markers && let Some(shaft) = &shaft {
            shaft.contacts(options.work_meter)?
        } else {
            [None; 2]
        };
        let mut marker_rects = [None; 2];
        for (slot, rect) in marker_rects.iter_mut().enumerate() {
            let Some(marker) = marker_references[slot] else {
                continue;
            };
            let spec = marker_specs[slot];
            let contact = contacts[slot];
            *rect = if let Some(spec) = spec {
                contact.and_then(|contact| marker.bounds(spec, contact))
            } else {
                marker_positions[slot].and_then(|point| marker.legacy_bounds(point))
            };
            if spec.is_some() && rect.is_none() {
                marker_references[slot] = None;
            }
            if surface_ink.is_some_and(|ink| ink.markers)
                && let Some(surfaces) = &mut composite_surfaces
                && let Some(bounds) = *rect
            {
                let survey_bounds = spec.zip(contact).and_then(|(spec, contact)| {
                    canonical_bounds(spec, contrast_casing(spec), contact)
                });
                if let Some((color, outline)) = surfaces.ink(
                    &node_theme.arrowhead_color,
                    survey_bounds.unwrap_or(bounds),
                    |_| Ok(true),
                )? && let Some(color) = literal_fill(color)
                {
                    let marker = marker.with_ink(color, outline);
                    marker_references[slot] = Some(marker);
                    *rect = spec
                        .zip(contact)
                        .and_then(|(spec, contact)| marker.bounds(spec, contact))
                        .or(*rect);
                }
            }
        }
        for rect in marker_rects.iter().flatten() {
            if native_paint {
                viewport.include(*rect, 0.0)?;
            } else {
                let extents = (rect.x0, rect.y0, rect.x1, rect.y1);
                union_block_bounds(legacy_marker_bounds.get_or_insert(extents), extents);
            }
        }
        has_rendered_edge |= !points.is_empty();
        let data_points =
            base64::engine::general_purpose::STANDARD.encode(json_stringify_points(points));
        let thickness = e.thickness.as_str();
        let pattern = e.pattern.as_str();
        let classic_id = if !options.shoal && edge_ids.get(e.id.as_str()) == Some(&edge_index) {
            options
                .work_meter
                .charge_emit_work(e.id.len().saturating_add(diagram_id.semantic_str().len()))?;
            Some(dom_id(diagram_id, &serialized_local_id(&e.id)?))
        } else {
            None
        };
        let is_occupied = |id: &str| used_local_ids.contains(id) || is_definition_id(id);
        let local_id = if let Some(id) = &classic_id {
            (!is_occupied(id))
                .then(|| super::super::try_string(id))
                .transpose()?
        } else {
            None
        };
        let local_id = match local_id {
            Some(id) => id,
            None => available_local_svg_id(
                format!("block-edge-{edge_index}"),
                used_local_ids.len(),
                is_occupied,
                options.work_meter,
            )?,
        };
        let path_id = dom_id(diagram_id, &local_id);
        let data_id = classic_id.map_or(Cow::Borrowed(e.id.as_str()), Cow::Owned);
        #[cfg(feature = "layout-shoal")]
        let (cutout_id, shaft_markers, separate_markers) = {
            let mut shaft_markers = marker_references;
            let mut separate_markers = [None; 2];
            let cutout_id = if let (Some(mut paint_bounds), Some(cutouts)) = (path_bounds, &cutouts)
            {
                // Include the stroke at joins, up to the default SVG miter limit of four half-widths.
                let outset = stroke_width * 2.0 + 1.0;
                let holes = if cutouts.is_empty() {
                    Vec::new()
                } else if let Some(shaft) = &shaft {
                    cutouts.segment_holes(shaft.segments(), outset, options.work_meter)?
                } else {
                    cutouts.shaft_holes(d, paint_bounds, outset, Vec2::ZERO, options.work_meter)?
                };
                for (end, rect) in marker_rects.into_iter().enumerate() {
                    if let Some(rect) = rect {
                        options.work_meter.charge_emit_work(holes.len())?;
                        if holes.iter().any(|gap| gap.intersect(rect).area() > 0.0) {
                            // SVG clips attached markers together with their shaft. Paint this marker
                            // on an unpainted copy so the hole can cover the full caption.
                            separate_markers[end] = shaft_markers[end].take();
                        } else {
                            paint_bounds = paint_bounds.union(rect);
                        }
                    }
                }
                if holes.is_empty() {
                    None
                } else {
                    let cutout_name = available_local_svg_id(
                        format!("{local_id}-label-cutout"),
                        used_local_ids.len(),
                        |id| used_local_ids.contains(id) || is_definition_id(id),
                        options.work_meter,
                    )?;
                    let id = dom_id(diagram_id, &cutout_name);
                    cutout::write_defs(
                        &mut out,
                        &id,
                        paint_bounds,
                        outset,
                        &holes,
                        options.work_meter,
                    )?;
                    used_local_ids
                        .try_reserve(2)
                        .map_err(super::super::allocation_failed)?;
                    used_local_ids.insert(Cow::Owned(cutout_name));
                    Some(id)
                }
            } else {
                None
            };
            (cutout_id, shaft_markers, separate_markers)
        };
        #[cfg(not(feature = "layout-shoal"))]
        let shaft_markers = marker_references;
        used_local_ids.insert(Cow::Owned(local_id));
        if let Some(color) = shaft_outline {
            options.work_meter.charge_emit_work(d.len().div_ceil(16))?;
            let _ = write!(
                &mut out,
                r#"<path class="merman-block-edge-casing edge-pattern-{pattern}" aria-hidden="true" pointer-events="none" fill="none" stroke="{color}" stroke-width="{}" stroke-linejoin="round" d="{}""#,
                fmt(2.0 * shaft_outset),
                escape_attr(d),
            );
            #[cfg(feature = "layout-shoal")]
            if let Some(id) = cutout_id.as_deref() {
                cutout::write_reference(&mut out, id);
            }
            out.push_str("/>");
            out.checkpoint()?;
        }
        let _ = write!(
            &mut out,
            r#"<path d="{}" id="{}" class="edge-thickness-{} edge-pattern-{}"#,
            escape_attr(d),
            escape_attr(&path_id),
            thickness,
            pattern,
        );
        if options.shoal {
            out.push_str(r#" flowchart-link""#);
            if let Some(stroke) = stroke {
                let _ = write!(&mut out, r#" style="stroke:{};""#, escape_attr(stroke));
            }
        } else {
            let _ = write!(
                &mut out,
                r#" edge-thickness-{thickness} edge-pattern-{pattern} flowchart-link LS-a1 LE-b1" style="undefined;;;undefined"#
            );
            if let Some(stroke) = stroke {
                let _ = write!(&mut out, ";stroke:{};", escape_attr(stroke));
            }
            out.push('"');
        }
        out.push_str(r#" data-edge="true" data-et="edge" data-id=""#);
        escape_attr_into(&mut out, &data_id);
        let _ = write!(&mut out, r#"" data-points="{data_points}""#);
        #[cfg(feature = "rough-svg")]
        let _ = write!(
            &mut out,
            "{}",
            merman_render_core::rough_svg::RoughCenterlineAttribute(centerline)
        );

        write_marker_references(&mut out, diagram_id, shaft_markers, &mut used_markers);
        #[cfg(feature = "layout-shoal")]
        if let Some(id) = cutout_id.as_deref() {
            cutout::write_reference(&mut out, id);
        }
        options.checkpoint_emit()?;
        out.push_str("/>");
        #[cfg(feature = "layout-shoal")]
        if separate_markers.iter().any(Option::is_some) {
            cutout::open_marker_carrier(&mut out, d, options.work_meter)?;
            write_marker_references(&mut out, diagram_id, separate_markers, &mut used_markers);
            out.push_str("/>");
        }
        out.checkpoint()?;
    }

    for (&edge_index, le) in layout.edge_occurrences.iter().zip(&layout.edges) {
        let e = &model.edges[edge_index];
        let Some(lbl) = le.label.as_ref().filter(|_| !e.label.trim().is_empty()) else {
            continue;
        };
        let prepared_label = prepared_labels.edge_label(edge_index);
        let label_bounds = Rect::from_center_size((0.0, 0.0), (lbl.width, lbl.height));
        #[cfg(feature = "layout-shoal")]
        let footprint =
            canvas_caption.map_or(label_bounds, |_| canvas_caption_footprint(label_bounds));
        #[cfg(not(feature = "layout-shoal"))]
        let footprint = label_bounds;
        let (x, y) = (lbl.x, lbl.y);
        viewport.include(
            Rect::new(
                x + footprint.x0,
                y + footprint.y0,
                x + footprint.x1,
                y + footprint.y1,
            ),
            0.0,
        )?;
        let _ = write!(
            &mut out,
            r#"<g class="edgeLabel" transform="translate({}, {})">"#,
            fmt(x),
            fmt(y),
        );
        #[cfg(feature = "layout-shoal")]
        let backdrop = if caption_surfaces && !surface_layers.is_empty() {
            CompositeSurface::caption_backdrop(
                &surface_layers,
                Point::new(x, y),
                options
                    .canvas_background
                    .or_else(|| surface_ink.map(|ink| ink.canvas))
                    .unwrap_or(Color::TRANSPARENT),
                options.work_meter,
            )?
        } else {
            None
        };
        #[cfg(feature = "layout-shoal")]
        let backplate = canvas_caption
            .map(|backplate| backdrop.map_or(backplate, |surface| backplate.with_surface(surface)));
        #[cfg(feature = "layout-shoal")]
        if let Some(backplate) = backplate {
            let _ = backplate.write_footprint(&mut out, footprint, "merman-edge-label-background");
        }
        #[cfg(feature = "layout-shoal")]
        let caption_ink = (!model.class_defs.contains_key("block"))
            .then(|| literal_fill(&node_theme.node_text_color))
            .flatten()
            .and_then(|ink| {
                let backdrop = backdrop?;
                adaptive_text_ink(
                    backplate.map_or(backdrop, |plate| plate.text_backdrop(ink)),
                    ink,
                )
            });
        #[cfg(not(feature = "layout-shoal"))]
        let caption_ink: Option<&str> = None;

        if html_labels {
            let _ = write!(
                &mut out,
                r#"<g class="label" data-id="{}" transform="translate({}, {})"><foreignObject width="{}" height="{}"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg" style="display: table-cell; white-space: nowrap; line-height: 1.5; max-width: 200px; text-align: center;"><span class="edgeLabel""#,
                escape_attr(&e.id),
                fmt(-lbl.width / 2.0),
                fmt(-lbl.height / 2.0),
                fmt(lbl.width),
                fmt(lbl.height)
            );
            if let Some(ink) = caption_ink {
                let _ = write!(&mut out, r#" style="color:{ink} !important""#);
            }
            out.push('>');
            out.push_str(prepared_label.xhtml().ok_or_else(|| Error::InvalidModel {
                message: format!("missing prepared Block HTML label for edge `{}`", e.id),
            })?);
            out.push_str("</span></div></foreignObject></g></g>");
        } else {
            let label_text =
                flowchart_non_markdown_svg_plain_text(&decode_block_label_html(&e.label));
            options
                .work_meter
                .charge_emit_work(1usize.saturating_add(label_text.len().div_ceil(64)))?;
            let text_y = options
                .text_measurer
                .measure_svg_create_text_bbox_y_offset_px(
                    &label_text,
                    &prepared_label.typography.style,
                );
            let padding = SVG_EDGE_LABEL_BACKGROUND_PADDING;
            let text_width = (lbl.width - 2.0 * padding).max(0.0);
            let text_height = (lbl.height - 2.0 * padding).max(0.0);
            let _ = write!(
                &mut out,
                r#"<g class="label" data-id="{}" transform="translate(0, {})"><rect class="background" style="stroke: none" x="{}" y="{}" width="{}" height="{}"/>"#,
                escape_attr(&e.id),
                fmt(-text_y - text_height / 2.0),
                fmt(-text_width / 2.0 - padding),
                fmt(text_y - padding),
                fmt(lbl.width),
                fmt(lbl.height),
            );
            if let Some(ink) = caption_ink {
                let style = format!("fill:{ink} !important");
                let _ = label::write_svg_text_centered_with_style(&mut out, &label_text, &style);
            } else {
                label::write_svg_text_centered(&mut out, &label_text, true);
            }
            out.push_str("</g></g>");
        }
        out.checkpoint()?;
    }

    let bounds_scan_end = out.len();
    if let Some(markers) = used_markers {
        out.push_str("</g>");
        write_marker_definitions(
            &mut out,
            diagram_id,
            markers,
            marker_theme,
            &node_theme.arrowhead_color,
            native.is_some(),
        )?;
        out.push_str("</svg>\n");
    } else {
        out.push_str("</g></svg>\n");
    }
    options.checkpoint_emit()?;
    let final_bounds = match viewport {
        BlockViewport::Paint(viewport) => {
            let b = viewport.into_bounds().unwrap_or(layout_bounds);
            (b.min_x, b.min_y, b.max_x, b.max_y)
        }
        BlockViewport::Compatibility(mut bounds) => {
            let start = legacy_bounds_start.expect("compatibility scan range");
            let visible = &out.as_str()[start..bounds_scan_end];
            options
                .work_meter
                .charge_emit_work(visible.len().div_ceil(16))?;
            if let Some(emitted) = svg_emitted_bounds_from_svg(visible) {
                union_block_bounds(
                    &mut bounds,
                    (emitted.min_x, emitted.min_y, emitted.max_x, emitted.max_y),
                );
            }
            options.checkpoint_emit()?;
            if let Some(markers) = legacy_marker_bounds {
                union_block_bounds(&mut bounds, markers);
            }
            // Mirror the historical expansion applied to Mermaid's geometric bbox.
            let ordinary_outset = if has_rendered_edge || !layout.shape_geometries.is_empty() {
                css_stroke_width / 2.0
            } else {
                0.0
            };
            let rough_outset = if has_rough_path {
                f64::from(node_stroke_width) / 2.0
            } else {
                0.0
            };
            let outset = ordinary_outset.max(rough_outset);
            if outset.is_finite() && outset > 0.0 {
                bounds.0 -= outset;
                bounds.1 -= outset;
                bounds.2 += outset;
                bounds.3 += outset;
            }
            bounds
        }
    };

    let root_bounds = root_svg::DiagramBounds::from_extents(
        final_bounds.0,
        final_bounds.1,
        final_bounds.2,
        final_bounds.3,
        BLOCK_ROOT_VIEWBOX_PADDING,
    );
    let root_document = root_context.finish_document(
        &mut out,
        root_document,
        root_svg::RootViewportSpec::responsive(root_bounds)
            .with_max_width(root_svg::RootMaxWidth::CssSixSignificant(root_bounds.width)),
    )?;
    root_document.complete(out.finish()?)
}

#[cfg(test)]
mod tests;

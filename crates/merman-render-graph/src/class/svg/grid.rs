//! Class Grid route paint and `labelRect` nodes emitted after the ordinary Class nodes.

use std::{borrow::Cow, collections::HashMap};

use merman_render_core::{
    Error, LayoutEdge, LayoutNode, LayoutPoint,
    graph_layout::mermaid_grid::{
        GridLineHops, GridPaint,
        routing::paint::{GridPaintedEdge, grid_line_hop_overrides},
    },
    html::html_label_overflow_attr,
    resources::OperationWorkMeter,
    svg_edge_parity::{
        curve::{CurveGeometry, curve_geometry},
        edge_path::{
            line_with_offset_points_into, maybe_fix_corners,
            rounded_line_with_marker_offsets_points,
        },
        line_hops::LineHopEdge,
    },
    text::svg_label::write_svg_text_source_word_lines_with_style,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::class::grid::ClassGridLabelBody;

use super::bounds::include_xywh;
use super::edge::{
    ClassEdgeGroupsRenderContext, class_arrow_type_for_relation_end, class_edge_dom_id_into,
};
use super::*;

const LABEL_STYLE: &str = "display: inline-block";

pub(super) type GridOccupiedIds<'a> = FxHashSet<Cow<'a, str>>;

pub(super) fn shaft(
    source_points: &[LayoutPoint],
    (start, end): (Option<&str>, Option<&str>),
    settings: GridPaint,
    adjusted: &mut Vec<LayoutPoint>,
    marker_points: &mut Vec<LayoutPoint>,
    work: &OperationWorkMeter,
) -> Result<CurveGeometry> {
    work.charge_emit_work(source_points.len())?;
    // Class boxes, namespace rectangles, notes, and interface shells use rectangular
    // intersections. Grid's contact points already lie on those measured rectangles.
    match settings.curve {
        "rounded" => {
            *marker_points = rounded_line_with_marker_offsets_points(source_points, start, end);
        }
        "linear" => line_with_offset_points_into(source_points, start, end, marker_points),
        _ => {
            adjusted.clear();
            adjusted
                .try_reserve(source_points.len())
                .map_err(|_| allocation_error())?;
            adjusted.extend_from_slice(source_points);
            maybe_fix_corners(adjusted);
            line_with_offset_points_into(adjusted, start, end, marker_points);
        }
    }
    Ok(curve_geometry(
        marker_points,
        settings.curve,
        settings.corner_radius,
        false,
    ))
}

pub(super) fn line_hop_paths<'a>(
    edges: &'a [LayoutEdge],
    relations: &FxHashMap<&str, ClassSvgRelation<'_>>,
    settings: GridPaint,
    work: &OperationWorkMeter,
) -> Result<HashMap<&'a str, String>> {
    if settings.line_hops == GridLineHops::Disabled {
        return Ok(HashMap::new());
    }
    work.charge_emit_work(edges.len())?;
    let mut painted = Vec::new();
    painted
        .try_reserve_exact(edges.len())
        .map_err(|_| allocation_error())?;
    for edge in edges.iter().filter(|edge| edge.points.len() >= 2) {
        let relation = relations.get(edge.id.as_str());
        painted.push(GridPaintedEdge {
            geometry: LineHopEdge {
                id: &edge.id,
                points: &edge.points,
                curve: Some(settings.curve),
                arrow_type_start: relation
                    .and_then(|rel| class_arrow_type_for_relation_end(rel.relation.type1)),
                arrow_type_end: relation
                    .and_then(|rel| class_arrow_type_for_relation_end(rel.relation.type2)),
            },
            corner_radius: Some(settings.corner_radius),
            original_path: "",
        });
    }
    let overrides = grid_line_hop_overrides(settings.line_hops, &painted, work)?;
    let mut paths = HashMap::new();
    paths
        .try_reserve(overrides.len())
        .map_err(|_| allocation_error())?;
    for (slot, path) in overrides {
        work.charge_emit_work(path.len())?;
        paths.insert(painted[slot].geometry.id, path);
    }
    Ok(paths)
}

pub(super) fn register_path_id(
    occupied: &mut GridOccupiedIds<'_>,
    diagram_id: SvgDiagramId<'_>,
    dom_id: &str,
    work: &OperationWorkMeter,
) -> Result<()> {
    let id = join_id(&[diagram_id.semantic_str(), "-", dom_id], work)?;
    occupied.try_reserve(1).map_err(|_| allocation_error())?;
    occupied.insert(Cow::Owned(id));
    Ok(())
}

pub(super) fn write_labels<'a>(
    out: &mut impl SvgOutput,
    bounds: &mut Option<Bounds>,
    nodes: &'a [LayoutNode],
    ctx: &ClassEdgeGroupsRenderContext<'a>,
    mut occupied: GridOccupiedIds<'a>,
) -> Result<()> {
    let work = ctx.work_meter;
    work.charge_emit_work(ctx.edges.len())?;
    #[cfg(feature = "native-compact")]
    if !ctx.emit.writes_svg() {
        return paint_compact_labels(bounds, ctx);
    }
    work.charge_emit_work(nodes.len())?;
    let diagram_id = ctx.diagram_id.semantic_str();
    work.charge_emit_work(diagram_id.len())?;
    occupied
        .try_reserve(nodes.len().checked_add(1).ok_or_else(allocation_error)?)
        .map_err(|_| allocation_error())?;
    occupied.insert(Cow::Borrowed(diagram_id));
    for node in nodes {
        work.charge_emit_work(node.id.len())?;
        occupied.insert(Cow::Borrowed(node.id.as_str()));
    }
    let mut dom_id = String::new();
    for edge in ctx.edges {
        ctx.emit.checkpoint()?;
        let Some(label) = &edge.label else { continue };
        let prepared = ctx
            .prepared_labels
            .grid_by_id
            .get(&edge.id)
            .ok_or_else(|| Error::InvalidModel {
                message: format!(
                    "missing prepared Class Grid relationship label for `{}`",
                    edge.id
                ),
            })?;
        work.charge_emit_work(edge.id.len())?;
        work.charge_emit_work(edge.from.len())?;
        work.charge_emit_work(edge.to.len())?;
        class_edge_dom_id_into(&mut dom_id, edge, ctx.relation_index_by_id)?;
        let mut id = join_id(
            &["edge-label-", &edge.from, "-", &edge.to, "-", &dom_id],
            work,
        )?;
        let base_len = id.len();
        for suffix in 1..=occupied.len() {
            if !occupied.contains(id.as_str()) {
                break;
            }
            let suffix_bytes = 2 + suffix.ilog10() as usize;
            work.charge_emit_work(
                base_len
                    .checked_add(suffix_bytes)
                    .ok_or_else(allocation_error)?,
            )?;
            id.truncate(base_len);
            id.try_reserve_exact(suffix_bytes)
                .map_err(|_| allocation_error())?;
            let _ = write!(id, "-{suffix}");
        }
        occupied.try_reserve(1).map_err(|_| allocation_error())?;
        let ([x, y], [left, top]) = label_placement(label, ctx);
        include_xywh(bounds, x + left, y + top, label.width, label.height);
        let _ = write!(
            out,
            r#"<g class="label edgeLabel" id="{}" transform="translate({}, {})"><rect width="0.1" height="0.1"/>"#,
            escape_attr_display(&id),
            fmt(x),
            fmt(y),
        );
        if let Some(fill) = ctx
            .edge_label_fill((x, y))
            .filter(|fill| fill.channels()[3] != 0)
        {
            let _ = write!(
                out,
                r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}" stroke="none"/>"#,
                fmt(left),
                fmt(top),
                fmt(label.width),
                fmt(label.height),
                fill,
            );
        }
        let bbox_top = match &prepared.body {
            ClassGridLabelBody::Svg { bbox_top, .. } => *bbox_top,
            ClassGridLabelBody::Html { .. } => 0.0,
        };
        let _ = write!(
            out,
            r#"<g class="label" style="{LABEL_STYLE}" transform="translate({}, {})"><rect/>"#,
            fmt(left),
            fmt(top - bbox_top),
        );
        out.checkpoint()?;
        match &prepared.body {
            ClassGridLabelBody::Svg { rows, .. } => {
                out.push_str(r#"<g><rect class="background" style="stroke: none"/>"#);
                write_svg_text_source_word_lines_with_style(out, rows, LABEL_STYLE, false, None);
                out.push_str("</g>");
            }
            ClassGridLabelBody::Html {
                fragment,
                wrapping_width,
            } => {
                let wraps = label.width >= *wrapping_width;
                let (display, whitespace) = if wraps {
                    ("table", "break-spaces")
                } else {
                    ("table-cell", "nowrap")
                };
                let _ = write!(
                    out,
                    r#"<foreignObject width="{}" height="{}"{}><div xmlns="http://www.w3.org/1999/xhtml" style="display: {display}; white-space: {whitespace}; line-height: 1.5; max-width: {}px; text-align: center;"#,
                    fmt(label.width),
                    fmt(label.height),
                    html_label_overflow_attr(true, label.width, label.height),
                    fmt(*wrapping_width),
                );
                if wraps {
                    let _ = write!(out, " width: {}px;", fmt(*wrapping_width));
                }
                let _ = write!(out, r#""><span style="{LABEL_STYLE}" class="nodeLabel">"#);
                out.push_str(
                    ctx.prepared_labels
                        .edge_math
                        .get(&edge.id)
                        .map_or(fragment.as_str(), |math| math.label.browser_xhtml()),
                );
                out.push_str("</span></div></foreignObject>");
            }
        }
        out.push_str("</g></g>");
        out.checkpoint()?;
        occupied.insert(Cow::Owned(id));
    }
    Ok(())
}

fn label_placement(
    label: &merman_render_core::LayoutLabel,
    ctx: &ClassEdgeGroupsRenderContext<'_>,
) -> ([f64; 2], [f64; 2]) {
    (
        [label.x + ctx.content_tx, label.y + ctx.content_ty],
        [-label.width / 2.0, -label.height / 2.0],
    )
}

#[cfg(feature = "native-compact")]
fn paint_compact_labels(
    bounds: &mut Option<Bounds>,
    ctx: &ClassEdgeGroupsRenderContext<'_>,
) -> Result<()> {
    use super::compact::{plain, solid, unsupported};
    use merman_render_core::paint_scene::{
        ScenePaint, SceneRole,
        SceneTextAnchor::{Middle, Start},
    };
    let mut scene = ctx.emit.scene().expect("Class compact Grid labels");
    let style = scene.text_style.clone();
    let ink = scene.class_text;
    for edge in ctx.edges {
        ctx.emit.checkpoint()?;
        let Some(label) = &edge.label else { continue };
        let prepared = ctx
            .prepared_labels
            .grid_by_id
            .get(&edge.id)
            .ok_or_else(|| Error::InvalidModel {
                message: format!(
                    "missing prepared Class Grid relationship label for `{}`",
                    edge.id
                ),
            })?;
        let source = ctx
            .relations_by_id
            .get(edge.id.as_str())
            .map(|relation| relation.source.title.as_str())
            .unwrap_or_default();
        if ctx.prepared_labels.edge_math.contains_key(&edge.id) {
            return Err(unsupported("class-math-label"));
        }
        plain(source)?;
        let ([x, y], [left, top]) = label_placement(label, ctx);
        let rect = kurbo::Rect::from_origin_size((x + left, y + top), (label.width, label.height));
        include_xywh(bounds, rect.x0, rect.y0, rect.width(), rect.height());
        scene.begin(SceneRole::EdgeLabel, Some(&edge.id));
        if let Some(fill) = ctx
            .edge_label_fill((x, y))
            .filter(|fill| fill.channels()[3] != 0)
        {
            scene.rect(
                rect,
                0.0,
                ScenePaint {
                    fill: Some(solid(fill)),
                    stroke: None,
                },
            );
        }
        match &prepared.body {
            ClassGridLabelBody::Svg { rows, bbox_top } => {
                scene.svg_words(
                    rows,
                    rect.origin() - kurbo::Vec2::new(0.0, *bbox_top),
                    Start,
                    &style,
                    ink,
                )?;
            }
            ClassGridLabelBody::Html { .. } => {
                scene.html_text(source, rect, Middle, &style, ink)?
            }
        }
    }
    Ok(())
}

fn join_id(parts: &[&str], work: &OperationWorkMeter) -> Result<String> {
    let bytes = parts
        .iter()
        .try_fold(0usize, |len, part| len.checked_add(part.len()))
        .ok_or_else(allocation_error)?;
    work.charge_emit_work(bytes)?;
    let mut id = String::new();
    id.try_reserve_exact(bytes)
        .map_err(|_| allocation_error())?;
    for part in parts {
        id.push_str(part);
    }
    Ok(id)
}

fn allocation_error() -> Error {
    Error::LayoutAllocationFailed { backend: "grid" }
}

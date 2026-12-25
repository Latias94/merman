use crate::class::model::{Bounds, LayoutCluster};
use merman_render_core::text::MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use super::SvgDiagramId;
use super::bounds::include_xywh;
use super::context::ClassEmitCheckpoint;
use super::label::{class_math_html_label, write_class_svg_plain_node_text};
use super::relation_ink::ClassRelationInk;
use super::{SvgOutput, escape_attr_display, escape_xml_display, fmt};
use merman_render_core::Result;
use merman_render_core::html::html_label_overflow_attr;
use merman_render_core::resources::OperationWorkMeter;
use merman_render_core::svg_output::timing::RenderTiming;

#[derive(Clone, Copy)]
pub(super) struct ClassNamespaceClusterGroupContext<'a> {
    #[cfg(feature = "native-compact")]
    pub scene_text: (
        &'a merman_render_core::text::TextStyle,
        &'a crate::class::ClassRelationThemePlan,
    ),
    pub prepared_labels: &'a crate::class::ClassPreparedLabels,
    pub diagram_id: SvgDiagramId<'a>,
    pub namespace_ids: &'a HashMap<&'a str, String>,
    pub content_tx: f64,
    pub content_ty: f64,
    pub bounds_dx: f64,
    pub bounds_dy: f64,
    pub uses_canonical_routes: bool,
    pub use_html_labels: bool,
    pub look: &'a str,
    pub mermaid_config: Option<&'a merman_model::presentation::PresentationConfig>,
    pub math_renderer: Option<&'a (dyn merman_render_core::math::MathRenderer + Send + Sync)>,
    pub timing: RenderTiming,
    pub emit: ClassEmitCheckpoint<'a>,
    #[cfg(feature = "layout-shoal")]
    pub struck_group_titles: Option<&'a rustc_hash::FxHashSet<String>>,
    pub title_halo_color: &'a str,
}

#[derive(Default)]
pub(super) struct ClassDomIdOverrides<'a> {
    pub(super) namespaces: HashMap<&'a str, String>,
    pub(super) elements: HashMap<&'a str, String>,
}

pub(super) fn class_dom_id_overrides<'a>(
    clusters: &'a [LayoutCluster],
    elements: impl Iterator<Item = &'a str>,
    accessibility: [Option<&'a str>; 2],
    work: &OperationWorkMeter,
) -> Result<ClassDomIdOverrides<'a>> {
    let mut ids = ClassDomIdOverrides::default();
    if clusters.is_empty() && accessibility.iter().all(Option::is_none) {
        return Ok(ids);
    }
    let mut reserved = HashSet::new();
    for id in elements.chain(["drop-shadow", "drop-shadow-small", "gradient"]) {
        work.charge_emit_work(1)?;
        reserved
            .try_reserve(1)
            .map_err(class_dom_id_allocation_error)?;
        reserved.insert(id);
    }
    work.charge_emit_work(clusters.len())?;
    let mut occupied = HashSet::new();
    occupied
        .try_reserve(clusters.len())
        .map_err(class_dom_id_allocation_error)?;
    occupied.extend(clusters.iter().map(|cluster| cluster.id.as_str()));
    let mut element_ordinal = 0;
    for suffix in accessibility.into_iter().flatten() {
        if reserved.contains(suffix) {
            let id = next_class_dom_suffix(
                "class-element-",
                &mut element_ordinal,
                &reserved,
                &occupied,
                work,
            )?;
            ids.elements
                .try_reserve(1)
                .map_err(class_dom_id_allocation_error)?;
            ids.elements.insert(suffix, id);
        }
        reserved
            .try_reserve(1)
            .map_err(class_dom_id_allocation_error)?;
        reserved.insert(suffix);
    }

    let mut ordinal = 0;
    for cluster in clusters {
        if reserved.contains(cluster.id.as_str()) {
            let id = next_class_dom_suffix(
                "class-namespace-",
                &mut ordinal,
                &reserved,
                &occupied,
                work,
            )?;
            ids.namespaces
                .try_reserve(1)
                .map_err(class_dom_id_allocation_error)?;
            ids.namespaces.insert(cluster.id.as_str(), id);
        }
    }
    Ok(ids)
}

pub(super) fn class_dom_id_allocation_error(
    _: std::collections::TryReserveError,
) -> merman_render_core::Error {
    merman_render_core::Error::InvalidModel {
        message: "failed to reserve Class SVG IDs".to_string(),
    }
}

fn next_class_dom_suffix(
    prefix: &str,
    ordinal: &mut usize,
    reserved: &HashSet<&str>,
    occupied: &HashSet<&str>,
    work: &OperationWorkMeter,
) -> Result<String> {
    let mut candidate = String::new();
    candidate
        .try_reserve_exact(prefix.len() + usize::MAX.ilog10() as usize + 1)
        .map_err(class_dom_id_allocation_error)?;
    loop {
        work.charge_emit_work(1)?;
        candidate.clear();
        let _ = write!(candidate, "{prefix}{ordinal}");
        *ordinal += 1;
        if !occupied.contains(candidate.as_str()) && !reserved.contains(candidate.as_str()) {
            return Ok(candidate);
        }
    }
}

pub(super) fn render_class_namespace_cluster_group<'a>(
    out: &mut impl SvgOutput,
    content_bounds: &mut Option<Bounds>,
    clusters: impl IntoIterator<Item = &'a LayoutCluster>,
    ctx: ClassNamespaceClusterGroupContext<'_>,
    mut relation_ink: Option<&mut ClassRelationInk<'_>>,
    mut struck_titles: Option<&mut String>,
) -> merman_render_core::Result<std::time::Duration> {
    let clusters_start = ctx.timing.start();
    if ctx.emit.writes_svg() {
        out.push_str(r#"<g class="clusters">"#);
    }
    out.checkpoint()?;
    for c in clusters {
        render_class_namespace_cluster_at(
            out,
            content_bounds,
            c,
            (
                c.x - c.width.max(1.0) / 2.0 + ctx.content_tx,
                c.y - c.height.max(1.0) / 2.0 + ctx.content_ty,
            ),
            ctx,
            relation_ink.as_deref_mut(),
            struck_titles.as_deref_mut(),
        )?;
    }
    if ctx.emit.writes_svg() {
        out.push_str("</g>");
    }
    out.checkpoint()?;
    Ok(clusters_start
        .map(|start| start.elapsed())
        .unwrap_or_default())
}

fn render_class_namespace_cluster_at(
    out: &mut impl SvgOutput,
    content_bounds: &mut Option<Bounds>,
    cluster: &LayoutCluster,
    (left, top): (f64, f64),
    ctx: ClassNamespaceClusterGroupContext<'_>,
    relation_ink: Option<&mut ClassRelationInk<'_>>,
    struck_titles: Option<&mut String>,
) -> Result<()> {
    let w = cluster.width.max(1.0);
    let h = cluster.height.max(1.0);
    include_xywh(
        content_bounds,
        left + ctx.bounds_dx,
        top + ctx.bounds_dy,
        w,
        h,
    );
    if let Some(ink) = relation_ink {
        ink.push_namespace(kurbo::Rect::from_origin_size(
            (left + ctx.bounds_dx, top + ctx.bounds_dy),
            (w, h),
        ))?;
    }

    let label_w = cluster.title_label.width.max(0.0);
    let label_h = cluster.title_label.height.max(0.0);
    let (label_x, label_y) = if ctx.uses_canonical_routes {
        (
            left + (w - label_w) / 2.0 + (cluster.title_label.x - cluster.x),
            top + (h - label_h) / 2.0 + (cluster.title_label.y - cluster.y),
        )
    } else {
        (left + (w - label_w) / 2.0, top + cluster.title_margin_top)
    };
    include_xywh(
        content_bounds,
        label_x + ctx.bounds_dx,
        label_y + ctx.bounds_dy,
        label_w,
        label_h,
    );
    #[cfg(feature = "native-compact")]
    if let Some(mut scene) = ctx.emit.scene() {
        use super::compact::{color, fill, stroke, unsupported};
        use merman_render_core::paint_scene::{ScenePaint, SceneRole, SceneTextAnchor};
        let (style, palette) = ctx.scene_text;
        let offset = kurbo::Vec2::new(ctx.bounds_dx, ctx.bounds_dy);
        let frame = kurbo::Rect::from_origin_size((left, top), (w, h)) + offset;
        let label = kurbo::Rect::from_origin_size((label_x, label_y), (label_w, label_h)) + offset;
        let (background, border) = palette.cluster_css_defaults();
        scene.begin(SceneRole::Cluster, Some(&cluster.id));
        scene.rect(
            frame,
            0.0,
            ScenePaint {
                fill: fill(background)?,
                stroke: stroke(border, 1.0)?,
            },
        );
        if ctx.prepared_labels.namespace_math.contains_key(&cluster.id) {
            return Err(unsupported("class-math-label"));
        }
        let ink = color(palette.namespace_title_css_default())?;
        if ctx.use_html_labels {
            scene.html_text(&cluster.title, label, SceneTextAnchor::Middle, style, ink)?;
        } else {
            super::compact::plain(&cluster.title)?;
            scene.svg_words(
                &super::label::class_svg_plain_node_lines(&cluster.title),
                label.origin(),
                SceneTextAnchor::Start,
                style,
                ink,
            )?;
        }
        return Ok(());
    }

    out.push_str(r#"<g class="cluster undefined" id=""#);
    let _ = write!(out, "{}", ctx.diagram_id);
    ctx.emit.checkpoint()?;
    let dom_id = ctx.namespace_ids.get(cluster.id.as_str());
    let _ = write!(
        out,
        r#"-{}" data-look="{}""#,
        escape_attr_display(dom_id.unwrap_or(&cluster.id)),
        escape_attr_display(ctx.look),
    );
    if dom_id.is_some() {
        let _ = write!(out, r#" data-id="{}""#, escape_attr_display(&cluster.id));
    }
    let _ = write!(
        out,
        r#"><rect x="{}" y="{}" width="{}" height="{}" style=""/>"#,
        fmt(left),
        fmt(top),
        fmt(w),
        fmt(h),
    );
    #[cfg(feature = "layout-shoal")]
    let title_struck = struck_titles.is_some()
        && ctx
            .struck_group_titles
            .is_some_and(|titles| titles.contains(&cluster.id));
    #[cfg(not(feature = "layout-shoal"))]
    let title_struck = false;
    let halo_color = if title_struck {
        let color = ctx.title_halo_color.trim();
        Some(if color.is_empty() { "#ffffff" } else { color })
    } else {
        None
    };
    let struck_attr = halo_color.map_or_else(String::new, |color| {
        format!(
            r#" data-merman-title-struck="true" stroke="{}" stroke-width="4" stroke-linejoin="round" paint-order="stroke""#,
            escape_attr_display(color),
        )
    });
    let halo_html_css = halo_color.map_or_else(String::new, |color| {
        format!("-webkit-text-stroke:4px {color};paint-order:stroke fill;")
    });
    let mut title_buf = String::new();
    let title_dest: &mut String = match struck_titles {
        Some(dest) if title_struck => dest,
        _ => &mut title_buf,
    };
    let _ = write!(
        title_dest,
        r#"<g class="cluster-label" transform="translate({}, {})"{struck_attr}>"#,
        fmt(label_x),
        fmt(label_y),
    );
    let math = ctx.prepared_labels.namespace_math.get(&cluster.id);
    if ctx.use_html_labels || math.is_some() {
        let title_html = math.map_or_else(
            || std::borrow::Cow::Owned(class_namespace_title_html(&cluster.title, ctx)),
            |math| std::borrow::Cow::Borrowed(math.label.browser_xhtml()),
        );
        let _ = write!(
            title_dest,
            r#"<foreignObject width="{}" height="{}"{}><div xmlns="http://www.w3.org/1999/xhtml" style="{halo_html_css}display: table-cell; white-space: nowrap; line-height: 1.5; max-width: {}px; text-align: center;"><span class="nodeLabel">{title_html}</span></div></foreignObject>"#,
            fmt(label_w),
            fmt(label_h),
            html_label_overflow_attr(true, label_w, label_h),
            MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX
        );
    } else {
        write_class_svg_plain_node_text(title_dest, &cluster.title);
    }
    title_dest.push_str("</g>");
    if !title_struck {
        out.push_str(&title_buf);
    }
    out.push_str("</g>");
    out.checkpoint()
}

fn class_namespace_title_html(title: &str, ctx: ClassNamespaceClusterGroupContext<'_>) -> String {
    if let Some(math_html) = class_math_html_label(title, ctx.mermaid_config, ctx.math_renderer) {
        return math_html;
    }
    ctx.mermaid_config.map_or_else(
        || format!("<p>{}</p>", escape_xml_display(title)),
        |config| crate::class::class_plain_html_fragment(title, config),
    )
}

pub(super) fn class_namespace_root_offset(c: &LayoutCluster) -> (f64, f64) {
    let w = c.width.max(1.0);
    let h = c.height.max(1.0);
    (c.x - w / 2.0 - 8.0, c.y - h / 2.0)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_class_namespace_clusters_in_root(
    out: &mut impl SvgOutput,
    content_bounds: &mut Option<Bounds>,
    clusters_by_id: &HashMap<&str, &LayoutCluster>,
    cluster_ids: &[&str],
    ctx: ClassNamespaceClusterGroupContext<'_>,
    root_ns_id: &str,
    root_dx: f64,
    root_dy: f64,
    mut relation_ink: Option<&mut ClassRelationInk<'_>>,
    mut struck_titles: Option<&mut String>,
) -> merman_render_core::Result<()> {
    if ctx.emit.writes_svg() {
        out.push_str(r#"<g class="clusters">"#);
    }
    out.checkpoint()?;
    for ns_id in cluster_ids {
        let c = clusters_by_id
            .get(ns_id)
            .copied()
            .expect("validated Class render cluster id");

        let w = c.width.max(1.0);
        let h = c.height.max(1.0);
        let (left, top) = if *ns_id == root_ns_id && !ctx.uses_canonical_routes {
            (8.0, 8.0)
        } else {
            (
                c.x - w / 2.0 - root_dx,
                c.y - h / 2.0 + ctx.content_ty - root_dy,
            )
        };
        render_class_namespace_cluster_at(
            out,
            content_bounds,
            c,
            (left, top),
            ClassNamespaceClusterGroupContext {
                bounds_dx: root_dx + ctx.bounds_dx,
                bounds_dy: root_dy + ctx.bounds_dy,
                ..ctx
            },
            relation_ink.as_deref_mut(),
            struck_titles.as_deref_mut(),
        )?;
    }
    if ctx.emit.writes_svg() {
        out.push_str("</g>");
    }
    out.checkpoint()
}

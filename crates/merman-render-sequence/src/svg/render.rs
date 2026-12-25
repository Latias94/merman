use super::actor_man::{render_sequence_actor_man_bottoms, render_sequence_actor_man_tops};
use super::actor_popup::{SequenceActorPopupOptions, render_sequence_actor_popup_menus};
use super::actors::{
    SequenceActorRenderContext, render_sequence_bottom_actors,
    render_sequence_top_actors_and_lifelines,
};
use super::arrowhead::write_arrowhead_def;
use super::frames::{SequenceFrameRenderOptions, render_sequence_backgrounds};
use super::interactions::{SequenceInteractionRenderContext, render_sequence_interaction_overlays};
use super::messages::{
    SequenceMessagePaintPlan, SequenceMessageRenderContext, render_sequence_messages,
};
use super::prelude::*;
use super::root::write_sequence_svg_root_open;
use super::settings::SequenceRenderSettings;
use super::{SequenceEmitCheckpoints, SequenceSvgRequest};
use crate::activation::SequenceActivationPlan;
use kurbo::{Rect, Shape};
use merman_render_core::{
    LayoutEdge,
    svg_css::scoped_svg_id,
    svg_output::XmlTextOutput,
    theme_svg::{NEO_SHADOW_OFFSET_PX, elevation as elevation_svg},
};
use merman_theme_contract::v2::{Elevation, MarkerStyle};
use rustc_hash::FxHashMap;
use std::{ops::Range, sync::LazyLock};

use super::css::write_sequence_css;

const PINNED_MERMAID_SEQUENCE_BASE_DEFS: &str = include_str!("sequence_base_defs_11_16_0.svgfrag");
const MERMAID_SEQUENCE_EXTRA_MARKER_DEFS_PINNED: &str = r#"<defs><marker id="solidTopArrowHead" refX="7.9" refY="7.25" markerUnits="userSpaceOnUse" markerWidth="12" markerHeight="12" orient="auto-start-reverse"><path d="M 0 0 L 10 8 L 0 8 z"/></marker></defs><defs><marker id="solidBottomArrowHead" refX="7.9" refY="0.75" markerUnits="userSpaceOnUse" markerWidth="12" markerHeight="12" orient="auto-start-reverse"><path d="M 0 0 L 10 0 L 0 8 z"/></marker></defs><defs><marker id="stickTopArrowHead" refX="7.5" refY="7" markerUnits="userSpaceOnUse" markerWidth="12" markerHeight="12" orient="auto-start-reverse"><path d="M 0 0 L 7 7" stroke="black" stroke-width="1.5" fill="none"/></marker></defs><defs><marker id="stickBottomArrowHead" refX="7.5" refY="0" markerUnits="userSpaceOnUse" markerWidth="12" markerHeight="12" orient="auto-start-reverse"><path d="M 0 7 L 7 0" stroke="black" stroke-width="1.5" fill="none"/></marker></defs>"#;

const SEQUENCE_SCOPED_DEF_IDS: [(&str, &str); 11] = [
    (r#"id="computer""#, "computer"),
    (r#"id="database""#, "database"),
    (r#"id="clock""#, "clock"),
    (r#"id="arrowhead""#, "arrowhead"),
    (r#"id="crosshead""#, "crosshead"),
    (r#"id="filled-head""#, "filled-head"),
    (r#"id="sequencenumber""#, "sequencenumber"),
    (r#"id="solidTopArrowHead""#, "solidTopArrowHead"),
    (r#"id="solidBottomArrowHead""#, "solidBottomArrowHead"),
    (r#"id="stickTopArrowHead""#, "stickTopArrowHead"),
    (r#"id="stickBottomArrowHead""#, "stickBottomArrowHead"),
];

type ScopedDefId = (usize, usize, &'static str);

fn scoped_sequence_def_ids(fragment: &str) -> impl Iterator<Item = ScopedDefId> {
    fragment
        .match_indices("id=\"")
        .filter_map(move |(offset, _)| {
            let (needle, local_id) = SEQUENCE_SCOPED_DEF_IDS
                .iter()
                .copied()
                .find(|(needle, _)| fragment[offset..].starts_with(needle))?;
            Some((offset, offset + needle.len(), local_id))
        })
}

struct ScopedSequenceDefs<const N: usize> {
    fragment: &'static str,
    ids: Option<[Option<ScopedDefId>; N]>,
}

impl<const N: usize> ScopedSequenceDefs<N> {
    fn new(fragment: &'static str) -> Self {
        let mut ids = scoped_sequence_def_ids(fragment);
        let slots = std::array::from_fn(|_| ids.next());
        Self {
            fragment,
            ids: ids.next().is_none().then_some(slots),
        }
    }

    fn write(
        &self,
        out: &mut impl SvgOutput,
        range: Range<usize>,
        diagram_id: impl Copy + std::fmt::Display,
    ) -> Result<()> {
        let (planned, fallback) = match &self.ids {
            Some(ids) => (ids.as_slice(), None),
            None => (&[][..], Some(scoped_sequence_def_ids(self.fragment))),
        };
        let ids = planned
            .iter()
            .flatten()
            .copied()
            .chain(fallback.into_iter().flatten());
        let mut written = range.start;
        for (offset, end, local_id) in ids {
            if offset < range.start {
                continue;
            }
            if end > range.end {
                break;
            }
            // Preserve the append even when the prefix is empty.
            out.push_str(&self.fragment[written..offset]);
            let _ = write!(
                out,
                r#"id="{}-{}""#,
                escape_attr_display(diagram_id),
                local_id
            );
            out.checkpoint()?;
            written = end;
        }
        if written < range.end {
            out.push_str(&self.fragment[written..range.end]);
            return out.checkpoint();
        }
        Ok(())
    }
}

struct SequenceDefsPlan {
    base: ScopedSequenceDefs<7>,
    extra: ScopedSequenceDefs<4>,
    native_arrowhead: Option<(usize, usize)>,
}

impl SequenceDefsPlan {
    fn new(base: &'static str, extra: &'static str) -> Self {
        let native_arrowhead =
            base.split_once(r#"<defs><marker id="arrowhead""#)
                .and_then(|(symbols, markers)| {
                    let (_, remaining) = markers.split_once("</marker></defs>")?;
                    Some((symbols.len(), base.len() - remaining.len()))
                });
        Self {
            base: ScopedSequenceDefs::new(base),
            extra: ScopedSequenceDefs::new(extra),
            native_arrowhead,
        }
    }

    fn write_base(
        &self,
        out: &mut impl SvgOutput,
        id: impl Copy + std::fmt::Display,
    ) -> Result<()> {
        self.base.write(out, 0..self.base.fragment.len(), id)?;
        self.extra.write(out, 0..self.extra.fragment.len(), id)
    }

    fn write_native(
        &self,
        out: &mut impl SvgOutput,
        id: SvgDiagramId<'_>,
        marker: MarkerStyle,
        messages: &SequenceMessagePaintPlan,
        ink: &str,
    ) -> Result<()> {
        let Some((start, end)) = self.native_arrowhead else {
            return self.write_base(out, id);
        };
        self.base.write(out, 0..start, id)?;
        if let Some(spec) = messages.open_marker {
            if messages.uses_open_marker {
                out.push_str("<defs>");
                spec.write_definition(out, scoped_svg_id(id, "arrowhead"), ink)?;
                out.push_str("</defs>");
                out.checkpoint()?;
            }
        } else {
            write_arrowhead_def(out, id, marker)?;
        }
        self.base.write(out, end..self.base.fragment.len(), id)?;
        self.extra.write(out, 0..self.extra.fragment.len(), id)
    }
}

// The first Sequence defs emission scans only these two immutable fragments.
static SEQUENCE_DEFS: LazyLock<SequenceDefsPlan> = LazyLock::new(|| {
    SequenceDefsPlan::new(
        PINNED_MERMAID_SEQUENCE_BASE_DEFS,
        MERMAID_SEQUENCE_EXTRA_MARKER_DEFS_PINNED,
    )
});

/// Emits the balanced Sequence document before shared canvas and terminal processing.
pub fn render_parity(request: SequenceSvgRequest<'_>) -> Result<root_svg::RootedSvg> {
    let SequenceSvgRequest {
        prepared,
        semantic,
        config: sanitize_config,
        measurer,
        diagram_id,
        viewport: root_viewport,
        work_meter,
        canvas_background,
    } = request;
    let model = prepared.model_for_render(semantic);
    let checkpoints = SequenceEmitCheckpoints::for_emit(work_meter);
    checkpoints.checkpoint()?;
    let layout = prepared.layout();
    let native = prepared.native();
    let compat = prepared.typography().compat_binding();

    let mut settings =
        SequenceRenderSettings::from_resolved_typography(sanitize_config, prepared.typography());
    settings.apply_density(prepared.native(), sanitize_config);
    let stroke_width = native.map(|theme| theme.form.stroke_width as f32);
    let radius = native.map(|theme| theme.form.radius as f32);
    let actor_rect_style = super::actor_shapes::SequenceActorRectStyle {
        stroke_width,
        radius,
    };
    // An explicit canvas needs the painted lifeline tail beyond Mermaid's layout viewport.
    let has_root_canvas = native.is_some() || canvas_background.is_some();
    let lifeline_stroke_width = super::css::lifeline_effective_stroke_width(stroke_width);
    let mut lifeline_bounds = None;
    let defer_paint_bounds = has_root_canvas;

    let mut nodes_by_id: FxHashMap<&str, &LayoutNode> =
        FxHashMap::with_capacity_and_hasher(layout.nodes.len(), Default::default());
    for (node_index, node) in layout.nodes.iter().enumerate() {
        checkpoints.checkpoint_loop(node_index)?;
        nodes_by_id.insert(node.id.as_str(), node);
    }

    let mut edges_by_id: FxHashMap<&str, &LayoutEdge> =
        FxHashMap::with_capacity_and_hasher(layout.edges.len(), Default::default());
    for (edge_index, edge) in layout.edges.iter().enumerate() {
        checkpoints.checkpoint_loop(edge_index)?;
        edges_by_id.insert(edge.id.as_str(), edge);
    }
    let message_paint = SequenceMessagePaintPlan::prepare(
        model,
        &nodes_by_id,
        &edges_by_id,
        native,
        settings.right_angles,
        settings.actor_height,
        checkpoints,
    )?;
    let actor_paint_bounds = super::actor_effect::builtin_actor_paint_bounds(
        &nodes_by_id,
        model,
        settings.mirror_actors,
        has_root_canvas,
        actor_rect_style,
        compat,
        work_meter,
    )?;
    let note_paint = super::notes::SequenceNotePaintPlan::prepare(
        model,
        &nodes_by_id,
        stroke_width,
        radius,
        work_meter,
    )?;
    let activation_plan = SequenceActivationPlan::prepare(
        &layout.activations,
        prepared.activation_geometry(),
        stroke_width,
        radius,
        compat.is_neo,
        &compat.actor_palette,
        work_meter,
    )?;
    let box_paint_bounds =
        super::frames::builtin_box_paint_bounds(&layout.boxes, compat, checkpoints)?;
    let mut out = BoundedSvgOutput::new(work_meter);
    let mut native_actor_depth_bounds = None;
    let root_document = write_sequence_svg_root_open(
        &mut out,
        layout,
        model,
        diagram_id,
        &root_viewport,
        stroke_width.map(f64::from).unwrap_or(0.0) / 2.0,
        &[
            box_paint_bounds.as_ref(),
            actor_paint_bounds.as_ref(),
            message_paint.bounds.as_ref(),
            note_paint.bounds.as_ref(),
            activation_plan.bounds(),
        ],
        defer_paint_bounds,
    )?;

    let sanitize_root =
        merman_render_core::config::ResolvedRootConfig::from_presentation(sanitize_config);
    let security_level_loose = sanitize_root.is_security_level_loose();
    let navigation_security = sanitize_root.navigation_security();
    {
        let actor_ctx = SequenceActorRenderContext {
            rect_style: actor_rect_style,
            model,
            diagram_id,
            compat,
            native: native.is_some(),
            security_level_loose,
            nodes_by_id: &nodes_by_id,
            edges_by_id: &edges_by_id,
            math_sidecar: prepared.math_sidecar(),
            actor_label_footprints: prepared.actor_label_footprints(),
            actor_wrap_width: settings.actor_wrap_width,
            actor_height: settings.actor_height,
            label_box_height: settings.label_box_height,
            measurer,
            actor_text_style: &settings.actor_text_style,
            actor_typography: prepared.typography().actor(),
            lifeline_effective_stroke_width: lifeline_stroke_width,
            checkpoints,
        };

        render_sequence_backgrounds(
            &mut out,
            model,
            &nodes_by_id,
            SequenceFrameRenderOptions {
                actor_text_style: &settings.actor_text_style,
                boxes: &layout.boxes,
                box_indices: prepared.box_indices(),
                rect_default_fill: &settings.rect_default_fill,
                native_frames: native.map(|theme| (theme, layout.frames.as_slice())),
            },
            &actor_ctx.label_context(),
            checkpoints,
        )?;
        out.checkpoint()?;

        if let Some(native) = native {
            native_actor_depth_bounds =
                write_native_actor_depths(&mut out, native, &actor_ctx, settings.mirror_actors)?;
        }

        if settings.mirror_actors {
            render_sequence_bottom_actors(&mut out, &actor_ctx)?;
            out.checkpoint()?;
        }

        // Top actors + lifelines.
        render_sequence_top_actors_and_lifelines(
            &mut out,
            &actor_ctx,
            has_root_canvas.then_some(&mut lifeline_bounds),
        )?;
        out.checkpoint()?;
    }

    out.push_str("<style>");
    write_sequence_css(&mut XmlTextOutput::new(&mut out), diagram_id, prepared)?;
    out.push_str("</style><g/>");
    out.checkpoint()?;
    // Mermaid's sequence output includes a shared set of <defs> for icons/markers.
    if let Some(native) = native {
        SEQUENCE_DEFS.write_native(
            &mut out,
            diagram_id,
            native.form.marker_style,
            &message_paint,
            &compat.signal_color,
        )?;
    } else {
        SEQUENCE_DEFS.write_base(&mut out, diagram_id)?;
    }
    if compat.is_neo {
        let flood_color = compat.neo_flood_color;
        let offset = NEO_SHADOW_OFFSET_PX;
        let _ = write!(
            out,
            r#"<defs><filter id="{diagram_id}-drop-shadow" height="130%" width="130%"><feDropShadow dx="{offset}" dy="{offset}" stdDeviation="0" flood-opacity="0.06" flood-color="{flood_color}"/></filter></defs>"#
        );
        out.checkpoint()?;
    }

    let actor_labels = super::actor_shapes::ActorLabelContext {
        compat,
        diagram_id,
        native: native.is_some(),
        wrap_width_px: settings.actor_wrap_width,
        measurer,
        style: &settings.actor_text_style,
        typography: prepared.typography().actor(),
        math_sidecar: prepared.math_sidecar(),
        actor_label_footprints: prepared.actor_label_footprints(),
        actor_index: None,
        checkpoints,
    };
    let block_widths_by_id = crate::preparation::sequence_block_widths_for_prepared_render(
        model,
        prepared,
        &nodes_by_id,
        sanitize_config,
        measurer,
        work_meter,
    )?;

    let frame_paint = super::control_paint::SequenceControlPaint::new(stroke_width, false);
    let keyword_paint = super::control_paint::SequenceControlPaint::new(stroke_width, true);
    let interaction_ctx = SequenceInteractionRenderContext {
        sanitize_config,
        compat,
        frame_paint: &frame_paint,
        keyword_paint: &keyword_paint,
        note_paint: &note_paint,
        model,
        block_widths_by_id: block_widths_by_id.as_ref(),
        frames: &layout.frames,
        frame_placements: prepared.frame_placements(),
        nodes_by_id: &nodes_by_id,
        math_sidecar: prepared.math_sidecar(),
        settings: &settings,
        typography: prepared.typography(),
        block_label_box_metrics: prepared.block_label_box_metrics(),
        measurer,
        checkpoints,
    };
    render_sequence_interaction_overlays(&mut out, &interaction_ctx, &activation_plan)?;
    out.checkpoint()?;

    let actor_ctx = SequenceActorRenderContext {
        rect_style: actor_rect_style,
        model,
        diagram_id,
        compat,
        native: native.is_some(),
        security_level_loose,
        nodes_by_id: &nodes_by_id,
        edges_by_id: &edges_by_id,
        math_sidecar: prepared.math_sidecar(),
        actor_label_footprints: prepared.actor_label_footprints(),
        actor_wrap_width: settings.actor_wrap_width,
        actor_height: settings.actor_height,
        label_box_height: settings.label_box_height,
        measurer,
        actor_text_style: &settings.actor_text_style,
        actor_typography: prepared.typography().actor(),
        lifeline_effective_stroke_width: lifeline_stroke_width,
        checkpoints,
    };

    // Mermaid appends glyph actors after overlays, before drawing messages.
    render_sequence_actor_man_tops(&mut out, &actor_ctx, diagram_id)?;

    let message_ctx = SequenceMessageRenderContext {
        sanitize_config,
        model,
        nodes_by_id: &nodes_by_id,
        edges_by_id: &edges_by_id,
        math_sidecar: prepared.math_sidecar(),
        measurer,
        message_align: settings.message_align.as_str(),
        diagram_id,
        actor_height: settings.actor_height,
        sequence_width: settings.sequence_width,
        activation_width: settings.activation_width,
        wrap_padding: settings.wrap_padding,
        right_angles: settings.right_angles,
        message_text_style: &settings.message_text_style,
        message_typography: prepared.typography().message(),
        checkpoints,
    };
    render_sequence_messages(&mut out, &message_ctx)?;

    if settings.mirror_actors {
        render_sequence_actor_man_bottoms(&mut out, &actor_ctx, diagram_id)?;
    }

    render_sequence_actor_popup_menus(
        &mut out,
        model,
        &nodes_by_id,
        SequenceActorPopupOptions {
            is_neo: compat.is_neo,
            force_menus: settings.force_menus,
            mirror_actors: settings.mirror_actors,
            security_level_loose,
            navigation_security,
            actor_text_style: &settings.actor_text_style,
        },
        prepared,
        &actor_labels,
        checkpoints,
    )?;
    out.checkpoint()?;

    let title_lines = prepared.diagram_title_lines();
    if !title_lines.is_empty() {
        let style = prepared.typography().native_title_css();
        for title in title_lines {
            let _ = write!(
                &mut out,
                r#"<text x="{x}" y="{y}""#,
                x = fmt(title.x),
                y = fmt(title.y),
            );
            if let Some(native) = native {
                let _ = write!(&mut out, r#" fill="{}" text-anchor="middle""#, native.title);
            }
            if let Some(style) = &style {
                let _ = write!(&mut out, r#" style="{}""#, escape_attr(style));
            }
            let _ = write!(&mut out, ">{}</text>", escape_xml_display(&title.text));
            out.checkpoint()?;
        }
    }

    checkpoints.checkpoint()?;
    out.push_str("</svg>\n");
    let root_document = if defer_paint_bounds {
        root_viewport.finish_document(
            &mut out,
            root_document,
            root_svg::RootViewportSpec::responsive(super::root::sequence_root_bounds(
                layout,
                stroke_width.map(f64::from).unwrap_or(0.0) / 2.0,
                &[
                    box_paint_bounds.as_ref(),
                    actor_paint_bounds.as_ref(),
                    native_actor_depth_bounds.as_ref(),
                    message_paint.bounds.as_ref(),
                    note_paint.bounds.as_ref(),
                    activation_plan.bounds(),
                    lifeline_bounds.as_ref(),
                    frame_paint.bounds.borrow().as_ref(),
                    keyword_paint.bounds.borrow().as_ref(),
                ],
            )),
        )?
    } else {
        root_document
    };
    root_document.complete(out.finish()?)
}

fn write_native_actor_depths(
    out: &mut impl SvgOutput,
    native: &crate::preparation::SequenceNativeStyle,
    ctx: &SequenceActorRenderContext<'_>,
    mirror: bool,
) -> Result<Option<Bounds>> {
    if matches!(native.elevation, Elevation::Flat) {
        return Ok(None);
    }
    let mut bounds: Option<Rect> = None;
    let mut depth_filters = elevation_svg::DepthFilters::default();
    for (index, actor_id) in ctx.model.actor_order.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(index)?;
        if !ctx
            .model
            .actors
            .get(actor_id)
            .is_some_and(super::actor_shapes::actor_rect_geometry_supported)
        {
            continue;
        }
        let placements = if mirror {
            &["top", "bottom"][..]
        } else {
            &["top"][..]
        };
        for placement in placements {
            let id = format!("actor-{placement}-{actor_id}");
            let Some(node) = ctx.nodes_by_id.get(id.as_str()) else {
                continue;
            };
            let (x, y) = super::geometry::node_left_top(node);
            let surface = Rect::from_origin_size((x, y), (node.width, node.height));
            let local = Rect::from_origin_size((0.0, 0.0), (node.width, node.height));
            let silhouette = local.to_rounded_rect(native.form.radius).to_path(0.1);
            let scoped = format!(
                "{}-actor-{index}-{placement}",
                ctx.diagram_id.semantic_str()
            );
            let _ = depth_filters.write_depth(out, &native.elevation, &scoped, &silhouette, (x, y));
            out.checkpoint()?;
            let depth = elevation_svg::bounds(&native.elevation, surface);
            bounds = Some(bounds.map_or(depth, |bounds| bounds.union(depth)));
        }
    }
    Ok(bounds.map(|bounds| Bounds {
        min_x: bounds.x0,
        min_y: bounds.y0,
        max_x: bounds.x1,
        max_y: bounds.y1,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::{
        resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId},
        svg_css::scoped_svg_id,
    };

    fn reference_scoped_sequence_base_defs(diagram_id: &str) -> String {
        let mut defs = PINNED_MERMAID_SEQUENCE_BASE_DEFS.to_string();
        defs.push_str(MERMAID_SEQUENCE_EXTRA_MARKER_DEFS_PINNED);
        for &(_, local_id) in &SEQUENCE_SCOPED_DEF_IDS {
            let bare = format!(r#"id="{local_id}""#);
            let scoped = format!(
                r#"id="{}""#,
                escape_attr_display(scoped_svg_id(diagram_id, local_id))
            );
            defs = defs.replace(&bare, &scoped);
        }
        defs
    }

    #[derive(Debug, PartialEq, Eq)]
    enum DefsEvent {
        Push(usize),
        Checkpoint(usize),
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct DefsTrace {
        text: String,
        events: Vec<DefsEvent>,
    }

    impl std::fmt::Write for DefsTrace {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            self.text.push_str(text);
            Ok(())
        }
    }

    impl SvgOutput for DefsTrace {
        fn push_str(&mut self, text: &str) {
            self.events.push(DefsEvent::Push(text.len()));
            self.text.push_str(text);
        }

        fn push(&mut self, _: char) {
            unreachable!("Sequence defs append string fragments");
        }

        fn len(&self) -> usize {
            self.text.len()
        }

        fn as_str(&self) -> &str {
            &self.text
        }

        fn replace_range(&mut self, _: std::ops::Range<usize>, _: &str) -> Result<()> {
            unreachable!("Sequence defs append to the output");
        }

        fn checkpoint(&mut self) -> Result<()> {
            self.events.push(DefsEvent::Checkpoint(self.text.len()));
            Ok(())
        }
    }

    #[test]
    fn sequence_defs_preserve_empty_prefix_and_tail_boundaries() {
        let fragment = r#"id="computer"id="clock""#;
        let defs = ScopedSequenceDefs::<2>::new(fragment);
        let mut output = DefsTrace::default();
        defs.write(&mut output, 0..defs.fragment.len(), "x")
            .unwrap();
        assert_eq!(output.text, r#"id="x-computer"id="x-clock""#);
        assert_eq!(
            output.events,
            [
                DefsEvent::Push(0),
                DefsEvent::Checkpoint(15),
                DefsEvent::Push(0),
                DefsEvent::Checkpoint(27),
            ],
        );

        let overflow = ScopedSequenceDefs::<1>::new(fragment);
        assert!(overflow.ids.is_none());
        let mut fallback = DefsTrace::default();
        overflow
            .write(&mut fallback, 0..fragment.len(), "x")
            .unwrap();
        assert_eq!(fallback, output);

        let plan = SequenceDefsPlan::new(r#"<defs><marker id="arrowhead"></marker></defs>"#, "");
        let id = SvgDiagramId::new("x").unwrap();
        let mut expected = DefsTrace::default();
        write_arrowhead_def(&mut expected, id, MarkerStyle::Filled).unwrap();
        let mut output = DefsTrace::default();
        plan.write_native(
            &mut output,
            id,
            MarkerStyle::Filled,
            &SequenceMessagePaintPlan::default(),
            "#333",
        )
        .unwrap();
        assert_eq!(output, expected);
    }

    #[test]
    fn sequence_native_defs_fall_back_if_either_marker_delimiter_is_missing() {
        let id = SvgDiagramId::new("x").unwrap();
        for fragment in [
            r#"<defs><marker id="crosshead"></marker></defs>"#,
            r#"</marker></defs><defs><marker id="arrowhead">"#,
        ] {
            let plan = SequenceDefsPlan::new(fragment, r#"id="stickTopArrowHead""#);
            let mut expected = DefsTrace::default();
            plan.write_base(&mut expected, id).unwrap();
            let mut output = DefsTrace::default();
            plan.write_native(
                &mut output,
                id,
                MarkerStyle::Filled,
                &SequenceMessagePaintPlan::default(),
                "#333",
            )
            .unwrap();
            assert_eq!(output, expected);
        }
    }

    #[test]
    fn sequence_base_defs_stream_byte_identically_to_the_pinned_scoping_rule() {
        let diagram_id = "sequence<&budget";
        let expected = reference_scoped_sequence_base_defs(diagram_id);
        let mut actual = String::new();

        SEQUENCE_DEFS
            .write_base(&mut actual, diagram_id)
            .expect("stream scoped Sequence defs");

        assert_eq!(actual, expected);
    }

    #[test]
    fn sequence_base_defs_reject_before_retaining_one_byte_over_budget() {
        let diagram_id = "sequence-budget";
        let expected = reference_scoped_sequence_base_defs(diagram_id);

        let exact_policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, expected.len())
            .expect("valid exact SVG limit");
        let exact_meter = OperationWorkMeter::new(exact_policy);
        let mut exact = BoundedSvgOutput::new(&exact_meter);
        SEQUENCE_DEFS
            .write_base(&mut exact, diagram_id)
            .expect("exact Sequence defs budget");
        assert_eq!(
            exact.finish().expect("finish exact Sequence defs"),
            expected
        );

        let short_policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, expected.len() - 1)
            .expect("valid short SVG limit");
        let short_meter = OperationWorkMeter::new(short_policy);
        let mut short = BoundedSvgOutput::new(&short_meter);
        assert!(matches!(
            SEQUENCE_DEFS.write_base(&mut short, diagram_id),
            Err(Error::ResourceLimitExceeded(_))
        ));
        assert!(short.as_str().len() < expected.len());
    }
}

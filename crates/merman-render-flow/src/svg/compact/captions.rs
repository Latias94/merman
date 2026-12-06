use std::sync::Arc;

use kurbo::{Arc as EllipseArc, PathEl, Point, Rect, SvgArc, Vec2};
use merman_model::OperationPhase;
use merman_render_core::{
    Error, LayoutLabel, Result,
    math::{NativeMathFallbackPolicy, contains_delimited_math},
    paint_scene::{
        SceneColor, SceneItem, ScenePaint, ScenePathCommand, SceneRect, SceneStroke,
        SceneTextAnchor, SceneTextBaseline, SceneTextRun, SceneTextRuns, SceneTextStyle,
    },
    resources::OperationWorkMeter,
    svg_output::cutout::CaptionCutouts,
    text::{
        literal_label::FlowchartSvgWidthMode, svg_label::SVG_SOURCE_WORD_LINE_HEIGHT_EM,
        trim_html_collapsible_ascii_whitespace,
    },
};

use crate::{
    edge_labels::{
        adaptive_edge_label_ink,
        svg::{FLOWCHART_EDGE_LABEL_WRAP_WIDTH, flowchart_svg_edge_label_box},
    },
    graph::FlowchartHierarchyPlan,
    projection::FlowchartRenderEdgeRef,
    svg::render::edge_label::prepare_native_label_paint,
    svg_label::{FlowchartSvgLabelOwner, FlowchartSvgLabelRenderPlan},
};

use super::{
    EdgeSpan, FlowchartRenderCtx, admit_token, canonicalize_number, reserve, resolved_color,
    scene_box, solid_color, text::RetainedRows, unsupported,
};

pub(super) struct ShaftWindow {
    pub(super) holes: Vec<Rect>,
    pub(super) separate_markers: bool,
}

pub(super) fn shaft_windows(
    edges: &[EdgeSpan],
    commands: &[ScenePathCommand],
    (cut_edge_captions, title_cutouts): (bool, &[Rect]),
    work: &OperationWorkMeter,
    elements: &mut usize,
) -> Result<Vec<ShaftWindow>> {
    work.charge_emit_work(edges.len())?;
    let caption_edges = if cut_edge_captions { edges } else { &[] };
    let captions = CaptionCutouts::new(
        title_cutouts
            .iter()
            .copied()
            .chain(caption_edges.iter().filter_map(|edge| edge.caption)),
        work,
    )?;
    let mut windows = Vec::new();
    if captions.is_empty() {
        return Ok(windows);
    }
    reserve(&mut windows, edges.len())?;
    let mut elements_scratch = Vec::new();
    for edge in edges {
        let commands = &commands[edge.commands.clone()];
        shaft_elements(commands, &mut elements_scratch, work)?;
        let outset = canonicalize_number(edge.stroke.width) / 2.0;
        let holes = captions.segment_holes(
            kurbo::segments(elements_scratch.iter().copied()),
            outset,
            work,
        )?;
        let separate_markers = edge.marker_ink.iter().flatten().any(|ink| {
            let ink = ink.inflate(outset, outset);
            holes.iter().any(|&hole| ink.overlaps(hole))
        });
        if !holes.is_empty() {
            *elements = elements
                .checked_add(3 + usize::from(separate_markers))
                .ok_or_else(|| work.arithmetic_overflow())?;
            work.preflight_svg_element_count(*elements, OperationPhase::Emit)?;
        }
        windows.push(ShaftWindow {
            holes,
            separate_markers,
        });
    }
    Ok(windows)
}

/// Convert the already snapped scene commands for caption cutouts and edge fills.
pub(super) fn shaft_elements(
    commands: &[ScenePathCommand],
    elements: &mut Vec<PathEl>,
    work: &OperationWorkMeter,
) -> Result<()> {
    let allocation_error = |_| Error::LayoutAllocationFailed {
        backend: "Flowchart compact shaft",
    };
    work.charge_emit_work(commands.len())?;
    elements.clear();
    elements
        .try_reserve(commands.len())
        .map_err(allocation_error)?;
    let mut current = Point::ORIGIN;
    let mut subpath_start = Point::ORIGIN;
    let point = |[x, y]: [f64; 2]| Point::new(x, y);
    for (index, command) in commands.iter().enumerate() {
        if index.is_multiple_of(64) {
            work.checkpoint(OperationPhase::Emit)?;
        }
        let element = match *command {
            ScenePathCommand::MoveTo(at) => {
                subpath_start = point(at);
                PathEl::MoveTo(subpath_start)
            }
            ScenePathCommand::LineTo(end) => PathEl::LineTo(point(end)),
            ScenePathCommand::QuadTo { control, end } => PathEl::QuadTo(point(control), point(end)),
            ScenePathCommand::CubicTo {
                control1,
                control2,
                end,
            } => PathEl::CurveTo(point(control1), point(control2), point(end)),
            ScenePathCommand::ArcTo {
                radii,
                x_axis_rotation_deg,
                large_arc,
                clockwise,
                end,
            } => {
                let [rx, ry] = radii;
                let arc = SvgArc {
                    from: current,
                    to: point(end),
                    radii: Vec2::new(rx, ry),
                    x_rotation: x_axis_rotation_deg.to_radians(),
                    large_arc,
                    sweep: clockwise,
                };
                if let Some(arc) = EllipseArc::from_svg_arc(&arc) {
                    for cubic in arc.append_iter(0.1) {
                        work.charge_emit_work(1)?;
                        elements.try_reserve(1).map_err(allocation_error)?;
                        current = cubic.end_point().unwrap_or(current);
                        elements.push(cubic);
                    }
                    continue;
                }
                PathEl::LineTo(arc.to)
            }
            ScenePathCommand::Close => PathEl::ClosePath,
        };
        current = element.end_point().unwrap_or(subpath_start);
        elements.try_reserve(1).map_err(allocation_error)?;
        elements.push(element);
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn compact_shaft_charges_each_cubic_generated_by_an_arc() {
    use merman_render_core::resources::{RenderResourcePolicy, ResourceLimitId};

    let commands = [
        ScenePathCommand::MoveTo([0.0, 0.0]),
        ScenePathCommand::ArcTo {
            radii: [5000.0, 5000.0],
            x_axis_rotation_deg: 0.0,
            large_arc: true,
            clockwise: true,
            end: [1000.0, 1000.0],
        },
    ];
    let meter = |limit| {
        OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
                .unwrap(),
        )
    };
    let mut elements = Vec::new();
    let ample = meter(100);
    shaft_elements(&commands, &mut elements, &ample).unwrap();
    assert!(elements.len() > commands.len() + 1);
    assert_eq!(ample.used(), commands.len() + elements.len() - 1);

    let mut partial = Vec::new();
    let limited = meter(ample.used() - 1);
    let error = shaft_elements(&commands, &mut partial, &limited).unwrap_err();
    assert!(matches!(error, Error::ResourceLimitExceeded(_)));
    assert_eq!(partial, &elements[..elements.len() - 1]);
}

#[cfg(test)]
#[test]
fn crossing_shaft_uses_foreign_caption_windows_and_preserves_its_arrow() {
    let own = Rect::new(15.0, -5.0, 35.0, 5.0);
    let other = Rect::new(25.0, -5.0, 45.0, 5.0);
    let ends = [
        ([0., 0.], [90., 0.]),
        ([0., 8.], [90., 8.]),
        ([30., 20.], [30., 4.]),
    ];
    let commands: Vec<_> = ends
        .into_iter()
        .flat_map(|(start, end)| {
            [
                ScenePathCommand::MoveTo(start),
                ScenePathCommand::LineTo(end),
            ]
        })
        .collect();
    let edges: Vec<_> = [Some(own), Some(other), None]
        .into_iter()
        .enumerate()
        .map(|(index, caption)| {
            let ([x0, y0], [x1, y1]) = ends[index];
            let start = Point::new(x0, y0);
            let end = Point::new(x1, y1);
            EdgeSpan {
                commands: 2 * index..2 * index + 2,
                #[cfg(feature = "layout-shoal-flat")]
                tips: [None; 2],
                stroke: SceneStroke::new(
                    solid_color(merman_theme_contract::v2::Color::rgb(0, 0, 0)),
                    2.0,
                ),
                authored_stroke_color: None,
                marker_width: Default::default(),
                marker_ink: [None, Some(Rect::from_center_size(end, (12.0, 12.0)))],
                shaft: Rect::from_points(start, end),
                caption,
            }
        })
        .collect();
    let work =
        OperationWorkMeter::new(merman_render_core::resources::RenderResourcePolicy::default());
    let mut elements = 3;
    let windows = shaft_windows(&edges, &commands, (true, &[]), &work, &mut elements).unwrap();
    assert_eq!(windows[0].holes, [own, other]);
    assert!(!windows[0].separate_markers);
    assert!(windows[1].holes.is_empty());
    assert_eq!(windows[2].holes, [own, other]);
    assert!(windows[2].separate_markers);
    assert_eq!(elements, 10);
    let title_only =
        shaft_windows(&edges, &commands, (false, &[other]), &work, &mut elements).unwrap();
    assert_eq!(title_only[0].holes, [other]);
    assert_eq!(title_only[2].holes, [other]);
    assert!(title_only[2].separate_markers);
    assert_eq!(elements, 17);
}

struct Caption<'a> {
    rows: Option<RetainedRows>,
    math: Option<super::text::MathLabel<'a>>,
    position: [f64; 2],
    size: f64,
    ink: SceneColor,
    plate: Option<SceneRect>,
    reserved_bounds: Rect,
}

pub(super) struct Captions<'a> {
    captions: Vec<Caption<'a>>,
    text_items: usize,
    font: SceneTextStyle<'a>,
    policy: NativeMathFallbackPolicy,
    row_count: usize,
    plate_count: usize,
    bounds: Option<Rect>,
    preflight_single_layer: bool,
}

impl<'a> Captions<'a> {
    pub(super) fn new(
        preflight_single_layer: bool,
        font: SceneTextStyle<'a>,
        policy: NativeMathFallbackPolicy,
    ) -> Self {
        Self {
            preflight_single_layer,
            captions: Vec::new(),
            text_items: 0,
            font,
            policy,
            row_count: 0,
            plate_count: 0,
            bounds: None,
        }
    }

    pub(super) fn push(
        &mut self,
        ctx: &FlowchartRenderCtx<'a>,
        hierarchy: &FlowchartHierarchyPlan<'_>,
        edge: FlowchartRenderEdgeRef<'_>,
        (label, origin, authored_ink): (Option<LayoutLabel>, (f64, f64), Option<SceneColor>),
        work: &Arc<OperationWorkMeter>,
        elements: &mut usize,
    ) -> Result<Option<Rect>> {
        let Some(raw) = ctx
            .model
            .edge_label_for_occurrence(edge.key, edge.edge)
            .filter(|text| !trim_html_collapsible_ascii_whitespace(text).is_empty())
        else {
            return Ok(None);
        };
        admit_token(raw, work)?;
        let math = contains_delimited_math(raw);
        if edge.edge.label_type.as_deref() == Some("markdown") && !math {
            return Err(unsupported(work, "flowchart-edge-label-text"));
        }
        let label = label.ok_or_else(|| unsupported(work, "flowchart-edge-label-placement"))?;
        if math && self.policy == NativeMathFallbackPolicy::Drop && label.width == 0.0 {
            return Ok(None);
        }
        if ![label.x, label.y, label.width, label.height]
            .into_iter()
            .all(f64::is_finite)
            || label.width <= 0.0
            || label.height <= 0.0
        {
            return Err(unsupported(work, "flowchart-edge-label-placement"));
        }
        let text_style = ctx.edge_style_plan.terminal_label_text_style(edge.key)?;
        let owner = Some(FlowchartSvgLabelOwner::Edge(edge.key.semantic_index()));
        let text = FlowchartSvgLabelRenderPlan::new_with_metrics_style(
            ctx.svg_label_sidecar,
            owner,
            raw,
            ctx.measurer,
            ctx.text_style,
            text_style,
            Some(FLOWCHART_EDGE_LABEL_WRAP_WIDTH),
            true,
            FlowchartSvgWidthMode::Bbox,
        );
        if !math && trim_html_collapsible_ascii_whitespace(text.plain_text()).is_empty() {
            return Ok(None);
        }
        let size = text_style.font_size;
        let text_bounds = flowchart_svg_edge_label_box(
            label.width,
            label.height,
            ctx.measurer
                .measure_svg_create_text_bbox_y_offset_px(text.plain_text(), text_style),
        );
        work.checkpoint(OperationPhase::Emit)?;
        let wrapped = (!math).then(|| text.wrapped_lines());
        work.checkpoint(OperationPhase::Emit)?;
        if wrapped.as_ref().is_some_and(|rows| rows.is_empty())
            || !size.is_finite()
            || size <= 0.0
            || !text_bounds.translate_y.is_finite()
        {
            return Err(unsupported(work, "flowchart-edge-label-metrics"));
        }

        let gap = Rect::from_center_size((label.x, label.y), (label.width, label.height));
        let native = prepare_native_label_paint(ctx, hierarchy, &label, origin)?;
        let cutout = native
            .as_ref()
            .and_then(|paint| paint.backplate)
            .filter(|plate| plate.fill_opacity < 1.0)
            .map_or(gap, |plate| gap.union(plate.bounds));
        let default_ink = &ctx.compatibility.node_text_color;
        let edge_style = ctx.edge_style_plan.edge_for(edge.key)?;
        let (ink, plate) = if let Some(native) = native {
            let ink = adaptive_edge_label_ink(edge_style, Some(native.backdrop), default_ink)
                .unwrap_or(default_ink);
            let plate = native.backplate.map(|plate| {
                let mut fill = solid_color(plate.fill);
                fill.alpha *= plate.fill_opacity;
                SceneRect {
                    bounds: scene_box(plate.bounds),
                    radius: plate.radius,
                    paint: ScenePaint {
                        fill: Some(fill),
                        stroke: plate
                            .stroke
                            .map(|(color, width)| SceneStroke::new(solid_color(color), width)),
                    },
                }
            });
            (ink, plate)
        } else {
            let raw_fill = ctx.compatibility.edge_label_background.trim();
            let plate = if raw_fill.eq_ignore_ascii_case("none") {
                None
            } else {
                let mut fill = resolved_color(raw_fill, work)?;
                fill.alpha *= 0.5;
                (fill.alpha > 0.0).then_some(SceneRect {
                    bounds: scene_box(gap),
                    radius: 0.0,
                    paint: ScenePaint {
                        fill: Some(fill),
                        stroke: None,
                    },
                })
            };
            (default_ink.as_str(), plate)
        };
        let ink = match authored_ink {
            Some(ink) => ink,
            None => resolved_color(ink, work)?,
        };
        let math = math
            .then(|| {
                super::text::MathLabel::prepare(
                    ctx,
                    owner,
                    raw,
                    scene_box(gap),
                    SceneTextAnchor::Middle,
                    SceneTextStyle {
                        size,
                        fill: ink,
                        ..self.font
                    },
                    (self.policy, work),
                )
            })
            .transpose()?;

        let extra = wrapped
            .as_ref()
            .map_or_else(
                || math.as_ref().map_or(0, super::text::MathLabel::len),
                |rows| rows.len() + 1,
            )
            .checked_add(usize::from(plate.is_some()))
            .ok_or_else(|| work.arithmetic_overflow())?;
        let first_caption = self.captions.is_empty();
        *elements = elements
            .checked_add(extra)
            .and_then(|count| {
                count.checked_add(usize::from(first_caption && self.preflight_single_layer))
            })
            .ok_or_else(|| work.arithmetic_overflow())?;
        work.preflight_svg_element_count(*elements, OperationPhase::Emit)?;
        work.charge_emit_work(
            extra
                .checked_add(usize::from(first_caption))
                .ok_or_else(|| work.arithmetic_overflow())?,
        )?;

        let rows = wrapped
            .as_ref()
            .map(|wrapped| RetainedRows::from_source_words(wrapped, work))
            .transpose()?;
        self.row_count = self
            .row_count
            .checked_add(rows.as_ref().map_or(0, RetainedRows::len))
            .ok_or_else(|| work.arithmetic_overflow())?;
        self.plate_count += usize::from(plate.is_some());
        self.text_items += math.as_ref().map_or(1, super::text::MathLabel::len);
        let bounds = plate.map_or(gap, |plate| {
            let bounds = plate.bounds;
            let outset = plate.paint.stroke.map_or(0.0, |stroke| stroke.width / 2.0);
            Rect::from_origin_size((bounds.x, bounds.y), (bounds.width, bounds.height))
                .inflate(outset, outset)
                .union(gap)
        });
        self.bounds = Some(self.bounds.map_or(bounds, |prior| prior.union(bounds)));
        reserve(&mut self.captions, 1)?;
        self.captions.push(Caption {
            rows,
            math,
            position: [label.x, label.y + text_bounds.translate_y],
            size,
            ink,
            plate,
            reserved_bounds: gap,
        });
        Ok(Some(cutout))
    }

    pub(super) fn bounds(&self) -> Option<Rect> {
        self.bounds
    }

    pub(super) fn item_count(&self) -> usize {
        self.text_items + self.plate_count
    }

    pub(super) fn runs(&self, work: &OperationWorkMeter) -> Result<Vec<SceneTextRun<'_>>> {
        if self.captions.is_empty() {
            return Ok(Vec::new());
        }
        work.charge_emit_work(self.row_count)?;
        let mut runs = Vec::new();
        reserve(&mut runs, self.row_count)?;
        for caption in &self.captions {
            for (index, text) in caption.rows.iter().flat_map(RetainedRows::iter).enumerate() {
                if runs.len().is_multiple_of(64) {
                    work.checkpoint(OperationPhase::Emit)?;
                }
                let [left, top] = caption.position;
                runs.push(SceneTextRun {
                    text,
                    position: [
                        left,
                        top + index as f64 * SVG_SOURCE_WORD_LINE_HEIGHT_EM * caption.size,
                    ],
                    dy: caption.size,
                });
            }
        }
        Ok(runs)
    }

    pub(super) fn items<'scene>(
        &'scene self,
        runs: &'scene [SceneTextRun<'scene>],
        font: SceneTextStyle<'scene>,
        work: &OperationWorkMeter,
    ) -> Result<Vec<SceneItem<'scene>>> {
        if self.captions.is_empty() {
            return Ok(Vec::new());
        }
        let count = self
            .text_items
            .checked_add(self.plate_count)
            .ok_or_else(|| work.arithmetic_overflow())?;
        work.charge_emit_work(count)?;
        let mut items = Vec::new();
        reserve(&mut items, count)?;
        let mut start = 0;
        for (index, caption) in self.captions.iter().enumerate() {
            if index.is_multiple_of(64) {
                work.checkpoint(OperationPhase::Emit)?;
            }
            if let Some(plate) = caption.plate {
                items.push(SceneItem::Rect(plate));
            }
            if let Some(math) = &caption.math {
                items.extend(math.items());
                continue;
            }
            let end = start + caption.rows.as_ref().map_or(0, RetainedRows::len);
            items.push(SceneItem::TextRuns(SceneTextRuns {
                runs: &runs[start..end],
                anchor: SceneTextAnchor::Middle,
                baseline: SceneTextBaseline::Alphabetic,
                text_length: None,
                reserved_bounds: Some(scene_box(caption.reserved_bounds)),
                style: SceneTextStyle {
                    size: caption.size,
                    fill: caption.ink,
                    ..font
                },
            }));
            start = end;
        }
        Ok(items)
    }
}

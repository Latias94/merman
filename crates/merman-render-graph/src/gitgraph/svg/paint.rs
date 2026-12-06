use std::collections::HashMap;

use euclid::{
    default::{Point2D, Vector2D},
    point2, vec2,
};
use merman_render_core::{
    Result, number_format::canonicalize_number, resources::OperationWorkMeter, text::TextMeasurer,
};

use super::viewport::{GitGraphViewport, LabelTransform};
use crate::gitgraph::{
    GitGraphBranchLayout, GitGraphCommitLayout, GitGraphDiagramLayout, GitGraphTypographyThemePlan,
    layout::{
        COMMIT_RADIUS, REDUX_BRANCH_LABEL_PADDING_Y, gitgraph_branch_label_rows,
        gitgraph_lr_branch_spine_y,
    },
    tags::{
        GitGraphTagSize, LR_TAG_OFFSET, PADDING_X as PX, PADDING_Y as PY, TAG_STACK_STEP,
        VERTICAL_TAG_TRANSLATION, gitgraph_commit_tag_label_height_px,
        gitgraph_commit_tag_label_width_px,
    },
    typography::{gitgraph_commit_label_is_visible, gitgraph_tags_in_output_order},
};

pub(in crate::gitgraph) const GITGRAPH_NAMED_COLOR_COUNT: usize = 8;
const DEFAULT_SVG_STROKE_OUTSET: f64 = 0.5;
pub(in crate::gitgraph) const NATIVE_REVERSE_STROKE_WIDTH: f64 = 2.0;
pub(in crate::gitgraph) const TAG_HOLE_RADIUS: f64 = 1.5;

#[derive(Clone, Copy)]
pub(in crate::gitgraph) struct PaintRect {
    pub origin: Point2D<f64>,
    pub size: Vector2D<f64>,
}

pub(in crate::gitgraph) struct BranchPaint<'a> {
    pub color_index: f64,
    pub ends: [Point2D<f64>; 2],
    pub rect: PaintRect,
    pub radius: f64,
    pub translation: Option<Vector2D<f64>>,
    pub text_origin: Point2D<f64>,
    pub rows: Vec<&'a str>,
}

#[derive(Clone, Copy)]
pub(in crate::gitgraph) struct PaintCircle {
    pub center: Point2D<f64>,
    pub radius: f64,
}

#[derive(Clone, Copy)]
pub(in crate::gitgraph) enum CommitGlyph {
    Normal(PaintCircle),
    Reverse(PaintCircle, [[Point2D<f64>; 2]; 2]),
    Highlight(PaintRect, PaintRect),
    Merge(PaintCircle, PaintCircle),
    CherryPick(PaintCircle, [PaintCircle; 2], [[Point2D<f64>; 2]; 2]),
}

pub(in crate::gitgraph) struct CommitLabelPaint<'a> {
    pub text: &'a str,
    pub rect: PaintRect,
    pub position: Point2D<f64>,
    pub transform: LabelTransform,
}

pub(in crate::gitgraph) struct TagPaint<'a> {
    pub text: &'a str,
    pub points: [Point2D<f64>; 6],
    pub hole: Point2D<f64>,
    pub position: Point2D<f64>,
    pub transform: LabelTransform,
    pub text_transform: LabelTransform,
}

pub(in crate::gitgraph) enum Layer {
    Branches,
    Arrows,
    Glyphs,
    Labels,
}

pub(in crate::gitgraph) enum GitGraphPaint<'a> {
    Begin(Layer),
    End,
    Branch(BranchPaint<'a>),
    Arrow {
        slot: usize,
        path: &'a str,
    },
    Glyph {
        slot: usize,
        id: &'a str,
        glyph: CommitGlyph,
    },
    CommitLabel(CommitLabelPaint<'a>),
    Tag(TagPaint<'a>),
}

/// Visits geometry in Mermaid's painter order and accumulates its SVG viewport in the same pass.
pub(in crate::gitgraph) fn paint_gitgraph_geometry<'a, 'w>(
    layout: &'a GitGraphDiagramLayout,
    typography: &GitGraphTypographyThemePlan,
    measurer: &dyn TextMeasurer,
    work: &'w OperationWorkMeter,
    mut paint: impl FnMut(GitGraphPaint<'a>) -> Result<()>,
) -> Result<GitGraphViewport<'w>> {
    let native = typography.native();
    let binding = typography.css_binding();
    let redux = binding.use_redux_geometry;
    let mut viewport = GitGraphViewport::new(work, native.is_some());
    let connector_outset = native.map_or(0.0, |theme| {
        canonicalize_number(theme.connector_width) / 2.0
    });
    let tag_outset = native.map_or(0.0, |theme| canonicalize_number(theme.stroke_width) / 2.0);

    let mut branch_indices = HashMap::new();
    for branch in &layout.branches {
        work.charge_emit_work(1 + branch.name.len().div_ceil(32))?;
        branch_indices.insert(branch.name.as_str(), branch.index);
    }
    if layout.show_branches {
        paint(GitGraphPaint::Begin(Layer::Branches))?;
        for branch in &layout.branches {
            work.charge_emit_work(1 + branch.name.len().div_ceil(32))?;
            let branch = branch_paint(layout, branch, typography, measurer);
            let ends = branch.ends;
            let PaintRect { origin, size } = branch.rect;
            let translation = LabelTransform::translate(branch.translation.unwrap_or_default());
            paint(GitGraphPaint::Branch(branch))?;
            viewport.branch_line(ends, connector_outset)?;
            viewport.rect(origin, size, translation, 0.0)?;
        }
        paint(GitGraphPaint::End)?;
    }

    paint(GitGraphPaint::Begin(Layer::Arrows))?;
    for arrow in &layout.arrows {
        work.charge_emit_work(1 + arrow.d.len().div_ceil(32))?;
        let slot = native.map_or_else(
            || {
                arrow
                    .class_index
                    .rem_euclid(GITGRAPH_NAMED_COLOR_COUNT as i64) as usize
            },
            |theme| theme.slot(arrow.class_index),
        );
        paint(GitGraphPaint::Arrow {
            slot,
            path: &arrow.d,
        })?;
        viewport.arrow(&arrow.d, connector_outset)?;
    }
    paint(GitGraphPaint::End)?;

    paint(GitGraphPaint::Begin(Layer::Glyphs))?;
    for commit in &layout.commits {
        work.charge_emit_work(1 + commit.branch.len().div_ceil(32))?;
        let branch = branch_indices
            .get(commit.branch.as_str())
            .copied()
            .unwrap_or(0);
        let slot = native.map_or_else(
            || binding.color_indices.commit_slot(branch),
            |theme| theme.slot(branch),
        );
        let glyph = CommitGlyph::new(commit, redux);
        paint(GitGraphPaint::Glyph {
            slot,
            id: &commit.id,
            glyph,
        })?;
        glyph.include_in(&mut viewport)?;
    }
    paint(GitGraphPaint::End)?;

    paint(GitGraphPaint::Begin(Layer::Labels))?;
    let commit_style = typography.commit_label_style();
    let tag_style = typography.tag_label_style();
    for commit in &layout.commits {
        work.charge_emit_work(1 + commit.id.len().div_ceil(32))?;
        if gitgraph_commit_label_is_visible(layout, commit) {
            let width = gitgraph_commit_tag_label_width_px(measurer, &commit.id, &commit_style);
            let height = gitgraph_commit_tag_label_height_px(measurer, &commit.id, &commit_style);
            let label = commit_label_paint(layout, commit, width, height);
            viewport.label_ink(
                measurer,
                label.text,
                &commit_style,
                label.position,
                width,
                label.transform,
            )?;
            viewport.rect(label.rect.origin, label.rect.size, label.transform, 0.0)?;
            paint(GitGraphPaint::CommitLabel(label))?;
        }

        let mut stack_size = GitGraphTagSize::default();
        let mut tags = Vec::new();
        for tag in gitgraph_tags_in_output_order(commit) {
            work.charge_emit_work(1 + tag.len().div_ceil(32))?;
            let size = typography
                .native_tag_size(tag)
                .unwrap_or_else(|| GitGraphTagSize::measure(measurer, tag, &tag_style));
            stack_size = stack_size.union(size);
            tags.push((tag, size.width));
        }
        for (index, (text, width)) in tags.into_iter().enumerate() {
            work.charge_emit_work(1)?;
            let tag = tag_paint(layout, commit, typography, stack_size, index, text, width);
            viewport.tag(tag.points, tag.transform, tag_outset)?;
            viewport.circle(tag.hole, TAG_HOLE_RADIUS, tag.transform, 0.0)?;
            viewport.label_ink(
                measurer,
                text,
                &tag_style,
                tag.position,
                width,
                tag.text_transform,
            )?;
            paint(GitGraphPaint::Tag(tag))?;
        }
    }
    paint(GitGraphPaint::End)?;
    Ok(viewport)
}

fn branch_paint<'a>(
    layout: &GitGraphDiagramLayout,
    branch: &'a GitGraphBranchLayout,
    typography: &GitGraphTypographyThemePlan,
    measurer: &dyn TextMeasurer,
) -> BranchPaint<'a> {
    let binding = typography.css_binding();
    let redux = binding.use_redux_geometry;
    let pos = branch.pos;
    let spine_y = gitgraph_lr_branch_spine_y(pos, redux);
    let direction = layout.direction.as_str();
    let ends = match direction {
        "TB" => [point2(pos, 30.0), point2(pos, layout.max_pos)],
        "BT" => [point2(pos, layout.max_pos), point2(pos, 30.0)],
        _ => [point2(0.0, spine_y), point2(layout.max_pos, spine_y)],
    };
    let color_index = typography.native().map_or_else(
        || binding.color_indices.branch_index(branch.index),
        |theme| theme.slot(branch.index) as f64,
    );
    let rows = gitgraph_branch_label_rows(&branch.name);
    let (width, height) = if redux {
        // Numbered branch labels acquire noteFontWeight only after prelayout.
        let style =
            typography.rendered_branch_label_style(binding.color_indices.branch_slot(branch.index));
        let visible = rows.iter().filter(|row| !row.is_empty());
        let row_span = visible.clone().count().saturating_sub(1);
        (
            visible
                .clone()
                .map(|row| measurer.measure_svg_preserved_tspan_text_bbox_width_px(row, &style))
                .fold(0.0_f64, f64::max),
            visible
                .map(|row| measurer.measure_svg_tspan_text_bbox_height_px(row, &style))
                .fold(0.0_f64, f64::max)
                + row_span as f64 * style.font_size,
        )
    } else {
        (branch.bbox_width.max(0.0), branch.bbox_height.max(0.0))
    };
    let pad_x = if redux { 16.0 } else { 0.0 };
    let pad_y = if redux {
        REDUX_BRANCH_LABEL_PADDING_Y
    } else {
        0.0
    };
    let (origin, translation, text_origin) = match direction {
        "TB" => (
            point2(pos - width / 2.0 - 10.0, 0.0),
            redux.then(|| vec2(-pad_x / 2.0 - 3.0, -pad_y - 10.0)),
            point2(
                pos - width / 2.0 - 5.0,
                if redux { -pad_y * 2.0 + 7.0 } else { 0.0 },
            ),
        ),
        "BT" => (
            point2(pos - width / 2.0 - 10.0, layout.max_pos),
            redux.then(|| vec2(-pad_x / 2.0 - 3.0, pad_y + 10.0)),
            point2(
                pos - width / 2.0 - 5.0,
                if redux {
                    layout.max_pos + pad_y * 2.0 + 4.0
                } else {
                    layout.max_pos
                },
            ),
        ),
        _ => {
            let rotate_pad = if layout.rotate_commit_label {
                30.0
            } else {
                0.0
            };
            (
                point2(-width - 4.0 - rotate_pad, -height / 2.0 + 10.0),
                Some(vec2(-19.0, spine_y - 12.0 - pad_y / 2.0)),
                point2(
                    -width - 14.0 - rotate_pad + pad_x / 2.0,
                    spine_y - height / 2.0 - 2.0,
                ),
            )
        }
    };
    BranchPaint {
        color_index,
        ends,
        rect: PaintRect {
            origin,
            size: vec2(width + 18.0 + pad_x, height + 4.0 + pad_y),
        },
        radius: if redux { 0.0 } else { 4.0 },
        translation,
        text_origin,
        rows,
    }
}

impl CommitGlyph {
    fn new(commit: &GitGraphCommitLayout, redux: bool) -> Self {
        let center = point2(commit.x, commit.y);
        let circle = PaintCircle {
            center,
            radius: if redux { 7.0 } else { COMMIT_RADIUS },
        };
        match commit.custom_type.unwrap_or(commit.commit_type) {
            1 => {
                let offset = if redux { 4.0 } else { 5.0 };
                let first = [center - vec2(offset, offset), center + vec2(offset, offset)];
                let second = [
                    center + vec2(-offset, offset),
                    center + vec2(offset, -offset),
                ];
                Self::Reverse(circle, [first, second])
            }
            2 => {
                let square = |half| PaintRect {
                    origin: center - vec2(half, half),
                    size: vec2(half * 2.0, half * 2.0),
                };
                Self::Highlight(square(circle.radius), square(if redux { 4.0 } else { 6.0 }))
            }
            3 => Self::Merge(
                circle,
                PaintCircle {
                    radius: if redux { 5.0 } else { 6.0 },
                    ..circle
                },
            ),
            4 => {
                let dots = [-3.0, 3.0].map(|dx| PaintCircle {
                    center: center + vec2(dx, 2.0),
                    radius: if redux { 2.5 } else { 2.75 },
                });
                let tip = center - vec2(0.0, 5.0);
                Self::CherryPick(
                    circle,
                    dots,
                    [3.0, -3.0].map(|dx| [center + vec2(dx, 1.0), tip]),
                )
            }
            _ => Self::Normal(circle),
        }
    }

    fn include_in(self, viewport: &mut GitGraphViewport<'_>) -> Result<()> {
        let identity = LabelTransform::default();
        let mut circle = |circle: PaintCircle, outset| {
            viewport.circle(circle.center, circle.radius, identity, outset)
        };
        match self {
            Self::Normal(outer) => circle(outer, DEFAULT_SVG_STROKE_OUTSET)?,
            Self::Reverse(outer, lines) => {
                circle(outer, DEFAULT_SVG_STROKE_OUTSET)?;
                for line in lines {
                    viewport.line(line, NATIVE_REVERSE_STROKE_WIDTH / 2.0)?;
                }
            }
            Self::Highlight(outer, inner) => {
                for rect in [outer, inner] {
                    viewport.rect(rect.origin, rect.size, identity, DEFAULT_SVG_STROKE_OUTSET)?;
                }
            }
            Self::Merge(outer, inner) => {
                circle(outer, DEFAULT_SVG_STROKE_OUTSET)?;
                circle(inner, DEFAULT_SVG_STROKE_OUTSET)?;
            }
            Self::CherryPick(outer, dots, lines) => {
                circle(outer, 0.0)?;
                for dot in dots {
                    circle(dot, 0.0)?;
                }
                for line in lines {
                    viewport.line(line, DEFAULT_SVG_STROKE_OUTSET)?;
                }
            }
        }
        Ok(())
    }
}

fn commit_label_paint<'a>(
    layout: &GitGraphDiagramLayout,
    commit: &'a GitGraphCommitLayout,
    width: f64,
    height: f64,
) -> CommitLabelPaint<'a> {
    let c = commit;
    let vertical = matches!(layout.direction.as_str(), "TB" | "BT");
    let (rect_origin, position) = if vertical {
        (
            point2(c.x - (width + 4.0 * PX + 5.0), c.y - 12.0),
            point2(c.x - (width + 4.0 * PX), c.y + height - 12.0),
        )
    } else {
        (
            point2(c.pos_with_offset - width / 2.0 - PY, c.y + 13.5),
            point2(c.pos_with_offset - width / 2.0, c.y + 25.0),
        )
    };
    let transform = if !layout.rotate_commit_label {
        LabelTransform::default()
    } else if vertical {
        LabelTransform::rotate(-45.0, point2(c.x, c.y), vec2(0.0, 0.0))
    } else {
        let x = -7.5 - ((width + 10.0) / 25.0) * 9.5;
        let y = 10.0 + (width / 25.0) * 8.5;
        LabelTransform::rotate(-45.0, point2(c.pos, c.y), vec2(x, y))
    };
    CommitLabelPaint {
        text: &c.id,
        rect: PaintRect {
            origin: rect_origin,
            size: vec2(width + 2.0 * PY, height + 2.0 * PY),
        },
        position,
        transform,
    }
}

fn tag_paint<'a>(
    layout: &GitGraphDiagramLayout,
    commit: &GitGraphCommitLayout,
    typography: &GitGraphTypographyThemePlan,
    stack: GitGraphTagSize,
    index: usize,
    text: &'a str,
    width: f64,
) -> TagPaint<'a> {
    let native = typography.native();
    let c = commit;
    let stack_step = native.map_or(TAG_STACK_STEP, |theme| stack.stack_step(theme.stroke_width));
    let y_off = index as f64 * stack_step;
    if matches!(layout.direction.as_str(), "TB" | "BT") {
        // Native tags stay below the horizontal departure from the commit.
        let y = if native.is_some() {
            c.pos
        } else {
            c.pos + y_off
        };
        let translation = native.map_or(
            vec2(VERTICAL_TAG_TRANSLATION, VERTICAL_TAG_TRANSLATION),
            |theme| stack.native_vertical_translation(theme, c.y - c.pos, index),
        );
        let pivot = point2(c.x, c.pos);
        return TagPaint {
            text,
            points: stack.vertical_outline(point2(c.x, y)),
            hole: point2(c.x + PX / 2.0, y),
            position: point2(c.x + 5.0, y + 3.0),
            transform: LabelTransform::rotate(45.0, pivot, translation),
            text_transform: LabelTransform::rotate(45.0, pivot, translation + vec2(PY, PY)),
        };
    }

    let offset = native.map_or(LR_TAG_OFFSET, |theme| {
        stack.lr_vertical_offset(theme.stroke_width)
    });
    let y = c.y - offset - y_off;
    let tip = if native.is_some() {
        c.pos - stack.lr_tip_offset()
    } else {
        c.pos - stack.width / 2.0 - PX / 2.0
    };
    let right = stack.lr_right_edge(c.pos_with_offset);
    let left = c.pos_with_offset - stack.width / 2.0 - PX;
    let h2 = stack.height / 2.0;
    TagPaint {
        text,
        points: [
            point2(tip, y + PY),
            point2(tip, y - PY),
            point2(left, y - h2 - PY),
            point2(right, y - h2 - PY),
            point2(right, y + h2 + PY),
            point2(left, y + h2 + PY),
        ],
        hole: point2(c.pos - stack.width / 2.0 + PX / 2.0, y),
        position: point2(
            c.pos_with_offset - width / 2.0,
            c.y - 16.0 - y_off - (offset - LR_TAG_OFFSET),
        ),
        transform: LabelTransform::default(),
        text_transform: LabelTransform::default(),
    }
}

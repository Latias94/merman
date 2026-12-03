use std::collections::HashMap;
use std::fmt::Write as _;

use euclid::{
    default::{Box2D, Point2D},
    point2,
};
use merman_model::families::git_graph::{GitGraphCommit, GitGraphDiagramModel};
use merman_render_core::{
    Bounds, Error, Result,
    config::{ConfigLookup, config_bool as cfg_bool, config_f64 as cfg_f64},
    resources::OperationWorkMeter,
    text::{TextMeasurer, TextStyle, trim_ecmascript_whitespace, trim_start_ecmascript_whitespace},
};

use super::{
    GitGraphArrowLayout, GitGraphBranchLayout, GitGraphCommitLayout, GitGraphDiagramLayout,
    GitGraphNativeStyle, GitGraphTypographyThemePlan,
    tags::{GitGraphTagSize, PADDING_X, PADDING_Y},
};

pub(super) fn resolve_gitgraph_title<'a>(
    model: &'a GitGraphDiagramModel,
    metadata_title: Option<&'a str>,
) -> Option<&'a str> {
    model
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .or_else(|| {
            metadata_title
                .map(str::trim)
                .filter(|title| !title.is_empty())
        })
}

const LAYOUT_OFFSET: f64 = 10.0;
const COMMIT_STEP: f64 = 40.0;
const DEFAULT_POS: f64 = 30.0;
pub(super) const COMMIT_RADIUS: f64 = 10.0;
pub(super) const REDUX_BRANCH_LABEL_PADDING_Y: f64 = 12.0;

const COMMIT_TYPE_MERGE: i64 = 3;
const ARROW_RADIUS: f64 = 20.0;
const ARROW_LANE_GAP: f64 = 10.0;

pub(super) fn gitgraph_theme_is_redux_geometry(theme: &str) -> bool {
    matches!(
        theme.trim(),
        "redux" | "redux-dark" | "redux-color" | "redux-dark-color"
    )
}

/// Whether Mermaid's GitGraph color-generated theme branch owns the commit-label background.
///
/// These themes deliberately emit a transparent label rectangle even when
/// `commitLabelBackground` has a configured value.
pub(super) fn gitgraph_theme_uses_color_gen(theme: &str) -> bool {
    matches!(
        theme.trim(),
        "redux" | "redux-dark" | "redux-color" | "redux-dark-color" | "neo" | "neo-dark"
    )
}

pub(super) fn gitgraph_lr_branch_spine_y(branch_pos: f64, use_redux_geometry: bool) -> f64 {
    if use_redux_geometry {
        branch_pos + REDUX_BRANCH_LABEL_PADDING_Y / 2.0 + 1.0
    } else {
        branch_pos - 2.0
    }
}

type CommitPosition = Point2D<f64>;
type BranchSequences<'a> = HashMap<&'a str, Vec<i64>>;

fn find_closest_parent<'a>(
    parents: &'a [String],
    dir: &str,
    commit_pos: &HashMap<&str, CommitPosition>,
) -> Option<&'a str> {
    let mut target: f64 = if dir == "BT" { f64::INFINITY } else { 0.0 };
    let mut closest: Option<&str> = None;
    for parent in parents {
        let Some(pos) = commit_pos.get(parent.as_str()) else {
            continue;
        };
        let parent_position = if dir == "TB" || dir == "BT" {
            pos.y
        } else {
            pos.x
        };
        if dir == "BT" {
            if parent_position <= target {
                closest = Some(parent.as_str());
                target = parent_position;
            }
        } else if parent_position >= target {
            closest = Some(parent.as_str());
            target = parent_position;
        }
    }
    closest
}

fn commit_axis_start_pos(dir: &str) -> f64 {
    if dir == "TB" || dir == "BT" {
        DEFAULT_POS
    } else {
        0.0
    }
}

fn branch_label_bbox_width_px(text: &str, style: &TextStyle, measurer: &dyn TextMeasurer) -> f64 {
    // Mermaid creates `<text><tspan xml:space="preserve">` and reads its `getBBox()`.
    // Keep that DOM measurement semantic intact so a host SvgBBox route can provide the exact
    // system-font result. The built-in deterministic profile remains the fallback.
    measurer
        .measure_svg_preserved_tspan_text_bbox_width_px(text, style)
        .max(0.0)
}

/// Projects a branch identity through Mermaid's `drawText` split and per-row trim.
pub(super) fn gitgraph_branch_label_rows(text: &str) -> Vec<&str> {
    let mut rows = Vec::new();
    let mut start = 0;
    for (index, ch) in text.char_indices() {
        if index < start {
            continue;
        }
        let rest = &text[index..];
        let after_break = match ch {
            '\n' => Some(&rest[1..]),
            '\\' => rest
                .strip_prefix("\\n")
                .or_else(|| rest.strip_prefix("\\N")),
            '<' if rest
                .get(..3)
                .is_some_and(|name| name.eq_ignore_ascii_case("<br")) =>
            {
                let rest = trim_start_ecmascript_whitespace(&rest[3..]);
                rest.strip_prefix('/').unwrap_or(rest).strip_prefix('>')
            }
            _ => None,
        };
        if let Some(after_break) = after_break {
            rows.push(trim_ecmascript_whitespace(&text[start..index]));
            start = text.len() - after_break.len();
        }
    }
    rows.push(trim_ecmascript_whitespace(&text[start..]));
    rows
}

fn should_reroute_arrow(
    commit_a: &GitGraphCommit,
    commit_b: &GitGraphCommit,
    p1: CommitPosition,
    p2: CommitPosition,
    branch_sequences: &BranchSequences<'_>,
    dir: &str,
    work_meter: &OperationWorkMeter,
) -> Result<bool> {
    if commit_b.seq <= commit_a.seq.saturating_add(1) {
        return Ok(false);
    }
    let commit_b_is_furthest = if dir == "TB" || dir == "BT" {
        p1.x < p2.x
    } else {
        p1.y < p2.y
    };
    let branch_to_get_curve = if commit_b_is_furthest {
        commit_b.branch.as_str()
    } else {
        commit_a.branch.as_str()
    };

    let Some(sequences) = branch_sequences.get(branch_to_get_curve) else {
        return Ok(false);
    };
    work_meter.charge(sequences.len().next_power_of_two().trailing_zeros() as usize + 1)?;
    let first = sequences.partition_point(|&seq| seq <= commit_a.seq);
    Ok(sequences.get(first).is_some_and(|&seq| seq < commit_b.seq))
}

const ROUTING_WORK_BATCH: usize = 64;

fn routing_any<T>(
    items: &[T],
    work_meter: &OperationWorkMeter,
    mut predicate: impl FnMut(&T) -> bool,
) -> Result<bool> {
    for batch in items.chunks(ROUTING_WORK_BATCH) {
        work_meter.charge(batch.len())?;
        if batch.iter().any(&mut predicate) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn find_lane(
    y1: f64,
    y2: f64,
    lanes: &mut Vec<f64>,
    depth: usize,
    work_meter: &OperationWorkMeter,
) -> Result<f64> {
    let candidate = y1 + (y1 - y2).abs() / 2.0;
    if depth > 5 {
        return Ok(candidate);
    }

    if !routing_any(lanes, work_meter, |lane| {
        let clear = (lane - candidate).abs() >= ARROW_LANE_GAP;
        !clear
    })? {
        lanes.push(candidate);
        return Ok(candidate);
    }

    let diff = (y1 - y2).abs();
    find_lane(y1, y2 - diff / 5.0, lanes, depth + 1, work_meter)
}

struct ArrowRouting<'a> {
    lanes: Vec<f64>,
    branch_lane_count: usize,
    vertical_tags: Vec<Box2D<f64>>,
    direction: &'a str,
    typography: &'a GitGraphTypographyThemePlan,
    work_meter: &'a OperationWorkMeter,
}

fn nearest_free_lane(
    preferred: f64,
    min_x: f64,
    max_x: f64,
    blocked: &mut [(f64, f64)],
    work_meter: &OperationWorkMeter,
) -> Result<Option<f64>> {
    let sort_work = blocked
        .len()
        .checked_mul((usize::BITS - blocked.len().saturating_sub(1).leading_zeros()) as usize)
        .ok_or_else(|| work_meter.arithmetic_overflow())?;
    work_meter.charge(sort_work)?;
    blocked.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut best: Option<f64> = None;
    let mut start = min_x;
    for (index, (lo, hi)) in blocked.iter().copied().chain([(max_x, max_x)]).enumerate() {
        if index % ROUTING_WORK_BATCH == 0 {
            work_meter.charge((blocked.len() - index + 1).min(ROUTING_WORK_BATCH))?;
        }
        let end = lo.min(max_x);
        if start <= end {
            let lane = preferred.clamp(start, end);
            if best.is_none_or(|best| (lane - preferred).abs() < (best - preferred).abs()) {
                best = Some(lane);
            }
        }
        start = start.max(hi);
        if start > max_x {
            break;
        }
    }
    Ok(best)
}

fn native_vertical_bypass_lane(
    p1: CommitPosition,
    p2: CommitPosition,
    routing: &mut ArrowRouting<'_>,
) -> Result<f64> {
    let work_meter = routing.work_meter;
    let (left, right) = if p1.x < p2.x { (p1, p2) } else { (p2, p1) };
    let top = left.y.min(right.y);
    let bottom = left.y.max(right.y);
    let bend = COMMIT_RADIUS.min((bottom - top) / 2.0);
    let mut min_x = left.x + ARROW_LANE_GAP;
    let mut max_x = right.x - ARROW_LANE_GAP;
    let mut blocked = Vec::new();
    for batch in routing.vertical_tags.chunks(ROUTING_WORK_BATCH) {
        work_meter.charge(batch.len())?;
        for tag in batch {
            if tag.max.x <= left.x
                || tag.min.x >= right.x
                || tag.max.y <= top
                || tag.min.y >= bottom
            {
                continue;
            }
            // An obstacle on an endpoint row also limits that horizontal leg.
            if tag.min.y < left.y && left.y < tag.max.y {
                max_x = max_x.min(tag.min.x);
            }
            if tag.min.y < right.y && right.y < tag.max.y {
                min_x = min_x.max(tag.max.x);
            }
            blocked.push((tag.min.x - bend, tag.max.x + bend));
        }
    }

    if blocked.is_empty() {
        return find_lane(left.x, right.x, &mut routing.lanes, 0, work_meter);
    }

    let preferred = left.x.midpoint(right.x);
    let occupied = |axis: &f64| (axis - ARROW_LANE_GAP, axis + ARROW_LANE_GAP);
    let (branches, bypasses) = routing.lanes.split_at(routing.branch_lane_count);
    for batch in branches.chunks(ROUTING_WORK_BATCH) {
        work_meter.charge(batch.len())?;
        blocked.extend(batch.iter().map(occupied));
    }
    let Some(clear_lane) = nearest_free_lane(preferred, min_x, max_x, &mut blocked, work_meter)?
    else {
        return find_lane(left.x, right.x, &mut routing.lanes, 0, work_meter);
    };
    // In a crowded gap, sharing a bypass lane keeps the tag and branch axes clear.
    let lane = if routing_any(bypasses, work_meter, |axis| {
        (axis - clear_lane).abs() < ARROW_LANE_GAP
    })? {
        for batch in bypasses.chunks(ROUTING_WORK_BATCH) {
            work_meter.charge(batch.len())?;
            blocked.extend(batch.iter().map(occupied));
        }
        nearest_free_lane(preferred, min_x, max_x, &mut blocked, work_meter)?.unwrap_or(clear_lane)
    } else {
        clear_lane
    };
    routing.lanes.push(lane);
    Ok(lane)
}

fn native_lr_tag_lead(native: &GitGraphNativeStyle, size: GitGraphTagSize) -> f64 {
    LAYOUT_OFFSET + size.lr_tip_offset() + native.tag_stroke_clearance() + PADDING_Y
}

fn native_arrow_path(
    p1: CommitPosition,
    p2: CommitPosition,
    bypass: bool,
    secondary_merge: bool,
    lead: f64,
    vertical: bool,
    routing: &mut ArrowRouting<'_>,
) -> Result<String> {
    if p1.x == p2.x || p1.y == p2.y {
        return Ok(format!("M {} {} L {} {}", p1.x, p1.y, p2.x, p2.y));
    }

    let entry_x = p2.x - lead;
    let points = if bypass {
        // Occupancy is a branch-axis coordinate in every orientation.
        if vertical {
            let lane = native_vertical_bypass_lane(p1, p2, routing)?;
            [p1, point2(lane, p1.y), point2(lane, p2.y), p2, p2]
        } else {
            let lane = find_lane(
                p1.y.min(p2.y),
                p1.y.max(p2.y),
                &mut routing.lanes,
                0,
                routing.work_meter,
            )?;
            [
                p1,
                point2(p1.x, lane),
                point2(entry_x, lane),
                point2(entry_x, p2.y),
                p2,
            ]
        }
    } else if !vertical && secondary_merge {
        [p1, point2(entry_x, p1.y), point2(entry_x, p2.y), p2, p2]
    } else {
        let corner = if vertical && !secondary_merge {
            point2(p2.x, p1.y)
        } else {
            point2(p1.x, p2.y)
        };
        [p1, corner, p2, p2, p2]
    };

    let mut d = format!("M {} {}", p1.x, p1.y);
    for points in points.windows(3) {
        let [previous, corner, next] = [points[0], points[1], points[2]];
        let incoming = corner - previous;
        let outgoing = next - corner;
        let turn = incoming.cross(outgoing);
        if turn == 0.0 {
            continue;
        }
        let in_len = incoming.length();
        let out_len = outgoing.length();
        let limit: f64 = if bypass || (lead > 0.0 && next == p2) {
            // The terminal bend stays below the tag outline as it joins the commit's branch.
            COMMIT_RADIUS
        } else {
            ARROW_RADIUS
        };
        // Consecutive corners share a leg, so each can consume at most half of it.
        let radius = limit.min(in_len / 2.0).min(out_len / 2.0);
        let start = corner - incoming * (radius / in_len);
        let end = corner + outgoing * (radius / out_len);
        let sweep = u8::from(turn > 0.0);
        let _ = write!(
            d,
            " L {} {} A {radius} {radius}, 0, 0, {sweep}, {} {}",
            start.x, start.y, end.x, end.y,
        );
    }
    let _ = write!(d, " L {} {}", p2.x, p2.y);
    Ok(d)
}

fn draw_arrow(
    commit_a: &GitGraphCommit,
    commit_b: &GitGraphCommit,
    branch_sequences: &BranchSequences<'_>,
    commit_pos: &HashMap<&str, CommitPosition>,
    branch_index: &HashMap<&str, usize>,
    routing: &mut ArrowRouting<'_>,
    tag_lead: f64,
) -> Result<Option<GitGraphArrowLayout>> {
    let dir = routing.direction;
    let (Some(&p1), Some(&p2)) = (
        commit_pos.get(commit_a.id.as_str()),
        commit_pos.get(commit_b.id.as_str()),
    ) else {
        return Ok(None);
    };
    let arrow_needs_rerouting = should_reroute_arrow(
        commit_a,
        commit_b,
        p1,
        p2,
        branch_sequences,
        dir,
        routing.work_meter,
    )?;
    let secondary_merge =
        commit_b.commit_type == COMMIT_TYPE_MERGE && commit_b.parents.first() != Some(&commit_a.id);
    let vertical = dir == "TB" || dir == "BT";
    let towards_later_branch = if vertical { p1.x < p2.x } else { p1.y < p2.y };
    let color_branch = if secondary_merge || (arrow_needs_rerouting && !towards_later_branch) {
        &commit_a.branch
    } else {
        &commit_b.branch
    };
    let class_index = branch_index
        .get(color_branch.as_str())
        .copied()
        .unwrap_or(0) as i64;
    let d = if routing.typography.native().is_some() {
        let lead = if !vertical && towards_later_branch {
            tag_lead
        } else {
            0.0
        };
        native_arrow_path(
            p1,
            p2,
            arrow_needs_rerouting,
            secondary_merge,
            lead,
            vertical,
            routing,
        )?
    } else {
        let Some(path) =
            classic_arrow_path(p1, p2, arrow_needs_rerouting, secondary_merge, routing)?
        else {
            return Ok(None);
        };
        path
    };
    Ok(Some(GitGraphArrowLayout {
        from: commit_a.id.clone(),
        to: commit_b.id.clone(),
        class_index,
        d,
    }))
}

fn classic_arrow_path(
    p1: CommitPosition,
    p2: CommitPosition,
    arrow_needs_rerouting: bool,
    secondary_merge: bool,
    routing: &mut ArrowRouting<'_>,
) -> Result<Option<String>> {
    let dir = routing.direction;
    let lanes = &mut routing.lanes;
    let work_meter = routing.work_meter;
    let mut line_def: Option<String> = None;
    if arrow_needs_rerouting {
        let arc = "A 10 10, 0, 0, 0,";
        let arc2 = "A 10 10, 0, 0, 1,";
        let radius = 10.0;
        let offset = 10.0;

        let line_y = if p1.y < p2.y {
            find_lane(p1.y, p2.y, lanes, 0, work_meter)?
        } else {
            find_lane(p2.y, p1.y, lanes, 0, work_meter)?
        };
        let line_x = if p1.x < p2.x {
            find_lane(p1.x, p2.x, lanes, 0, work_meter)?
        } else {
            find_lane(p2.x, p1.x, lanes, 0, work_meter)?
        };

        if dir == "TB" {
            if p1.x < p2.x {
                line_def = Some(format!(
                    "M {} {} L {} {} {} {} {} L {} {} {} {} {} L {} {}",
                    p1.x,
                    p1.y,
                    line_x - radius,
                    p1.y,
                    arc2,
                    line_x,
                    p1.y + offset,
                    line_x,
                    p2.y - radius,
                    arc,
                    line_x + offset,
                    p2.y,
                    p2.x,
                    p2.y
                ));
            } else {
                line_def = Some(format!(
                    "M {} {} L {} {} {} {} {} L {} {} {} {} {} L {} {}",
                    p1.x,
                    p1.y,
                    line_x + radius,
                    p1.y,
                    arc,
                    line_x,
                    p1.y + offset,
                    line_x,
                    p2.y - radius,
                    arc2,
                    line_x - offset,
                    p2.y,
                    p2.x,
                    p2.y
                ));
            }
        } else if dir == "BT" {
            if p1.x < p2.x {
                line_def = Some(format!(
                    "M {} {} L {} {} {} {} {} L {} {} {} {} {} L {} {}",
                    p1.x,
                    p1.y,
                    line_x - radius,
                    p1.y,
                    arc,
                    line_x,
                    p1.y - offset,
                    line_x,
                    p2.y + radius,
                    arc2,
                    line_x + offset,
                    p2.y,
                    p2.x,
                    p2.y
                ));
            } else {
                line_def = Some(format!(
                    "M {} {} L {} {} {} {} {} L {} {} {} {} {} L {} {}",
                    p1.x,
                    p1.y,
                    line_x + radius,
                    p1.y,
                    arc2,
                    line_x,
                    p1.y - offset,
                    line_x,
                    p2.y + radius,
                    arc,
                    line_x - offset,
                    p2.y,
                    p2.x,
                    p2.y
                ));
            }
        } else if p1.y < p2.y {
            line_def = Some(format!(
                "M {} {} L {} {} {} {} {} L {} {} {} {} {} L {} {}",
                p1.x,
                p1.y,
                p1.x,
                line_y - radius,
                arc,
                p1.x + offset,
                line_y,
                p2.x - radius,
                line_y,
                arc2,
                p2.x,
                line_y + offset,
                p2.x,
                p2.y
            ));
        } else {
            line_def = Some(format!(
                "M {} {} L {} {} {} {} {} L {} {} {} {} {} L {} {}",
                p1.x,
                p1.y,
                p1.x,
                line_y + radius,
                arc2,
                p1.x + offset,
                line_y,
                p2.x - radius,
                line_y,
                arc,
                p2.x,
                line_y - offset,
                p2.x,
                p2.y
            ));
        }
    } else {
        let arc = "A 20 20, 0, 0, 0,";
        let arc2 = "A 20 20, 0, 0, 1,";
        let radius = 20.0;
        let offset = 20.0;

        if dir == "TB" {
            if p1.x < p2.x {
                if secondary_merge {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p1.x,
                        p2.y - radius,
                        arc,
                        p1.x + offset,
                        p2.y,
                        p2.x,
                        p2.y
                    ));
                } else {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p2.x - radius,
                        p1.y,
                        arc2,
                        p2.x,
                        p1.y + offset,
                        p2.x,
                        p2.y
                    ));
                }
            }

            if p1.x > p2.x {
                if secondary_merge {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p1.x,
                        p2.y - radius,
                        arc2,
                        p1.x - offset,
                        p2.y,
                        p2.x,
                        p2.y
                    ));
                } else {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p2.x + radius,
                        p1.y,
                        arc,
                        p2.x,
                        p1.y + offset,
                        p2.x,
                        p2.y
                    ));
                }
            }

            if p1.x == p2.x {
                line_def = Some(format!("M {} {} L {} {}", p1.x, p1.y, p2.x, p2.y));
            }
        } else if dir == "BT" {
            if p1.x < p2.x {
                if secondary_merge {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p1.x,
                        p2.y + radius,
                        arc2,
                        p1.x + offset,
                        p2.y,
                        p2.x,
                        p2.y
                    ));
                } else {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p2.x - radius,
                        p1.y,
                        arc,
                        p2.x,
                        p1.y - offset,
                        p2.x,
                        p2.y
                    ));
                }
            }

            if p1.x > p2.x {
                if secondary_merge {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p1.x,
                        p2.y + radius,
                        arc,
                        p1.x - offset,
                        p2.y,
                        p2.x,
                        p2.y
                    ));
                } else {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p2.x + radius,
                        p1.y,
                        arc2,
                        p2.x,
                        p1.y - offset,
                        p2.x,
                        p2.y
                    ));
                }
            }

            if p1.x == p2.x {
                line_def = Some(format!("M {} {} L {} {}", p1.x, p1.y, p2.x, p2.y));
            }
        } else {
            if p1.y < p2.y {
                if secondary_merge {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p2.x - radius,
                        p1.y,
                        arc2,
                        p2.x,
                        p1.y + offset,
                        p2.x,
                        p2.y
                    ));
                } else {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p1.x,
                        p2.y - radius,
                        arc,
                        p1.x + offset,
                        p2.y,
                        p2.x,
                        p2.y
                    ));
                }
            }

            if p1.y > p2.y {
                if secondary_merge {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p2.x - radius,
                        p1.y,
                        arc,
                        p2.x,
                        p1.y - offset,
                        p2.x,
                        p2.y
                    ));
                } else {
                    line_def = Some(format!(
                        "M {} {} L {} {} {} {} {} L {} {}",
                        p1.x,
                        p1.y,
                        p1.x,
                        p2.y + radius,
                        arc2,
                        p1.x + offset,
                        p2.y,
                        p2.x,
                        p2.y
                    ));
                }
            }

            if p1.y == p2.y {
                line_def = Some(format!("M {} {} L {} {}", p1.x, p1.y, p2.x, p2.y));
            }
        }
    }

    Ok(line_def)
}

pub(super) fn layout_gitgraph_diagram_typed(
    model: &GitGraphDiagramModel,
    effective_config: &dyn ConfigLookup,
    typography_theme: &GitGraphTypographyThemePlan,
    measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
) -> Result<GitGraphDiagramLayout> {
    let _ = model.diagram_type.as_str();

    let direction = if model.direction.trim().is_empty() {
        "LR".to_string()
    } else {
        model.direction.trim().to_string()
    };

    let rotate_commit_label =
        cfg_bool(effective_config, &["gitGraph", "rotateCommitLabel"]).unwrap_or(true);
    let show_commit_label =
        cfg_bool(effective_config, &["gitGraph", "showCommitLabel"]).unwrap_or(true);
    let show_branches = cfg_bool(effective_config, &["gitGraph", "showBranches"]).unwrap_or(true);
    let diagram_padding = cfg_f64(effective_config, &["gitGraph", "diagramPadding"]).unwrap_or(8.0);
    let parallel_commits =
        cfg_bool(effective_config, &["gitGraph", "parallelCommits"]).unwrap_or(false);
    let use_redux_geometry = typography_theme.css_binding().use_redux_geometry;
    let native = typography_theme.native();
    let vertical = direction == "TB" || direction == "BT";
    let mirror_parallel_bt_axis = direction == "BT" && parallel_commits;

    // Upstream gitGraph uses SVG `getBBox()` probes for branch label widths and heights while the
    // `drawText(...)` nodes inherit Mermaid's global font config. Preparation resolves that
    // inheritance once so layout and the terminal stylesheet cannot diverge.
    let label_style = typography_theme.branch_label_style();
    let mut tag_branch_gaps: HashMap<&str, f64> = HashMap::new();
    let mut relative_tag_bounds = Vec::new();
    if let Some(native) = native.filter(|_| vertical) {
        let commit_offset = if mirror_parallel_bt_axis {
            0.0
        } else {
            LAYOUT_OFFSET
        };
        let stroke_clearance = native.tag_stroke_clearance();
        for commit in model
            .commits
            .iter()
            .filter(|commit| !commit.tags.is_empty())
        {
            work_meter.charge(commit.tags.len())?;
            let size = typography_theme.native_tag_stack_size(&commit.tags);
            let bounds =
                size.native_vertical_stack_bounds(native, commit_offset, commit.tags.len());
            let gap = bounds.max.x
                + COMMIT_RADIUS
                + ARROW_LANE_GAP
                + native.stroke_width.max(stroke_clearance)
                + PADDING_Y;
            let branch_gap = tag_branch_gaps.entry(&commit.branch).or_default();
            *branch_gap = branch_gap.max(gap);
            relative_tag_bounds.push((
                commit.id.as_str(),
                bounds.inflate(stroke_clearance + PADDING_Y, stroke_clearance),
            ));
        }
    }

    let mut branches: Vec<GitGraphBranchLayout> = Vec::new();
    let mut branch_pos: HashMap<&str, f64> = HashMap::new();
    let mut branch_index: HashMap<&str, usize> = HashMap::new();
    let mut pos = 0.0;
    for (i, b) in model.branches.iter().enumerate() {
        let rows = gitgraph_branch_label_rows(&b.name);
        // Empty tspans are retained in the DOM without advancing the SVG text position.
        let visible_rows = rows.iter().filter(|row| !row.is_empty());
        let row_span = visible_rows.clone().count().saturating_sub(1);
        let bbox_w = visible_rows
            .clone()
            .map(|row| branch_label_bbox_width_px(row, &label_style, measurer))
            .fold(0.0_f64, f64::max);
        let bbox_h = visible_rows
            .map(|row| measurer.measure_svg_tspan_text_bbox_height_px(row, &label_style))
            .fold(0.0_f64, f64::max)
            + row_span as f64 * label_style.font_size;
        branch_pos.insert(b.name.as_str(), pos);
        branch_index.insert(b.name.as_str(), i);

        branches.push(GitGraphBranchLayout {
            name: b.name.clone(),
            index: i as i64,
            pos,
            bbox_width: bbox_w.max(0.0),
            bbox_height: bbox_h.max(0.0),
        });

        let branch_gap = 50.0
            + if rotate_commit_label { 40.0 } else { 0.0 }
            + if vertical { bbox_w.max(0.0) / 2.0 } else { 0.0 };
        pos += branch_gap.max(tag_branch_gaps.get(b.name.as_str()).copied().unwrap_or(0.0));
    }

    work_meter.preflight(model.commits.len())?;
    let mut commits_by_id = HashMap::new();
    let mut commit_order = Vec::with_capacity(model.commits.len());
    for (index, commit) in model.commits.iter().enumerate() {
        work_meter.charge(1)?;
        commits_by_id.insert(commit.id.as_str(), index);
        commit_order.push(index);
    }
    commit_order.sort_by_key(|&index| model.commits[index].seq);
    let mut branch_sequences = BranchSequences::new();
    for &index in &commit_order {
        work_meter.charge(1)?;
        let commit = &model.commits[index];
        if index == commits_by_id[commit.id.as_str()] {
            branch_sequences
                .entry(commit.branch.as_str())
                .or_default()
                .push(commit.seq);
        }
    }

    let mut position_order = commit_order.clone();
    let parent_direction = if mirror_parallel_bt_axis && native.is_some() {
        // The native BT pass still places commits in chronological order before mirroring.
        "TB"
    } else {
        &direction
    };
    if direction == "BT" && !mirror_parallel_bt_axis {
        position_order.reverse();
    }

    let mut commit_pos: HashMap<&str, CommitPosition> = HashMap::new();
    let mut lr_tag_right_edges: HashMap<&str, f64> = HashMap::new();
    let mut lr_tag_sizes = HashMap::new();
    let mut commits: Vec<GitGraphCommitLayout> = Vec::new();
    let mut max_pos: f64 = 0.0;
    let mut cur_pos = commit_axis_start_pos(&direction);

    if native.is_some() && !vertical {
        for &index in &position_order {
            let tags = &model.commits[index].tags;
            if !tags.is_empty() {
                work_meter.charge(tags.len())?;
                lr_tag_sizes.insert(index, typography_theme.native_tag_stack_size(tags));
            }
        }
    }

    for index in position_order {
        let resolved_index = commits_by_id[model.commits[index].id.as_str()];
        let commit = &model.commits[resolved_index];

        if parallel_commits {
            if !commit.parents.is_empty() {
                if let Some(closest_parent) =
                    find_closest_parent(&commit.parents, parent_direction, &commit_pos)
                    && let Some(parent_position) = commit_pos.get(closest_parent)
                {
                    if mirror_parallel_bt_axis {
                        cur_pos = parent_position.y + COMMIT_STEP + LAYOUT_OFFSET;
                    } else if direction == "TB" {
                        cur_pos = parent_position.y + COMMIT_STEP;
                    } else if direction == "BT" {
                        let current_position = commit_pos
                            .get(commit.id.as_str())
                            .copied()
                            .unwrap_or_else(|| point2(0.0, 0.0));
                        cur_pos = current_position.y - COMMIT_STEP;
                    } else {
                        cur_pos = parent_position.x + COMMIT_STEP;
                    }
                }
            } else {
                cur_pos = commit_axis_start_pos(&direction);
            }
        }

        let Some(branch_lane) = branch_pos.get(commit.branch.as_str()).copied() else {
            return Err(Error::InvalidModel {
                message: format!("unknown branch for commit {}: {}", commit.id, commit.branch),
            });
        };

        if let Some(native) = native
            && let Some(&size) = lr_tag_sizes.get(&resolved_index)
        {
            let lead = native_lr_tag_lead(native, size);
            let y = gitgraph_lr_branch_spine_y(branch_lane, use_redux_geometry);
            for parent in commit
                .parents
                .iter()
                .filter_map(|id| commit_pos.get(id.as_str()))
            {
                if parent.y < y {
                    // Leave room outside the tag tip for the turn and the source bullet.
                    cur_pos = cur_pos.max(parent.x + lead + COMMIT_RADIUS - LAYOUT_OFFSET);
                }
            }

            let branch = commit.branch.as_str();
            if let Some(&right) = lr_tag_right_edges.get(branch) {
                // Keep the last stack's outline across intervening untagged commits.
                cur_pos =
                    cur_pos.max(right + size.lr_tip_offset() + native.stroke_width + PADDING_X);
            }
            lr_tag_right_edges.insert(branch, size.lr_right_edge(cur_pos + LAYOUT_OFFSET));
        }

        let pos_with_offset = if mirror_parallel_bt_axis {
            cur_pos
        } else {
            cur_pos + LAYOUT_OFFSET
        };
        let (x, y) = if vertical {
            (branch_lane, pos_with_offset)
        } else {
            (
                pos_with_offset,
                gitgraph_lr_branch_spine_y(branch_lane, use_redux_geometry),
            )
        };
        commit_pos.insert(commit.id.as_str(), point2(x, y));

        let text_bytes = commit
            .tags
            .iter()
            .try_fold(commit.message.len(), |bytes, tag| {
                bytes.checked_add(tag.len())
            })
            .ok_or_else(|| work_meter.arithmetic_overflow())?;
        if text_bytes != 0 {
            work_meter.charge(text_bytes)?;
        }
        commits.push(GitGraphCommitLayout {
            id: commit.id.clone(),
            message: commit.message.clone(),
            seq: commit.seq,
            commit_type: commit.commit_type,
            custom_type: commit.custom_type,
            custom_id: commit.custom_id,
            tags: commit.tags.clone(),
            parents: commit.parents.clone(),
            branch: commit.branch.clone(),
            pos: cur_pos,
            pos_with_offset,
            x,
            y,
        });

        cur_pos += COMMIT_STEP + LAYOUT_OFFSET;
        max_pos = max_pos.max(cur_pos);
    }

    if mirror_parallel_bt_axis && !commits.is_empty() {
        // Mermaid lays out `parallelCommits` in sequence order, then mirrors the commit axis for
        // bottom-to-top rendering. Doing the mirror after parent placement keeps branch timelines
        // compact instead of treating the reversed parse order as a new linear timeline.
        let mirror_axis = max_pos - DEFAULT_POS;
        max_pos -= 2.0 * LAYOUT_OFFSET;

        for commit in &mut commits {
            let y = mirror_axis - commit.y;
            commit.pos = y;
            commit.pos_with_offset = y;
            commit.y = y;
        }

        for position in commit_pos.values_mut() {
            position.y = mirror_axis - position.y;
        }
    }

    let lanes: Vec<f64> = if show_branches {
        branches
            .iter()
            .map(|branch| {
                if direction == "TB" || direction == "BT" {
                    branch.pos
                } else {
                    gitgraph_lr_branch_spine_y(branch.pos, use_redux_geometry)
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut vertical_tags = Vec::new();
    for batch in relative_tag_bounds.chunks(ROUTING_WORK_BATCH) {
        work_meter.charge(batch.len())?;
        vertical_tags.extend(
            batch
                .iter()
                .filter_map(|(id, bounds)| Some(bounds.translate(commit_pos.get(id)?.to_vector()))),
        );
    }
    let mut routing = ArrowRouting {
        branch_lane_count: lanes.len(),
        lanes,
        vertical_tags,
        direction: &direction,
        typography: typography_theme,
        work_meter,
    };

    let mut arrows: Vec<GitGraphArrowLayout> = Vec::new();
    // Mermaid draws arrows by iterating insertion order of the commits map. The DB inserts commits
    // in sequence order, so iterate by `seq` regardless of direction.
    for index in commit_order {
        let commit_b = &model.commits[index];
        let tag_lead = native
            .zip(lr_tag_sizes.get(&index))
            .map_or(0.0, |(native, &size)| native_lr_tag_lead(native, size));
        for parent in &commit_b.parents {
            work_meter.charge(1)?;
            let Some(&parent_index) = commits_by_id.get(parent.as_str()) else {
                continue;
            };
            if let Some(mut a) = draw_arrow(
                &model.commits[parent_index],
                commit_b,
                &branch_sequences,
                &commit_pos,
                &branch_index,
                &mut routing,
                tag_lead,
            )? {
                if typography_theme.native().is_none() {
                    a.class_index = typography_theme
                        .css_binding()
                        .color_indices
                        .commit_slot(a.class_index) as i64;
                }
                arrows.push(a);
            }
        }
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    for b in &branches {
        if direction == "TB" || direction == "BT" {
            min_x = min_x.min(b.pos);
            max_x = max_x.max(b.pos);
            min_y = min_y.min(DEFAULT_POS.min(max_pos));
            max_y = max_y.max(DEFAULT_POS.max(max_pos));
        } else {
            let spine_y = gitgraph_lr_branch_spine_y(b.pos, use_redux_geometry);
            min_y = min_y.min(spine_y);
            max_y = max_y.max(spine_y);
            min_x = min_x.min(0.0);
            max_x = max_x.max(max_pos);
            let label_left =
                -b.bbox_width - 4.0 - if rotate_commit_label { 30.0 } else { 0.0 } - 19.0;
            min_x = min_x.min(label_left);
        }
    }

    for c in &commits {
        let r = if use_redux_geometry {
            7.0
        } else {
            COMMIT_RADIUS
        };
        min_x = min_x.min(c.x - r);
        min_y = min_y.min(c.y - r);
        max_x = max_x.max(c.x + r);
        max_y = max_y.max(c.y + r);
    }

    let bounds = if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite()
    {
        Some(Bounds {
            min_x: min_x - diagram_padding,
            min_y: min_y - diagram_padding,
            max_x: max_x + diagram_padding,
            max_y: max_y + diagram_padding,
        })
    } else {
        None
    };

    Ok(GitGraphDiagramLayout {
        bounds,
        direction,
        rotate_commit_label,
        show_branches,
        show_commit_label,
        parallel_commits,
        diagram_padding,
        max_pos,
        branches,
        commits,
        arrows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::families::git_graph::{GitGraphBranch, GitGraphCommit, GitGraphDiagramModel};
    use merman_model::{OperationControl, OperationPhase};
    use merman_render_core::resources::{RenderResourcePolicy, ResourceLimitId};
    use merman_render_core::text::DeterministicTextMeasurer;
    use serde_json::json;
    use std::cell::RefCell;

    fn layout_gitgraph_diagram_typed(
        model: &GitGraphDiagramModel,
        config: &dyn ConfigLookup,
        typography: &GitGraphTypographyThemePlan,
        measurer: &dyn TextMeasurer,
    ) -> Result<GitGraphDiagramLayout> {
        super::layout_gitgraph_diagram_typed(
            model,
            config,
            typography,
            measurer,
            &OperationWorkMeter::new(RenderResourcePolicy::interactive()),
        )
    }

    fn commit(id: &str, seq: i64, parents: &[&str], branch: &str) -> GitGraphCommit {
        GitGraphCommit {
            id: id.to_string(),
            message: id.to_string(),
            seq,
            commit_type: 0,
            tags: Vec::new(),
            parents: parents.iter().map(|p| (*p).to_string()).collect(),
            branch: branch.to_string(),
            custom_type: None,
            custom_id: Some(true),
        }
    }

    #[test]
    fn arrow_reroute_uses_the_selected_branch_and_excludes_both_endpoints() {
        let parent = commit("a", 1, &[], "main");
        let child = commit("b", 5, &["a"], "side");
        let index = BranchSequences::from([("main", vec![1, 2, 5]), ("side", vec![1, 5, 6])]);
        let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let start = point2(0.0, 0.0);
        let end = point2(50.0, 90.0);
        assert!(!should_reroute_arrow(&parent, &child, start, end, &index, "LR", &meter).unwrap());
        assert!(should_reroute_arrow(&parent, &child, end, start, &index, "TB", &meter).unwrap());
        let before = meter.used();
        let adjacent = commit("next", 2, &["a"], "main");
        assert!(
            !should_reroute_arrow(&parent, &adjacent, start, end, &index, "LR", &meter).unwrap()
        );
        assert_eq!(meter.used(), before);
    }

    #[test]
    fn single_branch_uses_linear_work_for_two_thousand_commits() {
        let model_for = |count: i64| GitGraphDiagramModel {
            diagram_type: "gitGraph".to_owned(),
            branches: vec![GitGraphBranch {
                name: "main".to_owned(),
            }],
            commits: (0..count)
                .map(|seq| {
                    let id = format!("C{seq}");
                    let parent = format!("C{}", seq - 1);
                    let parents = [parent.as_str()];
                    let mut entry = commit(&id, seq, if seq == 0 { &[] } else { &parents }, "main");
                    entry.message.clear();
                    entry
                })
                .collect(),
            current_branch: "main".to_owned(),
            direction: "LR".to_owned(),
            title: None,
            acc_title: None,
            acc_descr: None,
            warning_facts: Vec::new(),
        };
        let config = super::super::test_config(json!({}));
        let measurer = DeterministicTextMeasurer::default();
        for count in [1000, 2000] {
            let expected_work = 3 * count - 1;
            let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, expected_work)
                .unwrap();
            let meter = OperationWorkMeter::new(policy);
            let model = model_for(count as i64);
            let (layout, _) = super::super::prepare_gitgraph_diagram_with_work_meter(
                &model, &config, None, &measurer, &meter,
            )
            .unwrap();
            assert_eq!(layout.arrows.len(), count - 1);
            assert_eq!(meter.used(), expected_work);
            assert!(
                layout
                    .arrows
                    .iter()
                    .enumerate()
                    .all(|(index, arrow)| arrow.from == format!("C{index}")
                        && arrow.to == format!("C{}", index + 1)
                        && !arrow.d.contains('A'))
            );

            let control = OperationControl::new();
            control.cancel_after_checkpoints(2 * count + 3);
            let cancelled = OperationWorkMeter::new_with_control(policy, control);
            let Err(Error::Cancelled(error)) =
                super::super::prepare_gitgraph_diagram_with_work_meter(
                    &model, &config, None, &measurer, &cancelled,
                )
            else {
                panic!("expected cancellation in the edge pass");
            };
            assert_eq!(error.phase, OperationPhase::Layout);
            assert_eq!(cancelled.used(), 2 * count + 1);
        }
    }

    fn typography_plan(config: &serde_json::Value) -> GitGraphTypographyThemePlan {
        GitGraphTypographyThemePlan::resolve(&super::super::test_config(config.clone()))
    }

    fn work_test_graph(commits: Vec<GitGraphCommit>) -> GitGraphDiagramModel {
        GitGraphDiagramModel {
            diagram_type: "gitGraph".into(),
            commits,
            branches: ["main", "side"]
                .map(|name| GitGraphBranch { name: name.into() })
                .into(),
            current_branch: "main".into(),
            direction: "LR".into(),
            title: None,
            acc_title: None,
            acc_descr: None,
            warning_facts: Vec::new(),
        }
    }

    #[test]
    fn native_tag_stack_work_is_charged_once_for_multiple_incoming_edges() {
        let mut tagged = commit("target", 1, &["parent-a", "parent-b"], "side");
        tagged.tags = vec!["release".into(); 32];
        let tag_count = tagged.tags.len();
        let model = work_test_graph(vec![
            commit("parent-a", 0, &[], "main"),
            commit("parent-b", 0, &[], "main"),
            tagged,
        ]);
        let text_bytes: usize = model
            .commits
            .iter()
            .map(|commit| commit.message.len() + commit.tags.iter().map(String::len).sum::<usize>())
            .sum();
        let work = 2 * model.commits.len() + 2 + tag_count + text_bytes;
        let meter = OperationWorkMeter::new(
            RenderResourcePolicy::interactive()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, work)
                .unwrap(),
        );
        let layout = super::layout_gitgraph_diagram_typed(
            &model,
            &super::super::test_config(json!({})),
            &native_typography_plan(),
            &DeterministicTextMeasurer::default(),
            &meter,
        )
        .unwrap();
        assert_eq!(layout.arrows.len(), 2);
        assert!(
            layout
                .arrows
                .iter()
                .all(|arrow| arrow.to == "target" && arrow.d.contains('A'))
        );
        assert_eq!(meter.used(), work);
    }

    #[test]
    fn duplicate_commit_ids_charge_resolved_text_for_every_layout_record() {
        let mut resolved = commit("same", 1, &[], "main");
        resolved.message = "é".repeat(256);
        resolved.tags = vec!["雪".repeat(128), "λ".to_owned()];
        let text_bytes =
            resolved.message.len() + resolved.tags.iter().map(String::len).sum::<usize>();
        let model = work_test_graph(vec![commit("same", 0, &[], "main"), resolved]);
        let work = 2 * model.commits.len() + 2 * text_bytes;
        let prepare = |limit| {
            let meter = OperationWorkMeter::new(
                RenderResourcePolicy::interactive()
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
                    .unwrap(),
            );
            let result = super::layout_gitgraph_diagram_typed(
                &model,
                &super::super::test_config(json!({})),
                &typography_plan(&json!({})),
                &DeterministicTextMeasurer::default(),
                &meter,
            );
            (result, meter.used())
        };
        let (result, used) = prepare(work);
        let layout = result.unwrap();
        assert_eq!(layout.commits.len(), 2);
        assert!(layout.commits.iter().all(|commit| {
            commit.seq == 1
                && commit.message == model.commits[1].message
                && commit.tags == model.commits[1].tags
        }));
        assert_eq!(used, work);

        let (result, used) = prepare(work - 1);
        assert!(matches!(result, Err(Error::ResourceLimitExceeded(error)) if error.actual == work));
        assert_eq!(used, work - text_bytes);
    }

    #[test]
    fn detour_lane_scan_charges_batches_and_observes_cancellation() {
        let policy = RenderResourcePolicy::interactive();
        let control = OperationControl::new();
        let meter = OperationWorkMeter::new_with_control(policy, control.clone());
        let mut lanes = vec![1000.0; 2 * ROUTING_WORK_BATCH + 1];
        control.cancel_after_checkpoints(1);
        assert!(matches!(
            find_lane(0.0, 100.0, &mut lanes, 0, &meter),
            Err(Error::Cancelled(error)) if error.phase == OperationPhase::Layout
        ));
        assert_eq!(meter.used(), ROUTING_WORK_BATCH);
        assert_eq!(lanes.len(), 2 * ROUTING_WORK_BATCH + 1);

        let meter = OperationWorkMeter::new(policy);
        assert_eq!(find_lane(0.0, 100.0, &mut lanes, 0, &meter).unwrap(), 50.0);
        assert_eq!(meter.used(), 2 * ROUTING_WORK_BATCH + 1);
    }

    #[test]
    fn native_vertical_detour_meters_obstacle_collection_and_sorting() {
        let typography = native_typography_plan();
        let obstacle_count = 2 * ROUTING_WORK_BATCH + 1;
        let route = |meter: &OperationWorkMeter| {
            let mut routing = ArrowRouting {
                lanes: vec![0.0, 100.0],
                branch_lane_count: 2,
                vertical_tags: vec![
                    Box2D::new(point2(45.0, 45.0), point2(55.0, 55.0));
                    obstacle_count
                ],
                direction: "TB",
                typography: &typography,
                work_meter: meter,
            };
            native_vertical_bypass_lane(point2(0.0, 0.0), point2(100.0, 100.0), &mut routing)
        };

        let policy = RenderResourcePolicy::interactive();
        let meter = OperationWorkMeter::new(policy);
        assert_eq!(route(&meter).unwrap(), 45.0 - COMMIT_RADIUS);
        let obstacle_list_len = obstacle_count + 2;
        let sort_work = obstacle_list_len * 8;
        assert!(meter.used() > obstacle_list_len + sort_work);

        let tight = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, obstacle_list_len)
                .unwrap(),
        );
        assert!(matches!(
            route(&tight),
            Err(Error::ResourceLimitExceeded(error))
                if error.actual == obstacle_list_len + sort_work
        ));
        assert_eq!(tight.used(), obstacle_list_len);

        let control = OperationControl::new();
        let cancelled = OperationWorkMeter::new_with_control(policy, control.clone());
        control.cancel_after_checkpoints(1);
        assert!(matches!(route(&cancelled), Err(Error::Cancelled(_))));
        assert_eq!(cancelled.used(), ROUTING_WORK_BATCH);
    }

    fn native_typography_plan() -> GitGraphTypographyThemePlan {
        let theme = merman_theme_contract::v2::ThemeCompiler::new()
            .compile_json(
                br#"{
                    "schema_version": 2, "extends": "paper",
                    "typography": {"sans": ["GitGraphMeasure", "sans-serif"], "body_family": "sans", "base_size_px": 23}
                }"#,
                None,
            )
            .expect("compile GitGraph typography fixture");
        GitGraphTypographyThemePlan::for_native(&Default::default(), theme.family("gitGraph"))
    }

    #[test]
    fn font_size_ignores_top_level_font_size() {
        let cfg = json!({
            "fontSize": 22,
            "themeVariables": {
                "fontFamily": "\"courier new\", courier, monospace;",
            },
        });

        assert_eq!(typography_plan(&cfg).branch_label_style().font_size, 16.0);
    }

    #[test]
    fn font_size_honors_theme_variable_font_size() {
        let cfg = json!({
            "fontSize": 10,
            "themeVariables": {
                "fontSize": "24px",
            },
        });

        assert_eq!(typography_plan(&cfg).branch_label_style().font_size, 24.0);
    }

    #[test]
    fn branch_label_widths_use_rendered_tspan_bbox() {
        #[derive(Default)]
        struct BranchLabelMeasurer {
            calls: RefCell<Vec<String>>,
        }

        impl TextMeasurer for BranchLabelMeasurer {
            fn measure(
                &self,
                _text: &str,
                _style: &TextStyle,
            ) -> merman_render_core::text::TextMetrics {
                panic!("GitGraph branch labels must use the rendered tspan DOM operation")
            }

            fn measure_svg_text_computed_length_px(&self, _text: &str, _style: &TextStyle) -> f64 {
                panic!("getComputedTextLength must not stand in for tspan getBBox")
            }

            fn measure_svg_raw_text_bbox_width_px(&self, _text: &str, _style: &TextStyle) -> f64 {
                panic!("a direct text-node bbox must not stand in for a child-tspan bbox")
            }

            fn measure_svg_tspan_text_bbox_width_px(&self, text: &str, _style: &TextStyle) -> f64 {
                self.calls.borrow_mut().push(text.to_string());
                123.456_789
            }
        }

        let measurer = BranchLabelMeasurer::default();
        let style = TextStyle {
            font_family: Some("\"trebuchet ms\", verdana, arial, sans-serif".to_string()),
            font_size: 16.0,
            font_weight: None,
            font_style: None,
        };

        assert_eq!(
            branch_label_bbox_width_px("main", &style, &measurer),
            123.456_789
        );
        assert_eq!(
            branch_label_bbox_width_px("feature  spaced", &style, &measurer),
            123.456_789
        );
        assert_eq!(&*measurer.calls.borrow(), &["main", "feature  spaced"]);
    }

    #[test]
    fn branch_label_rows_match_draw_text_breaks_trim_and_empty_rows() {
        for (text, expected) in [
            (" left  right ", vec!["left  right"]),
            (" left\n right ", vec!["left", "right"]),
            (r" left\n right ", vec!["left", "right"]),
            (r" left\N right ", vec!["left", "right"]),
            ("left<br/>right<BR >tail", vec!["left", "right", "tail"]),
            ("left<br\u{feff}/>right", vec!["left", "right"]),
            ("\nleft\n\nright\n", vec!["", "left", "", "right", ""]),
            ("left</br>right", vec!["left</br>right"]),
            ("left<br\u{0085}>right", vec!["left<br\u{0085}>right"]),
            ("\u{feff}left\u{feff}", vec!["left"]),
            ("\u{0085}left\u{0085}", vec!["\u{0085}left\u{0085}"]),
        ] {
            assert_eq!(gitgraph_branch_label_rows(text), expected, "{text:?}");
        }
    }

    #[test]
    fn layout_measures_branch_rows_with_one_em_spacing_and_preserves_lane_identity() {
        let config = json!({});
        let typography = native_typography_plan();
        let style = typography.branch_label_style();
        let measurer = DeterministicTextMeasurer::default();
        for direction in ["LR", "TB", "BT"] {
            let mut model = GitGraphDiagramModel {
                diagram_type: "gitGraph".to_string(),
                branches: ["wide branch name", "tail"]
                    .into_iter()
                    .map(|name| GitGraphBranch {
                        name: name.to_string(),
                    })
                    .collect(),
                commits: Vec::new(),
                current_branch: "wide branch name".to_string(),
                direction: direction.to_string(),
                title: None,
                acc_title: None,
                acc_descr: None,
                warning_facts: Vec::new(),
            };
            let control =
                layout_gitgraph_diagram_typed(&model, &config, &typography, &measurer).unwrap();
            for name in [
                " short\n wide branch name ",
                r" short\n wide branch name ",
                "short<br/>wide branch name",
                "short\n\nwide branch name",
                "\nshort\nwide branch name\n",
            ] {
                model.branches[0].name = name.to_string();
                model.current_branch = name.to_string();
                let layout =
                    layout_gitgraph_diagram_typed(&model, &config, &typography, &measurer).unwrap();
                assert_eq!(layout.branches[0].name, name);
                assert_eq!(
                    layout.branches[0].bbox_width,
                    control.branches[0].bbox_width
                );
                assert_eq!(
                    layout.branches[0].bbox_height,
                    control.branches[0].bbox_height + style.font_size,
                );
                assert_eq!(layout.branches[1].pos, control.branches[1].pos);
            }
        }
    }

    #[test]
    fn layout_measures_every_branch_with_the_resolved_typography_plan() {
        #[derive(Default)]
        struct RecordingMeasurer {
            calls: RefCell<Vec<(String, TextStyle)>>,
        }

        impl TextMeasurer for RecordingMeasurer {
            fn measure(
                &self,
                text: &str,
                style: &TextStyle,
            ) -> merman_render_core::text::TextMetrics {
                self.calls
                    .borrow_mut()
                    .push((text.to_string(), style.clone()));
                merman_render_core::text::TextMetrics {
                    width: 42.0,
                    height: 17.0,
                    line_count: 1,
                }
            }
        }

        let model = GitGraphDiagramModel {
            diagram_type: "gitGraph".to_string(),
            branches: vec![GitGraphBranch {
                name: "main".to_string(),
            }],
            commits: Vec::new(),
            current_branch: "main".to_string(),
            direction: "LR".to_string(),
            title: None,
            acc_title: None,
            acc_descr: None,
            warning_facts: Vec::new(),
        };
        let config = json!({});
        let typography = native_typography_plan();
        let measurer = RecordingMeasurer::default();

        let layout = layout_gitgraph_diagram_typed(&model, &config, &typography, &measurer)
            .expect("layout GitGraph with direct typography");

        assert_eq!(layout.branches.len(), 1);
        let calls = measurer.calls.borrow();
        assert!(!calls.is_empty());
        assert!(calls.iter().all(|(text, style)| {
            text == "main"
                && style.font_family.as_deref() == Some(r#""GitGraphMeasure", sans-serif"#)
                && style.font_size == 23.0
        }));
    }

    #[test]
    fn lr_layout_uses_mermaid_11_16_branch_spine_geometry() {
        let measurer = DeterministicTextMeasurer::default();

        for (theme, expected_y) in [("default", -2.0), ("redux", 7.0)] {
            let model = GitGraphDiagramModel {
                diagram_type: "gitGraph".to_string(),
                branches: vec![GitGraphBranch {
                    name: "main".to_string(),
                }],
                commits: vec![commit("1", 0, &[], "main"), commit("2", 1, &["1"], "main")],
                current_branch: "main".to_string(),
                direction: "LR".to_string(),
                title: None,
                acc_title: None,
                acc_descr: None,
                warning_facts: Vec::new(),
            };
            let cfg = json!({
                "theme": theme,
                "gitGraph": {
                    "rotateCommitLabel": false
                }
            });

            let typography = typography_plan(&cfg);
            let layout =
                layout_gitgraph_diagram_typed(&model, &cfg, &typography, &measurer).unwrap();

            assert_eq!(layout.commits[0].y, expected_y, "theme={theme}");
            assert_eq!(layout.commits[1].y, expected_y, "theme={theme}");
            assert_eq!(
                layout.arrows[0].d,
                format!("M 10 {expected_y} L 60 {expected_y}"),
                "theme={theme}"
            );
        }
    }

    #[test]
    fn parallel_lr_unconnected_branches_restart_commit_axis() {
        let model = GitGraphDiagramModel {
            diagram_type: "gitGraph".to_string(),
            branches: ["main", "dev", "v2", "feat"]
                .into_iter()
                .map(|name| GitGraphBranch {
                    name: name.to_string(),
                })
                .collect(),
            commits: vec![
                commit("1-abcdefg", 0, &[], "feat"),
                commit("2-abcdefg", 1, &["1-abcdefg"], "feat"),
                commit("3-abcdefg", 2, &[], "main"),
                commit("4-abcdefg", 3, &[], "dev"),
                commit("5-abcdefg", 4, &[], "v2"),
                commit("6-abcdefg", 5, &["3-abcdefg"], "main"),
            ],
            current_branch: "main".to_string(),
            direction: "LR".to_string(),
            title: None,
            acc_title: None,
            acc_descr: None,
            warning_facts: Vec::new(),
        };
        let cfg = json!({ "gitGraph": { "parallelCommits": true } });
        let measurer = DeterministicTextMeasurer::default();
        let typography = typography_plan(&cfg);
        let layout = layout_gitgraph_diagram_typed(&model, &cfg, &typography, &measurer).unwrap();

        let x_by_id = layout
            .commits
            .iter()
            .map(|c| (c.id.as_str(), c.x))
            .collect::<HashMap<_, _>>();

        assert_eq!(x_by_id["1-abcdefg"], 10.0);
        assert_eq!(x_by_id["2-abcdefg"], 60.0);
        assert_eq!(x_by_id["3-abcdefg"], 10.0);
        assert_eq!(x_by_id["4-abcdefg"], 10.0);
        assert_eq!(x_by_id["5-abcdefg"], 10.0);
        assert_eq!(x_by_id["6-abcdefg"], 60.0);
        assert_eq!(layout.max_pos, 100.0);
    }

    #[test]
    fn parallel_bt_commits_use_mirrored_compact_axis() {
        let model = GitGraphDiagramModel {
            diagram_type: "gitGraph".to_string(),
            branches: ["main", "develop", "feature"]
                .into_iter()
                .map(|name| GitGraphBranch {
                    name: name.to_string(),
                })
                .collect(),
            commits: vec![
                commit("1-abcdefg", 0, &[], "main"),
                commit("2-abcdefg", 1, &["1-abcdefg"], "main"),
                commit("3-abcdefg", 2, &["2-abcdefg"], "develop"),
                commit("4-abcdefg", 3, &["3-abcdefg"], "develop"),
                commit("5-abcdefg", 4, &["2-abcdefg"], "feature"),
                commit("6-abcdefg", 5, &["5-abcdefg"], "feature"),
                commit("7-abcdefg", 6, &["2-abcdefg"], "main"),
                commit("8-abcdefg", 7, &["7-abcdefg"], "main"),
            ],
            current_branch: "main".to_string(),
            direction: "BT".to_string(),
            title: None,
            acc_title: None,
            acc_descr: None,
            warning_facts: Vec::new(),
        };
        let cfg = json!({ "gitGraph": { "parallelCommits": true } });
        let measurer = DeterministicTextMeasurer::default();
        let typography = typography_plan(&cfg);
        let layout = layout_gitgraph_diagram_typed(&model, &cfg, &typography, &measurer).unwrap();

        let y_by_id = layout
            .commits
            .iter()
            .map(|c| (c.id.as_str(), c.y))
            .collect::<HashMap<_, _>>();

        assert_eq!(y_by_id["1-abcdefg"], 170.0);
        assert_eq!(y_by_id["2-abcdefg"], 120.0);
        assert_eq!(y_by_id["3-abcdefg"], 70.0);
        assert_eq!(y_by_id["4-abcdefg"], 20.0);
        assert_eq!(y_by_id["5-abcdefg"], 70.0);
        assert_eq!(y_by_id["6-abcdefg"], 20.0);
        assert_eq!(y_by_id["7-abcdefg"], 70.0);
        assert_eq!(y_by_id["8-abcdefg"], 20.0);
        assert_eq!(layout.max_pos, 210.0);
    }
}

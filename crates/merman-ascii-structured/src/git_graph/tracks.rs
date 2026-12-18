//! Deterministic orthogonal tracks. Crossings never silently become ancestry junctions.

use crate::error::AsciiError;
use crate::resource::ResourceContext;
use crate::safe_text::{SafeTextLine, charge_text_layout};
use crate::{AsciiCharset, AsciiRenderOptions, Result};
use merman_ascii_core::{AsciiColorRole as Role, canvas::Canvas, primitives::Glyphs};
use merman_model::families::git_graph::GitGraphDiagramModel;
use std::collections::HashMap;

const NONE: usize = usize::MAX;
const LEFT: u8 = 1;
const RIGHT: u8 = 2;
const UP: u8 = 4;
const DOWN: u8 = 8;

pub(super) enum Admission {
    Spatial(Tracks),
    Records(&'static str),
}

/// A common source can split away from a commit. Different sources can join only at
/// their actual child marker, never at a shared approach channel before that child.
#[derive(Clone, Copy)]
struct Owners([usize; 2]);

impl Owners {
    fn intersects(self, other: Self) -> bool {
        self.0.iter().any(|&id| id != NONE && other.0.contains(&id))
    }

    fn connects(self, other: Self, node: usize) -> bool {
        if node != NONE {
            self.0.contains(&node) && other.0.contains(&node)
        } else {
            self.0[0] != NONE && self.0[0] == other.0[0]
        }
    }

    fn join(&mut self, other: Self, node: usize) -> bool {
        if self.0 == [NONE; 2] {
            *self = other;
            return true;
        }
        if !self.connects(other, node) {
            return false;
        }
        if node != NONE {
            self.0 = [node, NONE];
        } else if self.0[1] != other.0[1] {
            self.0[1] = NONE;
        }
        true
    }
}

#[derive(Clone, Copy)]
struct Cell {
    directions: u8,
    horizontal: Owners,
    vertical: Owners,

    node: usize,
    arrow: u8,
}

impl Cell {
    const EMPTY: Self = Self {
        directions: 0,
        horizontal: Owners([NONE; 2]),
        vertical: Owners([NONE; 2]),

        node: NONE,
        arrow: 0,
    };

    fn crossing(self) -> bool {
        self.directions & (LEFT | RIGHT) != 0
            && self.directions & (UP | DOWN) != 0
            && !self.horizontal.connects(self.vertical, self.node)
    }

    fn glyph(self, charset: AsciiCharset) -> char {
        if self.arrow != 0 {
            return match self.arrow {
                LEFT => '<',
                RIGHT => '>',
                UP => '^',
                _ => 'v',
            };
        }
        if self.crossing() {
            return match charset {
                AsciiCharset::Ascii => 'x',
                _ => '╳',
            };
        }
        if charset == AsciiCharset::Ascii {
            return match (self.directions & 3 != 0, self.directions & 12 != 0) {
                (true, true) => '+',
                (true, false) => '-',
                (false, true) => '|',
                (false, false) => ' ',
            };
        }
        match self.directions {
            0 => ' ',
            1..=3 => '─',
            4 | 8 | 12 => '│',
            5 => '╯',
            6 => '╰',
            9 => '╮',
            10 => '╭',
            7 => '┴',
            11 => '┬',
            13 => '┤',
            14 => '├',
            _ => '┼',
        }
    }
}

pub(super) struct Tracks {
    cells: Vec<Cell>,
    width: usize,
    height: usize,
    pitch: usize,
    lanes: Vec<usize>,
    labels: Vec<String>,
    branches: Vec<String>,
    margin: usize,
}

#[derive(Clone, Copy)]
enum Direction {
    Lr,
    Tb,
    Bt,
}

struct Coordinates {
    direction: Direction,
    times: Vec<usize>,
    branch_pitch: usize,
    end: usize,
}

impl Coordinates {
    fn point(&self, time: usize, branch: usize) -> (usize, usize) {
        match self.direction {
            Direction::Lr => (time, branch),
            Direction::Tb => (branch, time + 2),
            Direction::Bt => (branch, self.end - time + 2),
        }
    }

    fn commit(&self, index: usize, lane: usize) -> (usize, usize) {
        self.point(self.times[index], lane * self.branch_pitch)
    }
}

pub(super) fn plan(
    model: &GitGraphDiagramModel,
    config: &merman_model::MermaidConfig,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
) -> Result<Admission> {
    // Preflight input-sized indexing before any allocation or hash work.
    resources.charge_layout_work(
        resources.checked_work_add(model.commits.len(), model.branches.len())?,
    )?;
    if config
        .as_value()
        .get("gitGraph")
        .and_then(|config| config.get("parallelCommits"))
        .and_then(|value| value.as_bool())
        == Some(true)
    {
        return Ok(Admission::Records(
            "parallelCommits requires a different event axis; complete records follow.",
        ));
    }
    for warning in &model.warning_facts {
        charge_text_layout(resources, &warning.rule_id)?;
        if warning.rule_id == merman_model::warnings::GIT_GRAPH_DUPLICATE_COMMIT_WARNING_RULE_ID {
            return Ok(Admission::Records(
                "source commit IDs were overwritten; remaining model facts and warnings are preserved.",
            ));
        }
    }
    if model.commits.is_empty() {
        return Ok(Admission::Records("No commits"));
    }
    let direction = match model.direction.as_str() {
        "LR" => Direction::Lr,
        "TB" => Direction::Tb,
        "BT" => Direction::Bt,
        _ => {
            return Ok(Admission::Records(
                "unknown source direction; model order is preserved.",
            ));
        }
    };
    let mut branches = HashMap::new();
    branches
        .try_reserve(model.branches.len())
        .map_err(|_| allocation_error())?;
    for (index, branch) in model.branches.iter().enumerate() {
        charge_text_layout(resources, &branch.name)?;
        if branches.insert(branch.name.as_str(), index).is_some() {
            return Ok(Admission::Records(
                "repeated branch names are ambiguous; branch occurrences are preserved.",
            ));
        }
    }
    let mut ids = HashMap::new();
    ids.try_reserve(model.commits.len())
        .map_err(|_| allocation_error())?;
    let mut lanes = reserved(model.commits.len())?;
    for (index, commit) in model.commits.iter().enumerate() {
        charge_text_layout(resources, &commit.id)?;
        charge_text_layout(resources, &commit.branch)?;
        if ids.insert(commit.id.as_str(), index).is_some() {
            return Ok(Admission::Records(
                "repeated commit IDs are ambiguous; C keys identify occurrences.",
            ));
        }
        if index > 0 && commit.seq <= model.commits[index - 1].seq {
            return Ok(Admission::Records(
                "commit sequence is not chronological; model order is preserved.",
            ));
        }
        let Some(&lane) = branches.get(commit.branch.as_str()) else {
            return Ok(Admission::Records(
                "a commit has no unique declared branch; literal branch names are preserved.",
            ));
        };
        lanes.push(lane);
    }
    let mut latest = reserved(model.branches.len())?;
    latest.resize(model.branches.len(), None);
    let mut edges = reserved(resources.checked_work_mul(model.commits.len(), 2)?)?;
    for (child, commit) in model.commits.iter().enumerate() {
        resources.charge_layout_work(1)?;
        if commit.parents.len() > 2
            || (commit.commit_type != 4
                && commit.parents.len() == 2
                && commit.parents[0] == commit.parents[1])
        {
            return Ok(Admission::Records(
                "parent multiplicity requires explicit ordered references.",
            ));
        }
        let lane = lanes[child];
        let first_on_branch = latest[lane].is_none();
        for (number, parent) in commit.parents.iter().enumerate() {
            charge_text_layout(resources, parent)?;
            let Some(&parent) = ids.get(parent.as_str()).filter(|&&parent| parent < child) else {
                return Ok(Admission::Records(
                    "some parents are external or out of order; explicit references are preserved.",
                ));
            };
            if commit.commit_type == 4 && number == 1 {
                // Mermaid stores the picked source in parents[1], but it is not ancestry.
                continue;
            }
            let source_lane = lanes[parent];
            if source_lane == lane && latest[lane] != Some(parent) {
                return Ok(Admission::Records(
                    "non-tip ancestry on one branch requires explicit references.",
                ));
            }
            if source_lane != lane && !first_on_branch && latest[source_lane] != Some(parent) {
                return Ok(Admission::Records(
                    "cross-branch non-tip ancestry requires explicit references.",
                ));
            }
            edges.push((
                parent,
                child,
                source_lane != lane && first_on_branch && number == 0,
            ));
        }
        if !first_on_branch && commit.parents.is_empty() {
            return Ok(Admission::Records(
                "a branch contains multiple roots; explicit records preserve the disconnected history.",
            ));
        }
        latest[lane] = Some(child);
    }

    let mut times = Vec::new();
    let mut time = 1;
    let mut key_width = 1;
    let mut branch_key_width = 1;
    let mut labels = Vec::new();
    let mut branches = Vec::new();
    for branch in &model.branches {
        let name =
            SafeTextLine::try_from_raw(&branch.name, options.terminal_width_profile, resources)?;
        branch_key_width = branch_key_width.max(name.width());
        branches.push(name.as_str().to_owned());
    }
    for commit in &model.commits {
        charge_text_layout(resources, &commit.id)?;
        let mut text = commit.id.clone();
        if !commit.message.is_empty()
            && commit.message != commit.id
            && !(commit.commit_type == 3 && commit.message.starts_with("merged branch "))
        {
            charge_text_layout(resources, &commit.message)?;
            text.push_str("  ");
            text.push_str(&commit.message);
        }
        for tag in &commit.tags {
            charge_text_layout(resources, tag)?;
            text.push_str(" [");
            text.push_str(tag);
            text.push(']');
        }
        if commit.commit_type == 4
            && let Some(source) = commit.parents.get(1)
        {
            text.push_str(" from ");
            text.push_str(source);
        }
        let name = SafeTextLine::try_from_raw(&text, options.terminal_width_profile, resources)?;
        times.push(time);
        time = resources.checked_grid_add(
            time,
            if matches!(direction, Direction::Lr) {
                name.width() + 4
            } else {
                4
            },
        )?;
        key_width = key_width.max(name.width());
        labels.push(name.as_str().to_owned());
    }
    let coords = Coordinates {
        direction,
        branch_pitch: if matches!(direction, Direction::Lr) {
            3
        } else {
            key_width.max(branch_key_width) + 4
        },
        end: times[model.commits.len() - 1],
        times,
    };
    let branch_end =
        resources.checked_grid_mul(model.branches.len().saturating_sub(1), coords.branch_pitch)?;
    let (width, height) = match direction {
        Direction::Lr => (time - 2, resources.checked_grid_add(branch_end, 2)?),
        _ => (
            resources.checked_grid_add(branch_end, key_width.max(branch_key_width) + 2)?,
            resources.checked_grid_add(coords.end, 5)?,
        ),
    };
    let extent = resources.grid_extent(width, height)?;
    resources.charge_layout_work(extent.cells())?;
    let mut cells = reserved(extent.cells())?;
    cells.resize(extent.cells(), Cell::EMPTY);
    let mut tracks = Tracks {
        cells,
        pitch: coords.branch_pitch,
        lanes: Vec::new(),
        labels,
        branches,
        margin: if matches!(direction, Direction::Lr) {
            branch_key_width + 2
        } else {
            0
        },
        width,
        height,
    };
    for (index, &lane) in lanes.iter().enumerate() {
        resources.charge_layout_work(1)?;
        let (x, y) = coords.commit(index, lane);
        tracks.cells[y * width + x].node = index;
    }
    for (parent, child, fork) in edges {
        let start_time = coords.times[parent];
        let end_time = coords.times[child];
        let source_lane = lanes[parent] * coords.branch_pitch;
        let target_lane = lanes[child] * coords.branch_pitch;
        let channel = if fork {
            start_time
                + if matches!(direction, Direction::Lr) {
                    coords.times[parent + 1] - start_time - 3
                } else {
                    1
                }
        } else {
            end_time
        };
        let points = [
            coords.point(start_time, source_lane),
            coords.point(channel, source_lane),
            coords.point(channel, target_lane),
            coords.point(end_time, target_lane),
        ];
        for pair in points.windows(2) {
            if !tracks.segment(pair[0], pair[1], Owners([parent, child]), resources)? {
                return Ok(Admission::Records(
                    "overlapping routes have no unambiguous shared endpoint; complete parents follow.",
                ));
            }
        }
        let target = points[3];
        let previous = points
            .iter()
            .rev()
            .copied()
            .find(|&point| point != target)
            .unwrap_or(points[0]);
        let (x, y, arrow) = if previous.0 < target.0 {
            (target.0 - 1, target.1, RIGHT)
        } else if previous.0 > target.0 {
            (target.0 + 1, target.1, LEFT)
        } else if previous.1 < target.1 {
            (target.0, target.1 - 1, DOWN)
        } else {
            (target.0, target.1 + 1, UP)
        };
        let cell = &mut tracks.cells[y * width + x];
        if cell.arrow != 0 && cell.arrow != arrow {
            return Ok(Admission::Records(
                "opposing endpoint arrows require explicit parent records.",
            ));
        }
        cell.arrow = arrow;
    }
    for cell in &tracks.cells {
        resources.charge_layout_work(1)?;
        if cell.crossing() && cell.directions != LEFT | RIGHT | UP | DOWN {
            return Ok(Admission::Records(
                "a crossing would obscure a route endpoint; complete parents follow.",
            ));
        }
        if cell.arrow != 0
            && (cell.crossing() || (cell.directions & 3 != 0 && cell.directions & 12 != 0))
        {
            return Ok(Admission::Records(
                "an endpoint arrow would cover a junction; complete parents follow.",
            ));
        }
    }
    for (index, commit) in model.commits.iter().enumerate() {
        resources.charge_layout_work(1)?;
        let (x, y) = coords.commit(index, lanes[index]);
        let node = &mut tracks.cells[y * width + x];
        let identity = Owners([index, NONE]);
        if (node.directions & 3 != 0 && !node.horizontal.intersects(identity))
            || (node.directions & 12 != 0 && !node.vertical.intersects(identity))
        {
            return Ok(Admission::Records(
                "a route crosses an unrelated commit; complete parents follow.",
            ));
        }
        if commit
            .custom_type
            .is_some_and(|kind| !(0..=2).contains(&kind))
        {
            return Ok(Admission::Records(
                "unknown custom commit appearance; numeric override is preserved.",
            ));
        }
    }
    tracks.lanes = lanes;
    Ok(Admission::Spatial(tracks))
}

impl Tracks {
    fn segment(
        &mut self,
        a: (usize, usize),
        b: (usize, usize),
        owners: Owners,
        resources: &ResourceContext,
    ) -> Result<bool> {
        if a == b {
            return Ok(true);
        }
        let horizontal = a.1 == b.1;
        let start = if horizontal {
            a.0.min(b.0)
        } else {
            a.1.min(b.1)
        };
        let end = if horizontal {
            a.0.max(b.0)
        } else {
            a.1.max(b.1)
        };
        for position in start..=end {
            resources.charge_layout_work(1)?;
            let (x, y) = if horizontal {
                (position, a.1)
            } else {
                (a.0, position)
            };
            let cell = &mut self.cells[y * self.width + x];
            let group = if horizontal {
                &mut cell.horizontal
            } else {
                &mut cell.vertical
            };
            if !group.join(owners, cell.node) {
                return Ok(false);
            }
            if position > start {
                cell.directions |= if horizontal { LEFT } else { UP };
            }
            if position < end {
                cell.directions |= if horizontal { RIGHT } else { DOWN };
            }
        }
        Ok(true)
    }

    pub(super) fn draw(
        &self,
        model: &GitGraphDiagramModel,
        options: &AsciiRenderOptions,
        resources: &ResourceContext,
        execution: crate::operation::AsciiExecution<'_>,
    ) -> Result<String> {
        let charset = options.structural_charset();
        let glyphs = Glyphs::new(options);
        let profile = options.terminal_width_profile;
        let title = model
            .title
            .as_deref()
            .map(|title| SafeTextLine::try_from_raw(title, profile, resources))
            .transpose()?;
        let top = usize::from(title.is_some());
        let width = resources
            .checked_grid_add(self.width, self.margin)?
            .max(title.as_ref().map_or(0, SafeTextLine::width));
        let height = self.height + top;
        execution.admit_primary_extent(width, height, profile)?;
        let mut canvas = Canvas::try_with_controlled_resources(width, height, profile, resources)?;
        if let Some(title) = title {
            canvas.write_text_role(0, 0, title.as_str(), Role::Title)?;
        }
        for (index, name) in self.branches.iter().enumerate() {
            let (x, y) = if self.margin > 0 {
                (0, index * self.pitch)
            } else {
                (index * self.pitch, 0)
            };
            canvas.write_text_role(x, top + y, name, Role::ChartSeries(index))?;
        }
        for (position, cell) in self.cells.iter().enumerate() {
            let x = self.margin + position % self.width;
            let y = top + position / self.width;
            if cell.node != NONE {
                let commit = &model.commits[cell.node];
                let role = Role::ChartSeries(self.lanes[cell.node]);
                let marker = match commit.custom_type.unwrap_or(commit.commit_type) {
                    1 => {
                        if charset == AsciiCharset::Ascii {
                            'X'
                        } else {
                            '╳'
                        }
                    }
                    2 => glyphs.markers[4],
                    3 => glyphs.markers[1],
                    4 => glyphs.markers[2],
                    _ => glyphs.markers[0],
                };
                canvas.try_set_role(x, y, marker, role)?;
                let (dx, dy) = if self.margin > 0 { (1, 1) } else { (1, 2) };
                canvas.write_text_role(x + dx, y + dy, &self.labels[cell.node], role)?;
            } else if cell.directions != 0 {
                let owner = cell.horizontal.0[0].min(cell.vertical.0[0]);
                let role = self
                    .lanes
                    .get(owner)
                    .map_or(Role::EdgeLine, |lane| Role::ChartSeries(*lane));
                canvas.try_set_role(x, y, cell.glyph(charset), role)?;
            }
        }
        canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
    }
}

fn reserved<T>(capacity: usize) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(capacity)
        .map_err(|_| allocation_error())?;
    Ok(values)
}

fn allocation_error() -> AsciiError {
    AsciiError::allocation_failed("git_tracks")
}

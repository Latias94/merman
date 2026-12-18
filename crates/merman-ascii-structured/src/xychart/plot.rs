use crate::canvas::Canvas;
use crate::color::AsciiColorRole;
use crate::operation::AsciiExecution;
use crate::options::TerminalWidthProfile;
use crate::options::XyChartLayoutPolicy;
use crate::resource::{
    AsciiResourceLimitId, AsciiResourceLimitPhase, LogicalExtent, ResourceContext,
};
use crate::safe_text::{
    charge_text_layout, grapheme_safe_trim, terminal_text_requires_normalization,
    visit_safe_line_graphemes,
};
#[cfg(test)]
use crate::text::display_width_with_profile;
use crate::{AsciiCharset, AsciiError, AsciiRenderOptions, Result};
use merman_model::OperationPhase;
use merman_model::families::xy_chart::{
    XyChartAxisModel, XyChartDiagramModel, XyChartPlotModel, XyChartPlotType,
};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::Write as _;

const BAND_GAP: usize = 1;
const BAND_GAP_LABEL: &str = " ";
const LINE_NORTH: u8 = 1 << 0;
const LINE_EAST: u8 = 1 << 1;
const LINE_SOUTH: u8 = 1 << 2;
const LINE_WEST: u8 = 1 << 3;
const LINE_POINT: u8 = 1 << 4;
const LINE_HORIZONTAL_MASK: u8 = LINE_EAST | LINE_WEST;
const LINE_VERTICAL_MASK: u8 = LINE_NORTH | LINE_SOUTH;
const LINE_TOP_LEFT_MASK: u8 = LINE_EAST | LINE_SOUTH;
const LINE_TOP_RIGHT_MASK: u8 = LINE_WEST | LINE_SOUTH;
const LINE_BOTTOM_LEFT_MASK: u8 = LINE_EAST | LINE_NORTH;
const LINE_BOTTOM_RIGHT_MASK: u8 = LINE_WEST | LINE_NORTH;
const LINE_TEE_DOWN_MASK: u8 = LINE_EAST | LINE_WEST | LINE_SOUTH;
const LINE_TEE_UP_MASK: u8 = LINE_EAST | LINE_WEST | LINE_NORTH;
const LINE_TEE_RIGHT_MASK: u8 = LINE_NORTH | LINE_SOUTH | LINE_EAST;
const LINE_TEE_LEFT_MASK: u8 = LINE_NORTH | LINE_SOUTH | LINE_WEST;
const LINE_CROSS_MASK: u8 = LINE_NORTH | LINE_EAST | LINE_SOUTH | LINE_WEST;

/// Monotonic cooperative checkpoint state shared by all XYChart paint loops.
///
/// Resource charges still perform their own cancellation checks. This cursor covers the loops
/// that mutate already-admitted terminal cells, where a single up-front charge would otherwise
/// leave a large cancellation window.
#[derive(Debug, Clone, Copy)]
pub(super) struct XyChartCheckpointCursor<'a> {
    execution: AsciiExecution<'a>,
    iteration: usize,
}

impl<'a> XyChartCheckpointCursor<'a> {
    pub(super) const fn new(execution: AsciiExecution<'a>) -> Self {
        Self {
            execution,
            iteration: 0,
        }
    }

    pub(super) fn tick(&mut self, phase: OperationPhase) -> Result<()> {
        let iteration = self.iteration;
        self.iteration = self.iteration.wrapping_add(1);
        self.execution.checkpoint_loop(phase, iteration)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum LineOwnership {
    #[default]
    Empty,
    Series(usize),
    Shared,
}

impl LineOwnership {
    fn include(&mut self, series_index: usize) {
        *self = match *self {
            Self::Empty => Self::Series(series_index),
            Self::Series(owner) if owner == series_index => *self,
            _ => Self::Shared,
        };
    }

    fn role(self) -> AsciiColorRole {
        match self {
            Self::Series(index) => AsciiColorRole::ChartSeries(index),
            Self::Empty | Self::Shared => AsciiColorRole::ChartAxis,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct LineTopologyCell {
    mask: u8,
    owner: LineOwnership,
    point_owner: LineOwnership,
}

impl LineTopologyCell {
    fn add(&mut self, mask: u8, series_index: usize) {
        self.mask |= mask;
        self.owner.include(series_index);
        if mask & LINE_POINT != 0 {
            self.point_owner.include(series_index);
        }
    }

    fn connections(self) -> u8 {
        self.mask & !LINE_POINT
    }

    fn is_point(self) -> bool {
        self.mask & LINE_POINT != 0
    }

    fn is_empty(self) -> bool {
        self.mask == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct XyChartPlotArea {
    pub(super) vertical_height: usize,
    pub(super) category_band_width: usize,
    pub(super) horizontal_width: usize,
    pub(super) width_profile: TerminalWidthProfile,
}

impl XyChartPlotArea {
    #[cfg(test)]
    pub(super) fn from_options(options: &AsciiRenderOptions) -> Self {
        Self::from_policy(options.xychart_layout())
    }

    pub(super) fn from_policy(policy: XyChartLayoutPolicy) -> Self {
        Self {
            vertical_height: policy.vertical_plot_height,
            category_band_width: policy.category_band_width,
            horizontal_width: policy.horizontal_plot_width,
            width_profile: policy.terminal_width_profile,
        }
    }

    pub(super) fn vertical_plot_width(
        self,
        category_count: usize,
        resources: &ResourceContext,
    ) -> Result<usize> {
        if category_count == 0 {
            Ok(0)
        } else {
            let band_cells =
                resources.checked_grid_mul(category_count, self.category_band_width)?;
            let gaps = checked_grid_sub(resources, category_count, 1)?;
            let gap_cells = resources.checked_grid_mul(gaps, BAND_GAP)?;
            resources.checked_grid_add(band_cells, gap_cells)
        }
    }

    pub(super) fn vertical_plot_extent(
        self,
        category_count: usize,
        resources: &ResourceContext,
    ) -> Result<LogicalExtent> {
        let width = self.vertical_plot_width(category_count, resources)?;
        resources.grid_extent(width, self.vertical_height)
    }

    pub(super) fn horizontal_plot_extent(
        self,
        category_count: usize,
        resources: &ResourceContext,
    ) -> Result<LogicalExtent> {
        resources.grid_extent(self.horizontal_width, category_count)
    }

    pub(super) fn vertical_band_start(
        self,
        idx: usize,
        resources: &ResourceContext,
    ) -> Result<usize> {
        let stride = resources.checked_grid_add(self.category_band_width, BAND_GAP)?;
        resources.checked_grid_mul(idx, stride)
    }

    pub(super) fn vertical_band_center(
        self,
        idx: usize,
        resources: &ResourceContext,
    ) -> Result<usize> {
        let start = self.vertical_band_start(idx, resources)?;
        resources.checked_grid_add(start, self.category_band_width / 2)
    }

    pub(super) fn band_labels<T: AsRef<str>>(
        self,
        labels: &[T],
        resources: &mut ResourceContext,
        checkpoints: &mut XyChartCheckpointCursor<'_>,
    ) -> Result<String> {
        let width = self.vertical_plot_width(labels.len(), resources)?;
        let mut rendered = String::new();
        rendered
            .try_reserve(width)
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        for (index, label) in labels.iter().enumerate() {
            checkpoints.tick(OperationPhase::Emit)?;
            resources.charge_layout_work(self.category_band_width)?;
            let separator = if index > 0 { BAND_GAP_LABEL } else { "" };
            let fitted = fit_centered(
                label.as_ref(),
                self.category_band_width,
                self.width_profile,
                resources,
            )?;
            let additional = fitted
                .len()
                .checked_add(separator.len())
                .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxOutputBytes))?;
            rendered.try_reserve(additional).map_err(|_| {
                AsciiError::allocation_failed(AsciiResourceLimitPhase::LayoutWork.as_str())
            })?;
            rendered.push_str(separator);
            rendered.push_str(&fitted);
        }
        Ok(rendered)
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ChartChars {
    pub(super) horizontal_axis: char,
    pub(super) vertical_axis: char,
    pub(super) origin: char,
    pub(super) horizontal_tick: char,
    pub(super) vertical_tick: char,
    bar: char,
    line_horizontal: char,
    line_vertical: char,
    line_point: char,
    line_top_left: char,
    line_top_right: char,
    line_bottom_left: char,
    line_bottom_right: char,
    line_tee_down: char,
    line_tee_up: char,
    line_tee_right: char,
    line_tee_left: char,
    line_cross: char,
}

impl ChartChars {
    pub(super) fn from_options(options: &AsciiRenderOptions) -> Self {
        match options.structural_charset() {
            AsciiCharset::Ascii => Self {
                horizontal_axis: '-',
                vertical_axis: '|',
                origin: '+',
                horizontal_tick: '+',
                vertical_tick: '+',
                bar: '#',
                line_horizontal: '-',
                line_vertical: '|',
                line_point: '*',
                line_top_left: '+',
                line_top_right: '+',
                line_bottom_left: '+',
                line_bottom_right: '+',
                line_tee_down: '+',
                line_tee_up: '+',
                line_tee_right: '+',
                line_tee_left: '+',
                line_cross: '+',
            },
            _ => Self {
                horizontal_axis: '─',
                vertical_axis: '│',
                origin: '┼',
                horizontal_tick: '┬',
                vertical_tick: '┤',
                bar: '█',
                line_horizontal: '─',
                line_vertical: '│',
                line_point: '•',
                line_top_left: '╭',
                line_top_right: '╮',
                line_bottom_left: '╰',
                line_bottom_right: '╯',
                line_tee_down: '┬',
                line_tee_up: '┴',
                line_tee_right: '├',
                line_tee_left: '┤',
                line_cross: '┼',
            },
        }
    }

    pub(super) fn series_symbol(self, series: &SeriesPlan<'_>) -> char {
        match series.plot_type {
            XyChartPlotType::Bar if series.kind_index % 2 == 1 => {
                if self.bar == '#' {
                    '='
                } else {
                    '▓'
                }
            }
            XyChartPlotType::Bar => self.bar,
            XyChartPlotType::Line => {
                let markers = if self.line_point == '*' {
                    ['*', 'o', 's', '^', 'd', 'v']
                } else {
                    ['•', '○', '□', '▲', '◆', '▼']
                };
                markers[series.kind_index % markers.len()]
            }
        }
    }

    fn line_glyph(self, cell: LineTopologyCell) -> char {
        if cell.is_point() {
            return self.line_point;
        }
        match cell.connections() {
            LINE_HORIZONTAL_MASK => self.line_horizontal,
            LINE_VERTICAL_MASK => self.line_vertical,
            LINE_TOP_LEFT_MASK => self.line_top_left,
            LINE_TOP_RIGHT_MASK => self.line_top_right,
            LINE_BOTTOM_LEFT_MASK => self.line_bottom_left,
            LINE_BOTTOM_RIGHT_MASK => self.line_bottom_right,
            LINE_TEE_DOWN_MASK => self.line_tee_down,
            LINE_TEE_UP_MASK => self.line_tee_up,
            LINE_TEE_RIGHT_MASK => self.line_tee_right,
            LINE_TEE_LEFT_MASK => self.line_tee_left,
            LINE_CROSS_MASK => self.line_cross,
            mask if mask & (LINE_EAST | LINE_WEST) != 0 => self.line_horizontal,
            _ => self.line_vertical,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ValueRange {
    pub(super) min: f64,
    pub(super) max: f64,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct LinearDomainPlan {
    pub(super) authored_min: Option<f64>,
    pub(super) authored_max: Option<f64>,
    pub(super) resolved: ValueRange,
}

impl LinearDomainPlan {
    fn authored_range_matches_resolved(self) -> bool {
        self.authored_min == Some(self.resolved.min) && self.authored_max == Some(self.resolved.max)
    }
}

impl ValueRange {
    pub(super) fn span(self) -> f64 {
        self.max - self.min
    }

    pub(super) fn half_span(self) -> f64 {
        0.5 * self.max - 0.5 * self.min
    }

    pub(super) fn step_for(self, intervals: usize) -> f64 {
        if intervals == 0 {
            return 0.0;
        }
        let span = self.span();
        if span.is_finite() {
            span / intervals as f64
        } else {
            (self.half_span() / intervals as f64) * 2.0
        }
    }

    pub(super) fn interpolate(self, index: usize, intervals: usize) -> f64 {
        if intervals == 0 {
            return self.min;
        }
        let t = index as f64 / intervals as f64;
        let span = self.span();
        if span.is_finite() {
            self.min + span * t
        } else {
            self.min * (1.0 - t) + self.max * t
        }
    }

    pub(super) fn zero_cell(self, cells: usize) -> usize {
        if cells < 3 {
            return cells / 2;
        }
        bar_height(0.0, self, cells - 1).clamp(1, cells - 2)
    }
    fn signed_cell(self, value: f64, cells: usize) -> usize {
        if cells < 3 {
            return bar_height(value, self, cells.saturating_sub(1));
        }
        let zero = self.zero_cell(cells);
        if value == 0.0 {
            return zero;
        }
        if value.is_sign_positive() == self.max.is_sign_positive() {
            let span = cells - 1 - zero;
            zero + ((value / self.max).min(1.0) * span as f64).round() as usize
        } else {
            zero - ((value / self.min).min(1.0) * zero as f64).round() as usize
        }
    }
    pub(super) fn crosses_zero(self) -> bool {
        (self.min < 0.0 && self.max > 0.0) || (self.max < 0.0 && self.min > 0.0)
    }

    fn normalized(self, value: f64) -> f64 {
        if !self.min.is_finite() || !self.max.is_finite() || !value.is_finite() {
            return 0.0;
        }
        let half_span = self.half_span();
        if half_span == 0.0 || !half_span.is_finite() {
            return 0.5;
        }

        let ratio = (0.5 * value - 0.5 * self.min) / half_span;
        if ratio.is_nan() {
            0.0
        } else {
            ratio.clamp(0.0, 1.0)
        }
    }

    pub(super) fn contains(self, value: f64) -> bool {
        let lower = self.min.min(self.max);
        let upper = self.min.max(self.max);
        value >= lower && value <= upper
    }
}

#[derive(Debug, Clone)]
pub(super) enum AxisPlan {
    Band { authored_category_count: usize },
    Linear { range: ValueRange },
}

impl AxisPlan {
    fn resolve_sample_position(
        &self,
        band_labels: &[Cow<'_, str>],
        band_index: Option<&HashMap<&str, usize>>,
        x: &str,
        fallback_index: usize,
        slot_count: usize,
        resources: &mut ResourceContext,
    ) -> Result<(usize, Option<f64>, bool)> {
        if slot_count <= 1 {
            let (normalized_x, clipped) = match self {
                Self::Band {
                    authored_category_count,
                } => {
                    let categories = band_labels
                        .get(..*authored_category_count)
                        .ok_or_else(|| resources.grid_overflow())?;
                    (
                        None,
                        !categories.is_empty()
                            && categories
                                .get(fallback_index)
                                .is_none_or(|category| category != x),
                    )
                }
                Self::Linear { range } => match x.parse::<f64>() {
                    Ok(value) if value.is_finite() => {
                        (Some(range.normalized(value)), !range.contains(value))
                    }
                    _ => (Some(0.0), !grapheme_safe_trim(x).is_empty()),
                },
            };
            return Ok((0, normalized_x, clipped));
        }

        match self {
            Self::Band {
                authored_category_count,
            } => {
                let categories = band_labels
                    .get(..*authored_category_count)
                    .ok_or_else(|| resources.grid_overflow())?;
                if categories
                    .get(fallback_index)
                    .is_some_and(|category| category == x)
                {
                    return Ok((fallback_index.min(slot_count - 1), None, false));
                }
                resources.charge_layout_work(1)?;
                if let Some(&index) = band_index.and_then(|lookup| lookup.get(x)) {
                    return Ok((index.min(slot_count - 1), None, false));
                }
                Ok((
                    fallback_index.min(slot_count - 1),
                    None,
                    !categories.is_empty(),
                ))
            }
            Self::Linear { range } => match x.parse::<f64>() {
                Ok(value) if value.is_finite() => {
                    let normalized = range.normalized(value);
                    Ok((
                        (normalized * (slot_count - 1) as f64).round() as usize,
                        Some(normalized),
                        !range.contains(value),
                    ))
                }
                _ => Ok((
                    fallback_index.min(slot_count - 1),
                    Some(fallback_index.min(slot_count - 1) as f64 / (slot_count - 1) as f64),
                    !grapheme_safe_trim(x).is_empty(),
                )),
            },
        }
    }

    fn sample_column(
        &self,
        datum: &SeriesDatum<'_>,
        slot_count: usize,
        plot_width: usize,
        plot_area: XyChartPlotArea,
        resources: &ResourceContext,
    ) -> Result<usize> {
        if plot_width <= 1 {
            return Ok(0);
        }

        match self {
            Self::Band { .. } => plot_area.vertical_band_center(datum.slot, resources),
            Self::Linear { .. } => {
                let first = plot_area
                    .vertical_band_center(0, resources)?
                    .min(plot_width - 1);
                if slot_count <= 1 {
                    return Ok(first);
                }
                let last = plot_area
                    .vertical_band_center(slot_count - 1, resources)?
                    .min(plot_width - 1);
                let span = checked_grid_sub(resources, last, first)?;
                let normalized = datum.normalized_x.unwrap_or(0.0);
                resources.checked_grid_add(first, (normalized * span as f64).round() as usize)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct SeriesDatum<'a> {
    x: Option<Cow<'a, str>>,
    pub(super) value: Option<f64>,
    pub(super) has_point_label: bool,
    authored_x: bool,
    slot: usize,
    normalized_x: Option<f64>,
    pub(super) x_clipped: bool,
}

#[derive(Debug, Clone)]
pub(super) struct SeriesPlan<'a> {
    pub(super) series_index: usize,
    pub(super) kind_index: usize,
    pub(super) plot_type: XyChartPlotType,
    pub(super) title: Option<&'a str>,
    pub(super) data: Vec<SeriesDatum<'a>>,
    pub(super) has_orphan_point_labels: bool,
    pub(super) bar_lane: Option<usize>,
}

#[derive(Debug, Clone)]
pub(super) enum HorizontalAxisLabelPlan<'a> {
    Category(usize),
    Single(Cow<'a, str>),
    JoinedFragments {
        fragments: Vec<Cow<'a, str>>,
        materialized_bytes: usize,
    },
}

impl<'a> HorizontalAxisLabelPlan<'a> {
    fn single_text<'plan>(&'plan self, categories: &'plan [Cow<'_, str>]) -> Option<&'plan str> {
        match self {
            Self::Category(index) => Some(categories[*index].as_ref()),
            Self::Single(value) => Some(value.as_ref()),
            Self::JoinedFragments { .. } => None,
        }
    }

    pub(super) fn try_visit_fragments(
        &self,
        categories: &[Cow<'_, str>],
        mut visit: impl FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        match self {
            Self::Category(index) => visit(categories[*index].as_ref()),
            Self::Single(value) => visit(value.as_ref()),
            Self::JoinedFragments { fragments, .. } => {
                for (index, fragment) in fragments.iter().enumerate() {
                    if index > 0 {
                        visit(" / ")?;
                    }
                    visit(fragment.as_ref())?;
                }
                Ok(())
            }
        }
    }

    fn materialize<'plan>(
        &'plan self,
        categories: &'plan [Cow<'_, str>],
        resources: &ResourceContext,
    ) -> Result<Cow<'plan, str>> {
        match self {
            Self::Category(index) => Ok(Cow::Borrowed(categories[*index].as_ref())),
            Self::Single(value) => Ok(Cow::Borrowed(value.as_ref())),
            Self::JoinedFragments {
                fragments,
                materialized_bytes,
            } => {
                resources.check(AsciiResourceLimitId::MaxOutputBytes, *materialized_bytes)?;
                charge_authored_bytes_count(resources, (*materialized_bytes).max(1))?;
                resources.check_usage(0, 0)?;
                let mut label = String::new();
                label.try_reserve_exact(*materialized_bytes).map_err(|_| {
                    AsciiError::AllocationFailed {
                        phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
                    }
                })?;
                for (index, fragment) in fragments.iter().enumerate() {
                    resources.check_usage(0, 0)?;
                    if index > 0 {
                        label.push_str(" / ");
                    }
                    label.push_str(fragment.as_ref());
                    resources.check_usage(0, 0)?;
                }
                debug_assert_eq!(label.len(), *materialized_bytes);
                Ok(Cow::Owned(label))
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct TerminalChartPlan<'a> {
    pub(super) x_axis: AxisPlan,
    pub(super) y_range: ValueRange,
    pub(super) y_linear_domain: LinearDomainPlan,
    pub(super) series: Vec<SeriesPlan<'a>>,
    pub(super) category_labels: Vec<Cow<'a, str>>,
    pub(super) horizontal_axis_labels: Vec<HorizontalAxisLabelPlan<'a>>,
    pub(super) slot_count: usize,
    pub(super) bar_series_count: usize,
    pub(super) line_series_count: usize,
    has_authored_x: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct TerminalDisclosurePlan {
    pub(super) values: bool,
    pub(super) band_domain: bool,
    pub(super) x_linear_domain: bool,
    pub(super) y_linear_domain: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TerminalChartCardinality {
    max_data_count: usize,
    slot_count: usize,
    bar_series_count: usize,
    line_series_count: usize,
}

impl TerminalChartCardinality {
    pub(super) fn measure(
        model: &XyChartDiagramModel,
        resources: &mut ResourceContext,
    ) -> Result<Self> {
        let mut max_data_count = 0;
        let mut bar_series_count = 0;
        let mut line_series_count = 0;
        for plot in &model.plots {
            resources.charge_layout_work(1)?;
            max_data_count = max_data_count.max(effective_sample_count(plot));
            match plot.plot_type {
                XyChartPlotType::Bar => {
                    bar_series_count = resources.checked_grid_add(bar_series_count, 1)?;
                }
                XyChartPlotType::Line => {
                    line_series_count = resources.checked_grid_add(line_series_count, 1)?;
                }
            }
        }
        let category_count = match &model.x_axis {
            XyChartAxisModel::Band { categories, .. } => categories.len(),
            XyChartAxisModel::Linear { .. } => 0,
        };
        Ok(Self {
            max_data_count,
            slot_count: category_count.max(max_data_count),
            bar_series_count,
            line_series_count,
        })
    }

    pub(super) const fn is_empty(self) -> bool {
        self.max_data_count == 0
    }

    pub(super) fn horizontal_row_count(self, resources: &ResourceContext) -> Result<usize> {
        resources.checked_grid_mul(
            self.slot_count,
            horizontal_rows_per_slot(self.bar_series_count, self.line_series_count),
        )
    }

    pub(super) const fn slot_count(self) -> usize {
        self.slot_count
    }
}

fn horizontal_rows_per_slot(bar_series_count: usize, line_series_count: usize) -> usize {
    if bar_series_count <= 1 {
        1
    } else {
        bar_series_count + usize::from(line_series_count > 0)
    }
}

impl<'a> TerminalChartPlan<'a> {
    pub(super) fn build(
        model: &'a XyChartDiagramModel,
        cardinality: TerminalChartCardinality,
        horizontal: bool,
        resources: &mut ResourceContext,
    ) -> Result<Self> {
        let x_axis = build_axis_plan(
            &model.x_axis,
            cardinality.max_data_count,
            &model.plots,
            resources,
        )?;

        let slot_count = cardinality.slot_count;
        let authored_band_categories: &[String] = match &model.x_axis {
            XyChartAxisModel::Band { categories, .. } => categories,
            XyChartAxisModel::Linear { .. } => &[],
        };
        let mut owned_labels = OwnedLabelBudget::default();
        let category_labels = axis_labels(
            &x_axis,
            authored_band_categories,
            slot_count,
            &mut owned_labels,
            resources,
        )?;
        let has_authored_x = model.plots.iter().any(|plot| !plot.data.is_empty());
        let band_index = match x_axis {
            AxisPlan::Band {
                authored_category_count,
            } if slot_count > 1
                && authored_category_count > 0
                && (has_authored_x || slot_count > authored_category_count) =>
            {
                let mut lookup = HashMap::new();
                lookup.try_reserve(authored_category_count).map_err(|_| {
                    AsciiError::AllocationFailed {
                        phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
                    }
                })?;
                for (index, category) in authored_band_categories.iter().enumerate() {
                    charge_authored_bytes(resources, category)?;
                    lookup.entry(category.as_str()).or_insert(index);
                }
                Some(lookup)
            }
            AxisPlan::Band { .. } | AxisPlan::Linear { .. } => None,
        };

        let mut series = Vec::new();
        series
            .try_reserve_exact(model.plots.len())
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        let mut bar_lane = 0;
        let mut line_series_count = 0;
        for (series_index, plot) in model.plots.iter().enumerate() {
            resources.charge_layout_work(1)?;
            if let Some(title) = plot.title.as_deref() {
                charge_authored_bytes(resources, title)?;
            }
            let kind_index = if plot.plot_type == XyChartPlotType::Bar {
                bar_lane
            } else {
                line_series_count
            };
            if plot.plot_type == XyChartPlotType::Bar {
                bar_lane = resources.checked_grid_add(bar_lane, 1)?;
            } else {
                line_series_count = resources.checked_grid_add(line_series_count, 1)?;
            }
            series.push(build_series_plan(
                plot,
                series_index,
                kind_index,
                &x_axis,
                &category_labels,
                band_index.as_ref(),
                slot_count,
                &mut owned_labels,
                resources,
            )?);
        }
        let horizontal_axis_labels = if horizontal {
            build_horizontal_axis_labels(
                &x_axis,
                slot_count,
                &series,
                &mut owned_labels,
                resources,
            )?
        } else {
            Vec::new()
        };

        let y_range = build_value_range(&model.y_axis, &series, resources)?;
        let XyChartAxisModel::Linear {
            min: y_min,
            max: y_max,
            ..
        } = &model.y_axis
        else {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type: "xychart",
                feature: "band y-axis",
            });
        };
        Ok(Self {
            x_axis,
            y_range,
            y_linear_domain: LinearDomainPlan {
                authored_min: *y_min,
                authored_max: *y_max,
                resolved: y_range,
            },
            series,
            category_labels,
            horizontal_axis_labels,
            slot_count,
            bar_series_count: bar_lane,
            line_series_count,
            has_authored_x,
        })
    }

    pub(super) fn horizontal_rows_per_slot(&self) -> usize {
        horizontal_rows_per_slot(self.bar_series_count, self.line_series_count)
    }

    pub(super) fn materialize_horizontal_axis_labels<'plan>(
        &'plan self,
        resources: &ResourceContext,
    ) -> Result<Vec<Cow<'plan, str>>> {
        resources.charge_layout_work(self.horizontal_axis_labels.len())?;
        let mut labels = Vec::new();
        labels
            .try_reserve_exact(self.horizontal_axis_labels.len())
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        for label in &self.horizontal_axis_labels {
            labels.push(label.materialize(&self.category_labels, resources)?);
        }
        Ok(labels)
    }

    pub(super) fn sample_slot(&self, datum: &SeriesDatum<'_>) -> usize {
        datum.slot
    }

    pub(super) fn sample_x_label<'plan>(
        &'plan self,
        datum: &'plan SeriesDatum<'_>,
        index: usize,
    ) -> &'plan str {
        datum
            .x
            .as_deref()
            .unwrap_or_else(|| self.category_labels[index].as_ref())
    }

    pub(super) fn sample_vertical_column(
        &self,
        datum: &SeriesDatum<'_>,
        plot_width: usize,
        plot_area: XyChartPlotArea,
        resources: &ResourceContext,
    ) -> Result<usize> {
        self.x_axis
            .sample_column(datum, self.slot_count, plot_width, plot_area, resources)
    }

    pub(super) fn horizontal_anchor_row(
        &self,
        slot: usize,
        resources: &ResourceContext,
    ) -> Result<usize> {
        let start = resources.checked_grid_mul(slot, self.horizontal_rows_per_slot())?;
        if self.bar_series_count > 1 && self.line_series_count > 0 {
            resources.checked_grid_add(start, self.bar_series_count)
        } else {
            Ok(start)
        }
    }

    pub(super) fn disclosure_plan(
        &self,
        plot_area: XyChartPlotArea,
        horizontal: bool,
        show_x_axis_labels: bool,
        show_y_axis_labels: bool,
        resources: &mut ResourceContext,
    ) -> Result<TerminalDisclosurePlan> {
        resources.charge_layout_work(1)?;
        let grouped_bars_do_not_fit =
            !horizontal && self.bar_series_count > plot_area.category_band_width;
        let values_are_ambiguous = self.series.len() > 1 || grouped_bars_do_not_fit;

        let axis_label_count = if horizontal {
            self.horizontal_axis_labels.len()
        } else {
            self.category_labels.len()
        };
        let authored_band_categories = match &self.x_axis {
            AxisPlan::Band {
                authored_category_count,
            } => Some(
                self.category_labels
                    .get(..*authored_category_count)
                    .ok_or_else(|| resources.grid_overflow())?,
            ),
            AxisPlan::Linear { .. } => None,
        };
        let has_band_domain = authored_band_categories.is_some();
        let implicit_band_domain =
            authored_band_categories.is_some_and(|categories| categories.is_empty());
        let has_linear_x_domain = matches!(&self.x_axis, AxisPlan::Linear { .. });
        let x_linear_domain = has_linear_x_domain;
        let y_linear_domain = !show_y_axis_labels
            || !self.linear_y_domain_is_visible_exact(plot_area, horizontal, resources)?;
        let disclosure = |values, band_domain| TerminalDisclosurePlan {
            values,
            band_domain,
            x_linear_domain,
            y_linear_domain,
        };
        if has_linear_x_domain && (values_are_ambiguous || self.has_authored_x) {
            return Ok(disclosure(true, false));
        }
        let mut seen_categories = HashSet::new();
        seen_categories.try_reserve(axis_label_count).map_err(|_| {
            AsciiError::allocation_failed(AsciiResourceLimitPhase::LayoutWork.as_str())
        })?;
        for index in 0..axis_label_count {
            resources.charge_layout_work(1)?;
            let category = if horizontal {
                let label = self
                    .horizontal_axis_labels
                    .get(index)
                    .ok_or_else(|| resources.grid_overflow())?;
                let Some(category) = label.single_text(&self.category_labels) else {
                    return Ok(disclosure(true, has_band_domain));
                };
                category
            } else {
                self.category_labels
                    .get(index)
                    .map(Cow::as_ref)
                    .ok_or_else(|| resources.grid_overflow())?
            };
            let category_loses_geometry = if horizontal {
                false
            } else {
                visit_fitted_safe_line(
                    category,
                    plot_area.category_band_width,
                    plot_area.width_profile,
                    resources,
                    |_| Ok(()),
                )?
                .truncated
            };
            if category_loses_geometry {
                return Ok(disclosure(true, has_band_domain));
            }
            let category_changes_during_normalization =
                has_band_domain && terminal_text_requires_normalization(category, resources)?;
            if category_changes_during_normalization {
                return Ok(disclosure(true, has_band_domain));
            }
            charge_authored_bytes(resources, category)?;
            if !seen_categories.insert(category) {
                return Ok(disclosure(true, has_band_domain));
            }
        }

        // Band labels are projected into renderer-owned fields: fixed-width centering for a
        // vertical chart and gutter-aligned padding for a horizontal chart. A changed projection
        // can be authored directly by another model, and distinct categories can project to the
        // same field. Keep the complete framed domain whenever that channel is not injective.
        let band_domain_disclosure = match authored_band_categories {
            Some(_) if !show_x_axis_labels => true,
            Some(categories) => band_label_projection_loses_identity(
                categories,
                &self.category_labels,
                plot_area,
                horizontal,
                resources,
            )?,
            None => false,
        };

        if values_are_ambiguous {
            return Ok(disclosure(true, band_domain_disclosure));
        }

        for series in &self.series {
            resources.charge_layout_work(1)?;
            if series.data.is_empty() && !series.has_orphan_point_labels {
                return Ok(disclosure(true, band_domain_disclosure));
            }
            if series.title.is_some() {
                return Ok(disclosure(true, band_domain_disclosure));
            }
            if series.has_orphan_point_labels {
                return Ok(disclosure(true, band_domain_disclosure));
            }
            let mut occupied_slots = HashSet::new();
            let mut occupied_points = HashSet::new();
            let mut bar_intervals = Vec::new();
            let vertical_bars = !horizontal && series.plot_type == XyChartPlotType::Bar;
            let plot_width = if horizontal {
                occupied_slots.try_reserve(series.data.len()).map_err(|_| {
                    AsciiError::allocation_failed(AsciiResourceLimitPhase::LayoutWork.as_str())
                })?;
                0
            } else if vertical_bars {
                bar_intervals
                    .try_reserve_exact(series.data.len())
                    .map_err(|_| {
                        AsciiError::allocation_failed(AsciiResourceLimitPhase::LayoutWork.as_str())
                    })?;
                plot_area.vertical_plot_width(self.slot_count, resources)?
            } else {
                occupied_points
                    .try_reserve(series.data.len())
                    .map_err(|_| {
                        AsciiError::allocation_failed(AsciiResourceLimitPhase::LayoutWork.as_str())
                    })?;
                0
            };
            for datum in &series.data {
                resources.charge_layout_work(1)?;
                if ((implicit_band_domain || has_linear_x_domain) && datum.authored_x)
                    || datum.value.is_none()
                    || datum.has_point_label
                    || datum
                        .value
                        .is_some_and(|value| !self.y_range.contains(value))
                    || datum.x_clipped
                    || self.datum_projection_loses_identity(
                        series, datum, plot_area, horizontal, resources,
                    )?
                {
                    return Ok(disclosure(true, band_domain_disclosure));
                }

                let overlaps = if horizontal {
                    !occupied_slots.insert(self.sample_slot(datum))
                } else if vertical_bars {
                    if datum.value.is_some_and(|value| {
                        value.is_finite()
                            && vertical_bar_levels(value, self.y_range, plot_area.vertical_height)
                                .is_some()
                    }) {
                        let (start, width) = vertical_bar_span(
                            self, series, datum, plot_width, plot_area, resources,
                        )?;
                        if width > 0 {
                            bar_intervals.push((start, resources.checked_grid_add(start, width)?));
                        }
                    }
                    false
                } else {
                    self.projected_point(datum, plot_area, false, resources)?
                        .is_some_and(|point| !occupied_points.insert(point))
                };
                if overlaps {
                    return Ok(disclosure(true, band_domain_disclosure));
                }
            }
            if bar_intervals_overlap(&mut bar_intervals, resources)? {
                return Ok(disclosure(true, band_domain_disclosure));
            }
        }
        Ok(disclosure(false, band_domain_disclosure))
    }

    fn linear_y_domain_is_visible_exact(
        &self,
        plot_area: XyChartPlotArea,
        horizontal: bool,
        resources: &mut ResourceContext,
    ) -> Result<bool> {
        let domain = self.y_linear_domain;
        if !domain.authored_range_matches_resolved() {
            return Ok(false);
        }
        let step = if horizontal {
            domain.resolved.step_for(1)
        } else {
            domain.resolved.step_for(plot_area.vertical_height)
        };
        let displayed_min = format_tick_number(domain.resolved.min, step);
        let displayed_max = format_tick_number(domain.resolved.max, step);
        if displayed_min != format_data_number(domain.resolved.min)
            || displayed_max != format_data_number(domain.resolved.max)
        {
            return Ok(false);
        }
        if !horizontal {
            return Ok(true);
        }
        let min_metrics = visit_fitted_safe_line(
            &displayed_min,
            plot_area.horizontal_width,
            plot_area.width_profile,
            resources,
            |_| Ok(()),
        )?;
        let max_metrics = visit_fitted_safe_line(
            &displayed_max,
            plot_area.horizontal_width,
            plot_area.width_profile,
            resources,
            |_| Ok(()),
        )?;
        let max_start = checked_grid_sub(
            resources,
            plot_area.horizontal_width,
            max_metrics.materialized_width,
        )?;
        Ok(!min_metrics.truncated
            && !max_metrics.truncated
            && min_metrics.materialized_width <= max_start)
    }

    fn datum_projection_loses_identity(
        &self,
        series: &SeriesPlan<'_>,
        datum: &SeriesDatum<'_>,
        plot_area: XyChartPlotArea,
        horizontal: bool,
        resources: &ResourceContext,
    ) -> Result<bool> {
        let Some(value) = datum.value.filter(|value| value.is_finite()) else {
            return Ok(false);
        };
        let value_steps = if horizontal {
            plot_area.horizontal_width
        } else {
            plot_area.vertical_height
        };
        let projected_value = match series.plot_type {
            XyChartPlotType::Bar => bar_height(value, self.y_range, value_steps),
            XyChartPlotType::Line => line_level(value, self.y_range, value_steps),
        };
        let canonical_value = projected_value as f64 / value_steps as f64;
        if self.y_range.normalized(value) != canonical_value {
            return Ok(true);
        }

        let AxisPlan::Linear { .. } = self.x_axis else {
            return Ok(false);
        };
        if horizontal {
            return Ok(false);
        }
        let Some(normalized_x) = datum.normalized_x else {
            return Ok(true);
        };
        let plot_width = plot_area.vertical_plot_width(self.slot_count, resources)?;
        if plot_width <= 1 {
            return Ok(normalized_x != 0.0);
        }
        let first = plot_area
            .vertical_band_center(0, resources)?
            .min(plot_width - 1);
        let last = plot_area
            .vertical_band_center(self.slot_count.saturating_sub(1), resources)?
            .min(plot_width - 1);
        let span = checked_grid_sub(resources, last, first)?;
        let column = self.sample_vertical_column(datum, plot_width, plot_area, resources)?;
        let offset = checked_grid_sub(resources, column, first)?;
        let canonical_x = if span == 0 {
            0.0
        } else {
            offset as f64 / span as f64
        };
        Ok(normalized_x != canonical_x)
    }

    fn projected_point(
        &self,
        datum: &SeriesDatum<'_>,
        plot_area: XyChartPlotArea,
        horizontal: bool,
        resources: &ResourceContext,
    ) -> Result<Option<(usize, usize)>> {
        let Some(value) = datum.value.filter(|value| value.is_finite()) else {
            return Ok(None);
        };

        if horizontal {
            let row = self.horizontal_anchor_row(self.sample_slot(datum), resources)?;
            let col = checked_grid_sub(
                resources,
                line_level(value, self.y_range, plot_area.horizontal_width),
                1,
            )?;
            return Ok(Some((row, col)));
        }

        let plot_width = plot_area.vertical_plot_width(self.slot_count, resources)?;
        let row = checked_grid_sub(
            resources,
            plot_area.vertical_height,
            line_level(value, self.y_range, plot_area.vertical_height),
        )?;
        let col = self.sample_vertical_column(datum, plot_width, plot_area, resources)?;
        Ok(Some((row, col)))
    }
}

fn bar_intervals_overlap(
    intervals: &mut [(usize, usize)],
    resources: &ResourceContext,
) -> Result<bool> {
    if intervals.len() < 2 {
        return Ok(false);
    }
    resources.charge_layout_work_product(intervals.len(), intervals.len().ilog2() as usize + 1)?;
    intervals.sort_unstable();
    for adjacent in intervals.windows(2) {
        resources.charge_layout_work(1)?;
        if adjacent[1].0 < adjacent[0].1 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn band_label_projection_loses_identity(
    authored_labels: &[impl AsRef<str>],
    displayed_labels: &[impl AsRef<str>],
    plot_area: XyChartPlotArea,
    horizontal: bool,
    resources: &mut ResourceContext,
) -> Result<bool> {
    if authored_labels.len() != displayed_labels.len() {
        return Ok(true);
    }
    if horizontal {
        let mut projected_width = None;
        for (authored, displayed) in authored_labels.iter().zip(displayed_labels) {
            let displayed = displayed.as_ref();
            let metrics = visit_fitted_safe_line(
                displayed,
                usize::MAX,
                plot_area.width_profile,
                resources,
                |_| Ok(()),
            )?;
            if metrics.truncated || displayed != authored.as_ref() || displayed.ends_with(' ') {
                return Ok(true);
            }
            if projected_width.is_some_and(|width| width != metrics.materialized_width) {
                return Ok(true);
            }
            projected_width = Some(metrics.materialized_width);
        }
        return Ok(false);
    }
    for (index, (authored, displayed)) in authored_labels.iter().zip(displayed_labels).enumerate() {
        let displayed = displayed.as_ref();
        let metrics = visit_fitted_safe_line(
            displayed,
            plot_area.category_band_width,
            plot_area.width_profile,
            resources,
            |_| Ok(()),
        )?;
        if metrics.truncated {
            return Ok(true);
        }
        let padding = checked_grid_sub(
            resources,
            plot_area.category_band_width,
            metrics.materialized_width,
        )?;
        let loses_trailing_spaces = displayed.ends_with(' ') && index + 1 == displayed_labels.len();
        if padding != 0 || displayed != authored.as_ref() || loses_trailing_spaces {
            return Ok(true);
        }
    }
    Ok(false)
}

fn build_axis_plan(
    axis: &XyChartAxisModel,
    data_count: usize,
    plots: &[XyChartPlotModel],
    resources: &mut ResourceContext,
) -> Result<AxisPlan> {
    match axis {
        XyChartAxisModel::Band { categories, .. } => Ok(AxisPlan::Band {
            authored_category_count: categories.len(),
        }),
        XyChartAxisModel::Linear { min, max, .. } => {
            let mut data_min = f64::INFINITY;
            let mut data_max = f64::NEG_INFINITY;
            for plot in plots {
                resources.charge_layout_work(1)?;
                for (x, _) in &plot.data {
                    charge_authored_bytes(resources, x)?;
                    if let Ok(value) = x.parse::<f64>()
                        && value.is_finite()
                    {
                        data_min = data_min.min(value);
                        data_max = data_max.max(value);
                    }
                }
            }
            let fallback_min = if data_min.is_finite() { data_min } else { 1.0 };
            let fallback_max = if data_max.is_finite() {
                data_max
            } else {
                data_count.max(1) as f64
            };
            Ok(AxisPlan::Linear {
                range: ValueRange {
                    min: min.filter(|v| v.is_finite()).unwrap_or(fallback_min),
                    max: max.filter(|v| v.is_finite()).unwrap_or(fallback_max),
                },
            })
        }
    }
}

fn axis_labels<'a>(
    axis: &AxisPlan,
    authored_band_categories: &'a [String],
    count: usize,
    owned_labels: &mut OwnedLabelBudget,
    resources: &mut ResourceContext,
) -> Result<Vec<Cow<'a, str>>> {
    match axis {
        AxisPlan::Band {
            authored_category_count,
        } => {
            let categories = authored_band_categories
                .get(..*authored_category_count)
                .ok_or_else(|| resources.grid_overflow())?;
            if count < categories.len() {
                return Err(resources.grid_overflow());
            }

            resources.charge_layout_work(count)?;
            for category in categories {
                charge_text_layout(resources, category)?;
            }

            let mut labels = Vec::new();
            labels
                .try_reserve_exact(count)
                .map_err(|_| AsciiError::AllocationFailed {
                    phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
                })?;
            labels.extend(
                categories
                    .iter()
                    .map(|category| Cow::Borrowed(category.as_str())),
            );
            for index in labels.len()..count {
                let number = resources.checked_grid_add(index, 1)?;
                labels.push(with_formatted_number(format_args!("{number}"), |text| {
                    owned_labels.copy(text, resources).map(Cow::Owned)
                })?);
            }
            Ok(labels)
        }
        AxisPlan::Linear { range } => {
            let mut labels = Vec::new();
            labels
                .try_reserve_exact(count)
                .map_err(|_| AsciiError::AllocationFailed {
                    phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
                })?;
            if count == 1 {
                resources.charge_layout_work(1)?;
                labels.push(with_data_number(range.min, |text| {
                    owned_labels.copy(text, resources).map(Cow::Owned)
                })?);
            } else if count > 1 {
                let intervals = checked_grid_sub(resources, count, 1)?;
                let step = range.step_for(intervals);
                for index in 0..count {
                    resources.charge_layout_work(1)?;
                    labels.push(with_tick_number(
                        range.interpolate(index, intervals),
                        step,
                        |text| owned_labels.copy(text, resources).map(Cow::Owned),
                    )?);
                }
            }
            Ok(labels)
        }
    }
}

fn build_horizontal_axis_labels<'a>(
    axis: &AxisPlan,
    slot_count: usize,
    series: &[SeriesPlan<'a>],
    owned_labels: &mut OwnedLabelBudget,
    resources: &mut ResourceContext,
) -> Result<Vec<HorizontalAxisLabelPlan<'a>>> {
    let mut labels = Vec::new();
    labels
        .try_reserve_exact(slot_count)
        .map_err(|_| AsciiError::AllocationFailed {
            phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
        })?;
    labels.extend((0..slot_count).map(HorizontalAxisLabelPlan::Category));
    if !matches!(axis, AxisPlan::Linear { .. }) {
        return Ok(labels);
    }

    let mut authored_x_by_slot = Vec::new();
    authored_x_by_slot
        .try_reserve_exact(slot_count)
        .map_err(|_| AsciiError::AllocationFailed {
            phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
        })?;
    for _ in 0..slot_count {
        authored_x_by_slot.push(Vec::<Cow<'a, str>>::new());
    }

    let mut seen = HashSet::new();
    for series in series {
        resources.charge_layout_work(1)?;
        for datum in &series.data {
            let x_label = datum.x.as_ref().ok_or_else(|| resources.grid_overflow())?;
            let raw_x = x_label.as_ref();
            charge_authored_bytes(resources, raw_x)?;
            let x = grapheme_safe_trim(raw_x);
            if x.is_empty() {
                continue;
            }
            let Some(slot_values) = authored_x_by_slot.get_mut(datum.slot) else {
                return Err(resources.grid_overflow());
            };
            charge_authored_bytes(resources, x)?;
            seen.try_reserve(1).map_err(|_| {
                AsciiError::allocation_failed(AsciiResourceLimitPhase::LayoutWork.as_str())
            })?;
            if !seen.insert((datum.slot, x)) {
                continue;
            }
            slot_values
                .try_reserve(1)
                .map_err(|_| AsciiError::AllocationFailed {
                    phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
                })?;
            let x = match x_label {
                Cow::Borrowed(value) => Cow::Borrowed(grapheme_safe_trim(value)),
                Cow::Owned(_) => Cow::Owned(owned_labels.copy(x, resources)?),
            };
            slot_values.push(x);
        }
    }

    for (slot, mut slot_values) in authored_x_by_slot.into_iter().enumerate() {
        if slot_values.is_empty() {
            continue;
        }
        let Some(target) = labels.get_mut(slot) else {
            return Err(resources.grid_overflow());
        };
        if slot_values.len() == 1 {
            let value = slot_values.pop().ok_or_else(|| resources.grid_overflow())?;
            *target = HorizontalAxisLabelPlan::Single(value);
            continue;
        }

        let mut materialized_bytes = 0usize;
        for (index, x) in slot_values.iter().enumerate() {
            let separator = if index == 0 { "" } else { " / " };
            materialized_bytes = materialized_bytes
                .checked_add(separator.len())
                .and_then(|bytes| bytes.checked_add(x.len()))
                .ok_or_else(|| resources.work_overflow())?;
        }
        *target = HorizontalAxisLabelPlan::JoinedFragments {
            fragments: slot_values,
            materialized_bytes,
        };
    }
    Ok(labels)
}

#[allow(clippy::too_many_arguments)]
fn build_series_plan<'a>(
    plot: &'a XyChartPlotModel,
    series_index: usize,
    kind_index: usize,
    x_axis: &AxisPlan,
    category_labels: &[Cow<'a, str>],
    band_index: Option<&HashMap<&str, usize>>,
    slot_count: usize,
    owned_labels: &mut OwnedLabelBudget,
    resources: &mut ResourceContext,
) -> Result<SeriesPlan<'a>> {
    let data_len = effective_sample_count(plot);
    let mut data = Vec::new();
    data.try_reserve_exact(data_len)
        .map_err(|_| AsciiError::AllocationFailed {
            phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
        })?;

    if plot.data.is_empty() {
        for (index, value) in plot.values.iter().copied().enumerate() {
            resources.charge_layout_work(1)?;
            let (x, (slot, normalized_x, x_clipped)) = match x_axis {
                AxisPlan::Band {
                    authored_category_count,
                } if index < *authored_category_count => (None, (index, None, false)),
                AxisPlan::Band { .. } => (
                    None,
                    x_axis.resolve_sample_position(
                        category_labels,
                        band_index,
                        category_labels
                            .get(index)
                            .ok_or_else(|| resources.grid_overflow())?
                            .as_ref(),
                        index,
                        slot_count,
                        resources,
                    )?,
                ),
                AxisPlan::Linear { range } => {
                    let value = if plot.values.len() <= 1 {
                        range.min
                    } else {
                        range.interpolate(index, plot.values.len() - 1)
                    };
                    let label = with_data_number(value, |text| owned_labels.copy(text, resources))?;
                    let position = x_axis.resolve_sample_position(
                        category_labels,
                        band_index,
                        &label,
                        index,
                        slot_count,
                        resources,
                    )?;
                    (Some(Cow::Owned(label)), position)
                }
            };
            data.push(SeriesDatum {
                x,
                value: Some(value),
                has_point_label: plot.point_labels.get(index).is_some(),
                authored_x: false,
                slot,
                normalized_x,
                x_clipped,
            });
        }
    } else {
        for (index, (x, value)) in plot.data.iter().enumerate() {
            charge_authored_bytes(resources, x)?;
            let (slot, normalized_x, x_clipped) = x_axis.resolve_sample_position(
                category_labels,
                band_index,
                x,
                index,
                slot_count,
                resources,
            )?;
            data.push(SeriesDatum {
                x: Some(Cow::Borrowed(x.as_str())),
                value: *value,
                has_point_label: plot.point_labels.get(index).is_some(),
                authored_x: true,
                slot,
                normalized_x,
                x_clipped,
            });
        }
    }

    let has_orphan_point_labels = plot.point_labels.len() > data_len;

    Ok(SeriesPlan {
        series_index,
        kind_index,
        plot_type: plot.plot_type,
        title: plot.title.as_deref(),
        data,
        has_orphan_point_labels,
        bar_lane: (plot.plot_type == XyChartPlotType::Bar).then_some(kind_index),
    })
}

pub(super) const fn effective_sample_count(plot: &XyChartPlotModel) -> usize {
    if plot.data.is_empty() {
        plot.values.len()
    } else {
        plot.data.len()
    }
}

const AUTHORED_TEXT_WORK_CHUNK_BYTES: usize = 4 * 1024;

fn charge_authored_bytes(resources: &ResourceContext, value: &str) -> Result<()> {
    charge_authored_bytes_count(resources, value.len().max(1))
}

fn charge_authored_bytes_count(resources: &ResourceContext, bytes: usize) -> Result<()> {
    let mut remaining = bytes;
    while remaining > 0 {
        let chunk = remaining.min(AUTHORED_TEXT_WORK_CHUNK_BYTES);
        resources.charge_layout_work(chunk)?;
        remaining -= chunk;
    }
    Ok(())
}

#[derive(Default)]
struct OwnedLabelBudget {
    bytes: usize,
}

impl OwnedLabelBudget {
    fn copy(&mut self, text: &str, resources: &ResourceContext) -> Result<String> {
        let limit = AsciiResourceLimitId::MaxOutputBytes;
        let bytes = self
            .bytes
            .checked_add(text.len())
            .ok_or_else(|| resources.overflow(limit))?;
        resources.check(limit, bytes)?;
        charge_authored_bytes(resources, text)?;
        let mut label = String::new();
        label.try_reserve_exact(text.len()).map_err(|_| {
            AsciiError::allocation_failed(AsciiResourceLimitPhase::LayoutWork.as_str())
        })?;
        label.push_str(text);
        self.bytes = bytes;
        Ok(label)
    }
}

pub(super) const fn plot_type_name(plot_type: XyChartPlotType) -> &'static str {
    match plot_type {
        XyChartPlotType::Line => "line",
        XyChartPlotType::Bar => "bar",
    }
}

fn build_value_range(
    axis: &XyChartAxisModel,
    series: &[SeriesPlan<'_>],
    resources: &mut ResourceContext,
) -> Result<ValueRange> {
    let mut data_min = f64::INFINITY;
    let mut data_max = f64::NEG_INFINITY;
    for series in series {
        resources.charge_layout_work(1)?;
        for value in series.data.iter().filter_map(|datum| datum.value) {
            resources.charge_layout_work(1)?;
            if value.is_finite() {
                data_min = data_min.min(value);
                data_max = data_max.max(value);
            }
        }
    }

    let (axis_min, axis_max) = match axis {
        XyChartAxisModel::Linear { min, max, .. } => {
            (min.filter(|v| v.is_finite()), max.filter(|v| v.is_finite()))
        }
        XyChartAxisModel::Band { .. } => (None, None),
    };
    let fallback_min = if data_min.is_finite() { data_min } else { 0.0 };
    let fallback_max = if data_max.is_finite() { data_max } else { 1.0 };
    Ok(ValueRange {
        min: axis_min.unwrap_or(fallback_min),
        max: axis_max.unwrap_or(fallback_max),
    })
}

#[derive(Debug)]
pub(super) struct CompactBarSlotValues(Vec<Option<Option<f64>>>);

impl CompactBarSlotValues {
    fn try_new(
        slot_count: usize,
        resources: &mut ResourceContext,
        checkpoints: &mut XyChartCheckpointCursor<'_>,
    ) -> Result<Self> {
        let mut values = Vec::new();
        values
            .try_reserve_exact(slot_count)
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::Layout.as_str(),
            })?;
        for _ in 0..slot_count {
            checkpoints.tick(OperationPhase::Layout)?;
            resources.charge_layout_work(1)?;
            values.push(None);
        }
        Ok(Self(values))
    }

    fn record_first(
        &mut self,
        slot: usize,
        value: Option<f64>,
        resources: &ResourceContext,
    ) -> Result<()> {
        let planned = self
            .0
            .get_mut(slot)
            .ok_or_else(|| resources.grid_overflow())?;
        if planned.is_none() {
            *planned = Some(value);
        }
        Ok(())
    }

    pub(super) fn value(&self, slot: usize) -> Option<f64> {
        self.0.get(slot).copied().flatten().flatten()
    }
}

#[derive(Debug, Clone, Copy)]
enum OrthogonalSegment {
    Horizontal {
        row: usize,
        from_col: usize,
        to_col: usize,
    },
    Vertical {
        col: usize,
        from_row: usize,
        to_row: usize,
    },
}

#[derive(Debug, Clone, Copy)]
struct OrthogonalConnection {
    segments: [Option<OrthogonalSegment>; 3],
}

impl OrthogonalConnection {
    fn new(from: (usize, usize), to: (usize, usize), resources: &ResourceContext) -> Result<Self> {
        let (from_row, from_col) = from;
        let (to_row, to_col) = to;
        let segments = if from_col == to_col {
            [
                Some(OrthogonalSegment::Vertical {
                    col: from_col,
                    from_row,
                    to_row,
                }),
                None,
                None,
            ]
        } else if from_row == to_row {
            [
                Some(OrthogonalSegment::Horizontal {
                    row: from_row,
                    from_col,
                    to_col,
                }),
                None,
                None,
            ]
        } else {
            let mid_col = resources.checked_grid_add(from_col, to_col)? / 2;
            [
                Some(OrthogonalSegment::Horizontal {
                    row: from_row,
                    from_col,
                    to_col: mid_col,
                }),
                Some(OrthogonalSegment::Vertical {
                    col: mid_col,
                    from_row,
                    to_row,
                }),
                Some(OrthogonalSegment::Horizontal {
                    row: to_row,
                    from_col: mid_col,
                    to_col,
                }),
            ]
        };
        Ok(Self { segments })
    }

    fn segments(self) -> impl Iterator<Item = OrthogonalSegment> {
        self.segments.into_iter().flatten()
    }
}

#[derive(Debug)]
struct LineTopology {
    width: usize,
    height: usize,
    cells: Vec<LineTopologyCell>,
}

impl LineTopology {
    fn new(
        width: usize,
        height: usize,
        resources: &mut ResourceContext,
        checkpoints: &mut XyChartCheckpointCursor<'_>,
    ) -> Result<Self> {
        let extent = resources.grid_extent(width, height)?;
        let concurrent_cells = resources.checked_grid_mul(extent.cells(), 2)?;
        resources.check(AsciiResourceLimitId::MaxGridCells, concurrent_cells)?;
        resources.charge_layout_work(extent.cells())?;
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(extent.cells())
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::Layout.as_str(),
            })?;
        for _ in 0..extent.cells() {
            checkpoints.tick(OperationPhase::Layout)?;
            cells.push(LineTopologyCell::default());
        }
        Ok(Self {
            width,
            height,
            cells,
        })
    }

    fn connect(
        &mut self,
        from: (usize, usize),
        to: (usize, usize),
        series_index: usize,
        resources: &mut ResourceContext,
        checkpoints: &mut XyChartCheckpointCursor<'_>,
    ) -> Result<()> {
        for segment in OrthogonalConnection::new(from, to, resources)?.segments() {
            match segment {
                OrthogonalSegment::Horizontal {
                    row,
                    from_col,
                    to_col,
                } => self.connect_horizontal(
                    row,
                    from_col,
                    to_col,
                    series_index,
                    resources,
                    checkpoints,
                )?,
                OrthogonalSegment::Vertical {
                    col,
                    from_row,
                    to_row,
                } => self.connect_vertical(
                    col,
                    from_row,
                    to_row,
                    series_index,
                    resources,
                    checkpoints,
                )?,
            }
        }
        Ok(())
    }

    fn mark_point(
        &mut self,
        row: usize,
        col: usize,
        series_index: usize,
        resources: &ResourceContext,
    ) -> Result<()> {
        self.cell_mut(row, col, resources)?
            .add(LINE_POINT, series_index);
        Ok(())
    }

    fn paint(
        &self,
        canvas: &mut Canvas,
        chars: ChartChars,
        plan: &TerminalChartPlan<'_>,
        resources: &mut ResourceContext,
        checkpoints: &mut XyChartCheckpointCursor<'_>,
    ) -> Result<()> {
        resources.charge_layout_work(self.cells.len())?;
        for (index, cell) in self.cells.iter().copied().enumerate() {
            checkpoints.tick(OperationPhase::Layout)?;
            if cell.is_empty() {
                continue;
            }
            let row = index / self.width;
            let col = index % self.width;
            let (glyph, role) = match cell.point_owner {
                LineOwnership::Series(owner) => (
                    chars.series_symbol(&plan.series[owner]),
                    AsciiColorRole::ChartSeries(owner),
                ),
                LineOwnership::Shared => ('X', AsciiColorRole::ChartAxis),
                LineOwnership::Empty => (chars.line_glyph(cell), cell.owner.role()),
            };
            resources.check_grapheme_bytes(glyph.len_utf8())?;
            canvas.try_set_role(col, row, glyph, role)?;
        }
        Ok(())
    }

    fn connect_horizontal(
        &mut self,
        row: usize,
        from_col: usize,
        to_col: usize,
        series_index: usize,
        resources: &mut ResourceContext,
        checkpoints: &mut XyChartCheckpointCursor<'_>,
    ) -> Result<()> {
        let start = from_col.min(to_col);
        let end = from_col.max(to_col);
        let steps = checked_grid_sub(resources, end, start)?;
        resources.charge_layout_work(steps)?;
        for col in start..end {
            checkpoints.tick(OperationPhase::Layout)?;
            self.cell_mut(row, col, resources)?
                .add(LINE_EAST, series_index);
            self.cell_mut(row, col + 1, resources)?
                .add(LINE_WEST, series_index);
        }
        Ok(())
    }

    fn connect_vertical(
        &mut self,
        col: usize,
        from_row: usize,
        to_row: usize,
        series_index: usize,
        resources: &mut ResourceContext,
        checkpoints: &mut XyChartCheckpointCursor<'_>,
    ) -> Result<()> {
        let start = from_row.min(to_row);
        let end = from_row.max(to_row);
        let steps = checked_grid_sub(resources, end, start)?;
        resources.charge_layout_work(steps)?;
        for row in start..end {
            checkpoints.tick(OperationPhase::Layout)?;
            self.cell_mut(row, col, resources)?
                .add(LINE_SOUTH, series_index);
            self.cell_mut(row + 1, col, resources)?
                .add(LINE_NORTH, series_index);
        }
        Ok(())
    }

    fn cell_mut(
        &mut self,
        row: usize,
        col: usize,
        resources: &ResourceContext,
    ) -> Result<&mut LineTopologyCell> {
        if row >= self.height || col >= self.width {
            return Err(resources.grid_overflow());
        }
        let index =
            resources.checked_grid_add(resources.checked_grid_mul(row, self.width)?, col)?;
        self.cells
            .get_mut(index)
            .ok_or_else(|| resources.grid_overflow())
    }
}

#[derive(Clone, Copy)]
pub(super) struct PlotGeometry {
    pub(super) area: XyChartPlotArea,
    pub(super) extent: LogicalExtent,
    pub(super) horizontal: bool,
}

pub(super) fn paint_plot(
    canvas: &mut Canvas,
    plan: &TerminalChartPlan<'_>,
    chars: ChartChars,
    geometry: PlotGeometry,
    collect_bar_values: bool,
    resources: &mut ResourceContext,
    checkpoints: &mut XyChartCheckpointCursor<'_>,
) -> Result<Option<CompactBarSlotValues>> {
    if plan.y_range.crosses_zero() {
        let extent = geometry.extent;
        if geometry.horizontal {
            let column = plan.y_range.zero_cell(extent.width());
            for row in 0..extent.height() {
                canvas.try_set_role(column, row, chars.vertical_axis, AsciiColorRole::ChartAxis)?;
            }
        } else {
            let row = extent.height() - 1 - plan.y_range.zero_cell(extent.height());
            for column in 0..extent.width() {
                canvas.try_set_role(
                    column,
                    row,
                    chars.horizontal_axis,
                    AsciiColorRole::ChartAxis,
                )?;
            }
        }
    }
    let mut bar_values = if collect_bar_values {
        Some(CompactBarSlotValues::try_new(
            plan.slot_count,
            resources,
            checkpoints,
        )?)
    } else {
        None
    };
    for series in &plan.series {
        resources.charge_layout_work(1)?;
        if series.plot_type != XyChartPlotType::Bar {
            continue;
        }
        let role = AsciiColorRole::ChartSeries(series.series_index);
        for datum in &series.data {
            checkpoints.tick(OperationPhase::Layout)?;
            resources.charge_layout_work(1)?;
            let slot = plan.sample_slot(datum);
            if let Some(values) = &mut bar_values {
                values.record_first(slot, datum.value, resources)?;
            }
            let Some(value) = datum.value.filter(|value| value.is_finite()) else {
                continue;
            };
            if geometry.horizontal {
                let row_start =
                    resources.checked_grid_mul(slot, plan.horizontal_rows_per_slot())?;
                let row = resources.checked_grid_add(row_start, series.bar_lane.unwrap_or(0))?;
                let span = horizontal_bar_span(value, plan.y_range, geometry.area);
                resources.charge_layout_work(span.len())?;
                if !span.is_empty() {
                    resources.check_grapheme_bytes(chars.bar.len_utf8())?;
                }
                for col in span {
                    checkpoints.tick(OperationPhase::Layout)?;
                    canvas.try_set_role(col, row, chars.series_symbol(series), role)?;
                }
            } else if let Some((low, high, _)) =
                vertical_bar_levels(value, plan.y_range, geometry.area.vertical_height)
            {
                let (start, width) = vertical_bar_span(
                    plan,
                    series,
                    datum,
                    geometry.extent.width(),
                    geometry.area,
                    resources,
                )?;
                let end = resources.checked_grid_add(start, width)?;
                resources.check_grapheme_bytes(chars.bar.len_utf8())?;
                for level in low..=high {
                    checkpoints.tick(OperationPhase::Layout)?;
                    resources.charge_layout_work(width)?;
                    let row = checked_grid_sub(resources, geometry.area.vertical_height, level)?;
                    for col in start..end {
                        checkpoints.tick(OperationPhase::Layout)?;
                        canvas.try_set_role(col, row, chars.series_symbol(series), role)?;
                    }
                }
            }
        }
    }

    if plan.line_series_count > 0 {
        let mut topology = LineTopology::new(
            geometry.extent.width(),
            geometry.extent.height(),
            resources,
            checkpoints,
        )?;
        for series in &plan.series {
            resources.charge_layout_work(1)?;
            if series.plot_type != XyChartPlotType::Line {
                continue;
            }
            let mut previous = None;
            for datum in &series.data {
                checkpoints.tick(OperationPhase::Layout)?;
                resources.charge_layout_work(1)?;
                let Some(point) =
                    plan.projected_point(datum, geometry.area, geometry.horizontal, resources)?
                else {
                    previous = None;
                    continue;
                };
                if let Some(previous) = previous {
                    topology.connect(
                        previous,
                        point,
                        series.series_index,
                        resources,
                        checkpoints,
                    )?;
                }
                resources.charge_layout_work(1)?;
                topology.mark_point(point.0, point.1, series.series_index, resources)?;
                previous = Some(point);
            }
        }
        topology.paint(canvas, chars, plan, resources, checkpoints)?;
    }

    Ok(bar_values)
}

pub(super) fn apply_vertical_bar_data_labels(
    canvas: &mut Canvas,
    plan: &TerminalChartPlan<'_>,
    geometry: PlotGeometry,
    resources: &mut ResourceContext,
    checkpoints: &mut XyChartCheckpointCursor<'_>,
) -> Result<()> {
    let series = &plan.series[0];
    let area = geometry.area;
    // All bars are painted first. Overlapping labels can clear an earlier label's cells.
    for datum in &series.data {
        checkpoints.tick(OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        let Some(value) = datum.value.filter(|value| value.is_finite()) else {
            continue;
        };
        let Some((_, _, label_level)) =
            vertical_bar_levels(value, plan.y_range, area.vertical_height)
        else {
            continue;
        };
        let row = checked_grid_sub(resources, area.vertical_height, label_level)?;
        let (start, width) = vertical_bar_span(
            plan,
            series,
            datum,
            geometry.extent.width(),
            area,
            resources,
        )?;
        resources.charge_layout_work(width)?;
        let fitted = fit_centered(
            &format_data_number(value),
            width,
            area.width_profile,
            resources,
        )?;
        canvas.write_text_role(start, row, &fitted, AsciiColorRole::Text)?;
    }
    Ok(())
}

fn vertical_bar_span(
    plan: &TerminalChartPlan<'_>,
    series: &SeriesPlan<'_>,
    datum: &SeriesDatum<'_>,
    plot_width: usize,
    plot_area: XyChartPlotArea,
    resources: &ResourceContext,
) -> Result<(usize, usize)> {
    if plot_width == 0 {
        return Ok((0, 0));
    }
    let lane_count = plan.bar_series_count.max(1);
    let lane = series.bar_lane.unwrap_or(0).min(lane_count - 1);

    if matches!(&plan.x_axis, AxisPlan::Band { .. }) {
        let slot = plan.sample_slot(datum);
        let band_start = plot_area.vertical_band_start(slot, resources)?;
        if lane_count == 1 {
            return Ok((band_start, plot_area.category_band_width));
        }

        if lane_count <= plot_area.category_band_width {
            let lane_width = plot_area.category_band_width / lane_count;
            let remainder = plot_area.category_band_width % lane_count;
            let extra_before = lane.min(remainder);
            let lane_offset = resources
                .checked_grid_add(resources.checked_grid_mul(lane, lane_width)?, extra_before)?;
            let width = lane_width + usize::from(lane < remainder);
            return Ok((resources.checked_grid_add(band_start, lane_offset)?, width));
        }

        let offset = lane % plot_area.category_band_width;
        return Ok((resources.checked_grid_add(band_start, offset)?, 1));
    }

    let center = plan.sample_vertical_column(datum, plot_width, plot_area, resources)?;
    if lane_count == 1 {
        let width = plot_area.category_band_width.min(plot_width).max(1);
        let start = center
            .saturating_sub(width / 2)
            .min(checked_grid_sub(resources, plot_width, width)?);
        return Ok((start, width));
    }

    let visible_lanes = lane_count.min(plot_width);
    let start = center
        .saturating_sub(visible_lanes / 2)
        .min(checked_grid_sub(resources, plot_width, visible_lanes)?);
    let offset = lane.min(visible_lanes - 1);
    Ok((resources.checked_grid_add(start, offset)?, 1))
}

pub(super) fn horizontal_bar_span(
    value: f64,
    y_range: ValueRange,
    plot_area: XyChartPlotArea,
) -> std::ops::Range<usize> {
    if y_range.crosses_zero() {
        signed_span(value, y_range, plot_area.horizontal_width)
    } else {
        0..bar_height(value, y_range, plot_area.horizontal_width)
    }
}

fn fit_centered(
    source: &str,
    width: usize,
    width_profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<String> {
    let mut value = String::new();
    let mut scan_resources = resources.clone();
    let metrics = visit_fitted_safe_line(
        source,
        width,
        width_profile,
        &mut scan_resources,
        |grapheme| {
            value
                .try_reserve(grapheme.len())
                .map_err(|_| AsciiError::AllocationFailed {
                    phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
                })?;
            value.push_str(grapheme);
            Ok(())
        },
    )?;
    let remaining = checked_grid_sub(resources, width, metrics.materialized_width)?;
    let left = remaining / 2;
    let right = checked_grid_sub(resources, remaining, left)?;
    let capacity = left
        .checked_add(value.len())
        .and_then(|capacity| capacity.checked_add(right))
        .ok_or_else(|| AsciiError::AllocationFailed {
            phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
        })?;
    let mut fitted = String::new();
    fitted
        .try_reserve_exact(capacity)
        .map_err(|_| AsciiError::AllocationFailed {
            phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
        })?;
    fitted.extend(std::iter::repeat_n(' ', left));
    fitted.push_str(&value);
    fitted.extend(std::iter::repeat_n(' ', right));
    Ok(fitted)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FittedSafeLineMetrics {
    materialized_width: usize,
    truncated: bool,
}

fn visit_fitted_safe_line(
    value: &str,
    width: usize,
    width_profile: TerminalWidthProfile,
    resources: &mut ResourceContext,
    mut visit: impl FnMut(&str) -> Result<()>,
) -> Result<FittedSafeLineMetrics> {
    let mut materialized_width = 0usize;
    let mut truncated = false;
    let policy = resources.policy();
    visit_safe_line_graphemes(
        resources,
        value,
        width_profile,
        |grapheme, grapheme_width| {
            let next_width = materialized_width
                .checked_add(grapheme_width)
                .ok_or_else(|| policy.overflow(AsciiResourceLimitId::MaxGridCells))?;
            if next_width > width {
                truncated = true;
                return Ok(false);
            }
            visit(grapheme)?;
            materialized_width = next_width;
            Ok(true)
        },
    )?;
    Ok(FittedSafeLineMetrics {
        materialized_width,
        truncated,
    })
}

pub(super) fn checked_grid_sub(
    resources: &ResourceContext,
    left: usize,
    right: usize,
) -> Result<usize> {
    left.checked_sub(right).ok_or_else(|| {
        resources
            .policy()
            .overflow(AsciiResourceLimitId::MaxGridCells)
    })
}

fn signed_span(value: f64, range: ValueRange, cells: usize) -> std::ops::Range<usize> {
    let zero = range.zero_cell(cells);
    if value == 0.0 || !value.is_finite() {
        return zero..zero;
    }
    if cells < 3 {
        return if value.is_sign_positive() == (range.max > range.min) {
            cells - 1..cells
        } else {
            0..1
        };
    }
    let target = range.signed_cell(value, cells);
    if value.is_sign_positive() == (range.max > range.min) {
        zero + 1..target.max(zero + 1) + 1
    } else {
        target.min(zero - 1)..zero
    }
}
fn bar_height(value: f64, range: ValueRange, height: usize) -> usize {
    (range.normalized(value) * height as f64).round() as usize
}

/// Returns `(low_level, high_level, label_level)` as 1-based inclusive vertical bar levels.
/// When the y-axis crosses zero, bars originate from the explicit zero baseline (extending upward
/// for positive values and downward for negative values).
fn vertical_bar_levels(
    value: f64,
    range: ValueRange,
    height: usize,
) -> Option<(usize, usize, usize)> {
    if range.crosses_zero() {
        let span = signed_span(value, range, height);
        let label = if span.start < range.zero_cell(height) {
            span.start + 1
        } else {
            span.end
        };
        (!span.is_empty()).then_some((span.start + 1, span.end, label))
    } else {
        let level = bar_height(value, range, height);
        (level > 0).then_some((1, level, level))
    }
}

fn line_level(value: f64, range: ValueRange, height: usize) -> usize {
    if range.crosses_zero() {
        return range.signed_cell(value, height) + 1;
    }
    bar_height(value, range, height).clamp(1, height)
}

pub(super) fn format_data_number(value: f64) -> String {
    with_data_number(value, str::to_owned)
}

fn with_formatted_number<T>(number: fmt::Arguments<'_>, visit: impl FnOnce(&str) -> T) -> T {
    const MAX_NUMBER_LABEL_BYTES: usize = 384;
    let mut buffer = [0; MAX_NUMBER_LABEL_BYTES];
    let mut remaining = buffer.as_mut_slice();
    remaining
        .write_fmt(number)
        .expect("bounded XYChart number format");
    let len = MAX_NUMBER_LABEL_BYTES - remaining.len();
    visit(std::str::from_utf8(&buffer[..len]).expect("ASCII XYChart number format"))
}

fn with_data_number<T>(value: f64, visit: impl FnOnce(&str) -> T) -> T {
    if value == 0.0 {
        return visit("0");
    }
    with_formatted_number(format_args!("{value}"), visit)
}

pub(super) fn format_tick_number(value: f64, step: f64) -> String {
    with_tick_number(value, step, str::to_owned)
}

fn with_tick_number<T>(value: f64, step: f64, visit: impl FnOnce(&str) -> T) -> T {
    if !value.is_finite() || value == 0.0 {
        return with_data_number(value, visit);
    }
    let abs_value = value.abs();
    let magnitude = if step.is_finite() {
        step.abs()
    } else {
        abs_value
    };
    if abs_value >= 1e12 || abs_value < 1e-6 {
        return with_scientific_tick(value, magnitude, visit);
    }
    if magnitude != 0.0 && magnitude < 1e-12 {
        return with_data_number(value, visit);
    }
    let precision = if magnitude == 0.0 {
        0
    } else if magnitude >= 1.0 {
        usize::from((magnitude - magnitude.round()).abs() > 1e-9) * 2
    } else {
        ((-magnitude.log10()).ceil() as usize + 1).min(15)
    };
    with_formatted_number(format_args!("{value:.precision$}"), |raw| {
        let text = trim_decimal_zeros(raw);
        visit(if text == "-0" { "0" } else { text })
    })
}

fn with_scientific_tick<T>(value: f64, step_magnitude: f64, visit: impl FnOnce(&str) -> T) -> T {
    let precision = if step_magnitude > 0.0 && step_magnitude.is_finite() {
        let value_exp = value.abs().log10().floor();
        let step_exp = step_magnitude.log10().floor();
        ((value_exp - step_exp).max(0.0) as usize + 2).min(12)
    } else {
        3
    };
    with_formatted_number(format_args!("{value:.precision$e}"), |raw| {
        let Some((mantissa, exponent)) = raw.split_once('e') else {
            return visit(raw);
        };
        let mantissa = trim_decimal_zeros(mantissa);
        if mantissa == "-0" {
            return visit("0");
        }
        with_formatted_number(format_args!("{mantissa}e{exponent}"), visit)
    })
}

fn trim_decimal_zeros(text: &str) -> &str {
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;
    use merman_model::resources::ResourceProfile;
    use merman_model::{CancelReason, OperationControl};

    fn default_resources() -> AsciiResourcePolicy {
        AsciiResourcePolicy::default()
    }

    fn chart(x_axis: XyChartAxisModel, plots: Vec<XyChartPlotModel>) -> XyChartDiagramModel {
        XyChartDiagramModel {
            orientation: String::new(),
            title: None,
            acc_title: None,
            acc_descr: None,
            x_axis,
            y_axis: linear_axis(0.0, 1.0),
            plots,
        }
    }

    fn linear_axis(min: f64, max: f64) -> XyChartAxisModel {
        XyChartAxisModel::Linear {
            title: String::new(),
            min: Some(min),
            max: Some(max),
        }
    }

    fn band_axis(categories: Vec<String>) -> XyChartAxisModel {
        XyChartAxisModel::Band {
            title: String::new(),
            categories,
        }
    }

    fn values_plot(plot_type: XyChartPlotType, count: usize) -> XyChartPlotModel {
        XyChartPlotModel {
            plot_type,
            title: None,
            values: vec![1.0; count],
            data: Vec::new(),
            point_labels: Vec::new(),
        }
    }

    #[test]
    fn large_band_categories_are_borrowed_by_every_series_and_axis_label() {
        let categories = ['A', 'B', 'C', 'D'].map(|letter| letter.to_string().repeat(200_000));
        let model = chart(
            band_axis(Vec::from(categories)),
            (0..3_000)
                .map(|_| values_plot(XyChartPlotType::Bar, 4))
                .collect(),
        );
        let XyChartAxisModel::Band { categories, .. } = &model.x_axis else {
            unreachable!();
        };
        let mut resources = ResourceContext::new(AsciiResourcePolicy::for_profile(
            ResourceProfile::Constrained,
        ));
        let cardinality = TerminalChartCardinality::measure(&model, &mut resources).unwrap();
        let plan = TerminalChartPlan::build(&model, cardinality, true, &mut resources).unwrap();
        assert_eq!(plan.series.len(), 3_000);
        for (slot, category) in categories.iter().enumerate() {
            let original = category.as_str();
            assert!(
                matches!(&plan.category_labels[slot], Cow::Borrowed(label) if std::ptr::eq(*label, original))
            );
            assert!(
                plan.horizontal_axis_labels[slot]
                    .single_text(&plan.category_labels)
                    .is_some_and(|label| std::ptr::eq(label, original))
            );
            for series in &plan.series {
                assert!(std::ptr::eq(
                    plan.sample_x_label(&series.data[slot], slot),
                    original
                ));
                assert_eq!(plan.sample_slot(&series.data[slot]), slot);
            }
        }
    }

    #[test]
    fn disclosure_admits_many_unique_categories_and_samples() {
        for (category_count, horizontal, plot_type) in [
            (1_000, true, XyChartPlotType::Bar),
            (0, true, XyChartPlotType::Bar),
            (0, false, XyChartPlotType::Line),
            (0, false, XyChartPlotType::Bar),
        ] {
            let prefix = "x".repeat(40);
            let model = chart(
                band_axis(
                    (0..category_count)
                        .map(|index| format!("{prefix}{index:04}"))
                        .collect(),
                ),
                vec![values_plot(plot_type, 2_000)],
            );
            let mut resources = ResourceContext::new(AsciiResourcePolicy::for_profile(
                ResourceProfile::Interactive,
            ));
            let cardinality = TerminalChartCardinality::measure(&model, &mut resources).unwrap();
            let plan =
                TerminalChartPlan::build(&model, cardinality, horizontal, &mut resources).unwrap();
            let area = XyChartPlotArea::from_options(
                &AsciiRenderOptions::ascii().with_xychart_category_band_width(44),
            );
            let disclosure = plan
                .disclosure_plan(area, horizontal, true, true, &mut resources)
                .unwrap();
            assert_eq!(
                disclosure.values,
                category_count > 0,
                "{horizontal} {plot_type:?}"
            );
            assert!(resources.layout_work_used() < 1_000_000);
        }
    }

    #[test]
    fn disclosure_detects_duplicate_categories_and_sample_projections() {
        let area = XyChartPlotArea::from_options(&AsciiRenderOptions::ascii());
        for (horizontal, plot_type) in [
            (true, XyChartPlotType::Bar),
            (false, XyChartPlotType::Line),
            (false, XyChartPlotType::Bar),
        ] {
            let mut plot = values_plot(plot_type, 0);
            plot.data = vec![("A".into(), Some(1.0)), ("A".into(), Some(1.0))];
            let model = chart(band_axis(vec!["A".into(), "B".into()]), vec![plot]);
            let mut resources = ResourceContext::new(default_resources());
            let cardinality = TerminalChartCardinality::measure(&model, &mut resources).unwrap();
            let plan =
                TerminalChartPlan::build(&model, cardinality, horizontal, &mut resources).unwrap();
            assert!(
                plan.disclosure_plan(area, horizontal, true, true, &mut resources)
                    .unwrap()
                    .values
            );
        }
        let model = chart(
            band_axis(vec!["A".into(), "A".into()]),
            vec![values_plot(XyChartPlotType::Bar, 2)],
        );
        let mut resources = ResourceContext::new(default_resources());
        let cardinality = TerminalChartCardinality::measure(&model, &mut resources).unwrap();
        let plan = TerminalChartPlan::build(&model, cardinality, true, &mut resources).unwrap();
        let disclosure = plan
            .disclosure_plan(area, true, true, true, &mut resources)
            .unwrap();
        assert!(disclosure.values && disclosure.band_domain);
    }

    #[test]
    fn adjacent_bar_intervals_touch_without_overlapping() {
        let resources = ResourceContext::new(default_resources());
        assert!(!bar_intervals_overlap(&mut [(2, 5), (0, 2), (5, 6)], &resources).unwrap());
        assert!(bar_intervals_overlap(&mut [(2, 5), (0, 3)], &resources).unwrap());
    }

    #[test]
    fn linear_axis_deduplicates_many_labels_in_first_seen_order() {
        let expected: Vec<_> = (0..1_000)
            .rev()
            .map(|index| format!("-1.{index:04}"))
            .collect();
        let mut plot = values_plot(XyChartPlotType::Line, 0);
        plot.data = expected
            .iter()
            .chain(expected.iter().rev())
            .map(|label| (label.clone(), Some(1.0)))
            .collect();
        let model = chart(linear_axis(0.0, 1.0), vec![plot]);
        let mut resources = ResourceContext::new(AsciiResourcePolicy::for_profile(
            ResourceProfile::Interactive,
        ));
        let cardinality = TerminalChartCardinality::measure(&model, &mut resources).unwrap();
        let plan = TerminalChartPlan::build(&model, cardinality, true, &mut resources).unwrap();
        let labels = plan.materialize_horizontal_axis_labels(&resources).unwrap();
        assert_eq!(labels[0], expected.join(" / "));
        assert_eq!(labels[1_999], "1");
        assert!(resources.layout_work_used() < 200_000);
    }

    #[test]
    fn tick_formatter_keeps_representable_sub_epsilon_steps_distinct() {
        let step = f64::EPSILON;
        assert_ne!(
            format_tick_number(1.0, step),
            format_tick_number(1.0 + step, step)
        );
    }

    #[test]
    fn linear_samples_align_with_the_first_and_last_axis_band_centers() {
        let options = AsciiRenderOptions::ascii().with_xychart_category_band_width(4);
        let plot_area = XyChartPlotArea::from_options(&options);
        let resources = ResourceContext::new(default_resources());
        let axis = AxisPlan::Linear {
            range: ValueRange {
                min: 0.0,
                max: 10.0,
            },
        };
        let plot_width = plot_area
            .vertical_plot_width(2, &resources)
            .expect("two linear slots should fit");
        let datum = |normalized_x| SeriesDatum {
            x: Some(Cow::Borrowed("")),
            value: Some(0.0),
            has_point_label: false,
            authored_x: false,
            slot: 0,
            normalized_x: Some(normalized_x),
            x_clipped: false,
        };

        assert_eq!(
            axis.sample_column(&datum(0.0), 2, plot_width, plot_area, &resources)
                .expect("minimum x should map"),
            plot_area
                .vertical_band_center(0, &resources)
                .expect("first band center should fit")
        );
        assert_eq!(
            axis.sample_column(&datum(1.0), 2, plot_width, plot_area, &resources)
                .expect("maximum x should map"),
            plot_area
                .vertical_band_center(1, &resources)
                .expect("last band center should fit")
        );
    }

    #[test]
    fn centered_band_text_preserves_wide_and_complex_graphemes_in_canvas() {
        let resources = ResourceContext::new(default_resources());
        for (label, band_width, expected) in [("中", 3, " 中  "), ("👩‍💻", 4, "  👩‍💻  ")]
        {
            let width = band_width + 2;
            let mut canvas = Canvas::try_with_controlled_resources(
                width,
                1,
                TerminalWidthProfile::Unicode,
                &resources,
            )
            .unwrap();
            let label =
                fit_centered(label, band_width, TerminalWidthProfile::Unicode, &resources).unwrap();
            canvas
                .write_text_role(1, 0, &label, AsciiColorRole::Text)
                .unwrap();
            assert_eq!(canvas.finish(), format!("{expected}\n"));
            assert_eq!(
                display_width_with_profile(expected, TerminalWidthProfile::Unicode),
                width
            );
        }
    }

    #[test]
    fn band_labels_admit_utf8_bytes_beyond_the_cell_capacity() {
        let policy = default_resources();
        let mut resources = ResourceContext::new(policy);
        let mut checkpoints = XyChartCheckpointCursor::new(AsciiExecution::for_test(&policy));
        let area = XyChartPlotArea::from_options(
            &AsciiRenderOptions::ascii().with_xychart_category_band_width(2),
        );
        let labels = ["界"; 64];
        let rendered = area
            .band_labels(&labels, &mut resources, &mut checkpoints)
            .unwrap();
        assert_eq!(rendered, labels.join(" "));
        assert_eq!(rendered.len(), 255);
        assert_eq!(
            display_width_with_profile(&rendered, area.width_profile),
            191
        );
    }

    #[test]
    fn fit_centered_obeys_cjk_ambiguous_width() {
        let resources = ResourceContext::new(default_resources());
        assert_eq!(
            fit_centered("·", 3, TerminalWidthProfile::Unicode, &resources)
                .expect("Unicode-width label should fit"),
            " · "
        );
        assert_eq!(
            fit_centered("·", 3, TerminalWidthProfile::Cjk, &resources)
                .expect("CJK-width label should fit"),
            "· "
        );
    }

    #[test]
    fn fit_centered_escapes_terminal_controls_before_measurement() {
        let resources = ResourceContext::new(default_resources());
        let fitted = fit_centered("A\u{1b}B", 10, TerminalWidthProfile::Unicode, &resources)
            .expect("normalized control text should fit");

        assert!(fitted.contains("A\\u{1B}B"));
        assert!(!fitted.contains('\u{1b}'));
        assert_eq!(
            display_width_with_profile(&fitted, TerminalWidthProfile::Unicode),
            10
        );
    }

    #[test]
    fn band_axis_label_work_admission_is_exact() {
        let policy = default_resources()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 5)
            .expect("the exact band-label work limit should be valid");
        let mut resources = ResourceContext::new(policy);
        let axis = AxisPlan::Band {
            authored_category_count: 1,
        };
        let categories = vec!["A".to_string()];
        let labels = axis_labels(
            &axis,
            &categories,
            2,
            &mut OwnedLabelBudget::default(),
            &mut resources,
        )
        .expect("the exact container, category text, and numeric fallback work should fit");

        assert_eq!(labels, ["A", "2"]);
        assert_eq!(resources.layout_work_used(), 5);
    }

    #[test]
    fn band_axis_labels_reject_large_text_at_the_work_boundary() {
        let policy = default_resources()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 2)
            .expect("the bounded band-label work limit should be valid");
        let mut resources = ResourceContext::new(policy);
        let axis = AxisPlan::Band {
            authored_category_count: 1,
        };
        let categories = vec!["A".repeat(256 * 1_024)];
        let error = axis_labels(
            &axis,
            &categories,
            1,
            &mut OwnedLabelBudget::default(),
            &mut resources,
        )
        .expect_err("the category scan must reject at the work boundary");

        let AsciiError::ResourceLimitExceeded(details) = error else {
            panic!("expected a layout-work resource error, got {error:?}");
        };
        assert_eq!(details.limit, AsciiResourceLimitId::MaxLayoutWorkUnits);
        assert_eq!(details.actual, 3);
        assert_eq!(details.max, 2);
        assert_eq!(resources.layout_work_used(), 2);
    }

    #[test]
    fn band_axis_labels_enforce_the_grapheme_limit() {
        let policy = default_resources()
            .with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 1)
            .expect("the bounded grapheme limit should be valid");
        let mut resources = ResourceContext::new(policy);
        let axis = AxisPlan::Band {
            authored_category_count: 1,
        };
        let categories = vec!["é".to_string()];
        let error = axis_labels(
            &axis,
            &categories,
            1,
            &mut OwnedLabelBudget::default(),
            &mut resources,
        )
        .expect_err("the grapheme ceiling must reject the category");

        let AsciiError::ResourceLimitExceeded(details) = error else {
            panic!("expected a grapheme resource error, got {error:?}");
        };
        assert_eq!(details.limit, AsciiResourceLimitId::MaxGraphemeBytes);
        assert_eq!(details.actual, 2);
        assert_eq!(details.max, 1);
    }

    #[test]
    fn band_axis_label_admission_prioritizes_cancellation_over_work_limits() {
        let policy = default_resources()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 1)
            .expect("the bounded band-label work limit should be valid");
        let base_resources = ResourceContext::new(policy);
        let control = OperationControl::new();
        control.cancel();
        let mut resources = base_resources.controlled(control, OperationPhase::Layout);
        let axis = AxisPlan::Band {
            authored_category_count: 1,
        };
        let categories = vec!["A".repeat(256 * 1_024)];
        let error = axis_labels(
            &axis,
            &categories,
            2,
            &mut OwnedLabelBudget::default(),
            &mut resources,
        )
        .expect_err("cancellation must win over the container work ceiling");

        assert!(matches!(
            error,
            AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Layout
                    && cancelled.reason == CancelReason::Requested
        ));
        assert_eq!(resources.layout_work_used(), 0);
    }

    #[test]
    fn numeric_fallback_labels_share_an_aggregate_byte_limit() {
        for (x_axis, ceiling) in [(band_axis(Vec::new()), 1), (linear_axis(1.0, 2.0), 7)] {
            let model = chart(x_axis, vec![values_plot(XyChartPlotType::Bar, 2); 3]);
            let policy = default_resources()
                .with_limit(AsciiResourceLimitId::MaxOutputBytes, ceiling)
                .unwrap();
            let mut resources = ResourceContext::new(policy);
            let cardinality = TerminalChartCardinality::measure(&model, &mut resources).unwrap();
            let error =
                TerminalChartPlan::build(&model, cardinality, false, &mut resources).unwrap_err();
            assert!(matches!(error, AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxOutputBytes && details.actual == ceiling + 1 && details.max == ceiling));
        }
    }

    #[test]
    fn disclosure_stops_after_the_first_overflowing_category_grapheme() {
        let policy = default_resources()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 5)
            .expect("the exact disclosure scan limit should be valid");
        let mut resources = ResourceContext::new(policy);
        let category = format!("{}\u{1b}", "A".repeat(4_096));
        let plan = TerminalChartPlan {
            x_axis: AxisPlan::Band {
                authored_category_count: 1,
            },
            y_range: ValueRange { min: 0.0, max: 1.0 },
            y_linear_domain: LinearDomainPlan {
                authored_min: Some(0.0),
                authored_max: Some(1.0),
                resolved: ValueRange { min: 0.0, max: 1.0 },
            },
            series: Vec::new(),
            category_labels: vec![Cow::Owned(category)],
            horizontal_axis_labels: Vec::new(),
            slot_count: 1,
            bar_series_count: 0,
            line_series_count: 0,
            has_authored_x: false,
        };
        let plot_area = XyChartPlotArea::from_options(
            &AsciiRenderOptions::ascii().with_xychart_category_band_width(1),
        );

        let disclosure = plan
            .disclosure_plan(plot_area, false, true, true, &mut resources)
            .expect("the disclosure scan should stop at the first overflowing grapheme");

        assert!(disclosure.values);
        assert!(disclosure.band_domain);
        assert_eq!(resources.layout_work_used(), 5);
    }

    #[test]
    fn topology_initialization_observes_cancellation_inside_the_cell_loop() {
        let policy = default_resources();
        let mut resources = ResourceContext::new(policy);
        let control = OperationControl::new();
        control.cancel_after_checkpoints(1);
        let mut checkpoints = XyChartCheckpointCursor::new(AsciiExecution::new(&control, &policy));

        let error = LineTopology::new(65, 1, &mut resources, &mut checkpoints)
            .expect_err("the second cadence checkpoint must stop topology initialization");

        assert!(matches!(
            error,
            AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Layout
                    && cancelled.reason == CancelReason::Requested
        ));
    }

    #[test]
    fn topology_initialization_admits_source_and_mask_exactly() {
        let exact_policy = default_resources()
            .with_limit(AsciiResourceLimitId::MaxGridCells, 42)
            .expect("the exact topology grid limit should be valid");
        let mut exact_resources = ResourceContext::new(exact_policy);
        let mut exact_checkpoints =
            XyChartCheckpointCursor::new(AsciiExecution::for_test(&exact_policy));
        LineTopology::new(7, 3, &mut exact_resources, &mut exact_checkpoints)
            .expect("the exact source-plus-mask grid should fit");

        let below_policy = default_resources()
            .with_limit(AsciiResourceLimitId::MaxGridCells, 41)
            .expect("the N-1 topology grid limit should be valid");
        let mut below_resources = ResourceContext::new(below_policy);
        let mut below_checkpoints =
            XyChartCheckpointCursor::new(AsciiExecution::for_test(&below_policy));
        let error = LineTopology::new(7, 3, &mut below_resources, &mut below_checkpoints)
            .expect_err("N-1 must reject before the topology mask is allocated");

        let AsciiError::ResourceLimitExceeded(details) = error else {
            panic!("expected a resource-limit error, got {error:?}");
        };
        assert_eq!(details.limit, AsciiResourceLimitId::MaxGridCells);
        assert_eq!(details.actual, 42);
        assert_eq!(details.max, 41);
    }

    #[test]
    fn topology_connect_observes_cancellation_inside_a_long_segment() {
        let policy = default_resources();
        let mut resources = ResourceContext::new(policy);
        let mut setup = XyChartCheckpointCursor::new(AsciiExecution::for_test(&policy));
        let mut topology = LineTopology::new(66, 1, &mut resources, &mut setup)
            .expect("the topology fixture should allocate");
        let control = OperationControl::new();
        control.cancel_after_checkpoints(1);
        let mut checkpoints = XyChartCheckpointCursor::new(AsciiExecution::new(&control, &policy));

        let error = topology
            .connect((0, 0), (0, 65), 0, &mut resources, &mut checkpoints)
            .expect_err("the second cadence checkpoint must stop segment routing");

        assert!(matches!(
            error,
            AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Layout
                    && cancelled.reason == CancelReason::Requested
        ));
    }

    #[test]
    fn band_label_projection_observes_cancellation_inside_a_long_domain() {
        let policy = default_resources();
        let mut resources = ResourceContext::new(policy);
        let control = OperationControl::new();
        control.cancel_after_checkpoints(1);
        let mut checkpoints = XyChartCheckpointCursor::new(AsciiExecution::new(&control, &policy));
        let labels = vec!["A"; 65];
        let plot_area = XyChartPlotArea::from_options(&AsciiRenderOptions::ascii());

        let error = plot_area
            .band_labels(&labels, &mut resources, &mut checkpoints)
            .expect_err("the second cadence checkpoint must stop Band label projection");

        assert!(matches!(
            error,
            AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Emit
                    && cancelled.reason == CancelReason::Requested
        ));
    }

    #[test]
    fn cjk_profile_uses_single_cell_ascii_plot_structure() {
        let options =
            AsciiRenderOptions::unicode().with_terminal_width_profile(TerminalWidthProfile::Cjk);
        let chars = ChartChars::from_options(&options);
        let plot_area = XyChartPlotArea::from_options(&options);
        let policy = default_resources();
        let mut resources = ResourceContext::new(policy);
        let mut checkpoints = XyChartCheckpointCursor::new(AsciiExecution::for_test(&policy));
        let model = XyChartDiagramModel {
            orientation: "horizontal".into(),
            title: None,
            acc_title: None,
            acc_descr: None,
            x_axis: XyChartAxisModel::Band {
                title: String::new(),
                categories: vec!["A".into()],
            },
            y_axis: XyChartAxisModel::Linear {
                title: String::new(),
                min: Some(0.0),
                max: Some(10.0),
            },
            plots: vec![XyChartPlotModel {
                plot_type: XyChartPlotType::Bar,
                title: None,
                values: vec![5.0],
                data: Vec::new(),
                point_labels: Vec::new(),
            }],
        };
        let cardinality = TerminalChartCardinality::measure(&model, &mut resources).unwrap();
        let plan = TerminalChartPlan::build(&model, cardinality, true, &mut resources).unwrap();
        let extent = plot_area.horizontal_plot_extent(1, &resources).unwrap();
        let geometry = PlotGeometry {
            area: plot_area,
            extent,
            horizontal: true,
        };
        let mut canvas = Canvas::with_width_profile(extent.width(), 1, TerminalWidthProfile::Cjk);
        paint_plot(
            &mut canvas,
            &plan,
            chars,
            geometry,
            false,
            &mut resources,
            &mut checkpoints,
        )
        .unwrap();

        let rendered = canvas.finish();
        assert_eq!(rendered, "#####     \n");
        assert_eq!(
            display_width_with_profile(rendered.lines().next().unwrap(), TerminalWidthProfile::Cjk),
            10
        );
    }

    #[test]
    fn value_range_normalizes_extreme_f64_spans_without_infinity_or_nan() {
        let range = ValueRange {
            min: -1e308,
            max: 1e308,
        };
        assert_eq!(range.normalized(-1e308), 0.0);
        assert!((range.normalized(0.0) - 0.5).abs() < 1e-12);
        assert_eq!(range.normalized(1e308), 1.0);
        assert!(range.step_for(4).is_finite());
        assert_eq!(range.interpolate(1, 2), 0.0);
    }

    #[test]
    fn build_axis_plan_ignores_non_finite_authored_bounds() {
        let mut resources = ResourceContext::new(default_resources());
        let axis = XyChartAxisModel::Linear {
            title: String::new(),
            min: Some(f64::NAN),
            max: Some(f64::INFINITY),
        };
        let plan = build_axis_plan(&axis, 3, &[], &mut resources)
            .expect("non-finite bounds should fall back cleanly");
        match plan {
            AxisPlan::Linear { range } => {
                assert!(range.min.is_finite() && range.max.is_finite());
                assert_eq!(range.min, 1.0);
                assert_eq!(range.max, 3.0);
            }
            AxisPlan::Band { .. } => panic!("expected linear axis plan"),
        }
    }

    #[test]
    fn format_tick_number_switches_to_scientific_notation_at_extreme_magnitudes() {
        let big = format_tick_number(1.5e12, 1e11);
        assert!(big.contains('e'), "expected scientific notation: {big}");
        assert_eq!(big, "1.5e12");

        let tiny = format_tick_number(2.5e-7, 1e-7);
        assert!(tiny.contains('e'), "expected scientific notation: {tiny}");
        assert_eq!(tiny, "2.5e-7");

        assert_eq!(format_tick_number(0.0, 1e-7), "0");
    }

    #[test]
    fn mixed_sign_bars_originate_from_explicit_zero_baseline() {
        let range = ValueRange {
            min: -100.0,
            max: 100.0,
        };
        assert_eq!(vertical_bar_levels(0.0, range, 10), None);
        assert_eq!(vertical_bar_levels(60.0, range, 10), Some((7, 8, 8)));
        assert_eq!(vertical_bar_levels(-60.0, range, 10), Some((3, 5, 3)));

        let options = AsciiRenderOptions::ascii().with_xychart_horizontal_plot_width(10);
        let area = XyChartPlotArea::from_options(&options);
        assert_eq!(horizontal_bar_span(0.0, range, area), 5..5);
        assert_eq!(horizontal_bar_span(60.0, range, area), 6..8);
        assert_eq!(horizontal_bar_span(-60.0, range, area), 2..5);
    }

    #[test]
    fn band_category_hashmap_resolves_out_of_order_and_duplicate_categories() {
        let mut resources = ResourceContext::new(default_resources());
        let labels = ["A", "B", "A"].map(Cow::Borrowed);
        let mut lookup = HashMap::new();
        for (idx, cat) in labels.iter().enumerate() {
            lookup.entry(cat.as_ref()).or_insert(idx);
        }
        let axis = AxisPlan::Band {
            authored_category_count: labels.len(),
        };
        let (slot_b, _, clipped_b) = axis
            .resolve_sample_position(&labels, Some(&lookup), "B", 0, 3, &mut resources)
            .unwrap();
        assert_eq!((slot_b, clipped_b), (1, false));
        // Duplicate category "A" resolves to first occurrence (index 0).
        let (slot_a, _, clipped_a) = axis
            .resolve_sample_position(&labels, Some(&lookup), "A", 1, 3, &mut resources)
            .unwrap();
        assert_eq!((slot_a, clipped_a), (0, false));
        // Unknown category falls back to index and marks clipped.
        let (slot_u, _, clipped_u) = axis
            .resolve_sample_position(&labels, Some(&lookup), "Z", 2, 3, &mut resources)
            .unwrap();
        assert_eq!((slot_u, clipped_u), (2, true));
    }
}

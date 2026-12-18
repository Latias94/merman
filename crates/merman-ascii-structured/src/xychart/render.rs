mod label {
    include!("../pie/label.rs");
}
mod disclosure;
mod empty;

use super::XyChartView;
use super::plot::{
    ChartChars, HorizontalAxisLabelPlan, PlotGeometry, TerminalChartCardinality, TerminalChartPlan,
    ValueRange, XyChartCheckpointCursor, XyChartPlotArea, apply_vertical_bar_data_labels,
    checked_grid_sub, format_data_number, format_tick_number, horizontal_bar_span, paint_plot,
};
use crate::canvas::{Canvas, finish_styled_lines_with_resources_with_execution};
use crate::color::{AsciiColorMode, AsciiColorRole};
use crate::error::AsciiError;
use crate::operation::AsciiExecution;
use crate::options::{TerminalWidthProfile, XyChartLayoutPolicy};
#[cfg(test)]
use crate::resource::AsciiResourcePolicy;
use crate::resource::{AsciiResourceLimitId, AsciiResourceLimitPhase, ResourceContext};
use crate::safe_text::{
    LabelBreakPolicy, charge_text_layout, try_plan_normalized_label_lines_with_policy,
};
use crate::text::{StyledLine, display_width_with_profile, truncate_display_width_with_profile};
use crate::{AsciiRenderOptions, Result};
use disclosure::{
    TitleOwner, disclosure_row_count, push_title_display_line, push_value_disclosure_lines,
};
use merman_model::OperationPhase;
#[cfg(test)]
use merman_model::families::xy_chart::XyChartDiagramRenderModel;
use merman_model::families::xy_chart::{
    XyChartAxisDisplayPolicy, XyChartAxisModel, XyChartPlotType,
};
type ChartLine = StyledLine;
const SHARED_SAMPLE_LEGEND: &str = "  X shared samples";

struct ChartDocument<'a> {
    lines: Vec<ChartLine>,
    width: usize,
    height: usize,
    plot_cells: usize,
    padded_cells: usize,
    options: &'a AsciiRenderOptions,
    layout: &'a ResourceContext,
    emit: ResourceContext,
    storage: ResourceContext,
}

impl<'a> ChartDocument<'a> {
    fn new(
        height: usize,
        plot_cells: usize,
        options: &'a AsciiRenderOptions,
        layout: &'a ResourceContext,
        execution: AsciiExecution<'_>,
    ) -> Self {
        let emit = execution.resource_context(layout, OperationPhase::Emit);
        Self {
            lines: Vec::new(),
            width: 0,
            height,
            plot_cells,
            padded_cells: 0,
            options,
            layout,
            storage: emit.scoped_for_grid_row(),
            emit,
        }
    }

    fn check_width(&self, width: usize) -> Result<()> {
        // Keep the public grid budget for the padded document and its source plot.
        let extent = self.layout.grid_extent(width, self.height)?;
        let concurrent = self
            .layout
            .checked_grid_add(self.plot_cells, extent.cells())?;
        self.layout.grid_extent(concurrent, 1)?;
        Ok(())
    }

    fn line(&self) -> ChartLine {
        ChartLine::with_resources(self.options.terminal_width_profile, &self.storage.scoped())
    }

    fn write_text(&self, line: &mut ChartLine, text: &str, role: AsciiColorRole) -> Result<()> {
        line.try_push_role_text_with_admission(text, role, |len, width| {
            let end = self.layout.checked_grid_add(len, width)?;
            if end > self.width {
                self.check_width(end)?;
            }
            Ok(())
        })
    }

    fn push(&mut self, mut line: ChartLine) -> Result<()> {
        let width = self.width.max(line.len());
        self.check_width(width)?;
        self.padded_cells = self
            .layout
            .checked_grid_add(self.padded_cells, line.len())?;
        let preserve_color = self.options.color_mode != AsciiColorMode::Plain;
        line.try_trim_for_encoding(preserve_color, || self.emit.charge_layout_work(1))?;
        self.emit.charge_document_cells(line.len())?;
        self.lines
            .try_reserve(1)
            .map_err(|_| allocation_failed(AsciiResourceLimitPhase::LayoutWork))?;
        self.lines.push(line);
        self.width = width;
        Ok(())
    }

    fn append_plot_row(
        &self,
        line: &mut ChartLine,
        canvas: &Canvas,
        row: usize,
        checkpoints: &mut XyChartCheckpointCursor<'_>,
    ) -> Result<()> {
        let (cells, arena) = canvas
            .surface_row(row)
            .ok_or_else(|| self.layout.grid_overflow())?;
        line.try_push_surface_cells_with_checkpoint(cells, arena, &self.storage, || {
            checkpoints.tick(OperationPhase::Emit)
        })
    }

    fn finish(mut self, tick_cells: usize, execution: AsciiExecution<'_>) -> Result<String> {
        // Horizontal tick labels originally occupied a scratch row as well as their final
        // row. Keep its document limit when that peak exceeds the padded document rectangle.
        let padded_rectangle = self.layout.checked_grid_mul(self.width, self.height)?;
        let tick_peak = self
            .padded_cells
            .checked_add(tick_cells)
            .ok_or_else(|| self.emit.overflow(AsciiResourceLimitId::MaxDocumentCells))?;
        if tick_peak > padded_rectangle {
            self.emit
                .check(AsciiResourceLimitId::MaxDocumentCells, tick_peak)?;
        }
        debug_assert_eq!(self.lines.len(), self.height);
        execution.admit_primary_extent(
            self.width,
            self.height,
            self.options.terminal_width_profile,
        )?;
        finish_styled_lines_with_resources_with_execution(
            &self.lines,
            self.options,
            false,
            &mut self.emit,
            execution,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChartOrientation {
    Vertical,
    Horizontal,
}

impl ChartOrientation {
    const fn is_horizontal(self) -> bool {
        matches!(self, Self::Horizontal)
    }
}

pub(crate) fn render_xychart_diagram_with_resolved_policy(
    model: &XyChartView<'_>,
    options: &AsciiRenderOptions,
    layout: XyChartLayoutPolicy,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    if options.charset == crate::AsciiCharset::Ascii {
        let resources = execution.new_resource_context(OperationPhase::Layout);
        if let Some(ascii) = ascii_model(model, options, &resources)? {
            return render_xychart_diagram_controlled(
                &XyChartView::new(&ascii, model.display),
                options,
                layout,
                execution,
            );
        }
    }
    render_xychart_diagram_controlled(model, options, layout, execution)
}

pub(super) fn ascii_model(
    model: &XyChartView<'_>,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
) -> Result<Option<merman_model::families::xy_chart::XyChartDiagramModel>> {
    let mut converted = std::collections::HashMap::new();
    let mut scan = |text: &str| -> Result<()> {
        resources.charge_layout_work(text.len() + 1)?;
        if !text.is_ascii() {
            let safe = label::label(text, options, resources)?;
            converted.insert(text.to_string(), safe.as_str().to_string());
        }
        Ok(())
    };
    scan(model.title.as_deref().unwrap_or_default())?;
    for axis in [&model.x_axis, &model.y_axis] {
        scan(axis_title(axis))?;
        if let XyChartAxisModel::Band { categories, .. } = axis {
            for name in categories {
                scan(name)?;
            }
        }
    }
    for series in &model.plots {
        scan(series.title.as_deref().unwrap_or_default())?;
        for (name, _) in &series.data {
            scan(name)?;
        }
        for name in &series.point_labels {
            scan(name)?;
        }
    }
    if converted.is_empty() {
        return Ok(None);
    }
    resources.charge_layout_work(model.acc_title.as_deref().map_or(0, str::len))?;
    resources.charge_layout_work(model.acc_descr.as_deref().map_or(0, str::len))?;
    for plot in &model.plots {
        resources.charge_layout_work(plot.values.len())?;
    }
    let mut ascii = model.semantic.clone();
    let replace = |name: &mut String| {
        if let Some(value) = converted.get(name) {
            name.clone_from(value);
        }
    };
    if let Some(title) = &mut ascii.title {
        replace(title);
    }
    for axis in [&mut ascii.x_axis, &mut ascii.y_axis] {
        match axis {
            XyChartAxisModel::Linear { title, .. } => replace(title),
            XyChartAxisModel::Band { title, categories } => {
                replace(title);
                for name in categories {
                    replace(name);
                }
            }
        }
    }
    for series in &mut ascii.plots {
        if let Some(title) = &mut series.title {
            replace(title);
        }
        for (name, _) in &mut series.data {
            replace(name);
        }
        for name in &mut series.point_labels {
            replace(name);
        }
    }
    Ok(Some(ascii))
}
#[cfg(test)]
pub(crate) fn render_xychart_diagram_with_resources(
    model: &XyChartDiagramRenderModel,
    options: &AsciiRenderOptions,
    resources: AsciiResourcePolicy,
) -> Result<String> {
    render_xychart_diagram_controlled(
        &XyChartView::new(&model.semantic, model.display),
        options,
        options.xychart_layout(),
        AsciiExecution::for_test(&resources),
    )
}

#[cfg(test)]
fn render_xychart_diagram_with_resources_and_work(
    model: &XyChartDiagramRenderModel,
    options: &AsciiRenderOptions,
    policy: AsciiResourcePolicy,
) -> (Result<String>, usize) {
    let base_resources = ResourceContext::new(policy);
    let meter = base_resources.clone();
    let result = render_xychart_diagram_controlled_with_base(
        &XyChartView::new(&model.semantic, model.display),
        options,
        options.xychart_layout(),
        AsciiExecution::for_test(&policy),
        &base_resources,
    );
    (result, meter.layout_work_used())
}

fn render_xychart_diagram_controlled(
    model: &XyChartView<'_>,
    options: &AsciiRenderOptions,
    layout: XyChartLayoutPolicy,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    // Start from the execution-owned context so a top-level report shares the render-wide
    // layout/document ledger with any later fallback attempt. Standalone family tests still get
    // an isolated context through `AsciiExecution::new_resource_context`.
    let base_resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    render_xychart_diagram_controlled_with_base(model, options, layout, execution, &base_resources)
}

fn render_xychart_diagram_controlled_with_base(
    model: &XyChartView<'_>,
    options: &AsciiRenderOptions,
    layout: XyChartLayoutPolicy,
    execution: AsciiExecution<'_>,
    base_resources: &ResourceContext,
) -> Result<String> {
    options.validate()?;
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    let orientation = validate_xychart_model(model)?;
    let mut resources =
        execution.resource_context(base_resources, merman_model::OperationPhase::Layout);
    if model.plots.is_empty() {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
        let emit_resources =
            execution.resource_context(&resources, merman_model::OperationPhase::Emit);
        let rendered = empty::render(model, orientation, options, emit_resources, execution)?;
        checkpoint_emitted_lines(&rendered, execution)?;
        return Ok(rendered);
    }
    let cardinality = TerminalChartCardinality::measure(model, &mut resources)?;
    if cardinality.is_empty() {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
        let emit_resources =
            execution.resource_context(&resources, merman_model::OperationPhase::Emit);
        let rendered = empty::render(model, orientation, options, emit_resources, execution)?;
        checkpoint_emitted_lines(&rendered, execution)?;
        return Ok(rendered);
    }

    let chars = ChartChars::from_options(options);
    let plot_area = XyChartPlotArea::from_policy(layout);
    let horizontal = orientation.is_horizontal();
    let plot_extent = if horizontal {
        plot_area
            .horizontal_plot_extent(cardinality.horizontal_row_count(&resources)?, &resources)?
    } else {
        plot_area.vertical_plot_extent(cardinality.slot_count(), &resources)?
    };

    // Reject the primary plot extent before the plan retains any authored text. In particular,
    // direct typed models may contain very large series titles or x coordinates that are not
    // needed to decide whether the plot itself fits the configured grid.
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    let plan = TerminalChartPlan::build(model, cardinality, horizontal, &mut resources)?;
    let mut plot_area = plot_area;
    let plot_extent = if !horizontal && plan.y_range.crosses_zero() {
        plot_area.vertical_height = resources.checked_grid_add(plot_area.vertical_height, 1)?;
        plot_area.vertical_plot_extent(cardinality.slot_count(), &resources)?
    } else {
        plot_extent
    };
    let geometry = PlotGeometry {
        area: plot_area,
        extent: plot_extent,
        horizontal,
    };
    let resources = resources.scoped();
    resources.transaction(|resources| {
        render_chart(model, &plan, geometry, chars, options, resources, execution)
    })
}

pub(super) fn validate_xychart_model(model: &XyChartView<'_>) -> Result<ChartOrientation> {
    let orientation =
        if model.orientation.is_empty() || model.orientation.eq_ignore_ascii_case("vertical") {
            ChartOrientation::Vertical
        } else if model.orientation.eq_ignore_ascii_case("horizontal") {
            ChartOrientation::Horizontal
        } else {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type: "xychart",
                feature: "chart orientation",
            });
        };

    if matches!(model.y_axis, XyChartAxisModel::Band { .. }) {
        return Err(AsciiError::UnsupportedFeature {
            diagram_type: "xychart",
            feature: "band y-axis",
        });
    }
    Ok(orientation)
}

fn render_chart(
    model: &XyChartView<'_>,
    plan: &TerminalChartPlan<'_>,
    geometry: PlotGeometry,
    chars: ChartChars,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let PlotGeometry {
        area,
        extent,
        horizontal,
    } = geometry;
    let (side, bottom) = if horizontal {
        (model.display.x_axis, model.display.y_axis)
    } else {
        (model.display.y_axis, model.display.x_axis)
    };
    let mut layout = resources.clone();
    let mut disclosure = plan.disclosure_plan(
        area,
        horizontal,
        model.display.x_axis.show_label,
        model.display.y_axis.show_label,
        &mut layout,
    )?;
    let compact_labels = model.display.show_data_label && uses_compact_bar_data_labels(model);
    disclosure.band_domain &= model.display.x_axis.show_label
        && !horizontal
        && plan.category_labels.iter().any(|category| {
            display_width_with_profile(category, options.terminal_width_profile)
                > area.category_band_width
        });
    disclosure.values = (model.display.show_data_label && !compact_labels)
        || model
            .plots
            .iter()
            .any(|series| !series.point_labels.is_empty());
    let outside_labels = compact_labels && model.display.show_data_label_outside_bar;
    let outside_vertical = outside_labels && !horizontal;
    let axis_mark = vertical_axis_mark(side, chars);
    let baseline_mark = if bottom.show_axis_line || bottom.show_tick {
        Some(chars.origin)
    } else {
        axis_mark
    };
    let reserve_axis_slot = side.show_label || baseline_mark.is_some();
    let baseline = if horizontal {
        bottom.show_label
    } else {
        side.show_label
    } || baseline_mark.is_some();
    let x_title = model
        .display
        .x_axis
        .show_title
        .then(|| nonempty_axis_title(&model.x_axis))
        .flatten();
    let y_title = model
        .display
        .y_axis
        .show_title
        .then(|| nonempty_axis_title(&model.y_axis))
        .flatten();
    let title = model.title.as_deref().filter(|_| model.display.show_title);
    let legend = !plan.series.is_empty();
    let extra_rows = [
        title.is_some(),
        y_title.is_some(),
        legend,
        outside_vertical,
        baseline,
        bottom.show_label,
        x_title.is_some(),
    ]
    .into_iter()
    .filter(|visible| *visible)
    .count();
    let height = resources.checked_grid_add(extent.height(), extra_rows)?;
    let height = resources.checked_grid_add(
        height,
        disclosure_row_count(model, plan, chars, disclosure, resources)?,
    )?;
    let mut out = ChartDocument::new(height, extent.cells(), options, resources, execution);

    let y_ticks = (side.show_label && !horizontal)
        .then(|| vertical_tick_labels(plan.y_range, area, resources))
        .transpose()?;
    let min_label = y_ticks
        .as_ref()
        .filter(|_| !plan.y_range.crosses_zero())
        .map(|_| {
            format_tick_number(
                plan.y_range.min,
                plan.y_range.step_for(area.vertical_height),
            )
        });
    let gutter = if horizontal && side.show_label {
        horizontal_label_gutter(
            &plan.horizontal_axis_labels,
            &plan.category_labels,
            options.terminal_width_profile,
            resources,
        )?
    } else if let Some(ticks) = &y_ticks {
        ticks
            .iter()
            .map(String::len)
            .chain(min_label.iter().map(String::len))
            .max()
            .unwrap_or(0)
    } else {
        0
    };
    let prefix_width = plot_prefix_width(side.show_label, reserve_axis_slot, gutter, resources)?;
    let plot_row_width = resources.checked_grid_add(prefix_width, extent.width())?;
    out.check_width(plot_row_width)?;

    let mut checkpoints = XyChartCheckpointCursor::new(execution);
    let mut emit = out.emit.clone();
    execution.checkpoint(OperationPhase::Emit)?;
    if let Some(title) = title {
        push_title_display_line(&mut out, TitleOwner::Chart, title)?;
    }
    if let Some(title) = y_title {
        push_title_display_line(&mut out, TitleOwner::YAxis, title)?;
    }

    if outside_vertical {
        let labels = compact_bar_value_labels(plan, &emit)?;
        push_bands(
            &mut out,
            &labels,
            prefix_width,
            area,
            &mut emit,
            &mut checkpoints,
        )?;
    }

    // The topology buffer coexists with the plot while line series are composed.
    if plan.line_series_count > 0 {
        resources.grid_extent(extent.cells(), 2)?;
    }
    resources.charge_layout_work(extent.cells())?;
    let mut canvas = Canvas::try_with_controlled_resources(
        extent.width(),
        extent.height(),
        area.width_profile,
        resources,
    )?;
    let bar_values = paint_plot(
        &mut canvas,
        plan,
        chars,
        geometry,
        horizontal && compact_labels,
        &mut layout,
        &mut checkpoints,
    )?;
    if compact_labels && !horizontal && !outside_labels {
        apply_vertical_bar_data_labels(&mut canvas, plan, geometry, &mut layout, &mut checkpoints)?;
    }

    let categories = if horizontal && side.show_label {
        plan.materialize_horizontal_axis_labels(&emit)?
    } else {
        Vec::new()
    };
    let rows_per_slot = plan.horizontal_rows_per_slot();
    for row in 0..extent.height() {
        checkpoints.tick(OperationPhase::Emit)?;
        let label = if let Some(ticks) = &y_ticks {
            ticks[row].as_str()
        } else if horizontal && row.is_multiple_of(rows_per_slot) {
            categories
                .get(row / rows_per_slot)
                .map_or("", |label| label.as_ref())
        } else {
            ""
        };
        let mut line = out.line();
        push_axis_prefix(
            &mut line,
            label,
            gutter,
            side.show_label,
            axis_mark,
            reserve_axis_slot,
            &mut emit,
        )?;
        out.append_plot_row(&mut line, &canvas, row, &mut checkpoints)?;
        if let Some(value) = bar_values
            .as_ref()
            .and_then(|values| values.value(row / rows_per_slot))
        {
            let label = format_data_number(value);
            if outside_labels
                || !write_horizontal_inside_data_label(
                    &mut line,
                    prefix_width,
                    &label,
                    value,
                    plan.y_range,
                    area,
                    &mut emit,
                )?
            {
                emit.charge_layout_work(1)?;
                line.try_push_plain_char(' ')?;
                out.write_text(&mut line, &label, AsciiColorRole::Text)?;
            }
        }
        out.push(line)?;
    }
    drop(canvas);

    if baseline {
        let mut line = out.line();
        push_axis_prefix(
            &mut line,
            min_label.as_deref().unwrap_or_default(),
            gutter,
            side.show_label,
            baseline_mark,
            reserve_axis_slot,
            &mut emit,
        )?;
        if bottom.show_axis_line {
            emit.charge_layout_work(extent.width())?;
            line.try_push_role_repeat(
                chars.horizontal_axis,
                extent.width(),
                AsciiColorRole::ChartAxis,
            )?;
        } else if bottom.show_tick {
            emit.charge_layout_work(extent.width())?;
            line.try_push_spaces(extent.width())?;
        }
        if bottom.show_tick {
            if horizontal {
                overlay_horizontal_value_ticks(
                    &mut line,
                    prefix_width,
                    area,
                    chars.horizontal_tick,
                    &mut emit,
                    &mut checkpoints,
                )?;
            } else {
                overlay_vertical_category_ticks(
                    &mut line,
                    prefix_width,
                    plan.category_labels.len(),
                    area,
                    chars.horizontal_tick,
                    &mut emit,
                    &mut checkpoints,
                )?;
            }
        }
        out.push(line)?;
    }
    if bottom.show_label {
        if horizontal {
            let mut line = out.line();
            emit.charge_layout_work(prefix_width)?;
            line.try_push_spaces(prefix_width)?;
            let step = plan.y_range.step_for(1);
            paint_horizontal_tick_labels(
                &mut line,
                &format_tick_number(plan.y_range.min, step),
                &format_tick_number(plan.y_range.max, step),
                prefix_width,
                extent.width(),
                &emit,
            )?;
            out.push(line)?;
        } else {
            push_bands(
                &mut out,
                &plan.category_labels,
                prefix_width,
                area,
                &mut emit,
                &mut checkpoints,
            )?;
        }
    }
    if let Some(title) = x_title {
        push_title_display_line(&mut out, TitleOwner::XAxis, title)?;
    }
    if legend {
        out.push(legend_line(plan, chars, &out, &emit)?)?;
    }
    push_value_disclosure_lines(&mut out, model, plan, chars, disclosure)?;
    let tick_cells = if horizontal && bottom.show_label {
        extent.width()
    } else {
        0
    };
    out.finish(tick_cells, execution)
}

fn legend_line(
    plan: &TerminalChartPlan<'_>,
    chars: ChartChars,
    out: &ChartDocument<'_>,
    resources: &ResourceContext,
) -> Result<ChartLine> {
    let mut line = out.line();
    let profile = line.width_profile();
    for series in &plan.series {
        resources.charge_layout_work(1)?;
        let separator = if series.series_index > 0 { 2 } else { 0 };
        let prefix_end = resources.checked_grid_add(line.len(), separator + 2)?;
        out.check_width(prefix_end)?;
        line.try_push_spaces(separator)?;
        line.try_push_role_char(
            chars.series_symbol(series),
            AsciiColorRole::ChartSeries(series.series_index),
        )?;
        line.try_push_plain_char(' ')?;

        if let Some(title) = series.title
            && let Some(title_plan) = try_plan_normalized_label_lines_with_policy(
                title,
                profile,
                true,
                None,
                LabelBreakPolicy::VisibleLine,
                resources,
            )?
        {
            out.check_width(
                resources.checked_grid_add(prefix_end, title_plan.metrics().max_width)?,
            )?;
            let (lines, _) = title_plan.materialize(title, &out.storage)?.into_parts();
            if let [label] = lines.as_slice() {
                out.write_text(&mut line, label, AsciiColorRole::Text)?;
                continue;
            }
        }
        let kind = match series.plot_type {
            XyChartPlotType::Bar => "bar",
            XyChartPlotType::Line => "line",
        };
        let label = format!("{kind} {}", series.kind_index + 1);
        out.write_text(&mut line, &label, AsciiColorRole::Text)?;
    }
    if plan.line_series_count > 1 {
        out.write_text(&mut line, SHARED_SAMPLE_LEGEND, AsciiColorRole::ChartAxis)?;
    }
    Ok(line)
}

fn plot_prefix_width(
    show_axis_labels: bool,
    reserve_axis_slot: bool,
    gutter: usize,
    resources: &ResourceContext,
) -> Result<usize> {
    if show_axis_labels {
        resources.checked_grid_add(gutter, 2)
    } else if reserve_axis_slot {
        Ok(1)
    } else {
        Ok(0)
    }
}

fn vertical_axis_mark(axis: XyChartAxisDisplayPolicy, chars: ChartChars) -> Option<char> {
    if axis.show_tick {
        Some(chars.vertical_tick)
    } else if axis.show_axis_line {
        Some(chars.vertical_axis)
    } else {
        None
    }
}

fn push_axis_prefix(
    line: &mut ChartLine,
    label: &str,
    gutter: usize,
    show_axis_labels: bool,
    axis_mark: Option<char>,
    reserve_axis_slot: bool,
    resources: &mut ResourceContext,
) -> Result<()> {
    if show_axis_labels {
        charge_text_layout(resources, label)?;
        let label_width = display_width_with_profile(label, line.width_profile());
        let padding = checked_grid_sub(resources, gutter, label_width)?;
        resources.charge_layout_work(gutter)?;
        line.try_push_spaces(padding)?;
        line.try_push_role_text(label, AsciiColorRole::Text)?;
        resources.charge_layout_work(1)?;
        line.try_push_plain_char(' ')?;
    }

    match axis_mark {
        Some(axis_mark) => {
            resources.charge_layout_work(1)?;
            line.try_push_role_char(axis_mark, AsciiColorRole::ChartAxis)?;
        }
        None if reserve_axis_slot => {
            resources.charge_layout_work(1)?;
            line.try_push_plain_char(' ')?;
        }
        None => {}
    }
    Ok(())
}

fn overlay_vertical_category_ticks(
    line: &mut ChartLine,
    plot_start: usize,
    category_count: usize,
    plot_area: XyChartPlotArea,
    tick: char,
    resources: &mut ResourceContext,
    checkpoints: &mut XyChartCheckpointCursor<'_>,
) -> Result<()> {
    for index in 0..category_count {
        checkpoints.tick(merman_model::OperationPhase::Emit)?;
        resources.charge_layout_work(1)?;
        let position = plot_area.vertical_band_center(index, resources)?;
        let target = resources.checked_grid_add(plot_start, position)?;
        line.try_set_role(target, tick, AsciiColorRole::ChartAxis)?;
    }
    Ok(())
}

fn overlay_horizontal_value_ticks(
    line: &mut ChartLine,
    plot_start: usize,
    plot_area: XyChartPlotArea,
    tick: char,
    resources: &mut ResourceContext,
    checkpoints: &mut XyChartCheckpointCursor<'_>,
) -> Result<()> {
    let last = plot_area
        .horizontal_width
        .checked_sub(1)
        .ok_or(AsciiError::InvalidOption {
            field: "xychart_horizontal_plot_width",
            message: "must be at least 2",
        })?;
    for position in [0, last] {
        checkpoints.tick(merman_model::OperationPhase::Emit)?;
        resources.charge_layout_work(1)?;
        let target = resources.checked_grid_add(plot_start, position)?;
        line.try_set_role(target, tick, AsciiColorRole::ChartAxis)?;
    }
    Ok(())
}

fn push_bands(
    out: &mut ChartDocument<'_>,
    labels: &[impl AsRef<str>],
    prefix_width: usize,
    area: XyChartPlotArea,
    resources: &mut ResourceContext,
    checkpoints: &mut XyChartCheckpointCursor<'_>,
) -> Result<()> {
    for label in labels {
        charge_text_layout(resources, label.as_ref())?;
    }
    let bands = area.band_labels(labels, resources, checkpoints)?;
    let mut line = out.line();
    resources.charge_layout_work(prefix_width)?;
    line.try_push_spaces(prefix_width)?;
    line.try_push_role_text_with_unstyled_trailing_spaces(&bands, AsciiColorRole::Text)?;
    out.push(line)
}

fn write_horizontal_inside_data_label(
    line: &mut ChartLine,
    plot_prefix_width: usize,
    label: &str,
    value: f64,
    y_range: ValueRange,
    plot_area: XyChartPlotArea,
    resources: &mut ResourceContext,
) -> Result<bool> {
    charge_text_layout(resources, label)?;
    let bar_span = horizontal_bar_span(value, y_range, plot_area);
    let bar_width = bar_span.len();
    let label_width = display_width_with_profile(label, plot_area.width_profile);
    if bar_width == 0 || label_width == 0 || label_width > bar_width {
        return Ok(false);
    }

    let bar_end = resources.checked_grid_add(plot_prefix_width, bar_span.end)?;
    let start = checked_grid_sub(resources, bar_end, label_width)?;
    resources.charge_layout_work(label_width)?;
    line.try_write_text_role(start, label, AsciiColorRole::Text)?;
    Ok(true)
}

fn uses_compact_bar_data_labels(model: &XyChartView<'_>) -> bool {
    model.plots.len() == 1 && model.plots[0].plot_type == XyChartPlotType::Bar
}

fn compact_bar_value_labels(
    plan: &TerminalChartPlan<'_>,
    resources: &ResourceContext,
) -> Result<Vec<String>> {
    let mut labels = Vec::new();
    resources.charge_layout_work(plan.slot_count)?;
    labels
        .try_reserve_exact(plan.slot_count)
        .map_err(|_| allocation_failed(AsciiResourceLimitPhase::LayoutWork))?;
    for _ in 0..plan.slot_count {
        resources.checkpoint()?;
        labels.push(String::new());
    }
    for datum in &plan.series[0].data {
        resources.charge_layout_work(1)?;
        if let Some(value) = datum.value
            && let Some(label) = labels.get_mut(plan.sample_slot(datum))
        {
            *label = format_data_number(value);
        }
    }
    Ok(labels)
}

pub(super) fn axis_title(axis: &XyChartAxisModel) -> &str {
    match axis {
        XyChartAxisModel::Linear { title, .. } | XyChartAxisModel::Band { title, .. } => title,
    }
}

fn nonempty_axis_title(axis: &XyChartAxisModel) -> Option<&str> {
    let title = axis_title(axis);
    (!title.is_empty()).then_some(title)
}

fn vertical_tick_labels(
    y_range: ValueRange,
    plot_area: XyChartPlotArea,
    resources: &ResourceContext,
) -> Result<Vec<String>> {
    let mut labels = Vec::new();
    labels
        .try_reserve_exact(plot_area.vertical_height)
        .map_err(|_| allocation_failed(AsciiResourceLimitPhase::LayoutWork))?;
    let step = y_range.step_for(plot_area.vertical_height);
    for level in (1..=plot_area.vertical_height).rev() {
        resources.charge_layout_work(1)?;
        let value = if y_range.crosses_zero() {
            let zero = y_range.zero_cell(plot_area.vertical_height);
            let cell = level - 1;
            if cell == zero {
                0.0
            } else if cell < zero {
                y_range.min * ((zero - cell) as f64 / zero as f64)
            } else {
                y_range.max * ((cell - zero) as f64 / (plot_area.vertical_height - 1 - zero) as f64)
            }
        } else {
            y_range.interpolate(level, plot_area.vertical_height)
        };
        labels.push(format_tick_number(value, step));
    }
    Ok(labels)
}

#[cfg(test)]
fn horizontal_tick_label_line_for_labels(
    min: &str,
    max: &str,
    width: usize,
    width_profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<ChartLine> {
    let mut line = ChartLine::with_resources(width_profile, resources);
    paint_horizontal_tick_labels(&mut line, min, max, 0, width, resources)?;
    Ok(line)
}

fn paint_horizontal_tick_labels(
    line: &mut ChartLine,
    min: &str,
    max: &str,
    start: usize,
    width: usize,
    resources: &ResourceContext,
) -> Result<()> {
    let profile = line.width_profile();
    resources.charge_layout_work(width)?;
    line.try_push_spaces(width)?;
    charge_text_layout(resources, min)?;
    let min = truncate_display_width_with_profile(min, width, profile)?;
    line.try_write_text_role(start, &min, AsciiColorRole::Text)?;
    charge_text_layout(resources, max)?;
    let max = truncate_display_width_with_profile(max, width, profile)?;
    let right_padding =
        checked_grid_sub(resources, width, display_width_with_profile(&max, profile))?;
    let max_start = resources.checked_grid_add(start, right_padding)?;
    line.try_write_text_role(max_start, &max, AsciiColorRole::Text)
}

fn checkpoint_emitted_lines(rendered: &str, execution: AsciiExecution<'_>) -> Result<()> {
    for _ in rendered.lines() {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
    }
    Ok(())
}

fn allocation_failed(phase: AsciiResourceLimitPhase) -> AsciiError {
    AsciiError::allocation_failed(phase.as_str())
}

fn horizontal_label_gutter(
    labels: &[HorizontalAxisLabelPlan<'_>],
    categories: &[std::borrow::Cow<'_, str>],
    width_profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<usize> {
    let mut gutter = 0;
    for label in labels {
        let mut width = 0;
        label.try_visit_fragments(categories, |fragment| {
            if let Some(plan) = try_plan_normalized_label_lines_with_policy(
                fragment,
                width_profile,
                false,
                None,
                LabelBreakPolicy::VisibleLine,
                resources,
            )? {
                width = resources.checked_grid_add(width, plan.metrics().max_width)?;
            }
            Ok(())
        })?;
        gutter = gutter.max(width);
    }
    Ok(gutter)
}

#[cfg(test)]
mod tests {
    use super::{
        ChartDocument, horizontal_tick_label_line_for_labels,
        render_xychart_diagram_with_resources, render_xychart_diagram_with_resources_and_work,
    };
    use crate::canvas::Canvas;
    use crate::operation::AsciiExecution;
    use crate::resource::ResourceContext;
    use crate::text::display_width_with_profile;
    use crate::xychart::plot::{
        HorizontalAxisLabelPlan, TerminalChartCardinality, TerminalChartPlan,
        XyChartCheckpointCursor,
    };
    use crate::{
        AsciiColorMode, AsciiColorRole, AsciiError, AsciiRenderOptions, AsciiResourceLimitId,
        AsciiResourcePolicy, Result, TerminalWidthProfile,
    };
    use merman_model::families::xy_chart::{
        XyChartAxisDisplayPolicy, XyChartAxisModel, XyChartDiagramModel, XyChartDiagramRenderModel,
        XyChartDisplayPolicy, XyChartPlotModel, XyChartPlotType,
    };
    use merman_model::resources::ResourceProfile;
    use merman_model::{CancelReason, OperationControl, OperationPhase};

    fn render_xychart_diagram(
        model: &XyChartDiagramRenderModel,
        options: &AsciiRenderOptions,
    ) -> Result<String> {
        render_xychart_diagram_with_resources(model, options, AsciiResourcePolicy::default())
    }

    #[test]
    fn hidden_axes_with_implicit_band_labels_fit_the_plain_output_budget() {
        let hidden_axis = XyChartAxisDisplayPolicy {
            show_label: false,
            show_title: false,
            show_tick: false,
            show_axis_line: false,
        };
        let model = XyChartDiagramRenderModel {
            semantic: XyChartDiagramModel {
                orientation: "vertical".into(),
                title: None,
                acc_title: None,
                acc_descr: None,
                x_axis: XyChartAxisModel::Band {
                    title: String::new(),
                    categories: Vec::new(),
                },
                y_axis: XyChartAxisModel::Linear {
                    title: String::new(),
                    min: Some(0.0),
                    max: Some(1.0),
                },
                plots: vec![XyChartPlotModel {
                    plot_type: XyChartPlotType::Bar,
                    title: None,
                    values: vec![0.0; 64],
                    data: Vec::new(),
                    point_labels: Vec::new(),
                }],
            },
            display: XyChartDisplayPolicy {
                show_data_label: false,
                x_axis: hidden_axis,
                y_axis: hidden_axis,
                ..Default::default()
            },
        };
        let options = AsciiRenderOptions::ascii()
            .with_color_mode(AsciiColorMode::Plain)
            .with_xychart_vertical_plot_height(2)
            .with_xychart_category_band_width(2);
        let unrestricted = render_xychart_diagram(&model, &options).unwrap();
        let capped = render_xychart_diagram_with_resources(
            &model,
            &options,
            resources_with_limit(AsciiResourceLimitId::MaxOutputBytes, 200),
        )
        .unwrap();
        assert_eq!(capped, unrestricted);
        assert_eq!(capped.len(), 10, "{capped:?}");
    }

    #[test]
    fn canonical_xychart_view_matches_full_visibility_and_empty_projection() {
        use crate::xychart::XyChartView;
        use merman_core::presentation::SourcePresentationConfig;
        use merman_core::{MermaidEngine, ParseOptions, SemanticParser};
        use merman_model::presentation::RenderSemanticModel;
        use merman_model::{MermaidConfig, SemanticDiagramModel};

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        for chart_config in [
            serde_json::json!({}),
            serde_json::json!({
                "showTitle": false, "showDataLabel": true, "showDataLabelOutsideBar": false,
                "xAxis": {"showLabel": false, "showTitle": false, "showTick": false, "showAxisLine": false},
                "yAxis": {"showLabel": false, "showTitle": false, "showTick": false, "showAxisLine": false}
            }),
            serde_json::json!({"showDataLabel": true, "showDataLabelOutsideBar": true}),
        ] {
            let config = serde_json::json!({"xyChart": chart_config});
            let parser =
                SemanticParser::new().with_site_config(MermaidConfig::from_value(config.clone()));
            let engine =
                MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(config));
            for source in [
                "xychart\ntitle Revenue\nx-axis Quarter [Q1, Q2]\ny-axis Sales 0 --> 10\nbar Actual [2, 4]\n",
                "xychart horizontal\ntitle Revenue\nx-axis Quarter [Q1, Q2]\ny-axis Sales 0 --> 10\nbar Actual [2, 4]\nline Forecast [4, 6]\n",
                "xychart\ntitle Empty\nx-axis Quarter [Q1, Q2]\ny-axis Sales 0 --> 10\n",
            ] {
                let canonical = parser
                    .parse_diagram_sync(source)
                    .expect("canonical XYChart parse");
                let SemanticDiagramModel::XyChart(model) = &canonical.model else {
                    panic!("expected canonical XYChart");
                };
                let display =
                    XyChartDisplayPolicy::from_config(&canonical.metadata.semantic_config);
                let full = engine
                    .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
                    .expect("full XYChart parse")
                    .expect("detected XYChart");
                let RenderSemanticModel::XyChart(full) = full.model() else {
                    panic!("expected full XYChart");
                };
                assert_eq!(display, full.display);
                let actual = super::render_xychart_diagram_with_resolved_policy(
                    &XyChartView::new(model, display),
                    &options,
                    options.xychart_layout(),
                    AsciiExecution::for_test(&policy),
                )
                .expect("canonical XYChart terminal output");
                let expected =
                    render_xychart_diagram(full, &options).expect("full XYChart terminal output");
                assert_eq!(actual, expected, "{source}");
            }
        }
    }

    fn resources_with_limit(limit: AsciiResourceLimitId, max: usize) -> AsciiResourcePolicy {
        AsciiResourcePolicy::default()
            .with_limit(limit, max)
            .expect("test resource limit should be valid")
    }

    fn authored_text_model() -> XyChartDiagramRenderModel {
        XyChartDiagramRenderModel {
            semantic: XyChartDiagramModel {
                orientation: "horizontal".to_string(),
                title: Some("<Ops 👩‍💻>\u{1b}[31m".to_string()),
                acc_title: None,
                acc_descr: None,
                x_axis: XyChartAxisModel::Band {
                    title: String::new(),
                    categories: vec!["A".to_string(), "·".to_string()],
                },
                y_axis: XyChartAxisModel::Linear {
                    title: String::new(),
                    min: Some(0.0),
                    max: Some(10.0),
                },
                plots: vec![XyChartPlotModel {
                    plot_type: XyChartPlotType::Bar,
                    title: None,
                    values: vec![5.0, 8.0],
                    data: Vec::new(),
                    point_labels: Vec::new(),
                }],
            },
            display: XyChartDisplayPolicy::default(),
        }
    }

    fn tick_label_line(
        min: &str,
        max: &str,
        width: usize,
        width_profile: TerminalWidthProfile,
    ) -> super::ChartLine {
        let resources = ResourceContext::new(AsciiResourcePolicy::default());
        horizontal_tick_label_line_for_labels(min, max, width, width_profile, &resources)
            .expect("tick labels should fit the default resource policy")
    }

    fn compact_vertical_model(title: Option<&str>) -> XyChartDiagramRenderModel {
        let hidden_axis = XyChartAxisDisplayPolicy {
            show_label: false,
            show_title: false,
            show_tick: false,
            show_axis_line: false,
        };
        XyChartDiagramRenderModel {
            semantic: XyChartDiagramModel {
                orientation: "vertical".to_string(),
                title: title.map(str::to_string),
                acc_title: None,
                acc_descr: None,
                x_axis: XyChartAxisModel::Band {
                    title: String::new(),
                    categories: vec!["A".to_string()],
                },
                y_axis: XyChartAxisModel::Linear {
                    title: String::new(),
                    min: Some(0.0),
                    max: Some(1.0),
                },
                plots: vec![XyChartPlotModel {
                    plot_type: XyChartPlotType::Bar,
                    title: None,
                    values: vec![1.0],
                    data: Vec::new(),
                    point_labels: Vec::new(),
                }],
            },
            display: XyChartDisplayPolicy {
                show_title: title.is_some(),
                show_data_label: false,
                show_data_label_outside_bar: false,
                x_axis: hidden_axis,
                y_axis: hidden_axis,
            },
        }
    }

    fn compact_options(color_mode: AsciiColorMode) -> AsciiRenderOptions {
        AsciiRenderOptions::ascii()
            .with_color_mode(color_mode)
            .with_xychart_vertical_plot_height(2)
            .with_xychart_category_band_width(1)
    }

    fn compact_horizontal_model() -> XyChartDiagramRenderModel {
        let mut model = compact_vertical_model(None);
        model.orientation = "horizontal".to_string();
        model.x_axis = XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string(), "B".to_string()],
        };
        model.plots[0].values = vec![1.0, 0.5];
        model
    }

    fn disclosure_budget_model() -> XyChartDiagramRenderModel {
        let mut model = compact_vertical_model(None);
        model.plots[0] = XyChartPlotModel {
            plot_type: XyChartPlotType::Line,
            title: Some("a disclosure title that dominates the compact plot width".to_string()),
            values: vec![1.0],
            data: vec![(
                "an authored x coordinate with delimiters = [, ] and a long suffix".to_string(),
                Some(1.0),
            )],
            point_labels: vec!["a quoted point label with \\ and \" delimiters".to_string()],
        };
        model
    }

    fn authored_linear_model(title: Option<String>, x: String) -> XyChartDiagramRenderModel {
        let hidden_axis = XyChartAxisDisplayPolicy {
            show_label: false,
            show_title: false,
            show_tick: false,
            show_axis_line: false,
        };
        XyChartDiagramRenderModel {
            semantic: XyChartDiagramModel {
                orientation: "vertical".to_string(),
                title: None,
                acc_title: None,
                acc_descr: None,
                x_axis: XyChartAxisModel::Linear {
                    title: String::new(),
                    min: Some(0.0),
                    max: Some(1.0),
                },
                y_axis: XyChartAxisModel::Linear {
                    title: String::new(),
                    min: Some(0.0),
                    max: Some(1.0),
                },
                plots: vec![XyChartPlotModel {
                    plot_type: XyChartPlotType::Line,
                    title,
                    values: Vec::new(),
                    data: vec![(x, Some(1.0))],
                    point_labels: Vec::new(),
                }],
            },
            display: XyChartDisplayPolicy {
                show_title: false,
                show_data_label: false,
                show_data_label_outside_bar: false,
                x_axis: hidden_axis,
                y_axis: hidden_axis,
            },
        }
    }

    fn horizontal_same_slot_model(left_x: String, right_x: String) -> XyChartDiagramRenderModel {
        XyChartDiagramRenderModel {
            semantic: XyChartDiagramModel {
                orientation: "horizontal".to_string(),
                title: None,
                acc_title: None,
                acc_descr: None,
                x_axis: XyChartAxisModel::Linear {
                    title: String::new(),
                    min: Some(0.0),
                    max: Some(1.0),
                },
                y_axis: XyChartAxisModel::Linear {
                    title: String::new(),
                    min: Some(0.0),
                    max: Some(1.0),
                },
                plots: vec![
                    XyChartPlotModel {
                        plot_type: XyChartPlotType::Line,
                        title: None,
                        values: Vec::new(),
                        data: vec![(left_x, Some(0.25))],
                        point_labels: Vec::new(),
                    },
                    XyChartPlotModel {
                        plot_type: XyChartPlotType::Line,
                        title: None,
                        values: Vec::new(),
                        data: vec![(right_x, Some(0.75))],
                        point_labels: Vec::new(),
                    },
                ],
            },
            display: XyChartDisplayPolicy::default(),
        }
    }

    fn horizontal_values_only_model() -> XyChartDiagramRenderModel {
        let mut model = horizontal_same_slot_model(String::new(), String::new());
        model.plots[0].data.clear();
        model.plots[0].values = vec![0.1, 0.2, 0.3, 0.4];
        model.plots[1].data.clear();
        model.plots[1].values = vec![0.2, 0.3, 0.4];
        model
    }

    fn assert_resource_error(
        error: AsciiError,
        limit: AsciiResourceLimitId,
        actual: usize,
        max: usize,
    ) {
        let AsciiError::ResourceLimitExceeded(details) = error else {
            panic!("expected a resource-limit error, got {error:?}");
        };
        assert_eq!(details.limit, limit);
        assert_eq!(details.actual, actual);
        assert_eq!(details.max, max);
    }

    #[test]
    fn horizontal_tick_label_line_uses_display_cells_for_wide_labels() {
        let line = tick_label_line("中", "界", 5, TerminalWidthProfile::Unicode);

        assert_eq!(line.len(), 5);
        assert_eq!(line.text(), "中 界");
        assert_eq!(line.get(0), Some('中'));
        assert_eq!(line.get(1), None);
        assert_eq!(line.get(2), Some(' '));
        assert_eq!(line.get(3), Some('界'));
        assert_eq!(line.get(4), None);
    }

    #[test]
    fn horizontal_tick_label_line_truncates_at_display_cell_boundaries() {
        let line = tick_label_line("中国A", "", 3, TerminalWidthProfile::Unicode);

        assert_eq!(line.len(), 3);
        assert_eq!(line.text(), "中 ");
        assert_eq!(line.get(0), Some('中'));
        assert_eq!(line.get(1), None);
        assert_eq!(line.get(2), Some(' '));
    }

    #[test]
    fn horizontal_tick_label_line_obeys_cjk_ambiguous_width() {
        let unicode = tick_label_line("·", "", 2, TerminalWidthProfile::Unicode);
        let cjk = tick_label_line("·", "", 2, TerminalWidthProfile::Cjk);

        assert_eq!(unicode.text(), "· ");
        assert_eq!(unicode.get(1), Some(' '));
        assert_eq!(cjk.text(), "·");
        assert_eq!(cjk.get(1), None);
    }

    #[test]
    fn xychart_authored_text_is_grapheme_safe_across_output_modes() {
        for color_mode in [
            AsciiColorMode::Plain,
            AsciiColorMode::Ansi16,
            AsciiColorMode::Html,
        ] {
            let options = AsciiRenderOptions::ascii().with_color_mode(color_mode);
            let rendered = render_xychart_diagram(&authored_text_model(), &options)
                .expect("authored XYChart text should render");

            assert!(rendered.contains("👩‍💻"));
            assert!(rendered.contains("\\u{1B}"));
            if color_mode != AsciiColorMode::Ansi16 {
                assert!(!rendered.contains('\u{1b}'));
            }
            if color_mode == AsciiColorMode::Html {
                assert!(rendered.contains("&lt;Ops 👩‍💻&gt;"));
                assert!(!rendered.contains("<Ops"));
            }
        }
    }

    #[test]
    fn xychart_horizontal_gutter_obeys_cjk_ambiguous_width() {
        let unicode = render_xychart_diagram(
            &authored_text_model(),
            &AsciiRenderOptions::ascii().with_terminal_width_profile(TerminalWidthProfile::Unicode),
        )
        .expect("Unicode-width XYChart should render");
        let cjk = render_xychart_diagram(
            &authored_text_model(),
            &AsciiRenderOptions::ascii().with_terminal_width_profile(TerminalWidthProfile::Cjk),
        )
        .expect("CJK-width XYChart should render");

        let unicode_a = unicode
            .lines()
            .find(|line| line.contains("A +"))
            .expect("Unicode-width category row should render");
        let cjk_a = cjk
            .lines()
            .find(|line| line.contains("A +"))
            .expect("CJK-width category row should render");

        assert!(unicode_a.starts_with("A +"));
        assert!(cjk_a.starts_with(" A +"));
    }

    #[test]
    fn xychart_cjk_profile_falls_back_to_single_cell_ascii_structure() {
        let rendered = render_xychart_diagram(
            &authored_text_model(),
            &AsciiRenderOptions::unicode().with_terminal_width_profile(TerminalWidthProfile::Cjk),
        )
        .expect("CJK-width XYChart should render");

        assert!(rendered.lines().any(|line| line.starts_with(" A +#####")));
        assert!(
            !rendered
                .chars()
                .any(|ch| matches!(ch, '┤' | '█' | '┼' | '┬' | '─'))
        );
    }

    #[test]
    fn xychart_titles_escape_unsafe_control_characters() {
        let mut model = authored_text_model();
        model.title = Some("\ttitle\r".to_string());
        model.x_axis = XyChartAxisModel::Band {
            title: "\tx-axis\r".to_string(),
            categories: vec!["A".to_string(), "B".to_string()],
        };
        model.y_axis = XyChartAxisModel::Linear {
            title: "\ty-axis\r".to_string(),
            min: Some(0.0),
            max: Some(10.0),
        };

        let rendered = render_xychart_diagram(&model, &AsciiRenderOptions::ascii())
            .expect("XYChart titles should render");

        for text in ["title", "x-axis", "y-axis"] {
            assert!(rendered.contains(&format!(r"\u{{9}}{text}\u{{D}}")));
        }
    }

    #[test]
    fn xychart_complete_grid_budget_covers_title_and_plot_in_every_mode() {
        let model = compact_vertical_model(Some("12345678"));
        for color_mode in [
            AsciiColorMode::Plain,
            AsciiColorMode::Ansi16,
            AsciiColorMode::Ansi256,
            AsciiColorMode::TrueColor,
            AsciiColorMode::Html,
        ] {
            let options = compact_options(color_mode);
            let accepted = resources_with_limit(AsciiResourceLimitId::MaxGridCells, 34);
            render_xychart_diagram_with_resources(&model, &options, accepted)
                .expect("the exact complete XYChart grid limit should succeed");

            let rejected = resources_with_limit(AsciiResourceLimitId::MaxGridCells, 33);
            let error = render_xychart_diagram_with_resources(&model, &options, rejected)
                .expect_err("the complete document plus retained plot must exceed 33 cells");
            assert_resource_error(error, AsciiResourceLimitId::MaxGridCells, 34, 33);
        }
    }

    #[test]
    fn xychart_primary_grid_rejects_before_authored_text_planning() {
        let authored = "x".repeat(4_096);
        let model = authored_linear_model(Some(authored.clone()), authored);
        let policy = AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxGridCells, 1)
            .expect("the grid limit should be valid")
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 1)
            .expect("the work limit should be valid");

        let error = render_xychart_diagram_with_resources(
            &model,
            &compact_options(AsciiColorMode::Plain),
            policy,
        )
        .expect_err("the primary plot must fail before authored text planning");

        assert_resource_error(error, AsciiResourceLimitId::MaxGridCells, 2, 1);
    }

    #[test]
    fn xychart_authored_bytes_are_admitted_before_output_materialization() {
        let cases = [
            authored_linear_model(None, "9".repeat(64)),
            authored_linear_model(Some("T".repeat(64)), "0".to_string()),
        ];

        for model in cases {
            let policy = AsciiResourcePolicy::default()
                .with_limit(AsciiResourceLimitId::MaxOutputBytes, 1)
                .expect("the output limit should be valid")
                .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 32)
                .expect("the work limit should be valid");
            let error = render_xychart_diagram_with_resources(
                &model,
                &compact_options(AsciiColorMode::Plain),
                policy,
            )
            .expect_err("authored bytes must exhaust work before output materialization");
            let AsciiError::ResourceLimitExceeded(details) = error else {
                panic!("expected a resource-limit error, got {error:?}");
            };
            assert_eq!(details.limit, AsciiResourceLimitId::MaxLayoutWorkUnits);
            assert!(details.actual > details.max);
        }
    }

    #[test]
    fn xychart_complete_grid_rejects_joined_axis_label_before_materialization() {
        let common_prefix = "x".repeat(256);
        let left_x = format!("{common_prefix}a");
        let right_x = format!("{common_prefix}b");
        let model = horizontal_same_slot_model(left_x, right_x);
        let options = AsciiRenderOptions::ascii().with_xychart_horizontal_plot_width(2);
        let unbounded = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);

        let mut planning_resources = ResourceContext::new(unbounded);
        let cardinality = TerminalChartCardinality::measure(&model, &mut planning_resources)
            .expect("the horizontal cardinality should fit");
        let primary_rows = cardinality
            .horizontal_row_count(&planning_resources)
            .expect("the primary row count should fit");
        let primary_cells = options
            .xychart_horizontal_plot_width
            .checked_mul(primary_rows)
            .expect("the primary plot extent should fit usize");
        let plan = TerminalChartPlan::build(&model, cardinality, true, &mut planning_resources)
            .expect("the borrowed horizontal label plan should fit");
        assert!(matches!(
            plan.horizontal_axis_labels.first(),
            Some(HorizontalAxisLabelPlan::JoinedFragments { .. })
        ));

        let rendered = render_xychart_diagram_with_resources(&model, &options, unbounded)
            .expect("the unbounded joined-label chart should render");
        let height = rendered.lines().count();
        let materialized_width = rendered
            .lines()
            .map(|line| display_width_with_profile(line, options.terminal_width_profile))
            .max()
            .unwrap_or(0);
        let exact_cells = materialized_width
            .checked_mul(height)
            .and_then(|cells| cells.checked_add(primary_cells))
            .expect("the complete chart extent should fit usize");
        assert!(exact_cells > primary_cells);

        let exact_policy = unbounded
            .with_limit(AsciiResourceLimitId::MaxGridCells, exact_cells)
            .expect("the exact complete grid limit should be valid");
        let (exact, exact_work) =
            render_xychart_diagram_with_resources_and_work(&model, &options, exact_policy);
        exact.expect("the exact complete grid should materialize the joined label");

        let below_policy = unbounded
            .with_limit(AsciiResourceLimitId::MaxGridCells, exact_cells - 1)
            .expect("the N-1 complete grid limit should be valid");
        let (below, rejected_work) =
            render_xychart_diagram_with_resources_and_work(&model, &options, below_policy);
        let error = below.expect_err("N-1 must reject before joined-label materialization");
        assert_resource_error(
            error,
            AsciiResourceLimitId::MaxGridCells,
            exact_cells,
            exact_cells - 1,
        );
        assert!(rejected_work < exact_work);
    }

    #[test]
    fn xychart_values_only_multi_series_keep_synthetic_horizontal_coordinates() {
        let rendered = render_xychart_diagram(
            &horizontal_values_only_model(),
            &AsciiRenderOptions::ascii().with_xychart_horizontal_plot_width(2),
        )
        .expect("values-only multi-series XYChart should render");

        assert!(
            rendered.contains("0.6666666666666666 / 0.5"),
            "the synthetic coordinates sharing one slot must remain joined:\n{rendered}"
        );
    }

    #[test]
    fn xychart_complete_document_extent_uses_exact_grid_boundary() {
        let model = disclosure_budget_model();
        let options = compact_options(AsciiColorMode::Plain);
        let rendered = render_xychart_diagram(&model, &options)
            .expect("the disclosure-dominated fixture should render without a tight limit");
        let line_count = rendered.lines().count();
        let max_width = rendered
            .lines()
            .map(|line| display_width_with_profile(line, options.terminal_width_profile))
            .max()
            .unwrap_or(0);
        let retained_plot_cells = 2usize;
        let exact_cells = max_width * line_count + retained_plot_cells;
        assert!(exact_cells > 100);

        let exact = resources_with_limit(AsciiResourceLimitId::MaxGridCells, exact_cells);
        render_xychart_diagram_with_resources(&model, &options, exact)
            .expect("the exact complete document extent should render");

        let below = resources_with_limit(AsciiResourceLimitId::MaxGridCells, exact_cells - 1);
        let error = render_xychart_diagram_with_resources(&model, &options, below)
            .expect_err("N-1 must reject the complete document extent");
        assert_resource_error(
            error,
            AsciiResourceLimitId::MaxGridCells,
            exact_cells,
            exact_cells - 1,
        );
    }

    #[test]
    fn xychart_emit_surface_copy_observes_mid_row_cancellation() {
        let policy = AsciiResourcePolicy::default();
        let mut source = Canvas::new(65, 1);
        for col in 0..65 {
            source.set_role(col, 0, '#', AsciiColorRole::ChartSeries(0));
        }

        let control = OperationControl::new();
        control.cancel_after_checkpoints(1);
        let execution = AsciiExecution::new(&control, &policy);
        let base_resources = ResourceContext::new(policy);
        let options = compact_options(AsciiColorMode::Plain);
        let document = ChartDocument::new(1, 65, &options, &base_resources, execution);
        let mut target = document.line();
        let mut checkpoints = XyChartCheckpointCursor::new(execution);

        let error = document
            .append_plot_row(&mut target, &source, 0, &mut checkpoints)
            .expect_err("the second cadence checkpoint should stop plot-row emission");
        assert!(matches!(
            error,
            AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Emit
                    && cancelled.reason == CancelReason::Requested
        ));
    }

    #[test]
    fn xychart_document_cells_use_exact_boundary() {
        let model = compact_vertical_model(Some("12345678"));
        let options = compact_options(AsciiColorMode::Plain);
        let rejected = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, 16);
        let error = render_xychart_diagram_with_resources(&model, &options, rejected)
            .expect_err("N-1 document cells must fail");
        assert_resource_error(error, AsciiResourceLimitId::MaxDocumentCells, 17, 16);

        let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, 17);
        render_xychart_diagram_with_resources(&model, &options, exact)
            .expect("the exact planned document-cell budget should render");
    }

    #[test]
    fn chart_document_materialization_error_rolls_back_shared_ledgers() {
        let policy = AsciiResourcePolicy::default();
        let resources = ResourceContext::new(policy);
        let options = compact_options(AsciiColorMode::Plain);
        let execution = AsciiExecution::for_test(&policy);
        resources.charge_layout_work(7).unwrap();

        let result: Result<()> = resources.transaction(|resources| {
            let mut document = ChartDocument::new(1, 0, &options, resources, execution);
            let mut line = document.line();
            document.write_text(&mut line, "abc", AsciiColorRole::Text)?;
            document.push(line)?;
            assert_eq!(resources.document_cells_used(), 3);
            Err(AsciiError::UnsupportedFeature {
                diagram_type: "xychart",
                feature: "test materialization failure",
            })
        });
        assert!(matches!(result, Err(AsciiError::UnsupportedFeature { .. })));
        assert_eq!(resources.layout_work_used(), 7);
        assert_eq!(resources.document_cells_used(), 0);
    }

    #[test]
    fn chart_document_concurrent_grid_admission_prefers_layout_cancellation() {
        let policy = resources_with_limit(AsciiResourceLimitId::MaxGridCells, 5);
        let setup_resources = ResourceContext::new(policy);
        let control = OperationControl::new();
        control.cancel();
        let execution = AsciiExecution::new(&control, &policy);
        let options = compact_options(AsciiColorMode::Plain);
        let resources = execution.resource_context(&setup_resources, OperationPhase::Layout);
        let document = ChartDocument::new(1, 3, &options, &resources, execution);
        let error = document
            .check_width(3)
            .expect_err("cancellation must win over the simultaneous grid overflow");
        assert!(matches!(
            error,
            AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Layout
                    && cancelled.reason == CancelReason::Requested
        ));
        assert_eq!(resources.layout_work_used(), 0);
        assert_eq!(resources.document_cells_used(), 0);

        let document = ChartDocument::new(
            1,
            3,
            &options,
            &setup_resources,
            AsciiExecution::for_test(&policy),
        );
        let error = document
            .check_width(3)
            .expect_err("without cancellation the concurrent grid must exceed the limit");
        assert_resource_error(error, AsciiResourceLimitId::MaxGridCells, 6, 5);
    }

    #[test]
    fn xychart_horizontal_plot_budget_is_checked_before_row_allocation() {
        let model = compact_horizontal_model();
        let options = compact_options(AsciiColorMode::Plain);
        let accepted = resources_with_limit(AsciiResourceLimitId::MaxGridCells, 50);
        render_xychart_diagram_with_resources(&model, &options, accepted)
            .expect("the exact source-plus-document grid limit should succeed");

        let rejected = resources_with_limit(AsciiResourceLimitId::MaxGridCells, 49);
        let error = render_xychart_diagram_with_resources(&model, &options, rejected)
            .expect_err("N-1 must reject before source rows and the document coexist");
        assert_resource_error(error, AsciiResourceLimitId::MaxGridCells, 50, 49);
    }

    #[test]
    fn xychart_horizontal_document_budget_counts_each_planned_row_exactly() {
        let mut model = compact_horizontal_model();
        model.display.show_data_label = true;
        model.display.show_data_label_outside_bar = true;
        model.plots[0].values.clear();
        model.plots[0].data = vec![("A".to_string(), Some(123_456.0)), ("B".to_string(), None)];
        let options = compact_options(AsciiColorMode::Plain);
        let reference = render_xychart_diagram(&model, &options)
            .expect("the unrestricted fixture should render for independent measurement");
        let exact_cells = reference
            .lines()
            .map(|line| super::display_width_with_profile(line, options.terminal_width_profile))
            .sum::<usize>();
        assert_eq!(exact_cells, 24);

        let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells);
        let rendered = render_xychart_diagram_with_resources(&model, &options, exact)
            .expect("the exact sum of the short and extended rows should render");
        assert!(rendered.contains("123456"));

        let below = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells - 1);
        let error = render_xychart_diagram_with_resources(&model, &options, below)
            .expect_err("N-1 horizontal document cells must fail");
        assert_resource_error(
            error,
            AsciiResourceLimitId::MaxDocumentCells,
            exact_cells,
            exact_cells - 1,
        );
    }

    #[test]
    fn xychart_document_budget_counts_trimmed_rows_in_every_mode() {
        let model = compact_vertical_model(Some("12345678"));
        for color_mode in [
            AsciiColorMode::Plain,
            AsciiColorMode::Ansi16,
            AsciiColorMode::Ansi256,
            AsciiColorMode::TrueColor,
            AsciiColorMode::Html,
        ] {
            let options = compact_options(color_mode);
            let accepted = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, 17);
            render_xychart_diagram_with_resources(&model, &options, accepted)
                .expect("the exact trimmed document-cell limit should succeed");

            let rejected = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, 16);
            let error = render_xychart_diagram_with_resources(&model, &options, rejected)
                .expect_err("the title, legend, and plot rows should exceed 16 cells");
            assert_resource_error(error, AsciiResourceLimitId::MaxDocumentCells, 17, 16);
        }
    }

    #[test]
    fn xychart_horizontal_tick_storage_keeps_its_exact_document_limit() {
        let mut model = compact_vertical_model(None);
        model.orientation = "horizontal".to_owned();
        model.display = XyChartDisplayPolicy::default();
        let options = compact_options(AsciiColorMode::Plain).with_xychart_horizontal_plot_width(2);
        let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, 22);
        assert_eq!(
            render_xychart_diagram_with_resources(&model, &options, exact).unwrap(),
            "A +##\n  +++\n   01\n# bar 1\n"
        );
        let below = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, 21);
        let error = render_xychart_diagram_with_resources(&model, &options, below).unwrap_err();
        assert_resource_error(error, AsciiResourceLimitId::MaxDocumentCells, 22, 21);
    }

    #[test]
    fn xychart_grapheme_budget_covers_bars_overwritten_by_labels() {
        let mut model = compact_vertical_model(None);
        model.display.show_data_label = true;
        model.plots[0].values[0] = 0.5;
        let options = AsciiRenderOptions::unicode()
            .with_xychart_vertical_plot_height(2)
            .with_xychart_category_band_width(1);
        let exact = resources_with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 3);
        let rendered = render_xychart_diagram_with_resources(&model, &options, exact).unwrap();
        assert!(rendered.contains("█ bar 1"));
        let below = resources_with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 2);
        let error = render_xychart_diagram_with_resources(&model, &options, below).unwrap_err();
        assert_resource_error(error, AsciiResourceLimitId::MaxGraphemeBytes, 3, 2);
    }

    #[test]
    fn xychart_vertical_document_budget_uses_retained_plot_widths() {
        let mut model = compact_vertical_model(None);
        model.x_axis = XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string(), "B".to_string()],
        };
        model.plots[0].values = vec![1.0, 0.0];
        let options = AsciiRenderOptions::ascii()
            .with_xychart_vertical_plot_height(2)
            .with_xychart_category_band_width(3);
        let reference = render_xychart_diagram(&model, &options)
            .expect("the unrestricted sparse vertical plot should render");
        let exact_cells = reference
            .lines()
            .map(|line| display_width_with_profile(line, options.terminal_width_profile))
            .sum::<usize>();
        assert_eq!(reference, concat!("###\n", "###\n", "# bar 1\n",));
        assert_eq!(exact_cells, 13);

        let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells);
        render_xychart_diagram_with_resources(&model, &options, exact)
            .expect("the exact retained vertical document should render");

        let below = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells - 1);
        let error = render_xychart_diagram_with_resources(&model, &options, below)
            .expect_err("N-1 retained vertical cells must fail");
        assert_resource_error(
            error,
            AsciiResourceLimitId::MaxDocumentCells,
            exact_cells,
            exact_cells - 1,
        );
    }

    #[test]
    fn xychart_vertical_category_row_admits_its_retained_width_exactly() {
        let mut model = compact_vertical_model(None);
        model.display.x_axis.show_label = true;
        let options = compact_options(AsciiColorMode::Plain).with_xychart_category_band_width(3);
        let reference = render_xychart_diagram(&model, &options)
            .expect("the unrestricted category-row fixture should render");
        let exact_cells = reference
            .lines()
            .map(|line| display_width_with_profile(line, options.terminal_width_profile))
            .sum::<usize>();

        let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells);
        render_xychart_diagram_with_resources(&model, &options, exact)
            .expect("the exact retained category-row budget should render");

        let below = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells - 1);
        let error = render_xychart_diagram_with_resources(&model, &options, below)
            .expect_err("N-1 retained category cells must fail");
        assert_resource_error(
            error,
            AsciiResourceLimitId::MaxDocumentCells,
            exact_cells,
            exact_cells - 1,
        );
    }

    #[test]
    fn xychart_vertical_tick_only_baseline_admits_its_retained_width_exactly() {
        let mut model = compact_vertical_model(None);
        model.x_axis = XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string(), "B".to_string()],
        };
        model.plots[0].values = vec![1.0, 0.0];
        model.display.x_axis = XyChartAxisDisplayPolicy {
            show_label: false,
            show_title: false,
            show_tick: true,
            show_axis_line: false,
        };

        let plain_options =
            compact_options(AsciiColorMode::Plain).with_xychart_category_band_width(3);
        let reference = render_xychart_diagram(&model, &plain_options)
            .expect("the unrestricted tick-only fixture should render");
        let exact_cells = reference
            .lines()
            .map(|line| display_width_with_profile(line, plain_options.terminal_width_profile))
            .sum::<usize>();

        for color_mode in [
            AsciiColorMode::Plain,
            AsciiColorMode::Ansi16,
            AsciiColorMode::Html,
        ] {
            let options = compact_options(color_mode).with_xychart_category_band_width(3);
            let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells);
            render_xychart_diagram_with_resources(&model, &options, exact)
                .expect("the exact retained tick-only baseline budget should render");

            let below =
                resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells - 1);
            let error = render_xychart_diagram_with_resources(&model, &options, below)
                .expect_err("N-1 tick-only baseline cells must fail");
            assert_resource_error(
                error,
                AsciiResourceLimitId::MaxDocumentCells,
                exact_cells,
                exact_cells - 1,
            );
        }
    }

    #[test]
    fn xychart_vertical_label_only_baseline_admits_its_retained_width_exactly() {
        let mut model = compact_vertical_model(None);
        model.display.y_axis = XyChartAxisDisplayPolicy {
            show_label: true,
            show_title: false,
            show_tick: false,
            show_axis_line: false,
        };

        let plain_options =
            compact_options(AsciiColorMode::Plain).with_xychart_category_band_width(3);
        let reference = render_xychart_diagram(&model, &plain_options)
            .expect("the unrestricted label-only fixture should render");
        let exact_cells = reference
            .lines()
            .map(|line| display_width_with_profile(line, plain_options.terminal_width_profile))
            .sum::<usize>();

        for color_mode in [
            AsciiColorMode::Plain,
            AsciiColorMode::Ansi16,
            AsciiColorMode::Html,
        ] {
            let options = compact_options(color_mode).with_xychart_category_band_width(3);
            let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells);
            render_xychart_diagram_with_resources(&model, &options, exact)
                .expect("the exact retained label-only baseline budget should render");

            let below =
                resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells - 1);
            let error = render_xychart_diagram_with_resources(&model, &options, below)
                .expect_err("N-1 label-only baseline cells must fail");
            assert_resource_error(
                error,
                AsciiResourceLimitId::MaxDocumentCells,
                exact_cells,
                exact_cells - 1,
            );
        }
    }

    #[test]
    fn xychart_vertical_outside_label_row_admits_its_retained_width_exactly() {
        let mut model = compact_vertical_model(None);
        model.display.show_data_label = true;
        model.display.show_data_label_outside_bar = true;
        let options = compact_options(AsciiColorMode::Plain).with_xychart_category_band_width(3);
        let reference = render_xychart_diagram(&model, &options)
            .expect("the unrestricted outside-label fixture should render");
        let exact_cells = reference
            .lines()
            .map(|line| display_width_with_profile(line, options.terminal_width_profile))
            .sum::<usize>();

        let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells);
        render_xychart_diagram_with_resources(&model, &options, exact)
            .expect("the exact retained outside-label budget should render");

        let below = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells - 1);
        let error = render_xychart_diagram_with_resources(&model, &options, below)
            .expect_err("N-1 retained outside-label cells must fail");
        assert_resource_error(
            error,
            AsciiResourceLimitId::MaxDocumentCells,
            exact_cells,
            exact_cells - 1,
        );
    }

    #[test]
    fn xychart_vertical_inside_label_budget_tracks_final_trim_by_color_mode() {
        let mut model = compact_vertical_model(None);
        model.display.show_data_label = true;

        for (color_mode, exact_cells) in [
            (AsciiColorMode::Plain, 12usize),
            (AsciiColorMode::TrueColor, 13usize),
        ] {
            let options = compact_options(color_mode).with_xychart_category_band_width(3);
            let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells);
            render_xychart_diagram_with_resources(&model, &options, exact)
                .expect("the exact inside-label document budget should render");

            let below =
                resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells - 1);
            let error = render_xychart_diagram_with_resources(&model, &options, below)
                .expect_err("N-1 inside-label cells must fail");
            assert_resource_error(
                error,
                AsciiResourceLimitId::MaxDocumentCells,
                exact_cells,
                exact_cells - 1,
            );
        }
    }

    #[test]
    fn xychart_overlapping_inside_labels_admit_last_writer_width_exactly() {
        let mut model = compact_vertical_model(None);
        model.x_axis = XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A".to_string()],
        };
        model.y_axis = XyChartAxisModel::Linear {
            title: String::new(),
            min: Some(0.0),
            max: Some(20.0),
        };
        model.plots[0].values.clear();
        model.plots[0].data = vec![("A".to_string(), Some(10.0)), ("A".to_string(), Some(9.0))];
        model.display.show_data_label = true;
        let options = compact_options(AsciiColorMode::Plain)
            .with_xychart_vertical_plot_height(2)
            .with_xychart_category_band_width(4);
        let reference = render_xychart_diagram(&model, &options)
            .expect("the unrestricted overlapping-label fixture should render");
        assert!(reference.starts_with("\n 9\n"), "{reference}");
        let exact_cells = reference
            .lines()
            .map(|line| display_width_with_profile(line, options.terminal_width_profile))
            .sum::<usize>();

        let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells);
        render_xychart_diagram_with_resources(&model, &options, exact)
            .expect("the exact last-writer document budget should render");

        let below = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells - 1);
        let error = render_xychart_diagram_with_resources(&model, &options, below)
            .expect_err("N-1 overlapping-label cells must fail");
        assert_resource_error(
            error,
            AsciiResourceLimitId::MaxDocumentCells,
            exact_cells,
            exact_cells - 1,
        );
    }

    #[test]
    fn xychart_plain_horizontal_prefix_uses_plain_finalizer_trim_semantics() {
        let mut model = compact_horizontal_model();
        model.x_axis = XyChartAxisModel::Band {
            title: String::new(),
            categories: vec!["A ".to_string()],
        };
        model.plots[0].values = vec![0.0];
        model.display.x_axis.show_label = true;
        let options = compact_options(AsciiColorMode::Plain);
        let reference = render_xychart_diagram(&model, &options)
            .expect("the unrestricted horizontal-prefix fixture should render");
        let exact_cells = reference
            .lines()
            .map(|line| display_width_with_profile(line, options.terminal_width_profile))
            .sum::<usize>();

        let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells);
        render_xychart_diagram_with_resources(&model, &options, exact)
            .expect("the exact Plain prefix budget should render");

        let below = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells - 1);
        let error = render_xychart_diagram_with_resources(&model, &options, below)
            .expect_err("N-1 Plain prefix cells must fail");
        assert_resource_error(
            error,
            AsciiResourceLimitId::MaxDocumentCells,
            exact_cells,
            exact_cells - 1,
        );
    }

    #[test]
    fn xychart_horizontal_empty_baseline_admits_zero_retained_cells_exactly() {
        let mut model = compact_horizontal_model();
        model.display.x_axis = XyChartAxisDisplayPolicy {
            show_label: true,
            show_title: false,
            show_tick: false,
            show_axis_line: false,
        };
        model.display.y_axis = XyChartAxisDisplayPolicy {
            show_label: true,
            show_title: false,
            show_tick: false,
            show_axis_line: false,
        };

        let plain_options = compact_options(AsciiColorMode::Plain);
        let reference = render_xychart_diagram(&model, &plain_options)
            .expect("the unrestricted empty-baseline fixture should render");
        let exact_cells = reference
            .lines()
            .map(|line| display_width_with_profile(line, plain_options.terminal_width_profile))
            .sum::<usize>();

        for color_mode in [
            AsciiColorMode::Plain,
            AsciiColorMode::Ansi16,
            AsciiColorMode::Html,
        ] {
            let options = compact_options(color_mode);
            let exact = resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells);
            render_xychart_diagram_with_resources(&model, &options, exact)
                .expect("the exact empty-baseline document budget should render");

            let below =
                resources_with_limit(AsciiResourceLimitId::MaxDocumentCells, exact_cells - 1);
            let error = render_xychart_diagram_with_resources(&model, &options, below)
                .expect_err("N-1 empty-baseline cells must fail");
            assert_resource_error(
                error,
                AsciiResourceLimitId::MaxDocumentCells,
                exact_cells,
                exact_cells - 1,
            );
        }
    }

    #[test]
    fn horizontal_prefix_preserves_styled_trailing_spaces() {
        let policy = AsciiResourcePolicy::default();
        for (mode, retained_width) in [(AsciiColorMode::Plain, 1), (AsciiColorMode::Html, 2)] {
            let options = compact_options(mode);
            let resources = ResourceContext::new(policy);
            let mut document = ChartDocument::new(
                1,
                0,
                &options,
                &resources,
                AsciiExecution::for_test(&policy),
            );
            let mut line = document.line();
            super::push_axis_prefix(&mut line, "A ", 2, true, None, true, &mut resources.clone())
                .unwrap();
            document.push(line).unwrap();
            assert_eq!(document.lines[0].len(), retained_width);
            assert_eq!(resources.document_cells_used(), retained_width);
        }
    }

    #[test]
    fn xychart_plain_output_budget_is_enforced_during_final_encoding() {
        let model = compact_vertical_model(None);
        let options = compact_options(AsciiColorMode::Plain);
        let accepted = resources_with_limit(AsciiResourceLimitId::MaxOutputBytes, 12);
        let rendered = render_xychart_diagram_with_resources(&model, &options, accepted)
            .expect("the exact plain-output byte limit should succeed");
        assert_eq!(rendered, concat!("#\n", "#\n", "# bar 1\n",));

        let rejected = resources_with_limit(AsciiResourceLimitId::MaxOutputBytes, 11);
        let error = render_xychart_diagram_with_resources(&model, &options, rejected)
            .expect_err("the final newline should cross the output-byte boundary");
        assert_resource_error(error, AsciiResourceLimitId::MaxOutputBytes, 12, 11);
    }

    #[test]
    fn xychart_final_styled_line_count_prefers_cancellation_to_output_ceiling() {
        let options = compact_options(AsciiColorMode::Plain);
        let policy = resources_with_limit(AsciiResourceLimitId::MaxOutputBytes, 1);
        let resources = ResourceContext::new(policy);
        resources.charge_layout_work(7).unwrap();
        let mut document = ChartDocument::new(
            1,
            0,
            &options,
            &resources,
            AsciiExecution::for_test(&policy),
        );
        let mut line = document.line();
        document
            .write_text(&mut line, "AB", AsciiColorRole::Text)
            .unwrap();
        document.push(line).unwrap();
        let work_before = resources.layout_work_used();
        let document_before = resources.document_cells_used();
        let control = OperationControl::new();
        control.cancel_after_checkpoints(0);
        let execution = AsciiExecution::new(&control, &policy);

        let error = document
            .finish(0, execution)
            .expect_err("the XYChart finalizer must keep execution through line counting");

        assert!(matches!(
            error,
            AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Emit
                    && cancelled.reason == CancelReason::Requested
        ));
        assert_eq!(resources.layout_work_used(), work_before);
        assert_eq!(resources.document_cells_used(), document_before);
    }

    #[test]
    fn xychart_grapheme_budget_rejects_zwj_before_arena_insertion() {
        let model = compact_vertical_model(Some("👩‍💻"));
        let options = compact_options(AsciiColorMode::Plain);
        let accepted = resources_with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 11);
        render_xychart_diagram_with_resources(&model, &options, accepted)
            .expect("the exact UTF-8 grapheme-byte limit should succeed");

        let rejected = resources_with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 10);
        let error = render_xychart_diagram_with_resources(&model, &options, rejected)
            .expect_err("the authored ZWJ grapheme should be rejected before insertion");
        assert_resource_error(error, AsciiResourceLimitId::MaxGraphemeBytes, 11, 10);
    }

    #[test]
    fn xychart_layout_work_budget_covers_series_values_categories_paint_and_encoding() {
        let model = compact_vertical_model(None);
        let options = compact_options(AsciiColorMode::Plain);
        // Upper bound from the pre-Wave-2 two-pass encoder; single-pass encoding uses strictly
        // less layout work while preserving an exact accepted / N-1 rejected work boundary.
        const MAX_EXPECTED_LAYOUT_WORK: usize = 318;
        let mut lo = 1usize;
        let mut hi = MAX_EXPECTED_LAYOUT_WORK;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let resources = resources_with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, mid);
            if render_xychart_diagram_with_resources(&model, &options, resources).is_ok() {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        let required_layout_work = lo;
        assert!(required_layout_work <= MAX_EXPECTED_LAYOUT_WORK);
        let accepted = resources_with_limit(
            AsciiResourceLimitId::MaxLayoutWorkUnits,
            required_layout_work,
        );
        render_xychart_diagram_with_resources(&model, &options, accepted)
            .expect("the exact XYChart layout-work limit should succeed");

        let rejected = resources_with_limit(
            AsciiResourceLimitId::MaxLayoutWorkUnits,
            required_layout_work - 1,
        );
        let error = render_xychart_diagram_with_resources(&model, &options, rejected)
            .expect_err("the final encoder pass should cross the work boundary");
        assert_resource_error(
            error,
            AsciiResourceLimitId::MaxLayoutWorkUnits,
            required_layout_work,
            required_layout_work - 1,
        );
    }

    #[test]
    fn xychart_plot_geometry_overflow_fails_before_row_allocation() {
        let model = compact_vertical_model(None);
        let options =
            compact_options(AsciiColorMode::Plain).with_xychart_category_band_width(usize::MAX);
        let error = render_xychart_diagram(&model, &options)
            .expect_err("overflow-shaped plot geometry should be rejected");
        let AsciiError::ResourceLimitExceeded(details) = error else {
            panic!("expected a resource-limit error, got {error:?}");
        };
        assert_eq!(details.limit, AsciiResourceLimitId::MaxGridCells);
        assert_eq!(details.actual, usize::MAX);
    }
}

use super::{ChartDocument, ChartLine};
use crate::color::AsciiColorRole;
use crate::resource::ResourceContext;
use crate::safe_text::visit_quoted_terminal_text;
use crate::xychart::XyChartView;
use crate::xychart::plot::{
    ChartChars, LinearDomainPlan, SeriesPlan, TerminalChartPlan, TerminalDisclosurePlan,
    format_data_number, plot_type_name,
};
use crate::{AsciiError, Result};

pub(super) fn disclosure_row_count(
    model: &XyChartView<'_>,
    plan: &TerminalChartPlan<'_>,
    chars: ChartChars,
    disclosure: TerminalDisclosurePlan,
    resources: &ResourceContext,
) -> Result<usize> {
    let mut count = usize::from(disclosure.band_domain)
        + usize::from(disclosure.x_linear_domain)
        + usize::from(disclosure.y_linear_domain);
    if disclosure.values {
        for series in &plan.series {
            let values = ValueDisclosure::new(model, series, plan, chars)?;
            let rows = values
                .rows()
                .size_hint()
                .1
                .ok_or_else(|| resources.grid_overflow())?;
            count = resources.checked_grid_add(count, rows)?;
        }
    }
    Ok(count)
}

pub(super) fn push_value_disclosure_lines(
    out: &mut ChartDocument<'_>,
    model: &XyChartView<'_>,
    plan: &TerminalChartPlan<'_>,
    chars: ChartChars,
    disclosure: TerminalDisclosurePlan,
) -> Result<()> {
    let resources = out.emit.clone();
    if disclosure.band_domain {
        push_record(out, |line| {
            write_band_domain_disclosure_line(line, model, plan, &resources)
        })?;
    }
    if disclosure.x_linear_domain {
        let domain = plan.x_linear_domain.ok_or_else(invalid_disclosure_plan)?;
        push_record(out, |line| {
            write_linear_domain_disclosure_line(line, domain, LinearDomainOwner::XAxis, &resources)
        })?;
    }
    if disclosure.y_linear_domain {
        push_record(out, |line| {
            write_linear_domain_disclosure_line(
                line,
                plan.y_linear_domain,
                LinearDomainOwner::YAxis,
                &resources,
            )
        })?;
    }
    if disclosure.values {
        for series in &plan.series {
            let values = ValueDisclosure::new(model, series, plan, chars)?;
            for row in values.rows() {
                push_record(out, |line| values.write_row(line, row, &resources))?;
            }
        }
    }
    Ok(())
}

/// Closed ownership tag for the injective authored-title row protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TitleOwner {
    Chart,
    XAxis,
    YAxis,
}

impl TitleOwner {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Chart => "chart",
            Self::XAxis => "xAxis",
            Self::YAxis => "yAxis",
        }
    }
}

pub(super) fn push_title_display_line(
    out: &mut ChartDocument<'_>,
    owner: TitleOwner,
    value: &str,
) -> Result<()> {
    let resources = out.emit.clone();
    push_record(out, |line| {
        line.push_text("titleDisplay: ", AsciiColorRole::Text, &resources)?;
        push_disclosure_field(line, owner.as_str(), value, &resources)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinearDomainOwner {
    XAxis,
    YAxis,
}

impl LinearDomainOwner {
    const fn prefix(self) -> &'static str {
        match self {
            Self::XAxis => "xDomain: linear authored=[",
            Self::YAxis => "yDomain: linear authored=[",
        }
    }
}

fn write_linear_domain_disclosure_line(
    line: &mut DisclosureLine<'_, '_>,
    domain: LinearDomainPlan,
    owner: LinearDomainOwner,
    resources: &ResourceContext,
) -> Result<()> {
    line.push_text(owner.prefix(), AsciiColorRole::Text, resources)?;
    push_optional_data_number(line, domain.authored_min, resources)?;
    line.push_text(",", AsciiColorRole::Text, resources)?;
    push_optional_data_number(line, domain.authored_max, resources)?;
    line.push_text("] resolved=[", AsciiColorRole::Text, resources)?;
    line.push_text(
        &format_data_number(domain.resolved.min),
        AsciiColorRole::Text,
        resources,
    )?;
    line.push_text(",", AsciiColorRole::Text, resources)?;
    line.push_text(
        &format_data_number(domain.resolved.max),
        AsciiColorRole::Text,
        resources,
    )?;
    line.push_char(']', AsciiColorRole::Text, resources)
}

fn push_optional_data_number(
    line: &mut DisclosureLine<'_, '_>,
    value: Option<f64>,
    resources: &ResourceContext,
) -> Result<()> {
    match value {
        Some(value) => line.push_text(&format_data_number(value), AsciiColorRole::Text, resources),
        None => line.push_text("none", AsciiColorRole::Text, resources),
    }
}

fn write_band_domain_disclosure_line(
    line: &mut DisclosureLine<'_, '_>,
    model: &XyChartView<'_>,
    plan: &TerminalChartPlan<'_>,
    resources: &ResourceContext,
) -> Result<()> {
    let crate::xychart::plot::AxisPlan::Band { .. } = &plan.x_axis else {
        return Ok(());
    };
    let merman_model::families::xy_chart::XyChartAxisModel::Band { categories, .. } = &model.x_axis
    else {
        return Err(invalid_disclosure_plan());
    };

    line.push_text(
        "xDomain: band categories=[",
        AsciiColorRole::Text,
        resources,
    )?;
    for (index, category) in categories.iter().enumerate() {
        resources.charge_layout_work(1)?;
        if index > 0 {
            line.push_text(", ", AsciiColorRole::Text, resources)?;
        }
        push_disclosure_value(line, category, resources)?;
    }
    line.push_char(']', AsciiColorRole::Text, resources)
}

fn push_record(
    out: &mut ChartDocument<'_>,
    write: impl FnOnce(&mut DisclosureLine<'_, '_>) -> Result<()>,
) -> Result<()> {
    let mut record = DisclosureLine {
        line: out.line(),
        document: out,
    };
    write(&mut record)?;
    out.push(record.line)
}

struct DisclosureLine<'row, 'document> {
    line: ChartLine,
    document: &'row ChartDocument<'document>,
}

impl DisclosureLine<'_, '_> {
    fn push_text(
        &mut self,
        text: &str,
        role: AsciiColorRole,
        _resources: &ResourceContext,
    ) -> Result<()> {
        self.document.write_text(&mut self.line, text, role)
    }

    fn push_char(
        &mut self,
        ch: char,
        role: AsciiColorRole,
        resources: &ResourceContext,
    ) -> Result<()> {
        self.push_text(ch.encode_utf8(&mut [0; 4]), role, resources)
    }

    fn push_quoted(
        &mut self,
        value: &str,
        role: AsciiColorRole,
        resources: &ResourceContext,
    ) -> Result<()> {
        visit_quoted_terminal_text(value, resources, |fragment| {
            self.push_text(fragment, role, resources)
        })
    }
}

/// A row is a complete renderer-owned record; authored text cannot introduce another row.
enum ValueDisclosureRow {
    Header,
    Sample(usize),
    OrphanHeader,
    Orphan(usize),
    End,
}

struct ValueDisclosure<'plan, 'model> {
    series: &'plan SeriesPlan<'model>,
    plan: &'plan TerminalChartPlan<'model>,
    plot: &'plan merman_model::families::xy_chart::XyChartPlotModel,
    chars: ChartChars,
}

impl<'plan, 'model> ValueDisclosure<'plan, 'model> {
    fn new(
        model: &'plan XyChartView<'model>,
        series: &'plan SeriesPlan<'model>,
        plan: &'plan TerminalChartPlan<'model>,
        chars: ChartChars,
    ) -> Result<Self> {
        let plot = model
            .plots
            .get(series.series_index)
            .ok_or_else(invalid_disclosure_plan)?;
        Ok(Self {
            series,
            plan,
            plot,
            chars,
        })
    }

    fn rows(&self) -> impl Iterator<Item = ValueDisclosureRow> {
        let orphan_start = self.series.data.len().min(self.plot.point_labels.len());
        std::iter::once(ValueDisclosureRow::Header)
            .chain((0..self.series.data.len()).map(ValueDisclosureRow::Sample))
            .chain(std::iter::once(ValueDisclosureRow::OrphanHeader))
            .chain((orphan_start..self.plot.point_labels.len()).map(ValueDisclosureRow::Orphan))
            .chain((orphan_start < self.plot.point_labels.len()).then_some(ValueDisclosureRow::End))
    }

    fn write_row(
        &self,
        line: &mut DisclosureLine<'_, '_>,
        row: ValueDisclosureRow,
        resources: &ResourceContext,
    ) -> Result<()> {
        resources.charge_layout_work(1)?;
        line.push_text("values: ", AsciiColorRole::Text, resources)?;
        match row {
            ValueDisclosureRow::Header => self.write_header(line, resources),
            ValueDisclosureRow::Sample(index) => self.write_sample(line, index, resources),
            ValueDisclosureRow::OrphanHeader => {
                line.push_text("] orphanPointLabels=[", AsciiColorRole::Text, resources)?;
                if self.plot.point_labels.len() <= self.series.data.len() {
                    line.push_char(']', AsciiColorRole::Text, resources)?;
                }
                Ok(())
            }
            ValueDisclosureRow::Orphan(index) => {
                line.push_text("  ", AsciiColorRole::Text, resources)?;
                push_disclosure_value(line, &self.plot.point_labels[index], resources)?;
                if index + 1 < self.plot.point_labels.len() {
                    line.push_char(',', AsciiColorRole::Text, resources)?;
                }
                Ok(())
            }
            ValueDisclosureRow::End => line.push_char(']', AsciiColorRole::Text, resources),
        }
    }

    fn write_header(
        &self,
        line: &mut DisclosureLine<'_, '_>,
        resources: &ResourceContext,
    ) -> Result<()> {
        let series = self.series;
        line.push_char(
            self.chars.series_symbol(series),
            AsciiColorRole::ChartSeries(series.series_index),
            resources,
        )?;
        line.push_text(" series=", AsciiColorRole::Text, resources)?;
        push_disclosure_usize(line, series.series_index, resources)?;
        line.push_text(" type=", AsciiColorRole::Text, resources)?;
        line.push_text(
            plot_type_name(series.plot_type),
            AsciiColorRole::Text,
            resources,
        )?;
        match series.title {
            Some(title) => {
                line.push_char(' ', AsciiColorRole::Text, resources)?;
                push_disclosure_field(line, "title", title, resources)?;
            }
            None => line.push_text(" title=none", AsciiColorRole::Text, resources)?,
        }
        line.push_text(" samples=[", AsciiColorRole::Text, resources)
    }

    fn write_sample(
        &self,
        line: &mut DisclosureLine<'_, '_>,
        index: usize,
        resources: &ResourceContext,
    ) -> Result<()> {
        let datum = &self.series.data[index];
        line.push_text("  {index=", AsciiColorRole::Text, resources)?;
        push_disclosure_usize(line, index, resources)?;
        line.push_char(' ', AsciiColorRole::Text, resources)?;
        push_disclosure_field(line, "x", self.plan.sample_x_label(datum, index), resources)?;
        line.push_text(" value=", AsciiColorRole::Text, resources)?;
        match datum.value {
            Some(value) => {
                line.push_text(&format_data_number(value), AsciiColorRole::Text, resources)?
            }
            None => line.push_text("none", AsciiColorRole::Text, resources)?,
        }
        match self.plot.point_labels.get(index) {
            Some(point_label) => {
                line.push_char(' ', AsciiColorRole::Text, resources)?;
                push_disclosure_field(line, "pointLabel", point_label, resources)?;
            }
            None => line.push_text(" pointLabel=none", AsciiColorRole::Text, resources)?,
        }
        line.push_text(" clipped=", AsciiColorRole::Text, resources)?;
        line.push_text(
            if datum.x_clipped
                || datum
                    .value
                    .is_some_and(|value| !self.plan.y_range.contains(value))
            {
                "true"
            } else {
                "false"
            },
            AsciiColorRole::Text,
            resources,
        )?;
        line.push_char('}', AsciiColorRole::Text, resources)?;
        if index + 1 < self.series.data.len() {
            line.push_char(',', AsciiColorRole::Text, resources)?;
        }
        Ok(())
    }
}

fn invalid_disclosure_plan() -> AsciiError {
    AsciiError::UnsupportedFeature {
        diagram_type: "xychart",
        feature: "chart disclosure plan",
    }
}

fn push_disclosure_usize(
    line: &mut DisclosureLine<'_, '_>,
    value: usize,
    resources: &ResourceContext,
) -> Result<()> {
    line.push_text(&value.to_string(), AsciiColorRole::Text, resources)
}

fn push_disclosure_field(
    line: &mut DisclosureLine<'_, '_>,
    key: &str,
    value: &str,
    resources: &ResourceContext,
) -> Result<()> {
    line.push_text(key, AsciiColorRole::Text, resources)?;
    line.push_text("(bytes=", AsciiColorRole::Text, resources)?;
    push_disclosure_usize(line, value.len(), resources)?;
    line.push_text(")=", AsciiColorRole::Text, resources)?;
    line.push_quoted(value, AsciiColorRole::Text, resources)
}

fn push_disclosure_value(
    line: &mut DisclosureLine<'_, '_>,
    value: &str,
    resources: &ResourceContext,
) -> Result<()> {
    line.push_text("bytes=", AsciiColorRole::Text, resources)?;
    push_disclosure_usize(line, value.len(), resources)?;
    line.push_char('=', AsciiColorRole::Text, resources)?;
    line.push_quoted(value, AsciiColorRole::Text, resources)
}

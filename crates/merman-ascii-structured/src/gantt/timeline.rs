use super::{GanttSectionKey, GanttTaskIndex, format_resolved_date};
use crate::{
    AsciiColorRole as Role, AsciiRenderOptions, Result, canvas::Canvas, operation::AsciiExecution,
    resource::ResourceContext,
};
use merman_ascii_core::primitives::Glyphs;
use merman_model::{families::gantt::GanttTerminalView, time::LocalTimeZone};
mod label {
    include!("../pie/label.rs");
}
use label::label;

#[derive(Clone, Copy)]
pub(super) struct Domain {
    start: i64,
    end: i64,
}

pub(super) fn domain(
    model: GanttTerminalView<'_>,
    index: Option<&GanttTaskIndex<'_>>,
    resources: &ResourceContext,
) -> Result<Option<Domain>> {
    resources.checkpoint()?;
    if let Some(index) = index {
        // Group frames may not reorder authored task rows. Detached models can assign sections
        // backwards even while their order fields appear canonical; preserve those as records.
        let mut expected = 0;
        for section in (0..model.metadata().sections.len())
            .map(GanttSectionKey::Declared)
            .chain(
                index
                    .orphan_section_order
                    .iter()
                    .copied()
                    .map(GanttSectionKey::Orphan),
            )
        {
            resources.charge_layout_work(1)?;
            if let Some(tasks) = index.tasks_by_section.get(&section) {
                for &task in tasks {
                    resources.charge_layout_work(1)?;
                    if task != expected {
                        return Ok(None);
                    }
                    expected += 1;
                }
            }
        }
    }
    let mut domain: Option<Domain> = None;
    let mut next_order = 0;
    for view in model.tasks() {
        resources.charge_layout_work(1)?;
        let task = view.semantic;
        if !(task.vert && task.order == -1) {
            if usize::try_from(task.order).ok() != Some(next_order) {
                return Ok(None);
            }
            next_order += 1;
        }
        if !task.processed
            || task.end_ms < task.start_ms
            || view
                .render_end_ms
                .is_some_and(|end| end < task.start_ms || end > task.end_ms)
        {
            return Ok(None);
        }
        domain = Some(match domain {
            Some(domain) => Domain {
                start: domain.start.min(task.start_ms),
                end: domain.end.max(task.end_ms),
            },
            None => Domain {
                start: task.start_ms,
                end: task.end_ms,
            },
        });
    }
    Ok(domain)
}

struct Axis {
    domain: Domain,
    cells: usize,
}

impl Axis {
    /// Doubled instants keep odd-millisecond milestone midpoints exact before rounding.
    fn position(&self, twice_ms: i128) -> usize {
        if self.domain.start == self.domain.end {
            return 0;
        }
        let offset = (twice_ms - i128::from(self.domain.start) * 2) as u128;
        let span = (i128::from(self.domain.end) - i128::from(self.domain.start)) as u128 * 2;
        ((offset * (self.cells - 1) as u128 + span / 2) / span) as usize
    }
}

pub(super) fn write(
    model: GanttTerminalView<'_>,
    domain: Domain,
    zone: &LocalTimeZone,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
    resources: &ResourceContext,
) -> Result<String> {
    let meta = model.metadata();
    let title = label(
        meta.title.as_deref().unwrap_or_default(),
        options,
        resources,
    )?;
    let header = usize::from(title.width() > 0);
    let mut names = 0;
    let mut ranges = 0;
    let mut rows = Vec::new();
    let mut previous = None;
    let mut next_section = 0;
    for view in model.tasks() {
        let task = view.semantic;
        let section = (task.section_index, task.section.as_str());
        if let Some(index) = task.section_index.filter(|&index| {
            meta.sections
                .get(index)
                .is_some_and(|name| name == &task.section)
        }) {
            while next_section <= index {
                let name = &meta.sections[next_section];
                rows.push((label(name, options, resources)?, None));
                next_section += 1;
            }
        } else if previous != Some(section) && !task.section.is_empty() {
            rows.push((label(&task.section, options, resources)?, None));
        }
        previous = Some(section);
        let flags = [
            (task.done, "done"),
            (task.active, "active"),
            (task.crit, "crit"),
            (task.milestone, "milestone"),
            (task.vert, "vert"),
        ]
        .into_iter()
        .filter_map(|(enabled, name)| enabled.then_some(name))
        .collect::<Vec<_>>();
        let name = if flags.len() > 1 {
            resources.charge_layout_work(task.task.len() + 1)?;
            label(
                &format!("{} [{}]", task.task, flags.join(", ")),
                options,
                resources,
            )?
        } else {
            label(&task.task, options, resources)?
        };
        names = names.max(name.width());
        let start = short_date(task.start_ms, zone, domain);
        let end = short_date(view.render_end_ms.unwrap_or(task.end_ms), zone, domain);
        let range = if task.milestone || task.vert {
            short_date(
                i128::midpoint(i128::from(task.start_ms), i128::from(task.end_ms)) as i64,
                zone,
                domain,
            )
        } else {
            format!("{start} - {end}")
        };
        ranges = ranges.max(range.len());
        rows.push((name, Some((view, range))));
    }
    for name in &meta.sections[next_section..] {
        rows.push((label(name, options, resources)?, None));
    }
    let left = (names + 2).max(6);
    let fixed = left + ranges + 2;
    // Keep both endpoint labels when status badges leave a narrow plotting area.
    let endpoints = short_date(domain.start, zone, domain).len()
        + short_date(domain.end, zone, domain).len()
        + 1;
    let cells = execution
        .max_width()
        .unwrap_or(80)
        .saturating_sub(fixed)
        .clamp(endpoints.min(22), 72);
    let axis = Axis { domain, cells };
    let width = (fixed + cells)
        .max(title.width())
        .max(rows.iter().map(|row| row.0.width()).max().unwrap_or(0));
    let height = header + 2 + rows.len();
    resources.charge_layout_work_product(cells, height)?;
    let mut canvas = Canvas::try_with_controlled_resources(
        width,
        height,
        options.terminal_width_profile,
        resources,
    )?;
    canvas.write_text_role(0, 0, title.as_str(), Role::Title)?;
    let glyphs = Glyphs::new(options);
    let ascii = glyphs.horizontal == '-';
    for col in 0..cells {
        canvas.try_set_role(left + col, header + 1, glyphs.horizontal, Role::ChartAxis)?;
    }
    let divisions = (cells / 12).clamp(1, 5);
    let mut previous_end = 0;
    for tick in 0..=divisions {
        let instant = domain.start.saturating_add_unsigned(
            (domain.end.abs_diff(domain.start) as u128 * tick as u128 / divisions as u128) as u64,
        );
        let col = axis.position(i128::from(instant) * 2);
        let date = short_date(instant, zone, domain);
        let start = col
            .saturating_sub(date.len() / 2)
            .min(cells.saturating_sub(date.len()));
        if start < previous_end {
            continue;
        }
        canvas.write_text_role(left + start, header, &date, Role::ChartAxis)?;
        canvas.try_set_role(left + col, header + 1, glyphs.tees[1], Role::ChartAxis)?;
        previous_end = start + date.len() + 1;
    }
    let today = merman_model::runtime::RuntimePolicy::deterministic()
        .begin_operation()
        .ok()
        .map(|clock| clock.unix_millis());
    if let Some(instant) = today.filter(|instant| {
        meta.today_marker != "off" && (domain.start..=domain.end).contains(instant)
    }) {
        let col = left + axis.position(i128::from(instant) * 2);
        canvas.write_text_role(0, header, "Today", Role::StatusEmphasis)?;
        canvas.try_set_role(col, header + 1, '!', Role::StatusEmphasis)?;
        for (index, (_, entry)) in rows.iter().enumerate() {
            if entry.is_some() {
                canvas.try_set_role(col, header + 2 + index, glyphs.vertical, Role::MutedText)?;
            }
        }
    }
    for (view, _) in rows.iter().filter_map(|(_, entry)| entry.as_ref()) {
        let task = view.semantic;
        if task.vert {
            let col = left + axis.position(i128::from(task.start_ms) + i128::from(task.end_ms));
            resources.charge_layout_work(rows.len())?;
            for (index, (_, entry)) in rows.iter().enumerate() {
                if entry.is_some() {
                    canvas.try_set_role(
                        col,
                        header + 2 + index,
                        glyphs.vertical,
                        Role::EdgeLine,
                    )?;
                }
            }
        }
    }
    for (index, (name, entry)) in rows.into_iter().enumerate() {
        let row = header + 2 + index;
        let Some((view, range)) = entry else {
            canvas.write_text_role(0, row, name.as_str(), Role::Section)?;
            continue;
        };
        let task = view.semantic;
        let (mark, role) = if task.milestone {
            (if ascii { '*' } else { '◆' }, Role::ChartSeries(4))
        } else if task.vert {
            (glyphs.vertical, Role::EdgeLine)
        } else if task.crit {
            (if ascii { '!' } else { '▓' }, Role::ChartSeries(2))
        } else if task.done {
            (if ascii { '=' } else { '░' }, Role::MutedText)
        } else if task.active {
            (if ascii { '#' } else { '█' }, Role::StatusEmphasis)
        } else {
            (if ascii { '+' } else { '▒' }, Role::ChartSeries(0))
        };
        canvas.write_text_role(0, row, name.as_str(), Role::Text)?;
        canvas.write_text_role(left + cells + 2, row, &range, role)?;
        if task.milestone || task.vert {
            let col = left + axis.position(i128::from(task.start_ms) + i128::from(task.end_ms));
            canvas.try_set_role(col, row, mark, role)?;
        } else {
            let first = axis.position(i128::from(task.start_ms) * 2);
            let last = axis.position(i128::from(view.render_end_ms.unwrap_or(task.end_ms)) * 2);
            for col in first..last.max(first + 1) {
                canvas.try_set_role(left + col, row, mark, role)?;
            }
        }
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}
fn short_date(ms: i64, zone: &LocalTimeZone, domain: Domain) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let Some(local) = zone.at_instant(ms) else {
        return format!("{ms} ms");
    };
    if local.offset().seconds() % 60 != 0 {
        return format_axis_local(local);
    }
    if domain.end.abs_diff(domain.start) < 86_400_000 {
        let date = local.local_datetime();
        if domain.end.abs_diff(domain.start) < 1000 || date.millisecond() != 0 {
            return format!(
                "{:02}:{:02}:{:02}.{:03}",
                date.hour(),
                date.minute(),
                date.second(),
                date.millisecond()
            );
        }
        return format!(
            "{:02}:{:02}:{:02}",
            date.hour(),
            date.minute(),
            date.second()
        );
    }
    if domain.end.abs_diff(domain.start) > 31_536_000_000
        || zone
            .at_instant(domain.start)
            .map(|instant| instant.date().year())
            != zone
                .at_instant(domain.end)
                .map(|instant| instant.date().year())
    {
        return local.date().to_string();
    }
    format!(
        "{} {}",
        MONTHS[local.date().month0() as usize],
        local.date().day()
    )
}

fn format_axis_local(local: merman_model::time::OffsetDateTime) -> String {
    // The model's generic offset Display uses minute precision. Historical resolver rules
    // can contain seconds, so retain them here without changing other output families.
    let mut text = format_resolved_date(local.timestamp_millis(), local, Some(local));
    let seconds = local.offset().seconds();
    let absolute = seconds.unsigned_abs();
    text.push_str(&format!(
        " {}{:02}:{:02}",
        if seconds < 0 { '-' } else { '+' },
        absolute / 3600,
        (absolute % 3600) / 60,
    ));
    if !absolute.is_multiple_of(60) {
        text.push_str(&format!(":{:02}", absolute % 60));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::time::{CivilDate, CivilDateTime, OffsetDateTime, UtcOffset};

    #[test]
    fn historical_axis_offsets_retain_seconds_and_minute_offsets_keep_their_spelling() {
        let date = CivilDateTime::new(CivilDate::new(1880, 1, 1).unwrap(), 0, 0, 0, 0).unwrap();
        for (seconds, expected) in [
            (-17_762, "1880-01-01 -04:56:02"),
            (17_762, "1880-01-01 +04:56:02"),
            (-2, "1880-01-01 -00:00:02"),
            (28_800, "1880-01-01 +08:00"),
            (0, "1880-01-01 +00:00"),
        ] {
            let offset = UtcOffset::from_seconds(seconds).unwrap();
            let local = OffsetDateTime::from_local(date, offset).unwrap();
            assert_eq!(format_axis_local(local), expected);
            let utc_ms = OffsetDateTime::from_local(date, UtcOffset::UTC)
                .unwrap()
                .timestamp_millis();
            assert_eq!(local.timestamp_millis(), utc_ms - i64::from(seconds) * 1000);
        }
    }
}

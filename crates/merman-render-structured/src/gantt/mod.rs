//! Gantt preparation, time and task layout, and SVG emission.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, hash_map::Entry};
use std::fmt::Write as _;

use merman_model::{
    OperationPhase,
    families::gantt::{GanttDiagramRenderModel, GanttRenderTask},
    presentation::PresentationConfig,
    time::{CivilDate, CivilDateTime, LocalTimeZone, OffsetDateTime, Weekday},
};
use merman_render_core::{
    Bounds, Result,
    config::{ConfigLookup, config_bool as cfg_bool, config_f64 as cfg_f64},
    resources::OperationWorkMeter,
    text::{
        TextMeasurer, TextStyle, line_break::mermaid_html_breaks_to_newlines,
        svg_text_vertical_extents_px, svg_title_bbox_vertical_extents_px,
    },
};
use merman_theme_contract::v2::FamilyTheme;

#[cfg(feature = "native-compact")]
mod compact;
mod model;
mod native_theme;
mod svg;
mod task_bar;
mod theme;

use native_theme::GanttNativeStyle;
use task_bar::{GanttTaskBarState, label_state_classes};
use theme::GanttCssBinding;

#[cfg(feature = "native-compact")]
pub use compact::with_gantt_compact_scene;
pub use model::{
    GanttAxisTickLayout, GanttDiagramLayout, GanttExcludeRangeLayout, GanttRowLayout,
    GanttSectionTitleLayout, GanttTaskBarLayout, GanttTaskLabelLayout, GanttTaskLayout,
};
pub use svg::{GanttSvgContext, render_gantt_svg};
pub use theme::{GanttStyle, unsupported_native_font_size};

// Mermaid falls back to 1200 only when the parent element exposes no `offsetWidth`.
const DEFAULT_CONTAINER_WIDTH: f64 = 1200.0;
const MS_PER_DAY: i64 = 86_400_000;

fn instant_to_local(ms: i64, local_time_zone: &LocalTimeZone) -> Option<OffsetDateTime> {
    local_time_zone.at_instant(ms)
}

fn gantt_section_or_root(config: &dyn ConfigLookup) -> &dyn ConfigLookup {
    config
        .get("gantt")
        .map_or(config, |section| section as &dyn ConfigLookup)
}

fn month_name_short(m: u32) -> &'static str {
    match m {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "",
    }
}

fn month_name_long(m: u32) -> &'static str {
    match m {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
}

fn ordinal_suffix(n: u32) -> &'static str {
    let nn = n % 100;
    if (11..=13).contains(&nn) {
        return "th";
    }
    match n % 10 {
        1 => "st",
        2 => "nd",
        3 => "rd",
        _ => "th",
    }
}

fn format_dayjs_like_into(dt: OffsetDateTime, ms: i64, fmt: &str, out: &mut String) {
    let civil = dt.local_datetime();
    let fmt = fmt.trim();
    let bytes = fmt.as_bytes();
    out.clear();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            i += 1;
            if let Some(rel_end) = fmt[i..].find(']') {
                out.push_str(&fmt[i..i + rel_end]);
                i += rel_end + 1;
            } else {
                out.push_str(&fmt[i..]);
                break;
            }
            continue;
        }

        let rest = &fmt[i..];
        let token = match bytes[i] {
            b'Y' if rest.starts_with("YYYY") => Some("YYYY"),
            b'Y' if rest.starts_with("YY") => Some("YY"),
            b'M' if rest.starts_with("MMMM") => Some("MMMM"),
            b'M' if rest.starts_with("MMM") => Some("MMM"),
            b'M' if rest.starts_with("MM") => Some("MM"),
            b'M' => Some("M"),
            b'd' if rest.starts_with("dddd") => Some("dddd"),
            b'd' if rest.starts_with("ddd") => Some("ddd"),
            b'D' if rest.starts_with("DD") => Some("DD"),
            b'D' if rest.starts_with("Do") => Some("Do"),
            b'D' => Some("D"),
            b'H' if rest.starts_with("HH") => Some("HH"),
            b'H' => Some("H"),
            b'h' if rest.starts_with("hh") => Some("hh"),
            b'h' => Some("h"),
            b'm' if rest.starts_with("mm") => Some("mm"),
            b'm' => Some("m"),
            b's' if rest.starts_with("ss") => Some("ss"),
            b's' => Some("s"),
            b'S' if rest.starts_with("SSS") => Some("SSS"),
            b'Z' if rest.starts_with("ZZ") => Some("ZZ"),
            b'Z' => Some("Z"),
            b'A' => Some("A"),
            b'a' => Some("a"),
            b'x' => Some("x"),
            b'X' => Some("X"),
            _ => None,
        };

        if let Some(t) = token {
            match t {
                "YYYY" => {
                    let _ = write!(out, "{:04}", civil.year());
                }
                "YY" => {
                    let _ = write!(out, "{:02}", (civil.year() % 100).abs());
                }
                "MMMM" => out.push_str(month_name_long(civil.month())),
                "MMM" => out.push_str(month_name_short(civil.month())),
                "MM" => {
                    let _ = write!(out, "{:02}", civil.month());
                }
                "M" => {
                    let _ = write!(out, "{}", civil.month());
                }
                "DD" => {
                    let _ = write!(out, "{:02}", civil.day());
                }
                "D" => {
                    let _ = write!(out, "{}", civil.day());
                }
                "Do" => {
                    let _ = write!(out, "{}{}", civil.day(), ordinal_suffix(civil.day()));
                }
                "dddd" => out.push_str(civil.weekday().full_name()),
                "ddd" => out.push_str(civil.weekday().short_name()),
                "HH" => {
                    let _ = write!(out, "{:02}", civil.hour());
                }
                "H" => {
                    let _ = write!(out, "{}", civil.hour());
                }
                "hh" => {
                    let h = civil.hour() % 12;
                    let h = if h == 0 { 12 } else { h };
                    let _ = write!(out, "{:02}", h);
                }
                "h" => {
                    let h = civil.hour() % 12;
                    let h = if h == 0 { 12 } else { h };
                    let _ = write!(out, "{}", h);
                }
                "mm" => {
                    let _ = write!(out, "{:02}", civil.minute());
                }
                "m" => {
                    let _ = write!(out, "{}", civil.minute());
                }
                "ss" => {
                    let _ = write!(out, "{:02}", civil.second());
                }
                "s" => {
                    let _ = write!(out, "{}", civil.second());
                }
                "SSS" => {
                    let _ = write!(out, "{:03}", civil.millisecond());
                }
                "A" => out.push_str(if civil.hour() < 12 { "AM" } else { "PM" }),
                "a" => out.push_str(if civil.hour() < 12 { "am" } else { "pm" }),
                "Z" => {
                    let off = dt.offset().seconds();
                    let sign = if off >= 0 { '+' } else { '-' };
                    let off = off.abs();
                    let hh = off / 3600;
                    let mm = (off % 3600) / 60;
                    let _ = write!(out, "{sign}{:02}:{:02}", hh, mm);
                }
                "ZZ" => {
                    let off = dt.offset().seconds();
                    let sign = if off >= 0 { '+' } else { '-' };
                    let off = off.abs();
                    let hh = off / 3600;
                    let mm = (off % 3600) / 60;
                    let _ = write!(out, "{sign}{:02}{:02}", hh, mm);
                }
                "x" => {
                    let _ = write!(out, "{ms}");
                }
                "X" => {
                    let _ = write!(out, "{}", dt.timestamp_seconds());
                }
                _ => {}
            }
            i += t.len();
            continue;
        }

        let ch = rest.chars().next().expect("non-empty format suffix");
        out.push(ch);
        i += ch.len_utf8();
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn format_dayjs_like(ms: i64, fmt: &str, local_time_zone: &LocalTimeZone) -> Option<String> {
    let dt = instant_to_local(ms, local_time_zone)?;
    let mut out = String::with_capacity(fmt.len().max(16));
    format_dayjs_like_into(dt, ms, fmt, &mut out);
    Some(out)
}

fn format_yyyy_mm_dd_into(civil: CivilDateTime, out: &mut String) {
    out.clear();
    let _ = write!(
        out,
        "{:04}-{:02}-{:02}",
        civil.year(),
        civil.month(),
        civil.day()
    );
}

fn format_yyyy_mm_dd(ms: i64, local_time_zone: &LocalTimeZone) -> Option<String> {
    let dt = instant_to_local(ms, local_time_zone)?;
    let mut out = String::with_capacity(10);
    format_yyyy_mm_dd_into(dt.local_datetime(), &mut out);
    Some(out)
}

fn weekend_start_day(weekend: &str) -> u32 {
    match weekend {
        "friday" => 5,
        _ => 6,
    }
}

fn weekday_keyword_index(token: &str) -> Option<usize> {
    match token {
        "monday" => Some(0),
        "tuesday" => Some(1),
        "wednesday" => Some(2),
        "thursday" => Some(3),
        "friday" => Some(4),
        "saturday" => Some(5),
        "sunday" => Some(6),
        _ => None,
    }
}

struct GanttExcludeMatcher<'a> {
    date_format: &'a str,
    format_is_iso: bool,
    includes: HashSet<&'a str>,
    exclude_weekends: bool,
    weekend_start: u32,
    exclude_weekdays: [bool; 7],
    exclude_dates: HashSet<&'a str>,
    formatted_buf: String,
    iso_buf: String,
}

impl<'a> GanttExcludeMatcher<'a> {
    fn new(
        date_format: &'a str,
        excludes: &'a [String],
        includes: &'a [String],
        weekend: &str,
    ) -> Self {
        let trimmed_format = date_format.trim();
        let format_is_iso = trimmed_format == "YYYY-MM-DD";
        let has_literal_brackets = trimmed_format.contains('[');
        let includes_set: HashSet<&'a str> = includes.iter().map(String::as_str).collect();
        let mut exclude_weekends = false;
        let mut exclude_weekdays = [false; 7];
        let mut exclude_dates = HashSet::new();
        for token in excludes {
            let s = token.as_str();
            if s == "weekends" {
                exclude_weekends = true;
                if has_literal_brackets {
                    exclude_dates.insert(s);
                }
            } else if let Some(idx) = weekday_keyword_index(s) {
                exclude_weekdays[idx] = true;
                if has_literal_brackets {
                    exclude_dates.insert(s);
                }
            } else {
                exclude_dates.insert(s);
            }
        }
        Self {
            date_format: trimmed_format,
            format_is_iso,
            includes: includes_set,
            exclude_weekends,
            weekend_start: weekend_start_day(weekend),
            exclude_weekdays,
            exclude_dates,
            formatted_buf: String::with_capacity(trimmed_format.len().max(16)),
            iso_buf: String::with_capacity(10),
        }
    }

    fn format_buffers(&mut self, dt: OffsetDateTime, ms: i64) {
        format_yyyy_mm_dd_into(dt.local_datetime(), &mut self.iso_buf);
        if !self.format_is_iso {
            format_dayjs_like_into(dt, ms, self.date_format, &mut self.formatted_buf);
        }
    }

    fn matches_set(&self, set: &HashSet<&str>) -> bool {
        set.contains(self.iso_buf.as_str())
            || (!self.format_is_iso && set.contains(self.formatted_buf.as_str()))
    }

    fn is_invalid(&mut self, ms: i64, local_time_zone: &LocalTimeZone) -> bool {
        let Some(dt) = instant_to_local(ms, local_time_zone) else {
            return false;
        };
        let mut formatted = false;
        if !self.includes.is_empty() {
            self.format_buffers(dt, ms);
            formatted = true;
            if self.matches_set(&self.includes) {
                return false;
            }
        }
        let iso_weekday = dt.weekday().number_from_monday();
        if self.exclude_weekends
            && (iso_weekday == self.weekend_start || iso_weekday == self.weekend_start + 1)
        {
            return true;
        }
        if self.exclude_weekdays[(iso_weekday - 1) as usize] {
            return true;
        }
        if !self.exclude_dates.is_empty() {
            if !formatted {
                self.format_buffers(dt, ms);
            }
            return self.matches_set(&self.exclude_dates);
        }
        false
    }
}

fn start_of_day_ms(ms: i64, local_time_zone: &LocalTimeZone) -> Option<i64> {
    let date = instant_to_local(ms, local_time_zone)?.date();
    Some(
        local_time_zone
            .resolve_local(date.at_midnight())?
            .timestamp_millis(),
    )
}

fn add_local_days_ms(ms: i64, days: i64, local_time_zone: &LocalTimeZone) -> Option<i64> {
    let local = instant_to_local(ms, local_time_zone)?.local_datetime();
    Some(
        local_time_zone
            .resolve_local(local.checked_add_days(days)?)?
            .timestamp_millis(),
    )
}

fn end_of_day_ms(ms: i64, local_time_zone: &LocalTimeZone) -> Option<i64> {
    let start = start_of_day_ms(ms, local_time_zone)?;
    add_local_days_ms(start, 1, local_time_zone)?.checked_sub(1)
}

fn absolute_millis_between(a: i64, b: i64) -> i128 {
    (i128::from(a) - i128::from(b)).abs()
}

fn scale_time(ms: i64, min_ms: i64, max_ms: i64, range: f64) -> f64 {
    if max_ms <= min_ms {
        // D3 scaleTime returns the midpoint of the range for degenerate domains.
        // This matters for fixtures where parsing fails and `startTime == endTime` (width=0).
        return (range / 2.0).round();
    }
    let elapsed = i128::from(ms) - i128::from(min_ms);
    let span = i128::from(max_ms) - i128::from(min_ms);
    let t = elapsed as f64 / span as f64;
    (t * range).round()
}

#[derive(Default)]
struct GanttCategories<'a> {
    indexes: HashMap<&'a str, usize>,
    counts: Vec<(&'a str, i64)>,
    row_count: usize,
}

impl<'a> GanttCategories<'a> {
    fn from_tasks(tasks: &'a [GanttRenderTask]) -> Self {
        let mut categories = Self::default();
        for task in tasks.iter().filter(|task| !task.vert) {
            let name = task.task_type.as_str();
            let index = *categories.indexes.entry(name).or_insert_with(|| {
                let index = categories.counts.len();
                categories.counts.push((name, 0));
                index
            });
            categories.counts[index].1 += 1;
            categories.row_count += 1;
        }
        categories
    }
}

fn sorting_work_units(count: usize) -> usize {
    let passes = (usize::BITS - count.saturating_sub(1).leading_zeros()) as usize;
    count.saturating_mul(passes)
}

fn get_max_intersections(
    tasks: &mut [GanttRenderTask],
    section: &mut [usize],
    order_offset: i64,
    work_meter: &OperationWorkMeter,
) -> Result<i64> {
    const BATCH_WORK_UNITS: usize = 64;
    work_meter.charge(
        section
            .len()
            .saturating_add(sorting_work_units(section.len())),
    )?;
    let heap_pair_work = 2 * (section.len().max(1).ilog2() as usize + 1);
    section.sort_by(|&a, &b| {
        let ta = tasks[a].start_ms;
        let tb = tasks[b].start_ms;
        ta.cmp(&tb)
            .then_with(|| tasks[a].order.cmp(&tasks[b].order))
    });

    let mut active = BinaryHeap::<Reverse<(i64, usize)>>::new();
    let mut available = BinaryHeap::<Reverse<usize>>::new();
    let mut lane_count = 0usize;
    let mut pending_work = 0;
    let mut account_heap_pair = || -> Result<()> {
        pending_work += heap_pair_work;
        if pending_work >= BATCH_WORK_UNITS {
            work_meter.charge(pending_work)?;
            pending_work = 0;
        }
        Ok(())
    };
    for &idx in section.iter() {
        let task = &mut tasks[idx];
        while let Some(&Reverse((_, lane))) = active
            .peek()
            .filter(|Reverse((end, _))| *end <= task.start_ms)
        {
            account_heap_pair()?;
            active.pop();
            available.push(Reverse(lane));
        }
        account_heap_pair()?;
        let lane = available.pop().map_or_else(
            || {
                let lane = lane_count;
                lane_count += 1;
                lane
            },
            |Reverse(lane)| lane,
        );
        task.order = lane as i64 + order_offset;
        active.push(Reverse((task.end_ms, lane)));
    }
    work_meter.charge(pending_work)?;
    Ok(lane_count.saturating_sub(1) as i64)
}

fn tick_step(start: f64, stop: f64, count: f64) -> i64 {
    if !start.is_finite() || !stop.is_finite() || !count.is_finite() || count <= 0.0 {
        return 1;
    }
    let span = (stop - start).abs();
    if span <= 0.0 {
        return 1;
    }
    let step0 = span / count;
    let power = 10f64.powf(step0.log10().floor());
    let error = step0 / power;
    let factor = if error >= 7.5 {
        10.0
    } else if error >= 3.5 {
        5.0
    } else if error >= 1.5 {
        2.0
    } else {
        1.0
    };
    (factor * power).round().max(1.0) as i64
}

fn auto_tick_interval(min_ms: i64, max_ms: i64) -> (i64, &'static str) {
    // Matches the shape of d3-time's default tick interval selection (used by Mermaid when no
    // custom tickInterval is specified). The key properties we need for SVG DOM parity are:
    // - choosing from the same "nice" interval set (e.g. 1h/3h/6h/12h, not 2h)
    // - aligning ticks to interval boundaries (handled in build_ticks)
    const TARGET_TICKS: f64 = 10.0;
    const MS: f64 = 1.0;
    const SEC: f64 = 1_000.0;
    const MIN: f64 = 60_000.0;
    const HOUR: f64 = 3_600_000.0;
    const DAY: f64 = MS_PER_DAY as f64;
    const WEEK: f64 = (MS_PER_DAY * 7) as f64;
    const MONTH: f64 = (MS_PER_DAY * 30) as f64;
    const YEAR: f64 = (MS_PER_DAY * 365) as f64;

    let span_ms = absolute_millis_between(max_ms, min_ms).max(1) as f64;
    let target = span_ms / TARGET_TICKS;

    let mut intervals: Vec<(f64, i64, &'static str)> = Vec::new();
    for (every, unit_ms) in [
        (1, MS),
        (2, MS),
        (5, MS),
        (10, MS),
        (20, MS),
        (50, MS),
        (100, MS),
        (200, MS),
        (500, MS),
    ] {
        intervals.push((unit_ms * every as f64, every, "millisecond"));
    }
    for (every, unit_ms, unit) in [
        (1, SEC, "second"),
        (5, SEC, "second"),
        (15, SEC, "second"),
        (30, SEC, "second"),
        (1, MIN, "minute"),
        (5, MIN, "minute"),
        (15, MIN, "minute"),
        (30, MIN, "minute"),
        (1, HOUR, "hour"),
        (3, HOUR, "hour"),
        (6, HOUR, "hour"),
        (12, HOUR, "hour"),
        (1, DAY, "day"),
        (2, DAY, "day"),
        (1, WEEK, "week"),
        (1, MONTH, "month"),
        (3, MONTH, "month"),
        (1, YEAR, "year"),
    ] {
        intervals.push((unit_ms * (every as f64), every, unit));
    }
    intervals.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let mut i = 0usize;
    while i < intervals.len() && intervals[i].0 < target {
        i += 1;
    }

    if i == 0 {
        let (_dur, every, unit) = intervals[0];
        return (every, unit);
    }

    if i >= intervals.len() {
        let years = tick_step(min_ms as f64 / YEAR, max_ms as f64 / YEAR, TARGET_TICKS);
        return (years, "year");
    }

    let (d0, e0, u0) = intervals[i - 1];
    let (d1, e1, u1) = intervals[i];
    if target / d0 < d1 / target {
        (e0, u0)
    } else {
        (e1, u1)
    }
}

fn parse_tick_interval(s: &str) -> Option<(i64, &str)> {
    let s = s.trim();
    let mut num = String::new();
    let mut idx = 0;
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            num.push(ch);
            idx += 1;
        } else {
            break;
        }
    }
    let every = num.parse::<i64>().ok()?;
    if every <= 0 {
        return None;
    }
    let unit = &s[idx..];
    match unit {
        "millisecond" | "second" | "minute" | "hour" | "day" | "week" | "month" => {
            Some((every, unit))
        }
        _ => None,
    }
}

fn add_interval(ms: i64, every: i64, unit: &str, local_time_zone: &LocalTimeZone) -> Option<i64> {
    let elapsed_millis = match unit {
        "millisecond" => Some(every),
        "second" => every.checked_mul(1_000),
        "minute" => every.checked_mul(60_000),
        "hour" => every.checked_mul(3_600_000),
        _ => None,
    };
    if let Some(elapsed_millis) = elapsed_millis {
        return ms.checked_add(elapsed_millis);
    }

    let local = instant_to_local(ms, local_time_zone)?.local_datetime();
    let next = match unit {
        "day" => local.checked_add_days(every)?,
        "week" => local.checked_add_days(every.checked_mul(7)?)?,
        "month" => local.checked_add_months(every)?,
        "year" => local.checked_add_years(every)?,
        _ => return None,
    };
    Some(local_time_zone.resolve_local(next)?.timestamp_millis())
}

fn weekday_from_str(s: &str) -> Option<Weekday> {
    match s.trim().to_ascii_lowercase().as_str() {
        "monday" => Some(Weekday::Monday),
        "tuesday" => Some(Weekday::Tuesday),
        "wednesday" => Some(Weekday::Wednesday),
        "thursday" => Some(Weekday::Thursday),
        "friday" => Some(Weekday::Friday),
        "saturday" => Some(Weekday::Saturday),
        "sunday" => Some(Weekday::Sunday),
        _ => None,
    }
}

fn civil_with_time(date: CivilDate, time: CivilDateTime) -> Option<CivilDateTime> {
    date.at_hms_milli(
        time.hour(),
        time.minute(),
        time.second(),
        time.millisecond(),
    )
}

#[derive(Clone, Copy)]
struct ElapsedTickState {
    lower_millis: i64,
    field: i64,
}

fn floor_elapsed_tick_with(
    mut candidate: i64,
    every: i64,
    state_at: &mut impl FnMut(i64) -> Option<ElapsedTickState>,
    work_meter: &OperationWorkMeter,
) -> Result<Option<i64>> {
    // timeInterval.filter floors first, then checks the field at the resulting instant. A DST
    // transition can change the local field during that floor, so checking only before it differs.
    loop {
        work_meter.charge(1)?;
        let Some(state) = state_at(candidate) else {
            return Ok(None);
        };
        let Some(floor) = candidate.checked_sub(state.lower_millis) else {
            return Ok(None);
        };
        let Some(state) = state_at(floor) else {
            return Ok(None);
        };
        if state.field.rem_euclid(every) == 0 {
            return Ok(Some(floor));
        }
        let Some(before) = floor.checked_sub(1) else {
            return Ok(None);
        };
        candidate = before;
    }
}

fn offset_elapsed_tick_with(
    mut candidate: i64,
    every: i64,
    unit_millis: i64,
    state_at: &mut impl FnMut(i64) -> Option<ElapsedTickState>,
    work_meter: &OperationWorkMeter,
) -> Result<Option<i64>> {
    loop {
        work_meter.charge(1)?;
        let Some(next) = candidate.checked_add(unit_millis) else {
            return Ok(None);
        };
        candidate = next;
        let Some(state) = state_at(candidate) else {
            return Ok(None);
        };
        if state.field.rem_euclid(every) == 0 {
            return Ok(Some(candidate));
        }
    }
}

fn ceil_elapsed_tick_start_with(
    min_ms: i64,
    every: i64,
    unit_millis: i64,
    mut state_at: impl FnMut(i64) -> Option<ElapsedTickState>,
    work_meter: &OperationWorkMeter,
) -> Result<Option<i64>> {
    let every = every.max(1);
    let Some(before) = min_ms.checked_sub(1) else {
        return Ok(None);
    };
    // Match D3's ceil: floor(start - 1), offset by one filtered interval, then floor again.
    let Some(floor) = floor_elapsed_tick_with(before, every, &mut state_at, work_meter)? else {
        return Ok(None);
    };
    let Some(next) =
        offset_elapsed_tick_with(floor, every, unit_millis, &mut state_at, work_meter)?
    else {
        return Ok(None);
    };
    floor_elapsed_tick_with(next, every, &mut state_at, work_meter)
}

fn elapsed_tick_state(
    ms: i64,
    unit: &str,
    local_time_zone: &LocalTimeZone,
) -> Option<ElapsedTickState> {
    let datetime = instant_to_local(ms, local_time_zone)?;
    let local = datetime.local_datetime();
    match unit {
        "second" => Some(ElapsedTickState {
            lower_millis: i64::from(local.millisecond()),
            // d3-time's second interval uses getUTCSeconds(), including in local-time axes.
            field: i64::from(datetime.utc_datetime().second()),
        }),
        "minute" => Some(ElapsedTickState {
            lower_millis: i64::from(local.second()) * 1_000 + i64::from(local.millisecond()),
            field: i64::from(local.minute()),
        }),
        "hour" => Some(ElapsedTickState {
            lower_millis: i64::from(local.minute()) * 60_000
                + i64::from(local.second()) * 1_000
                + i64::from(local.millisecond()),
            field: i64::from(local.hour()),
        }),
        _ => None,
    }
}

fn ceil_tick_start(
    min_ms: i64,
    every: i64,
    unit: &str,
    week_start: Option<&str>,
    local_time_zone: &LocalTimeZone,
    work_meter: &OperationWorkMeter,
) -> Result<Option<i64>> {
    if let Some(unit_millis) = match unit {
        "second" => Some(1_000),
        "minute" => Some(60_000),
        "hour" => Some(3_600_000),
        _ => None,
    } {
        return ceil_elapsed_tick_start_with(
            min_ms,
            every,
            unit_millis,
            |ms| elapsed_tick_state(ms, unit, local_time_zone),
            work_meter,
        );
    }

    let Some(mut candidate) =
        ceil_calendar_tick_start(min_ms, every, unit, week_start, local_time_zone)
    else {
        return Ok(None);
    };
    if unit == "month" && every > 1 {
        // timeMonth.every(e) filters getMonth(), a zero-based field that resets each year.
        loop {
            work_meter.charge(1)?;
            let Some(local) = instant_to_local(candidate, local_time_zone) else {
                return Ok(None);
            };
            if i64::from(local.local_datetime().month0()).rem_euclid(every) == 0 {
                break;
            }
            let Some(next) = add_interval(candidate, 1, "month", local_time_zone)
                .and_then(|next| start_of_day_ms(next, local_time_zone))
            else {
                return Ok(None);
            };
            candidate = next;
        }
    }
    Ok(Some(candidate))
}

fn ceil_calendar_tick_start(
    min_ms: i64,
    every: i64,
    unit: &str,
    week_start: Option<&str>,
    local_time_zone: &LocalTimeZone,
) -> Option<i64> {
    let start = match unit {
        "millisecond" => {
            let e = every.max(1);
            // D3's `millisecond.every(e)` aligns using `Math.floor(date / e) * e`, and `range`
            // starts at `ceil(start)`. Use Euclidean division so negative timestamps match D3.
            let r = min_ms.rem_euclid(e);
            let aligned = if r == 0 {
                min_ms
            } else {
                min_ms.checked_add(e.checked_sub(r)?)?
            };
            return Some(aligned);
        }
        "day" => {
            let local = instant_to_local(min_ms, local_time_zone)?.local_datetime();
            let mut cur = local.date().at_midnight();
            if cur < local {
                cur = cur.checked_add_days(1)?;
            }
            let e = every.max(1);
            while i64::from(cur.day0()).rem_euclid(e) != 0 {
                cur = cur.checked_add_days(1)?;
            }
            cur
        }
        "week" => {
            let local = instant_to_local(min_ms, local_time_zone)?.local_datetime();
            let epoch = CivilDate::new(1970, 1, 4)?; // Sunday
            let start = week_start
                .and_then(weekday_from_str)
                .unwrap_or(Weekday::Sunday);

            let mut d = local.date();
            let cur_wd = i64::from(d.weekday().number_from_sunday() - 1);
            let start_wd = i64::from(start.number_from_sunday() - 1);
            let delta = (cur_wd - start_wd).rem_euclid(7);
            d = d.checked_sub_days(delta)?;
            let mut cur = d.at_midnight();
            if cur < local {
                cur = cur.checked_add_days(7)?;
            }

            let e = every.max(1);
            if e > 1 {
                let mut ws = cur.date();
                let weeks = ws.days_since(epoch).div_euclid(7);
                let rem = weeks.rem_euclid(e);
                if rem != 0 {
                    let delta_days = e.checked_sub(rem)?.checked_mul(7)?;
                    ws = ws.checked_add_days(delta_days)?;
                }
                cur = ws.at_midnight();
            }
            cur
        }
        "month" => {
            let local = instant_to_local(min_ms, local_time_zone)?.local_datetime();
            let mut cur = CivilDate::new(local.year(), local.month(), 1)?.at_midnight();
            if cur < local {
                cur = cur.checked_add_months(1)?;
            }
            cur
        }
        "year" => {
            let local = instant_to_local(min_ms, local_time_zone)?.local_datetime();
            let mut y = i64::from(local.year());
            let initial_year: i32 = y.try_into().ok()?;
            let mut cur = CivilDate::new(initial_year, 1, 1)?.at_midnight();
            if cur < local {
                y = y.checked_add(1)?;
                let year: i32 = y.try_into().ok()?;
                cur = CivilDate::new(year, 1, 1)?.at_midnight();
            }
            let e = every.max(1);
            if e > 1 {
                let rem = y.rem_euclid(e);
                if rem != 0 {
                    y = y.checked_add(e.checked_sub(rem)?)?;
                    let year: i32 = y.try_into().ok()?;
                    cur = CivilDate::new(year, 1, 1)?.at_midnight();
                }
            }
            cur
        }
        _ => return None,
    };

    Some(local_time_zone.resolve_local(start)?.timestamp_millis())
}

fn add_d3_time_day_every(
    ms: i64,
    every: i64,
    local_time_zone: &LocalTimeZone,
    work_meter: &OperationWorkMeter,
) -> Result<Option<i64>> {
    let Some(local) = instant_to_local(ms, local_time_zone).map(|time| time.local_datetime())
    else {
        return Ok(None);
    };

    let e = every.max(1);
    if e <= 1 {
        return Ok(add_interval(ms, 1, "day", local_time_zone));
    }

    // D3's `timeDay.every(e)` uses a filtered interval based on `(date.getDate() - 1) % e`.
    // This means the modulus resets at month boundaries, and the "next tick" is not simply
    // `+e days` for months with non-multiple-of-e lengths.
    let mut next_date = local.date();
    loop {
        work_meter.charge(1)?;
        let Some(candidate) = next_date.checked_add_days(1) else {
            return Ok(None);
        };
        next_date = candidate;
        if i64::from(next_date.day0()).rem_euclid(e) == 0 {
            break;
        }
    }
    Ok(civil_with_time(next_date, local)
        .and_then(|next| local_time_zone.resolve_local(next))
        .map(|next| next.timestamp_millis()))
}

fn axis_format_to_strftime(axis_format: &str, date_format: &str, cfg_axis_format: &str) -> String {
    if !axis_format.trim().is_empty() {
        // Mermaid preserves any leading/trailing whitespace in `axisFormat` (it is treated as
        // literal text by d3-time-format). Keep the raw string for DOM parity.
        return axis_format.to_string();
    }
    if date_format.trim() == "D" {
        return "%d".to_string();
    }
    if !cfg_axis_format.trim().is_empty() {
        return cfg_axis_format.to_string();
    }
    "%Y-%m-%d".to_string()
}

fn write_d3_padded(out: &mut String, value: i64, fill: Option<char>, width: usize) {
    if value < 0 {
        out.push('-');
    }
    let absolute = value.unsigned_abs();
    let digits = if absolute == 0 {
        1
    } else {
        absolute.ilog10() as usize + 1
    };
    if let Some(fill) = fill {
        for _ in 0..width.saturating_sub(digits) {
            out.push(fill);
        }
    }
    let _ = write!(out, "{absolute}");
}

fn d3_week_number(date: CivilDate, week_start: Weekday) -> u32 {
    let january_first = CivilDate::new(date.year(), 1, 1).expect("January 1 is always valid");
    let january_index = january_first.weekday().number_from_sunday() - 1;
    let start_index = week_start.number_from_sunday() - 1;
    let first_start = (i64::from(start_index) - i64::from(january_index)).rem_euclid(7) as u32;
    let ordinal0 = date.ordinal() - 1;
    if ordinal0 < first_start {
        0
    } else {
        1 + (ordinal0 - first_start) / 7
    }
}

fn format_axis_tick_label(datetime: OffsetDateTime, axis_format: &str) -> String {
    let mut out = String::new();
    format_axis_tick_label_into(datetime, datetime.local_datetime(), axis_format, &mut out);
    out
}

fn format_axis_tick_label_into(
    datetime: OffsetDateTime,
    local: CivilDateTime,
    axis_format: &str,
    out: &mut String,
) {
    let mut it = axis_format.chars().peekable();

    while let Some(ch) = it.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }

        let Some(next) = it.next() else {
            // d3-time-format drops an incomplete trailing directive.
            break;
        };

        let (fill, directive) = if matches!(next, '-' | '_' | '0') {
            let Some(directive) = it.next() else {
                break;
            };
            (
                match next {
                    '-' => None,
                    '_' => Some(' '),
                    _ => Some('0'),
                },
                directive,
            )
        } else {
            (Some(if next == 'e' { ' ' } else { '0' }), next)
        };

        match directive {
            'a' => out.push_str(local.weekday().short_name()),
            'A' => out.push_str(local.weekday().full_name()),
            'b' => out.push_str(month_name_short(local.month())),
            'B' => out.push_str(month_name_long(local.month())),
            'c' => format_axis_tick_label_into(datetime, local, "%x, %X", out),
            'd' | 'e' => write_d3_padded(out, i64::from(local.day()), fill, 2),
            'f' => {
                write_d3_padded(out, i64::from(local.millisecond()), fill, 3);
                out.push_str("000");
            }
            'g' => write_d3_padded(out, local.date().iso_week().year() % 100, fill, 2),
            'G' => write_d3_padded(out, local.date().iso_week().year() % 10_000, fill, 4),
            'H' => write_d3_padded(out, i64::from(local.hour()), fill, 2),
            'I' => {
                let hour = local.hour() % 12;
                write_d3_padded(out, i64::from(if hour == 0 { 12 } else { hour }), fill, 2);
            }
            'j' => write_d3_padded(out, i64::from(local.date().ordinal()), fill, 3),
            'L' => write_d3_padded(out, i64::from(local.millisecond()), fill, 3),
            'm' => write_d3_padded(out, i64::from(local.month()), fill, 2),
            'M' => write_d3_padded(out, i64::from(local.minute()), fill, 2),
            'p' => out.push_str(if local.hour() >= 12 { "PM" } else { "AM" }),
            'q' => {
                let _ = write!(out, "{}", (local.month0() / 3) + 1);
            }
            'Q' => {
                let _ = write!(out, "{}", datetime.timestamp_millis());
            }
            's' => {
                let _ = write!(out, "{}", datetime.timestamp_seconds());
            }
            'S' => write_d3_padded(out, i64::from(local.second()), fill, 2),
            'u' => {
                let _ = write!(out, "{}", local.weekday().number_from_monday());
            }
            'U' => write_d3_padded(
                out,
                i64::from(d3_week_number(local.date(), Weekday::Sunday)),
                fill,
                2,
            ),
            'V' => write_d3_padded(out, i64::from(local.date().iso_week().week()), fill, 2),
            'w' => {
                let _ = write!(out, "{}", local.weekday().number_from_sunday() - 1);
            }
            'W' => write_d3_padded(
                out,
                i64::from(d3_week_number(local.date(), Weekday::Monday)),
                fill,
                2,
            ),
            'x' => format_axis_tick_label_into(datetime, local, "%-m/%-d/%Y", out),
            'X' => format_axis_tick_label_into(datetime, local, "%-I:%M:%S %p", out),
            'y' => write_d3_padded(out, i64::from(local.year()) % 100, fill, 2),
            'Y' => write_d3_padded(out, i64::from(local.year()) % 10_000, fill, 4),
            'Z' => {
                let seconds = datetime.offset().seconds();
                let sign = if seconds < 0 { '-' } else { '+' };
                let minutes = seconds.unsigned_abs() / 60;
                let _ = write!(out, "{sign}{:02}{:02}", minutes / 60, minutes % 60);
            }
            '%' => out.push('%'),
            // d3-time-format emits the unknown directive character without the leading `%`.
            unknown => out.push(unknown),
        }
    }
}

struct GanttTickRequest<'a> {
    min_ms: i64,
    max_ms: i64,
    range: f64,
    left_padding: f64,
    axis_format: &'a str,
    tick_interval: Option<&'a str>,
    week_start: Option<&'a str>,
    local_time_zone: &'a LocalTimeZone,
    work_meter: &'a OperationWorkMeter,
}

fn build_ticks(request: GanttTickRequest<'_>) -> Result<Vec<GanttAxisTickLayout>> {
    let GanttTickRequest {
        min_ms,
        max_ms,
        range,
        left_padding,
        axis_format,
        tick_interval,
        week_start,
        local_time_zone,
        work_meter,
    } = request;
    const MAX_TICK_COUNT: f64 = 10_000.0;

    fn estimate_ticks(min_ms: i64, max_ms: i64, every: i64, unit: &str) -> f64 {
        if every <= 0 || min_ms > max_ms {
            return f64::INFINITY;
        }

        let time_diff_ms = absolute_millis_between(max_ms, min_ms).max(1) as f64;
        let interval_ms = match unit {
            "millisecond" => every as f64,
            "second" => (every as f64) * 1_000.0,
            "minute" => (every as f64) * 60_000.0,
            "hour" => (every as f64) * 3_600_000.0,
            "day" => (every as f64) * (MS_PER_DAY as f64),
            "week" => (every as f64) * (MS_PER_DAY as f64) * 7.0,
            // dayjs.duration({ month: n }).asMilliseconds() uses a fixed 30-day lattice.
            "month" => (every as f64) * (MS_PER_DAY as f64) * 30.0,
            _ => return f64::INFINITY,
        };
        if interval_ms <= 0.0 {
            return f64::INFINITY;
        }

        (time_diff_ms / interval_ms).ceil()
    }

    // Mermaid skips applying custom ticks when the interval would generate an excessive amount of
    // tick marks (it falls back to d3's automatic tick selection instead).
    let parsed = tick_interval
        .and_then(parse_tick_interval)
        .filter(|(every, unit)| estimate_ticks(min_ms, max_ms, *every, unit) <= MAX_TICK_COUNT);
    let (every, unit) = parsed.unwrap_or_else(|| auto_tick_interval(min_ms, max_ms));
    let week_start = if parsed.is_some() && unit == "week" {
        week_start
    } else {
        None
    };

    let mut ticks = Vec::new();
    let mut cur = ceil_tick_start(min_ms, every, unit, week_start, local_time_zone, work_meter)?
        .unwrap_or(min_ms);
    let can_preflight_scan = !matches!(unit, "second" | "minute" | "hour")
        || local_time_zone.fixed_offset_minutes().is_some();
    if every > 1 && cur <= max_ms && can_preflight_scan {
        // D3's filtered intervals inspect base units, even when the authored stride is huge.
        // Admit a lower bound on that scan before retaining ticks; charge actual candidates below.
        // Transition-bearing zones can floor back to the current tick and end the range early,
        // so elapsed domain spans are not a scan lower bound for those resolvers.
        let scan_units = match unit {
            "second" => (i128::from(max_ms) - i128::from(cur)) / 1_000,
            "minute" => (i128::from(max_ms) - i128::from(cur)) / 60_000,
            "hour" => (i128::from(max_ms) - i128::from(cur)) / 3_600_000,
            "day" | "month" => {
                match (
                    instant_to_local(cur, local_time_zone),
                    instant_to_local(max_ms, local_time_zone),
                ) {
                    (Some(first), Some(last)) => {
                        let first = first.local_datetime();
                        let last = last.local_datetime();
                        if unit == "day" {
                            i128::from(last.date().days_since(first.date()).max(0))
                        } else {
                            (i128::from(last.year()) - i128::from(first.year())) * 12
                                + i128::from(last.month0())
                                - i128::from(first.month0())
                        }
                    }
                    _ => 0,
                }
            }
            _ => 0,
        };
        let scan_units =
            usize::try_from(scan_units.max(0)).map_err(|_| work_meter.arithmetic_overflow())?;
        work_meter.preflight(scan_units)?;
    }
    while cur <= max_ms {
        work_meter.charge(1)?;
        let x = scale_time(cur, min_ms, max_ms, range) + left_padding;
        let label = instant_to_local(cur, local_time_zone)
            .map(|datetime| format_axis_tick_label(datetime, axis_format))
            .unwrap_or_default();
        ticks.push(GanttAxisTickLayout {
            time_ms: cur,
            x,
            label,
        });
        let next = match unit {
            "day" if every > 1 => add_d3_time_day_every(cur, every, local_time_zone, work_meter)?,
            "second" | "minute" | "hour" if every > 1 => {
                let unit_millis = match unit {
                    "second" => 1_000,
                    "minute" => 60_000,
                    _ => 3_600_000,
                };
                let mut state_at = |ms| elapsed_tick_state(ms, unit, local_time_zone);
                // timeInterval.range offsets the filtered interval, then floors the result.
                match offset_elapsed_tick_with(cur, every, unit_millis, &mut state_at, work_meter)?
                {
                    Some(next) => floor_elapsed_tick_with(next, every, &mut state_at, work_meter)?,
                    None => None,
                }
            }
            "month" if every > 1 => {
                // Advance just past this boundary so the same month-field ceil finds the next.
                match cur.checked_add(1) {
                    Some(after) => ceil_tick_start(
                        after,
                        every,
                        unit,
                        week_start,
                        local_time_zone,
                        work_meter,
                    )?,
                    None => None,
                }
            }
            _ => add_interval(cur, every, unit, local_time_zone),
        };
        let Some(next) = next else {
            break;
        };
        if next <= cur {
            break;
        }
        cur = next;
    }
    Ok(ticks)
}

fn section_array_index(section: &str) -> Option<u32> {
    if section == "0" {
        return Some(0);
    }
    if section.is_empty()
        || section.starts_with('0')
        || !section.as_bytes().iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    section
        .parse::<u32>()
        .ok()
        .filter(|index| *index < u32::MAX)
}

fn supports_exclude_range(min_ms: i64, max_ms: i64, local_time_zone: &LocalTimeZone) -> bool {
    let Some(start) = instant_to_local(min_ms, local_time_zone) else {
        return false;
    };
    let Some(end) = instant_to_local(max_ms, local_time_zone) else {
        return false;
    };
    // A truncated Day.js year difference exceeds five at the sixth calendar anniversary.
    start
        .local_datetime()
        .checked_add_years(6)
        .is_none_or(|anniversary| end.local_datetime() < anniversary)
}

/// Mirrors JavaScript remainder stringification for Mermaid's generated Gantt class names.
///
/// In particular, `index % 0` is `NaN` in JavaScript rather than a thrown division error. The
/// class suffix is observable in Mermaid SVG, so preserve that behavior at the language boundary
/// instead of relying on Rust's integer remainder operator at every call site.
fn gantt_section_class_suffix(index: Option<usize>, number_section_styles: i64) -> String {
    let Some(index) = index else {
        return "0".to_string();
    };
    if number_section_styles == 0 {
        return "NaN".to_string();
    }
    ((index as i64) % number_section_styles).to_string()
}

/// Host operation inputs used to measure and lay out a Gantt schedule.
pub struct GanttLayoutContext<'a> {
    pub text_measurer: &'a dyn TextMeasurer,
    pub container_width: f64,
    pub local_time_zone: &'a LocalTimeZone,
    pub work_meter: &'a OperationWorkMeter,
}

/// Resolves the style and lays out tasks while retaining their source occurrences.
pub fn prepare_gantt_diagram(
    model: &GanttDiagramRenderModel,
    diagram_title: Option<&str>,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    context: GanttLayoutContext<'_>,
) -> Result<(GanttDiagramLayout, GanttStyle, Vec<usize>)> {
    let mut style = GanttStyle::resolve(config, native);
    let (layout, task_source_indices) = layout_gantt_diagram_typed(
        model,
        diagram_title,
        config,
        &style,
        context.text_measurer,
        context.container_width,
        context.local_time_zone,
        context.work_meter,
    )?;
    style.fit_axis_labels(
        &layout.bottom_ticks,
        context.text_measurer,
        context.work_meter,
    )?;
    Ok((layout, style, task_source_indices))
}

#[allow(
    clippy::too_many_arguments,
    reason = "Keep the family layout inputs and shared operation budget explicit"
)]
fn layout_gantt_diagram_typed(
    model: &GanttDiagramRenderModel,
    diagram_title: Option<&str>,
    config: &dyn ConfigLookup,
    style: &GanttStyle,
    text_measurer: &dyn TextMeasurer,
    container_width: f64,
    local_time_zone: &merman_model::time::LocalTimeZone,
    work_meter: &OperationWorkMeter,
) -> Result<(GanttDiagramLayout, Vec<usize>)> {
    work_meter.charge(model.tasks.len())?;
    let categories = GanttCategories::from_tasks(&model.tasks);
    let title = model.title.as_deref().or(diagram_title).map(str::to_owned);

    let gantt_cfg = gantt_section_or_root(config);
    let bar_gap = cfg_f64(gantt_cfg, &["barGap"]).unwrap_or(4.0);
    let bar_height = cfg_f64(gantt_cfg, &["barHeight"]).unwrap_or(20.0);
    let top_padding = cfg_f64(gantt_cfg, &["topPadding"]).unwrap_or(50.0);
    let left_padding = cfg_f64(gantt_cfg, &["leftPadding"]).unwrap_or(75.0);
    let right_padding = cfg_f64(gantt_cfg, &["rightPadding"]).unwrap_or(75.0);
    let grid_line_start_padding = cfg_f64(gantt_cfg, &["gridLineStartPadding"]).unwrap_or(35.0);
    let title_top_margin = cfg_f64(gantt_cfg, &["titleTopMargin"]).unwrap_or(25.0);
    let font_size = style.css_binding().task_font_size.measurement_px();
    let section_font_size = style.css_binding().section_font_size.measurement_px();
    // Mermaid's baseline arithmetic uses the numeric option even when an invalid
    // negative font-size attribute inherits a different used size for its glyphs.
    let baseline_font_size = style
        .native()
        .and_then(|native| native.task_font_size)
        .unwrap_or_else(|| cfg_f64(gantt_cfg, &["fontSize"]).unwrap_or(11.0));
    let number_section_styles = gantt_cfg
        .get("numberSectionStyles")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(4);

    let cfg_display_mode = gantt_cfg
        .get("displayMode")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let cfg_top_axis = cfg_bool(gantt_cfg, &["topAxis"]).unwrap_or(false);
    let cfg_axis_format = gantt_cfg
        .get("axisFormat")
        .and_then(|v| v.as_str())
        .unwrap_or("%Y-%m-%d");

    let container_width = if container_width.is_finite() && container_width > 0.0 {
        container_width
    } else {
        DEFAULT_CONTAINER_WIDTH
    };
    let width = gantt_cfg
        .get("useWidth")
        .and_then(|v| v.as_f64())
        .unwrap_or(container_width);
    let gap = bar_height + bar_gap;

    let is_compact = model.display_mode == "compact" || cfg_display_mode == "compact";
    let mut tasks_view: Cow<'_, [GanttRenderTask]> = if is_compact {
        Cow::Owned(model.tasks.clone())
    } else {
        Cow::Borrowed(model.tasks.as_slice())
    };

    let category_key = |section: &str| match section_array_index(section) {
        Some(index) => (false, index),
        None => (true, 0),
    };
    let category_heights: Vec<(String, i64)> = if is_compact {
        let compact_tasks = tasks_view.to_mut();
        work_meter.charge(compact_tasks.len())?;
        let mut heights = Vec::new();
        let mut section_order: Vec<String> = Vec::new();
        let mut section_map: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, t) in compact_tasks.iter().enumerate() {
            if t.vert {
                continue;
            }
            match section_map.entry(t.section.clone()) {
                Entry::Occupied(mut entry) => entry.get_mut().push(idx),
                Entry::Vacant(entry) => {
                    section_order.push(entry.key().clone());
                    entry.insert(vec![idx]);
                }
            }
        }
        // Object.keys enumerates canonical array indices numerically, then other keys in
        // insertion order. The stable sort preserves the latter without reordering semantics.
        work_meter.charge(sorting_work_units(section_order.len()))?;
        section_order.sort_by_key(|section| category_key(section));

        let mut order_offset: i64 = 0;
        for sec in section_order {
            let mut indexes = section_map.remove(&sec).unwrap_or_default();
            let max_i =
                get_max_intersections(compact_tasks, &mut indexes, order_offset, work_meter)?;
            let height = max_i + 1;
            order_offset += height;
            heights.push((sec, height));
        }
        heights
    } else {
        work_meter.charge(sorting_work_units(categories.counts.len()))?;
        let mut heights: Vec<_> = categories
            .counts
            .iter()
            .map(|&(name, count)| (name.to_owned(), count))
            .collect();
        heights.sort_by_key(|(section, _)| category_key(section));
        heights
    };

    let rows_height = if is_compact {
        category_heights
            .iter()
            .map(|(_, rows)| *rows as f64 * gap)
            .sum()
    } else {
        categories.row_count as f64 * gap
    };
    let native = style.native();
    let (height, grid_line_start_padding) =
        if native.is_some() && tasks_view.iter().any(|task| task.vert) {
            // A marker-only chart still needs a plot band. Keep late grid starts
            // within that band so the date marker has at least one bar's depth.
            let marker_depth = bar_height.max(1.0);
            let plot_bottom = top_padding + rows_height.max(marker_depth);
            (
                plot_bottom + top_padding,
                grid_line_start_padding.min(plot_bottom - marker_depth),
            )
        } else {
            (2.0 * top_padding + rows_height, grid_line_start_padding)
        };
    let plot_bottom = height - top_padding;
    let mut bounds = Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: width,
        max_y: height,
    };

    let has_tasks = !tasks_view.is_empty();
    let (min_ms, max_ms) = if has_tasks {
        let min_ms = tasks_view.iter().map(|t| t.start_ms).min().unwrap_or(0);
        let max_ms = tasks_view.iter().map(|t| t.end_ms).max().unwrap_or(min_ms);
        (min_ms, max_ms)
    } else {
        (0, 0)
    };
    let range = (width - left_padding - right_padding).max(1.0);
    let has_excludes_layer = has_tasks
        && (!model.excludes.is_empty() || !model.includes.is_empty())
        && supports_exclude_range(min_ms, max_ms, local_time_zone);

    // Sort by start time for rendering while retaining the source semantic occurrence. Theme
    // selectors are resolved against source order, so a render-order index is not interchangeable
    // with the semantic occurrence index.
    let mut indexed_tasks = tasks_view.iter().enumerate().collect::<Vec<_>>();
    indexed_tasks.sort_by_key(|(_, task)| task.start_ms);

    // Exclude day ranges.
    let mut excludes_layout: Vec<GanttExcludeRangeLayout> = Vec::new();
    if has_excludes_layer {
        let mut exclude_matcher = GanttExcludeMatcher::new(
            &model.date_format,
            &model.excludes,
            &model.includes,
            &model.weekend,
        );
        // Mermaid matches each calendar day at the first task's clock, then floors only geometry.
        let mut cur = min_ms;
        let mut range_start: Option<i64> = None;
        let mut range_end: Option<i64> = None;
        let mut append_range = |start_ms: i64, last_day_ms: i64| {
            let start_ms = start_of_day_ms(start_ms, local_time_zone).unwrap_or(start_ms);
            let id = format!(
                "exclude-{}",
                format_yyyy_mm_dd(start_ms, local_time_zone)
                    .unwrap_or_else(|| "invalid".to_string())
            );
            let x0 = scale_time(start_ms, min_ms, max_ms, range) + left_padding;
            let end_ms = end_of_day_ms(last_day_ms, local_time_zone).unwrap_or(last_day_ms);
            let x1 = scale_time(end_ms, min_ms, max_ms, range) + left_padding;
            excludes_layout.push(GanttExcludeRangeLayout {
                id,
                start_ms,
                end_ms,
                x: x0,
                y: grid_line_start_padding,
                width: (x1 - x0).max(0.0),
                height: (plot_bottom - grid_line_start_padding).max(0.0),
            });
        };

        while cur <= max_ms {
            work_meter.charge(1)?;
            let invalid = exclude_matcher.is_invalid(cur, local_time_zone);
            if invalid {
                if range_start.is_none() {
                    range_start = Some(cur);
                    range_end = Some(cur);
                } else {
                    range_end = Some(cur);
                }
            } else if let (Some(start_ms), Some(last_day_ms)) =
                (range_start.take(), range_end.take())
            {
                append_range(start_ms, last_day_ms);
            }
            let Some(next) = add_local_days_ms(cur, 1, local_time_zone) else {
                break;
            };
            if next <= cur {
                break;
            }
            cur = next;
        }
        // Mermaid only materializes a range when a later valid day closes it.
        // A trailing invalid range therefore remains absent from the SVG.
    }

    // Background rows.
    //
    // Mermaid draws the row rectangles by iterating the tasks in their render order (sorted by
    // `startTime`). This means the row insertion order is *not* necessarily ascending by `order`
    // (e.g. forward references can cause `order=0` to have the latest start date).
    let mut row_types = HashMap::new();
    let mut rows: Vec<GanttRowLayout> = Vec::new();
    for (_, t) in &indexed_tasks {
        let (task_type, drawn) = row_types
            .entry(t.order)
            .or_insert((t.task_type.as_str(), false));
        if t.vert || *drawn {
            continue;
        }
        *drawn = true;
        let sec_num = gantt_section_class_suffix(
            categories.indexes.get(*task_type).copied(),
            number_section_styles,
        );

        let y = t.order as f64 * gap + top_padding - 2.0;
        rows.push(GanttRowLayout {
            index: t.order,
            x: 0.0,
            y,
            width: width - right_padding / 2.0,
            height: gap,
            class: format!("section section{sec_num}"),
        });
    }

    // Tasks (bars + labels).
    // Mermaid gantt task labels inherit the diagram font family (defaulting to
    // `"trebuchet ms", verdana, arial, sans-serif`), not the axis group's `sans-serif`.
    // The family-local theme plan owns this value so measurement and terminal CSS share one
    // resolved winner.
    let mut text_style = TextStyle {
        font_family: Some(style.font_family_css().to_owned()),
        font_size,
        font_weight: None,
        font_style: None,
    };
    let native_styles = native.map(|native| {
        text_style.font_weight = Some(native.label_weight.clone());
        let clickable = TextStyle {
            font_weight: Some("bold".into()),
            ..text_style.clone()
        };
        let milestone = TextStyle {
            font_style: Some("italic".into()),
            ..text_style.clone()
        };
        let clickable_milestone = TextStyle {
            font_weight: clickable.font_weight.clone(),
            ..milestone.clone()
        };
        (clickable, milestone, clickable_milestone)
    });

    let mut tasks: Vec<GanttTaskLayout> = Vec::new();
    let task_radius = style.radius_px();
    for (_, t) in &indexed_tasks {
        let start_x = scale_time(t.start_ms, min_ms, max_ms, range);
        let end_x = scale_time(t.end_ms, min_ms, max_ms, range);
        let render_end_x = scale_time(t.render_end_ms.unwrap_or(t.end_ms), min_ms, max_ms, range);

        let mut bar_x = start_x + left_padding;
        if t.milestone {
            bar_x = start_x + left_padding + 0.5 * (end_x - start_x) - 0.5 * bar_height;
        }

        let bar_y = if t.vert {
            grid_line_start_padding
        } else {
            t.order as f64 * gap + top_padding
        };
        let bar_width = if t.milestone {
            bar_height
        } else if t.vert {
            0.08 * bar_height
        } else {
            (render_end_x - start_x).max(0.0)
        };
        let bar_height_actual = if t.vert {
            if native.is_some() {
                // End the date marker at the plot edge above the lower tick labels.
                (plot_bottom - bar_y).max(0.0)
            } else {
                rows_height + bar_height * 2.0
            }
        } else {
            bar_height
        };

        let sec_num = gantt_section_class_suffix(
            categories.indexes.get(t.task_type.as_str()).copied(),
            number_section_styles,
        );

        let task_state_class = GanttTaskBarState::from_task(t).bar_class_prefix();
        let mut task_class = format!(" {task_state_class}");
        if t.milestone {
            task_class = format!(" milestone{task_class}");
        }
        if t.vert {
            task_class = format!(" vert{task_class}");
        }
        task_class.push_str(&sec_num.to_string());
        if !t.classes.is_empty() {
            task_class.push(' ');
            task_class.push_str(&t.classes.join(" "));
        }

        let bar = GanttTaskBarLayout {
            id: t.id.clone(),
            x: bar_x,
            y: bar_y,
            width: bar_width,
            height: bar_height_actual,
            rx: task_radius,
            ry: task_radius,
            class: format!("task{task_class}"),
        };

        // Mermaid measures `textWidth` via `this.getBBox().width`, which does not include trailing
        // whitespace. Preserve the original task text for rendering, but trim it for measurement.
        let style =
            native_styles
                .as_ref()
                .map_or(&text_style, |(clickable, milestone, both)| {
                    match (
                        t.classes.iter().any(|class| class == "clickable"),
                        t.milestone,
                    ) {
                        (true, true) => both,
                        (true, false) => clickable,
                        (false, true) => milestone,
                        (false, false) => &text_style,
                    }
                });
        let text_width = text_measurer
            .measure_svg_raw_text_bbox_width_px(t.task.trim_end(), style)
            .max(0.0);

        // Mermaid uses `renderEndTime` for the X-position calculation but `endTime` for the class
        // overflow check. Mirror this quirk for DOM parity.
        let mut start_x_for_label = start_x;
        let mut end_x_for_label = render_end_x;
        if t.milestone {
            start_x_for_label += 0.5 * (end_x - start_x) - 0.5 * bar_height;
            end_x_for_label = start_x_for_label + bar_height;
        }
        let start_x_for_class = start_x;
        let end_x_for_class = if t.milestone {
            start_x + bar_height
        } else {
            end_x
        };

        let label_x = if t.vert {
            start_x + left_padding
        } else if text_width > (end_x_for_label - start_x_for_label).abs() {
            if end_x_for_label + text_width + 1.5 * left_padding > width {
                start_x_for_label + left_padding - 5.0
            } else {
                end_x_for_label + left_padding + 5.0
            }
        } else {
            (end_x_for_label - start_x_for_label) / 2.0 + start_x_for_label + left_padding
        };

        let label_y = if t.vert {
            if let Some(native) = native {
                let label = t.task.trim_end();
                work_meter.charge(label.len().max(1))?;
                let (ascent, descent) = svg_text_vertical_extents_px(
                    text_measurer,
                    label,
                    style,
                    svg_title_bbox_vertical_extents_px(style),
                );
                // The date ticks occupy the first line below the plot. Place
                // the marker caption on a separate line and include its ink.
                let baseline = plot_bottom + 3.0 + 2.0 * native.tick_size + ascent;
                bounds.min_x = bounds.min_x.min(label_x - text_width / 2.0);
                bounds.max_x = bounds.max_x.max(label_x + text_width / 2.0);
                bounds.max_y = bounds.max_y.max(baseline + descent + 1.0);
                baseline
            } else {
                grid_line_start_padding + rows_height + 60.0
            }
        } else {
            t.order as f64 * gap + bar_height / 2.0 + (baseline_font_size / 2.0 - 2.0) + top_padding
        };

        let base_classes = if t.classes.is_empty() {
            String::new()
        } else {
            format!("{} ", t.classes.join(" "))
        };

        // Mermaid checks overflow for both horizontal and vertical labels:
        // `if (textWidth > endX - startX) { ... }` (Mermaid@11.12.2 ganttRenderer.js).
        let class_overflows = text_width > (end_x_for_class - start_x_for_class).abs();
        let outside_left =
            class_overflows && (end_x_for_class + text_width + 1.5 * left_padding > width);
        let outside_right = class_overflows && !outside_left;

        let label_class = if outside_left {
            format!("{base_classes}taskTextOutsideLeft taskTextOutside{sec_num}")
        } else if outside_right {
            format!(
                "{base_classes}taskTextOutsideRight taskTextOutside{sec_num} width-{text_width}"
            )
        } else {
            format!("{base_classes}taskText taskText{sec_num} width-{text_width}")
        };

        let label = GanttTaskLabelLayout {
            id: format!("{}-text", t.id),
            text: t.task.clone(),
            font_size,
            width: text_width,
            x: label_x,
            y: label_y,
            class: label_class.trim().to_string(),
        };

        tasks.push(GanttTaskLayout {
            id: t.id.clone(),
            task: t.task.clone(),
            section: t.section.clone(),
            task_type: t.task_type.clone(),
            order: t.order,
            start_ms: t.start_ms,
            end_ms: t.end_ms,
            render_end_ms: t.render_end_ms,
            milestone: t.milestone,
            vert: t.vert,
            bar,
            label,
        });
    }

    // Section titles.
    let mut section_titles: Vec<GanttSectionTitleLayout> = Vec::new();
    let mut prev_gap: i64 = 0;
    for (idx, (sec, h)) in category_heights.iter().enumerate() {
        let lines = mermaid_html_breaks_to_newlines(sec)
            .split('\n')
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let dy_em = -((lines.len().saturating_sub(1)) as f64) / 2.0;

        let sec_num = gantt_section_class_suffix(
            categories.indexes.get(sec.as_str()).copied(),
            number_section_styles,
        );

        let y = if idx == 0 {
            (*h as f64 * gap) / 2.0 + top_padding
        } else {
            prev_gap += category_heights[idx - 1].1;
            (*h as f64 * gap) / 2.0 + prev_gap as f64 * gap + top_padding
        };

        section_titles.push(GanttSectionTitleLayout {
            section: sec.clone(),
            index: idx as i64,
            x: 10.0,
            y,
            dy_em,
            lines,
            class: format!("sectionTitle sectionTitle{sec_num}"),
        });
    }

    let axis_format =
        axis_format_to_strftime(&model.axis_format, &model.date_format, cfg_axis_format);
    let tick_interval = model
        .tick_interval
        .as_deref()
        .filter(|interval| !interval.is_empty())
        .or_else(|| {
            gantt_cfg
                .get("tickInterval")
                .and_then(|value| value.as_str())
        });
    let week_start = if model.weekday.trim().is_empty() {
        gantt_cfg.get("weekday").and_then(|v| v.as_str())
    } else {
        Some(model.weekday.as_str())
    };
    let bottom_ticks = if has_tasks {
        build_ticks(GanttTickRequest {
            min_ms,
            max_ms,
            range,
            left_padding,
            axis_format: &axis_format,
            tick_interval,
            week_start,
            local_time_zone,
            work_meter,
        })?
    } else {
        Vec::new()
    };
    let top_axis_enabled = model.top_axis || cfg_top_axis;
    let top_ticks = if has_tasks && top_axis_enabled {
        build_ticks(GanttTickRequest {
            min_ms,
            max_ms,
            range,
            left_padding,
            axis_format: &axis_format,
            tick_interval,
            week_start,
            local_time_zone,
            work_meter,
        })?
    } else {
        Vec::new()
    };

    let title_x = width / 2.0;
    let title_y = title_top_margin;
    if let (Some(native), Some(title)) = (native, title.as_deref())
        && !title.trim().is_empty()
    {
        work_meter.charge(title.len())?;
        let title_style = native.title_text_style();
        let (left, right) = text_measurer.measure_svg_title_bbox_x(title, &title_style);
        let (ascent, descent) = svg_text_vertical_extents_px(
            text_measurer,
            title,
            &title_style,
            svg_title_bbox_vertical_extents_px(&title_style),
        );
        work_meter.checkpoint(OperationPhase::Layout)?;
        bounds.min_x = bounds.min_x.min(title_x - left);
        bounds.max_x = bounds.max_x.max(title_x + right);
        bounds.min_y = bounds.min_y.min(title_y - ascent);
        bounds.max_y = bounds.max_y.max(title_y + descent);
    }

    let layout = GanttDiagramLayout {
        bounds: Some(bounds),
        width,
        height,
        left_padding,
        right_padding,
        top_padding,
        grid_line_start_padding,
        bar_height,
        bar_gap,
        title_top_margin,
        font_size,
        section_font_size,
        number_section_styles,
        display_mode: if model.display_mode.is_empty() {
            cfg_display_mode
        } else {
            model.display_mode.clone()
        },
        date_format: model.date_format.clone(),
        axis_format: model.axis_format.clone(),
        tick_interval: model.tick_interval.clone(),
        top_axis: top_axis_enabled,
        today_marker: model.today_marker.clone(),
        categories: categories
            .counts
            .into_iter()
            .map(|(name, _)| name.to_owned())
            .collect(),
        rows,
        section_titles,
        tasks,
        excludes: excludes_layout,
        has_excludes_layer,
        bottom_ticks,
        top_ticks,
        title,
        title_x,
        title_y,
    };
    let task_source_indices = indexed_tasks.into_iter().map(|(index, _)| index).collect();
    Ok((layout, task_source_indices))
}

#[cfg(test)]
mod tests {
    use super::{
        ElapsedTickState, ceil_elapsed_tick_start_with, ceil_tick_start, format_axis_tick_label,
        format_dayjs_like, layout_gantt_diagram_typed,
    };
    use merman_model::families::gantt::{GanttDiagramRenderModel, GanttRenderTask, GanttTask};
    use merman_model::time::{CivilDate, OffsetDateTime, UtcOffset};
    use merman_render_core::resources::{RenderResourcePolicy, ResourceLimitId};
    use merman_render_core::text::DeterministicTextMeasurer;

    #[test]
    fn noncompact_sections_count_rows_and_keep_first_seen_style_indexes() {
        use merman_model::family::DiagramFamilyId;
        use merman_render_core::{root_svg::RootViewportContext, svg_css::SvgId};

        let sections = ["10".to_owned(), "2".to_owned(), "02".to_owned()]
            .into_iter()
            .chain((0..600).map(|index| format!("Section {index}")))
            .collect::<Vec<_>>();
        let mut model = GanttDiagramRenderModel::default();
        for (order, section) in sections.iter().chain([&sections[0]]).enumerate() {
            model.tasks.push(GanttRenderTask {
                semantic: GanttTask {
                    id: format!("task-{order}"),
                    task: "Task".to_owned(),
                    section: section.clone(),
                    task_type: section.clone(),
                    start_ms: 0,
                    end_ms: super::MS_PER_DAY,
                    order: order as i64,
                    active: true,
                    ..Default::default()
                },
                render_end_ms: Some(super::MS_PER_DAY),
            });
        }
        let config = merman_model::presentation::PresentationConfig::empty_object();
        let style = super::GanttStyle::resolve(&config, None);
        let utc = merman_model::time::LocalTimeZone::utc();
        let meter = super::OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::interactive(),
        );
        let (layout, source_indices) = layout_gantt_diagram_typed(
            &model,
            None,
            &config,
            &style,
            &DeterministicTextMeasurer::default(),
            800.0,
            &utc,
            &meter,
        )
        .unwrap();
        assert_eq!(layout.categories, sections);
        assert_eq!(layout.rows.len(), 604);
        assert_eq!(layout.section_titles.len(), 603);
        for (title, (name, class, y)) in layout.section_titles.iter().zip([
            ("2", "sectionTitle sectionTitle1", 62.0),
            ("10", "sectionTitle sectionTitle0", 98.0),
            ("02", "sectionTitle sectionTitle2", 134.0),
        ]) {
            assert_eq!(
                (title.section.as_str(), title.class.as_str(), title.y),
                (name, class, y)
            );
        }
        for (order, row) in layout.rows.iter().enumerate() {
            let style_index = if order == 603 { 0 } else { order % 4 };
            assert_eq!(row.class, format!("section section{style_index}"));
        }
        let diagram_id = SvgId::new("gantt-numeric-sections").unwrap();
        let svg = super::render_gantt_svg(
            &layout,
            &model,
            &style,
            &source_indices,
            &config,
            super::GanttSvgContext {
                diagram_id,
                viewport: RootViewportContext::new(DiagramFamilyId::GANTT, diagram_id),
                local_time_zone: &utc,
                unix_ms: 0,
                work_meter: &meter,
            },
        )
        .unwrap();
        let doc = roxmltree::Document::parse(svg.as_str()).unwrap();
        let texts = doc.descendants().filter(|node| node.has_tag_name("text"));
        assert_eq!(
            texts
                .clone()
                .filter(|node| node
                    .attribute("class")
                    .is_some_and(|class| class.starts_with("sectionTitle ")))
                .take(3)
                .map(|node| (
                    node.attribute("class").unwrap(),
                    node.descendants()
                        .filter_map(|child| child.text())
                        .next_back()
                        .unwrap()
                ))
                .collect::<Vec<_>>(),
            [
                ("sectionTitle sectionTitle1", "2"),
                ("sectionTitle sectionTitle0", "10"),
                ("sectionTitle sectionTitle2", "02")
            ]
        );
        let label = texts
            .filter_map(|node| node.attribute("class"))
            .find(|class| class.split_whitespace().any(|token| token == "activeText1"));
        assert!(label.is_some());
    }

    fn tasks_for_lanes(
        intervals: impl IntoIterator<Item = (i64, i64, i64)>,
    ) -> Vec<GanttRenderTask> {
        intervals
            .into_iter()
            .map(|(start_ms, end_ms, order)| GanttRenderTask {
                semantic: GanttTask {
                    start_ms,
                    end_ms,
                    order,
                    ..Default::default()
                },
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn compact_lanes_reuse_the_smallest_available_id_including_touching_tasks() {
        let mut tasks = tasks_for_lanes([
            (0, 5, 4),
            (0, 9, 0),
            (0, 3, 1),
            (5, 12, 7),
            (5, 5, 6),
            (5, 10, 8),
            (9, 14, 9),
            (10, 12, 10),
            (12, 14, 11),
        ]);
        let mut section = (0..tasks.len()).collect::<Vec<_>>();
        let meter = super::OperationWorkMeter::new(RenderResourcePolicy::interactive());
        assert_eq!(
            super::get_max_intersections(&mut tasks, &mut section, 10, &meter).unwrap(),
            2
        );
        assert_eq!(
            tasks.iter().map(|task| task.order).collect::<Vec<_>>(),
            [12, 10, 11, 11, 11, 12, 10, 12, 11]
        );
    }

    #[test]
    fn compact_lanes_pack_thousands_of_overlapping_tasks_in_order() {
        const COUNT: i64 = 8_192;
        let mut tasks = tasks_for_lanes((0..COUNT).rev().map(|order| (0, 1, order)));
        let mut section = (0..tasks.len()).collect::<Vec<_>>();
        let meter = super::OperationWorkMeter::new(RenderResourcePolicy::interactive());
        assert_eq!(
            super::get_max_intersections(&mut tasks, &mut section, 20, &meter).unwrap(),
            COUNT - 1
        );
        assert!(
            tasks
                .iter()
                .zip((0..COUNT).rev())
                .all(|(task, order)| task.order == order + 20)
        );
    }

    #[test]
    fn compact_lane_meter_rejects_during_bulk_expiry_before_assigning_the_next_task() {
        const OVERLAPPING: usize = 256;
        let intervals = (0..OVERLAPPING).map(|order| (0, 1, order as i64));
        let mut tasks = tasks_for_lanes(intervals.chain([(1, 2, -1)]));
        let mut section = (0..tasks.len()).collect::<Vec<_>>();
        let count = section.len();
        let sort_work = count + super::sorting_work_units(count);
        let heap_work_per_task = 2 * (count.ilog2() as usize + 1);
        let max = sort_work + OVERLAPPING * heap_work_per_task;
        let policy = RenderResourcePolicy::interactive()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, max)
            .unwrap();
        let meter = super::OperationWorkMeter::new(policy);
        let error = super::get_max_intersections(&mut tasks, &mut section, 10, &meter).unwrap_err();
        assert!(
            matches!(error, merman_render_core::Error::ResourceLimitExceeded(details)
            if details.limit == "max_layout_work_units" && details.max == max)
        );
        assert_eq!(meter.used(), max);
        assert_eq!(tasks[OVERLAPPING - 1].order, OVERLAPPING as i64 + 9);
        assert_eq!(tasks[OVERLAPPING].order, -1);

        let meter = super::OperationWorkMeter::new(RenderResourcePolicy::interactive());
        meter.control().cancel();
        let error = super::get_max_intersections(&mut tasks, &mut section, 20, &meter).unwrap_err();
        assert!(
            matches!(error, merman_render_core::Error::Cancelled(details) if details.phase == super::OperationPhase::Layout)
        );
        assert_eq!(meter.used(), 0);
        assert_eq!(tasks[0].order, 10);
    }

    #[test]
    fn zero_section_styles_preserves_javascript_nan_class_suffix() {
        assert_eq!(super::gantt_section_class_suffix(Some(1), 0), "NaN");
        assert_eq!(super::gantt_section_class_suffix(None, 0), "0");
    }

    #[test]
    fn section_array_indices_match_object_key_order_boundaries() {
        for (section, expected) in [
            ("0", Some(0)),
            ("2", Some(2)),
            ("4294967294", Some(u32::MAX - 1)),
            ("4294967295", None),
            ("01", None),
            ("-1", None),
            ("1.0", None),
            ("", None),
        ] {
            assert_eq!(super::section_array_index(section), expected);
        }
    }

    #[test]
    fn exclusion_cutoff_uses_the_sixth_calendar_anniversary() {
        let utc = merman_model::time::LocalTimeZone::utc();
        let ms = |year, month, day| {
            OffsetDateTime::from_local(
                CivilDate::new(year, month, day).unwrap().at_midnight(),
                UtcOffset::UTC,
            )
            .unwrap()
            .timestamp_millis()
        };
        for (start, end, expected) in [
            ((2020, 1, 1), (2025, 7, 1), true),
            ((2020, 1, 1), (2025, 12, 31), true),
            ((2020, 1, 1), (2026, 1, 1), false),
            ((2020, 2, 29), (2026, 2, 27), true),
            ((2020, 2, 29), (2026, 2, 28), false),
        ] {
            assert_eq!(
                super::supports_exclude_range(
                    ms(start.0, start.1, start.2),
                    ms(end.0, end.1, end.2),
                    &utc,
                ),
                expected,
            );
        }
    }

    #[test]
    fn ticks_fail_on_the_shared_work_budget_instead_of_returning_a_truncated_axis() {
        let utc = merman_model::time::LocalTimeZone::utc();
        let policy =
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(
                    merman_render_core::resources::ResourceLimitId::MaxLayoutWorkUnits,
                    3,
                )
                .unwrap();
        let meter = merman_render_core::resources::OperationWorkMeter::new(policy);
        let error = super::build_ticks(super::GanttTickRequest {
            min_ms: 0,
            max_ms: 10,
            range: 100.0,
            left_padding: 0.0,
            axis_format: "%L",
            tick_interval: Some("1millisecond"),
            week_start: None,
            local_time_zone: &utc,
            work_meter: &meter,
        })
        .unwrap_err();
        assert!(
            matches!(error, merman_render_core::Error::ResourceLimitExceeded(details)
            if details.limit == "max_layout_work_units")
        );
    }

    #[test]
    fn filtered_day_ticks_admit_the_calendar_scan_before_retaining_ticks() {
        let utc = merman_model::time::LocalTimeZone::utc();
        let policy =
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(
                    merman_render_core::resources::ResourceLimitId::MaxLayoutWorkUnits,
                    1000,
                )
                .unwrap();
        let meter = merman_render_core::resources::OperationWorkMeter::new(policy);
        let error = super::build_ticks(super::GanttTickRequest {
            min_ms: 0,
            max_ms: 8_640_000_000_000_000,
            range: 100.0,
            left_padding: 0.0,
            axis_format: "%Y-%m-%d",
            tick_interval: Some("1000000day"),
            week_start: None,
            local_time_zone: &utc,
            work_meter: &meter,
        })
        .unwrap_err();
        assert!(
            matches!(error, merman_render_core::Error::ResourceLimitExceeded(details)
            if details.limit == "max_layout_work_units" && details.actual >= 100_000_000)
        );
        assert_eq!(
            meter.used(),
            0,
            "reject the expansion before allocating ticks"
        );
    }

    #[test]
    fn filtered_day_ticks_charge_rejected_calendar_candidates() {
        let utc = merman_model::time::LocalTimeZone::utc();
        let policy =
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(
                    merman_render_core::resources::ResourceLimitId::MaxLayoutWorkUnits,
                    3,
                )
                .unwrap();
        let meter = merman_render_core::resources::OperationWorkMeter::new(policy);
        let error = super::build_ticks(super::GanttTickRequest {
            min_ms: 0,
            max_ms: 2 * super::MS_PER_DAY,
            range: 100.0,
            left_padding: 0.0,
            axis_format: "%Y-%m-%d",
            tick_interval: Some("1000000day"),
            week_start: None,
            local_time_zone: &utc,
            work_meter: &meter,
        })
        .unwrap_err();
        assert!(
            matches!(error, merman_render_core::Error::ResourceLimitExceeded(details)
            if details.limit == "max_layout_work_units" && details.actual == 4)
        );
        assert_eq!(meter.used(), 3);
    }

    #[test]
    fn filtered_field_ticks_admit_base_unit_work_even_for_huge_strides() {
        let utc = merman_model::time::LocalTimeZone::utc();
        for unit in ["second", "minute", "hour", "month"] {
            let policy =
                merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(
                        merman_render_core::resources::ResourceLimitId::MaxLayoutWorkUnits,
                        1000,
                    )
                    .unwrap();
            let meter = merman_render_core::resources::OperationWorkMeter::new(policy);
            let interval = format!("{}{unit}", i64::MAX);
            let error = super::build_ticks(super::GanttTickRequest {
                min_ms: 0,
                max_ms: 8_640_000_000_000_000,
                range: 100.0,
                left_padding: 0.0,
                axis_format: "%Y-%m-%d",
                tick_interval: Some(&interval),
                week_start: None,
                local_time_zone: &utc,
                work_meter: &meter,
            })
            .unwrap_err();
            assert!(
                matches!(error, merman_render_core::Error::ResourceLimitExceeded(details)
                if details.limit == "max_layout_work_units" && details.actual > 1_000_000),
                "{unit}"
            );
            assert!(
                meter.used() < 1000,
                "preflight before retaining ticks: {unit}"
            );
        }
    }

    #[test]
    fn filtered_field_ticks_charge_rejected_candidates_during_initial_ceil_and_later_offsets() {
        let utc = merman_model::time::LocalTimeZone::utc();
        let february = OffsetDateTime::from_local(
            CivilDate::new(1970, 2, 1).unwrap().at_midnight(),
            UtcOffset::UTC,
        )
        .unwrap()
        .timestamp_millis();
        let march = OffsetDateTime::from_local(
            CivilDate::new(1970, 3, 1).unwrap().at_midnight(),
            UtcOffset::UTC,
        )
        .unwrap()
        .timestamp_millis();
        for (unit, first_rejected, stop) in [
            ("second", 1_000, 2_000),
            ("minute", 60_000, 120_000),
            ("hour", 3_600_000, 7_200_000),
            ("month", february, march),
        ] {
            let initial_meter = merman_render_core::resources::OperationWorkMeter::new(
                merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
            );
            assert_eq!(
                ceil_tick_start(0, i64::MAX, unit, None, &utc, &initial_meter).unwrap(),
                Some(0)
            );
            // One budget rejects the initial field search; the other allows the initial tick
            // and fails while looking for its successor, even though the estimated count is tiny.
            for (min_ms, limit) in [(first_rejected, 2), (0, initial_meter.used() + 3)] {
                let policy = merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(merman_render_core::resources::ResourceLimitId::MaxLayoutWorkUnits, limit)
                    .unwrap();
                let meter = merman_render_core::resources::OperationWorkMeter::new(policy);
                let interval = format!("{}{unit}", i64::MAX);
                let error = super::build_ticks(super::GanttTickRequest {
                    min_ms,
                    max_ms: stop,
                    range: 100.0,
                    left_padding: 0.0,
                    axis_format: "%Q",
                    tick_interval: Some(&interval),
                    week_start: None,
                    local_time_zone: &utc,
                    work_meter: &meter,
                })
                .unwrap_err();
                assert!(
                    matches!(error, merman_render_core::Error::ResourceLimitExceeded(details)
                    if details.limit == "max_layout_work_units" && details.actual == limit + 1),
                    "{unit}, start {min_ms}"
                );
                assert_eq!(meter.used(), limit, "{unit}, start {min_ms}");
            }
        }
    }

    #[test]
    fn filtered_axes_share_the_operation_work_meter() {
        let utc = merman_model::time::LocalTimeZone::utc();
        let build = |meter: &merman_render_core::resources::OperationWorkMeter| {
            super::build_ticks(super::GanttTickRequest {
                min_ms: 20 * 3_600_000,
                max_ms: 30 * 3_600_000,
                range: 100.0,
                left_padding: 0.0,
                axis_format: "%H:%M",
                tick_interval: Some("5hour"),
                week_start: None,
                local_time_zone: &utc,
                work_meter: meter,
            })
        };
        let probe = merman_render_core::resources::OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        assert_eq!(build(&probe).unwrap().len(), 3);
        let policy =
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(
                    merman_render_core::resources::ResourceLimitId::MaxLayoutWorkUnits,
                    probe.used(),
                )
                .unwrap();
        let meter = merman_render_core::resources::OperationWorkMeter::new(policy);
        assert_eq!(build(&meter).unwrap().len(), 3);
        assert!(
            matches!(build(&meter).unwrap_err(), merman_render_core::Error::ResourceLimitExceeded(details)
            if details.limit == "max_layout_work_units")
        );
        assert_eq!(meter.used(), probe.used());
    }

    #[test]
    fn filtered_hours_use_the_runtime_local_field_with_a_fractional_hour_offset() {
        let zone = merman_model::time::LocalTimeZone::fixed(330).unwrap();
        let start = zone
            .resolve_local(
                CivilDate::new(2024, 1, 1)
                    .unwrap()
                    .at_hms_milli(20, 0, 0, 0)
                    .unwrap(),
            )
            .unwrap()
            .timestamp_millis();
        let meter = merman_render_core::resources::OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        let ticks = super::build_ticks(super::GanttTickRequest {
            min_ms: start,
            max_ms: start + 10 * 3_600_000,
            range: 100.0,
            left_padding: 0.0,
            axis_format: "%Y-%m-%d_%H:%M_%Z",
            tick_interval: Some("5hour"),
            week_start: None,
            local_time_zone: &zone,
            work_meter: &meter,
        })
        .unwrap();
        assert_eq!(
            ticks
                .iter()
                .map(|tick| tick.label.as_str())
                .collect::<Vec<_>>(),
            [
                "2024-01-01_20:00_+0530",
                "2024-01-02_00:00_+0530",
                "2024-01-02_05:00_+0530",
            ]
        );
    }

    #[test]
    fn maximum_utc_date_layout_terminates_without_panicking() {
        let max_ms = i64::MAX;
        let mut model = GanttDiagramRenderModel::default();
        model.date_format = "x".to_string();
        model.axis_format = "%Y-%m-%d".to_string();
        model.tick_interval = Some("1day".to_string());
        model.excludes = vec!["weekends".to_string()];
        model.weekend = "saturday".to_string();
        model.tasks.push(GanttRenderTask {
            semantic: merman_model::families::gantt::GanttTask {
                id: "boundary".to_string(),
                task: "Boundary".to_string(),
                section: "Boundary".to_string(),
                task_type: "Boundary".to_string(),
                start_ms: max_ms,
                end_ms: max_ms,
                ..Default::default()
            },
            ..GanttRenderTask::default()
        });

        let utc = merman_model::time::LocalTimeZone::utc();
        let style = super::GanttStyle::resolve(
            &merman_model::presentation::PresentationConfig::empty_object(),
            None,
        );
        let (layout, _) = layout_gantt_diagram_typed(
            &model,
            None,
            &serde_json::json!({}),
            &style,
            &DeterministicTextMeasurer::default(),
            800.0,
            &utc,
            &merman_render_core::resources::OperationWorkMeter::new(
                merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
            ),
        )
        .expect("maximum-date layout should terminate successfully");

        assert_eq!(layout.tasks.len(), 1);
        assert_eq!(layout.tasks[0].start_ms, max_ms);
        assert_eq!(layout.bottom_ticks.len(), 1);
    }

    #[test]
    fn axis_formatter_uses_d3_time_format_semantics() {
        let local = CivilDate::new(2026, 8, 3)
            .unwrap()
            .at_hms_milli(14, 5, 6, 7)
            .unwrap();
        let datetime = OffsetDateTime::from_local(
            local,
            UtcOffset::from_minutes(8 * 60).expect("valid offset"),
        )
        .unwrap();

        assert_eq!(
            format_axis_tick_label(
                datetime,
                "%a %A %b %B %d %e %f %H %I %j %L %m %M %p %q %S %u %U %V %w %W %x %X %y %Y %Z %%",
            ),
            "Mon Monday Aug August 03  3 007000 14 02 215 007 08 05 PM 3 06 1 31 32 1 31 8/3/2026 2:05:06 PM 26 2026 +0800 %"
        );
    }

    #[test]
    fn axis_formatter_preserves_d3_epoch_and_unknown_directive_rules() {
        let before_epoch = OffsetDateTime::from_unix_millis(-1, UtcOffset::UTC);
        assert_eq!(
            format_axis_tick_label(before_epoch, "%Q|%s|%L|%K|tail%"),
            "-1|-1|999|K|tail"
        );

        let wide = OffsetDateTime::from_local(
            CivilDate::new(10_000, 1, 1).unwrap().at_midnight(),
            UtcOffset::UTC,
        )
        .unwrap();
        assert_eq!(format_axis_tick_label(wide, "%Y"), "0000");
    }

    #[test]
    fn dayjs_unix_seconds_floor_negative_milliseconds() {
        let utc = merman_model::time::LocalTimeZone::utc();
        for (milliseconds, expected) in [
            (-1_001, "-2"),
            (-1_000, "-1"),
            (-999, "-1"),
            (-1, "-1"),
            (0, "0"),
            (999, "0"),
            (1_000, "1"),
        ] {
            assert_eq!(
                format_dayjs_like(milliseconds, "X", &utc).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn dayjs_formatter_and_exclude_matcher_handle_brackets_custom_formats_and_includes() {
        let utc = merman_model::time::LocalTimeZone::utc();
        // 2024-01-06 00:00:00 UTC is Saturday.
        let saturday = utc
            .resolve_local(CivilDate::new(2024, 1, 6).unwrap().at_midnight())
            .unwrap()
            .timestamp_millis();
        // 2024-01-08 00:00:00 UTC is Monday.
        let monday = utc
            .resolve_local(CivilDate::new(2024, 1, 8).unwrap().at_midnight())
            .unwrap()
            .timestamp_millis();

        assert_eq!(
            format_dayjs_like(saturday, "[Day] YYYY/MM/DD dddd Do [literal]", &utc).as_deref(),
            Some("Day 2024/01/06 Saturday 6th literal")
        );

        let excludes = vec!["weekends".to_string(), "monday".to_string()];
        let includes = vec!["2024-01-06".to_string()];
        let mut matcher =
            super::GanttExcludeMatcher::new("YYYY-MM-DD", &excludes, &includes, "saturday");
        assert!(
            !matcher.is_invalid(saturday, &utc),
            "includes must override weekends"
        );
        assert!(
            matcher.is_invalid(monday, &utc),
            "weekday exclude must match Monday"
        );

        let custom_excludes = vec!["06/01/2024".to_string()];
        let mut custom =
            super::GanttExcludeMatcher::new("DD/MM/YYYY", &custom_excludes, &[], "saturday");
        assert!(custom.is_invalid(saturday, &utc));
        assert!(!custom.is_invalid(monday, &utc));
    }

    #[test]
    fn millisecond_tick_ceil_uses_euclidean_alignment_before_epoch() {
        let utc = merman_model::time::LocalTimeZone::utc();
        let meter = merman_render_core::resources::OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );

        assert_eq!(
            ceil_tick_start(-1, 250, "millisecond", None, &utc, &meter).unwrap(),
            Some(0)
        );
        assert_eq!(
            ceil_tick_start(-251, 250, "millisecond", None, &utc, &meter).unwrap(),
            Some(-250)
        );
        assert_eq!(
            ceil_tick_start(-250, 250, "millisecond", None, &utc, &meter).unwrap(),
            Some(-250)
        );
    }

    #[test]
    fn elapsed_hour_ceil_preserves_the_second_tick_in_a_fall_back_fold() {
        let meter = merman_render_core::resources::OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        for every in [1, 2] {
            let next = ceil_elapsed_tick_start_with(
                5_400_000,
                every,
                3_600_000,
                |instant| {
                    let elapsed_hour = instant.div_euclid(3_600_000);
                    Some(ElapsedTickState {
                        lower_millis: instant.rem_euclid(3_600_000),
                        field: (elapsed_hour - i64::from(instant >= 7_200_000)).rem_euclid(24),
                    })
                },
                &meter,
            )
            .unwrap();
            assert_eq!(next, Some(if every == 1 { 7_200_000 } else { 10_800_000 }));
        }
    }

    #[test]
    fn filtered_hour_ceil_floors_after_offset_across_a_partial_hour_dst_gap() {
        let meter = merman_render_core::resources::OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        // A 30-minute spring gap makes the qualifying offset land at 05:30. D3 then floors it
        // to 05:00; retaining the offset's clock would produce a different tick instant.
        let next = ceil_elapsed_tick_start_with(
            1,
            5,
            3_600_000,
            |instant| {
                let local_millis = instant + if instant >= 7_200_000 { 1_800_000 } else { 0 };
                Some(ElapsedTickState {
                    lower_millis: local_millis.rem_euclid(3_600_000),
                    field: local_millis.div_euclid(3_600_000).rem_euclid(24),
                })
            },
            &meter,
        )
        .unwrap();
        assert_eq!(next, Some(16_200_000));
    }

    #[test]
    #[cfg(feature = "system-timezone")]
    fn filtered_hours_admit_actual_work_when_a_dst_gap_ends_the_axis_early() {
        const CHILD: &str = "MERMAN_GANTT_DST_BUDGET_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "gantt::tests::filtered_hours_admit_actual_work_when_a_dst_gap_ends_the_axis_early",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("TZ", "Australia/Lord_Howe")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let zone = merman_model::time::LocalTimeZone::try_system().unwrap();
        assert_eq!(zone.provenance().identifier(), "Australia/Lord_Howe");
        let start = zone
            .resolve_local(CivilDate::new(2024, 10, 6).unwrap().at_midnight())
            .unwrap()
            .timestamp_millis();
        let policy =
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(
                    merman_render_core::resources::ResourceLimitId::MaxLayoutWorkUnits,
                    11,
                )
                .unwrap();
        let meter = merman_render_core::resources::OperationWorkMeter::new(policy);
        let ticks = super::build_ticks(super::GanttTickRequest {
            min_ms: start,
            max_ms: start + 48 * 3_600_000,
            range: 100.0,
            left_padding: 0.0,
            axis_format: "%Y-%m-%d_%H:%M",
            tick_interval: Some("2hour"),
            week_start: None,
            local_time_zone: &zone,
            work_meter: &meter,
        })
        .unwrap();
        assert_eq!(ticks.len(), 1);
        assert_eq!(ticks[0].time_ms, start);
        assert_eq!(meter.used(), 11);
    }
}

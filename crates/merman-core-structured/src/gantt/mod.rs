//! Gantt statement parsing, task resolution, and canonical model construction.

use std::collections::{HashMap, HashSet};

#[cfg(feature = "presentation")]
use merman_model::families::gantt::{GanttDiagramRenderModel, GanttOutputData, GanttRenderTask};
use merman_model::{
    OperationCancelled, OperationControl, OperationLedgerError, OperationPhase,
    OperationResourceDomain, OperationResourceLimitExceeded, OperationResourceProvenance,
    SourceSpan,
    families::gantt::{
        GanttClickEvent, GanttDiagramModel, GanttTask, GanttTaskEnd, GanttTaskEndConstraint,
        GanttTaskRaw, GanttTaskStart, GanttTaskStartConstraint,
    },
    runtime::OperationContext,
    time::{CivilDate, CivilDateTime, OffsetDateTime, UtcOffset},
};

mod date;
mod datetime;
#[cfg(feature = "editor-facts")]
mod facts;
mod model;
mod parse;
#[cfg(test)]
mod tests;

use date::*;
use datetime::*;
use model::*;

#[cfg(feature = "editor-facts")]
pub use facts::{GanttExpectedSyntax, GanttObservation, GanttSymbolKind};
#[cfg(feature = "editor-facts")]
pub use parse::parse_gantt_syntax_observed_controlled;
pub use parse::{GanttSource, GanttSyntax, parse_gantt_syntax_controlled};
#[cfg(any(test, feature = "test-support"))]
pub use parse::{gantt_syntax_construction_count, reset_gantt_syntax_construction_count};

/// A family error in preprocessed source coordinates.
#[derive(Debug)]
pub struct GanttSourceIssue {
    pub message: String,
    pub location: GanttIssueLocation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GanttIssueLocation {
    Fallback,
    Exact(SourceSpan),
    InsertionPoint(usize),
}

type Result<T> = std::result::Result<T, GanttSourceIssue>;

impl GanttSourceIssue {
    fn fallback(message: String) -> Self {
        Self {
            message,
            location: GanttIssueLocation::Fallback,
        }
    }

    fn exact(message: String, span: SourceSpan) -> Self {
        Self {
            message,
            location: GanttIssueLocation::Exact(span),
        }
    }

    fn insertion_point(message: impl Into<String>, offset: usize) -> Self {
        Self {
            message: message.into(),
            location: GanttIssueLocation::InsertionPoint(offset),
        }
    }
}

const ALL_WEEKDAYS_MASK: u8 = 0b0111_1111;
const MAX_CONSECUTIVE_EXCLUDED_DAYS: usize = 366;
const MAX_GANTT_DATE_WORK: usize = 1_000_000;
const GANTT_DATE_WORK_CHECK_INTERVAL: usize = 128;
const GANTT_DATE_WORK_LIMIT_ID: &str = "max_gantt_date_adjustment_steps";
const MILLIS_PER_DAY: i64 = 86_400_000;

/// Failure while resolving task dependencies and adjusting their dates.
#[derive(Debug)]
pub enum GanttTaskError {
    Source(GanttSourceIssue),
    Cancelled(OperationCancelled),
    ResourceLimit(OperationLedgerError),
}

impl From<GanttSourceIssue> for GanttTaskError {
    fn from(error: GanttSourceIssue) -> Self {
        Self::Source(error)
    }
}

impl From<OperationCancelled> for GanttTaskError {
    fn from(error: OperationCancelled) -> Self {
        Self::Cancelled(error)
    }
}

impl From<OperationLedgerError> for GanttTaskError {
    fn from(error: OperationLedgerError) -> Self {
        match error {
            OperationLedgerError::Cancelled(error) => Self::Cancelled(error),
            error => Self::ResourceLimit(error),
        }
    }
}

struct GanttDateWork<'a> {
    control: &'a OperationControl,
    steps: usize,
}

impl GanttDateWork<'_> {
    fn charge_step(&mut self) -> std::result::Result<(), GanttTaskError> {
        self.charge_steps(1)
    }

    fn charge_steps(&mut self, requested: usize) -> std::result::Result<(), GanttTaskError> {
        let exceeds_limit = requested > MAX_GANTT_DATE_WORK - self.steps;
        let batch_offset = self.steps % GANTT_DATE_WORK_CHECK_INTERVAL;
        if exceeds_limit
            || batch_offset == 0
            || requested > GANTT_DATE_WORK_CHECK_INTERVAL - batch_offset
        {
            self.control.terminal_checkpoint_at(OperationPhase::Parse)?;
        }
        if exceeds_limit {
            return Err(self
                .control
                .terminate_resource_limit(OperationResourceLimitExceeded {
                    id: GANTT_DATE_WORK_LIMIT_ID,
                    phase: OperationPhase::Parse,
                    resource_phase: "layout_model",
                    limit: MAX_GANTT_DATE_WORK as u64,
                    consumed: self.steps as u64,
                    requested: requested as u64,
                    provenance: OperationResourceProvenance::new(
                        OperationResourceDomain::Input,
                        None,
                        [],
                    ),
                })
                .into());
        }
        self.steps += requested;
        Ok(())
    }
}

fn weekday_mask_monday_based(iso_weekday: u32) -> u8 {
    1u8 << (iso_weekday.saturating_sub(1) as u8)
}

fn excluded_weekday_mask(value: &str, weekend: &str) -> Option<u8> {
    let weekday = match value {
        "monday" => 1,
        "tuesday" => 2,
        "wednesday" => 3,
        "thursday" => 4,
        "friday" => 5,
        "saturday" => 6,
        "sunday" => 7,
        "weekends" => {
            let start = if weekend == "friday" { 5 } else { 6 };
            return Some(0b11 << (start - 1));
        }
        _ => return None,
    };
    Some(weekday_mask_monday_based(weekday))
}

struct GanttDateIndex<'a> {
    includes: HashSet<String>,
    excludes: HashSet<String>,
    excluded_weekdays: u8,
    literal_included: bool,
    literal_excluded: bool,
    canonical_lookup: bool,
    custom_format: Option<GanttCustomDateFormat<'a>>,
    /// Sorted holidays on working weekdays, when all exceptions use civil dates.
    canonical_holidays: Option<Vec<CivilDate>>,
}

struct GanttCustomDateFormat<'a> {
    format: &'a DayjsFormat,
    check_includes: bool,
    check_excludes: bool,
}

impl<'a> GanttDateIndex<'a> {
    fn new(
        db: &GanttDb,
        format: &'a DayjsFormat,
        control: &OperationControl,
    ) -> std::result::Result<Self, OperationCancelled> {
        let mut index = Self {
            includes: HashSet::new(),
            excludes: HashSet::new(),
            excluded_weekdays: 0,
            literal_included: false,
            literal_excluded: false,
            canonical_lookup: !db.includes.is_empty(),
            custom_format: None,
            canonical_holidays: None,
        };
        let literal = format.literal();
        let mut include_max_bytes = 0;
        let mut exclude_max_bytes = 0;
        for (offset, value) in db.excludes.iter().enumerate() {
            if offset.is_multiple_of(128) {
                control.checkpoint()?;
            }
            if let Some(mask) = excluded_weekday_mask(value, &db.weekend) {
                index.excluded_weekdays |= mask;
                index.literal_excluded |= literal == Some(value.as_str());
                continue;
            }
            index.canonical_lookup = true;
            exclude_max_bytes = exclude_max_bytes.max(value.len());
            index.excludes.insert(value.clone());
        }
        for (offset, value) in db.includes.iter().enumerate() {
            if offset.is_multiple_of(128) {
                control.checkpoint()?;
            }
            include_max_bytes = include_max_bytes.max(value.len());
            index.includes.insert(value.clone());
        }
        if let Some(literal) = literal {
            index.literal_included = index.includes.contains(literal);
            index.literal_excluded |= index.excludes.contains(literal);
        } else if !format.is_canonical() && index.canonical_lookup {
            let min_bytes = format.min_output_bytes();
            let check_includes = min_bytes <= include_max_bytes;
            let check_excludes = min_bytes <= exclude_max_bytes;
            if check_includes || check_excludes {
                index.custom_format = Some(GanttCustomDateFormat {
                    format,
                    check_includes,
                    check_excludes,
                });
            }
        }
        if !index.literal_excluded
            && index.includes.is_empty()
            && index.excluded_weekdays != 0
            && !index
                .custom_format
                .as_ref()
                .is_some_and(|format| format.check_excludes)
        {
            let mut holidays = Vec::new();
            for (offset, value) in index.excludes.iter().enumerate() {
                if offset.is_multiple_of(GANTT_DATE_WORK_CHECK_INTERVAL) {
                    control.checkpoint()?;
                }
                if let Some(date) = parse_canonical_date_key(value)
                    && index.excluded_weekdays
                        & weekday_mask_monday_based(date.weekday().number_from_monday())
                        == 0
                {
                    holidays.push(date);
                }
            }
            holidays.sort_unstable();
            holidays.dedup();
            index.canonical_holidays = Some(holidays);
        }
        Ok(index)
    }

    fn is_invalid_date(
        &self,
        date: OffsetDateTime,
        runtime: &OperationContext,
        work: &mut GanttDateWork<'_>,
    ) -> std::result::Result<bool, GanttTaskError> {
        if self.literal_included {
            return Ok(false);
        }
        let local = datetime_to_local(date, runtime);
        let civil = local.local_datetime();
        let weekday = civil.weekday().number_from_monday();
        let weekday_excluded = self.literal_excluded
            || self.excluded_weekdays & weekday_mask_monday_based(weekday) != 0;
        if weekday_excluded && self.includes.is_empty() {
            return Ok(true);
        }
        let canonical = self
            .canonical_lookup
            .then(|| canonical_date_key(civil.date()));
        let contains_canonical =
            |dates: &HashSet<String>| canonical.as_ref().is_some_and(|date| dates.contains(date));
        if contains_canonical(&self.includes) {
            return Ok(false);
        }
        let excluded = weekday_excluded || contains_canonical(&self.excludes);
        let Some(custom) = self
            .custom_format
            .as_ref()
            .filter(|custom| custom.check_includes || (!excluded && custom.check_excludes))
        else {
            return Ok(excluded);
        };
        let formatted = format_dayjs_like(date, custom.format, local, work)?;
        if custom.check_includes && self.includes.contains(&formatted) {
            return Ok(false);
        }
        Ok(excluded || (custom.check_excludes && self.excludes.contains(&formatted)))
    }
}

fn canonical_date_key(date: CivilDate) -> String {
    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
}

fn parse_canonical_date_key(value: &str) -> Option<CivilDate> {
    let (year_month, day) = value.rsplit_once('-')?;
    let (year, month) = year_month.rsplit_once('-')?;
    let date = CivilDate::new(year.parse().ok()?, month.parse().ok()?, day.parse().ok()?)?;
    (value == canonical_date_key(date)).then_some(date)
}

fn skip_whole_weeks(
    start: OffsetDateTime,
    end: OffsetDateTime,
    date: CivilDate,
    holidays: &[CivilDate],
    working_days: i64,
    runtime: &OperationContext,
) -> Option<(OffsetDateTime, OffsetDateTime)> {
    let remaining_days = end
        .timestamp_millis()
        .saturating_sub(start.timestamp_millis())
        / MILLIS_PER_DAY;
    let mut weeks = remaining_days / working_days;
    if weeks == 0 {
        return None;
    }

    // Each holiday can join two runs of excluded weekdays. Leave dense runs to the
    // day-by-day path so the consecutive-exclusions guard still applies.
    const MAX_SKIPPED_HOLIDAYS: usize = (MAX_CONSECUTIVE_EXCLUDED_DAYS - 6) / 7;
    let first = holidays.partition_point(|holiday| *holiday < date);
    if let Some(next) = holidays.get(first + MAX_SKIPPED_HOLIDAYS) {
        weeks = weeks.min(next.days_since(date) / 7);
    }
    let holidays = &holidays[first..];
    // The loop can resume with its previous-day state intact only after a working day.
    while weeks > 0 {
        let next_date = date.checked_add_days(weeks * 7)?;
        let count = holidays.partition_point(|holiday| *holiday < next_date);
        if holidays[..count]
            .last()
            .is_some_and(|holiday| next_date.days_since(*holiday) == 1)
        {
            weeks -= 1;
            continue;
        }
        let start = add_days_local(start, weeks * 7, runtime)?;
        let end = add_days_local(end, weeks * (7 - working_days) + count as i64, runtime)?;
        return Some((start, end));
    }
    None
}

fn fix_task_dates(
    dates: &GanttDateIndex<'_>,
    mut start_time: OffsetDateTime,
    mut end_time: OffsetDateTime,
    runtime: &OperationContext,
    work: &mut GanttDateWork<'_>,
) -> std::result::Result<(OffsetDateTime, Option<OffsetDateTime>), GanttTaskError> {
    work.control.checkpoint()?;
    if start_time > end_time {
        return Ok((end_time, None));
    }
    let excluded = dates.excluded_weekdays;
    if excluded == ALL_WEEKDAYS_MASK && dates.includes.is_empty() {
        return Err(GanttSourceIssue::fallback(
            "invalid excludes: excludes every weekday".to_string(),
        )
        .into());
    }
    let skip_weeks = excluded != 0 && runtime.local_time_zone().fixed_offset_minutes().is_some();
    let working_days = 7 - i64::from(excluded.count_ones());

    let mut invalid = false;
    let mut render_end_time: Option<OffsetDateTime> = None;
    let mut consecutive_invalid_days = 0usize;
    while start_time <= end_time {
        work.charge_step()?;
        let excluded_today = if let Some(holidays) = dates.canonical_holidays.as_deref() {
            let local_date = datetime_to_local_civil(start_time, runtime).date();
            let weekday = local_date.weekday().number_from_monday();
            let previous_weekday = if weekday == 1 { 7 } else { weekday - 1 };
            if skip_weeks
                && !invalid
                && excluded & weekday_mask_monday_based(previous_weekday) == 0
                && let Some((start, end)) = skip_whole_weeks(
                    start_time,
                    end_time,
                    local_date,
                    holidays,
                    working_days,
                    runtime,
                )
            {
                start_time = start;
                end_time = end;
                continue;
            }
            excluded & weekday_mask_monday_based(weekday) != 0
                || holidays.binary_search(&local_date).is_ok()
        } else {
            dates.is_invalid_date(start_time, runtime, work)?
        };
        if !invalid {
            render_end_time = Some(end_time);
        }
        invalid = excluded_today;
        if invalid {
            consecutive_invalid_days += 1;
            if consecutive_invalid_days > MAX_CONSECUTIVE_EXCLUDED_DAYS {
                return Err(GanttSourceIssue::fallback(
                    "invalid excludes: no includable date found within one year".to_string(),
                )
                .into());
            }
            end_time = add_days_local(end_time, 1, runtime).ok_or_else(|| {
                GanttSourceIssue::fallback(
                    "invalid excludes: adjusted task end date is out of range".to_string(),
                )
            })?;
        } else {
            consecutive_invalid_days = 0;
        }
        start_time = add_days_local(start_time, 1, runtime).ok_or_else(|| {
            GanttSourceIssue::fallback(
                "invalid excludes: adjusted task start date is out of range".to_string(),
            )
        })?;
    }
    Ok((end_time, render_end_time))
}

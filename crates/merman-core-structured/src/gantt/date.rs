use super::*;
use merman_model::{OperationControlResult, text::is_ecmascript_whitespace};

pub(super) const JS_MAX_TIME_MILLIS: i64 = 8_640_000_000_000_000;
const STRICT_DATE_BYTE_CHECK_INTERVAL: usize = 256;

pub(super) fn js_date_from_unix_millis(milliseconds: i64) -> Option<OffsetDateTime> {
    (-JS_MAX_TIME_MILLIS..=JS_MAX_TIME_MILLIS)
        .contains(&milliseconds)
        .then(|| OffsetDateTime::from_unix_millis(milliseconds, UtcOffset::UTC))
}

#[derive(Debug, Clone)]
enum DayjsFormatItem {
    Literal(String),
    Token(DayjsToken, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DayjsToken {
    Year4,
    Year2,
    Month2,
    Month1,
    MonthNameShort,
    MonthNameLong,
    Day2,
    Day1,
    DayOrdinal,
    Hour24_2,
    Hour24_1,
    Hour12_2,
    Hour12_1,
    Minute2,
    Minute1,
    Second2,
    Second1,
    Millis3,
    Millis2,
    Millis1,
    OffsetColon,
    OffsetNoColon,
    AmPmUpper,
    AmPmLower,
    UnixMs,
    UnixSec,
    WeekdayLong,
    WeekdayShort,
}

impl DayjsToken {
    fn is_variable_width_number(self) -> bool {
        matches!(
            self,
            Self::Month1
                | Self::Day1
                | Self::Hour24_1
                | Self::Hour12_1
                | Self::Minute1
                | Self::Second1
        )
    }

    fn fixed_numeric_width(self) -> Option<usize> {
        match self {
            Self::Year4 => Some(4),
            Self::Millis3 => Some(3),
            Self::Year2
            | Self::Month2
            | Self::Day2
            | Self::Hour24_2
            | Self::Hour12_2
            | Self::Minute2
            | Self::Second2
            | Self::Millis2 => Some(2),
            Self::Millis1 => Some(1),
            _ => None,
        }
    }
}

pub(super) struct DayjsFormat {
    items: Vec<DayjsFormatItem>,
    empty: bool,
    canonical: bool,
    timestamp: bool,
}

impl DayjsFormat {
    pub(super) fn compile(
        fmt: &str,
        control: &OperationControl,
    ) -> std::result::Result<Self, OperationCancelled> {
        let fmt = fmt.trim();
        Ok(Self {
            items: tokenize_dayjs_format(fmt, control)?,
            empty: fmt.is_empty(),
            canonical: fmt == "YYYY-MM-DD",
            timestamp: matches!(fmt, "x" | "X"),
        })
    }

    pub(super) fn is_canonical(&self) -> bool {
        self.canonical
    }

    pub(super) fn literal(&self) -> Option<&str> {
        match self.items.as_slice() {
            [] => Some(""),
            [DayjsFormatItem::Literal(value)] => Some(value),
            _ => None,
        }
    }

    pub(super) fn min_output_bytes(&self) -> usize {
        self.items
            .iter()
            .map(|item| match item {
                DayjsFormatItem::Literal(value) => value.len(),
                DayjsFormatItem::Token(token, _) => match token {
                    DayjsToken::Year4 => 4,
                    DayjsToken::OffsetColon => 6,
                    DayjsToken::OffsetNoColon => 5,
                    DayjsToken::MonthNameLong
                    | DayjsToken::MonthNameShort
                    | DayjsToken::DayOrdinal
                    | DayjsToken::Millis3
                    | DayjsToken::WeekdayShort
                    | DayjsToken::WeekdayLong => 3,
                    DayjsToken::Year2
                    | DayjsToken::Month2
                    | DayjsToken::Day2
                    | DayjsToken::Hour24_2
                    | DayjsToken::Hour12_2
                    | DayjsToken::Minute2
                    | DayjsToken::Second2
                    | DayjsToken::Millis2
                    | DayjsToken::AmPmUpper
                    | DayjsToken::AmPmLower => 2,
                    _ => 1,
                },
            })
            .sum()
    }
}

fn tokenize_dayjs_format(
    fmt: &str,
    control: &OperationControl,
) -> std::result::Result<Vec<DayjsFormatItem>, OperationCancelled> {
    let mut out: Vec<DayjsFormatItem> = Vec::new();

    fn push_lit(out: &mut Vec<DayjsFormatItem>, s: &str) {
        if s.is_empty() {
            return;
        }
        match out.last_mut() {
            Some(DayjsFormatItem::Literal(prev)) => prev.push_str(s),
            _ => out.push(DayjsFormatItem::Literal(s.to_string())),
        }
    }

    let tokens: &[(&str, DayjsToken)] = &[
        ("YYYY", DayjsToken::Year4),
        ("MMMM", DayjsToken::MonthNameLong),
        ("MMM", DayjsToken::MonthNameShort),
        ("MM", DayjsToken::Month2),
        ("M", DayjsToken::Month1),
        ("Do", DayjsToken::DayOrdinal),
        ("DD", DayjsToken::Day2),
        ("D", DayjsToken::Day1),
        ("HH", DayjsToken::Hour24_2),
        ("H", DayjsToken::Hour24_1),
        ("hh", DayjsToken::Hour12_2),
        ("h", DayjsToken::Hour12_1),
        ("mm", DayjsToken::Minute2),
        ("m", DayjsToken::Minute1),
        ("ss", DayjsToken::Second2),
        ("s", DayjsToken::Second1),
        ("SSS", DayjsToken::Millis3),
        ("SS", DayjsToken::Millis2),
        ("S", DayjsToken::Millis1),
        ("ZZ", DayjsToken::OffsetNoColon),
        ("Z", DayjsToken::OffsetColon),
        ("A", DayjsToken::AmPmUpper),
        ("a", DayjsToken::AmPmLower),
        ("x", DayjsToken::UnixMs),
        ("X", DayjsToken::UnixSec),
        ("dddd", DayjsToken::WeekdayLong),
        ("ddd", DayjsToken::WeekdayShort),
        ("YY", DayjsToken::Year2),
    ];

    let bytes = fmt.as_bytes();
    let mut i = 0usize;
    let mut next_checkpoint = 0;
    let mut no_closing_bracket = false;
    while i < bytes.len() {
        if i >= next_checkpoint {
            control.checkpoint()?;
            next_checkpoint = i.saturating_add(1024);
        }
        if bytes[i] == b'[' && !no_closing_bracket {
            let mut end = i + 1;
            while end < bytes.len() && bytes[end] != b']' {
                if end >= next_checkpoint {
                    control.checkpoint()?;
                    next_checkpoint = end.saturating_add(1024);
                }
                end += 1;
            }
            if end < bytes.len() {
                push_lit(&mut out, &fmt[i + 1..end]);
                i = end + 1;
                continue;
            }
            no_closing_bracket = true;
            next_checkpoint = i;
        }

        let Some(rest) = fmt.get(i..) else {
            break;
        };
        let mut matched: Option<(&str, DayjsToken)> = None;
        for (pat, tok) in tokens {
            if rest.starts_with(pat) {
                matched = Some((*pat, *tok));
                break;
            }
        }
        if let Some((pat, tok)) = matched {
            out.push(DayjsFormatItem::Token(tok, 0));
            i += pat.len();
        } else {
            let Some(ch) = rest.chars().next() else {
                break;
            };
            push_lit(&mut out, &rest[..ch.len_utf8()]);
            i += ch.len_utf8();
        }
    }

    // Keep the established greedy behavior in runs containing only variable-width tokens.
    // A fixed-width suffix needs enough digits for itself and adjacent numeric tokens.
    let mut suffix_min_digits = 0;
    let mut suffix_has_fixed = false;
    for (index, item) in out.iter_mut().rev().enumerate() {
        if index > 0 && index.is_multiple_of(GANTT_DATE_WORK_CHECK_INTERVAL) {
            control.checkpoint()?;
        }
        match item {
            DayjsFormatItem::Token(token, reserve) if token.is_variable_width_number() => {
                if suffix_has_fixed {
                    *reserve = suffix_min_digits;
                }
                suffix_min_digits += 1;
            }
            DayjsFormatItem::Token(token, _) if let Some(width) = token.fixed_numeric_width() => {
                suffix_min_digits += width;
                suffix_has_fixed = true;
            }
            DayjsFormatItem::Literal(literal) => {
                let digits = leading_digits(literal, control)?;
                if digits < literal.len() {
                    suffix_min_digits = 0;
                    suffix_has_fixed = false;
                }
                suffix_min_digits += digits;
                suffix_has_fixed |= digits != 0;
            }
            _ => {
                suffix_min_digits = 0;
                suffix_has_fixed = false;
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Default)]
struct DayjsParsedParts {
    year: Option<i32>,
    month: Option<u32>,
    day: Option<u32>,
    hour24: Option<u32>,
    hour12: Option<u32>,
    minute: Option<u32>,
    second: Option<u32>,
    millis: Option<u32>,
    ampm_is_pm: Option<bool>,
    offset_minutes: Option<i32>,
    unix_ms: Option<i64>,
}

// Clamps `byte_idx` down to the nearest valid char boundary before splitting,
// so this never panics on multi-byte input; callers already reject a
// shorter-than-requested `head` via their existing length/digit checks.
fn split_at_char_boundary(s: &str, byte_idx: usize) -> (&str, &str) {
    let mut idx = byte_idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    s.split_at(idx)
}

pub(super) fn parse_dayjs_like_strict(
    date_format: &DayjsFormat,
    mut input: &str,
    runtime: &OperationContext,
    control: &OperationControl,
) -> OperationControlResult<Option<OffsetDateTime>> {
    fn parse_int_exact(s: &str, digits: usize) -> Option<(u32, &str)> {
        let (head, tail) = s.split_at_checked(digits)?;
        if !head.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let v = head.parse().ok()?;
        Some((v, tail))
    }

    fn parse_int_greedy(input: &str, max_digits: usize) -> Option<(u32, &str)> {
        let digits = if max_digits == 2 && input.as_bytes().get(1).is_some_and(u8::is_ascii_digit) {
            2
        } else {
            1
        };
        parse_int_exact(input, digits)
    }

    fn strip_ascii_case_prefix<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
        let (head, tail) = input.split_at_checked(prefix.len())?;
        head.eq_ignore_ascii_case(prefix).then_some(tail)
    }

    fn parse_offset(s: &str, with_colon: bool) -> Option<(i32, &str)> {
        let s = s.strip_prefix(|c| c == ' ' || c == '\t').unwrap_or(s);
        if let Some(tail) = s.strip_prefix('Z') {
            return Some((0, tail));
        }
        let (sign, rest) = if let Some(tail) = s.strip_prefix('+') {
            (1i32, tail)
        } else {
            (-1i32, s.strip_prefix('-')?)
        };

        let (hh, rest) = parse_int_exact(rest, 2)?;
        let (mm, rest) = if with_colon {
            let rest = rest.strip_prefix(':')?;
            parse_int_exact(rest, 2)?
        } else {
            parse_int_exact(rest, 2)?
        };
        let hh: i32 = hh.try_into().ok()?;
        let mm: i32 = mm.try_into().ok()?;
        if hh > 23 || mm > 59 {
            return None;
        }
        Some((sign * (hh * 60 + mm), rest))
    }

    fn parse_month_name(s: &str) -> Option<(u32, &str)> {
        const MONTHS: [&str; 12] = [
            "january",
            "february",
            "march",
            "april",
            "may",
            "june",
            "july",
            "august",
            "september",
            "october",
            "november",
            "december",
        ];
        const MONTHS_SHORT: [&str; 12] = [
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ];

        MONTHS
            .into_iter()
            .chain(MONTHS_SHORT)
            .enumerate()
            .find_map(|(index, name)| {
                let tail = strip_ascii_case_prefix(s, name)?;
                Some(((index % 12 + 1) as u32, tail))
            })
    }

    fn parse_weekday_name(s: &str) -> Option<&str> {
        const DAYS: [&str; 7] = [
            "sunday",
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
        ];
        const DAYS_SHORT: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

        DAYS.into_iter()
            .chain(DAYS_SHORT)
            .find_map(|name| strip_ascii_case_prefix(s, name))
    }

    fn parse_day_ordinal(s: &str) -> Option<(u32, &str)> {
        let (day, tail) = parse_int_greedy(s, 2)?;
        ["st", "nd", "rd", "th"]
            .into_iter()
            .find_map(|suffix| Some((day, strip_ascii_case_prefix(tail, suffix)?)))
    }

    fn parse_ampm(s: &str) -> Option<(bool, &str)> {
        [("am", false), ("pm", true)]
            .into_iter()
            .find_map(|(prefix, is_pm)| Some((is_pm, strip_ascii_case_prefix(s, prefix)?)))
    }

    fn parse_token<'a>(
        token: DayjsToken,
        input: &'a str,
        parts: &mut DayjsParsedParts,
        max_variable_digits: usize,
    ) -> Option<&'a str> {
        let parse_number = |input| {
            if token.is_variable_width_number() {
                parse_int_greedy(input, max_variable_digits)
            } else {
                parse_int_exact(input, 2)
            }
        };
        let rest = match token {
            DayjsToken::Year4 => {
                let (year, rest) = parse_int_exact(input, 4)?;
                parts.year = Some(year as i32);
                rest
            }
            DayjsToken::Year2 => {
                let (year, rest) = parse_int_exact(input, 2)?;
                let century = if year <= 68 { 2000 } else { 1900 };
                parts.year = Some(century + year as i32);
                rest
            }
            DayjsToken::Month1 | DayjsToken::Month2 => {
                let (month, rest) = parse_number(input)?;
                parts.month = Some((1..=12).contains(&month).then_some(month)?);
                rest
            }
            DayjsToken::MonthNameShort | DayjsToken::MonthNameLong => {
                let (month, rest) = parse_month_name(input)?;
                parts.month = Some(month);
                rest
            }
            DayjsToken::Day1 | DayjsToken::Day2 | DayjsToken::DayOrdinal => {
                let (day, rest) = if token == DayjsToken::DayOrdinal {
                    parse_day_ordinal(input)?
                } else {
                    parse_number(input)?
                };
                parts.day = Some((1..=31).contains(&day).then_some(day)?);
                rest
            }
            DayjsToken::Hour24_1 | DayjsToken::Hour24_2 => {
                let (hour, rest) = parse_number(input)?;
                parts.hour24 = Some((hour <= 23).then_some(hour)?);
                rest
            }
            DayjsToken::Hour12_1 | DayjsToken::Hour12_2 => {
                let (hour, rest) = parse_number(input)?;
                parts.hour12 = Some((1..=12).contains(&hour).then_some(hour)?);
                rest
            }
            DayjsToken::Minute1 | DayjsToken::Minute2 => {
                let (minute, rest) = parse_number(input)?;
                parts.minute = Some((minute <= 59).then_some(minute)?);
                rest
            }
            DayjsToken::Second1 | DayjsToken::Second2 => {
                let (second, rest) = parse_number(input)?;
                parts.second = Some((second <= 59).then_some(second)?);
                rest
            }
            DayjsToken::Millis1 | DayjsToken::Millis2 | DayjsToken::Millis3 => {
                let (width, scale) = match token {
                    DayjsToken::Millis1 => (1, 100),
                    DayjsToken::Millis2 => (2, 10),
                    _ => (3, 1),
                };
                let (millis, rest) = parse_int_exact(input, width)?;
                parts.millis = Some(millis * scale);
                rest
            }
            DayjsToken::OffsetColon | DayjsToken::OffsetNoColon => {
                let (minutes, rest) = parse_offset(input, token == DayjsToken::OffsetColon)?;
                parts.offset_minutes = Some(minutes);
                rest
            }
            DayjsToken::AmPmUpper | DayjsToken::AmPmLower => {
                let (is_pm, rest) = parse_ampm(input)?;
                parts.ampm_is_pm = Some(is_pm);
                rest
            }
            DayjsToken::UnixMs | DayjsToken::UnixSec => return None,
            DayjsToken::WeekdayLong | DayjsToken::WeekdayShort => parse_weekday_name(input)?,
        };
        Some(rest)
    }

    control.checkpoint()?;
    if date_format.empty {
        return Ok(None);
    }
    let mut parts = DayjsParsedParts::default();
    // Store the unconsumed suffix length after each digit run so adjacent tokens share one scan.
    let mut digit_run_tail_len = usize::MAX;
    for (index, item) in date_format.items.iter().enumerate() {
        if index > 0 && index.is_multiple_of(GANTT_DATE_WORK_CHECK_INTERVAL) {
            control.checkpoint()?;
        }
        let tail = match item {
            DayjsFormatItem::Literal(literal) => strip_literal_prefix(input, literal, control)?,
            DayjsFormatItem::Token(token @ (DayjsToken::UnixMs | DayjsToken::UnixSec), _) => {
                let Some((timestamp, tail)) = parse_signed_i64_prefix(input, control)? else {
                    return Ok(None);
                };
                let scale = if *token == DayjsToken::UnixSec {
                    1000
                } else {
                    1
                };
                let Some(milliseconds) = timestamp.checked_mul(scale) else {
                    return Ok(None);
                };
                parts.unix_ms = Some(milliseconds);
                Some(tail)
            }
            DayjsFormatItem::Token(token, reserve) => {
                let max_variable_digits = if *reserve == 0 {
                    2
                } else {
                    if input.len() < digit_run_tail_len {
                        digit_run_tail_len = input.len() - leading_digits(input, control)?;
                    }
                    match (input.len() - digit_run_tail_len).saturating_sub(*reserve) {
                        0 => return Ok(None),
                        1 => 1,
                        _ => 2,
                    }
                };
                parse_token(*token, input, &mut parts, max_variable_digits)
            }
        };
        let Some(tail) = tail else { return Ok(None) };
        input = tail;
    }
    Ok(if input.is_empty() {
        resolve_dayjs_parts(parts, runtime)
    } else {
        None
    })
}

fn leading_digits(input: &str, control: &OperationControl) -> OperationControlResult<usize> {
    let mut digits = 0;
    for (index, chunk) in input
        .as_bytes()
        .chunks(STRICT_DATE_BYTE_CHECK_INTERVAL)
        .enumerate()
    {
        if index > 0 {
            control.checkpoint()?;
        }
        let count = chunk
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        digits += count;
        if count < chunk.len() {
            break;
        }
    }
    Ok(digits)
}

fn strip_literal_prefix<'a>(
    input: &'a str,
    literal: &str,
    control: &OperationControl,
) -> OperationControlResult<Option<&'a str>> {
    let Some((head, tail)) = input.split_at_checked(literal.len()) else {
        return Ok(None);
    };
    let actual = head.as_bytes().chunks(STRICT_DATE_BYTE_CHECK_INTERVAL);
    let expected = literal.as_bytes().chunks(STRICT_DATE_BYTE_CHECK_INTERVAL);
    for (index, (actual, expected)) in actual.zip(expected).enumerate() {
        if index > 0 {
            control.checkpoint()?;
        }
        if actual != expected {
            return Ok(None);
        }
    }
    Ok(Some(tail))
}

fn parse_signed_i64_prefix<'a>(
    input: &'a str,
    control: &OperationControl,
) -> OperationControlResult<Option<(i64, &'a str)>> {
    let (sign, digits) = input
        .strip_prefix('-')
        .map_or((1, input), |tail| (-1, tail));
    let mut magnitude = 0i64;
    let mut end = 0;
    'digits: for chunk in digits.as_bytes().chunks(STRICT_DATE_BYTE_CHECK_INTERVAL) {
        if end > 0 {
            control.checkpoint()?;
        }
        for &byte in chunk {
            if !byte.is_ascii_digit() {
                break 'digits;
            }
            let Some(next) = magnitude
                .checked_mul(10)
                .and_then(|prefix| prefix.checked_add(i64::from(byte - b'0')))
            else {
                return Ok(None);
            };
            magnitude = next;
            end += 1;
        }
    }
    Ok((end > 0).then(|| (sign * magnitude, &digits[end..])))
}

fn resolve_dayjs_parts(
    parts: DayjsParsedParts,
    runtime: &OperationContext,
) -> Option<OffsetDateTime> {
    if let Some(ms) = parts.unix_ms {
        return js_date_from_unix_millis(ms);
    }

    let base_date = runtime.today_local();

    // Dayjs strict parsing defaults missing calendar fields to the *start* of the larger unit:
    // - `YYYY` => Jan 1st
    // - `YYYY-MM` => 1st of the month
    //
    // If the format omits the year entirely (e.g. `MM-DD`), the current year is used.
    let year = parts.year.unwrap_or(base_date.year());
    let month = match (parts.month, parts.year) {
        (Some(m), _) => m,
        (None, Some(_)) => 1,
        (None, None) => base_date.month(),
    };
    let day = match (parts.day, parts.month, parts.year) {
        (Some(d), _, _) => d,
        (None, Some(_), _) => 1,
        (None, None, Some(_)) => 1,
        (None, None, None) => base_date.day(),
    };

    let mut hour = parts.hour24.unwrap_or(0);
    if parts.hour24.is_none()
        && let Some(h12) = parts.hour12
    {
        let mut h = h12 % 12;
        if parts.ampm_is_pm.unwrap_or(false) {
            h += 12;
        }
        hour = h;
    }

    let minute = parts.minute.unwrap_or(0);
    let second = parts.second.unwrap_or(0);
    let millis = parts.millis.unwrap_or(0);

    let local = CivilDate::new(year, month, day)?.at_hms_milli(hour, minute, second, millis)?;

    if let Some(mins) = parts.offset_minutes {
        OffsetDateTime::from_local(local, UtcOffset::from_minutes(mins)?)
    } else {
        local_from_civil(local, runtime)
    }
}

pub(super) fn parse_js_date_fallback(
    s: &str,
    runtime: &OperationContext,
) -> Result<OffsetDateTime> {
    let s = s.trim();

    if let Some(dt) =
        parse_js_like_ymd_datetime(s, runtime).or_else(|| parse_js_like_mdy_hm_datetime(s, runtime))
    {
        let year = dt.year();
        if !(-10000..=10000).contains(&year) {
            return Err(GanttSourceIssue::fallback(format!("Invalid date:{s}")));
        }
        return Ok(dt);
    }

    if is_ascii_digits(s) {
        let n: i32 = s
            .parse()
            .map_err(|_| GanttSourceIssue::fallback(format!("Invalid date:{s}")))?;
        let year = if s.len() <= 2 { 2000 + n } else { n };
        if !(-10000..=10000).contains(&year) {
            return Err(GanttSourceIssue::fallback(format!("Invalid date:{s}")));
        }
        let date = CivilDate::new(year, 1, 1)
            .ok_or_else(|| GanttSourceIssue::fallback(format!("Invalid date:{s}")))?;
        return local_from_civil(date.at_midnight(), runtime)
            .ok_or_else(|| GanttSourceIssue::fallback(format!("Invalid date:{s}")));
    }

    Err(GanttSourceIssue::fallback(format!("Invalid date:{s}")))
}

fn parse_js_like_ymd_datetime(s: &str, runtime: &OperationContext) -> Option<OffsetDateTime> {
    fn parse_u32(s: &str) -> Option<u32> {
        if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    }

    fn split_once(s: &str, ch: char) -> Option<(&str, &str)> {
        let idx = s.find(ch)?;
        Some((&s[..idx], &s[idx + 1..]))
    }

    fn parse_timezone_offset_minutes(s: &str) -> Option<(i32, &str)> {
        let s = s.trim_start();
        if let Some(rest) = s.strip_prefix(['Z', 'z']) {
            return Some((0, rest));
        }
        let (sign, rest) = if let Some(rest) = s.strip_prefix('+') {
            (1i32, rest)
        } else {
            (-1i32, s.strip_prefix('-')?)
        };

        let (hh_str, rest) = split_at_char_boundary(rest, 2);
        let hh = parse_u32(hh_str)? as i32;

        let (mm, rest) = if let Some(rest) = rest.strip_prefix(':') {
            let (mm_str, rest) = split_at_char_boundary(rest, 2);
            (parse_u32(mm_str)? as i32, rest)
        } else {
            let (mm_str, rest) = split_at_char_boundary(rest, 2);
            (parse_u32(mm_str)? as i32, rest)
        };

        if hh > 23 || mm > 59 {
            return None;
        }
        Some((sign * (hh * 60 + mm), rest))
    }

    fn js_date_only_is_iso_utc(year_str: &str, month_str: &str, day_str: &str) -> bool {
        // JavaScript treats date-only ISO 8601 strings (`YYYY-MM-DD`) as UTC. Non-ISO variants
        // such as `2019-09-1` (non-zero-padded day) are interpreted as local time in V8.
        let year_digits = year_str.strip_prefix(['+', '-']).unwrap_or(year_str);
        let year_is_iso = if year_str.starts_with(['+', '-']) {
            year_digits.len() == 6
        } else {
            year_digits.len() == 4
        };
        year_is_iso && month_str.len() == 2 && day_str.len() == 2
    }

    let (date_part, mut rest) = {
        let mut end = s.len();
        for (i, c) in s.char_indices() {
            if c == 'T' || c == 't' || c.is_whitespace() {
                end = i;
                break;
            }
        }
        (&s[..end], &s[end..])
    };

    let sep = if date_part.contains('-') {
        '-'
    } else if date_part.contains('/') {
        '/'
    } else {
        return None;
    };

    let (year_month, day_str) = date_part.rsplit_once(sep)?;
    let (year_str, month_str) = year_month.rsplit_once(sep)?;
    let year_digits = year_str.strip_prefix(['+', '-']).unwrap_or(year_str);
    let signed_year = year_str.starts_with(['+', '-']);
    let valid_year_shape = if signed_year {
        sep == '-' && year_digits.len() == 6
    } else {
        (1..=4).contains(&year_digits.len())
    };
    if !valid_year_shape {
        return None;
    }
    if !year_digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // ECMAScript reserves the expanded-year spelling `-000000` as invalid. Do not collapse
    // signed zero into civil year zero or emulate implementation-defined legacy date parsing.
    if year_str == "-000000" {
        return None;
    }
    let year: i32 = year_str.parse().ok()?;
    let month = parse_u32(month_str)?;
    let day = parse_u32(day_str)?;
    let date = CivilDate::new(year, month, day)?;

    let mut second: u32 = 0;
    let mut millis: u32 = 0;
    let mut tz_minutes: Option<i32> = None;

    rest = rest.trim_start();
    if rest.is_empty() {
        let local = date.at_midnight();
        if sep == '-' && js_date_only_is_iso_utc(year_str, month_str, day_str) {
            return OffsetDateTime::from_local(local, UtcOffset::UTC);
        }
        return local_from_civil(local, runtime);
    }

    if let Some(r) = rest.strip_prefix(['T', 't']) {
        rest = r;
    }
    rest = rest.trim_start();

    let (hh_str, rest2) = split_once(rest, ':')?;
    let hour = parse_u32(hh_str)?;
    let (mm_str, mut rest3) = {
        let (mm_str, rest) = split_at_char_boundary(rest2, 2);
        (mm_str, rest)
    };
    let minute = parse_u32(mm_str)?;

    if let Some(r) = rest3.strip_prefix(':') {
        let (ss_str, mut rest4) = {
            let (ss_str, rest) = split_at_char_boundary(r, 2);
            (ss_str, rest)
        };
        second = parse_u32(ss_str)?;

        if let Some(r) = rest4.strip_prefix('.') {
            let fraction_len = r.bytes().take_while(u8::is_ascii_digit).count();
            let ms_digits: String = r.chars().take(fraction_len.min(3)).collect();
            if ms_digits.is_empty() {
                return None;
            }
            millis = match ms_digits.len() {
                1 => parse_u32(&ms_digits)? * 100,
                2 => parse_u32(&ms_digits)? * 10,
                _ => parse_u32(&ms_digits)?,
            };
            rest4 = &r[fraction_len..];
        }

        rest3 = rest4;
    }

    rest3 = rest3.trim_start();
    if !rest3.is_empty() {
        if let Some((mins, tail)) = parse_timezone_offset_minutes(rest3) {
            tz_minutes = Some(mins);
            if !tail.trim().is_empty() {
                return None;
            }
        } else {
            return None;
        }
    }

    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let local = date.at_hms_milli(hour, minute, second, millis)?;

    if let Some(mins) = tz_minutes {
        return OffsetDateTime::from_local(local, UtcOffset::from_minutes(mins)?);
    }

    local_from_civil(local, runtime)
}

fn parse_js_like_mdy_hm_datetime(s: &str, runtime: &OperationContext) -> Option<OffsetDateTime> {
    // V8 parses strings like `08-08-09-01:00` as local time using an `MM-DD-YY-HH:mm` heuristic.
    // Mermaid gantt falls back to `new Date(str)` when dayjs strict parsing fails, so we mirror
    // that behavior for parity (see `repo-ref/mermaid/packages/mermaid/src/diagrams/gantt/ganttDb.js`).
    //
    // Notes:
    // - Two-digit years follow JS Date semantics: 00–49 => 2000–2049, 50–99 => 1950–1999.
    // - No timezone/offset is present; interpret as local time.
    let s = s.trim();
    let mut parts = s.splitn(4, '-');
    let month_str = parts.next()?;
    let day_str = parts.next()?;
    let year_str = parts.next()?;
    let time_str = parts.next()?;

    fn parse_u32(s: &str) -> Option<u32> {
        if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    }

    let month = parse_u32(month_str)?;
    let day = parse_u32(day_str)?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let year_raw: i32 = year_str.parse().ok()?;
    let year = if year_str.len() == 2 {
        if (0..=49).contains(&year_raw) {
            2000 + year_raw
        } else if (50..=99).contains(&year_raw) {
            1900 + year_raw
        } else {
            return None;
        }
    } else {
        year_raw
    };

    let (hour_str, rest) = time_str.split_once(':')?;
    let minute_str = rest.get(..2).unwrap_or(rest);
    let rest = rest.get(2..).unwrap_or("");
    let minute = parse_u32(minute_str)?;
    let hour = parse_u32(hour_str)?;
    if hour > 23 || minute > 59 {
        return None;
    }

    let (second, millis) = if let Some(rest) = rest.strip_prefix(':') {
        let second_str = rest.get(..2).unwrap_or(rest);
        let rest = rest.get(2..).unwrap_or("");
        let second = parse_u32(second_str)?;
        if second > 59 {
            return None;
        }
        let millis = if let Some(rest) = rest.strip_prefix('.') {
            let ms_str = rest
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>();
            if ms_str.is_empty() {
                0
            } else {
                let ms = parse_u32(&ms_str).unwrap_or(0);
                ms.min(999)
            }
        } else {
            0
        };
        (second, millis)
    } else {
        (0u32, 0u32)
    };

    let local = CivilDate::new(year, month, day)?.at_hms_milli(hour, minute, second, millis)?;
    local_from_civil(local, runtime)
}

fn is_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_js_regex_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r' | ' ' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

fn is_gantt_ref_id_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b' '
}

fn gantt_ref_id_prefix_len(s: &str) -> usize {
    s.bytes().take_while(|b| is_gantt_ref_id_byte(*b)).count()
}

pub(super) fn relative_ref_ids_range(s: &str, keyword: &str) -> Option<std::ops::Range<usize>> {
    let rest = s.strip_prefix(keyword)?;
    let rest_start = keyword.len();

    let ws_len: usize = rest
        .chars()
        .take_while(|c| is_js_regex_whitespace(*c))
        .map(char::len_utf8)
        .sum();
    if ws_len == 0 {
        return None;
    }

    let mut start = ws_len;
    loop {
        let refs = &rest[start..];
        let id_len = gantt_ref_id_prefix_len(refs);
        if id_len > 0 {
            let start = rest_start + start;
            return Some(start..start + id_len);
        }

        let (previous_start, _) = rest[..start].char_indices().next_back()?;
        if previous_start == 0 {
            return None;
        }
        start = previous_start;
    }
}

pub(super) fn relative_ref_ids<'a>(s: &'a str, keyword: &str) -> Option<&'a str> {
    let range = relative_ref_ids_range(s, keyword)?;
    Some(&s[range])
}

pub(super) fn get_start_date(
    db: &GanttDb,
    date_format: &DayjsFormat,
    raw: &str,
    runtime: &OperationContext,
    control: &OperationControl,
) -> std::result::Result<Option<OffsetDateTime>, GanttTaskError> {
    let s = raw.trim_matches(is_ecmascript_whitespace);

    if let Some(ids) = relative_ref_ids(s, "after") {
        let mut latest: Option<Option<OffsetDateTime>> = None;
        for id in ids.split(' ') {
            let id = id.trim();
            if id.is_empty() {
                continue;
            }
            let Some(task) = db.find_task_by_id(id) else {
                continue;
            };
            if latest.is_none() {
                latest = Some(task.end_time);
                continue;
            }
            let Some(current_best) = latest else {
                continue;
            };
            let (Some(task_end), Some(best_end)) = (task.end_time, current_best) else {
                continue;
            };
            if task_end > best_end {
                latest = Some(Some(task_end));
            }
        }
        return Ok(match latest {
            Some(end) => end,
            None => today_midnight_local(runtime),
        });
    }

    // Mermaid's ganttDb special-cases timestamp formats `x` / `X`: for positive integer strings,
    // it uses `new Date(Number(str))` rather than strict dayjs parsing. This treats the numeric
    // payload as *milliseconds* for both `x` and `X`.
    if date_format.timestamp
        && s.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && let Some((ms, "")) = parse_signed_i64_prefix(s, control)?
        && let Some(dt) = js_date_from_unix_millis(ms)
    {
        return Ok(Some(dt));
    }

    if let Some(dt) = parse_dayjs_like_strict(date_format, s, runtime, control)? {
        return Ok(Some(dt));
    }

    let dt = parse_js_date_fallback(s, runtime)?;
    let year = dt.year();
    if !(-10000..=10000).contains(&year) {
        return Err(GanttSourceIssue::fallback(format!("Invalid date:{s}")).into());
    }
    Ok(Some(dt))
}

pub(super) fn parse_duration(str_: &str) -> (f64, String) {
    let s = str_.trim_matches(is_ecmascript_whitespace);
    let bytes = s.as_bytes();

    let mut end = 0usize;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == 0 {
        return (f64::NAN, "ms".to_string());
    }

    if bytes.get(end) == Some(&b'.') {
        end += 1;
        let fraction_start = end;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == fraction_start {
            return (f64::NAN, "ms".to_string());
        }
    }

    let value = &s[..end];
    let unit = &s[end..];
    if !matches!(unit, "M" | "d" | "h" | "m" | "s" | "w" | "y" | "ms") {
        return (f64::NAN, "ms".to_string());
    }

    (value.parse().unwrap_or(f64::NAN), unit.to_string())
}

fn trunc_f64_to_i64(value: f64) -> Option<i64> {
    const I64_MIN_AS_F64: f64 = -9_223_372_036_854_775_808.0;
    const I64_MAX_EXCLUSIVE_AS_F64: f64 = 9_223_372_036_854_775_808.0;

    if !value.is_finite() {
        return None;
    }
    let truncated = value.trunc();
    if !(I64_MIN_AS_F64..I64_MAX_EXCLUSIVE_AS_F64).contains(&truncated) {
        return None;
    }
    Some(truncated as i64)
}

fn add_milliseconds(dt: OffsetDateTime, value: f64, scale: f64) -> Option<OffsetDateTime> {
    let milliseconds = trunc_f64_to_i64(value * scale)?;
    dt.checked_add_millis(milliseconds)
}

fn add_duration(
    dt: OffsetDateTime,
    value: f64,
    unit: &str,
    runtime: &OperationContext,
) -> Option<OffsetDateTime> {
    if !value.is_finite() {
        return None;
    }
    let result = match unit {
        "ms" => add_milliseconds(dt, value, 1.0),
        "s" => add_milliseconds(dt, value, 1_000.0),
        "m" => add_milliseconds(dt, value, 60_000.0),
        "h" => add_milliseconds(dt, value, 3_600_000.0),
        // Day.js rounds calendar days/weeks with Math.round before the local date setter.
        "d" => add_days_local(dt, trunc_f64_to_i64((value + 0.5).floor())?, runtime),
        "w" => add_days_local(dt, trunc_f64_to_i64((value * 7.0 + 0.5).floor())?, runtime),
        "M" => {
            // Native setMonth truncates the target field, then clamps the original day.
            let month = i64::from(datetime_to_local_civil(dt, runtime).month0());
            let target = trunc_f64_to_i64(month as f64 + value)?;
            add_months_local(dt, target.checked_sub(month)?, runtime)
        }
        "y" => {
            let year = i64::from(datetime_to_local_civil(dt, runtime).year());
            let target = trunc_f64_to_i64(year as f64 + value)?;
            add_years_local(dt, target.checked_sub(year)?, runtime)
        }
        _ => None,
    }?;
    if matches!(unit, "M" | "y") {
        // Day.js clamps through daysInMonth(), which computes the target month's end first.
        let local = datetime_to_local_civil(result, runtime);
        let last_day = merman_model::time::days_in_month(local.year(), local.month());
        let month_end =
            CivilDate::new(local.year(), local.month(), last_day)?.at_hms_milli(23, 59, 59, 999)?;
        let month_end = local_from_civil(month_end, runtime)?;
        if !(-JS_MAX_TIME_MILLIS..=JS_MAX_TIME_MILLIS).contains(&month_end.timestamp_millis()) {
            return None;
        }
    }
    (-JS_MAX_TIME_MILLIS..=JS_MAX_TIME_MILLIS)
        .contains(&result.timestamp_millis())
        .then_some(result)
}

pub(super) fn get_end_date(
    db: &GanttDb,
    prev_time: OffsetDateTime,
    date_format: &DayjsFormat,
    raw: &str,
    inclusive: bool,
    runtime: &OperationContext,
    control: &OperationControl,
) -> OperationControlResult<Option<OffsetDateTime>> {
    let s = raw.trim_matches(is_ecmascript_whitespace);

    if let Some(ids) = relative_ref_ids(s, "until") {
        let mut earliest: Option<Option<OffsetDateTime>> = None;
        for id in ids.split(' ') {
            let id = id.trim();
            if id.is_empty() {
                continue;
            }
            let Some(task) = db.find_task_by_id(id) else {
                continue;
            };
            if earliest.is_none() {
                earliest = Some(task.start_time);
                continue;
            }
            let Some(current_best) = earliest else {
                continue;
            };
            let (Some(task_start), Some(best_start)) = (task.start_time, current_best) else {
                continue;
            };
            if task_start < best_start {
                earliest = Some(Some(task_start));
            }
        }
        return Ok(match earliest {
            Some(start) => start,
            None => today_midnight_local(runtime),
        });
    }

    if let Some(mut dt) = parse_dayjs_like_strict(date_format, s, runtime, control)? {
        if inclusive {
            dt = add_days_local(dt, 1, runtime).unwrap_or(dt);
        }
        return Ok(Some(dt));
    }

    let (value, unit) = parse_duration(s);
    if value.is_finite()
        && let Some(new_dt) = add_duration(prev_time, value, &unit, runtime)
    {
        return Ok(Some(new_dt));
    }

    Ok(Some(prev_time))
}

pub(super) fn is_strict_yyyy_mm_dd(s: &str) -> bool {
    let s = s.trim_matches(is_ecmascript_whitespace);
    let bytes = s.as_bytes();
    if bytes.len() != 10
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || bytes[4] != b'-'
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || bytes[7] != b'-'
        || !bytes[8..].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    s.parse::<CivilDate>().is_ok()
}

pub(super) fn month_short_name(month: u32) -> &'static str {
    match month {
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

pub(super) fn month_long_name(month: u32) -> &'static str {
    match month {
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

pub(super) fn ordinal_suffix(n: u32) -> &'static str {
    let n_mod_100 = n % 100;
    if (11..=13).contains(&n_mod_100) {
        return "th";
    }
    match n % 10 {
        1 => "st",
        2 => "nd",
        3 => "rd",
        _ => "th",
    }
}

pub(super) fn format_dayjs_like(
    dt: OffsetDateTime,
    fmt: &DayjsFormat,
    local: OffsetDateTime,
    work: &mut GanttDateWork<'_>,
) -> std::result::Result<String, GanttTaskError> {
    let civil = local.local_datetime();

    let mut out = String::new();
    for item in &fmt.items {
        let tok = match item {
            DayjsFormatItem::Literal(value) => {
                let mut remaining = value.as_str();
                while !remaining.is_empty() {
                    let end = remaining.floor_char_boundary(GANTT_DATE_WORK_CHECK_INTERVAL);
                    work.charge_steps(end)?;
                    out.push_str(&remaining[..end]);
                    remaining = &remaining[end..];
                }
                continue;
            }
            DayjsFormatItem::Token(tok, _) => tok,
        };
        work.charge_step()?;
        match tok {
            DayjsToken::Year4 => out.push_str(&format!("{:04}", civil.year())),
            DayjsToken::Year2 => out.push_str(&format!("{:02}", (civil.year().rem_euclid(100)))),
            DayjsToken::Month2 => out.push_str(&format!("{:02}", civil.month())),
            DayjsToken::Month1 => out.push_str(&format!("{}", civil.month())),
            DayjsToken::MonthNameShort => out.push_str(month_short_name(civil.month())),
            DayjsToken::MonthNameLong => out.push_str(month_long_name(civil.month())),
            DayjsToken::Day2 => out.push_str(&format!("{:02}", civil.day())),
            DayjsToken::Day1 => out.push_str(&format!("{}", civil.day())),
            DayjsToken::DayOrdinal => {
                let d = civil.day();
                out.push_str(&format!("{d}{}", ordinal_suffix(d)));
            }
            DayjsToken::Hour24_2 => out.push_str(&format!("{:02}", civil.hour())),
            DayjsToken::Hour24_1 => out.push_str(&format!("{}", civil.hour())),
            DayjsToken::Hour12_2 => {
                let mut h = civil.hour() % 12;
                if h == 0 {
                    h = 12;
                }
                out.push_str(&format!("{:02}", h));
            }
            DayjsToken::Hour12_1 => {
                let mut h = civil.hour() % 12;
                if h == 0 {
                    h = 12;
                }
                out.push_str(&format!("{}", h));
            }
            DayjsToken::Minute2 => out.push_str(&format!("{:02}", civil.minute())),
            DayjsToken::Minute1 => out.push_str(&format!("{}", civil.minute())),
            DayjsToken::Second2 => out.push_str(&format!("{:02}", civil.second())),
            DayjsToken::Second1 => out.push_str(&format!("{}", civil.second())),
            DayjsToken::Millis3 => out.push_str(&format!("{:03}", civil.millisecond())),
            DayjsToken::Millis2 => out.push_str(&format!("{:02}", civil.millisecond() / 10)),
            DayjsToken::Millis1 => out.push_str(&format!("{}", civil.millisecond() / 100)),
            DayjsToken::OffsetColon | DayjsToken::OffsetNoColon => {
                let secs = local.offset().seconds();
                let sign = if secs < 0 { '-' } else { '+' };
                let secs = secs.abs();
                let hh = secs / 3600;
                let mm = (secs % 3600) / 60;
                match tok {
                    DayjsToken::OffsetColon => out.push_str(&format!("{sign}{hh:02}:{mm:02}")),
                    DayjsToken::OffsetNoColon => out.push_str(&format!("{sign}{hh:02}{mm:02}")),
                    _ => {}
                }
            }
            DayjsToken::AmPmUpper | DayjsToken::AmPmLower => {
                out.push_str(match (civil.hour() >= 12, *tok == DayjsToken::AmPmUpper) {
                    (false, true) => "AM",
                    (true, true) => "PM",
                    (false, false) => "am",
                    (true, false) => "pm",
                });
            }
            DayjsToken::UnixMs => out.push_str(&dt.timestamp_millis().to_string()),
            DayjsToken::UnixSec => out.push_str(&dt.timestamp_seconds().to_string()),
            DayjsToken::WeekdayLong => out.push_str(civil.weekday().full_name()),
            DayjsToken::WeekdayShort => out.push_str(civil.weekday().short_name()),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::{MermaidConfig, runtime::RuntimePolicy};

    fn runtime() -> OperationContext {
        RuntimePolicy::deterministic().begin_operation().unwrap()
    }

    #[test]
    fn gantt_date_text_tokens_reject_non_ascii_matches_without_panicking() {
        for (pattern, input) in [
            ("ddd", "FRİ"),
            ("dddd", "FRİDAY"),
            ("MMMM", "APRİL"),
            ("MMM", "KAN"),
            ("Do", "1Sİ"),
            ("Do", "1SK"),
            ("A", "Pİ"),
            ("a", "aK"),
        ] {
            let control = OperationControl::new();
            let format = DayjsFormat::compile(pattern, &control).unwrap();
            assert!(
                parse_dayjs_like_strict(&format, input, &runtime(), &control)
                    .unwrap()
                    .is_none()
            );

            let source = format!("gantt\ndateFormat {pattern}\nTask : {input}, 1d");
            let syntax = super::super::parse_gantt_syntax_controlled(
                &source,
                &MermaidConfig::default(),
                false,
                &control,
            )
            .unwrap()
            .unwrap()
            .unwrap();
            assert!(matches!(
                syntax.into_source(runtime(), &control),
                Err(GanttTaskError::Source(_))
            ));
        }

        let control = OperationControl::new();
        let format = DayjsFormat::compile("ddd MMMM Do h A YYYY", &control).unwrap();
        let date =
            parse_dayjs_like_strict(&format, "fRi aPrIl 1ST 2 pM 2024", &runtime(), &control)
                .unwrap()
                .unwrap();
        assert_eq!(date.local_datetime().hour(), 14);
    }

    #[test]
    fn gantt_strict_date_accepts_long_formats() {
        let control = OperationControl::new();
        let runtime = runtime();
        let pattern = format!("{}YYYY", "YYYY/".repeat(128));
        let input = format!("{}2024", "2024/".repeat(128));
        let format = DayjsFormat::compile(&pattern, &control).unwrap();
        assert_eq!(format.items.len(), 257);
        let date = parse_dayjs_like_strict(&format, &input, &runtime, &control)
            .unwrap()
            .unwrap();
        assert_eq!(
            date.local_datetime().date(),
            CivilDate::new(2024, 1, 1).unwrap()
        );

        let format = DayjsFormat::compile(&"SSS".repeat(50_000), &control).unwrap();
        let date = parse_dayjs_like_strict(&format, &"1".repeat(150_000), &runtime, &control)
            .unwrap()
            .unwrap();
        assert_eq!(date.local_datetime().millisecond(), 111);
    }

    #[test]
    fn gantt_strict_date_matches_variable_width_digits_greedily() {
        let control = OperationControl::new();
        let runtime = runtime();
        let format = DayjsFormat::compile("YYYY-MD", &control).unwrap();
        let date = parse_dayjs_like_strict(&format, "2024-111", &runtime, &control)
            .unwrap()
            .unwrap();
        assert_eq!((date.month(), date.local_datetime().day()), (11, 1));
        for input in ["2024-12", "2024-239"] {
            assert!(
                parse_dayjs_like_strict(&format, input, &runtime, &control)
                    .unwrap()
                    .is_none()
            );
        }

        let format = DayjsFormat::compile(&"MD".repeat(60), &control).unwrap();
        let input = format!("{}!", "1".repeat(119));
        assert!(
            parse_dayjs_like_strict(&format, &input, &runtime, &control)
                .unwrap()
                .is_none()
        );
        assert!(
            parse_dayjs_like_strict(&format, &"1".repeat(240), &runtime, &control)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn gantt_compact_dates_reserve_digits_for_fixed_width_tokens() {
        let control = OperationControl::new();
        let runtime = runtime();
        for (pattern, input, expected) in [
            ("YYYY-MM-DD[T]Hmm", "2026-05-05T930", (9, 30, 0, 0)),
            ("YYYY-MM-DD[T]Hmm", "2026-05-05T1930", (19, 30, 0, 0)),
            ("YYYY-MDD[T]hmmA", "2026-505T930PM", (21, 30, 0, 0)),
            ("YYYY-MM-DHH[m]mss", "2026-05-509m307", (9, 3, 7, 0)),
            ("YYYY-MM-DD[T]HmsSS", "2026-05-05T93402", (9, 3, 4, 20)),
            ("YYYY-MM-DD[T]ssmSSS", "2026-05-05T073123", (0, 3, 7, 123)),
        ] {
            let format = DayjsFormat::compile(pattern, &control).unwrap();
            let date = parse_dayjs_like_strict(&format, input, &runtime, &control)
                .unwrap()
                .unwrap_or_else(|| panic!("{input} did not match {pattern}"));
            let time = date.local_datetime();
            assert_eq!(time.date(), CivilDate::new(2026, 5, 5).unwrap());
            assert_eq!(
                (
                    time.hour(),
                    time.minute(),
                    time.second(),
                    time.millisecond()
                ),
                expected
            );
        }
        let format = DayjsFormat::compile("YYYY-MM-DD[T]Hmm", &control).unwrap();
        for input in ["2026-05-05T93", "2026-05-05T960", "2026-05-05T2430"] {
            assert!(
                parse_dayjs_like_strict(&format, input, &runtime, &control)
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn gantt_compact_dates_round_trip_adjacent_numeric_literals() {
        let control = OperationControl::new();
        let runtime = runtime();
        let date = parse_js_date_fallback("2026-05-05T09:30:00", &runtime).unwrap();
        for (pattern, expected) in [
            ("YYYY-MM-DD[T]Hmm[0]", "2026-05-05T9300"),
            ("YYYY-MM-DD[T]H[0]mm", "2026-05-05T9030"),
            ("YYYY-MM-DD[T]Hmm[0end]", "2026-05-05T9300end"),
        ] {
            let format = DayjsFormat::compile(pattern, &control).unwrap();
            let mut work = GanttDateWork {
                control: &control,
                steps: 0,
            };
            let input = format_dayjs_like(date, &format, date, &mut work).unwrap();
            assert_eq!(input, expected);
            assert_eq!(
                parse_dayjs_like_strict(&format, &input, &runtime, &control).unwrap(),
                Some(date)
            );
        }
    }

    #[test]
    fn gantt_strict_date_checks_cancellation_at_entry_and_inside_long_tokens() {
        let runtime = runtime();
        let compile_control = OperationControl::new();
        let control = OperationControl::new();
        let format = DayjsFormat::compile("YYYY", &compile_control).unwrap();
        control.cancel();
        assert!(parse_dayjs_like_strict(&format, "2024", &runtime, &control).is_err());

        let literal = "界".repeat(256);
        let literal_format = format!("[{literal}]YYYY");
        for (pattern, input) in [
            (literal_format.as_str(), format!("{literal}2024")),
            ("x", format!("{}1", "0".repeat(768))),
            ("X", format!("-{}1", "0".repeat(768))),
        ] {
            let format = DayjsFormat::compile(pattern, &compile_control).unwrap();
            assert!(
                parse_dayjs_like_strict(&format, &input, &runtime, &compile_control)
                    .unwrap()
                    .is_some()
            );
            let control = OperationControl::new();
            control.cancel_after_checkpoints(1);
            assert!(parse_dayjs_like_strict(&format, &input, &runtime, &control).is_err());
        }
    }
}

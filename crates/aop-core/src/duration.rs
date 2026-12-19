//! Parsing and formatting of duration strings such as `5d`, `2 wks`, `4h`.

use crate::parity::LagFormat;
use crate::{MINUTES_PER_DAY, MINUTES_PER_MONTH, MINUTES_PER_WEEK};

/// The duration unit a value is entered and displayed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DurationUnit {
    Minutes,
    Hours,
    Days,
    Weeks,
    Months,
}

/// How long a day, a week and a month of working time are when a duration
/// is typed or shown: Project's "Hours per day", "Hours per week" and "Days
/// per month" (Options > Schedule), which convert units and nothing else.
/// The calendars still decide when work happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DurationUnits {
    pub minutes_per_day: i64,
    pub minutes_per_week: i64,
    pub minutes_per_month: i64,
}

impl DurationUnits {
    /// Project's defaults, 8 hours, 40 hours and 20 days, which are the
    /// crate's constants: a plan that never changed them reads and writes
    /// every duration as it always has.
    pub const DEFAULT: DurationUnits = DurationUnits {
        minutes_per_day: MINUTES_PER_DAY,
        minutes_per_week: MINUTES_PER_WEEK,
        minutes_per_month: MINUTES_PER_MONTH,
    };

    /// The units a plan's options set. A value of zero or less, which no
    /// options page can produce but a damaged file could, falls back to the
    /// default rather than dividing by it.
    pub fn of(options: &crate::parity::ProjectOptions) -> DurationUnits {
        let day = if options.minutes_per_day > 0 { options.minutes_per_day } else { MINUTES_PER_DAY };
        let week = if options.minutes_per_week > 0 { options.minutes_per_week } else { MINUTES_PER_WEEK };
        let month = match i64::from(options.days_per_month) {
            0 => MINUTES_PER_MONTH,
            days => days * day,
        };
        DurationUnits { minutes_per_day: day, minutes_per_week: week, minutes_per_month: month }
    }

    /// Working minutes in one `unit`.
    pub fn minutes(self, unit: DurationUnit) -> i64 {
        match unit {
            DurationUnit::Minutes => 1,
            DurationUnit::Hours => 60,
            DurationUnit::Days => self.minutes_per_day,
            DurationUnit::Weeks => self.minutes_per_week,
            DurationUnit::Months => self.minutes_per_month,
        }
    }
}

impl Default for DurationUnits {
    fn default() -> Self {
        DurationUnits::DEFAULT
    }
}

impl crate::model::Project {
    /// The plan's duration units, from its options.
    pub fn duration_units(&self) -> DurationUnits {
        DurationUnits::of(&self.options)
    }
}

impl DurationUnit {
    /// Working minutes in one of this unit at Project's default lengths.
    /// A plan's own lengths are `DurationUnits::minutes`.
    pub fn minutes(self) -> i64 {
        DurationUnits::DEFAULT.minutes(self)
    }

    /// Every unit, in the order a picker should offer them.
    pub const ALL: [DurationUnit; 5] = [
        DurationUnit::Minutes,
        DurationUnit::Hours,
        DurationUnit::Days,
        DurationUnit::Weeks,
        DurationUnit::Months,
    ];

    /// Read a unit back from its plural, which is what a picker stores.
    pub fn from_plural(text: &str) -> Option<DurationUnit> {
        DurationUnit::ALL
            .into_iter()
            .find(|unit| unit.plural().eq_ignore_ascii_case(text))
    }

    pub fn singular(self) -> &'static str {
        match self {
            DurationUnit::Minutes => "min",
            DurationUnit::Hours => "hr",
            DurationUnit::Days => "day",
            DurationUnit::Weeks => "wk",
            DurationUnit::Months => "mon",
        }
    }

    pub fn plural(self) -> &'static str {
        match self {
            DurationUnit::Minutes => "mins",
            DurationUnit::Hours => "hrs",
            DurationUnit::Days => "days",
            DurationUnit::Weeks => "wks",
            DurationUnit::Months => "mons",
        }
    }
}

/// Wall-clock minutes in one elapsed unit, as Project counts them: an elapsed
/// day is 24 hours, an elapsed week seven of those and an elapsed month
/// thirty, whatever the calendar says about nights and weekends.
fn elapsed_minutes(unit: DurationUnit) -> i64 {
    match unit {
        DurationUnit::Minutes => 1,
        DurationUnit::Hours => 60,
        DurationUnit::Days => 24 * 60,
        DurationUnit::Weeks => 7 * 24 * 60,
        DurationUnit::Months => 30 * 24 * 60,
    }
}

/// Project's elapsed abbreviations: `emin`, `ehr`, `eday`, `ewk`, `emon`.
fn elapsed_label(unit: DurationUnit, plural: bool) -> &'static str {
    match (unit, plural) {
        (DurationUnit::Minutes, false) => "emin",
        (DurationUnit::Minutes, true) => "emins",
        (DurationUnit::Hours, false) => "ehr",
        (DurationUnit::Hours, true) => "ehrs",
        (DurationUnit::Days, false) => "eday",
        (DurationUnit::Days, true) => "edays",
        (DurationUnit::Weeks, false) => "ewk",
        (DurationUnit::Weeks, true) => "ewks",
        (DurationUnit::Months, false) => "emon",
        (DurationUnit::Months, true) => "emons",
    }
}

/// A duration as typed: how long, whether it is a guess, and whether it runs
/// on the wall clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedDuration {
    /// Working minutes, or wall-clock minutes when `elapsed` is set.
    pub minutes: i64,
    pub estimated: bool,
    /// Typed with an `e` unit, such as `3ed`. Belongs in
    /// `Task::elapsed_duration` or `LagFormat::Elapsed`.
    pub elapsed: bool,
}

fn unit_from_suffix(suffix: &str) -> Option<DurationUnit> {
    match suffix.trim().to_ascii_lowercase().as_str() {
        "" => None,
        "m" | "min" | "mins" | "minute" | "minutes" => Some(DurationUnit::Minutes),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(DurationUnit::Hours),
        "d" | "dy" | "day" | "days" => Some(DurationUnit::Days),
        "w" | "wk" | "wks" | "week" | "weeks" => Some(DurationUnit::Weeks),
        "mo" | "mon" | "mons" | "month" | "months" => Some(DurationUnit::Months),
        _ => None,
    }
}

/// Parse a duration into working minutes. A bare number is read as days, which
/// matches the default unit in Microsoft Project.
///
/// Accepts `5`, `5d`, `5 days`, `1.5w`, `30 mins`, and a trailing `?` for an
/// estimated duration (the flag is returned separately).
pub fn parse_duration(input: &str) -> Option<(i64, bool)> {
    parse_duration_in(input, DurationUnit::Days)
}

/// Parse a duration whose bare numbers mean `default_unit`.
///
/// The plan's own duration column means days when nothing says otherwise, and
/// that is what `parse_duration` gives. A work column means hours, and a
/// column in somebody else's spreadsheet headed "Hours" means what it says, so
/// the reader of a foreign sheet has to be able to name the unit rather than
/// inherit Project's default and quietly multiply everything by eight.
pub fn parse_duration_in(input: &str, default_unit: DurationUnit) -> Option<(i64, bool)> {
    parse_duration_with(input, default_unit, DurationUnits::DEFAULT)
}

/// `parse_duration_in` at a plan's own day, week and month lengths.
pub fn parse_duration_with(input: &str, default_unit: DurationUnit, units: DurationUnits) -> Option<(i64, bool)> {
    // A working-time column has nowhere to put wall-clock time, and reading
    // `3ed` as three working days would be quietly wrong, so it is refused.
    let parsed = parse_duration_any_with(input, default_unit, units)?;
    (!parsed.elapsed).then_some((parsed.minutes, parsed.estimated))
}

/// Parse a duration that may be elapsed.
///
/// Project marks wall-clock time with a leading `e` on the unit: `3ed` is
/// three 24-hour days, `2ew` two calendar weeks, `1emo` thirty days. A bare
/// number still means `default_unit` of working time.
pub fn parse_duration_any(input: &str, default_unit: DurationUnit) -> Option<ParsedDuration> {
    parse_duration_any_with(input, default_unit, DurationUnits::DEFAULT)
}

/// `parse_duration_any` at a plan's own day, week and month lengths. Elapsed
/// units are wall-clock time and do not depend on them.
pub fn parse_duration_any_with(input: &str, default_unit: DurationUnit, units: DurationUnits) -> Option<ParsedDuration> {
    let raw = input.trim();
    if raw.is_empty() {
        return None;
    }
    let estimated = raw.ends_with('?');
    let raw = raw.trim_end_matches('?').trim();

    let split_at = raw
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',' || c == '-'))
        .unwrap_or(raw.len());
    let (number, suffix) = raw.split_at(split_at);

    let value: f64 = number.replace(',', "").parse().ok()?;
    if value < 0.0 {
        return None;
    }
    let suffix = suffix.trim().to_ascii_lowercase();
    // `e` on its own is not a unit, and neither is a word that merely starts
    // with one, so the elapsed reading is only taken when what follows it is
    // a unit in its own right.
    let elapsed_unit = suffix
        .strip_prefix('e')
        .filter(|rest| !rest.is_empty())
        .and_then(unit_from_suffix);
    let (minutes_per, elapsed) = match elapsed_unit {
        Some(unit) => (elapsed_minutes(unit), true),
        None => (units.minutes(unit_from_suffix(&suffix).unwrap_or(default_unit)), false),
    };

    Some(ParsedDuration {
        minutes: (value * minutes_per as f64).round() as i64,
        estimated,
        elapsed,
    })
}

/// Render wall-clock minutes the way Project shows an elapsed duration: the
/// largest elapsed unit that divides cleanly, so 10080 minutes reads `1 ewk`.
pub fn format_elapsed_duration(minutes: i64, estimated: bool) -> String {
    let mark = if estimated { "?" } else { "" };
    if minutes == 0 {
        return format!("0 edays{mark}");
    }
    let unit = [DurationUnit::Weeks, DurationUnit::Days, DurationUnit::Hours]
        .into_iter()
        .find(|&unit| minutes % elapsed_minutes(unit) == 0)
        .unwrap_or(DurationUnit::Minutes);
    let whole = minutes / elapsed_minutes(unit);
    format!("{whole} {}{mark}", elapsed_label(unit, whole != 1))
}

/// A lag the way Project writes it: working time, `2 edays` for elapsed time,
/// and `50%` for a share of the predecessor. Negative for a lead.
pub fn format_lag(minutes: i64, format: LagFormat) -> String {
    format_lag_with(minutes, format, DurationUnits::DEFAULT)
}

/// `format_lag` at a plan's own day, week and month lengths.
pub fn format_lag_with(minutes: i64, format: LagFormat, units: DurationUnits) -> String {
    let sign = if minutes < 0 { "-" } else { "" };
    let size = minutes.abs();
    match format {
        LagFormat::Working => format!("{sign}{}", format_duration_with(size, false, units)),
        LagFormat::Elapsed => format!("{sign}{}", format_elapsed_duration(size, false)),
        LagFormat::PercentOfPredecessor => format!("{sign}{size}%"),
    }
}

/// Read a typed lag: `2d`, `-1d`, `2ed`, `50%`, with an optional leading
/// sign. Nothing at all reads as no lag, and a half typed one as `None`, so a
/// lag box can commit as it is typed.
pub fn parse_lag(text: &str) -> Option<(i64, LagFormat)> {
    parse_lag_with(text, DurationUnits::DEFAULT)
}

/// `parse_lag` at a plan's own day, week and month lengths.
pub fn parse_lag_with(text: &str, units: DurationUnits) -> Option<(i64, LagFormat)> {
    let trimmed = text.trim();
    let negative = trimmed.starts_with('-');
    let body = trimmed.trim_start_matches(['-', '+']).trim();
    if body.is_empty() {
        return Some((0, LagFormat::Working));
    }
    let signed = |value: i64| if negative { -value } else { value };
    if let Some(percent) = body.strip_suffix('%') {
        let value: f64 = percent.trim().parse().ok()?;
        return Some((signed(value.round() as i64), LagFormat::PercentOfPredecessor));
    }
    let parsed = parse_duration_any_with(body, DurationUnit::Days, units)?;
    let format = if parsed.elapsed { LagFormat::Elapsed } else { LagFormat::Working };
    Some((signed(parsed.minutes), format))
}

/// Render working minutes the way the duration column does: the largest unit
/// that divides cleanly, so 2400 minutes reads as `1 wk` rather than `5 days`.
pub fn format_duration(minutes: i64) -> String {
    format_duration_flagged(minutes, false)
}

pub fn format_duration_flagged(minutes: i64, estimated: bool) -> String {
    format_duration_with(minutes, estimated, DurationUnits::DEFAULT)
}

/// `format_duration_flagged` at a plan's own day, week and month lengths,
/// so a plan of 7.5 hour days shows 450 minutes as `1 day`.
pub fn format_duration_with(minutes: i64, estimated: bool, units: DurationUnits) -> String {
    let mark = if estimated { "?" } else { "" };
    if minutes == 0 {
        return format!("0 days{mark}");
    }

    let unit = if minutes % units.minutes_per_week == 0 {
        DurationUnit::Weeks
    } else if minutes % units.minutes_per_day == 0 {
        DurationUnit::Days
    } else if minutes % 60 == 0 {
        DurationUnit::Hours
    } else {
        DurationUnit::Minutes
    };

    let per = units.minutes(unit);
    let whole = minutes / per;
    let remainder = minutes % per;

    if remainder == 0 {
        let label = if whole == 1 { unit.singular() } else { unit.plural() };
        format!("{whole} {label}{mark}")
    } else {
        let value = minutes as f64 / per as f64;
        format!("{value:.2} {}{mark}", unit.plural())
    }
}

/// Render minutes as a work amount, which is always shown in hours.
pub fn format_work(minutes: i64) -> String {
    if minutes % 60 == 0 {
        format!("{} hrs", minutes / 60)
    } else {
        format!("{:.1} hrs", minutes as f64 / 60.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_of_short_days_reads_and_shows_its_own_day() {
        // Project with Hours per day 7.5, Hours per week 37.5, Days per month
        // 20: "2d" is 15 hours, 450 minutes shows as 1 day, a week is 37.5h.
        let options = crate::parity::ProjectOptions {
            minutes_per_day: 450,
            minutes_per_week: 2250,
            ..Default::default()
        };
        let units = DurationUnits::of(&options);
        assert_eq!(parse_duration_with("2d", DurationUnit::Days, units), Some((900, false)));
        assert_eq!(parse_duration_with("1w", DurationUnit::Days, units), Some((2250, false)));
        assert_eq!(parse_duration_with("1mo", DurationUnit::Days, units), Some((9000, false)));
        assert_eq!(format_duration_with(450, false, units), "1 day");
        assert_eq!(format_duration_with(2250, false, units), "1 wk");
        assert_eq!(format_lag_with(-900, LagFormat::Working, units), "-2 days");
        assert_eq!(parse_lag_with("3d", units), Some((1350, LagFormat::Working)));
        // Elapsed time is wall-clock time whatever the working day is.
        assert_eq!(parse_lag_with("1ed", units), Some((1440, LagFormat::Elapsed)));
    }

    #[test]
    fn default_units_are_the_old_constants() {
        // Old plans carry the default options, and must read exactly as
        // before the options were wired in.
        let units = DurationUnits::of(&crate::parity::ProjectOptions::default());
        assert_eq!(units, DurationUnits::DEFAULT);
        for text in ["5", "3d?", "2w", "1mo", "4h", "90m", "1.5d"] {
            assert_eq!(parse_duration_with(text, DurationUnit::Days, units), parse_duration(text), "{text}");
        }
        for minutes in [0, 30, 60, 480, 2400, 9600, 1000] {
            assert_eq!(format_duration_with(minutes, false, units), format_duration(minutes));
        }
    }

    #[test]
    fn bare_numbers_are_days() {
        assert_eq!(parse_duration("5"), Some((2400, false)));
    }

    #[test]
    fn suffixes_are_understood() {
        assert_eq!(parse_duration("5d"), Some((2400, false)));
        assert_eq!(parse_duration("1w"), Some((2400, false)));
        assert_eq!(parse_duration("4 hrs"), Some((240, false)));
        assert_eq!(parse_duration("90 mins"), Some((90, false)));
    }

    #[test]
    fn a_bare_number_takes_the_unit_the_caller_names() {
        // A column headed "Hours" holding 8 means a day of work, not eight of
        // them. The suffix still wins when there is one.
        assert_eq!(parse_duration_in("8", DurationUnit::Hours), Some((480, false)));
        assert_eq!(parse_duration_in("2", DurationUnit::Weeks), Some((4800, false)));
        assert_eq!(parse_duration_in("3d", DurationUnit::Hours), Some((1440, false)));
    }

    #[test]
    fn estimated_flag_round_trips() {
        assert_eq!(parse_duration("3d?"), Some((1440, true)));
        assert_eq!(format_duration_flagged(1440, true), "3 days?");
    }

    #[test]
    fn elapsed_units_are_wall_clock() {
        let any = |text| parse_duration_any(text, DurationUnit::Days).unwrap();
        assert_eq!(any("3ed"), ParsedDuration { minutes: 3 * 1440, estimated: false, elapsed: true });
        assert_eq!(any("12eh").minutes, 720);
        assert_eq!(any("2ew").minutes, 2 * 10080);
        assert_eq!(any("1emo").minutes, 30 * 1440);
        assert_eq!(any("90emin").minutes, 90);
        assert!(any("2 edays?").estimated);
        // Plain units are still working time.
        assert_eq!(any("3d"), ParsedDuration { minutes: 1440, estimated: false, elapsed: false });
        // The working-time parser refuses what it cannot hold.
        assert_eq!(parse_duration("3ed"), None);
    }

    #[test]
    fn elapsed_durations_format_in_elapsed_units() {
        assert_eq!(format_elapsed_duration(1440, false), "1 eday");
        assert_eq!(format_elapsed_duration(3 * 1440, true), "3 edays?");
        assert_eq!(format_elapsed_duration(10080, false), "1 ewk");
        assert_eq!(format_elapsed_duration(120, false), "2 ehrs");
        assert_eq!(format_elapsed_duration(45, false), "45 emins");
        assert_eq!(format_elapsed_duration(0, false), "0 edays");
    }

    #[test]
    fn formatting_picks_the_largest_clean_unit() {
        assert_eq!(format_duration(0), "0 days");
        assert_eq!(format_duration(480), "1 day");
        assert_eq!(format_duration(1440), "3 days");
        assert_eq!(format_duration(2400), "1 wk");
        assert_eq!(format_duration(240), "4 hrs");
        assert_eq!(format_duration(90), "90 mins");
    }
}

//! Project's Timescale dialog: up to three tiers, each with a unit from
//! minutes to years, a count, a label format and an alignment, the size of
//! the whole scale, and how nonworking time is shown.
//!
//! The ticks are worked out here so the rules (where a week starts, which
//! month a fiscal quarter begins in, how a third of a month is cut) are
//! pinned by tests and the chart only has to draw them.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike, Weekday};
use serde::{Deserialize, Serialize};

/// The units a tier can count in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub enum TimeUnit {
    Minutes,
    Hours,
    #[default]
    Days,
    Weeks,
    ThirdsOfMonths,
    Months,
    Quarters,
    HalfYears,
    Years,
}

impl TimeUnit {
    pub const ALL: [TimeUnit; 9] = [
        TimeUnit::Years,
        TimeUnit::HalfYears,
        TimeUnit::Quarters,
        TimeUnit::Months,
        TimeUnit::ThirdsOfMonths,
        TimeUnit::Weeks,
        TimeUnit::Days,
        TimeUnit::Hours,
        TimeUnit::Minutes,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TimeUnit::Minutes => "Minutes",
            TimeUnit::Hours => "Hours",
            TimeUnit::Days => "Days",
            TimeUnit::Weeks => "Weeks",
            TimeUnit::ThirdsOfMonths => "Thirds of Months",
            TimeUnit::Months => "Months",
            TimeUnit::Quarters => "Quarters",
            TimeUnit::HalfYears => "Half Years",
            TimeUnit::Years => "Years",
        }
    }

    /// Pixels a day takes when this unit is the lowest tier shown, counted
    /// once, at 100%. Chosen so each unit's column is about as wide as the
    /// chart's own zoom levels draw it: a day 26 pixels, a week 63, a month
    /// about 103, a quarter about 118.
    pub fn px_per_day(self) -> f64 {
        match self {
            TimeUnit::Minutes => 12.0 * 1440.0,
            TimeUnit::Hours => 36.0 * 24.0,
            TimeUnit::Days => 26.0,
            TimeUnit::Weeks => 9.0,
            TimeUnit::ThirdsOfMonths => 4.0,
            TimeUnit::Months => 3.4,
            TimeUnit::Quarters => 1.3,
            TimeUnit::HalfYears => 0.66,
            TimeUnit::Years => 0.38,
        }
    }

    /// The label formats offered for this unit, the first being its default.
    pub fn formats(self) -> &'static [LabelFormat] {
        use LabelFormat as L;
        match self {
            TimeUnit::Minutes => &[L::Minute, L::HourMinute, L::None],
            TimeUnit::Hours => &[L::HourMinute, L::Hour12, L::DayHour, L::None],
            TimeUnit::Days => &[L::WeekdayInitial, L::WeekdayShort, L::WeekdayLong, L::DayOfMonth, L::WeekdayDayMonth, L::DateShort, L::DayMonthYear, L::DateLong, L::None],
            TimeUnit::Weeks => &[L::DayMonthYear, L::DayOfMonth, L::DayMonth, L::DateShort, L::WeekNumber, L::DateLong, L::None],
            TimeUnit::ThirdsOfMonths => &[L::Third, L::MonthThird, L::DayOfMonth, L::DayMonth, L::None],
            TimeUnit::Months => &[L::MonthShort, L::MonthLong, L::MonthInitial, L::MonthYear, L::MonthLongYear, L::None],
            TimeUnit::Quarters => &[L::QuarterYear, L::Quarter, L::QuarterLong, L::None],
            TimeUnit::HalfYears => &[L::HalfYear, L::Half, L::None],
            TimeUnit::Years => &[L::Year, L::YearShort, L::None],
        }
    }
}

/// How a tick's label is written. The examples are what each gives for
/// Tuesday 27 January 2026 at 08:00.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LabelFormat {
    /// No label.
    None,
    /// "15", minutes past the hour.
    Minute,
    /// "08:00".
    HourMinute,
    /// "8 AM".
    Hour12,
    /// "Tue 08:00".
    DayHour,
    /// "T".
    #[default]
    WeekdayInitial,
    /// "Tue".
    WeekdayShort,
    /// "Tuesday".
    WeekdayLong,
    /// "27".
    DayOfMonth,
    /// "Tue 27/01".
    WeekdayDayMonth,
    /// "27 Jan".
    DayMonth,
    /// "27/01/26".
    DateShort,
    /// "27 Jan '26".
    DayMonthYear,
    /// "January 27, 2026".
    DateLong,
    /// "Week 5".
    WeekNumber,
    /// "B", "M" or "E": the beginning, middle or end third.
    Third,
    /// "Jan B".
    MonthThird,
    /// "J".
    MonthInitial,
    /// "Jan".
    MonthShort,
    /// "January".
    MonthLong,
    /// "Jan 2026".
    MonthYear,
    /// "January 2026".
    MonthLongYear,
    /// "Q1".
    Quarter,
    /// "Q1 2026".
    QuarterYear,
    /// "1st Quarter".
    QuarterLong,
    /// "H1".
    Half,
    /// "H1 2026".
    HalfYear,
    /// "2026".
    Year,
    /// "'26".
    YearShort,
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const MONTHS_LONG: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];
const DAY_INITIALS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];

impl LabelFormat {
    /// The label for a tick beginning at `at`. Quarters, halves and years
    /// count from the fiscal year's first month (1 for the calendar year).
    pub fn write(self, at: NaiveDateTime, fiscal: FiscalYear) -> String {
        let d = at.date();
        let month = MONTHS[d.month0() as usize];
        let (fy, fm0) = fiscal.of(d);
        let quarter = fm0 / 3 + 1;
        let half = fm0 / 6 + 1;
        let third = match d.day() {
            1..=10 => "B",
            11..=20 => "M",
            _ => "E",
        };
        match self {
            LabelFormat::None => String::new(),
            LabelFormat::Minute => format!("{:02}", at.minute()),
            LabelFormat::HourMinute => at.format("%H:%M").to_string(),
            LabelFormat::Hour12 => at.format("%-I %p").to_string(),
            LabelFormat::DayHour => at.format("%a %H:%M").to_string(),
            LabelFormat::WeekdayInitial => DAY_INITIALS[d.weekday().num_days_from_monday() as usize].to_string(),
            LabelFormat::WeekdayShort => d.format("%a").to_string(),
            LabelFormat::WeekdayLong => d.format("%A").to_string(),
            LabelFormat::DayOfMonth => d.day().to_string(),
            LabelFormat::WeekdayDayMonth => d.format("%a %d/%m").to_string(),
            LabelFormat::DayMonth => format!("{} {month}", d.day()),
            LabelFormat::DateShort => d.format("%d/%m/%y").to_string(),
            LabelFormat::DayMonthYear => format!("{} {month} '{:02}", d.day(), d.year() % 100),
            LabelFormat::DateLong => format!("{} {}, {}", MONTHS_LONG[d.month0() as usize], d.day(), d.year()),
            LabelFormat::WeekNumber => format!("Week {}", d.iso_week().week()),
            LabelFormat::Third => third.to_string(),
            LabelFormat::MonthThird => format!("{month} {third}"),
            LabelFormat::MonthInitial => month[..1].to_string(),
            LabelFormat::MonthShort => month.to_string(),
            LabelFormat::MonthLong => MONTHS_LONG[d.month0() as usize].to_string(),
            LabelFormat::MonthYear => format!("{month} {}", d.year()),
            LabelFormat::MonthLongYear => format!("{} {}", MONTHS_LONG[d.month0() as usize], d.year()),
            LabelFormat::Quarter => format!("Q{quarter}"),
            LabelFormat::QuarterYear => format!("Q{quarter} {fy}"),
            LabelFormat::QuarterLong => {
                let nth = ["1st", "2nd", "3rd", "4th"][(quarter - 1) as usize];
                format!("{nth} Quarter")
            }
            LabelFormat::Half => format!("H{half}"),
            LabelFormat::HalfYear => format!("H{half} {fy}"),
            LabelFormat::Year => fy.to_string(),
            LabelFormat::YearShort => format!("'{:02}", fy.rem_euclid(100)),
        }
    }

    /// The label for the dialog's list: what it gives for one fixed date.
    pub fn example(self) -> String {
        let sample = NaiveDate::from_ymd_opt(2026, 1, 27).and_then(|d| d.and_hms_opt(8, 0, 0)).unwrap_or_default();
        match self {
            LabelFormat::None => "(none)".into(),
            other => other.write(sample, FiscalYear::CALENDAR),
        }
    }
}

/// Where the plan's fiscal year begins and how its years are named, from
/// Project's Options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FiscalYear {
    /// The first month, 1 to 12.
    pub month: u32,
    /// Name a fiscal year after the calendar year it starts in. Project's
    /// default is the year it ends in.
    pub starting_year: bool,
}

impl FiscalYear {
    pub const CALENDAR: FiscalYear = FiscalYear { month: 1, starting_year: false };

    /// The fiscal year a date falls in, by name, and how many months into
    /// it the date is.
    pub fn of(self, date: NaiveDate) -> (i32, u32) {
        let start = self.month.clamp(1, 12) - 1;
        let month0 = date.month0();
        let (began, into) = if month0 >= start { (date.year(), month0 - start) } else { (date.year() - 1, month0 + 12 - start) };
        // A year beginning in January starts and ends in the same year.
        let named = if start == 0 || self.starting_year { began } else { began + 1 };
        (named, into)
    }
}

/// Where a tier's labels sit in their cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TierAlign {
    Left,
    #[default]
    Center,
    Right,
}

/// One tier of the timescale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tier {
    pub unit: TimeUnit,
    /// How many units one cell holds, 1 or more.
    #[serde(default = "one")]
    pub count: u16,
    #[serde(default)]
    pub label: LabelFormat,
    #[serde(default)]
    pub align: TierAlign,
    /// Whether cells are ruled off from each other.
    #[serde(default = "yes")]
    pub tick_lines: bool,
    /// Whether quarters, halves and years count from the fiscal year start.
    #[serde(default)]
    pub fiscal: bool,
}

fn one() -> u16 {
    1
}

fn yes() -> bool {
    true
}

impl Tier {
    pub fn new(unit: TimeUnit, label: LabelFormat) -> Self {
        Tier { unit, count: 1, label, align: TierAlign::Center, tick_lines: true, fiscal: false }
    }
}

/// How nonworking time is shown on the chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum NonworkingDraw {
    #[default]
    Behind,
    InFront,
    DoNotDraw,
}

impl NonworkingDraw {
    pub const ALL: [NonworkingDraw; 3] = [NonworkingDraw::Behind, NonworkingDraw::InFront, NonworkingDraw::DoNotDraw];

    pub fn label(self) -> &'static str {
        match self {
            NonworkingDraw::Behind => "Behind task bars",
            NonworkingDraw::InFront => "In front of task bars",
            NonworkingDraw::DoNotDraw => "Do not draw",
        }
    }
}

/// The Timescale dialog's settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timescale {
    /// How many tiers are shown: 1 is the middle tier alone, 2 the middle
    /// and bottom, 3 all three, as Project's Show list has them.
    pub tiers: u8,
    pub top: Tier,
    pub middle: Tier,
    pub bottom: Tier,
    /// The width of the scale as a percentage of the unit's own, 25 to 1000.
    #[serde(default = "hundred")]
    pub size: u16,
    /// Whether a line separates the tiers.
    #[serde(default = "yes")]
    pub separator: bool,
    #[serde(default)]
    pub nonworking: NonworkingDraw,
    /// Empty for the theme's shading.
    #[serde(default)]
    pub nonworking_colour: String,
    /// The calendar whose nonworking time is shaded; empty for the plan's.
    #[serde(default)]
    pub calendar: String,
    /// The zoom level the scale was set at. Zooming in or out replaces the
    /// tiers with that zoom's, as it does in Project; this is how the chart
    /// knows the planner has zoomed since.
    #[serde(default)]
    pub zoom: String,
}

fn hundred() -> u16 {
    100
}

impl Timescale {
    /// The scale each of the chart's zoom levels draws: the zoom's own two
    /// tiers, middle and bottom.
    pub fn preset(zoom: &str) -> Timescale {
        use LabelFormat as L;
        use TimeUnit as U;
        let (middle, bottom) = match zoom {
            "Hours" => (Tier::new(U::Days, L::WeekdayDayMonth), Tier::new(U::Hours, L::Hour12)),
            "Thirds of Months" => (Tier::new(U::Months, L::MonthYear), Tier::new(U::ThirdsOfMonths, L::Third)),
            "Half Years" => (Tier::new(U::Years, L::Year), Tier::new(U::HalfYears, L::Half)),
            "Years" => (Tier::new(U::Years, L::Year), Tier::new(U::Years, L::Year)),
            "Weeks" => (Tier::new(U::Months, L::MonthYear), Tier::new(U::Weeks, L::DayOfMonth)),
            "Months" => (Tier::new(U::Quarters, L::QuarterYear), Tier::new(U::Months, L::MonthShort)),
            "Quarters" => (Tier::new(U::Years, L::Year), Tier::new(U::Quarters, L::Quarter)),
            _ => (Tier::new(U::Weeks, L::DayMonthYear), Tier::new(U::Days, L::WeekdayInitial)),
        };
        // The chart has always ruled between the upper tier's cells and not
        // the lower's: a line between every day turns the heading into a
        // grid, and a heading is supposed to read as one bar.
        let bottom = Tier { tick_lines: false, ..bottom };
        Timescale {
            // A year over years says it twice; Years is the one-tier preset.
            tiers: if zoom == "Years" { 1 } else { 2 },
            top: Tier::new(U::Years, L::Year),
            middle,
            bottom,
            size: 100,
            separator: true,
            nonworking: NonworkingDraw::Behind,
            nonworking_colour: String::new(),
            calendar: String::new(),
            zoom: zoom.to_string(),
        }
    }

    /// The tiers shown, top first.
    pub fn shown(&self) -> Vec<&Tier> {
        match self.tiers {
            0 | 1 => vec![&self.middle],
            2 => vec![&self.middle, &self.bottom],
            _ => vec![&self.top, &self.middle, &self.bottom],
        }
    }

    /// Pixels per day: set by the lowest tier shown, its count and the size.
    pub fn px_per_day(&self) -> f64 {
        let lowest = self.shown().last().map_or(&self.middle, |t| *t);
        lowest.unit.px_per_day() / lowest.count.max(1) as f64 * self.size.clamp(25, 1000) as f64 / 100.0
    }
}

/// One cell of a tier.
#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub from: NaiveDateTime,
    pub to: NaiveDateTime,
    pub label: String,
}

/// More cells than this in one tier are not made: a minute scale over a long
/// plan would otherwise be millions of them. The scale stops there.
pub const MAX_TICKS: usize = 200_000;

fn midnight(date: NaiveDate) -> NaiveDateTime {
    date.and_hms_opt(0, 0, 0).unwrap_or_default()
}

fn month_start(year: i32, month0: i32) -> NaiveDate {
    let year = year + month0.div_euclid(12);
    let month = month0.rem_euclid(12) as u32 + 1;
    NaiveDate::from_ymd_opt(year, month, 1).unwrap_or_default()
}

/// The start of the unit holding `at`.
fn align(unit: TimeUnit, at: NaiveDateTime, week_start: Weekday, fiscal: FiscalYear) -> NaiveDateTime {
    let d = at.date();
    let start0 = fiscal.month.clamp(1, 12) as i32 - 1;
    // Months counted from the fiscal year start, so a quarter or half begins
    // a whole number of quarters or halves after it.
    let months_in = |span: i32| {
        let from_start = (d.month0() as i32 - start0).rem_euclid(12);
        month_start(d.year(), d.month0() as i32 - from_start % span)
    };
    match unit {
        TimeUnit::Minutes => at.with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(at),
        TimeUnit::Hours => at.date().and_hms_opt(at.hour(), 0, 0).unwrap_or(at),
        TimeUnit::Days => midnight(d),
        TimeUnit::Weeks => {
            let back = (7 + d.weekday().num_days_from_monday() as i64 - week_start.num_days_from_monday() as i64) % 7;
            midnight(d - Duration::days(back))
        }
        TimeUnit::ThirdsOfMonths => {
            let day = match d.day() {
                1..=10 => 1,
                11..=20 => 11,
                _ => 21,
            };
            midnight(NaiveDate::from_ymd_opt(d.year(), d.month(), day).unwrap_or(d))
        }
        TimeUnit::Months => midnight(month_start(d.year(), d.month0() as i32)),
        TimeUnit::Quarters => midnight(months_in(3)),
        TimeUnit::HalfYears => midnight(months_in(6)),
        TimeUnit::Years => midnight(months_in(12)),
    }
}

/// The start of the next unit after the aligned `at`.
fn step(unit: TimeUnit, at: NaiveDateTime) -> NaiveDateTime {
    let d = at.date();
    let months = |n: i32| midnight(month_start(d.year(), d.month0() as i32 + n));
    match unit {
        TimeUnit::Minutes => at + Duration::minutes(1),
        TimeUnit::Hours => at + Duration::hours(1),
        TimeUnit::Days => at + Duration::days(1),
        TimeUnit::Weeks => at + Duration::days(7),
        TimeUnit::ThirdsOfMonths => match d.day() {
            1 => midnight(d + Duration::days(10)),
            11 => midnight(d + Duration::days(10)),
            _ => months(1),
        },
        TimeUnit::Months => months(1),
        TimeUnit::Quarters => months(3),
        TimeUnit::HalfYears => months(6),
        TimeUnit::Years => months(12),
    }
}

/// The cells of one tier across `from..to`.
pub fn tier_ticks(tier: &Tier, from: NaiveDate, to: NaiveDate, week_start: Weekday, fiscal: FiscalYear) -> Vec<Tick> {
    let fiscal = if tier.fiscal { fiscal } else { FiscalYear::CALENDAR };
    let end = midnight(to);
    let mut cursor = align(tier.unit, midnight(from), week_start, fiscal);
    let mut ticks = Vec::new();
    while cursor < end && ticks.len() < MAX_TICKS {
        let mut next = cursor;
        for _ in 0..tier.count.max(1) {
            next = step(tier.unit, next);
        }
        ticks.push(Tick { from: cursor, to: next, label: tier.label.write(cursor, fiscal) });
        cursor = next;
    }
    ticks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn the_zoom_presets_label_as_the_chart_always_did() {
        let days = Timescale::preset("Days");
        let weeks = tier_ticks(&days.middle, day(2026, 3, 4), day(2026, 3, 20), Weekday::Mon, FiscalYear::CALENDAR);
        assert_eq!(weeks[0].from.date(), day(2026, 3, 2));
        assert_eq!(weeks[0].label, "2 Mar '26");
        let initials = tier_ticks(&days.bottom, day(2026, 3, 2), day(2026, 3, 4), Weekday::Mon, FiscalYear::CALENDAR);
        assert_eq!(initials.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), ["M", "T"]);
        let quarters = Timescale::preset("Months");
        let q = tier_ticks(&quarters.middle, day(2026, 5, 9), day(2026, 7, 2), Weekday::Mon, FiscalYear::CALENDAR);
        assert_eq!(q[0].label, "Q2 2026");
        assert_eq!(q[1].label, "Q3 2026");
        assert_eq!(Timescale::preset("Weeks").px_per_day(), 9.0);
        assert_eq!(Timescale::preset("Days").px_per_day(), 26.0);
    }

    #[test]
    fn a_week_starts_on_the_chosen_day() {
        let tier = Tier::new(TimeUnit::Weeks, LabelFormat::DayMonth);
        let sunday = tier_ticks(&tier, day(2026, 3, 4), day(2026, 3, 10), Weekday::Sun, FiscalYear::CALENDAR);
        assert_eq!(sunday[0].from.date(), day(2026, 3, 1));
        assert_eq!(sunday[0].label, "1 Mar");
    }

    #[test]
    fn thirds_of_months_are_cut_at_the_eleventh_and_twenty_first() {
        let tier = Tier::new(TimeUnit::ThirdsOfMonths, LabelFormat::Third);
        let ticks = tier_ticks(&tier, day(2026, 2, 5), day(2026, 3, 2), Weekday::Mon, FiscalYear::CALENDAR);
        let starts: Vec<_> = ticks.iter().map(|t| t.from.date()).collect();
        assert_eq!(starts, [day(2026, 2, 1), day(2026, 2, 11), day(2026, 2, 21), day(2026, 3, 1)]);
        assert_eq!(ticks[2].label, "E");
        assert_eq!(ticks[2].to.date(), day(2026, 3, 1));
    }

    #[test]
    fn fiscal_quarters_count_from_the_fiscal_year_start() {
        let mut tier = Tier::new(TimeUnit::Quarters, LabelFormat::QuarterYear);
        tier.fiscal = true;
        // A year starting in April: May is in Q1 of the year begun in April,
        // which Project names after the year it ends in unless told not to.
        let april = FiscalYear { month: 4, starting_year: false };
        let ticks = tier_ticks(&tier, day(2026, 5, 1), day(2026, 8, 1), Weekday::Mon, april);
        assert_eq!(ticks[0].from.date(), day(2026, 4, 1));
        assert_eq!(ticks[0].label, "Q1 2027");
        assert_eq!(ticks[1].label, "Q2 2027");
        let by_start = FiscalYear { month: 4, starting_year: true };
        // January belongs to the year begun the April before.
        assert_eq!(LabelFormat::QuarterYear.write(midnight(day(2027, 1, 5)), by_start), "Q4 2026");
        let halves = Tier::new(TimeUnit::HalfYears, LabelFormat::HalfYear);
        assert_eq!(tier_ticks(&halves, day(2026, 8, 1), day(2026, 8, 2), Weekday::Mon, FiscalYear::CALENDAR)[0].label, "H2 2026");
    }

    #[test]
    fn a_count_widens_each_cell_and_the_scale_with_it() {
        let mut tier = Tier::new(TimeUnit::Hours, LabelFormat::HourMinute);
        tier.count = 6;
        let ticks = tier_ticks(&tier, day(2026, 3, 2), day(2026, 3, 3), Weekday::Mon, FiscalYear::CALENDAR);
        assert_eq!(ticks.len(), 4);
        assert_eq!(ticks[1].label, "06:00");
        let mut scale = Timescale::preset("Days");
        scale.bottom = tier;
        scale.size = 50;
        assert_eq!(scale.px_per_day(), 36.0 * 24.0 / 6.0 * 0.5);
        scale.tiers = 1;
        // One tier is the middle tier alone, and it sets the width.
        assert_eq!(scale.shown().len(), 1);
        assert_eq!(scale.px_per_day(), 9.0 * 0.5);
    }

    #[test]
    fn every_unit_offers_its_default_format_first() {
        for unit in TimeUnit::ALL {
            assert!(!unit.formats().is_empty());
            assert!(!unit.formats()[0].example().is_empty());
        }
        assert_eq!(LabelFormat::QuarterLong.example(), "1st Quarter");
        assert_eq!(LabelFormat::DateLong.example(), "January 27, 2026");
    }
}

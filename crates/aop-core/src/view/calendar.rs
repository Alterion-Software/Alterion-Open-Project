//! The Calendar view: a page of weeks, each day holding the tasks that run
//! across it, as many as its cell has room for and a count of the rest.

use chrono::{Datelike, Duration, NaiveDate};
use serde::{Deserialize, Serialize};

use super::theme::Token;
use crate::{Project, format_duration};

/// How much time the Calendar view shows at once, as its Month, Week and
/// Custom buttons choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalendarRange {
    Month,
    Week,
    /// A number of weeks, as Project's Custom range asks for.
    Weeks(u32),
}

/// What a calendar bar says, from the Bar Styles dialog's Field(s) box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalendarLabel {
    Name,
    NameAndDuration,
    IdAndName,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarOptions {
    pub range: CalendarRange,
    /// The day the range is shown around. `None` means the selected task's
    /// start, or the plan's when nothing is selected.
    pub anchor: Option<NaiveDate>,
    pub show_summary: bool,
    pub label: CalendarLabel,
}

impl Default for CalendarOptions {
    fn default() -> Self {
        Self { range: CalendarRange::Month, anchor: None, show_summary: false, label: CalendarLabel::Name }
    }
}

/// What kind of bar a task is on the calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Chip {
    Plain,
    Critical,
    Summary,
    Milestone,
}

impl Chip {
    /// The bar's fill and its text. A milestone also takes a border in
    /// `ink-soft`.
    pub fn colours(self) -> (Token, Token) {
        match self {
            Chip::Plain => (Token::Bar, Token::OnBar),
            Chip::Critical => (Token::BarCritical, Token::OnBar),
            Chip::Summary => (Token::BarInactive, Token::Ink),
            Chip::Milestone => (Token::Surface3, Token::Ink),
        }
    }
}

/// A task as one day's cell shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalChip {
    pub task: usize,
    pub text: String,
    pub name: String,
    pub kind: Chip,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Day {
    pub date: NaiveDate,
    pub working: bool,
    /// Outside the month a month page is of, drawn faded as Project does.
    pub outside: bool,
    /// The tasks whose span covers this day that fit in its cell.
    pub chips: Vec<CalChip>,
    /// The ones that did not fit, which Project marks as an overflow.
    pub more: usize,
}

/// The page the calendar shows: its heading and its weeks, each starting on
/// the plan's first day of the week.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalendarScene {
    pub label: String,
    pub weeks: Vec<Vec<Day>>,
    /// The day the weeks start on, counted from Monday as the plan's
    /// `week_starts_on` is.
    pub week_start: u8,
    /// The day the page is drawn around, which the arrows step from.
    pub anchor: NaiveDate,
    pub range: CalendarRange,
    /// How many bars a day's cell has room for.
    pub lines: usize,
}

/// The first day of the week on or before a day, the week starting on
/// `week_start` (counted from Monday, as Project's "Week starts on" is
/// stored).
pub fn week_start_of(date: NaiveDate, week_start: u8) -> NaiveDate {
    let back = (date.weekday().num_days_from_monday() as i64 - i64::from(week_start % 7)).rem_euclid(7);
    date - Duration::days(back)
}

/// The first day and the number of weeks a calendar page covers, and what it
/// is called.
pub fn calendar_span(range: CalendarRange, anchor: NaiveDate, week_start: u8) -> (NaiveDate, usize, String) {
    let monday_of = |date: NaiveDate| week_start_of(date, week_start);
    match range {
        CalendarRange::Month => {
            let first = NaiveDate::from_ymd_opt(anchor.year(), anchor.month(), 1).unwrap_or(anchor);
            let next = if first.month() == 12 {
                NaiveDate::from_ymd_opt(first.year() + 1, 1, 1)
            } else {
                NaiveDate::from_ymd_opt(first.year(), first.month() + 1, 1)
            }
            .unwrap_or(first + Duration::days(31));
            let from = monday_of(first);
            let weeks = ((next - from).num_days() as usize).div_ceil(7);
            (from, weeks, first.format("%B %Y").to_string())
        }
        CalendarRange::Week => {
            let from = monday_of(anchor);
            (from, 1, format!("Week of {}", from.format("%-d %B %Y")))
        }
        CalendarRange::Weeks(n) => {
            let from = monday_of(anchor);
            let weeks = n.max(1) as usize;
            let last = from + Duration::days(weeks as i64 * 7 - 1);
            (from, weeks, format!("{} to {}", from.format("%-d %b"), last.format("%-d %b %Y")))
        }
    }
}

/// The day a step of the calendar's arrows lands on.
pub fn step_anchor(range: CalendarRange, anchor: NaiveDate, forward: bool) -> NaiveDate {
    let sign = if forward { 1 } else { -1 };
    match range {
        CalendarRange::Month => {
            let months = anchor.year() * 12 + anchor.month0() as i32 + sign;
            NaiveDate::from_ymd_opt(months.div_euclid(12), months.rem_euclid(12) as u32 + 1, 1).unwrap_or(anchor)
        }
        CalendarRange::Week => anchor + Duration::days(7 * sign as i64),
        CalendarRange::Weeks(n) => anchor + Duration::days(7 * n.max(1) as i64 * sign as i64),
    }
}

/// How many bars a day's cell holds at each range.
pub fn lines_for(range: CalendarRange) -> usize {
    match range {
        CalendarRange::Month => 4,
        CalendarRange::Week => 16,
        CalendarRange::Weeks(_) => 8,
    }
}

/// The day a page is drawn around when the options name none: the selected
/// task's start, or the first day of the chart.
pub fn default_anchor(project: &Project, selected: Option<usize>) -> NaiveDate {
    selected
        .and_then(|row| project.tasks.get(row))
        .map(|t| t.scheduled.start.date())
        .unwrap_or_else(|| super::scale::chart_range(project).0)
}

/// Lay one page out.
pub fn calendar_page(project: &Project, options: &CalendarOptions, selected: Option<usize>, show_critical: bool) -> CalendarScene {
    let anchor = options.anchor.unwrap_or_else(|| default_anchor(project, selected));
    let week_start = project.options.week_starts_on % 7;
    let (from, weeks, label) = calendar_span(options.range, anchor, week_start);
    let lines = lines_for(options.range);
    let in_month = |date: NaiveDate| {
        options.range != CalendarRange::Month || (date.month() == anchor.month() && date.year() == anchor.year())
    };
    let to = from + Duration::days(weeks as i64 * 7);
    // Only the tasks that touch the page, worked out once rather than once a
    // day.
    let shown: Vec<usize> = (0..project.tasks.len())
        .filter(|&i| options.show_summary || !project.is_summary(i))
        .filter(|&i| {
            let t = &project.tasks[i].scheduled;
            t.start.date() < to && t.finish.date() >= from
        })
        .collect();
    let chip = |i: usize| {
        let task = &project.tasks[i];
        let kind = if project.is_summary(i) {
            Chip::Summary
        } else if task.is_milestone() {
            Chip::Milestone
        } else if show_critical && crate::issues::shows_as_critical(project, i) {
            Chip::Critical
        } else {
            Chip::Plain
        };
        let text = match options.label {
            CalendarLabel::Name => task.name.clone(),
            CalendarLabel::NameAndDuration => format!("{}, {}", task.name, format_duration(task.scheduled.duration_minutes)),
            CalendarLabel::IdAndName => format!("{} {}", i + 1, task.name),
        };
        CalChip { task: i, text, name: task.name.clone(), kind }
    };
    let weeks = (0..weeks)
        .map(|w| {
            (0..7)
                .map(|d| {
                    let date = from + Duration::days(w as i64 * 7 + d);
                    let covering: Vec<usize> = shown
                        .iter()
                        .copied()
                        .filter(|&i| {
                            let t = &project.tasks[i].scheduled;
                            t.start.date() <= date && t.finish.date() >= date
                        })
                        .collect();
                    let more = covering.len().saturating_sub(lines);
                    Day {
                        date,
                        working: project.calendar.is_working_day(date),
                        outside: !in_month(date),
                        chips: covering.into_iter().take(lines).map(chip).collect(),
                        more,
                    }
                })
                .collect()
        })
        .collect();
    CalendarScene { label, weeks, week_start, anchor, range: options.range, lines }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn a_month_page_runs_whole_weeks_around_the_month() {
        let (from, weeks, label) = calendar_span(CalendarRange::Month, day(2026, 3, 18), 0);
        assert_eq!(from, day(2026, 2, 23));
        assert_eq!(weeks, 6);
        assert_eq!(label, "March 2026");
        let (from, ..) = calendar_span(CalendarRange::Week, day(2026, 3, 18), 6);
        assert_eq!(from, day(2026, 3, 15), "a week starting on Sunday");
    }

    #[test]
    fn the_arrows_step_by_the_range_shown() {
        assert_eq!(step_anchor(CalendarRange::Month, day(2026, 12, 9), true), day(2027, 1, 1));
        assert_eq!(step_anchor(CalendarRange::Weeks(3), day(2026, 3, 2), false), day(2026, 2, 9));
    }

    #[test]
    fn a_day_lists_the_tasks_across_it_up_to_its_room() {
        let mut project = Project::blank(day(2026, 3, 2).and_hms_opt(8, 0, 0).unwrap());
        for id in 1..=6 {
            project.tasks.push(crate::Task::new(id, format!("T{id}"), 480));
        }
        crate::schedule(&mut project).unwrap();
        let page = calendar_page(&project, &CalendarOptions { anchor: Some(day(2026, 3, 2)), ..CalendarOptions::default() }, None, false);
        let monday = page.weeks.iter().flatten().find(|d| d.date == day(2026, 3, 2)).unwrap();
        assert_eq!((monday.chips.len(), monday.more), (4, 2));
        assert_eq!(monday.chips[0].kind.colours(), (Token::Bar, Token::OnBar));
    }
}

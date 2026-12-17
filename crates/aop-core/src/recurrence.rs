//! Recurring tasks: turning a `Recurrence` into dated occurrences.
//!
//! In Project a recurring task is a summary row whose children are the
//! occurrences, each an ordinary task held to its day by a Start No Earlier
//! Than constraint and named after the series with its number. Nothing links
//! the occurrences: the weekly meeting happens whether or not last week's ran
//! over. That is the shape built here, so the occurrences schedule, cost and
//! report like any other task.

use chrono::{Datelike, Duration, NaiveDate, NaiveTime};

use crate::calendar::WorkCalendar;
use crate::model::{ConstraintType, Project, Task};
use crate::parity::{Recurrence, RecurrenceEnd, RecurrencePattern, WeekOfMonth};

/// The most occurrences Project lets one series have.
pub const MAX_OCCURRENCES: usize = 999;

/// How far ahead a series is looked for before giving up, so an `Until` far
/// in the future or a pattern that never matches cannot run for ever.
const MAX_SCAN_DAYS: i64 = 366 * 100;

fn days_in_month(date: NaiveDate) -> u32 {
    let (year, month) = (date.year(), date.month());
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    next.and_then(|n| n.pred_opt()).map_or(28, |last| last.day())
}

fn months_between(from: NaiveDate, to: NaiveDate) -> i32 {
    (to.year() - from.year()) * 12 + to.month() as i32 - from.month() as i32
}

/// Whether `date` is the given weekday in the given week of its month.
fn is_nth_weekday(date: NaiveDate, week: WeekOfMonth, weekday: u8) -> bool {
    if date.weekday().num_days_from_monday() != u32::from(weekday) {
        return false;
    }
    let day = date.day();
    match week {
        WeekOfMonth::First => day <= 7,
        WeekOfMonth::Second => (8..=14).contains(&day),
        WeekOfMonth::Third => (15..=21).contains(&day),
        WeekOfMonth::Fourth => (22..=28).contains(&day),
        WeekOfMonth::Last => day + 7 > days_in_month(date),
    }
}

/// Day `day` of the month, or its last day when the month is shorter, which
/// is how Project reads "day 31 of every month" in April.
fn is_day_of_month(date: NaiveDate, day: u8) -> bool {
    date.day() == u32::from(day).clamp(1, days_in_month(date))
}

/// The days a series falls on, in order.
///
/// Days are those of the pattern, not of the calendar: an occurrence that
/// lands on a weekend is kept, and its constraint lets the scheduler move it
/// to the next working day, which is what Project offers to do when a series
/// runs into nonworking time. The one exception is a daily series of working
/// days, which counts on `calendar`.
pub fn occurrence_dates(recurrence: &Recurrence, calendar: &WorkCalendar) -> Vec<NaiveDate> {
    let start = recurrence.start;
    let (limit, until) = match recurrence.end {
        RecurrenceEnd::After(count) => ((count as usize).min(MAX_OCCURRENCES), None),
        RecurrenceEnd::Until(date) => (MAX_OCCURRENCES, Some(date)),
    };
    // The week a weekly series counts from starts on the Monday on or before
    // the first day, so "every other week" means every other calendar week.
    let first_monday = start - Duration::days(i64::from(start.weekday().num_days_from_monday()));
    let mut working_days_seen = 0u32;
    let mut dates = Vec::new();

    for offset in 0..MAX_SCAN_DAYS {
        if dates.len() >= limit {
            break;
        }
        let date = start + Duration::days(offset);
        if until.is_some_and(|until| date > until) {
            break;
        }
        let matches = match recurrence.pattern {
            RecurrencePattern::Daily { every, working_days_only } => {
                let every = u32::from(every.max(1));
                if working_days_only {
                    if calendar.is_working_day(date) {
                        working_days_seen += 1;
                        (working_days_seen - 1).is_multiple_of(every)
                    } else {
                        false
                    }
                } else {
                    offset % i64::from(every) == 0
                }
            }
            RecurrencePattern::Weekly { every, weekdays } => {
                let week = (date - first_monday).num_days() / 7;
                let bit = 1u8 << date.weekday().num_days_from_monday();
                week % i64::from(every.max(1)) == 0 && weekdays & bit != 0
            }
            RecurrencePattern::MonthlyOnDay { every, day } => {
                months_between(start, date) % i32::from(every.max(1)) == 0
                    && is_day_of_month(date, day)
            }
            RecurrencePattern::MonthlyOnWeekday { every, week, weekday } => {
                months_between(start, date) % i32::from(every.max(1)) == 0
                    && is_nth_weekday(date, week, weekday)
            }
            RecurrencePattern::YearlyOnDate { month, day } => {
                date.month() == u32::from(month) && is_day_of_month(date, day)
            }
            RecurrencePattern::YearlyOnWeekday { month, week, weekday } => {
                date.month() == u32::from(month) && is_nth_weekday(date, week, weekday)
            }
        };
        if matches {
            dates.push(date);
        }
    }
    dates
}

/// Rebuild the occurrences under the recurring task at `index`, returning
/// how many there now are.
///
/// Whatever sat under the row before is replaced, links included, since
/// those rows were the old occurrences and the series has just been redefined.
/// Each occurrence is held to its day with Start No Earlier Than, as Project
/// does, and takes the series' calendar. A row with no recurrence is left
/// alone and reports none.
pub fn expand_recurrence(project: &mut Project, index: usize) -> usize {
    let Some(recurrence) = project.tasks.get(index).and_then(|t| t.recurrence) else {
        return 0;
    };
    let calendar = crate::effective::effective_calendar(project, index).into_owned();
    let dates = occurrence_dates(&recurrence, &calendar);

    let old = project.descendants(index);
    if !old.is_empty() {
        let removed: std::collections::HashSet<_> =
            project.tasks[old.clone()].iter().map(|t| t.id).collect();
        project.tasks.drain(old);
        project
            .links
            .retain(|l| !removed.contains(&l.predecessor) && !removed.contains(&l.successor));
    }

    let series = &project.tasks[index];
    let (name, level, task_calendar) =
        (series.name.clone(), series.outline_level + 1, series.calendar.clone());
    let occurrences: Vec<Task> = dates
        .iter()
        .enumerate()
        .map(|(n, date)| {
            let id = project.allocate_task_id();
            let mut task = Task::new(
                id,
                format!("{name} {}", n + 1),
                recurrence.occurrence_duration_minutes,
            );
            task.outline_level = level;
            task.calendar = task_calendar.clone();
            task.constraint = ConstraintType::StartNoEarlierThan;
            task.constraint_date = Some(calendar.next_working_instant(date.and_time(NaiveTime::MIN)));
            task
        })
        .collect();
    let count = occurrences.len();
    project.tasks.splice(index + 1..index + 1, occurrences);
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MINUTES_PER_HOUR;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn series(pattern: RecurrencePattern, end: RecurrenceEnd) -> Recurrence {
        Recurrence {
            pattern,
            start: date(2026, 1, 5),
            end,
            occurrence_duration_minutes: MINUTES_PER_HOUR,
        }
    }

    #[test]
    fn a_weekly_meeting_becomes_a_summary_of_dated_occurrences() {
        // MSP reference: "Status meeting", 1 hour, weekly on Monday and
        // Thursday from Mon 5 Jan 2026, ending after 4 occurrences. Project
        // makes Status meeting 1 to 4 on Mon 5, Thu 8, Mon 12 and Thu 15 Jan,
        // each Start No Earlier Than 08:00 that day.
        let mut project = Project::default();
        project.push_task("Status meeting", 0);
        project.push_task("Build", 480);
        project.tasks[0].recurrence = Some(series(
            RecurrencePattern::Weekly { every: 1, weekdays: 0b0000_1001 },
            RecurrenceEnd::After(4),
        ));
        assert_eq!(expand_recurrence(&mut project, 0), 4);
        assert_eq!(project.tasks.len(), 6);
        assert!(project.is_summary(0));
        assert_eq!(project.tasks[5].name, "Build");
        let names: Vec<_> = project.tasks[1..5].iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Status meeting 1", "Status meeting 2", "Status meeting 3", "Status meeting 4"]);

        crate::schedule(&mut project).unwrap();
        let starts: Vec<_> = project.tasks[1..5].iter().map(|t| t.scheduled.start).collect();
        let at = |d| date(2026, 1, d).and_hms_opt(8, 0, 0).unwrap();
        assert_eq!(starts, [at(5), at(8), at(12), at(15)]);
        assert_eq!(project.tasks[4].scheduled.finish, date(2026, 1, 15).and_hms_opt(9, 0, 0).unwrap());
        assert_eq!(project.tasks[0].scheduled.start, at(5));
        assert_eq!(project.tasks[0].scheduled.finish, project.tasks[4].scheduled.finish);

        // Redefining the series replaces the old occurrences.
        project.tasks[0].recurrence = Some(series(
            RecurrencePattern::Weekly { every: 2, weekdays: 0b0000_0001 },
            RecurrenceEnd::Until(date(2026, 2, 28)),
        ));
        assert_eq!(expand_recurrence(&mut project, 0), 4, "5 and 19 Jan, 2 and 16 Feb");
        assert_eq!(project.tasks.len(), 6);
    }

    #[test]
    fn monthly_and_yearly_patterns_land_where_project_puts_them() {
        let calendar = WorkCalendar::standard();
        let last_day = series(
            RecurrencePattern::MonthlyOnDay { every: 1, day: 31 },
            RecurrenceEnd::After(3),
        );
        assert_eq!(
            occurrence_dates(&last_day, &calendar),
            [date(2026, 1, 31), date(2026, 2, 28), date(2026, 3, 31)]
        );
        let last_friday = series(
            RecurrencePattern::MonthlyOnWeekday { every: 2, week: WeekOfMonth::Last, weekday: 4 },
            RecurrenceEnd::After(2),
        );
        assert_eq!(occurrence_dates(&last_friday, &calendar), [date(2026, 1, 30), date(2026, 3, 27)]);
        let yearly = series(
            RecurrencePattern::YearlyOnWeekday { month: 11, week: WeekOfMonth::Fourth, weekday: 3 },
            RecurrenceEnd::After(1),
        );
        assert_eq!(occurrence_dates(&yearly, &calendar), [date(2026, 11, 26)]);
        let on_date = series(RecurrencePattern::YearlyOnDate { month: 1, day: 1 }, RecurrenceEnd::After(1));
        assert_eq!(occurrence_dates(&on_date, &calendar), [date(2027, 1, 1)]);
    }

    #[test]
    fn a_daily_series_can_count_working_days_only() {
        let calendar = WorkCalendar::standard();
        let working = series(
            RecurrencePattern::Daily { every: 2, working_days_only: true },
            RecurrenceEnd::After(4),
        );
        // Mon 5, Wed 7, Fri 9, Tue 13: the weekend is not counted.
        assert_eq!(
            occurrence_dates(&working, &calendar),
            [date(2026, 1, 5), date(2026, 1, 7), date(2026, 1, 9), date(2026, 1, 13)]
        );
        let every = series(
            RecurrencePattern::Daily { every: 3, working_days_only: false },
            RecurrenceEnd::Until(date(2026, 1, 12)),
        );
        assert_eq!(occurrence_dates(&every, &calendar), [date(2026, 1, 5), date(2026, 1, 8), date(2026, 1, 11)]);
    }
}

//! Project's Progress Lines: a line down the chart at a date, bent to each
//! task's progress point, so work behind the date peaks to the left and work
//! ahead of it to the right.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Weekday};
use serde::{Deserialize, Serialize};

use super::LineType;
use crate::model::Project;

/// What progress is measured against: Project's "Display progress lines in
/// relation to" choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ProgressRelation {
    #[default]
    ActualPlan,
    BaselinePlan,
}

/// Lines repeated through the plan, from its start to the status date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Recurrence {
    /// Every n days.
    Daily(u16),
    /// Every n weeks on a weekday, Monday 0 to Sunday 6.
    Weekly(u16, u8),
    /// Every n months on a day of the month.
    Monthly(u16, u8),
}

/// The Progress Lines dialog's settings.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ProgressLines {
    /// Always display the current progress line.
    #[serde(default)]
    pub current: bool,
    /// The current line is at the current date rather than the status date.
    #[serde(default)]
    pub at_current_date: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurring: Option<Recurrence>,
    /// Lines at chosen dates.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dates: Vec<NaiveDate>,
    #[serde(default)]
    pub relation: ProgressRelation,
    /// How the current line is drawn; its colour empty for the theme's.
    #[serde(default)]
    pub current_kind: LineType,
    #[serde(default)]
    pub current_colour: String,
    /// How every other line is drawn.
    #[serde(default)]
    pub other_kind: LineType,
    #[serde(default)]
    pub other_colour: String,
    /// Write each line's date at its top.
    #[serde(default)]
    pub show_date: bool,
}

impl ProgressLines {
    pub fn is_default(&self) -> bool {
        *self == ProgressLines::default()
    }
}

/// The dates progress lines are drawn at, each with whether it is the
/// current line, earliest first. Recurring lines run from the plan's start
/// up to the status date, or the current date where it has none.
pub fn progress_dates(settings: &ProgressLines, project: &Project) -> Vec<(NaiveDateTime, bool)> {
    let status = project.status_date.unwrap_or(project.current_date);
    let mut out: Vec<(NaiveDateTime, bool)> = Vec::new();
    // A progress line is read at the end of its day, so work done that day
    // counts towards it.
    let evening = |d: NaiveDate| d.and_hms_opt(23, 59, 0).unwrap_or_default();
    if let Some(recurring) = settings.recurring {
        let first = project.start_date.date();
        let last = status.date();
        let mut day = first;
        let mut guard = 0;
        // The status date's own day is the current line's, so the repeats
        // stop the day before it rather than drawing a second line there.
        while day < last && guard < 5000 {
            guard += 1;
            let hit = match recurring {
                Recurrence::Daily(n) => (day - first).num_days() % n.max(1) as i64 == 0,
                Recurrence::Weekly(n, weekday) => {
                    let week = (day - first).num_days() / 7;
                    day.weekday().num_days_from_monday() == weekday as u32 % 7 && week % n.max(1) as i64 == 0
                }
                Recurrence::Monthly(n, dom) => {
                    let months = (day.year() - first.year()) * 12 + day.month0() as i32 - first.month0() as i32;
                    day.day() == dom.clamp(1, 28) as u32 && months % n.max(1) as i32 == 0
                }
            };
            if hit {
                out.push((evening(day), false));
            }
            day += Duration::days(1);
        }
    }
    out.extend(settings.dates.iter().map(|d| (evening(*d), false)));
    if settings.current {
        let at = if settings.at_current_date { project.current_date } else { status };
        out.push((at, true));
    }
    out.sort_by_key(|(at, _)| *at);
    out.dedup_by_key(|(at, _)| *at);
    out
}

/// One task's point on a progress line, or nothing when the task takes no
/// part (a summary, or a baseline line for a task with no baseline).
pub type ProgressPoint = Option<NaiveDateTime>;

/// Where the line at `date` bends to for the task at `index`.
///
/// Project's rule: a finished task, and one not due to start until after the
/// date, sit on the line. Anything else, started or due to have started, is
/// marked at how far its progress reaches: before the date when it is
/// behind, after it when it is ahead.
pub fn progress_point(project: &Project, index: usize, date: NaiveDateTime, relation: ProgressRelation) -> ProgressPoint {
    let task = project.tasks.get(index)?;
    if project.is_summary(index) || !task.active {
        return None;
    }
    let (start, finish) = match relation {
        ProgressRelation::ActualPlan => (task.actual_start.unwrap_or(task.scheduled.start), task.scheduled.finish),
        ProgressRelation::BaselinePlan => {
            let base = task.baselines[0]?;
            (base.start, base.finish)
        }
    };
    let done = task.percent_complete;
    if done >= 100 && finish <= date {
        return Some(date);
    }
    if start >= date && done == 0 {
        return Some(date);
    }
    let reach = match relation {
        ProgressRelation::ActualPlan => super::complete_through(project, index),
        ProgressRelation::BaselinePlan => {
            let calendar = crate::effective_calendar(project, index);
            let span = calendar.work_minutes_between(start, finish);
            calendar.add_minutes(start, span * done as i64 / 100)
        }
    };
    Some(reach)
}

/// Weekday numbering the dialog offers, Monday first.
pub fn weekday(n: u8) -> Weekday {
    [Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri, Weekday::Sat, Weekday::Sun][n as usize % 7]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 3, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    fn plan() -> Project {
        let mut p = Project::blank(at(2, 8));
        p.push_task("Behind", 5 * 480);
        p.push_task("Later", 480);
        p.tasks[1].constraint = crate::model::ConstraintType::StartNoEarlierThan;
        p.tasks[1].constraint_date = Some(at(16, 8));
        crate::schedule::schedule(&mut p).expect("schedules");
        p
    }

    #[test]
    fn a_task_behind_peaks_left_and_one_not_due_sits_on_the_line() {
        let mut p = plan();
        let line = at(5, 23);
        p.tasks[0].percent_complete = 20;
        let point = progress_point(&p, 0, line, ProgressRelation::ActualPlan).unwrap();
        assert!(point < line, "one day done of four due is behind");
        assert_eq!(point, at(2, 17));
        assert_eq!(progress_point(&p, 1, line, ProgressRelation::ActualPlan), Some(line));
        // Ahead: a task not due yet that has begun anyway peaks right.
        p.tasks[1].percent_complete = 100;
        p.tasks[1].actual_start = Some(at(16, 8));
        let ahead = progress_point(&p, 1, line, ProgressRelation::ActualPlan).unwrap();
        assert!(ahead > line);
        // Done and due: on the line.
        p.tasks[0].percent_complete = 100;
        assert_eq!(progress_point(&p, 0, at(9, 23), ProgressRelation::ActualPlan), Some(at(9, 23)));
    }

    #[test]
    fn against_the_baseline_a_task_with_none_takes_no_part() {
        let p = plan();
        assert_eq!(progress_point(&p, 0, at(5, 23), ProgressRelation::BaselinePlan), None);
    }

    #[test]
    fn lines_recur_through_to_the_status_date_and_the_current_line_comes_last() {
        let mut p = plan();
        p.status_date = Some(at(20, 17));
        let settings = ProgressLines {
            current: true,
            recurring: Some(Recurrence::Weekly(1, 4)),
            dates: vec![NaiveDate::from_ymd_opt(2026, 3, 10).unwrap()],
            ..ProgressLines::default()
        };
        let dates = progress_dates(&settings, &p);
        let days: Vec<u32> = dates.iter().map(|(d, _)| d.day()).collect();
        // Fridays the 6th and 13th, the chosen 10th, and the status date
        // itself, which is the current line and stands in for that Friday.
        assert_eq!(days, [6, 10, 13, 20]);
        assert!(dates.last().unwrap().1);
        assert_eq!(weekday(4), Weekday::Fri);
    }
}

//! The text of the tooltips the views carry: a bar's, and the Indicators
//! column's, with the mark that column shows.

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};

use super::theme::Token;
use crate::model::{ConstraintType, IssueKind, TaskMode};
use crate::Project;

/// The mark in a row's Indicators column: the one most worth seeing when
/// several apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Indicator {
    Done,
    Recurring,
    /// On the critical path. Once the planner has acknowledged it the mark
    /// stays but goes quiet (`ink-faint` at 0.55 opacity).
    Critical { acknowledged: bool },
    Note,
    Deadline,
    Constraint,
}

impl Indicator {
    /// The row's mark, if it has one.
    pub fn of(project: &Project, index: usize) -> Option<Indicator> {
        let task = project.tasks.get(index)?;
        if task.percent_complete >= 100 {
            return Some(Indicator::Done);
        }
        // A recurring task is marked as one, the way Project marks a
        // series row.
        if task.recurrence.is_some() {
            return Some(Indicator::Recurring);
        }
        // Being on the critical path is the thing most worth flagging: any
        // slip moves the finish date.
        if task.scheduled.critical && !project.is_summary(index) {
            let acknowledged = crate::issues::is_ignored(project, index, IssueKind::Critical);
            return Some(Indicator::Critical { acknowledged });
        }
        if !task.notes.is_empty() {
            return Some(Indicator::Note);
        }
        if task.deadline.is_some() {
            return Some(Indicator::Deadline);
        }
        (task.constraint != ConstraintType::AsSoonAsPossible).then_some(Indicator::Constraint)
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Indicator::Done => "\u{2714}",
            Indicator::Recurring => "\u{21bb}",
            Indicator::Critical { .. } => "\u{26a0}",
            Indicator::Note => "\u{270e}",
            Indicator::Deadline => "\u{2691}",
            Indicator::Constraint => "\u{25c9}",
        }
    }

    pub fn ink(self) -> Token {
        match self {
            Indicator::Done => Token::Accent,
            Indicator::Recurring | Indicator::Constraint => Token::Contextual,
            Indicator::Critical { acknowledged: true } => Token::InkFaint,
            Indicator::Critical { acknowledged: false } => Token::Warn,
            Indicator::Note => Token::InkSoft,
            Indicator::Deadline => Token::BarCriticalEdge,
        }
    }
}

/// The tooltip a bar carries.
pub fn bar_tip(project: &Project, index: usize, date_pattern: &str) -> String {
    let fmt_date = |at: NaiveDateTime| at.format(date_pattern).to_string();
    let task = &project.tasks[index];
    let deadline = match task.deadline {
        Some(deadline) if task.scheduled.finish > deadline => {
            format!("\nDeadline {} (missed)", fmt_date(deadline))
        }
        Some(deadline) => format!("\nDeadline {}", fmt_date(deadline)),
        None => String::new(),
    };
    format!(
        "{}\n{} \u{2192} {}\n{} \u{00b7} {}% complete{}{}{}",
        if task.name.is_empty() { "(unnamed task)" } else { &task.name },
        fmt_date(task.scheduled.start),
        fmt_date(task.scheduled.finish),
        crate::format_duration_with(task.scheduled.duration_minutes, false, project.duration_units()),
        task.percent_complete,
        if task.mode == TaskMode::Manual { "\nManually scheduled" } else { "" },
        deadline,
        if task.scheduled.critical {
            "\n\u{2022} on the critical path"
        } else if task.scheduled.near_critical {
            "\n\u{2022} near critical: little slack left"
        } else {
            ""
        },
    )
}

/// The tooltip on a row's Indicators cell: what the task is, then every
/// reason it is marked, one to a line.
pub fn indicator_tooltip(project: &Project, index: usize, cost: f64, currency: &str, date_pattern: &str) -> String {
    let fmt_date = |at: NaiveDateTime| at.format(date_pattern).to_string();
    let task = &project.tasks[index];
    let mut lines = vec![format!("{}  \u{00b7}  {}% complete", task.name, task.percent_complete)];

    if let Some(reason) = crate::critical_reason(project, index) {
        lines.push(reason);
    }
    if let Some(recurrence) = task.recurrence {
        let count = project.descendants(index).len();
        lines.push(format!(
            "Recurring task: {count} occurrences from {}",
            recurrence.start.format("%d %b %Y")
        ));
    }
    if task.segments.len() > 1 {
        lines.push(format!("Split into {} pieces", task.segments.len()));
    }

    // A constraint is meaningless without the date it holds the task to.
    if task.constraint != ConstraintType::AsSoonAsPossible {
        lines.push(match task.constraint_date {
            Some(date) => format!("{}: {}", task.constraint.label(), fmt_date(date)),
            None => task.constraint.label().to_string(),
        });
    }

    if let Some(deadline) = task.deadline {
        lines.push(format!("Deadline: {}", fmt_date(deadline)));
    }
    if task.mode == TaskMode::Manual {
        lines.push("Manually scheduled: its links do not move it".into());
    }
    if !task.active {
        lines.push("Inactive: the scheduler ignores it".into());
    }
    if cost > 0.0 {
        lines.push(format!("Cost: {currency}{cost:.2}"));
    }
    if !task.notes.is_empty() {
        lines.push(task.notes.clone());
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Task;

    #[test]
    fn a_bar_tip_names_the_task_its_dates_and_progress() {
        let mut project = Project::blank(chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap());
        project.tasks.push(Task::new(1, "Design", 480));
        crate::schedule(&mut project).unwrap();
        let tip = bar_tip(&project, 0, "%d/%m/%y");
        assert!(tip.starts_with("Design\n02/03/26 \u{2192} 02/03/26\n"), "{tip}");
        assert!(tip.contains("0% complete"));
        assert_eq!(Indicator::of(&project, 0), Some(Indicator::Critical { acknowledged: false }));
        assert!(indicator_tooltip(&project, 0, 0.0, "$", "%d/%m/%y").starts_with("Design"));
    }
}

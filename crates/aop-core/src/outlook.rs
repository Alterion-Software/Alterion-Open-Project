//! Import Outlook Tasks: Project's Task > Insert > Import Outlook Tasks
//! reads the task list straight out of Outlook. Here the tasks come from a
//! file Outlook (or any calendar program) writes: an iCalendar file
//! (`.ics`, its `VTODO` entries), a vCalendar file (`.vcs`), or Outlook's
//! own CSV export of a task folder.
//!
//! Each task becomes a plan task with its subject as the name, its notes,
//! its percent complete, a Start No Earlier Than constraint on its start
//! date, a duration from start to due date on the plan's calendar (one day
//! when either is missing), and a deadline on the due date.

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};

use crate::model::{ConstraintType, Project, Task};

/// One task as the file gives it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OutlookTask {
    pub subject: String,
    pub notes: String,
    pub start: Option<NaiveDate>,
    pub due: Option<NaiveDate>,
    pub percent_complete: u8,
}

/// The tasks in a file's text, by what the text looks like.
pub fn parse(text: &str) -> Vec<OutlookTask> {
    if text.contains("BEGIN:VTODO") { parse_calendar(text) } else { parse_csv(text) }
}

/// iCalendar and vCalendar share the shape that matters here: `BEGIN:VTODO`
/// to `END:VTODO`, one `NAME;params:value` per (unfolded) line.
fn parse_calendar(text: &str) -> Vec<OutlookTask> {
    // Lines continued on the next one start with a space or a tab.
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        let raw = raw.trim_end_matches('\r');
        if (raw.starts_with(' ') || raw.starts_with('\t')) && !lines.is_empty() {
            if let Some(last) = lines.last_mut() {
                last.push_str(&raw[1..]);
            }
        } else {
            lines.push(raw.to_string());
        }
    }
    let mut out = Vec::new();
    let mut current: Option<OutlookTask> = None;
    for line in lines {
        let Some((head, value)) = line.split_once(':') else { continue };
        let name = head.split(';').next().unwrap_or("").to_ascii_uppercase();
        match name.as_str() {
            "BEGIN" if value.eq_ignore_ascii_case("VTODO") => current = Some(OutlookTask::default()),
            "END" if value.eq_ignore_ascii_case("VTODO") => out.extend(current.take()),
            _ => {
                let Some(task) = current.as_mut() else { continue };
                match name.as_str() {
                    "SUMMARY" => task.subject = unescape(value),
                    "DESCRIPTION" => task.notes = unescape(value),
                    "DTSTART" => task.start = calendar_date(value),
                    "DUE" => task.due = calendar_date(value),
                    "PERCENT-COMPLETE" => task.percent_complete = value.trim().parse::<u8>().unwrap_or(0).min(100),
                    "STATUS" if value.eq_ignore_ascii_case("COMPLETED") => task.percent_complete = 100,
                    _ => {}
                }
            }
        }
    }
    out.retain(|t| !t.subject.trim().is_empty());
    out
}

fn unescape(value: &str) -> String {
    value.replace("\\n", "\n").replace("\\N", "\n").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

/// `20260302`, `20260302T090000` or `20260302T090000Z`: the date is all a
/// task needs.
fn calendar_date(value: &str) -> Option<NaiveDate> {
    let digits: String = value.trim().chars().take(8).collect();
    NaiveDate::parse_from_str(&digits, "%Y%m%d").ok()
}

/// Outlook's CSV: a heading row, then a row per task. Only the columns this
/// needs are looked for, by name, so any column order or extra columns do.
fn parse_csv(text: &str) -> Vec<OutlookTask> {
    let mut rows = csv_rows(text).into_iter();
    let Some(head) = rows.next() else { return Vec::new() };
    let find = |names: &[&str]| {
        head.iter().position(|h| names.iter().any(|n| h.trim().eq_ignore_ascii_case(n)))
    };
    let Some(subject) = find(&["Subject", "Name", "Task Name"]) else { return Vec::new() };
    let start = find(&["Start Date", "Start"]);
    let due = find(&["Due Date", "Due", "Finish"]);
    let notes = find(&["Notes", "Body", "Description"]);
    let percent = find(&["% Complete", "Percent Complete"]);
    let complete = find(&["Complete", "Status"]);
    let cell = |row: &Vec<String>, at: Option<usize>| at.and_then(|i| row.get(i)).map(|s| s.trim().to_string()).unwrap_or_default();
    rows.filter_map(|row| {
        let name = cell(&row, Some(subject));
        if name.is_empty() {
            return None;
        }
        let mut percent_complete =
            cell(&row, percent).trim_end_matches('%').trim().parse::<f64>().map(|p| p.clamp(0.0, 100.0) as u8).unwrap_or(0);
        let done = cell(&row, complete);
        if done.eq_ignore_ascii_case("true") || done.eq_ignore_ascii_case("completed") {
            percent_complete = 100;
        }
        Some(OutlookTask {
            subject: name,
            notes: cell(&row, notes),
            start: any_date(&cell(&row, start)),
            due: any_date(&cell(&row, due)),
            percent_complete,
        })
    })
    .collect()
}

/// The date formats Outlook writes, by locale, plus ISO.
fn any_date(text: &str) -> Option<NaiveDate> {
    let text = text.split_whitespace().next()?;
    ["%Y-%m-%d", "%m/%d/%Y", "%d/%m/%Y", "%d.%m.%Y", "%m/%d/%y", "%d/%m/%y"]
        .iter()
        .find_map(|f| NaiveDate::parse_from_str(text, f).ok())
}

/// A CSV parser that knows quotes, doubled quotes and line breaks inside
/// quotes, which Outlook's notes column is full of.
fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => row.push(std::mem::take(&mut field)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (c, _) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Add the tasks to the end of the plan, at the outline level of the last
/// row. Returns how many were added.
pub fn add_tasks(project: &mut Project, tasks: &[OutlookTask]) -> usize {
    let level = project.tasks.last().map_or(0, |t| t.outline_level);
    let start_time = project.options.default_start_time;
    let day = project.calendar.minutes_in_day(project.start_date.date()).max(60);
    for item in tasks {
        let id = project.allocate_task_id();
        let at = |date: NaiveDate, time: NaiveTime| NaiveDateTime::new(date, time);
        let minutes = match (item.start, item.due) {
            (Some(from), Some(to)) if to >= from => {
                let begin = project.calendar.next_working_instant(at(from, start_time));
                let end = project.calendar.prev_working_instant(at(to + chrono::Duration::days(1), NaiveTime::MIN));
                project.calendar.work_minutes_between(begin, end).max(day)
            }
            _ => day,
        };
        let mut task = Task::new(id, item.subject.clone(), minutes);
        task.outline_level = level;
        task.notes = item.notes.clone();
        task.percent_complete = item.percent_complete;
        if let Some(from) = item.start {
            task.constraint = ConstraintType::StartNoEarlierThan;
            task.constraint_date = Some(at(from, start_time));
        }
        if let Some(to) = item.due {
            task.deadline = Some(at(to, project.options.default_end_time));
        }
        project.tasks.push(task);
    }
    tasks.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icalendar_file_gives_its_todos() {
        let text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Not a task\r\nEND:VEVENT\r\nBEGIN:VTODO\r\nSUMMARY:Order st\r\n eel\r\nDTSTART;VALUE=DATE:20260302\r\nDUE:20260304T170000Z\r\nDESCRIPTION:Two quotes\\, then pick\r\nPERCENT-COMPLETE:40\r\nEND:VTODO\r\nBEGIN:VTODO\r\nSUMMARY:Sign off\r\nSTATUS:COMPLETED\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        let tasks = parse(text);
        assert_eq!(tasks.len(), 2, "the event is not a task");
        assert_eq!(tasks[0].subject, "Order steel", "a folded line is joined");
        assert_eq!(tasks[0].start, NaiveDate::from_ymd_opt(2026, 3, 2));
        assert_eq!(tasks[0].due, NaiveDate::from_ymd_opt(2026, 3, 4));
        assert_eq!(tasks[0].notes, "Two quotes, then pick");
        assert_eq!(tasks[0].percent_complete, 40);
        assert_eq!(tasks[1].percent_complete, 100);
    }

    #[test]
    fn an_outlook_csv_export_gives_its_rows() {
        let text = "\u{feff}\"Subject\",\"Start Date\",\"Due Date\",\"Notes\",\"% Complete\"\r\n\"Survey site\",\"3/2/2026\",\"3/6/2026\",\"Line one\nline \"\"two\"\"\",\"25%\"\r\n\"\",\"\",\"\",\"\",\"\"\r\n";
        let tasks = parse(text);
        assert_eq!(tasks.len(), 1, "a blank row is skipped");
        assert_eq!(tasks[0].subject, "Survey site");
        assert_eq!(tasks[0].start, NaiveDate::from_ymd_opt(2026, 3, 2));
        assert_eq!(tasks[0].notes, "Line one\nline \"two\"");
        assert_eq!(tasks[0].percent_complete, 25);
    }

    #[test]
    fn imported_tasks_carry_their_dates_into_the_plan() {
        let start = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap();
        let mut project = Project::blank(start);
        let tasks = vec![
            OutlookTask {
                subject: "Survey".into(),
                start: NaiveDate::from_ymd_opt(2026, 3, 4),
                due: NaiveDate::from_ymd_opt(2026, 3, 6),
                ..Default::default()
            },
            OutlookTask { subject: "Undated".into(), ..Default::default() },
        ];
        assert_eq!(add_tasks(&mut project, &tasks), 2);
        crate::schedule::schedule(&mut project).unwrap();
        let survey = &project.tasks[0];
        assert_eq!(survey.duration_minutes, 3 * 480, "Wednesday to Friday");
        assert_eq!(survey.scheduled.start.date(), NaiveDate::from_ymd_opt(2026, 3, 4).unwrap());
        assert!(survey.deadline.is_some());
        assert_eq!(project.tasks[1].duration_minutes, 480, "a day when undated");
    }
}

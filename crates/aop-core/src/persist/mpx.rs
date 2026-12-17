//! Reading MPX, the text exchange format of Microsoft Project 4.0 to 98.
//!
//! Project 2000 and later read MPX and no longer write it, which is why a plan
//! still arrives in it: it is what older tools and a good many web planners
//! export. The file is a list of records, one per line, each starting with its
//! record number. The settings records near the top say how every value after
//! them is written (the currency symbol, the decimal separator, the order of a
//! date), so they are read first and applied to everything that follows,
//! which is what Project does and what makes a file written in Germany read the
//! same as one written in Ohio.
//!
//! Tasks and resources have no fixed columns. A model record (60 for tasks, 40
//! for resources) lists the field numbers in the order the data records give
//! their values, so each plan says for itself which fields it carries.

use std::collections::HashMap;

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};

use crate::calendar::{CalendarException, DayShifts, Shift, WorkCalendar};
use crate::custom::{CustomKind, Slot};
use crate::duration::{DurationUnit, parse_duration_any};
use crate::model::{
    Assignment, Baseline, ConstraintType, Link, LinkType, Project, Resource, ResourceId, ScheduleFrom, Task, TaskId,
};
use crate::parity::{AccrueAt, INTERIM_COUNT, InterimPlan, LagFormat, TaskType};

/// Why an MPX file could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MpxError {
    /// The file does not start with the MPX header record.
    NotMpx,
    /// The file is MPX and holds no task and no resource.
    Empty,
}

impl std::fmt::Display for MpxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MpxError::NotMpx => write!(f, "This is not an MPX file. An MPX file starts with the word MPX."),
            MpxError::Empty => write!(f, "This MPX file holds no tasks and no resources."),
        }
    }
}

impl std::error::Error for MpxError {}

/// How the file writes numbers and dates, from its settings records.
struct Settings {
    currency: String,
    thousands: char,
    decimal: char,
    /// 0 for month first, 1 for day first, 2 for year first.
    date_order: u8,
    am: String,
    pm: String,
    minutes_per_day: f64,
    minutes_per_week: f64,
}

impl Default for Settings {
    fn default() -> Self {
        // Project's own defaults for a file that leaves the records out.
        Settings {
            currency: "$".into(),
            thousands: ',',
            decimal: '.',
            date_order: 0,
            am: "AM".into(),
            pm: "PM".into(),
            minutes_per_day: 480.0,
            minutes_per_week: 2400.0,
        }
    }
}

impl Settings {
    /// A number as the file writes it: currency symbol, thousands separators
    /// and a percent sign removed, and the decimal separator made a point.
    fn number(&self, text: &str) -> Option<f64> {
        let cleaned: String = text
            .trim()
            .replace(self.currency.as_str(), "")
            .chars()
            .filter(|c| *c != self.thousands && *c != '%' && !c.is_whitespace())
            .map(|c| if c == self.decimal { '.' } else { c })
            .collect();
        cleaned.parse().ok()
    }

    /// A duration such as `5d`, `3.5h`, `2ew` or `4d?`.
    fn duration(&self, text: &str) -> Option<crate::duration::ParsedDuration> {
        let normalised: String = text
            .trim()
            .chars()
            .filter(|c| *c != self.thousands)
            .map(|c| if c == self.decimal { '.' } else { c })
            .collect();
        parse_duration_any(&normalised, DurationUnit::Days)
    }

    /// A rate such as `$50.00/h`, as a rate per hour.
    fn rate(&self, text: &str) -> Option<f64> {
        let (amount, unit) = text.split_once('/').unwrap_or((text, "h"));
        let amount = self.number(amount)?;
        let hours_per_day = self.minutes_per_day / 60.0;
        let per_hour = match unit.trim().to_ascii_lowercase().as_str() {
            "m" | "min" => amount * 60.0,
            "d" | "day" => amount / hours_per_day,
            "w" | "wk" => amount / (self.minutes_per_week / 60.0),
            "mo" | "mon" => amount / (hours_per_day * 20.0),
            "y" | "yr" => amount / (hours_per_day * 260.0),
            _ => amount,
        };
        Some(per_hour)
    }

    /// A date, optionally with a time, in the order the file declares.
    ///
    /// `NA` is how Project writes a date that is not set.
    fn date(&self, text: &str) -> Option<NaiveDateTime> {
        let text = text.trim();
        if text.is_empty() || text.eq_ignore_ascii_case("NA") {
            return None;
        }
        let (date_part, time_part) = match text.split_once(' ') {
            Some((date, time)) => (date, Some(time.trim())),
            None => (text, None),
        };
        let parts: Vec<i64> = date_part
            .split(|c: char| !c.is_ascii_digit())
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse().ok())
            .collect();
        let [a, b, c] = parts[..] else {
            return None;
        };
        let (year, month, day) = match self.date_order {
            1 => (c, b, a),
            2 => (a, b, c),
            _ => (c, a, b),
        };
        // Two digit years are Project 98's own habit; it reads them as this
        // century below 70 and the last one above, as it does on screen.
        let year = match year {
            0..=69 => year + 2000,
            70..=99 => year + 1900,
            _ => year,
        };
        let date = NaiveDate::from_ymd_opt(year as i32, month as u32, day as u32)?;
        let time = time_part.and_then(|t| self.time(t)).unwrap_or(NaiveTime::from_hms_opt(8, 0, 0)?);
        Some(date.and_time(time))
    }

    /// A time of day, in twelve or twenty four hour form.
    fn time(&self, text: &str) -> Option<NaiveTime> {
        let text = text.trim();
        let lower = text.to_ascii_lowercase();
        let (clock, afternoon, morning) = if !self.pm.is_empty() && lower.ends_with(&self.pm.to_ascii_lowercase()) {
            (&text[..text.len() - self.pm.len()], true, false)
        } else if !self.am.is_empty() && lower.ends_with(&self.am.to_ascii_lowercase()) {
            (&text[..text.len() - self.am.len()], false, true)
        } else {
            (text, false, false)
        };
        let mut pieces = clock.trim().split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty());
        let mut hour: u32 = pieces.next()?.parse().ok()?;
        let minute: u32 = pieces.next().and_then(|m| m.parse().ok()).unwrap_or(0);
        if afternoon && hour < 12 {
            hour += 12;
        }
        if morning && hour == 12 {
            hour = 0;
        }
        // Project writes the end of a working day as 24:00 in some files.
        if hour == 24 && minute == 0 {
            return NaiveTime::from_hms_opt(23, 59, 0);
        }
        NaiveTime::from_hms_opt(hour, minute, 0)
    }
}

fn yes(text: &str) -> bool {
    matches!(text.trim().to_ascii_lowercase().as_str(), "yes" | "y" | "1" | "true")
}

/// Project's named priorities, which MPX writes as words or as their index.
fn priority(text: &str) -> Option<u16> {
    const NAMES: [&str; 10] = [
        "lowest", "very low", "lower", "low", "medium", "high", "higher", "very high", "highest", "do not level",
    ];
    let text = text.trim().to_ascii_lowercase();
    if let Some(index) = NAMES.iter().position(|name| *name == text) {
        return Some((index as u16 + 1) * 100);
    }
    let number: u16 = text.parse().ok()?;
    Some(if number <= 9 { (number + 1) * 100 } else { number.min(crate::parity::MAX_PRIORITY) })
}

fn constraint(text: &str) -> ConstraintType {
    use ConstraintType::*;
    const ORDER: [ConstraintType; 8] = [
        AsSoonAsPossible,
        AsLateAsPossible,
        MustStartOn,
        MustFinishOn,
        StartNoEarlierThan,
        StartNoLaterThan,
        FinishNoEarlierThan,
        FinishNoLaterThan,
    ];
    let text = text.trim();
    if let Ok(code) = text.parse::<usize>() {
        return ORDER.get(code).copied().unwrap_or(AsSoonAsPossible);
    }
    ConstraintType::ALL
        .into_iter()
        .find(|kind| kind.label().eq_ignore_ascii_case(text))
        .unwrap_or(AsSoonAsPossible)
}

fn accrue(text: &str) -> AccrueAt {
    match text.trim().to_ascii_lowercase().as_str() {
        "1" | "start" => AccrueAt::Start,
        "2" | "end" => AccrueAt::End,
        _ => AccrueAt::Prorated,
    }
}

/// The task field names an MPX 61 record may use instead of numbers.
const TASK_NAMES: [(&str, u16); 26] = [
    ("Name", 1),
    ("WBS", 2),
    ("Outline Level", 3),
    ("Notes", 14),
    ("Contact", 15),
    ("Duration", 40),
    ("Baseline Duration", 41),
    ("Actual Duration", 42),
    ("Remaining Duration", 43),
    ("% Complete", 44),
    ("Start", 50),
    ("Finish", 51),
    ("Baseline Start", 56),
    ("Baseline Finish", 57),
    ("Actual Start", 58),
    ("Actual Finish", 59),
    ("Constraint Date", 68),
    ("Predecessors", 70),
    ("Resource Names", 72),
    ("Unique ID Predecessors", 74),
    ("Fixed", 80),
    ("Milestone", 81),
    ("ID", 90),
    ("Constraint Type", 91),
    ("Priority", 95),
    ("Unique ID", 98),
];

/// The resource field names an MPX 41 record may use instead of numbers.
const RESOURCE_NAMES: [(&str, u16); 12] = [
    ("Name", 1),
    ("Initials", 2),
    ("Group", 3),
    ("Code", 4),
    ("Notes", 10),
    ("Email Address", 11),
    ("ID", 40),
    ("Max Units", 41),
    ("Standard Rate", 42),
    ("Overtime Rate", 43),
    ("Cost Per Use", 44),
    ("Accrue At", 45),
];

fn model(fields: &[String], names: &[(&str, u16)]) -> Vec<u16> {
    fields
        .iter()
        .map(|field| {
            field.trim().parse().unwrap_or_else(|_| {
                names
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(field.trim()))
                    .map(|(_, number)| *number)
                    .unwrap_or(0)
            })
        })
        .collect()
}

/// A task as the file gives it, before links can be resolved.
struct RawTask {
    task: Task,
    mpx_id: Option<i64>,
    unique_id: Option<i64>,
    predecessors: String,
    unique_predecessors: String,
    resource_names: String,
    /// The start the file was written with, which says where the plan
    /// begins when the header does not.
    start: Option<NaiveDateTime>,
    baseline: (Option<NaiveDateTime>, Option<NaiveDateTime>, i64, i64, f64),
    interims: [(Option<NaiveDateTime>, Option<NaiveDateTime>); INTERIM_COUNT],
    assignments: Vec<(i64, Assignment)>,
}

/// Read a plan from MPX bytes.
pub fn from_mpx(bytes: &[u8]) -> Result<Project, MpxError> {
    if !bytes.starts_with(b"MPX") || bytes.len() < 4 {
        return Err(MpxError::NotMpx);
    }
    // The character after MPX is the field separator every record uses.
    let separator = bytes[3] as char;
    // MPX is written in the code page the header names, ANSI almost always.
    // Valid UTF-8 is taken as such; anything else is read as Latin-1, which is
    // what ANSI is for every Western European letter.
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => bytes.iter().map(|&byte| byte as char).collect(),
    };

    let mut settings = Settings::default();
    let mut project = Project::default();
    let mut title = String::new();
    let mut calendars: Vec<WorkCalendar> = Vec::new();
    let mut project_calendar = String::from("Standard");
    let mut task_model: Vec<u16> = Vec::new();
    let mut resource_model: Vec<u16> = Vec::new();
    let mut tasks: Vec<RawTask> = Vec::new();
    let mut resource_ids: HashMap<i64, ResourceId> = HashMap::new();
    let mut header_start = None;
    // Whether the last calendar record was a resource's, so its hours and
    // exceptions go to the resource rather than to the last base calendar.
    let mut resource_calendar = false;

    for record in crate::sheet::split_records(&text, separator) {
        let Some((number, fields)) = record.split_first() else {
            continue;
        };
        let fields: Vec<String> = fields.iter().map(|field| field.replace('\u{7f}', "\n")).collect();
        let field = |index: usize| fields.get(index).map(String::as_str).unwrap_or("");
        match number.trim() {
            "10" => {
                if !field(0).is_empty() {
                    settings.currency = field(0).to_string();
                    project.currency_symbol = field(0).to_string();
                }
                if let Some(c) = field(3).chars().next() {
                    settings.thousands = c;
                }
                if let Some(c) = field(4).chars().next() {
                    settings.decimal = c;
                }
            }
            "11" => {
                if let Some(hours) = settings.number(field(3)).filter(|h| *h > 0.0) {
                    settings.minutes_per_day = hours * 60.0;
                    project.options.minutes_per_day = (hours * 60.0).round() as i64;
                }
                if let Some(hours) = settings.number(field(4)).filter(|h| *h > 0.0) {
                    settings.minutes_per_week = hours * 60.0;
                    project.options.minutes_per_week = (hours * 60.0).round() as i64;
                }
                if let Some(rate) = settings.rate(field(5)) {
                    project.options.default_standard_rate = rate;
                }
                if let Some(rate) = settings.rate(field(6)) {
                    project.options.default_overtime_rate = rate;
                }
            }
            "12" => {
                settings.date_order = field(0).trim().parse().unwrap_or(0);
                if !field(5).is_empty() {
                    settings.am = field(5).to_string();
                }
                if !field(6).is_empty() {
                    settings.pm = field(6).to_string();
                }
            }
            "20" => {
                resource_calendar = false;
                calendars.push(base_calendar(field(0), &fields[1.min(fields.len())..]));
            }
            "25" if !resource_calendar => {
                if let Some(calendar) = calendars.last_mut() {
                    set_hours(calendar, &fields, &settings);
                }
            }
            "26" if !resource_calendar => {
                if let Some(calendar) = calendars.last_mut() {
                    calendar.exceptions.push(exception(&fields, &settings));
                }
            }
            "55" => {
                resource_calendar = true;
                if let Some(resource) = project.resources.last_mut() {
                    resource.base_calendar = field(0).to_string();
                }
            }
            "57" => {
                if let Some(resource) = project.resources.last_mut() {
                    resource.calendar_exceptions.push(exception(&fields, &settings));
                }
            }
            "30" => {
                title = field(0).to_string();
                project.company = field(1).to_string();
                project.manager = field(2).to_string();
                if !field(3).is_empty() {
                    project_calendar = field(3).to_string();
                }
                header_start = settings.date(field(4));
                if field(6).trim() == "1" {
                    project.schedule_from = ScheduleFrom::ProjectFinishDate;
                    if let Some(finish) = settings.date(field(5)) {
                        project.finish_date = finish;
                    }
                }
                if let Some(current) = settings.date(field(7)) {
                    project.current_date = current;
                }
                project.subject = field(26).to_string();
                project.author = field(27).to_string();
                project.keywords = field(28).to_string();
            }
            "40" => resource_model = model(&fields, &[]),
            "41" => resource_model = model(&fields, &RESOURCE_NAMES),
            "60" => task_model = model(&fields, &[]),
            "61" => task_model = model(&fields, &TASK_NAMES),
            "50" => {
                resource_calendar = false;
                let id = project.allocate_resource_id();
                let mut resource = Resource::new(id, "");
                let mut mpx_id = None;
                for (at, &code) in resource_model.iter().enumerate() {
                    let value = field(at);
                    if value.trim().is_empty() {
                        continue;
                    }
                    apply_resource_field(&mut resource, &mut mpx_id, code, value, &settings);
                }
                resource_ids.insert(mpx_id.unwrap_or(project.resources.len() as i64 + 1), id);
                project.resources.push(resource);
            }
            "51" => {
                if let Some(resource) = project.resources.last_mut() {
                    resource.notes = field(0).to_string();
                }
            }
            "70" => {
                let id = project.allocate_task_id();
                let mut raw = RawTask {
                    task: Task::new(id, "", 0),
                    mpx_id: None,
                    unique_id: None,
                    predecessors: String::new(),
                    unique_predecessors: String::new(),
                    resource_names: String::new(),
                    start: None,
                    baseline: (None, None, 0, 0, 0.0),
                    interims: [(None, None); INTERIM_COUNT],
                    assignments: Vec::new(),
                };
                for (at, &code) in task_model.iter().enumerate() {
                    let value = field(at);
                    if value.trim().is_empty() {
                        continue;
                    }
                    apply_task_field(&mut raw, code, value, &settings);
                }
                tasks.push(raw);
            }
            "71" => {
                if let Some(raw) = tasks.last_mut() {
                    raw.task.notes = field(0).to_string();
                }
            }
            "75" => {
                if let Some(raw) = tasks.last_mut() {
                    let resource: i64 = field(0).trim().parse().unwrap_or(0);
                    let units = settings.number(field(1)).map(|u| u / 100.0).unwrap_or(1.0);
                    let mut assignment = Assignment::new(0, units);
                    if let Some(work) = settings.duration(field(2)) {
                        assignment.work_minutes = Some(work.minutes);
                    }
                    if let Some(actual) = settings.duration(field(4)) {
                        assignment.actual_work_minutes = actual.minutes;
                    }
                    if let Some(overtime) = settings.duration(field(5)) {
                        assignment.overtime_work_minutes = overtime.minutes;
                    }
                    if let Some(cost) = settings.number(field(8)) {
                        assignment.actual_cost = cost;
                    }
                    if let Some(delay) = settings.duration(field(11)) {
                        assignment.delay_minutes = delay.minutes;
                    }
                    raw.assignments.push((resource, assignment));
                }
            }
            // Comments, the header, recurring task rules (their occurrences
            // follow as ordinary tasks), workgroup and field definition
            // records carry nothing this model holds.
            _ => {}
        }
    }

    if tasks.is_empty() && project.resources.is_empty() {
        return Err(MpxError::Empty);
    }

    // The calendar the header names is the plan's; the rest join its library.
    if let Some(at) = calendars.iter().position(|c| c.name.eq_ignore_ascii_case(&project_calendar)) {
        project.calendar = calendars.remove(at);
    } else if !calendars.is_empty() {
        project.calendar = calendars.remove(0);
    }
    project.calendars = calendars;

    let start = header_start
        .or_else(|| tasks.iter().filter_map(|raw| raw.task.actual_start.or(raw.start)).min())
        .unwrap_or(project.start_date);
    finish_tasks(&mut project, tasks, &resource_ids, &settings);

    project.start_date = start;
    if project.schedule_from == ScheduleFrom::ProjectStartDate {
        project.finish_date = start;
    }
    project.name = if title.is_empty() { "Imported plan".into() } else { title };
    Ok(project)
}

/// A base calendar from its 20 record: name, then Sunday to Saturday as 0 for
/// non-working and 1 for working.
fn base_calendar(name: &str, days: &[String]) -> WorkCalendar {
    let mut calendar = WorkCalendar::standard();
    calendar.name = if name.is_empty() { "Standard".into() } else { name.to_string() };
    for (sunday_first, value) in days.iter().take(7).enumerate() {
        let monday_first = (sunday_first + 6) % 7;
        calendar.week[monday_first] = match value.trim() {
            "0" => DayShifts::nonworking(),
            _ => DayShifts::standard(),
        };
    }
    calendar
}

fn shifts(times: &[String], settings: &Settings) -> Vec<Shift> {
    times
        .chunks(2)
        .filter_map(|pair| {
            let start = settings.time(pair.first()?)?;
            let end = settings.time(pair.get(1)?)?;
            (end > start).then_some(Shift { start, end })
        })
        .collect()
}

/// A 25 record: the hours of one weekday, Sunday being 1.
fn set_hours(calendar: &mut WorkCalendar, fields: &[String], settings: &Settings) {
    let Some(day) = fields.first().and_then(|d| d.trim().parse::<usize>().ok()).filter(|d| (1..=7).contains(d)) else {
        return;
    };
    let monday_first = (day + 5) % 7;
    if calendar.week[monday_first].shifts.is_empty() {
        return;
    }
    let hours = shifts(&fields[1..], settings);
    if !hours.is_empty() {
        calendar.week[monday_first] = DayShifts { shifts: hours };
    }
}

/// A 26 or 57 record: from, to, whether it is working, then its hours.
fn exception(fields: &[String], settings: &Settings) -> CalendarException {
    let field = |index: usize| fields.get(index).map(String::as_str).unwrap_or("");
    let from = settings.date(field(0)).map(|d| d.date()).unwrap_or_default();
    let to = settings.date(field(1)).map(|d| d.date()).unwrap_or(from);
    let shifts = if yes(field(2)) {
        let hours = shifts(fields.get(3..).unwrap_or(&[]), settings);
        if hours.is_empty() { DayShifts::standard() } else { DayShifts { shifts: hours } }
    } else {
        DayShifts::nonworking()
    };
    CalendarException { name: String::new(), from, to, shifts, recurrence: None }
}

fn apply_resource_field(resource: &mut Resource, mpx_id: &mut Option<i64>, code: u16, value: &str, settings: &Settings) {
    let text = value.to_string();
    match code {
        1 => resource.name = text,
        2 => resource.initials = text,
        3 => resource.group = text,
        4 => resource.code = text,
        5..=9 => {
            resource.custom.insert(Slot::new(CustomKind::Text, (code - 4) as u8), text);
        }
        10 => resource.notes = text,
        11 => resource.email = text,
        40 => *mpx_id = value.trim().parse().ok(),
        41 => {
            // Max Units is a percentage in MPX.
            if let Some(units) = settings.number(value) {
                resource.max_units = units / 100.0;
            }
        }
        42 => resource.standard_rate = settings.rate(value).unwrap_or(resource.standard_rate),
        43 => resource.overtime_rate = settings.rate(value).unwrap_or(resource.overtime_rate),
        44 => resource.cost_per_use = settings.number(value).unwrap_or(resource.cost_per_use),
        45 => resource.accrue_at = accrue(value),
        48 => resource.base_calendar = text,
        _ => {}
    }
}

fn custom_date(at: NaiveDateTime) -> String {
    at.format("%Y-%m-%d %H:%M").to_string()
}

fn apply_task_field(raw: &mut RawTask, code: u16, value: &str, settings: &Settings) {
    let task = &mut raw.task;
    let text = value.to_string();
    let custom = |kind: CustomKind, number: u16| Slot::new(kind, number as u8);
    match code {
        1 => task.name = text,
        2 => task.wbs_code = text,
        3 => {
            // MPX counts levels from one, this model from zero.
            task.outline_level = value.trim().parse::<u16>().unwrap_or(1).saturating_sub(1);
        }
        4..=13 => {
            task.custom.insert(custom(CustomKind::Text, code - 3), text);
        }
        14 => task.notes = text,
        15 => task.contact = text,
        21 => raw.baseline.3 = settings.duration(value).map(|d| d.minutes).unwrap_or(0),
        31 => raw.baseline.4 = settings.number(value).unwrap_or(0.0),
        32 => task.actual_cost = settings.number(value).unwrap_or(0.0),
        22 => task.actual_work_minutes = settings.duration(value).map(|d| d.minutes).unwrap_or(0),
        35 => task.fixed_cost = settings.number(value).unwrap_or(0.0),
        36..=38 => {
            if let Some(cost) = settings.number(value) {
                task.custom.insert(custom(CustomKind::Cost, code - 35), format!("{cost}"));
            }
        }
        50 => raw.start = settings.date(value),
        40 => {
            if let Some(duration) = settings.duration(value) {
                task.duration_minutes = duration.minutes.max(0);
                task.estimated = duration.estimated;
                task.elapsed_duration = duration.elapsed;
            }
        }
        41 => raw.baseline.2 = settings.duration(value).map(|d| d.minutes).unwrap_or(0),
        42 => task.actual_duration_minutes = settings.duration(value).map(|d| d.minutes),
        43 => task.remaining_duration_minutes = settings.duration(value).map(|d| d.minutes),
        44 => task.percent_complete = settings.number(value).unwrap_or(0.0).clamp(0.0, 100.0) as u8,
        25 => task.percent_work_complete = settings.number(value).map(|p| p.clamp(0.0, 100.0) as u8),
        46..=48 => {
            if let Some(duration) = settings.duration(value) {
                task.custom
                    .insert(custom(CustomKind::Duration, code - 45), crate::duration::format_duration(duration.minutes));
            }
        }
        56 => raw.baseline.0 = settings.date(value),
        57 => raw.baseline.1 = settings.date(value),
        58 => task.actual_start = settings.date(value),
        59 => task.actual_finish = settings.date(value),
        60 | 62 | 64 | 126 | 128 => {
            let n = match code {
                60 => 0,
                62 => 1,
                64 => 2,
                126 => 3,
                _ => 4,
            };
            raw.interims[n].0 = settings.date(value);
        }
        61 | 63 | 65 | 127 | 129 => {
            let n = match code {
                61 => 0,
                63 => 1,
                65 => 2,
                127 => 3,
                _ => 4,
            };
            raw.interims[n].1 = settings.date(value);
        }
        68 => task.constraint_date = settings.date(value),
        70 => raw.predecessors = text,
        72 => raw.resource_names = text,
        74 => raw.unique_predecessors = text,
        // Fixed is Project 98's fixed duration task type.
        80 => {
            if yes(value) {
                task.task_type = TaskType::FixedDuration;
            }
        }
        81 => task.marked_milestone = yes(value),
        84 => task.rollup = yes(value),
        90 => raw.mpx_id = value.trim().parse().ok(),
        91 => task.constraint = constraint(value),
        95 => task.priority = priority(value).unwrap_or(task.priority),
        98 => raw.unique_id = value.trim().parse().ok(),
        110..=119 => {
            task.custom.insert(custom(CustomKind::Flag, code - 109), if yes(value) { "Yes" } else { "No" }.into());
        }
        123 => task.hide_bar = yes(value),
        125 => task.created = settings.date(value),
        140..=144 => {
            if let Some(number) = settings.number(value) {
                task.custom.insert(custom(CustomKind::Number, code - 139), format!("{number}"));
            }
        }
        150 => task.stop = settings.date(value),
        151 => task.resume = settings.date(value),
        _ => {}
    }
}

/// One entry of a predecessor list: `12`, `12SS`, `12FS+2d`, `12FF-25%`.
fn predecessor(entry: &str, settings: &Settings) -> Option<(i64, LinkType, i64, LagFormat)> {
    let entry = entry.trim();
    let digits = entry.find(|c: char| !c.is_ascii_digit()).unwrap_or(entry.len());
    let id: i64 = entry[..digits].parse().ok()?;
    let rest = entry[digits..].trim();
    let (kind, rest) = match rest.get(..2).map(str::to_ascii_uppercase).as_deref() {
        Some("SS") => (LinkType::SS, &rest[2..]),
        Some("FF") => (LinkType::FF, &rest[2..]),
        Some("SF") => (LinkType::SF, &rest[2..]),
        Some("FS") => (LinkType::FS, &rest[2..]),
        _ => (LinkType::FS, rest),
    };
    let rest = rest.trim();
    if rest.is_empty() {
        return Some((id, kind, 0, LagFormat::Working));
    }
    let negative = rest.starts_with('-');
    let magnitude = rest.trim_start_matches(['+', '-']);
    let sign = if negative { -1 } else { 1 };
    if let Some(percent) = magnitude.strip_suffix('%') {
        let value = settings.number(percent)?;
        return Some((id, kind, sign * value.round() as i64, LagFormat::PercentOfPredecessor));
    }
    let lag = settings.duration(magnitude)?;
    let format = if lag.elapsed { LagFormat::Elapsed } else { LagFormat::Working };
    Some((id, kind, sign * lag.minutes, format))
}

/// Turn the raw tasks into the plan's tasks, links and assignments.
fn finish_tasks(project: &mut Project, tasks: Vec<RawTask>, resources: &HashMap<i64, ResourceId>, settings: &Settings) {
    let mut by_id: HashMap<i64, TaskId> = HashMap::new();
    let mut by_unique: HashMap<i64, TaskId> = HashMap::new();
    for (row, raw) in tasks.iter().enumerate() {
        by_id.insert(raw.mpx_id.unwrap_or(row as i64 + 1), raw.task.id);
        if let Some(unique) = raw.unique_id {
            by_unique.insert(unique, raw.task.id);
        }
    }
    let by_name: HashMap<String, ResourceId> =
        project.resources.iter().map(|r| (r.name.to_lowercase(), r.id)).collect();

    let mut links = Vec::new();
    for mut raw in tasks {
        let successor = raw.task.id;
        // Unique IDs are the steadier reference, so they win when both exist.
        let (list, map) = if raw.unique_predecessors.trim().is_empty() {
            (&raw.predecessors, &by_id)
        } else {
            (&raw.unique_predecessors, &by_unique)
        };
        for entry in list.split([',', ';']).filter(|e| !e.trim().is_empty()) {
            if let Some((id, kind, lag_minutes, lag_format)) = predecessor(entry, settings)
                && let Some(&predecessor) = map.get(&id)
            {
                links.push(Link { predecessor, successor, kind, lag_minutes, lag_format });
            }
        }

        let task = &mut raw.task;
        if let (Some(start), Some(finish)) = (raw.baseline.0, raw.baseline.1) {
            task.baselines[0] = Some(Baseline {
                start,
                finish,
                duration_minutes: raw.baseline.2,
                work_minutes: raw.baseline.3,
                cost: raw.baseline.4,
            });
        }
        for (n, interim) in raw.interims.iter().enumerate() {
            match *interim {
                (Some(start), Some(finish)) => task.interims[n] = Some(InterimPlan { start, finish }),
                (Some(start), None) => {
                    task.custom.insert(Slot::new(CustomKind::Start, n as u8 + 1), custom_date(start));
                }
                (None, Some(finish)) => {
                    task.custom.insert(Slot::new(CustomKind::Finish, n as u8 + 1), custom_date(finish));
                }
                (None, None) => {}
            }
        }
        // A Milestone flag on a task with no duration says nothing more.
        if task.duration_minutes == 0 {
            task.marked_milestone = false;
        }

        for (resource, mut assignment) in raw.assignments {
            if let Some(&id) = resources.get(&resource) {
                assignment.resource = id;
                task.assignments.push(assignment);
            }
        }
        // Without 75 records, Resource Names is the only account of who works
        // on the task: `Ada,Bob[50%]`.
        if task.assignments.is_empty() {
            for entry in raw.resource_names.split([',', ';']).filter(|e| !e.trim().is_empty()) {
                let (name, units) = match entry.split_once('[') {
                    Some((name, units)) => {
                        (name.trim(), settings.number(units.trim_end_matches(']')).map(|u| u / 100.0).unwrap_or(1.0))
                    }
                    None => (entry.trim(), 1.0),
                };
                if let Some(&id) = by_name.get(&name.to_lowercase()) {
                    task.assignments.push(Assignment::new(id, units));
                }
            }
        }
        project.tasks.push(raw.task);
    }
    for link in links {
        project.add_link(link);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plan as Project 98 writes it: settings, a calendar, two resources
    /// and three tasks. Built rather than written out so the header's 29
    /// fields can be counted rather than eyeballed.
    fn sample_text() -> String {
        let header = format!("30,Depot Refit,Acme,Grace,Standard,8/17/26 8:00,,0,8/17/26{}Refits,Ada,depot", ",".repeat(19));
        [
            "MPX,Microsoft Project for Windows,4.0,ANSI",
            "10,$,1,2,\",\",.",
            "11,1,0,1,8.00,40.00,$0.00/h,$0.00/h,1,0",
            "12,0,1,8:00,/,:,am,pm,0,0",
            "20,Standard,0,1,1,1,1,1,0",
            "25,2,8:00,12:00,13:00,17:00",
            "25,6,8:00,12:00",
            "26,12/25/26,12/25/26,0",
            &header,
            "40,40,1,2,41,42,43,44,45",
            "50,1,Ada,A,100,$50.00/h,$75.00/h,$10.00,Start",
            "51,Brings her own tools",
            "50,2,Concrete,C,100,$120.00/h,$0.00/h,$0.00,End",
            "60,90,98,1,3,40,70,74,91,68,95,4,110,81",
            "70,1,10,Design,1,3d,,,0,,Medium,Plans,Yes,No",
            "71,\"Line one\u{7f}line two\"",
            "75,1,50,12h,12h,0h,0h,$300.00,$300.00,$0.00,8/17/26,8/19/26,0h,1",
            "70,2,11,Build,1,5d,1FS+2d,,4,8/24/26,High,,,No",
            "70,3,12,Handover,1,0d,,\"10,11SS-25%\",0,,,,,Yes",
        ]
        .join("\r\n")
    }

    fn sample() -> Project {
        from_mpx(sample_text().as_bytes()).expect("the sample reads")
    }

    #[test]
    fn something_that_is_not_mpx_is_refused() {
        assert_eq!(from_mpx(b"<Project/>").unwrap_err(), MpxError::NotMpx);
        assert_eq!(from_mpx(b"MPX,x,4.0,ANSI\r\n").unwrap_err(), MpxError::Empty);
    }

    #[test]
    fn the_header_settings_and_calendar_are_read() {
        let project = sample();
        assert_eq!(project.name, "Depot Refit");
        assert_eq!(project.company, "Acme");
        assert_eq!(project.manager, "Grace");
        assert_eq!((project.subject.as_str(), project.author.as_str(), project.keywords.as_str()), ("Refits", "Ada", "depot"));
        assert_eq!(project.start_date, NaiveDate::from_ymd_opt(2026, 8, 17).unwrap().and_hms_opt(8, 0, 0).unwrap());
        assert_eq!(project.calendar.name, "Standard");
        // Friday works the morning only; Saturday and Sunday not at all.
        assert_eq!(project.calendar.week[4].minutes(), 240);
        assert_eq!(project.calendar.week[0].minutes(), 480);
        assert!(project.calendar.week[5].shifts.is_empty() && project.calendar.week[6].shifts.is_empty());
        assert_eq!(project.calendar.exceptions.len(), 1);
        assert_eq!(project.calendar.exceptions[0].from, NaiveDate::from_ymd_opt(2026, 12, 25).unwrap());
    }

    #[test]
    fn resources_follow_their_model_record() {
        let project = sample();
        let ada = &project.resources[0];
        assert_eq!((ada.name.as_str(), ada.initials.as_str()), ("Ada", "A"));
        assert_eq!(ada.max_units, 1.0);
        assert_eq!((ada.standard_rate, ada.overtime_rate, ada.cost_per_use), (50.0, 75.0, 10.0));
        assert_eq!(ada.accrue_at, AccrueAt::Start);
        assert_eq!(ada.notes, "Brings her own tools");
        assert_eq!(project.resources[1].accrue_at, AccrueAt::End);
    }

    #[test]
    fn tasks_links_and_assignments_follow_their_model_record() {
        let project = sample();
        let names: Vec<_> = project.tasks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Design", "Build", "Handover"]);
        let design = &project.tasks[0];
        assert_eq!(design.duration_minutes, 3 * 480);
        assert_eq!(design.notes, "Line one\nline two", "MPX writes a line break in a note as 0x7F");
        assert_eq!(design.custom[&Slot::new(CustomKind::Text, 1)], "Plans");
        assert_eq!(design.custom[&Slot::new(CustomKind::Flag, 1)], "Yes");
        assert_eq!(design.priority, 500);
        assert_eq!(design.assignments.len(), 1);
        assert_eq!(design.assignments[0].resource, project.resources[0].id);
        assert_eq!(design.assignments[0].units, 0.5);
        assert_eq!(design.assignments[0].work_minutes, Some(720));

        let build = &project.tasks[1];
        assert_eq!(build.constraint, ConstraintType::StartNoEarlierThan);
        assert_eq!(build.constraint_date, NaiveDate::from_ymd_opt(2026, 8, 24).unwrap().and_hms_opt(8, 0, 0));
        assert_eq!(build.priority, 600);

        // Handover's predecessors are given by unique ID, Build's by ID.
        let link = |from: usize, to: usize| {
            project
                .links
                .iter()
                .find(|l| l.predecessor == project.tasks[from].id && l.successor == project.tasks[to].id)
                .copied()
        };
        let design_build = link(0, 1).expect("Build follows Design");
        assert_eq!((design_build.kind, design_build.lag_minutes), (LinkType::FS, 2 * 480));
        let build_handover = link(1, 2).expect("Handover follows Build");
        assert_eq!(build_handover.kind, LinkType::SS);
        assert_eq!((build_handover.lag_minutes, build_handover.lag_format), (-25, LagFormat::PercentOfPredecessor));
        assert!(link(0, 2).is_some());
        assert!(!project.tasks[2].marked_milestone, "a zero length milestone is simply a milestone");
    }

    #[test]
    fn a_plan_read_from_mpx_schedules() {
        let mut project = sample();
        crate::schedule(&mut project).expect("it schedules");
        let build = &project.tasks[1];
        assert!(build.scheduled.start >= NaiveDate::from_ymd_opt(2026, 8, 24).unwrap().and_hms_opt(8, 0, 0).unwrap());
    }

    #[test]
    fn a_day_first_file_with_a_semicolon_and_decimal_comma_reads_the_same() {
        let text = "MPX;Microsoft Project for Windows;4.0;ANSI\n\
10;EUR;0;2;.;,\n\
12;1;1;8:00;.;:;;;0;0\n\
60;1;40;50;35\n\
70;Fundament;2,5d;17.08.2026 08:00;1.234,50\n";
        let project = from_mpx(text.as_bytes()).unwrap();
        let task = &project.tasks[0];
        assert_eq!(task.duration_minutes, 1200);
        assert_eq!(task.fixed_cost, 1234.5);
        assert_eq!(project.start_date, NaiveDate::from_ymd_opt(2026, 8, 17).unwrap().and_hms_opt(8, 0, 0).unwrap());
    }

    #[test]
    fn an_ansi_file_with_accents_reads_as_latin_one() {
        let mut bytes = b"MPX,x,4.0,ANSI\n60,1\n70,Caf".to_vec();
        bytes.push(0xE9);
        bytes.push(b'\n');
        assert_eq!(from_mpx(&bytes).unwrap().tasks[0].name, "Caf\u{e9}");
    }

    #[test]
    fn a_resource_names_column_assigns_when_there_are_no_assignment_records() {
        let text = "MPX,x,4.0,ANSI\n40,1\n50,Ada\n60,1,72\n70,Dig,Ada[50%]\n";
        let project = from_mpx(text.as_bytes()).unwrap();
        assert_eq!(project.tasks[0].assignments, vec![Assignment::new(project.resources[0].id, 0.5)]);
    }

    #[test]
    fn rates_in_other_units_become_hourly() {
        let settings = Settings::default();
        assert_eq!(settings.rate("$400.00/d"), Some(50.0));
        assert_eq!(settings.rate("$2000/w"), Some(50.0));
        assert_eq!(settings.rate("$1/m"), Some(60.0));
    }

    #[test]
    fn priorities_are_read_as_words_or_numbers() {
        assert_eq!(priority("Lowest"), Some(100));
        assert_eq!(priority("Do Not Level"), Some(1000));
        assert_eq!(priority("4"), Some(500));
        assert_eq!(priority("750"), Some(750));
    }
}

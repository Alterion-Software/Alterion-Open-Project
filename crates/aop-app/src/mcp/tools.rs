//! Alterion Open Project's tools, carried out on the plan in the window.
//!
//! Each tool is a function of the application state and its arguments, run on
//! the interface thread inside `state.edit`, so it sees exactly the plan the
//! planner sees and its edit is drawn the moment it returns. Reading tools
//! only read. Editing tools go through [`AppState::assistant_step`], which
//! makes the call one undo step and one change log entry credited to the
//! assistant, replays it to collaborators, and puts everything back if any
//! part of the call is refused or the plan would stop scheduling.
//!
//! The descriptions and argument schemas the assistant sees live in
//! `alterion_shell::mcp::catalogue::project`; a test below holds the two lists
//! together.

use alterion_shell::mcp::ToolError;
use aop_core::{
    AccrueAt, Assignment, CalendarException, ConstraintType, DayShifts, Link, Project, ResourceKind, ScheduleFrom, Shift, Task,
    TaskId, TaskMode, WorkCalendar,
};
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use serde_json::{Map, Value, json};

use super::AUTHOR;
use super::args::{Checked, Obj, read_time, row_of};
use crate::state::{AppState, Dialog};

/// Carry out one tool call.
pub fn run(state: &mut AppState, tool: &str, args: &Value) -> Checked<Value> {
    let args = match args {
        Value::Null => &Value::Object(Map::new()),
        other => other,
    };
    let args = Obj::of(args, "")?;
    match tool {
        "get_project" => only(&args, &[]).map(|_| project_summary(state)),
        "list_tasks" => list_tasks(state, &args),
        "get_task" => get_task(state, &args),
        "list_resources" => only(&args, &[]).map(|_| list_resources(state)),
        "list_calendars" => only(&args, &[]).map(|_| list_calendars(&state.project)),
        "get_critical_path" => only(&args, &[]).map(|_| critical_path(&state.project)),
        "get_schedule_summary" => only(&args, &[]).map(|_| schedule_summary(state)),
        "get_selection" => only(&args, &[]).map(|_| selection(state)),
        "list_templates" => only(&args, &[]).map(|_| templates()),
        "create_tasks" => create_tasks(state, &args),
        "update_tasks" => update_tasks(state, &args),
        "delete_tasks" => delete_tasks(state, &args),
        "indent_tasks" => shift_tasks(state, &args, true),
        "outdent_tasks" => shift_tasks(state, &args, false),
        "move_tasks" => move_tasks(state, &args),
        "link_tasks" => link_tasks(state, &args),
        "unlink_tasks" => unlink_tasks(state, &args),
        "create_resources" => create_resources(state, &args),
        "update_resources" => update_resources(state, &args),
        "delete_resources" => delete_resources(state, &args),
        "assign_resources" => assign(state, &args, Booking::Assign),
        "update_assignments" => assign(state, &args, Booking::Update),
        "unassign_resources" => assign(state, &args, Booking::Remove),
        "create_calendar" => create_calendar(state, &args),
        "delete_calendar" => delete_calendar(state, &args),
        "set_working_time" => set_working_time(state, &args),
        "set_calendar_exceptions" => set_calendar_exceptions(state, &args),
        "set_project_info" => set_project_info(state, &args),
        "set_baseline" => baseline(state, &args, true),
        "clear_baseline" => baseline(state, &args, false),
        "select_tasks" => select_tasks(state, &args),
        "scroll_to" => scroll_to(state, &args),
        "undo" => undo_redo(state, &args, true),
        "redo" => undo_redo(state, &args, false),
        "save" => save(state, &args),
        "save_as" => save_as(state, &args),
        "export" => export(state, &args),
        "open_file" => open_file(state, &args),
        "new_project" => new_project(state, &args),
        _ => Err(ToolError::new("unknown_tool", format!("There is no tool called {tool}."))),
    }
}

fn only(args: &Obj, keys: &[&str]) -> Checked<()> {
    args.allow(keys)
}

/// One edit, as one step credited to the assistant. The refusal text from the
/// step is a sentence for the assistant; it comes back as a refusal.
fn step<T>(state: &mut AppState, summary: &str, work: impl FnOnce(&mut AppState) -> Checked<T>) -> Checked<T> {
    let mut detail: Option<ToolError> = None;
    let outcome = state.assistant_step(AUTHOR, summary, |s| {
        work(s).map_err(|error| {
            let message = error.message.clone();
            detail = Some(error);
            message
        })
    });
    outcome.map_err(|message| detail.unwrap_or_else(|| ToolError::refused(message)))
}

// ---- formatting ---------------------------------------------------------

fn when(at: NaiveDateTime) -> String {
    at.format("%Y-%m-%dT%H:%M").to_string()
}

fn span(minutes: i64) -> String {
    aop_core::format_duration(minutes)
}

fn constraint_code(kind: ConstraintType) -> &'static str {
    match kind {
        ConstraintType::AsSoonAsPossible => "asap",
        ConstraintType::AsLateAsPossible => "alap",
        ConstraintType::StartNoEarlierThan => "snet",
        ConstraintType::StartNoLaterThan => "snlt",
        ConstraintType::FinishNoEarlierThan => "fnet",
        ConstraintType::FinishNoLaterThan => "fnlt",
        ConstraintType::MustStartOn => "mso",
        ConstraintType::MustFinishOn => "mfo",
    }
}

fn kind_code(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Work => "work",
        ResourceKind::Material => "material",
        ResourceKind::Cost => "cost",
    }
}

fn percent(units: f64) -> f64 {
    (units * 1000.0).round() / 10.0
}

/// Units as the assistant reads and writes them: a percentage of time for a
/// work resource, but the quantity itself for a material and the number of
/// rate units for a cost resource, which is what those mean on the sheet.
fn units_out(project: &Project, resource: u32, units: f64) -> f64 {
    match project.resource(resource).map(|r| r.kind) {
        Some(ResourceKind::Material | ResourceKind::Cost) => units,
        _ => percent(units),
    }
}

fn units_in(project: &Project, resource: u32, given: Option<f64>) -> f64 {
    match project.resource(resource).map(|r| r.kind) {
        Some(ResourceKind::Material | ResourceKind::Cost) => given.unwrap_or(1.0),
        _ => given.unwrap_or(100.0) / 100.0,
    }
}

fn accrual_code(at: AccrueAt) -> &'static str {
    match at {
        AccrueAt::Start => "start",
        AccrueAt::Prorated => "prorated",
        AccrueAt::End => "end",
    }
}

fn read_accrual(item: &Obj, key: &str) -> Checked<Option<AccrueAt>> {
    Ok(match item.text(key)? {
        None => None,
        Some("start") => Some(AccrueAt::Start),
        Some("prorated") => Some(AccrueAt::Prorated),
        Some("end") => Some(AccrueAt::End),
        Some(_) => return Err(ToolError::invalid(format!("{} must be start, prorated or end.", item.path(key)))),
    })
}

/// A `calendar` field: `Some("")` to go back to the project calendar, the
/// name of a calendar in the plan's library, or `None` when not given.
fn read_calendar(project: &Project, item: &Obj, key: &str) -> Checked<Option<String>> {
    if item.is_null(key) {
        return Ok(Some(String::new()));
    }
    let Some(name) = item.text(key)? else {
        return Ok(None);
    };
    let name = name.trim();
    if name.is_empty() || name == project.calendar.name {
        return Ok(Some(String::new()));
    }
    match project.calendar_named(name) {
        Some(calendar) => Ok(Some(calendar.name.clone())),
        None => Err(ToolError::not_found(format!(
            "{}: there is no calendar called {name:?}. list_calendars shows them; create_calendar makes one.",
            item.path(key)
        ))),
    }
}

fn calendar_out(name: &str) -> Value {
    if name.is_empty() { Value::Null } else { json!(name) }
}

fn link_json(project: &Project, link: &Link, other: TaskId) -> Value {
    json!({
        "uid": other,
        "row": project.index_of(other).map(|row| row + 1),
        "name": project.task(other).map(|t| t.name.clone()),
        "type": link.kind.code(),
        "lag": aop_core::duration::format_lag_with(link.lag_minutes, link.lag_format, project.duration_units()),
    })
}

/// The fields `list_tasks` gives when it is not asked for any.
const DEFAULT_FIELDS: &[&str] = &[
    "row", "name", "outline_level", "summary", "milestone", "duration", "start", "finish", "percent_complete", "critical",
    "predecessors", "resources",
];

/// Every field a task can be listed with.
const ALL_FIELDS: &[&str] = &[
    "uid", "row", "name", "outline_level", "summary", "milestone", "duration", "start", "finish", "percent_complete",
    "critical", "predecessors", "resources", "wbs", "mode", "constraint", "deadline", "notes", "total_slack",
    "free_slack", "work", "cost", "baseline_start", "baseline_finish", "active", "priority", "parent", "fixed_cost",
    "fixed_cost_accrual", "calendar",
];

fn task_field(project: &Project, row: usize, field: &str) -> Value {
    let task = &project.tasks[row];
    let scheduled = &task.scheduled;
    match field {
        "uid" => json!(task.id),
        "row" => json!(row + 1),
        "name" => json!(task.name),
        "outline_level" => json!(task.outline_level + 1),
        "summary" => json!(project.is_summary(row)),
        "milestone" => json!(task.is_milestone()),
        "duration" => json!(span(scheduled.duration_minutes)),
        "start" => json!(when(scheduled.start)),
        "finish" => json!(when(scheduled.finish)),
        "percent_complete" => json!(task.percent_complete),
        "critical" => json!(scheduled.critical),
        "predecessors" => Value::Array(
            project.predecessors_of(task.id).iter().map(|link| link_json(project, link, link.predecessor)).collect(),
        ),
        "resources" => Value::Array(
            task.assignments
                .iter()
                .map(|a| {
                    json!({
                        "uid": a.resource,
                        "name": project.resource(a.resource).map(|r| r.name.clone()),
                        "units": units_out(project, a.resource, a.units),
                    })
                })
                .collect(),
        ),
        "wbs" => json!(project.wbs(row)),
        "mode" => json!(if task.mode == TaskMode::Manual { "manual" } else { "auto" }),
        "constraint" => json!({
            "type": constraint_code(task.constraint),
            "date": task.constraint_date.map(when),
        }),
        "deadline" => json!(task.deadline.map(when)),
        "notes" => json!(task.notes),
        "total_slack" => json!(span(scheduled.total_slack_minutes)),
        "free_slack" => json!(span(scheduled.free_slack_minutes)),
        "work" => json!(aop_core::format_work(scheduled.work_minutes)),
        "cost" => json!(scheduled.cost),
        "baseline_start" => json!(task.baselines[0].as_ref().map(|b| when(b.start))),
        "baseline_finish" => json!(task.baselines[0].as_ref().map(|b| when(b.finish))),
        "active" => json!(task.active),
        "priority" => json!(task.priority),
        "parent" => json!(project.parent_index(row).map(|p| project.tasks[p].id)),
        "fixed_cost" => json!(task.fixed_cost),
        "fixed_cost_accrual" => json!(accrual_code(task.fixed_cost_accrual)),
        "calendar" => calendar_out(&task.calendar),
        _ => Value::Null,
    }
}

fn task_json(project: &Project, row: usize, fields: &[&str]) -> Value {
    let mut out = Map::new();
    out.insert("uid".into(), json!(project.tasks[row].id));
    for field in fields {
        out.insert((*field).to_string(), task_field(project, row, field));
    }
    Value::Object(out)
}

/// A short reference to a task, for answers that only need to say which.
fn brief(project: &Project, uid: TaskId) -> Value {
    match project.index_of(uid) {
        Some(row) => json!({"uid": uid, "row": row + 1, "name": project.tasks[row].name}),
        None => json!({"uid": uid}),
    }
}

// ---- reading ------------------------------------------------------------

pub fn project_summary(state: &AppState) -> Value {
    let project = &state.project;
    let (start, finish, duration) = match &state.report {
        Ok(report) => (when(report.start), when(report.finish), Some(span(report.duration_minutes))),
        Err(_) => (when(project.start_date), when(project.finish_date), None),
    };
    json!({
        "name": project.name,
        "file": state.file_path.as_ref().map(|p| p.display().to_string()),
        "unsaved_changes": state.dirty,
        "start": start,
        "finish": finish,
        "duration": duration,
        "schedule_from": if project.schedule_from == ScheduleFrom::ProjectFinishDate { "finish" } else { "start" },
        "calendar": project.calendar.name,
        "status_date": project.status_date.map(when),
        "calculation": if project.options.manual_calculation { "manual" } else { "automatic" },
        "tasks": project.tasks.len(),
        "resources": project.resources.len(),
        "links": project.links.len(),
        "baseline_set": project.has_baseline(),
        "percent_complete": project.percent_complete(),
        "schedule_error": state.schedule_error(),
        "can_undo": state.can_undo(),
        "can_redo": state.can_redo(),
        "author": project.author,
        "company": project.company,
        "manager": project.manager,
        "currency": project.currency_symbol,
    })
}

fn list_tasks(state: &AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["offset", "limit", "fields", "uids", "text", "max_outline_level", "parent", "critical_only"])?;
    let project = &state.project;
    let offset = args.whole("offset", 0, i64::MAX)?.unwrap_or(0) as usize;
    let limit = args.whole("limit", 1, 1000)?.unwrap_or(200) as usize;
    let fields: Vec<&str> = match args.list("fields")? {
        None => DEFAULT_FIELDS.to_vec(),
        Some(asked) => {
            let mut fields = Vec::new();
            for (index, value) in asked.iter().enumerate() {
                let name = value.as_str().unwrap_or("");
                match ALL_FIELDS.iter().find(|known| **known == name) {
                    Some(known) => fields.push(*known),
                    None => {
                        return Err(ToolError::invalid(format!(
                            "fields[{index}]: {value} is not a task field. Fields: {}.",
                            ALL_FIELDS.join(", ")
                        )));
                    }
                }
            }
            fields
        }
    };
    let only_uids = match args.get("uids") {
        Some(_) => Some(args.need_uids("uids")?),
        None => None,
    };
    let text = args.text("text")?.map(str::to_lowercase);
    let max_level = args.whole("max_outline_level", 1, u16::MAX as i64)?;
    let under = match args.uid("parent")? {
        Some(parent) => Some(project.descendants(row_of(project, parent, "parent")?)),
        None => None,
    };
    let critical_only = args.flag("critical_only")?.unwrap_or(false);

    let matching: Vec<usize> = (0..project.tasks.len())
        .filter(|&row| {
            let task = &project.tasks[row];
            only_uids.as_ref().is_none_or(|uids| uids.contains(&task.id))
                && text.as_ref().is_none_or(|text| task.name.to_lowercase().contains(text))
                && max_level.is_none_or(|level| (task.outline_level as i64) < level)
                && under.as_ref().is_none_or(|range| range.contains(&row))
                && (!critical_only || task.scheduled.critical)
        })
        .collect();
    let total = matching.len();
    let page: Vec<Value> = matching.iter().skip(offset).take(limit).map(|&row| task_json(project, row, &fields)).collect();
    let next = offset + page.len();
    Ok(json!({
        "total": total,
        "offset": offset,
        "returned": page.len(),
        "next_offset": if next < total { Some(next) } else { None },
        "tasks": page,
    }))
}

fn get_task(state: &AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["uid"])?;
    let project = &state.project;
    let uid = args.need_uid("uid")?;
    let row = row_of(project, uid, "uid")?;
    let task = &project.tasks[row];
    let mut out = task_json(project, row, ALL_FIELDS);
    let children: Vec<TaskId> = project
        .descendants(row)
        .filter(|&child| project.tasks[child].outline_level == task.outline_level + 1)
        .map(|child| project.tasks[child].id)
        .collect();
    out["children"] = json!(children);
    out["successors"] =
        Value::Array(project.successors_of(uid).iter().map(|link| link_json(project, link, link.successor)).collect());
    out["assignments"] = Value::Array(
        task.assignments
            .iter()
            .map(|a| {
                json!({
                    "resource": a.resource,
                    "name": project.resource(a.resource).map(|r| r.name.clone()),
                    "units": units_out(project, a.resource, a.units),
                    "work": aop_core::format_work(a.work_over(task.scheduled.duration_minutes)),
                })
            })
            .collect(),
    );
    out["late_start"] = json!(when(task.scheduled.late_start));
    out["late_finish"] = json!(when(task.scheduled.late_finish));
    Ok(out)
}

fn list_resources(state: &AppState) -> Value {
    let project = &state.project;
    let over: Vec<u32> = match &state.report {
        Ok(report) => report.overallocations.iter().map(|o| o.resource).collect(),
        Err(_) => Vec::new(),
    };
    let resources: Vec<Value> = project
        .resources
        .iter()
        .enumerate()
        .map(|(index, resource)| {
            let booked: Vec<Value> = project
                .tasks
                .iter()
                .filter_map(|task| {
                    task.assignments.iter().find(|a| a.resource == resource.id).map(|a| {
                        json!({
                            "task": task.id,
                            "name": task.name,
                            "units": units_out(project, a.resource, a.units),
                            "work": aop_core::format_work(a.work_over(task.scheduled.duration_minutes)),
                        })
                    })
                })
                .collect();
            json!({
                "uid": resource.id,
                "row": index + 1,
                "name": resource.name,
                "initials": resource.initials,
                "type": kind_code(resource.kind),
                "max_units": percent(resource.max_units),
                "standard_rate": resource.standard_rate,
                "overtime_rate": resource.overtime_rate,
                "cost_per_use": resource.cost_per_use,
                "group": resource.group,
                "email": resource.email,
                "material_label": resource.material_label,
                "calendar": calendar_out(&resource.base_calendar),
                "accrue_at": accrual_code(resource.accrue_at),
                "over_allocated": over.contains(&resource.id),
                "assignments": booked,
            })
        })
        .collect();
    json!({"resources": resources})
}

const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

fn shifts_json(day: &DayShifts) -> Value {
    Value::Array(
        day.shifts
            .iter()
            .map(|shift| json!({"start": shift.start.format("%H:%M").to_string(), "end": shift.end.format("%H:%M").to_string()}))
            .collect(),
    )
}

fn list_calendars(project: &Project) -> Value {
    let calendars: Vec<Value> = project
        .calendar_library()
        .map(|calendar| {
            json!({
                "name": calendar.name,
                "project_calendar": calendar.name == project.calendar.name,
                "week": DAYS.iter().zip(&calendar.week).map(|(day, shifts)| json!({
                    "day": day,
                    "working": shifts.is_working(),
                    "shifts": shifts_json(shifts),
                })).collect::<Vec<_>>(),
                "exceptions": calendar.exceptions.iter().map(|ex| json!({
                    "name": ex.name,
                    "start": ex.from.to_string(),
                    "finish": ex.to.to_string(),
                    "working": ex.shifts.is_working(),
                    "shifts": shifts_json(&ex.shifts),
                    "recurring": ex.recurrence.is_some(),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({"calendars": calendars})
}

fn critical_path(project: &Project) -> Value {
    let path = aop_core::critical_path(project);
    let steps: Vec<Value> = path
        .iter()
        .filter_map(|step| {
            let task = project.tasks.get(step.index)?;
            Some(json!({
                "uid": task.id,
                "row": step.index + 1,
                "name": task.name,
                "start": when(task.scheduled.start),
                "finish": when(task.scheduled.finish),
                "duration": span(task.scheduled.duration_minutes),
                "link_from_previous": step.link_from_previous.map(|kind| kind.code()),
                "lag_from_previous": (step.lag_minutes != 0).then(|| span(step.lag_minutes)),
            }))
        })
        .collect();
    json!({
        "tasks": steps,
        "span": span(aop_core::critical_path_span_minutes(project, &path)),
    })
}

fn schedule_summary(state: &AppState) -> Value {
    let project = &state.project;
    let report = match &state.report {
        Ok(report) => report,
        Err(why) => return json!({"schedule_error": why}),
    };
    let mut leaves: Vec<usize> = (0..project.tasks.len())
        .filter(|&row| !project.is_summary(row) && project.tasks[row].active && !project.tasks[row].is_complete())
        .collect();
    leaves.sort_by_key(|&row| project.tasks[row].scheduled.total_slack_minutes);
    let tightest: Vec<Value> = leaves
        .iter()
        .take(10)
        .map(|&row| {
            let task = &project.tasks[row];
            json!({"uid": task.id, "row": row + 1, "name": task.name, "total_slack": span(task.scheduled.total_slack_minutes), "critical": task.scheduled.critical})
        })
        .collect();
    json!({
        "start": when(report.start),
        "finish": when(report.finish),
        "duration": span(report.duration_minutes),
        "work": aop_core::format_work(report.total_work_minutes),
        "cost": report.total_cost,
        "currency": project.currency_symbol,
        "percent_complete": project.percent_complete(),
        "critical_tasks": report.critical_task_count,
        "least_slack": tightest,
        "over_allocated": report.overallocations.iter().map(|o| json!({
            "resource": o.resource,
            "name": o.resource_name,
            "from": o.first_date.to_string(),
            "days": o.days,
            "peak_units": percent(o.peak_units),
        })).collect::<Vec<_>>(),
    })
}

fn selection(state: &AppState) -> Value {
    let project = &state.project;
    let tasks: Vec<Value> = state
        .selection
        .iter()
        .filter_map(|&row| project.tasks.get(row).map(|task| json!({"uid": task.id, "row": row + 1, "name": task.name})))
        .collect();
    json!({"tasks": tasks})
}

fn templates() -> Value {
    let all: Vec<Value> = aop_core::templates::all()
        .iter()
        .map(|spec| json!({"id": spec.id, "name": spec.name, "description": spec.description}))
        .collect();
    json!({"templates": all})
}

// ---- dates --------------------------------------------------------------

/// A date the plan starts something on: the time given, or the first working
/// moment of that day.
fn morning(project: &Project, (date, time): (NaiveDate, Option<NaiveTime>)) -> NaiveDateTime {
    match time {
        Some(time) => date.and_time(time),
        None => project.calendar.next_working_instant(date.and_time(NaiveTime::MIN)),
    }
}

/// A date the plan finishes something on: the time given, or the end of that
/// working day, as the Finish column reads a typed date.
fn evening((date, time): (NaiveDate, Option<NaiveTime>)) -> NaiveDateTime {
    date.and_time(time.unwrap_or_else(|| NaiveTime::from_hms_opt(17, 0, 0).unwrap_or(NaiveTime::MIN)))
}

// ---- tasks --------------------------------------------------------------

/// The fields create and update share.
const TASK_FIELDS: &[&str] = &[
    "name", "duration", "milestone", "start", "finish", "constraint", "deadline", "notes", "mode", "percent_complete",
    "active", "priority", "fixed_cost", "fixed_cost_accrual", "calendar",
];

/// Write the given fields onto the task on `row`, as typing them into the
/// grid and the Task Information dialog would.
fn apply_fields(project: &mut Project, row: usize, item: &Obj) -> Checked<()> {
    let summary = project.is_summary(row);
    if summary && (item.has("duration") || item.has("milestone")) {
        return Err(ToolError::refused(format!(
            "{}: uid {} is a summary task; its duration comes from the tasks under it.",
            item.path("duration"),
            project.tasks[row].id
        )));
    }
    if item.has("start") && item.has("constraint") {
        return Err(ToolError::invalid(format!("{}: give start or constraint, not both.", item.path("start"))));
    }
    if item.has("finish") && item.has("constraint") {
        return Err(ToolError::invalid(format!("{}: give finish or constraint, not both.", item.path("finish"))));
    }

    if let Some(name) = item.text("name")? {
        if name.trim().is_empty() {
            return Err(ToolError::invalid(format!("{} must not be empty.", item.path("name"))));
        }
        project.tasks[row].name = name.trim().to_string();
    }
    if let Some((minutes, estimated)) = item.duration("duration", project, aop_core::DurationUnit::Days)? {
        let task = &mut project.tasks[row];
        task.duration_minutes = minutes;
        task.estimated = estimated;
    }
    match item.flag("milestone")? {
        Some(true) => project.tasks[row].duration_minutes = 0,
        Some(false) if !item.has("duration") && project.tasks[row].duration_minutes == 0 => {
            project.tasks[row].duration_minutes = aop_core::MINUTES_PER_DAY;
        }
        _ => {}
    }
    if let Some(mode) = item.text("mode")? {
        let start = project.tasks[row].scheduled.start;
        let task = &mut project.tasks[row];
        match mode {
            "auto" => {
                task.mode = TaskMode::Auto;
                task.manual_start = None;
            }
            "manual" => {
                if task.mode != TaskMode::Manual {
                    task.manual_start = Some(start);
                }
                task.mode = TaskMode::Manual;
            }
            _ => return Err(ToolError::invalid(format!("{} must be auto or manual.", item.path("mode")))),
        }
    }
    if let Some(date) = item.date("start")? {
        let at = morning(project, date);
        let task = &mut project.tasks[row];
        // A typed start pins the task, exactly as the Start column does.
        task.constraint = ConstraintType::StartNoEarlierThan;
        task.constraint_date = Some(at);
        if task.mode == TaskMode::Manual {
            task.manual_start = Some(at);
        }
    }
    if let Some(date) = item.date("finish")? {
        let at = if project.tasks[row].is_milestone() { morning(project, date) } else { evening(date) };
        let task = &mut project.tasks[row];
        task.constraint = ConstraintType::FinishNoEarlierThan;
        task.constraint_date = Some(at);
    }
    if let Some(value) = item.get("constraint") {
        let constraint = Obj::of(value, item.path("constraint"))?;
        constraint.allow(&["type", "date"])?;
        let kind = constraint.constraint_type("type")?;
        let date = constraint.date("date")?;
        let at = match (kind.needs_date(), date) {
            (true, None) => return Err(ToolError::invalid(format!("{} is required for {}.", constraint.path("date"), kind.label()))),
            (false, Some(_)) => {
                return Err(ToolError::invalid(format!("{}: {} takes no date.", constraint.path("date"), kind.label())));
            }
            (false, None) => None,
            (true, Some(date)) => Some(match kind {
                ConstraintType::FinishNoEarlierThan | ConstraintType::FinishNoLaterThan | ConstraintType::MustFinishOn => {
                    evening(date)
                }
                _ => morning(project, date),
            }),
        };
        let task = &mut project.tasks[row];
        task.constraint = kind;
        task.constraint_date = at;
    }
    if item.is_null("deadline") {
        project.tasks[row].deadline = None;
    } else if let Some(date) = item.date("deadline")? {
        project.tasks[row].deadline = Some(evening(date));
    }
    if let Some(notes) = item.text("notes")? {
        project.tasks[row].notes = notes.to_string();
    }
    if let Some(done) = item.whole("percent_complete", 0, 100)? {
        if summary {
            return Err(ToolError::refused(format!(
                "{}: uid {} is a summary task; its progress rolls up from the tasks under it.",
                item.path("percent_complete"),
                project.tasks[row].id
            )));
        }
        project.tasks[row].percent_complete = done as u8;
    }
    if let Some(active) = item.flag("active")? {
        project.tasks[row].active = active;
    }
    if let Some(priority) = item.whole("priority", 0, aop_core::MAX_PRIORITY as i64)? {
        project.tasks[row].priority = priority as u16;
    }
    if let Some(cost) = item.number("fixed_cost")? {
        if !cost.is_finite() || cost < 0.0 {
            return Err(ToolError::invalid(format!("{} must be zero or more.", item.path("fixed_cost"))));
        }
        project.tasks[row].fixed_cost = cost;
    }
    if let Some(at) = read_accrual(item, "fixed_cost_accrual")? {
        project.tasks[row].fixed_cost_accrual = at;
    }
    if let Some(calendar) = read_calendar(project, item, "calendar")? {
        project.tasks[row].calendar = calendar;
    }
    Ok(())
}

/// Refuse an outline that jumps more than one level, or starts indented.
fn check_outline(project: &Project) -> Checked<()> {
    let mut above: Option<u16> = None;
    for (row, task) in project.tasks.iter().enumerate() {
        let allowed = above.map_or(0, |level| level + 1);
        if task.outline_level > allowed {
            return Err(ToolError::refused(format!(
                "This would leave row {} (uid {}, {:?}) at outline level {}, deeper than one level below the row above it.",
                row + 1,
                task.id,
                task.name,
                task.outline_level + 1
            )));
        }
        above = Some(task.outline_level);
    }
    Ok(())
}

/// Where a run of new or moved rows goes: in front of a task, or at the end.
struct Anchor {
    before: Option<TaskId>,
    level: u16,
}

impl Anchor {
    fn read(project: &Project, before: Option<u32>, after: Option<u32>, at: &str) -> Checked<Anchor> {
        match (before, after) {
            (Some(_), Some(_)) => Err(ToolError::invalid(format!("{at}: give before or after, not both."))),
            (Some(uid), None) => {
                let row = row_of(project, uid, &format!("{at}.before"))?;
                Ok(Anchor { before: Some(uid), level: project.tasks[row].outline_level })
            }
            (None, Some(uid)) => {
                let row = row_of(project, uid, &format!("{at}.after"))?;
                let end = project.descendants(row).end;
                Ok(Anchor { before: project.tasks.get(end).map(|t| t.id), level: project.tasks[row].outline_level })
            }
            (None, None) => Ok(Anchor { before: None, level: 0 }),
        }
    }

    fn row(&self, project: &Project) -> usize {
        self.before.and_then(|uid| project.index_of(uid)).unwrap_or(project.tasks.len())
    }
}

fn create_tasks(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["tasks", "position"])?;
    let items = args.need_list("tasks")?;
    let summary = match items.len() {
        1 => format!("Added task {:?}", items[0].get("name").and_then(Value::as_str).unwrap_or("")),
        n => format!("Added {n} tasks"),
    };
    let mode = state.new_tasks_mode;
    step(state, &summary, |s| {
        let project = &mut s.project;
        let (before, after) = match args.get("position") {
            Some(value) => {
                let position = Obj::of(value, "position")?;
                position.allow(&["before", "after"])?;
                (position.uid("before")?, position.uid("after")?)
            }
            None => (None, None),
        };
        let anchor = Anchor::read(project, before, after, "position")?;
        let mut created: Vec<TaskId> = Vec::new();
        let mut allowed: Vec<&str> = TASK_FIELDS.to_vec();
        allowed.extend(["parent", "parent_index", "outline_level", "predecessors", "resources"]);

        for (index, value) in items.iter().enumerate() {
            let at = format!("tasks[{index}]");
            let item = Obj::of(value, at.clone())?;
            item.allow(&allowed)?;
            let name = item.need_text("name")?;
            let parent = match (item.uid("parent")?, item.whole("parent_index", 0, i64::MAX)?) {
                (Some(_), Some(_)) => return Err(ToolError::invalid(format!("{at}: give parent or parent_index, not both."))),
                (Some(uid), None) => Some(uid),
                (None, Some(earlier)) => match created.get(earlier as usize) {
                    Some(uid) if (earlier as usize) < index => Some(*uid),
                    _ => {
                        return Err(ToolError::invalid(format!(
                            "{}: {earlier} is not an earlier item of this batch.",
                            item.path("parent_index")
                        )));
                    }
                },
                (None, None) => None,
            };
            let level = item.whole("outline_level", 1, u16::MAX as i64)?;
            if parent.is_some() && level.is_some() {
                return Err(ToolError::invalid(format!("{at}: give parent or outline_level, not both.")));
            }
            let (row, level) = match parent {
                Some(parent) => {
                    let parent_row = row_of(project, parent, &item.path("parent"))?;
                    (project.descendants(parent_row).end, project.tasks[parent_row].outline_level + 1)
                }
                None => (anchor.row(project), level.map_or(anchor.level, |level| (level - 1) as u16)),
            };
            let id = project.allocate_task_id();
            let mut task = Task::new(id, name.trim(), aop_core::MINUTES_PER_DAY);
            task.outline_level = level;
            task.mode = mode;
            // A new task with no duration given is a one day guess, as an
            // inserted row is, and says so with the question mark.
            task.estimated = true;
            project.tasks.insert(row, task);
            apply_fields(project, row, &item)?;
            created.push(id);
        }
        check_outline(project)?;

        // Links and bookings second, so an item can name any item of the
        // batch by index, later ones included.
        for (index, value) in items.iter().enumerate() {
            let item = Obj::of(value, format!("tasks[{index}]"))?;
            let successor = created[index];
            for (n, link) in item.list("predecessors")?.into_iter().flatten().enumerate() {
                let link = Obj::of(link, format!("{}[{n}]", item.path("predecessors")))?;
                link.allow(&["uid", "index", "type", "lag"])?;
                let predecessor = match (link.uid("uid")?, link.whole("index", 0, i64::MAX)?) {
                    (Some(uid), None) => {
                        row_of(project, uid, &link.path("uid"))?;
                        uid
                    }
                    (None, Some(other)) => *created.get(other as usize).ok_or_else(|| {
                        ToolError::invalid(format!("{}: there is no item {other} in this batch.", link.path("index")))
                    })?,
                    _ => return Err(ToolError::invalid(format!("{}: give uid or index, one of them.", link.path("uid")))),
                };
                if predecessor == successor {
                    return Err(ToolError::invalid(format!("{}: a task cannot wait on itself.", link.path("uid"))));
                }
                let kind = link.link_type("type")?;
                let (lag_minutes, lag_format) = link.lag("lag", project)?;
                project.unlink(predecessor, successor);
                project.add_link(Link { predecessor, successor, kind, lag_minutes, lag_format });
            }
            for (n, booking) in item.list("resources")?.into_iter().flatten().enumerate() {
                let booking = Obj::of(booking, format!("{}[{n}]", item.path("resources")))?;
                booking.allow(&["resource", "units"])?;
                let resource = booking.resource("resource", project)?;
                let units = units_in(project, resource, booking.number("units")?);
                if let Some(row) = project.index_of(successor) {
                    let task = &mut project.tasks[row];
                    match task.assignments.iter_mut().find(|a| a.resource == resource) {
                        Some(existing) => existing.units = units,
                        None => task.assignments.push(Assignment::new(resource, units)),
                    }
                }
            }
        }
        Ok(created)
    })
    .map(|created| {
        let project = &state.project;
        json!({"created": created.iter().map(|uid| brief(project, *uid)).collect::<Vec<_>>()})
    })
}

fn update_tasks(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["tasks"])?;
    let items = args.need_list("tasks")?;
    let summary = match items.len() {
        1 => "Changed a task".to_string(),
        n => format!("Changed {n} tasks"),
    };
    let mut allowed: Vec<&str> = TASK_FIELDS.to_vec();
    allowed.push("uid");
    let changed = step(state, &summary, |s| {
        let mut changed = Vec::new();
        for (index, value) in items.iter().enumerate() {
            let item = Obj::of(value, format!("tasks[{index}]"))?;
            item.allow(&allowed)?;
            let uid = item.need_uid("uid")?;
            let row = row_of(&s.project, uid, &item.path("uid"))?;
            apply_fields(&mut s.project, row, &item)?;
            changed.push(uid);
        }
        Ok(changed)
    })?;
    let fields = ["name", "duration", "start", "finish", "constraint", "percent_complete", "mode"];
    let project = &state.project;
    Ok(json!({"updated": changed.iter().filter_map(|uid| project.index_of(*uid)).map(|row| task_json(project, row, &fields)).collect::<Vec<_>>()}))
}

fn delete_tasks(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["uids"])?;
    let uids = args.need_uids("uids")?;
    for (index, uid) in uids.iter().enumerate() {
        row_of(&state.project, *uid, &format!("uids[{index}]"))?;
    }
    let summary = match uids.len() {
        1 => format!("Deleted task {:?}", state.project.task(uids[0]).map(|t| t.name.clone()).unwrap_or_default()),
        n => format!("Deleted {n} tasks"),
    };
    let deleted = step(state, &summary, |s| {
        let mut deleted = Vec::new();
        for uid in &uids {
            // Already gone with a summary deleted before it.
            let Some(row) = s.project.index_of(*uid) else {
                continue;
            };
            deleted.extend(s.project.tasks[s.project.descendants(row)].iter().map(|t| t.id));
            deleted.push(*uid);
            s.project.delete_task(row);
        }
        deleted.sort_unstable();
        deleted.dedup();
        Ok(deleted)
    })?;
    Ok(json!({"deleted": deleted}))
}

fn shift_tasks(state: &mut AppState, args: &Obj, deeper: bool) -> Checked<Value> {
    args.allow(&["uids"])?;
    let uids = args.need_uids("uids")?;
    let summary = if deeper { "Indented tasks" } else { "Outdented tasks" };
    step(state, summary, |s| {
        let project = &mut s.project;
        let mut rows = Vec::new();
        for (index, uid) in uids.iter().enumerate() {
            rows.push((row_of(project, *uid, &format!("uids[{index}]"))?, *uid));
        }
        // Top to bottom, as the ribbon does it, so a parent and its child
        // asked for together each move one level.
        rows.sort_unstable();
        for (_, uid) in rows {
            let Some(row) = project.index_of(uid) else { continue };
            let moved = if deeper { project.indent(row) } else { project.outdent(row) };
            if !moved {
                return Err(ToolError::refused(if deeper {
                    format!("uid {uid} cannot be indented: it is the first row, or already one level below the row above it.")
                } else {
                    format!("uid {uid} cannot be outdented: it is already at the top level.")
                }));
            }
        }
        check_outline(project)
    })?;
    let project = &state.project;
    Ok(json!({"tasks": uids.iter().filter_map(|uid| project.index_of(*uid)).map(|row| task_json(project, row, &["row", "name", "outline_level", "summary"])).collect::<Vec<_>>()}))
}

fn move_tasks(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["uids", "before", "after"])?;
    let uids = args.need_uids("uids")?;
    let (before, after) = (args.uid("before")?, args.uid("after")?);
    step(state, "Moved tasks", |s| {
        let project = &mut s.project;
        let anchor = Anchor::read(project, before, after, "the arguments")?;
        for (index, uid) in uids.iter().enumerate() {
            let row = row_of(project, *uid, &format!("uids[{index}]"))?;
            let block = row..project.descendants(row).end;
            let target = before.or(after);
            if target.is_some_and(|target| project.tasks[block.clone()].iter().any(|t| t.id == target)) {
                return Err(ToolError::invalid(format!("uids[{index}]: a task cannot be moved next to itself or into its own children.")));
            }
            if anchor.before.is_some_and(|stop| project.tasks[block.clone()].iter().any(|t| t.id == stop)) {
                return Err(ToolError::invalid(format!("uids[{index}]: uid {uid} is already where it would go.")));
            }
        }
        for uid in &uids {
            let Some(row) = project.index_of(*uid) else { continue };
            let end = project.descendants(row).end;
            let mut block: Vec<Task> = project.tasks.drain(row..end).collect();
            let shift = anchor.level as i32 - block[0].outline_level as i32;
            for task in &mut block {
                task.outline_level = (task.outline_level as i32 + shift).max(0) as u16;
            }
            let at = anchor.row(project);
            for (offset, task) in block.into_iter().enumerate() {
                project.tasks.insert(at + offset, task);
            }
        }
        check_outline(project)
    })?;
    let project = &state.project;
    Ok(json!({"tasks": uids.iter().filter_map(|uid| project.index_of(*uid)).map(|row| task_json(project, row, &["row", "name", "outline_level"])).collect::<Vec<_>>()}))
}

fn link_tasks(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["links"])?;
    let links = args.need_list("links")?;
    let summary = match links.len() {
        1 => "Linked two tasks".to_string(),
        n => format!("Added {n} links"),
    };
    let made = step(state, &summary, |s| {
        let project = &mut s.project;
        let mut made = Vec::new();
        for (index, value) in links.iter().enumerate() {
            let link = Obj::of(value, format!("links[{index}]"))?;
            link.allow(&["predecessor", "successor", "type", "lag"])?;
            let predecessor = link.need_uid("predecessor")?;
            let successor = link.need_uid("successor")?;
            row_of(project, predecessor, &link.path("predecessor"))?;
            row_of(project, successor, &link.path("successor"))?;
            if predecessor == successor {
                return Err(ToolError::invalid(format!("{}: a task cannot be linked to itself.", link.path("successor"))));
            }
            let kind = link.link_type("type")?;
            let (lag_minutes, lag_format) = link.lag("lag", project)?;
            project.unlink(predecessor, successor);
            project.add_link(Link { predecessor, successor, kind, lag_minutes, lag_format });
            made.push((predecessor, successor));
        }
        Ok(made)
    })?;
    let project = &state.project;
    Ok(json!({"linked": made.iter().map(|(p, s)| json!({"predecessor": brief(project, *p), "successor": brief(project, *s)})).collect::<Vec<_>>()}))
}

fn unlink_tasks(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["links"])?;
    let links = args.need_list("links")?;
    step(state, "Removed links", |s| {
        let project = &mut s.project;
        for (index, value) in links.iter().enumerate() {
            let link = Obj::of(value, format!("links[{index}]"))?;
            link.allow(&["predecessor", "successor"])?;
            let predecessor = link.need_uid("predecessor")?;
            let successor = link.need_uid("successor")?;
            if !project.link_exists(predecessor, successor) {
                return Err(ToolError::not_found(format!("links[{index}]: uid {successor} does not wait on uid {predecessor}.")));
            }
            project.unlink(predecessor, successor);
        }
        Ok(())
    })?;
    Ok(json!({"removed": links.len()}))
}

// ---- resources ----------------------------------------------------------

const RESOURCE_FIELDS: &[&str] = &[
    "name", "initials", "type", "max_units", "standard_rate", "overtime_rate", "cost_per_use", "group", "email",
    "material_label", "calendar", "accrue_at",
];

fn apply_resource(project: &mut Project, index: usize, item: &Obj) -> Checked<()> {
    if let Some(name) = item.text("name")? {
        let name = name.trim();
        if name.is_empty() {
            return Err(ToolError::invalid(format!("{} must not be empty.", item.path("name"))));
        }
        let id = project.resources[index].id;
        if project.resources.iter().any(|r| r.id != id && r.name.eq_ignore_ascii_case(name)) {
            return Err(ToolError::refused(format!("{}: there is already a resource called {name:?}.", item.path("name"))));
        }
        project.resources[index].name = name.to_string();
    }
    let resource = &mut project.resources[index];
    if let Some(initials) = item.text("initials")? {
        resource.initials = initials.trim().to_string();
    }
    if let Some(kind) = item.text("type")? {
        resource.kind = match kind {
            "work" => ResourceKind::Work,
            "material" => ResourceKind::Material,
            "cost" => ResourceKind::Cost,
            _ => return Err(ToolError::invalid(format!("{} must be work, material or cost.", item.path("type")))),
        };
    }
    if let Some(units) = item.number("max_units")? {
        resource.max_units = units / 100.0;
    }
    if let Some(rate) = item.number("standard_rate")? {
        resource.standard_rate = rate;
    }
    if let Some(rate) = item.number("overtime_rate")? {
        resource.overtime_rate = rate;
    }
    if let Some(cost) = item.number("cost_per_use")? {
        resource.cost_per_use = cost;
    }
    if let Some(group) = item.text("group")? {
        resource.group = group.trim().to_string();
    }
    if let Some(email) = item.text("email")? {
        resource.email = email.trim().to_string();
    }
    if let Some(label) = item.text("material_label")? {
        resource.material_label = label.trim().to_string();
    }
    if let Some(at) = read_accrual(item, "accrue_at")? {
        resource.accrue_at = at;
    }
    if let Some(calendar) = read_calendar(project, item, "calendar")? {
        project.resources[index].base_calendar = calendar;
    }
    Ok(())
}

/// Initials from a name, as the resource sheet makes them: the first letter
/// of each word.
fn initials_of(name: &str) -> String {
    name.split_whitespace().filter_map(|word| word.chars().next()).flat_map(char::to_uppercase).collect()
}

fn create_resources(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["resources"])?;
    let items = args.need_list("resources")?;
    let summary = match items.len() {
        1 => format!("Added resource {:?}", items[0].get("name").and_then(Value::as_str).unwrap_or("")),
        n => format!("Added {n} resources"),
    };
    let created = step(state, &summary, |s| {
        let project = &mut s.project;
        let mut created = Vec::new();
        for (index, value) in items.iter().enumerate() {
            let item = Obj::of(value, format!("resources[{index}]"))?;
            item.allow(RESOURCE_FIELDS)?;
            let name = item.need_text("name")?.trim();
            if name.is_empty() {
                return Err(ToolError::invalid(format!("{} must not be empty.", item.path("name"))));
            }
            if project.resources.iter().any(|r| r.name.eq_ignore_ascii_case(name)) {
                return Err(ToolError::refused(format!("{}: there is already a resource called {name:?}.", item.path("name"))));
            }
            let id = project.add_resource(name);
            let at = project.resources.len() - 1;
            project.resources[at].initials = initials_of(name);
            apply_resource(project, at, &item)?;
            // A cost resource's amount is its units times its rate, so a rate
            // of 1 makes the units the amount, which is what a fee or a price
            // booked on a task expects.
            if project.resources[at].kind == ResourceKind::Cost && !item.has("standard_rate") {
                project.resources[at].standard_rate = 1.0;
            }
            created.push(json!({"uid": id, "name": project.resources[at].name}));
        }
        Ok(created)
    })?;
    Ok(json!({"created": created}))
}

fn resource_index(project: &Project, uid: u32, at: &str) -> Checked<usize> {
    project
        .resources
        .iter()
        .position(|r| r.id == uid)
        .ok_or_else(|| ToolError::not_found(format!("{at}: there is no resource with uid {uid}. list_resources shows them.")))
}

fn update_resources(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["resources"])?;
    let items = args.need_list("resources")?;
    let mut allowed = RESOURCE_FIELDS.to_vec();
    allowed.push("uid");
    let changed = step(state, "Changed resources", |s| {
        let mut changed = Vec::new();
        for (index, value) in items.iter().enumerate() {
            let item = Obj::of(value, format!("resources[{index}]"))?;
            item.allow(&allowed)?;
            let uid = item.need_uid("uid")?;
            let at = resource_index(&s.project, uid, &item.path("uid"))?;
            apply_resource(&mut s.project, at, &item)?;
            changed.push(uid);
        }
        Ok(changed)
    })?;
    Ok(json!({"updated": changed}))
}

fn delete_resources(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["uids"])?;
    let uids = args.need_uids("uids")?;
    step(state, "Deleted resources", |s| {
        for (index, uid) in uids.iter().enumerate() {
            resource_index(&s.project, *uid, &format!("uids[{index}]"))?;
            s.project.delete_resource(*uid);
        }
        Ok(())
    })?;
    Ok(json!({"deleted": uids}))
}

#[derive(Clone, Copy, PartialEq)]
enum Booking {
    Assign,
    Update,
    Remove,
}

fn assign(state: &mut AppState, args: &Obj, booking: Booking) -> Checked<Value> {
    args.allow(&["assignments"])?;
    let items = args.need_list("assignments")?;
    let summary = match booking {
        Booking::Assign => "Assigned resources",
        Booking::Update => "Changed assignments",
        Booking::Remove => "Took resources off tasks",
    };
    let done = step(state, summary, |s| {
        let project = &mut s.project;
        let mut done = Vec::new();
        for (index, value) in items.iter().enumerate() {
            let item = Obj::of(value, format!("assignments[{index}]"))?;
            item.allow(if booking == Booking::Remove { &["task", "resource"] } else { &["task", "resource", "units", "work", "cost"] })?;
            let task_uid = item.need_uid("task")?;
            let row = row_of(project, task_uid, &item.path("task"))?;
            let resource = item.resource("resource", project)?;
            let mut units = item.number("units")?;
            if let Some(cost) = item.number("cost")? {
                let Some(sheet) = project.resource(resource) else {
                    return Err(ToolError::not_found(format!("{}: no such resource.", item.path("resource"))));
                };
                if sheet.kind != ResourceKind::Cost {
                    return Err(ToolError::invalid(format!(
                        "{}: cost is for cost resources; {:?} is a {} resource.",
                        item.path("cost"),
                        sheet.name,
                        kind_code(sheet.kind)
                    )));
                }
                if units.is_some() {
                    return Err(ToolError::invalid(format!("{}: give units or cost, not both.", item.path("cost"))));
                }
                if sheet.standard_rate.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                    return Err(ToolError::refused(format!(
                        "{}: {:?} has a standard rate of 0, so no number of units costs anything. Give it a standard_rate (1 makes units the amount).",
                        item.path("cost"),
                        sheet.name
                    )));
                }
                units = Some(cost / sheet.standard_rate);
            }
            let units = units.map(|given| units_in(project, resource, Some(given)));
            let work = item.duration("work", project, aop_core::DurationUnit::Hours)?;
            if project.is_summary(row) && booking == Booking::Assign {
                return Err(ToolError::refused(format!(
                    "{}: uid {task_uid} is a summary task. Book people on the tasks under it.",
                    item.path("task")
                )));
            }
            let default_units = units_in(project, resource, None);
            let task = &mut project.tasks[row];
            let existing = task.assignments.iter().position(|a| a.resource == resource);
            match (booking, existing) {
                (Booking::Remove, Some(at)) => {
                    task.assignments.remove(at);
                }
                (Booking::Assign, None) => {
                    let mut assignment = Assignment::new(resource, units.unwrap_or(default_units));
                    assignment.work_minutes = work.map(|(minutes, _)| minutes);
                    task.assignments.push(assignment);
                }
                (Booking::Assign | Booking::Update, Some(at)) => {
                    let assignment = &mut task.assignments[at];
                    if let Some(units) = units {
                        assignment.units = units;
                    }
                    if let Some((minutes, _)) = work {
                        assignment.work_minutes = Some(minutes);
                    }
                }
                (Booking::Update | Booking::Remove, None) => {
                    return Err(ToolError::not_found(format!(
                        "{}: that resource is not booked on uid {task_uid}.",
                        item.path("resource")
                    )));
                }
            }
            done.push(json!({"task": task_uid, "resource": resource}));
        }
        Ok(done)
    })?;
    Ok(json!({"assignments": done}))
}

// ---- calendars and the project ------------------------------------------

/// The calendar a call names, or the project's own.
fn calendar_name(project: &Project, args: &Obj) -> Checked<String> {
    match args.text("calendar")? {
        None => Ok(project.calendar.name.clone()),
        Some(name) => project
            .calendar_named(name)
            .map(|calendar| calendar.name.clone())
            .ok_or_else(|| ToolError::not_found(format!("calendar: there is no calendar called {name:?}. list_calendars shows them."))),
    }
}

fn read_shifts(value: Option<&Vec<Value>>, at: &str) -> Checked<Option<DayShifts>> {
    let Some(items) = value else {
        return Ok(None);
    };
    let mut shifts: Vec<Shift> = Vec::new();
    for (index, value) in items.iter().enumerate() {
        let shift = Obj::of(value, format!("{at}[{index}]"))?;
        shift.allow(&["start", "end"])?;
        let read = |key: &str| -> Checked<NaiveTime> {
            let text = shift.need_text(key)?;
            read_time(text).ok_or_else(|| ToolError::invalid(format!("{} must be a time as HH:MM, not {text:?}.", shift.path(key))))
        };
        let (start, end) = (read("start")?, read("end")?);
        if end <= start {
            return Err(ToolError::invalid(format!("{}: a shift must end after it starts.", shift.path("end"))));
        }
        if shifts.last().is_some_and(|last| start < last.end) {
            return Err(ToolError::invalid(format!("{}: shifts must be in order and must not overlap.", shift.path("start"))));
        }
        shifts.push(Shift { start, end });
    }
    Ok(Some(DayShifts { shifts }))
}

fn create_calendar(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["name", "copy_from", "standard"])?;
    let name = args.need_text("name")?.trim().to_string();
    if name.is_empty() {
        return Err(ToolError::invalid(format!("{} must not be empty.", args.path("name"))));
    }
    let standard = args.flag("standard")?.unwrap_or(false);
    if standard && args.has("copy_from") {
        return Err(ToolError::invalid(format!("{}: give copy_from or standard, not both.", args.path("standard"))));
    }
    let source = match args.text("copy_from")? {
        Some(from) => Some(
            state
                .project
                .calendar_named(from)
                .cloned()
                .ok_or_else(|| ToolError::not_found(format!("copy_from: there is no calendar called {from:?}. list_calendars shows them.")))?,
        ),
        None => None,
    };
    let made = step(state, &format!("Added calendar {name:?}"), |s| {
        let mut calendar = match (standard, source) {
            (true, _) => WorkCalendar::standard(),
            (false, Some(copy)) => copy,
            (false, None) => s.project.calendar.clone(),
        };
        calendar.name = name.clone();
        Ok(s.project.add_base_calendar(calendar))
    })?;
    let mut out = list_calendars(&state.project);
    out["created"] = json!(made);
    Ok(out)
}

fn delete_calendar(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["name"])?;
    let name = args.need_text("name")?.to_string();
    if name == state.project.calendar.name {
        return Err(ToolError::refused(format!("{name:?} is the project calendar and cannot be deleted.")));
    }
    step(state, &format!("Deleted calendar {name:?}"), |s| {
        if s.project.remove_base_calendar(&name) {
            Ok(())
        } else {
            Err(ToolError::not_found(format!("There is no calendar called {name:?}. list_calendars shows them.")))
        }
    })?;
    Ok(list_calendars(&state.project))
}

fn set_working_time(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["calendar", "days"])?;
    let days = args.need_list("days")?;
    let name = calendar_name(&state.project, args)?;
    step(state, &format!("Changed working time on {name}"), |s| {
        let mut week = s.project.calendar_named(&name).map(|c| c.week.clone()).unwrap_or_default();
        for (index, value) in days.iter().enumerate() {
            let day = Obj::of(value, format!("days[{index}]"))?;
            day.allow(&["day", "working", "shifts"])?;
            let which = day.need_text("day")?.to_ascii_lowercase();
            let slot = DAYS
                .iter()
                .position(|known| *known == which)
                .ok_or_else(|| ToolError::invalid(format!("{} must be a day of the week, such as monday.", day.path("day"))))?;
            let working = day.flag("working")?.ok_or_else(|| ToolError::invalid(format!("{} is required.", day.path("working"))))?;
            let shifts = read_shifts(day.list("shifts")?, &day.path("shifts"))?;
            let hours = match (working, shifts) {
                (false, Some(_)) => return Err(ToolError::invalid(format!("{}: a day off has no shifts.", day.path("shifts")))),
                (false, None) => DayShifts::nonworking(),
                (true, Some(shifts)) if !shifts.is_working() => {
                    return Err(ToolError::invalid(format!("{}: a working day needs at least one shift.", day.path("shifts"))));
                }
                (true, Some(shifts)) => shifts,
                (true, None) => DayShifts::standard(),
            };
            if let Some(entry) = week.get_mut(slot) {
                *entry = hours;
            }
        }
        if week.iter().all(|day| !day.is_working()) {
            return Err(ToolError::refused("A calendar needs at least one working day in the week."));
        }
        if let Some(calendar) = s.project.calendar_named_mut(&name) {
            calendar.week = week;
        }
        Ok(())
    })?;
    Ok(list_calendars(&state.project))
}

fn set_calendar_exceptions(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["calendar", "add", "remove"])?;
    let name = calendar_name(&state.project, args)?;
    let adding = args.list("add")?.cloned().unwrap_or_default();
    let removing = args.list("remove")?.cloned().unwrap_or_default();
    if adding.is_empty() && removing.is_empty() {
        return Err(ToolError::invalid("Give add, remove, or both."));
    }
    step(state, &format!("Changed exceptions on {name}"), |s| {
        let Some(calendar) = s.project.calendar_named_mut(&name) else {
            return Err(ToolError::not_found(format!("There is no calendar called {name:?}.")));
        };
        for (index, value) in removing.iter().enumerate() {
            let gone = value.as_str().ok_or_else(|| ToolError::invalid(format!("remove[{index}] must be an exception's name.")))?;
            let before = calendar.exceptions.len();
            calendar.exceptions.retain(|ex| ex.name != gone);
            if calendar.exceptions.len() == before {
                return Err(ToolError::not_found(format!("remove[{index}]: {name} has no exception called {gone:?}.")));
            }
        }
        for (index, value) in adding.iter().enumerate() {
            let item = Obj::of(value, format!("add[{index}]"))?;
            item.allow(&["name", "start", "finish", "working", "shifts"])?;
            let label = item.need_text("name")?.trim().to_string();
            if calendar.exceptions.iter().any(|ex| ex.name == label) {
                return Err(ToolError::refused(format!("{}: {name} already has an exception called {label:?}.", item.path("name"))));
            }
            let (from, _) = item.need_date("start")?;
            let (to, _) = item.need_date("finish")?;
            if to < from {
                return Err(ToolError::invalid(format!("{}: the last day is before the first.", item.path("finish"))));
            }
            let working = item.flag("working")?.unwrap_or(false);
            let shifts = read_shifts(item.list("shifts")?, &item.path("shifts"))?;
            let shifts = match (working, shifts) {
                (false, Some(_)) => return Err(ToolError::invalid(format!("{}: a day off has no shifts.", item.path("shifts")))),
                (false, None) => DayShifts::nonworking(),
                (true, Some(shifts)) => shifts,
                (true, None) => DayShifts::standard(),
            };
            calendar.exceptions.push(CalendarException { name: label, from, to, shifts, recurrence: None });
        }
        Ok(())
    })?;
    Ok(list_calendars(&state.project))
}

fn set_project_info(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["name", "start", "finish", "schedule_from", "status_date", "author", "company", "manager", "subject"])?;
    step(state, "Changed the project information", |s| {
        let project = &mut s.project;
        if let Some(name) = args.text("name")? {
            if name.trim().is_empty() {
                return Err(ToolError::invalid("name must not be empty."));
            }
            project.name = name.trim().to_string();
        }
        if let Some(date) = args.date("start")? {
            project.start_date = morning(project, date);
        }
        if let Some(date) = args.date("finish")? {
            project.finish_date = evening(date);
        }
        if let Some(from) = args.text("schedule_from")? {
            project.schedule_from = match from {
                "start" => ScheduleFrom::ProjectStartDate,
                "finish" => ScheduleFrom::ProjectFinishDate,
                _ => return Err(ToolError::invalid("schedule_from must be start or finish.")),
            };
        }
        if args.is_null("status_date") {
            project.status_date = None;
        } else if let Some(date) = args.date("status_date")? {
            project.status_date = Some(evening(date));
        }
        for (key, field) in [
            ("author", &mut project.author),
            ("company", &mut project.company),
            ("manager", &mut project.manager),
            ("subject", &mut project.subject),
        ] {
            if let Some(text) = args.text(key)? {
                *field = text.trim().to_string();
            }
        }
        Ok(())
    })?;
    Ok(project_summary(state))
}

fn baseline(state: &mut AppState, args: &Obj, set: bool) -> Checked<Value> {
    args.allow(&[])?;
    if !set && !state.project.has_baseline() {
        return Err(ToolError::refused("There is no baseline to clear."));
    }
    let summary = if set { "Saved the baseline" } else { "Cleared the baseline" };
    // The ribbon's own commands, so the chart shows the baseline bars the
    // same way it does when the planner sets one.
    step(state, summary, |s| {
        if set {
            s.set_baseline();
        } else {
            s.clear_baseline();
        }
        Ok(())
    })?;
    Ok(json!({"baseline_set": state.project.has_baseline()}))
}

// ---- what the planner sees ----------------------------------------------

fn select_tasks(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["uids"])?;
    let uids = args.need_uids("uids")?;
    let mut rows = Vec::new();
    for (index, uid) in uids.iter().enumerate() {
        rows.push(row_of(&state.project, *uid, &format!("uids[{index}]"))?);
    }
    show(state, &rows);
    Ok(selection(state))
}

fn scroll_to(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["uid"])?;
    let uid = args.need_uid("uid")?;
    let row = row_of(&state.project, uid, "uid")?;
    show(state, &[row]);
    Ok(selection(state))
}

/// Select rows, the first one where the cursor sits, which is the row the
/// grid and the chart keep in view.
///
/// Not recorded. A selection is held in the log only as the context of the
/// edit that follows it, and the planner's next edit is theirs: it must not
/// carry rows the assistant pointed at.
fn show(state: &mut AppState, rows: &[usize]) {
    state.unrecorded(|s| {
        if let Some((&first, rest)) = rows.split_first() {
            // A summary the planner had closed would hide the row being shown.
            for parent in ancestors(&s.project, first) {
                s.project.tasks[parent].collapsed = false;
            }
            s.select(first);
            for &row in rest {
                s.toggle_selection(row);
            }
            s.status = format!("The AI assistant is pointing at row {}", first + 1);
        }
    });
}

fn ancestors(project: &Project, row: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = row;
    while let Some(parent) = project.parent_index(at) {
        out.push(parent);
        at = parent;
    }
    out
}

fn undo_redo(state: &mut AppState, args: &Obj, back: bool) -> Checked<Value> {
    args.allow(&[])?;
    if back && !state.can_undo() {
        return Err(ToolError::refused("There is nothing to undo."));
    }
    if !back && !state.can_redo() {
        return Err(ToolError::refused("There is nothing to redo."));
    }
    state.as_author(AUTHOR, |s| if back { s.undo() } else { s.redo() });
    let said = state.project.history.recent(1).next().map(|change| change.summary.clone());
    Ok(json!({"done": said, "can_undo": state.can_undo(), "can_redo": state.can_redo()}))
}

// ---- files --------------------------------------------------------------

/// The message a file command left in a dialog when it failed, if it did.
fn failure(state: &AppState, titles: &[&str]) -> Option<String> {
    match &state.dialog {
        Some(Dialog::Message { title, body }) if titles.contains(&title.as_str()) => Some(body.clone()),
        _ => None,
    }
}

fn save(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&[])?;
    let Some(path) = state.file_path.clone() else {
        return Err(ToolError::refused("This plan has never been saved, so it has no file yet. Use save_as with a path."));
    };
    state.save_to(path);
    if let Some(why) = failure(state, &["Could not save file"]) {
        return Err(ToolError::new("failed", why));
    }
    Ok(json!({"saved": state.file_path.as_ref().map(|p| p.display().to_string())}))
}

fn save_as(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["path", "overwrite"])?;
    let path = aop_core::persist::with_extension(&args.need_path("path")?);
    if path.exists() && !args.flag("overwrite")?.unwrap_or(false) {
        return Err(ToolError::refused(format!("{} already exists. Pass overwrite: true to replace it.", path.display())));
    }
    state.save_to(path);
    if let Some(why) = failure(state, &["Could not save file"]) {
        return Err(ToolError::new("failed", why));
    }
    Ok(json!({"saved": state.file_path.as_ref().map(|p| p.display().to_string())}))
}

fn export(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["path", "format", "overwrite"])?;
    let format = args.need_text("format")?;
    let extension = match format {
        "pdf" | "xlsx" | "xml" | "mpp" => format,
        _ => return Err(ToolError::invalid("format must be pdf, xlsx, xml or mpp.")),
    };
    let mut path = args.need_path("path")?;
    if path.extension().is_none() {
        path.set_extension(extension);
    }
    if path.exists() && !args.flag("overwrite")?.unwrap_or(false) {
        return Err(ToolError::refused(format!("{} already exists. Pass overwrite: true to replace it.", path.display())));
    }
    let project = &state.project;
    let written: Result<(), String> = match format {
        "pdf" => alterion_fs::write(&path, aop_core::pdf::render(project, &aop_core::pdf::PrintOptions::default())).map_err(|e| e.to_string()),
        "xlsx" => aop_core::excel::save(&path, project).map_err(|e| e.to_string()),
        "xml" => aop_core::mspdi_write::save(&path, project).map_err(|e| e.to_string()),
        _ => aop_core::mpp_write::save(project, &path).map_err(|e| e.to_string()),
    };
    written.map_err(|why| ToolError::new("failed", format!("Could not write {}: {why}", path.display())))?;
    state.status = format!("Exported {}", path.display());
    Ok(json!({"written": path.display().to_string(), "format": format}))
}

/// Refuse to throw away unsaved work unless the assistant says the planner
/// agreed. The window's own commands ask the planner; the assistant cannot
/// answer that question for them, so it has to have asked them first.
fn guard_unsaved(state: &AppState, args: &Obj) -> Checked<()> {
    if state.dirty && !args.flag("discard_unsaved")?.unwrap_or(false) {
        return Err(ToolError::refused(
            "The open plan has unsaved changes. Save it first (save or save_as), or ask the user whether to discard them and pass discard_unsaved: true.",
        ));
    }
    Ok(())
}

fn open_file(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["path", "discard_unsaved"])?;
    let path = args.need_path("path")?;
    if !path.is_file() {
        return Err(ToolError::not_found(format!("There is no file at {}.", path.display())));
    }
    guard_unsaved(state, args)?;
    state.open_any(path);
    if let Some(why) = failure(state, &["Could not open file", "Could not import"]) {
        return Err(ToolError::new("failed", why));
    }
    Ok(project_summary(state))
}

fn new_project(state: &mut AppState, args: &Obj) -> Checked<Value> {
    args.allow(&["template", "discard_unsaved"])?;
    let template = args.text("template")?.unwrap_or("blank");
    if template != "blank" && aop_core::templates::by_id(template).is_none() {
        return Err(ToolError::not_found(format!("There is no template {template:?}. list_templates shows them.")));
    }
    guard_unsaved(state, args)?;
    state.new_from_template(template);
    Ok(project_summary(state))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> AppState {
        let mut state = AppState::new();
        state.new_from_template("blank");
        state
    }

    fn call(state: &mut AppState, tool: &str, args: Value) -> Checked<Value> {
        run(state, tool, &args)
    }

    fn uid_of(value: &Value, at: usize) -> u64 {
        value["created"][at]["uid"].as_u64().expect("a uid")
    }

    #[test]
    fn every_catalogue_tool_is_carried_out_here_and_nothing_else_is() {
        let mut state = fresh();
        for spec in alterion_shell::mcp::catalogue::project::tools() {
            // Answered by the endpoint or the bridge, never by the plan.
            if spec.local || spec.name == "wait_for_changes" {
                continue;
            }
            let outcome = call(&mut state, spec.name, json!({"no_such_argument": 1}));
            let error = outcome.expect_err("an unknown argument is refused");
            assert_ne!(error.code, "unknown_tool", "{} is listed but not implemented", spec.name);
            assert!(error.message.contains("no_such_argument"), "{}: {}", spec.name, error.message);
        }
        assert_eq!(call(&mut state, "make_coffee", json!({})).expect_err("unknown").code, "unknown_tool");
    }

    #[test]
    fn a_schedule_is_built_from_scratch_in_one_undoable_step() {
        let mut state = fresh();
        let made = call(
            &mut state,
            "create_tasks",
            json!({"tasks": [
                {"name": "Design"},
                {"name": "Draw plans", "duration": "3d", "parent_index": 0},
                {"name": "Approve", "duration": "1d", "parent_index": 0, "predecessors": [{"index": 1}]},
                {"name": "Build", "duration": "2w", "predecessors": [{"index": 2, "type": "FS", "lag": "2d"}]},
                {"name": "Handover", "milestone": true, "predecessors": [{"index": 3}]}
            ]}),
        )
        .expect("created");
        assert_eq!(made["created"].as_array().map(Vec::len), Some(5));
        let project = &state.project;
        assert_eq!(project.tasks.len(), 5);
        assert!(project.is_summary(0), "Design has children, so it is a summary");
        assert_eq!(project.tasks[1].outline_level, 1);
        assert!(project.tasks[4].is_milestone());
        let build = project.index_of(uid_of(&made, 3) as u32).expect("Build is there");
        let approve = project.tasks.iter().find(|t| t.name == "Approve").expect("Approve");
        assert!(project.tasks[build].scheduled.start > approve.scheduled.finish, "the link and lag hold Build back");

        // One step to undo, one entry in the log, credited to the assistant.
        let last = project.history.recent(1).next().expect("an entry");
        assert_eq!(last.author, AUTHOR);
        assert!(last.script.starts_with("patch"), "the entry is a patch: {}", last.script);
        assert!(state.can_undo());
        call(&mut state, "undo", json!({})).expect("undone");
        assert!(state.project.tasks.is_empty(), "the whole batch went in one undo");
        assert_eq!(state.project.history.recent(1).next().map(|c| c.author.clone()), Some(AUTHOR.to_string()));
        call(&mut state, "redo", json!({})).expect("redone");
        assert_eq!(state.project.tasks.len(), 5);
    }

    #[test]
    fn a_link_that_would_make_a_loop_is_refused_and_nothing_changes() {
        let mut state = fresh();
        let made = call(&mut state, "create_tasks", json!({"tasks": [{"name": "A"}, {"name": "B", "predecessors": [{"index": 0}]}]}))
            .expect("created");
        let (a, b) = (uid_of(&made, 0), uid_of(&made, 1));
        let links_before = state.project.links.clone();
        let entries_before = state.project.history.len();
        let refused = call(&mut state, "link_tasks", json!({"links": [{"predecessor": b, "successor": a}]})).expect_err("a loop");
        assert_eq!(refused.code, "refused");
        assert!(refused.message.contains("would no longer schedule"), "{}", refused.message);
        assert_eq!(state.project.links, links_before);
        assert_eq!(state.project.history.len(), entries_before, "nothing was logged");
        assert!(state.schedule_error().is_none());
    }

    #[test]
    fn a_batch_with_one_bad_item_changes_nothing() {
        let mut state = fresh();
        let made = call(&mut state, "create_tasks", json!({"tasks": [{"name": "A"}, {"name": "B"}]})).expect("created");
        let undo_depth = state.can_undo();
        let names: Vec<String> = state.project.tasks.iter().map(|t| t.name.clone()).collect();
        let refused = call(
            &mut state,
            "update_tasks",
            json!({"tasks": [{"uid": uid_of(&made, 0), "name": "Renamed"}, {"uid": 999, "name": "Ghost"}]}),
        )
        .expect_err("uid 999 is not there");
        assert_eq!(refused.code, "not_found");
        assert!(refused.message.contains("tasks[1].uid"), "{}", refused.message);
        assert_eq!(state.project.tasks.iter().map(|t| t.name.clone()).collect::<Vec<_>>(), names);
        assert_eq!(state.can_undo(), undo_depth);

        let bad_duration = call(&mut state, "update_tasks", json!({"tasks": [{"uid": uid_of(&made, 0), "duration": "soon"}]}))
            .expect_err("unreadable");
        assert_eq!(bad_duration.code, "invalid_argument");
    }

    #[test]
    fn tasks_are_read_back_with_paging_and_fields() {
        let mut state = fresh();
        let tasks: Vec<Value> = (0..30).map(|n| json!({"name": format!("Task {n}"), "duration": "1d"})).collect();
        call(&mut state, "create_tasks", json!({"tasks": tasks})).expect("created");
        let page = call(&mut state, "list_tasks", json!({"offset": 25, "limit": 10, "fields": ["name", "wbs"]})).expect("listed");
        assert_eq!(page["total"], 30);
        assert_eq!(page["returned"], 5);
        assert_eq!(page["next_offset"], Value::Null);
        assert_eq!(page["tasks"][0]["name"], "Task 25");
        assert!(page["tasks"][0].get("wbs").is_some() && page["tasks"][0].get("start").is_none());
        let found = call(&mut state, "list_tasks", json!({"text": "task 1"})).expect("filtered");
        assert_eq!(found["total"], 11, "Task 1 and Task 10 to 19");
        let wrong = call(&mut state, "list_tasks", json!({"fields": ["colour"]})).expect_err("no such field");
        assert!(wrong.message.contains("fields[0]"));
        let one = call(&mut state, "get_task", json!({"uid": page["tasks"][0]["uid"]})).expect("got");
        assert_eq!(one["name"], "Task 25");
        assert!(call(&mut state, "get_task", json!({"uid": 4040})).is_err());
    }

    #[test]
    fn structure_edits_move_indent_and_delete() {
        let mut state = fresh();
        let made = call(&mut state, "create_tasks", json!({"tasks": [{"name": "A"}, {"name": "B"}, {"name": "C"}]})).expect("created");
        let (a, b, c) = (uid_of(&made, 0), uid_of(&made, 1), uid_of(&made, 2));
        call(&mut state, "indent_tasks", json!({"uids": [b]})).expect("indented");
        assert!(state.project.is_summary(0));
        assert!(call(&mut state, "indent_tasks", json!({"uids": [a]})).is_err(), "the first row cannot indent");
        call(&mut state, "move_tasks", json!({"uids": [c], "before": a})).expect("moved");
        assert_eq!(state.project.tasks[0].id as u64, c);
        call(&mut state, "outdent_tasks", json!({"uids": [b]})).expect("outdented");
        let deleted = call(&mut state, "delete_tasks", json!({"uids": [a, b]})).expect("deleted");
        assert_eq!(deleted["deleted"].as_array().map(Vec::len), Some(2));
        assert_eq!(state.project.tasks.len(), 1);
    }

    #[test]
    fn resources_are_created_assigned_and_removed() {
        let mut state = fresh();
        let made = call(&mut state, "create_tasks", json!({"tasks": [{"name": "Pour", "duration": "2d"}]})).expect("created");
        let task = uid_of(&made, 0);
        let people = call(&mut state, "create_resources", json!({"resources": [{"name": "Ada Lovelace", "standard_rate": 50}]})).expect("added");
        assert_eq!(state.project.resources[0].initials, "AL");
        let twice = call(&mut state, "create_resources", json!({"resources": [{"name": "ada lovelace"}]})).expect_err("a duplicate");
        assert_eq!(twice.code, "refused");
        call(&mut state, "assign_resources", json!({"assignments": [{"task": task, "resource": "Ada Lovelace", "units": 50}]})).expect("booked");
        assert!((state.project.tasks[0].assignments[0].units - 0.5).abs() < 1e-9);
        call(&mut state, "update_assignments", json!({"assignments": [{"task": task, "resource": people["created"][0]["uid"], "units": 100}]}))
            .expect("changed");
        assert!((state.project.tasks[0].assignments[0].units - 1.0).abs() < 1e-9);
        let listed = call(&mut state, "list_resources", json!({})).expect("listed");
        assert_eq!(listed["resources"][0]["assignments"][0]["task"], task);
        call(&mut state, "unassign_resources", json!({"assignments": [{"task": task, "resource": "Ada Lovelace"}]})).expect("removed");
        assert!(state.project.tasks[0].assignments.is_empty());
        assert_eq!(
            call(&mut state, "unassign_resources", json!({"assignments": [{"task": task, "resource": "Ada Lovelace"}]})).expect_err("not booked").code,
            "not_found"
        );
        assert!(call(&mut state, "assign_resources", json!({"assignments": [{"task": task, "resource": "Nobody"}]})).is_err());
    }

    #[test]
    fn calendars_and_project_information_change() {
        let mut state = fresh();
        call(&mut state, "set_working_time", json!({"days": [{"day": "saturday", "working": true, "shifts": [{"start": "09:00", "end": "13:00"}]}]}))
            .expect("changed");
        assert!(state.project.calendar.week[5].is_working());
        assert!(call(&mut state, "set_working_time", json!({"days": [{"day": "funday", "working": true}]})).is_err());
        call(&mut state, "set_calendar_exceptions", json!({"add": [{"name": "Shutdown", "start": "2026-12-24", "finish": "2026-12-31"}]}))
            .expect("added");
        assert_eq!(state.project.calendar.exceptions.len(), 1);
        call(&mut state, "set_calendar_exceptions", json!({"remove": ["Shutdown"]})).expect("removed");
        assert!(state.project.calendar.exceptions.is_empty());
        let info = call(&mut state, "set_project_info", json!({"name": "Bridge", "start": "2027-02-01", "status_date": "2027-02-10"})).expect("set");
        assert_eq!(info["name"], "Bridge");
        assert_eq!(state.project.start_date.date(), NaiveDate::from_ymd_opt(2027, 2, 1).expect("a date"));
        call(&mut state, "set_project_info", json!({"status_date": null})).expect("cleared");
        assert!(state.project.status_date.is_none());
    }

    #[test]
    fn prices_go_on_as_fixed_costs_materials_and_cost_resources() {
        let mut state = fresh();
        let made = call(&mut state, "create_tasks", json!({"tasks": [
            {"name": "Build", "duration": "2d", "fixed_cost": 5000, "fixed_cost_accrual": "end"},
            {"name": "Pay", "milestone": true}
        ]}))
        .expect("created");
        let build = made["created"][0]["uid"].as_u64().expect("uid");
        let pay = made["created"][1]["uid"].as_u64().expect("uid");
        let task = call(&mut state, "get_task", json!({"uid": build})).expect("read");
        assert_eq!(task["fixed_cost"], 5000.0);
        assert_eq!(task["fixed_cost_accrual"], "end");
        assert!((task["cost"].as_f64().expect("cost") - 5000.0).abs() < 0.01);
        assert!(call(&mut state, "update_tasks", json!({"tasks": [{"uid": build, "fixed_cost": -1}]})).is_err());

        // A material's units are a quantity, not a percentage.
        call(&mut state, "create_resources", json!({"resources": [
            {"name": "Licence", "type": "material", "standard_rate": 200},
            {"name": "Instalment", "type": "cost"}
        ]}))
        .expect("added");
        call(&mut state, "assign_resources", json!({"assignments": [{"task": build, "resource": "Licence", "units": 3}]})).expect("booked");
        let task = call(&mut state, "get_task", json!({"uid": build})).expect("read");
        assert_eq!(task["assignments"][0]["units"], 3.0);
        assert!((task["cost"].as_f64().expect("cost") - 5600.0).abs() < 0.01);

        // A cost resource takes an amount, and defaults to a rate of 1.
        call(&mut state, "assign_resources", json!({"assignments": [{"task": pay, "resource": "Instalment", "cost": 1250}]})).expect("booked");
        let task = call(&mut state, "get_task", json!({"uid": pay})).expect("read");
        assert!((task["cost"].as_f64().expect("cost") - 1250.0).abs() < 0.01);
        assert!(call(&mut state, "assign_resources", json!({"assignments": [{"task": pay, "resource": "Licence", "cost": 5}]})).is_err());
    }

    #[test]
    fn a_calendar_is_made_pointed_at_and_deleted() {
        let mut state = fresh();
        let made = call(&mut state, "create_calendar", json!({"name": "Weekends"})).expect("made");
        assert_eq!(made["created"], "Weekends");
        call(&mut state, "set_working_time", json!({"calendar": "Weekends", "days": [
            {"day": "saturday", "working": true, "shifts": [{"start": "08:00", "end": "17:00"}]},
            {"day": "monday", "working": false}
        ]}))
        .expect("shaped");
        assert!(!state.project.calendar.week[5].is_working(), "the project calendar is untouched");
        let again = call(&mut state, "create_calendar", json!({"name": "Weekends", "standard": true})).expect("made");
        assert_eq!(again["created"], "Weekends 2");

        let task = call(&mut state, "create_tasks", json!({"tasks": [{"name": "Weekend job", "duration": "1d", "calendar": "Weekends"}]}))
            .expect("created")["created"][0]["uid"]
            .as_u64()
            .expect("uid");
        call(&mut state, "create_resources", json!({"resources": [{"name": "Sam", "calendar": "Weekends", "accrue_at": "start"}]})).expect("added");
        let people = call(&mut state, "list_resources", json!({})).expect("listed");
        assert_eq!(people["resources"][0]["calendar"], "Weekends");
        assert_eq!(people["resources"][0]["accrue_at"], "start");
        assert!(call(&mut state, "update_tasks", json!({"tasks": [{"uid": task, "calendar": "Nowhere"}]})).is_err());

        call(&mut state, "delete_calendar", json!({"name": "Weekends"})).expect("deleted");
        let read = call(&mut state, "get_task", json!({"uid": task})).expect("read");
        assert!(read["calendar"].is_null(), "the task went back to the project calendar");
        let project_calendar = state.project.calendar.name.clone();
        assert!(call(&mut state, "delete_calendar", json!({"name": project_calendar})).is_err());
    }

    #[test]
    fn baseline_selection_and_summaries() {
        let mut state = fresh();
        let made = call(&mut state, "create_tasks", json!({"tasks": [{"name": "A", "duration": "2d"}, {"name": "B", "duration": "3d", "predecessors": [{"index": 0}]}]}))
            .expect("created");
        assert!(call(&mut state, "clear_baseline", json!({})).is_err(), "nothing to clear yet");
        call(&mut state, "set_baseline", json!({})).expect("set");
        assert!(state.project.has_baseline());
        let entries = state.project.history.len();
        call(&mut state, "select_tasks", json!({"uids": [uid_of(&made, 1)]})).expect("selected");
        assert_eq!(state.selection, vec![1]);
        assert_eq!(state.project.history.len(), entries, "pointing at a row is not an edit");
        let seen = call(&mut state, "get_selection", json!({})).expect("read");
        assert_eq!(seen["tasks"][0]["name"], "B");
        let path = call(&mut state, "get_critical_path", json!({})).expect("read");
        assert_eq!(path["tasks"].as_array().map(Vec::len), Some(2));
        let summary = call(&mut state, "get_schedule_summary", json!({})).expect("read");
        assert_eq!(summary["critical_tasks"], 2);
        let project = call(&mut state, "get_project", json!({})).expect("read");
        assert_eq!(project["tasks"], 2);
        assert_eq!(project["baseline_set"], true);
    }

    #[test]
    fn files_are_exported_and_unsaved_work_is_protected() {
        // Only paths that touch nothing outside the test folder: a successful
        // save or open also writes the recent files list and clears the crash
        // snapshot, which belong to whoever runs the tests.
        let dir = std::env::temp_dir().join(format!("aop-mcp-tools-{}", std::process::id()));
        let _ = alterion_fs::remove_dir_all(&dir);
        alterion_fs::create_dir_all(&dir).expect("a folder");
        let mut state = fresh();
        call(&mut state, "create_tasks", json!({"tasks": [{"name": "A"}]})).expect("created");
        assert_eq!(call(&mut state, "save", json!({})).expect_err("never saved").code, "refused");
        assert_eq!(call(&mut state, "save_as", json!({"path": "relative.aprj"})).expect_err("relative").code, "invalid_argument");
        let taken = dir.join("taken.aprj");
        alterion_fs::write(&taken, b"somebody else's").expect("a file in the way");
        assert_eq!(call(&mut state, "save_as", json!({"path": taken.display().to_string()})).expect_err("exists").code, "refused");
        let unwritable = call(&mut state, "save_as", json!({"path": "/proc/nonexistent-directory/plan"})).expect_err("cannot write");
        assert_eq!(unwritable.code, "failed");
        state.dialog = None;

        let xml = dir.join("plan");
        let written = call(&mut state, "export", json!({"path": xml.display().to_string(), "format": "xml"})).expect("exported");
        assert!(written["written"].as_str().is_some_and(|p| p.ends_with("plan.xml")));
        assert!(dir.join("plan.xml").is_file());
        assert!(call(&mut state, "export", json!({"path": xml.display().to_string(), "format": "doc"})).is_err());

        assert!(state.dirty);
        assert_eq!(call(&mut state, "new_project", json!({})).expect_err("unsaved").code, "refused");
        assert_eq!(call(&mut state, "open_file", json!({"path": taken.display().to_string()})).expect_err("unsaved").code, "refused");
        assert!(call(&mut state, "new_project", json!({"template": "nonesuch", "discard_unsaved": true})).is_err());
        let broken = call(&mut state, "open_file", json!({"path": taken.display().to_string(), "discard_unsaved": true})).expect_err("not a plan");
        assert_eq!(broken.code, "failed");
        state.dialog = None;
        call(&mut state, "new_project", json!({"discard_unsaved": true})).expect("a new plan");
        assert!(state.project.tasks.is_empty());
        let _ = alterion_fs::remove_dir_all(&dir);
    }
}

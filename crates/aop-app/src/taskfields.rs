//! The task fields the engine knows about that `aop_core::Field` does not
//! list, and the edits behind every cell the table can type into.
//!
//! `Field` belongs to the engine and names the columns it has always shown.
//! Task type, priority, stop and resume, the custom fields and the outline
//! codes arrived later and live on the task without a `Field` of their own, so
//! they are named here, as `TaskField`, and a column carries one in
//! `ColumnSpec::extra`. The table asks this module what such a cell reads and
//! how a typed value is written back.
//!
//! Every write goes through the engine function Project's behaviour is
//! modelled in (`assignment::set_duration`, `outline_code::set_wbs_code` and so
//! on), after an undo checkpoint and followed by a reschedule, the way the
//! older cell edits in `state.rs` are.

use aop_core::custom::{CustomKind, Slot};
use aop_core::duration::{format_elapsed_duration, parse_duration_any_with, DurationUnits};
use aop_core::{
    Align, Assignment, Field, LagFormat, Project, ResourceId, Task, TaskId, TaskSegment,
    TaskType, format_duration_with,
};
use chrono::NaiveDateTime;

use crate::state::{AppState, ColumnKey, ColumnSpec, Dialog, format_date, parse_date};

/// A task field with no `aop_core::Field` of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskField {
    TaskType,
    EffortDriven,
    Priority,
    Stop,
    Resume,
    LevelingDelay,
    ActualDuration,
    RemainingDuration,
    PercentWorkComplete,
    /// The units of each assignment, in the order Resource Names lists them.
    AssignmentUnits,
    Custom(Slot),
    /// Outline Code1 to Outline Code10.
    OutlineCode(u8),
}

/// The fields that are not custom fields or outline codes, in the order the
/// column list offers them.
const PLAIN: [TaskField; 10] = [
    TaskField::TaskType,
    TaskField::EffortDriven,
    TaskField::Priority,
    TaskField::Stop,
    TaskField::Resume,
    TaskField::LevelingDelay,
    TaskField::ActualDuration,
    TaskField::RemainingDuration,
    TaskField::PercentWorkComplete,
    TaskField::AssignmentUnits,
];

impl TaskField {
    /// The name a script calls the field by: the variant's name for the plain
    /// fields, and the slot's own name (`Text3`, `OutlineCode2`) for the rest,
    /// which a planner's renaming never changes.
    pub fn script_name(self) -> String {
        match self {
            TaskField::Custom(slot) => slot.default_title(),
            TaskField::OutlineCode(number) => format!("OutlineCode{number}"),
            plain => format!("{plain:?}"),
        }
    }

    /// The field a script name means, ignoring case.
    pub fn from_script_name(name: &str) -> Option<TaskField> {
        TaskField::every().into_iter().find(|field| field.script_name().eq_ignore_ascii_case(name))
    }

    /// Every one of them, the way Insert Column lists them: the plain fields,
    /// then every custom field slot, then the ten outline codes.
    pub fn every() -> Vec<TaskField> {
        let mut all = PLAIN.to_vec();
        for kind in CustomKind::ALL {
            all.extend((1..=kind.count()).map(|number| TaskField::Custom(Slot::new(kind, number))));
        }
        all.extend((1..=10).map(TaskField::OutlineCode));
        all
    }

    /// The column's name, in Project's words. Custom fields and outline codes
    /// take the name the planner gave them.
    pub fn label(self, project: &Project) -> String {
        match self {
            TaskField::TaskType => "Type".into(),
            TaskField::EffortDriven => "Effort Driven".into(),
            TaskField::Priority => "Priority".into(),
            TaskField::Stop => "Stop".into(),
            TaskField::Resume => "Resume".into(),
            TaskField::LevelingDelay => "Leveling Delay".into(),
            TaskField::ActualDuration => "Actual Duration".into(),
            TaskField::RemainingDuration => "Remaining Duration".into(),
            TaskField::PercentWorkComplete => "% Work Complete".into(),
            TaskField::AssignmentUnits => "Assignment Units".into(),
            TaskField::Custom(slot) => project
                .custom_fields
                .get(&slot)
                .map_or_else(|| slot.default_title(), |field| field.title()),
            TaskField::OutlineCode(number) => project
                .outline_codes
                .iter()
                .find(|code| code.number == number)
                .map_or_else(|| format!("Outline Code{number}"), aop_core::outline_code::title),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            TaskField::TaskType => "Fixed Units, Fixed Work or Fixed Duration: which of the three holds when one changes",
            TaskField::EffortDriven => "Whether adding people shares out the work rather than adding to it",
            TaskField::Priority => "0 to 1000; levelling delays lower priorities first, and 1000 is never delayed",
            TaskField::Stop => "Where the work reported so far stops",
            TaskField::Resume => "Where the remaining work picks up again",
            TaskField::LevelingDelay => "How far levelling pushed the task, in elapsed time",
            TaskField::ActualDuration => "How much of the duration has gone",
            TaskField::RemainingDuration => "How much of the duration is left",
            TaskField::PercentWorkComplete => "How much of the work is done",
            TaskField::AssignmentUnits => "Each assignment's units, in the order Resource Names lists them",
            TaskField::Custom(_) => "A spare field of the plan; set it up under Custom Fields",
            TaskField::OutlineCode(_) => "A code from the outline code's lookup table",
        }
    }

    /// The heading Insert Column lists it under.
    pub fn group(self) -> &'static str {
        match self {
            TaskField::ActualDuration | TaskField::RemainingDuration | TaskField::PercentWorkComplete => "Actuals",
            TaskField::AssignmentUnits => "Work and cost",
            TaskField::Custom(_) => "Custom fields",
            TaskField::OutlineCode(_) => "Outline codes",
            _ => "Schedule",
        }
    }

    pub fn align(self) -> Align {
        match self {
            TaskField::EffortDriven => Align::Centre,
            TaskField::Priority
            | TaskField::LevelingDelay
            | TaskField::ActualDuration
            | TaskField::RemainingDuration
            | TaskField::PercentWorkComplete => Align::Right,
            TaskField::Custom(slot) if matches!(slot.kind, CustomKind::Number | CustomKind::Cost | CustomKind::Duration) => {
                Align::Right
            }
            TaskField::Custom(slot) if slot.kind == CustomKind::Flag => Align::Centre,
            _ => Align::Left,
        }
    }

    pub fn default_width(self) -> f64 {
        match self {
            TaskField::EffortDriven | TaskField::Priority => 72.0,
            TaskField::TaskType | TaskField::AssignmentUnits => 104.0,
            _ => 96.0,
        }
    }

    /// Whether a cell of it takes typing. A field worked out by a formula, or
    /// by levelling, is only ever read.
    pub fn typed(self, project: &Project) -> bool {
        match self {
            TaskField::LevelingDelay | TaskField::EffortDriven => false,
            TaskField::Custom(slot) => project
                .custom_fields
                .get(&slot)
                .is_none_or(|field| field.formula.trim().is_empty()),
            _ => true,
        }
    }

    /// What the cell reads.
    pub fn value(self, project: &Project, index: usize, date_format: &str) -> String {
        let Some(task) = project.tasks.get(index) else {
            return String::new();
        };
        let date = |at: Option<NaiveDateTime>| at.map_or_else(|| "NA".to_string(), |at| at.format(date_format).to_string());
        match self {
            TaskField::TaskType => task.task_type.label().into(),
            TaskField::EffortDriven => yes_no(task.effort_driven),
            TaskField::Priority => task.priority.to_string(),
            TaskField::Stop => date(task.stop),
            TaskField::Resume => date(task.resume),
            TaskField::LevelingDelay => {
                format_elapsed_duration(aop_core::leveling::leveling_delay_minutes(task), false)
            }
            TaskField::ActualDuration => format_duration_with(actual_duration(task), false, project.duration_units()),
            TaskField::RemainingDuration => format_duration_with(remaining_duration(task), false, project.duration_units()),
            TaskField::PercentWorkComplete => {
                format!("{}%", task.percent_work_complete.unwrap_or(task.percent_complete))
            }
            TaskField::AssignmentUnits => assignment_units_text(task),
            TaskField::Custom(slot) => aop_core::formula::custom_cell(project, index, slot, date_format),
            TaskField::OutlineCode(number) => task.outline_codes.get(&number).cloned().unwrap_or_default(),
        }
    }

    /// What a cell's text box starts with, which for a date is the form it
    /// is typed in rather than the one it is shown in.
    pub fn editable_text(self, project: &Project, index: usize) -> String {
        let Some(task) = project.tasks.get(index) else {
            return String::new();
        };
        match self {
            TaskField::Stop => task.stop.map(|at| at.format("%Y-%m-%d").to_string()).unwrap_or_default(),
            TaskField::Resume => task.resume.map(|at| at.format("%Y-%m-%d").to_string()).unwrap_or_default(),
            TaskField::Custom(slot) => project.tasks[index].custom.get(&slot).cloned().unwrap_or_default(),
            other => other.value(project, index, "%Y-%m-%d"),
        }
    }
}

fn yes_no(on: bool) -> String {
    if on { "Yes" } else { "No" }.into()
}

/// Project's derivation: what percent complete says has gone, unless an
/// actual duration was typed.
fn actual_duration(task: &Task) -> i64 {
    task.actual_duration_minutes
        .unwrap_or(task.scheduled.duration_minutes * i64::from(task.percent_complete.min(100)) / 100)
}

fn remaining_duration(task: &Task) -> i64 {
    task.remaining_duration_minutes
        .unwrap_or_else(|| (task.scheduled.duration_minutes - actual_duration(task)).max(0))
}

fn assignment_units_text(task: &Task) -> String {
    task.assignments
        .iter()
        .map(|a| format!("{:.0}%", a.units * 100.0))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whatever a column says about itself beyond the field it shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColumnExtra {
    /// Field Settings' Title: shown instead of the field's name.
    pub title: Option<String>,
    pub title_align: Option<Align>,
    pub data_align: Option<Align>,
    /// Field Settings' Header Text Wrapping.
    pub header_wrap: bool,
}

/// What a column of the table shows, with its Field Settings applied.
pub struct ColumnLook {
    pub title: String,
    pub description: String,
    pub title_align: Align,
    pub data_align: Align,
    pub wrap: bool,
}

impl ColumnSpec {
    /// A column showing one of the fields `Field` does not list.
    pub fn of_task_field(field: TaskField) -> Self {
        ColumnSpec { key: ColumnKey::Task(field), width: field.default_width(), extra: ColumnExtra::default() }
    }

    /// The title, alignment and wrapping the column is drawn with.
    pub fn look(&self, project: &Project) -> ColumnLook {
        let (name, description, align) = match self.key {
            ColumnKey::Task(field) => (field.label(project), field.description().to_string(), field.align()),
            ColumnKey::Core(field) => (field.heading().to_string(), format!("{}: {}", field.label(), field.description()), field.align()),
        };
        let title = self.extra.title.clone().filter(|title| !title.trim().is_empty()).unwrap_or(name);
        ColumnLook {
            title,
            description,
            title_align: self.extra.title_align.unwrap_or(align),
            data_align: self.extra.data_align.unwrap_or(align),
            wrap: self.extra.header_wrap,
        }
    }

    /// The field's own name, whatever the column is titled.
    pub fn field_name(&self, project: &Project) -> String {
        match self.key {
            ColumnKey::Task(field) => field.label(project),
            ColumnKey::Core(field) => field.label().to_string(),
        }
    }
}

// ---------------------------------------------------------------- durations

/// The Duration cell, in elapsed units when the task runs on the wall clock
/// and otherwise in the plan's own day and week lengths.
pub fn duration_text(units: DurationUnits, task: &Task) -> String {
    if task.elapsed_duration {
        format_elapsed_duration(task.scheduled.duration_minutes, task.estimated)
    } else {
        format_duration_with(task.scheduled.duration_minutes, task.estimated, units)
    }
}

// ---------------------------------------------------------------- links

/// Which end of a link a cell is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkSide {
    Predecessors,
    Successors,
}

// ---------------------------------------------------------------- edits

/// A cell the table edits through this module rather than through
/// `AppState::commit_cell`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellTarget {
    Work,
    Wbs,
    Task(TaskField),
    /// One of the engine's fields that arrived with Project's tables and is
    /// typed into: see `typed_core_field`.
    Core(Field),
}

impl CellTarget {
    /// What its text box starts with.
    pub fn editable_text(self, s: &AppState, row: usize) -> String {
        match self {
            CellTarget::Work => Field::Work.value(&s.project, row, s.date_pattern()),
            CellTarget::Wbs => aop_core::outline_code::wbs_code(&s.project, row),
            CellTarget::Task(field) => field.editable_text(&s.project, row),
            CellTarget::Core(field) => field.value(&s.project, row, s.date_pattern()),
        }
    }
}

/// Whether an engine field the table did not always have takes typing:
/// Contact, the Yes/No fields Hide Bar and Rollup, and the two choice fields
/// Fixed Cost Accrual and Earned Value Method. The hyperlink fields are
/// edited in Insert Hyperlink, as in Project.
pub fn typed_core_field(field: Field) -> bool {
    matches!(
        field,
        Field::Contact | Field::HideBar | Field::Rollup | Field::FixedCostAccrual | Field::EarnedValueMethod
    )
}

/// What a cell of a column reads, as the table shows it: durations in
/// elapsed units where they are, links with their lag formats.
pub fn column_text(s: &AppState, spec: &ColumnSpec, row: usize) -> String {
    let Some(task) = s.project.tasks.get(row) else {
        return String::new();
    };
    match spec.key {
        ColumnKey::Task(field) => field.value(&s.project, row, s.date_pattern()),
        ColumnKey::Core(Field::Duration) => duration_text(s.project.duration_units(), task),
        ColumnKey::Core(Field::Predecessors) => s.project.predecessor_text(task.id),
        ColumnKey::Core(Field::Successors) => s.project.successor_text(task.id),
        ColumnKey::Core(field) => field.value(&s.project, row, s.date_pattern()),
    }
}

/// A typed Yes or No, as Project takes it.
fn parse_yes_no(text: &str) -> Option<bool> {
    match text.trim().to_lowercase().as_str() {
        "yes" | "y" | "true" | "1" => Some(true),
        "no" | "n" | "false" | "0" => Some(false),
        _ => None,
    }
}

/// Read a typed task type: any of the three names, or enough of one to tell
/// which.
fn parse_task_type(text: &str) -> Option<TaskType> {
    let typed = text.trim().to_lowercase();
    let typed = typed.strip_prefix("fixed").unwrap_or(&typed).trim();
    if typed.is_empty() {
        return None;
    }
    TaskType::ALL.into_iter().find(|kind| {
        let name = kind.label().to_lowercase();
        let name = name.strip_prefix("fixed ").unwrap_or(&name);
        name.starts_with(typed)
    })
}

/// A percentage typed as `50`, `50%` or `0.5`.
pub(crate) fn parse_percent(text: &str) -> Option<f64> {
    let cleaned = text.trim().trim_end_matches('%').trim();
    cleaned.parse::<f64>().ok().filter(|value| value.is_finite() && *value >= 0.0)
}

impl AppState {
    /// Say why an edit was refused, the way a refused link is said.
    fn refuse(&mut self, title: &str, body: impl Into<String>) {
        self.dialog = Some(Dialog::Message { title: title.into(), body: body.into() });
    }

    /// The Duration cell: `3d`, `2w?`, or `3ed` for wall-clock time, settled
    /// against the task's type by the engine.
    pub fn commit_duration(&mut self, row: usize, text: &str) {
        let Some(task) = self.project.tasks.get(row) else {
            return;
        };
        let units = self.project.duration_units();
        if text.trim() == duration_text(units, task).trim() {
            return;
        }
        let Some(parsed) = parse_duration_any_with(text, self.project.options.duration_entry_unit, units) else {
            self.note(format!("\u{201c}{}\u{201d} is not a duration", text.trim()));
            return;
        };
        self.checkpoint_unscripted();
        aop_core::assignment::set_duration(&mut self.project, row, parsed.minutes);
        let task = &mut self.project.tasks[row];
        task.elapsed_duration = parsed.elapsed;
        task.estimated = parsed.estimated;
        self.reschedule();
    }

    /// Change the lag format of the link between `row` and `other`, after the
    /// picker has written its kind and size through `set_link`, which already
    /// took the undo checkpoint for the edit.
    pub fn set_lag_format(&mut self, row: usize, other: TaskId, side: LinkSide, format: LagFormat) {
        let Some(id) = self.project.tasks.get(row).map(|t| t.id) else {
            return;
        };
        let (predecessor, successor) = match side {
            LinkSide::Predecessors => (other, id),
            LinkSide::Successors => (id, other),
        };
        if let Some(at) = self
            .project
            .links
            .iter()
            .position(|l| l.predecessor == predecessor && l.successor == successor && l.lag_format != format)
        {
            // `set_link` wrote the kind and size, which its command carries;
            // the format is not in that command, so it is written down apart.
            self.owe_unscripted();
            self.project.links[at].lag_format = format;
            self.dirty = true;
            self.reschedule();
        }
    }

    /// The Resource Names cell, applied as Project applies it: each person
    /// taken off or put on through the engine, so an effort-driven task
    /// shares its work out again rather than gaining or losing it.
    pub fn commit_resources(&mut self, row: usize, text: &str) {
        let Some(task) = self.project.tasks.get(row) else {
            return;
        };
        if text.trim() == self.project.resource_text(task) {
            return;
        }
        self.checkpoint_unscripted();
        let before = self.project.tasks[row].assignments.clone();
        // The engine's reader understands `Alice[50%]` and adds anybody it
        // does not know; what it settles on is then applied one person at a
        // time from where the task was.
        self.project.set_resource_text(row, text);
        let after = std::mem::replace(&mut self.project.tasks[row].assignments, before.clone());
        for gone in before.iter().filter(|a| !after.iter().any(|b| b.resource == a.resource)) {
            aop_core::assignment::unassign(&mut self.project, row, gone.resource);
        }
        for wanted in &after {
            let slot = self.project.tasks[row].assignments.iter().position(|a| a.resource == wanted.resource);
            match slot {
                Some(slot) if (self.project.tasks[row].assignments[slot].units - wanted.units).abs() > 1e-9 => {
                    aop_core::assignment::set_units(&mut self.project, row, slot, wanted.units);
                }
                Some(_) => {}
                None => aop_core::assignment::assign(&mut self.project, row, Assignment::new(wanted.resource, wanted.units)),
            }
        }
        self.reschedule();
    }

    /// Put somebody on a task or take them off it, or change their units,
    /// through the engine. `None` takes them off.
    pub fn assign_resource(&mut self, row: usize, resource: ResourceId, units: Option<f64>) {
        let Some(task) = self.project.tasks.get(row) else {
            return;
        };
        let slot = task.assignments.iter().position(|a| a.resource == resource);
        self.checkpoint_unscripted();
        match (units, slot) {
            (Some(units), Some(slot)) => aop_core::assignment::set_units(&mut self.project, row, slot, units),
            (Some(units), None) => aop_core::assignment::assign(&mut self.project, row, Assignment::new(resource, units)),
            (None, Some(_)) => {
                aop_core::assignment::unassign(&mut self.project, row, resource);
            }
            (None, None) => {}
        }
        self.reschedule();
    }

    /// Write a typed cell of the table that `commit_cell` does not handle.
    pub fn commit_target(&mut self, row: usize, target: CellTarget, text: &str) {
        if row >= self.project.tasks.len() || text.trim() == target.editable_text(self, row).trim() {
            return;
        }
        let text = text.trim();
        match target {
            CellTarget::Work => {
                let units = self.project.duration_units();
                let Some(parsed) = parse_duration_any_with(text, self.project.options.work_entry_unit, units).filter(|p| !p.elapsed) else {
                    self.note(format!("\u{201c}{text}\u{201d} is not an amount of work"));
                    return;
                };
                if self.project.tasks[row].assignments.is_empty() {
                    self.note("Work comes from the people assigned; assign somebody first");
                    return;
                }
                self.checkpoint_unscripted();
                aop_core::assignment::set_task_work(&mut self.project, row, parsed.minutes);
            }
            CellTarget::Wbs => {
                let mut trial = self.project.clone();
                if let Err(error) = aop_core::outline_code::set_wbs_code(&mut trial, row, text, true) {
                    self.refuse("WBS code", error.to_string());
                    return;
                }
                self.checkpoint_unscripted();
                self.project.tasks[row].wbs_code = trial.tasks[row].wbs_code.clone();
            }
            CellTarget::Task(field) => {
                if !self.commit_task_field(row, field, text) {
                    return;
                }
            }
            CellTarget::Core(field) => {
                if !self.commit_core_field(row, field, text) {
                    return;
                }
            }
        }
        self.reschedule();
    }

    /// One of the fields `typed_core_field` names. Says whether anything
    /// changed; the caller reschedules.
    fn commit_core_field(&mut self, row: usize, field: Field, text: &str) -> bool {
        match field {
            Field::Contact => {
                self.checkpoint_unscripted();
                self.project.tasks[row].contact = text.to_string();
            }
            Field::HideBar | Field::Rollup => {
                let Some(on) = parse_yes_no(text) else {
                    self.note(format!("{} is Yes or No", field.label()));
                    return false;
                };
                self.checkpoint_unscripted();
                let task = &mut self.project.tasks[row];
                if field == Field::HideBar {
                    task.hide_bar = on;
                } else {
                    task.rollup = on;
                }
            }
            Field::FixedCostAccrual => {
                let Some(accrue) =
                    aop_core::AccrueAt::ALL.into_iter().find(|a| a.label().to_lowercase().starts_with(&text.to_lowercase()))
                else {
                    self.note("Fixed Cost Accrual is Start, Prorated or End");
                    return false;
                };
                self.checkpoint_unscripted();
                self.project.tasks[row].fixed_cost_accrual = accrue;
            }
            Field::EarnedValueMethod => {
                let typed = text.to_lowercase();
                let method = aop_core::earned_value::EarnedValueMethod::ALL
                    .into_iter()
                    .find(|m| m.label().to_lowercase() == typed)
                    .or_else(|| {
                        let physical = typed.contains("physical");
                        aop_core::earned_value::EarnedValueMethod::ALL.into_iter().find(|m| {
                            (*m == aop_core::earned_value::EarnedValueMethod::PhysicalPercentComplete) == physical
                        })
                    });
                let Some(method) = method.filter(|_| !typed.is_empty()) else {
                    self.note("Earned Value Method is % Complete or Physical % Complete");
                    return false;
                };
                self.checkpoint_unscripted();
                self.project.tasks[row].earned_value_method = method;
            }
            _ => return false,
        }
        true
    }

    /// One of the fields `TaskField` names. Says whether anything changed;
    /// the caller reschedules.
    fn commit_task_field(&mut self, row: usize, field: TaskField, text: &str) -> bool {
        let date = || if text.is_empty() { Some(None) } else { parse_date(text).map(Some) };
        match field {
            TaskField::TaskType => {
                let Some(kind) = parse_task_type(text) else {
                    self.note("Type is Fixed Units, Fixed Work or Fixed Duration");
                    return false;
                };
                self.checkpoint_unscripted();
                self.project.tasks[row].task_type = kind;
                // Fixed Work is effort driven by definition, in Project and in
                // the engine's reading of it.
                if kind == TaskType::FixedWork {
                    self.project.tasks[row].effort_driven = true;
                }
            }
            TaskField::Priority => {
                let Some(priority) = text.parse::<u16>().ok().filter(|p| *p <= aop_core::MAX_PRIORITY) else {
                    self.note(format!("Priority is a whole number from 0 to {}", aop_core::MAX_PRIORITY));
                    return false;
                };
                self.checkpoint_unscripted();
                self.project.tasks[row].priority = priority;
            }
            TaskField::Stop | TaskField::Resume => {
                let Some(at) = date() else {
                    self.note(format!("\u{201c}{text}\u{201d} is not a date"));
                    return false;
                };
                self.checkpoint_unscripted();
                let task = &mut self.project.tasks[row];
                if field == TaskField::Stop {
                    task.stop = at;
                } else {
                    task.resume = at;
                }
            }
            TaskField::ActualDuration | TaskField::RemainingDuration => {
                let Some((minutes, _)) = aop_core::parse_duration_with(text, self.project.options.duration_entry_unit, self.project.duration_units()) else {
                    self.note(format!("\u{201c}{text}\u{201d} is not a duration"));
                    return false;
                };
                self.checkpoint_unscripted();
                let task = &mut self.project.tasks[row];
                if field == TaskField::ActualDuration {
                    task.actual_duration_minutes = Some(minutes);
                    // Time has gone on a task that had not started, so it has.
                    if minutes > 0 && task.actual_start.is_none() {
                        task.actual_start = Some(task.scheduled.start);
                    }
                } else {
                    task.remaining_duration_minutes = Some(minutes);
                }
            }
            TaskField::PercentWorkComplete => {
                let Some(percent) = parse_percent(text).filter(|p| *p <= 100.0) else {
                    self.note("% Work Complete is from 0 to 100");
                    return false;
                };
                self.checkpoint_unscripted();
                self.project.tasks[row].percent_work_complete = Some(percent.round() as u8);
            }
            TaskField::AssignmentUnits => {
                let typed: Vec<Option<f64>> = text.split(',').map(parse_percent).collect();
                let count = self.project.tasks[row].assignments.len();
                if typed.len() != count || typed.iter().any(Option::is_none) {
                    self.note(format!("Give one percentage for each of the {count} assignments"));
                    return false;
                }
                self.checkpoint_unscripted();
                for (slot, units) in typed.into_iter().flatten().enumerate() {
                    aop_core::assignment::set_units(&mut self.project, row, slot, units / 100.0);
                }
            }
            TaskField::Custom(slot) => {
                let mut trial = self.project.tasks[row].custom.clone();
                if !self.project.set_custom_value(row, slot, text) {
                    self.note(format!("\u{201c}{text}\u{201d} is not a value {} accepts", field.label(&self.project)));
                    return false;
                }
                // Written once to see whether it is accepted; put back so the
                // checkpoint holds the plan as it was, then written again.
                std::mem::swap(&mut self.project.tasks[row].custom, &mut trial);
                self.checkpoint_unscripted();
                self.project.tasks[row].custom = trial;
            }
            TaskField::OutlineCode(number) => {
                let mut trial = self.project.clone();
                if let Err(error) = aop_core::outline_code::set_task_code(&mut trial, row, number, text) {
                    self.refuse(&field.label(&self.project), error.to_string());
                    return false;
                }
                self.checkpoint_unscripted();
                self.project.tasks[row].outline_codes = trial.tasks[row].outline_codes.clone();
            }
            TaskField::EffortDriven | TaskField::LevelingDelay => return false,
        }
        true
    }

    /// Flip a Yes/No field, which a double click does.
    pub fn toggle_effort_driven(&mut self, row: usize) {
        if row >= self.project.tasks.len() {
            return;
        }
        let task = &self.project.tasks[row];
        // Fixed Work cannot stop being effort driven, so Project refuses it.
        if task.task_type == TaskType::FixedWork && task.effort_driven {
            self.note("A Fixed Work task is always effort driven");
            return;
        }
        self.checkpoint_unscripted();
        let task = &mut self.project.tasks[row];
        task.effort_driven = !task.effort_driven;
        self.reschedule();
    }

    /// Apply Field Settings to a column.
    pub fn apply_field_settings(&mut self, column: usize, settings: ColumnExtra, width: f64) {
        let Some(spec) = self.columns.get_mut(column) else {
            return;
        };
        spec.extra = settings;
        spec.width = width.clamp(24.0, 640.0);
        self.dialog = None;
    }

    /// Project's Renumber: put the generated WBS codes back on the selected
    /// tasks, or on every task.
    pub fn renumber_wbs(&mut self, selected_only: bool) {
        let rows = if selected_only {
            let first = self.selection.iter().copied().min();
            let last = self.selection.iter().copied().max();
            match (first, last) {
                (Some(first), Some(last)) => Some(first..last + 1),
                _ => {
                    self.note("Select the tasks to renumber first");
                    return;
                }
            }
        } else {
            None
        };
        self.checkpoint_unscripted();
        let changed = aop_core::outline_code::renumber_wbs(&mut self.project, rows);
        self.reschedule();
        self.note(match changed {
            0 => "Every WBS code was already the generated one".to_string(),
            1 => "Renumbered 1 WBS code".to_string(),
            n => format!("Renumbered {n} WBS codes"),
        });
    }

    // ---- splits ---------------------------------------------------------

    /// Arm Split Task: the next click on a bar splits it there.
    pub fn arm_split(&mut self) {
        self.splitting = !self.splitting;
        if self.splitting {
            self.note("Split Task: click a bar where the work should stop");
        }
    }

    /// Split the task on `row` at `at`, with a day's gap, as Project's Split
    /// Task does on a click. Says whether it split.
    pub fn split_task_at(&mut self, row: usize, at: NaiveDateTime) -> bool {
        self.splitting = false;
        let Some(segments) = split_segments(&self.project, row, at, aop_core::MINUTES_PER_DAY) else {
            self.note("Only working time inside an unstarted task's bar can be split");
            return false;
        };
        self.checkpoint_unscripted();
        self.project.tasks[row].segments = segments;
        self.reschedule();
        self.note("Task split; drag a piece to move it");
        true
    }

    /// Move one piece of a split task, and every piece after it, by `minutes`
    /// of working time. The gap before it grows or shrinks; a piece pulled
    /// back onto the one before joins it.
    pub fn move_segment(&mut self, row: usize, piece: usize, minutes: i64) {
        if minutes == 0 || piece == 0 {
            return;
        }
        let Some(task) = self.project.tasks.get(row) else {
            return;
        };
        if task.segments.len() <= piece {
            return;
        }
        let mut segments = task.segments.clone();
        let gap = segments[piece].gap_before_minutes + minutes;
        if gap <= 0 {
            let joined = segments.remove(piece);
            segments[piece - 1].duration_minutes += joined.duration_minutes;
        } else {
            segments[piece].gap_before_minutes = gap;
        }
        self.checkpoint_unscripted();
        self.project.tasks[row].segments = if segments.len() > 1 { segments } else { Vec::new() };
        self.reschedule();
    }

    // ---- recurring tasks ------------------------------------------------

    /// Ribbon Task > Insert > Recurring Task: a new series, or the selected
    /// one again when it already is a series.
    pub fn open_recurring_task(&mut self) {
        let existing = self.primary().filter(|&row| self.project.tasks.get(row).is_some_and(|t| t.recurrence.is_some()));
        self.dialog = Some(Dialog::RecurringTask(existing));
    }

    /// Make or redefine a recurring task and lay out its occurrences.
    pub fn apply_recurrence(
        &mut self,
        row: Option<usize>,
        name: &str,
        recurrence: aop_core::Recurrence,
        calendar: &str,
    ) -> usize {
        self.checkpoint_unscripted();
        let row = match row.filter(|&row| row < self.project.tasks.len()) {
            Some(row) => row,
            None => {
                let at = self.primary().map_or(self.project.tasks.len(), |row| (row + 1).min(self.project.tasks.len()));
                // A row with something nested under it takes the series
                // beside it, not between it and its children.
                let at = if at > 0 && at < self.project.tasks.len() && self.project.is_summary(at - 1) {
                    self.project.descendants(at - 1).end
                } else {
                    at
                };
                let id = self.project.insert_task(at, name);
                if let Some(task) = self.project.task_mut(id) {
                    task.estimated = false;
                }
                at
            }
        };
        let task = &mut self.project.tasks[row];
        task.name = name.to_string();
        task.recurrence = Some(recurrence);
        task.calendar = calendar.to_string();
        task.mode = aop_core::TaskMode::Auto;
        task.duration_minutes = recurrence.occurrence_duration_minutes;
        let count = aop_core::recurrence::expand_recurrence(&mut self.project, row);
        self.selection = vec![row];
        self.dialog = None;
        self.reschedule();
        self.note(format!("{name}: {count} occurrences"));
        count
    }
}

/// The segments a task would have after splitting it at `at` with `gap`
/// working minutes of idle time, or `None` when `at` is not inside one of its
/// working pieces. Only an unstarted, auto scheduled, non-summary task with a
/// duration can be split this way.
pub fn split_segments(project: &Project, row: usize, at: NaiveDateTime, gap: i64) -> Option<Vec<TaskSegment>> {
    let task = project.tasks.get(row)?;
    if project.is_summary(row) || task.actual_start.is_some() || task.duration_minutes <= 0 || task.elapsed_duration {
        return None;
    }
    let calendar = aop_core::effective_calendar(project, row);
    let pieces = aop_core::schedule::task_pieces(project, row);
    let mut segments: Vec<TaskSegment> = if task.segments.len() > 1 {
        task.segments.clone()
    } else {
        vec![TaskSegment { gap_before_minutes: 0, duration_minutes: task.duration_minutes }]
    };
    let piece = pieces.iter().position(|(from, to)| at > *from && at < *to)?;
    if piece >= segments.len() {
        return None;
    }
    let done = calendar.work_minutes_between(pieces[piece].0, at);
    // The last piece holds whatever of the duration the earlier ones left.
    let length = calendar.work_minutes_between(pieces[piece].0, pieces[piece].1);
    if done <= 0 || done >= length {
        return None;
    }
    segments[piece].duration_minutes = done;
    segments.insert(piece + 1, TaskSegment { gap_before_minutes: gap, duration_minutes: length - done });
    Some(segments)
}

/// The line under the Recurring Task dialog's range saying what the series
/// comes to: how many occurrences, from when to when.
pub fn occurrence_summary(project: &Project, recurrence: &aop_core::Recurrence, calendar: &str) -> String {
    let base = project.calendars.iter().find(|c| c.name == calendar).unwrap_or(&project.calendar);
    let dates = aop_core::recurrence::occurrence_dates(recurrence, base);
    match (dates.first(), dates.last()) {
        (Some(first), Some(last)) => format!(
            "{} occurrences, {} to {}",
            dates.len(),
            format_date(first.and_hms_opt(8, 0, 0).unwrap_or_default()),
            format_date(last.and_hms_opt(8, 0, 0).unwrap_or_default()),
        ),
        _ => "No occurrences: the pattern never falls inside the range".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aop_core::{LinkType, MINUTES_PER_DAY, Resource};
    use crate::state::Column;
    use crate::macros::cmd::Apply;

    fn plan(names: &[&str]) -> AppState {
        let mut state = AppState::new();
        state.project.tasks.clear();
        state.project.links.clear();
        for name in names {
            state.project.push_task(*name, 2 * MINUTES_PER_DAY);
        }
        state.reschedule();
        state
    }

    #[test]
    fn an_edit_no_command_names_reaches_the_log_and_replays_on_another_copy() {
        let mut state = plan(&["A", "B"]);
        let mut other = AppState::new();
        other.project = state.project.clone();
        let was = state.project.tasks[1].effort_driven;
        state.toggle_effort_driven(1);
        state.write_unscripted();
        let change = state.project.history.recent(1).next().cloned().expect("the edit is in the log");
        assert!(change.script.starts_with("patch("), "{}", change.script);
        for command in crate::macros::script::parse(&change.script).expect("the entry reads back") {
            command.apply(&mut other).expect("and runs on the other copy");
        }
        assert_eq!(other.project.tasks[1].effort_driven, !was);
    }

    #[test]
    fn a_predecessor_cell_keeps_percentage_and_elapsed_lags() {
        let mut state = plan(&["A", "B", "C"]);
        state.commit_cell(2, Column::Predecessors, "1FS+50%,2SS+2ed");
        let id = state.project.tasks[2].id;
        let links = state.project.predecessors_of(id);
        assert_eq!(links.len(), 2);
        assert!(links.iter().any(|l| l.lag_format == LagFormat::PercentOfPredecessor && l.lag_minutes == 50));
        assert!(links.iter().any(|l| l.lag_format == LagFormat::Elapsed && l.kind == LinkType::SS));
        assert_eq!(state.project.predecessor_text(id), "1FS+50%,2SS+2 edays");
        assert!(state.can_undo());
        state.undo();
        assert!(state.project.predecessors_of(id).is_empty(), "one undo takes the whole cell back");
    }

    #[test]
    fn a_loop_typed_into_a_cell_is_refused_before_anything_changes() {
        let mut state = plan(&["A", "B"]);
        state.commit_cell(1, Column::Predecessors, "1");
        let links = state.project.links.clone();
        state.commit_cell(0, Column::Predecessors, "2");
        assert_eq!(state.project.links, links);
        assert!(matches!(state.dialog, Some(Dialog::Message { .. })));
    }

    #[test]
    fn an_elapsed_duration_is_kept_and_shown_as_one() {
        let mut state = plan(&["A"]);
        state.commit_duration(0, "3ed");
        let task = &state.project.tasks[0];
        assert!(task.elapsed_duration);
        assert_eq!(task.duration_minutes, 3 * 24 * 60);
        assert_eq!(duration_text(DurationUnits::DEFAULT, task), "3 edays");
        state.commit_duration(0, "2d");
        assert!(!state.project.tasks[0].elapsed_duration);
    }

    #[test]
    fn typed_fields_are_written_and_undone() {
        let mut state = plan(&["A"]);
        state.commit_target(0, CellTarget::Task(TaskField::TaskType), "fixed w");
        assert_eq!(state.project.tasks[0].task_type, TaskType::FixedWork);
        assert!(state.project.tasks[0].effort_driven);
        state.commit_target(0, CellTarget::Task(TaskField::Priority), "800");
        assert_eq!(state.project.tasks[0].priority, 800);
        state.commit_target(0, CellTarget::Task(TaskField::Priority), "5000");
        assert_eq!(state.project.tasks[0].priority, 800, "out of range is refused");
        state.undo();
        assert_ne!(state.project.tasks[0].priority, 800);
    }

    #[test]
    fn typing_work_goes_through_the_task_type() {
        let mut state = plan(&["A"]);
        state.project.resources.push(Resource::new(1, "Ann"));
        state.assign_resource(0, 1, Some(1.0));
        assert_eq!(state.project.tasks[0].assignments.len(), 1);
        state.commit_target(0, CellTarget::Work, "32h");
        // Fixed Units: twice the work at the same units takes twice as long.
        assert_eq!(state.project.tasks[0].scheduled.duration_minutes, 4 * MINUTES_PER_DAY);
        state.assign_resource(0, 1, None);
        assert!(state.project.tasks[0].assignments.is_empty());
    }

    #[test]
    fn a_split_makes_two_pieces_and_a_piece_moves_on_its_own() {
        let mut state = plan(&["A"]);
        state.project.tasks[0].duration_minutes = 4 * MINUTES_PER_DAY;
        state.reschedule();
        let start = state.project.tasks[0].scheduled.start;
        let calendar = state.project.calendar.clone();
        let at = calendar.add_minutes(start, 2 * MINUTES_PER_DAY);
        assert!(state.split_task_at(0, at - chrono::Duration::minutes(1)) || state.split_task_at(0, at));
        assert_eq!(state.project.tasks[0].segments.len(), 2);
        assert_eq!(aop_core::schedule::task_pieces(&state.project, 0).len(), 2);
        let finish = state.project.tasks[0].scheduled.finish;
        state.move_segment(0, 1, MINUTES_PER_DAY);
        assert!(state.project.tasks[0].scheduled.finish > finish);
        state.move_segment(0, 1, -10 * MINUTES_PER_DAY);
        assert!(state.project.tasks[0].segments.is_empty(), "pulled back onto the first piece, it joins it");
    }

    #[test]
    fn a_recurring_task_becomes_a_summary_of_its_occurrences() {
        let mut state = plan(&["A"]);
        let start = state.project.tasks[0].scheduled.start.date();
        let recurrence = aop_core::Recurrence {
            pattern: aop_core::RecurrencePattern::Weekly { every: 1, weekdays: 0b1 },
            start,
            end: aop_core::RecurrenceEnd::After(4),
            occurrence_duration_minutes: 60,
        };
        let count = state.apply_recurrence(None, "Status meeting", recurrence, "");
        assert_eq!(count, 4);
        assert!(state.project.is_summary(1));
        assert_eq!(state.project.tasks.len(), 6);
        state.undo();
        assert_eq!(state.project.tasks.len(), 1);
    }

    #[test]
    fn a_task_field_column_is_inserted_once() {
        let mut state = plan(&["A"]);
        let before = state.columns.len();
        state.insert_column(1, ColumnKey::Task(TaskField::Priority));
        state.insert_column(1, ColumnKey::Task(TaskField::Priority));
        assert_eq!(state.columns.len(), before + 1);
        assert_eq!(state.columns[1].look(&state.project).title, "Priority");
        assert!(TaskField::every().len() > 100, "every custom slot and outline code is offered");
        // Insert Column lists `Field::ALL` above these: Baseline1 to
        // Baseline10, each with its five figures and five variances.
        assert_eq!(Field::ALL.iter().filter(|f| matches!(f, Field::BaselineOf(_))).count(), 100);
    }
}

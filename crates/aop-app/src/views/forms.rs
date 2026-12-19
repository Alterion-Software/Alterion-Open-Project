//! The forms (Task Form, Task Details Form, Task Name Form, Resource Form,
//! Resource Name Form), the Details pane they fill under another view, and
//! the two combination views built on that pane (Task Entry, Resource
//! Allocation).
//!
//! Owned by the combination views work (Package 6 in `docs/MSP-PARITY.md`),
//! which also owns `panes`, where the frame is split in two.
//!
//! ```text
//!   +- Entry Table ------+- Gantt Chart --------+   the view the ribbon names
//!   |                    |                      |   (`AppState::view`)
//!   +====================+======================+   splitter, dragged up/down
//!   +- Task Form  [Resources & Predecessors]  Previous Next OK Cancel -+
//!   | Name [........]  Duration [..]  [x] Effort driven  [Auto]         |
//!   | Start [....]  Finish [....]  Task type [..]  % Complete [..]      |
//!   | ID Resource Name Units Work  | ID Predecessor Name Type Lag       |
//!   +-------------------------------------------------------------------+
//! ```
//!
//! **Where the pane's state lives.** `AppState` takes no new fields while the
//! packages run in parallel, and the ribbon calls `toggle_details` and
//! `details_shown` on `AppState` with no `App` in hand, so a gpui `Global`
//! cannot be reached from them. The pane's choices therefore sit in a
//! thread-local on the interface thread, which is the only thread that ever
//! reads or writes them. They are view settings, as column widths are: not
//! part of the plan, never saved, never logged.
//!
//! **Task Entry and Resource Allocation** are, as in Project, nothing but a
//! top view with a given view below. Picking one sets the top view and the
//! Details pane (`settled`), so from then on the ribbon shows the Gantt Chart
//! or Resource Usage as the current view and the Details box ticked, which is
//! what Project shows.
//!
//! **Edits** are held in the form until OK (or Enter, or Previous and Next,
//! which apply first as Project's do) and Cancel puts the plan's values back.
//! Applying goes through the same `AppState` commands the table uses where
//! one exists (`commit_cell`, `set_assignment_units`, `commit_resource_cell`,
//! `set_percent_complete`, `set_task_mode`), so those are recorded as
//! commands; the rest go through `checkpoint_unscripted` (rule 9 of
//! ARCHITECTURE.md), so every OK is one undo step's worth of change and
//! reaches the change log and collaborating copies.

use std::cell::Cell;
use std::collections::BTreeMap;

use chrono::{NaiveDate, NaiveDateTime};
use gpui::{AnyElement, Context, Entity, SharedString, Subscription, WeakEntity, Window, div, prelude::*, px};

use aop_core::cost::CostSheet;
use aop_core::duration::format_lag;
use aop_core::{
    AccrueAt, ConstraintType, LagFormat, LinkType, Project, ResourceId, ResourceKind, TaskId, TaskMode, TaskType,
    format_duration, format_work,
};

use crate::controls::{Button, Checkbox, Choice, Select, TextInput, TextInputEvent};
use crate::state::{AppState, Column, Edit, ViewKind};
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::Shared;

// ---- what the Details pane holds -----------------------------------------

/// Which of Project's task forms a task form is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TaskFormKind {
    /// Task Form: name, duration, dates, type and progress over two tables.
    Form,
    /// Task Details Form: the Task Form plus constraint, priority, WBS code,
    /// and the choice of current, baseline or actual dates.
    Details,
    /// Task Name Form: the name over the two tables.
    Name,
}

impl TaskFormKind {
    const ALL: [TaskFormKind; 3] = [TaskFormKind::Form, TaskFormKind::Details, TaskFormKind::Name];

    pub fn label(self) -> &'static str {
        match self {
            TaskFormKind::Form => "Task Form",
            TaskFormKind::Details => "Task Details Form",
            TaskFormKind::Name => "Task Name Form",
        }
    }
}

/// Which of Project's resource forms a resource form is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ResourceFormKind {
    /// Resource Form: name, initials, units, calendar, group, code and costs
    /// over a table of the resource's assignments.
    Form,
    /// Resource Name Form: the name over the table.
    Name,
}

impl ResourceFormKind {
    const ALL: [ResourceFormKind; 2] = [ResourceFormKind::Form, ResourceFormKind::Name];

    pub fn label(self) -> &'static str {
        match self {
            ResourceFormKind::Form => "Resource Form",
            ResourceFormKind::Name => "Resource Name Form",
        }
    }
}

/// The tables under a task form: Project's Format > Details choices (also on
/// the form's shortcut menu).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum TaskDetails {
    ResourcesAndPredecessors,
    ResourcesAndSuccessors,
    PredecessorsAndSuccessors,
    Schedule,
    Work,
    Cost,
    Notes,
    Objects,
}

impl TaskDetails {
    const ALL: [TaskDetails; 8] = [
        TaskDetails::ResourcesAndPredecessors,
        TaskDetails::ResourcesAndSuccessors,
        TaskDetails::PredecessorsAndSuccessors,
        TaskDetails::Schedule,
        TaskDetails::Work,
        TaskDetails::Cost,
        TaskDetails::Notes,
        TaskDetails::Objects,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TaskDetails::ResourcesAndPredecessors => "Resources & Predecessors",
            TaskDetails::ResourcesAndSuccessors => "Resources & Successors",
            TaskDetails::PredecessorsAndSuccessors => "Predecessors & Successors",
            TaskDetails::Schedule => "Resource Schedule",
            TaskDetails::Work => "Resource Work",
            TaskDetails::Cost => "Resource Cost",
            TaskDetails::Notes => "Notes",
            TaskDetails::Objects => "Objects",
        }
    }

    /// The two tables side by side, for the three choices that have them:
    /// resources on the left when they are shown, links on the right.
    fn tables(self) -> Option<(Table, Table)> {
        match self {
            TaskDetails::ResourcesAndPredecessors => Some((Table::Resources, Table::Links(Side::Predecessors))),
            TaskDetails::ResourcesAndSuccessors => Some((Table::Resources, Table::Links(Side::Successors))),
            TaskDetails::PredecessorsAndSuccessors => {
                Some((Table::Links(Side::Predecessors), Table::Links(Side::Successors)))
            }
            _ => None,
        }
    }
}

/// The table under a resource form, Project's Format > Details choices for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ResourceDetails {
    Schedule,
    Cost,
    Work,
    Notes,
    Objects,
}

impl ResourceDetails {
    const ALL: [ResourceDetails; 5] = [
        ResourceDetails::Schedule,
        ResourceDetails::Cost,
        ResourceDetails::Work,
        ResourceDetails::Notes,
        ResourceDetails::Objects,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ResourceDetails::Schedule => "Schedule",
            ResourceDetails::Cost => "Cost",
            ResourceDetails::Work => "Work",
            ResourceDetails::Notes => "Notes",
            ResourceDetails::Objects => "Objects",
        }
    }
}

/// What the Details pane under the view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Lower {
    /// One of the task forms, `Details::task_form` says which.
    TaskForm,
    /// One of the resource forms, `Details::resource_form` says which.
    ResourceForm,
    /// The table and chart of the Leveling Gantt, the bottom half of Resource
    /// Allocation. Only under a view that is not itself the table and chart.
    LevelingGantt,
    /// One of the single-pane views, drawn under the view as Project lets
    /// any view take the bottom pane.
    TaskUsage,
    ResourceUsage,
    ResourceSheet,
    ResourceGraph,
    NetworkDiagram,
    CalendarView,
    TeamPlanner,
}

impl Lower {
    /// The value the Details pane's list knows it by.
    pub fn value(self) -> &'static str {
        match self {
            Lower::TaskForm => "task",
            Lower::ResourceForm => "resource",
            Lower::LevelingGantt => "gantt",
            Lower::TaskUsage => "task-usage",
            Lower::ResourceUsage => "resource-usage",
            Lower::ResourceSheet => "resource-sheet",
            Lower::ResourceGraph => "resource-graph",
            Lower::NetworkDiagram => "network",
            Lower::CalendarView => "calendar",
            Lower::TeamPlanner => "team-planner",
        }
    }

    /// Every choice, in the order the Details list offers them.
    pub const ALL: [Lower; 10] = [
        Lower::TaskForm,
        Lower::ResourceForm,
        Lower::LevelingGantt,
        Lower::TaskUsage,
        Lower::ResourceUsage,
        Lower::ResourceSheet,
        Lower::ResourceGraph,
        Lower::NetworkDiagram,
        Lower::CalendarView,
        Lower::TeamPlanner,
    ];

    /// The view a view choice draws below, `None` for a form or the
    /// Leveling Gantt, which the pane draws its own way.
    pub fn shown_view(self) -> Option<ViewKind> {
        match self {
            Lower::TaskForm | Lower::ResourceForm | Lower::LevelingGantt => None,
            Lower::TaskUsage => Some(ViewKind::TaskUsage),
            Lower::ResourceUsage => Some(ViewKind::ResourceUsage),
            Lower::ResourceSheet => Some(ViewKind::ResourceSheet),
            Lower::ResourceGraph => Some(ViewKind::ResourceGraph),
            Lower::NetworkDiagram => Some(ViewKind::NetworkDiagram),
            Lower::CalendarView => Some(ViewKind::CalendarView),
            Lower::TeamPlanner => Some(ViewKind::TeamPlanner),
        }
    }

    /// What the Details list calls it.
    pub fn label(self) -> &'static str {
        match self {
            Lower::TaskForm => "Task Form",
            Lower::ResourceForm => "Resource Form",
            Lower::LevelingGantt => "Leveling Gantt",
            other => other.shown_view().map_or("", |view| view.label()),
        }
    }
}

/// Everything the Details pane remembers.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Details {
    /// What is below the view; `None` when the view has the frame to itself.
    pub lower: Option<Lower>,
    pub task_form: TaskFormKind,
    pub resource_form: ResourceFormKind,
    pub task_details: TaskDetails,
    pub resource_details: ResourceDetails,
    /// How much of the frame's height the top view takes.
    pub share: f32,
}

impl Details {
    /// Project's defaults: the Task Form with Resources & Predecessors, the
    /// Resource Form with its Schedule table, and the frame split near the
    /// middle.
    const DEFAULT: Details = Details {
        lower: None,
        task_form: TaskFormKind::Form,
        resource_form: ResourceFormKind::Form,
        task_details: TaskDetails::ResourcesAndPredecessors,
        resource_details: ResourceDetails::Schedule,
        share: 0.55,
    };

    /// The smallest share either pane can be dragged to, so neither can be
    /// lost behind the splitter.
    pub const MIN_SHARE: f32 = 0.15;
}

impl Default for Details {
    fn default() -> Self {
        Details::DEFAULT
    }
}

thread_local! {
    static DETAILS: Cell<Details> = const { Cell::new(Details::DEFAULT) };
    /// The view on screen as the panes last settled it, for the parts that
    /// are asked for their rows or their settings without the app in hand
    /// (the ribbon's Filter, Group and Tables menus, Page Setup).
    static SHOWN: Cell<ViewKind> = const { Cell::new(ViewKind::GanttChart) };
}

/// The view on screen when the panes last settled, Gantt Chart before then.
pub fn shown_view() -> ViewKind {
    SHOWN.with(Cell::get)
}

/// Put the view named `name` in the Details pane, as a combination view
/// definition asks: one of the forms, or the Leveling Gantt. Says whether
/// the name was one the pane can show; the panes settle a choice that does
/// not fit the view above it when they next draw.
pub fn show_below(name: &str) -> bool {
    let name = name.trim();
    let task_form = TaskFormKind::ALL.into_iter().find(|k| k.label().eq_ignore_ascii_case(name));
    let resource_form = ResourceFormKind::ALL.into_iter().find(|k| k.label().eq_ignore_ascii_case(name));
    match (task_form, resource_form) {
        (Some(kind), _) => change_details(|d| {
            d.lower = Some(Lower::TaskForm);
            d.task_form = kind;
        }),
        (_, Some(kind)) => change_details(|d| {
            d.lower = Some(Lower::ResourceForm);
            d.resource_form = kind;
        }),
        _ if name.eq_ignore_ascii_case(ViewKind::LevelingGantt.label()) => {
            change_details(|d| d.lower = Some(Lower::LevelingGantt))
        }
        _ => return false,
    }
    true
}

/// Put the Details pane back as a plan saved it, with no redraw: the plan
/// coming on screen redraws everything anyway.
pub fn restore_details(details: Details) {
    DETAILS.with(|cell| cell.set(details));
}

/// The Details pane as it stands.
pub fn details() -> Details {
    DETAILS.with(Cell::get)
}

fn change_details(change: impl FnOnce(&mut Details)) {
    DETAILS.with(|cell| {
        let mut details = cell.get();
        change(&mut details);
        cell.set(details);
    });
}

/// Move the split between the view and the Details pane.
pub fn set_share(share: f32) {
    change_details(|d| d.share = share.clamp(Details::MIN_SHARE, 1.0 - Details::MIN_SHARE));
}

/// Change the Details pane from the interface, and tell everything that
/// draws it (the panes, and the ribbon's Details box) to draw again.
fn choose(state: &Entity<AppState>, change: impl FnOnce(&mut Details), cx: &mut gpui::App) {
    change_details(change);
    state.update(cx, |_, cx| cx.notify());
}

/// Put `lower` below the view, or nothing. The Leveling Gantt is only taken
/// where it fits.
pub fn choose_lower(state: &Entity<AppState>, lower: Option<Lower>, cx: &mut gpui::App) {
    let view = state.read(cx).view;
    let lower = lower.filter(|lower| *lower != Lower::LevelingGantt || gantt_fits_below(view));
    // A view is not put under itself.
    let lower = lower.filter(|lower| lower.shown_view() != Some(view));
    choose(state, |d| d.lower = lower, cx);
}

/// Whether a view lists resources rather than tasks, which decides what a
/// form below it follows.
pub fn is_resource_view(view: ViewKind) -> bool {
    matches!(
        view,
        ViewKind::ResourceSheet
            | ViewKind::ResourceUsage
            | ViewKind::TeamPlanner
            | ViewKind::ResourceGraph
            | ViewKind::ResourceForm
            | ViewKind::ResourceAllocation
    )
}

/// Whether the view is drawn by the task table (alone or beside a chart),
/// which the Leveling Gantt below would need too: the panes have one table.
fn uses_task_table(view: ViewKind) -> bool {
    view.has_chart() || matches!(view, ViewKind::TaskSheet | ViewKind::CriticalPath | ViewKind::TaskEntry)
}

/// Whether a form fills the frame, which leaves nothing to split.
fn is_form(view: ViewKind) -> bool {
    matches!(view, ViewKind::TaskForm | ViewKind::ResourceForm)
}

/// Whether the Leveling Gantt can go below `view`.
pub fn gantt_fits_below(view: ViewKind) -> bool {
    !uses_task_table(view) && !is_form(view)
}

/// The view and Details pane a combination stands for, and a Details pane
/// put right after the view changed under it.
///
/// Task Entry is the Gantt Chart over the Task Form, Resource Allocation is
/// Resource Usage over the Leveling Gantt, as Project defines both. A form
/// that fills the frame has no pane under it, and the Leveling Gantt cannot
/// go under a view that is already the task table, so the pane falls back to
/// the form that view's kind takes.
pub fn settled(view: ViewKind, mut details: Details) -> (ViewKind, Details) {
    let view = match view {
        ViewKind::TaskEntry => {
            details.lower = Some(Lower::TaskForm);
            details.task_form = TaskFormKind::Form;
            ViewKind::GanttChart
        }
        ViewKind::ResourceAllocation => {
            details.lower = Some(Lower::LevelingGantt);
            ViewKind::ResourceUsage
        }
        other => other,
    };
    if is_form(view) {
        details.lower = None;
    }
    // A view is not shown under itself: the form its kind takes instead.
    if details.lower.and_then(Lower::shown_view) == Some(view) {
        details.lower = Some(if is_resource_view(view) { Lower::ResourceForm } else { Lower::TaskForm });
    }
    if details.lower == Some(Lower::LevelingGantt) && !gantt_fits_below(view) {
        details.lower = Some(if is_resource_view(view) { Lower::ResourceForm } else { Lower::TaskForm });
    }
    (view, details)
}

/// Put the view and the Details pane in their settled shape. The panes call
/// this whenever the state changes, because the ribbon and the macro
/// language set `AppState::view` directly.
pub fn settle(state: &Entity<AppState>, cx: &mut gpui::App) {
    let view = state.read(cx).view;
    let before = details();
    let (after_view, after) = settled(view, before);
    if after != before {
        change_details(|d| *d = after);
    }
    SHOWN.with(|shown| shown.set(after_view));
    if after_view != view {
        state.update(cx, |s, cx| {
            s.view = after_view;
            cx.notify();
        });
    }
}

impl AppState {
    /// The Details commands (View > Details, Task > Details, Resource >
    /// Details): show a form below the view, or give the view the frame back.
    /// Below a resource view it is the Resource Form, as in Project;
    /// everywhere else the Task Form, which with the Gantt Chart above it is
    /// Task Entry.
    pub fn toggle_details(&mut self, resources: bool) {
        match self.view {
            // A combination that has not been settled yet is showing its
            // Details pane, so the command hides it.
            ViewKind::TaskEntry => {
                self.view = ViewKind::GanttChart;
                change_details(|d| d.lower = None);
            }
            ViewKind::ResourceAllocation => {
                self.view = ViewKind::ResourceUsage;
                change_details(|d| d.lower = None);
            }
            // A form filling the frame goes below the view its kind belongs
            // under, rather than under a second copy of itself.
            ViewKind::TaskForm => {
                self.view = ViewKind::GanttChart;
                change_details(|d| d.lower = Some(Lower::TaskForm));
            }
            ViewKind::ResourceForm => {
                self.view = ViewKind::ResourceSheet;
                change_details(|d| d.lower = Some(Lower::ResourceForm));
            }
            _ => change_details(|d| {
                d.lower = match d.lower {
                    Some(_) => None,
                    None if resources => Some(Lower::ResourceForm),
                    None => Some(Lower::TaskForm),
                };
            }),
        }
    }

    /// Whether something is showing below the view, which is what the View
    /// tab's Details box ticks.
    pub fn details_shown(&self) -> bool {
        matches!(self.view, ViewKind::TaskEntry | ViewKind::ResourceAllocation)
            || (!is_form(self.view) && details().lower.is_some())
    }
}

// ---- what a form shows ---------------------------------------------------

/// One assignment as the forms tabulate it, Project's assignment fields.
#[derive(Debug, Clone, PartialEq)]
pub struct AssignmentLine {
    pub task_row: usize,
    pub resource_row: usize,
    pub resource: String,
    pub kind: ResourceKind,
    pub units: f64,
    pub work: i64,
    pub overtime: i64,
    pub actual_work: i64,
    pub remaining_work: i64,
    pub cost: f64,
    pub actual_cost: f64,
    pub remaining_cost: f64,
    /// Elapsed minutes levelling delayed this assignment by.
    pub leveling_delay: i64,
    /// Working minutes the planner delayed this assignment by.
    pub delay: i64,
    pub start: NaiveDateTime,
    pub finish: NaiveDateTime,
}

/// A task's assignments with Project's assignment figures.
///
/// Work is the assignment's own (`Assignment::work_over`, as the task's total
/// sums it). Actual work is what was entered for the assignment, or, when
/// only the task's % Complete was entered, that share of the work, which is
/// how Project spreads a task's progress over its assignments. Cost is the
/// assignment's cost as the cost engine lays it out; actual cost is what was
/// entered, or else the per-use cost once work has begun (Project accrues it
/// at the start) plus the done share of the rest. Start and finish are the
/// first and last days the assignment has work (or cost) on, the task's own
/// times when those are the task's days.
pub fn task_assignments(project: &Project, sheet: &CostSheet, row: usize) -> Vec<AssignmentLine> {
    let Some(task) = project.tasks.get(row) else {
        return Vec::new();
    };
    let phasing = sheet.task(row);
    let percent = f64::from(task.percent_complete.min(100)) / 100.0;
    task.assignments
        .iter()
        .enumerate()
        .filter_map(|(slot, assignment)| {
            let resource_row = project.resources.iter().position(|r| r.id == assignment.resource)?;
            let resource = &project.resources[resource_row];
            let laid_out = phasing.and_then(|p| p.assignments.iter().find(|a| a.assignment == slot));
            // Only a work resource's work is time. A material resource's is
            // the quantity it consumes (its units), which the tables show as
            // such, and a cost resource does none.
            let work = match resource.kind {
                ResourceKind::Work => assignment.work_over(task.duration_minutes),
                ResourceKind::Material | ResourceKind::Cost => 0,
            };
            let actual_work = if assignment.actual_work_minutes > 0 {
                assignment.actual_work_minutes
            } else {
                (work as f64 * percent).round() as i64
            };
            let done = if work > 0 { (actual_work as f64 / work as f64).min(1.0) } else { percent };
            let cost = laid_out.map_or(0.0, |a| a.cost.total());
            let actual_cost = if assignment.actual_cost != 0.0 {
                assignment.actual_cost
            } else {
                let per_use = match resource.kind {
                    ResourceKind::Cost => 0.0,
                    _ => resource.cost_per_use.min(cost),
                };
                let started = per_use * if done > 0.0 { 1.0 } else { 0.0 };
                started + (cost - per_use) * done
            };
            let (start, finish) = laid_out
                .and_then(|a| {
                    let curve = if a.work.total() > 0.0 { &a.work } else { &a.cost };
                    let first = curve.entries.iter().find(|e| e.value > 0.0)?.start;
                    let last = curve.entries.iter().rev().find(|e| e.value > 0.0)?.start;
                    Some((first, last))
                })
                .map_or((task.scheduled.start, task.scheduled.finish), |(first, last)| {
                    (day_start(project, task.scheduled.start, first), day_end(project, task.scheduled.finish, last))
                });
            Some(AssignmentLine {
                task_row: row,
                resource_row,
                resource: resource.name.clone(),
                kind: resource.kind,
                units: assignment.units,
                work,
                overtime: assignment.overtime_work_minutes,
                actual_work,
                remaining_work: (work - actual_work).max(0),
                cost,
                actual_cost,
                remaining_cost: (cost - actual_cost).max(0.0),
                leveling_delay: aop_core::leveling::assignment_delay(task, assignment.resource),
                delay: assignment.delay_minutes,
                start,
                finish,
            })
        })
        .collect()
}

/// When work on `day` begins: the task's start on its first day, the start
/// of the working day otherwise.
fn day_start(project: &Project, task_start: NaiveDateTime, day: NaiveDate) -> NaiveDateTime {
    if day == task_start.date() {
        return task_start;
    }
    project.calendar.next_working_instant(midnight(day))
}

fn midnight(day: NaiveDate) -> NaiveDateTime {
    day.and_hms_opt(0, 0, 0).unwrap_or_default()
}

/// When work on `day` ends: the task's finish on its last day, the end of
/// the working day otherwise.
fn day_end(project: &Project, task_finish: NaiveDateTime, day: NaiveDate) -> NaiveDateTime {
    if day == task_finish.date() {
        return task_finish;
    }
    project.calendar.prev_working_instant(midnight(day.succ_opt().unwrap_or(day)))
}

/// Every assignment of one resource, in task order: the Resource Form's
/// table. Summaries carry no assignments of their own to list.
pub fn resource_assignments(project: &Project, sheet: &CostSheet, resource_row: usize) -> Vec<AssignmentLine> {
    let Some(id) = project.resources.get(resource_row).map(|r| r.id) else {
        return Vec::new();
    };
    project
        .tasks
        .iter()
        .enumerate()
        .filter(|(row, task)| !project.is_summary(*row) && task.assignments.iter().any(|a| a.resource == id))
        .flat_map(|(row, _)| task_assignments(project, sheet, row))
        .filter(|line| line.resource_row == resource_row)
        .collect()
}

/// One link in a predecessor or successor table: the task at the other end,
/// by its ID (row) and name, and the link's type and lag as the
/// Predecessors column writes them.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkLine {
    pub row: usize,
    pub name: String,
    pub kind: LinkType,
    pub lag: String,
}

/// The links into a task (`Side::Predecessors`) or out of it.
pub fn link_lines(project: &Project, id: TaskId, side: Side) -> Vec<LinkLine> {
    let links = match side {
        Side::Predecessors => project.predecessors_of(id),
        Side::Successors => project.successors_of(id),
    };
    links
        .iter()
        .filter_map(|link| {
            let other = match side {
                Side::Predecessors => link.predecessor,
                Side::Successors => link.successor,
            };
            let row = project.index_of(other)?;
            Some(LinkLine {
                row,
                name: project.tasks[row].name.clone(),
                kind: link.kind,
                lag: if link.lag_minutes == 0 {
                    String::new()
                } else {
                    format_lag(link.lag_minutes, link.lag_format)
                },
            })
        })
        .collect()
}

/// Which end of a task's links a table lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    Predecessors,
    Successors,
}

/// Rows of a resources table (name, units) as the Resource Names column
/// writes them, so the column's own parser applies the form's edits.
pub fn resources_text(rows: &[(String, String)]) -> String {
    rows.iter()
        .filter(|(name, _)| !name.trim().is_empty())
        .map(|(name, units)| {
            let name = name.trim();
            match parse_percent(units) {
                Some(percent) if (percent - 100.0).abs() > f64::EPSILON => format!("{name}[{percent:.0}%]"),
                _ => name.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// Rows of a link table (ID, type, lag) as the Predecessors and Successors
/// columns write them: the ID, then the type and lag only when either says
/// more than a plain finish-to-start does.
pub fn links_text(rows: &[(String, String, String)]) -> String {
    rows.iter()
        .filter_map(|(id, kind, lag)| {
            let id: usize = id.trim().parse().ok()?;
            let kind = LinkType::parse(kind).unwrap_or(LinkType::FS);
            let lag = lag.trim();
            let lagged = !lag.is_empty() && aop_core::duration::parse_lag(lag).is_some_and(|(m, _)| m != 0);
            let mut text = id.to_string();
            if kind != LinkType::FS || lagged {
                text.push_str(kind.code());
            }
            if lagged {
                if !lag.starts_with(['+', '-']) {
                    text.push('+');
                }
                text.push_str(lag);
            }
            Some(text)
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// A percentage as typed: `50`, `50%`, ` 50 % `.
fn parse_percent(text: &str) -> Option<f64> {
    text.trim().trim_end_matches('%').trim().parse::<f64>().ok().filter(|p| p.is_finite() && *p >= 0.0)
}

/// A money amount as typed, with or without a currency sign or separators.
fn parse_money(text: &str) -> Option<f64> {
    let cleaned: String = text.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    cleaned.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// The row a Previous or Next button moves to, in the order the rows are
/// listed: the next or previous one, or the first when nothing is current.
/// `None` at either end, where Project's buttons do nothing.
pub fn step(order: &[usize], at: Option<usize>, forward: bool) -> Option<usize> {
    match at.and_then(|at| order.iter().position(|&row| row == at)) {
        None => order.first().copied(),
        Some(position) if forward => order.get(position + 1).copied(),
        Some(position) => position.checked_sub(1).and_then(|back| order.get(back)).copied(),
    }
}

// ---- the form's fields ---------------------------------------------------

/// A field of a form, as the form keeps its draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Name,
    Duration,
    Start,
    Finish,
    Percent,
    EffortDriven,
    Mode,
    TaskType,
    Constraint,
    ConstraintDate,
    Priority,
    Notes,
    Initials,
    MaxUnits,
    Group,
    Code,
    StandardRate,
    OvertimeRate,
    CostPerUse,
    AccrueAt,
    Calendar,
    ResourceName(usize),
    Units(usize),
    LinkRow(Side, usize),
    LinkType(Side, usize),
    LinkLag(Side, usize),
}

impl Key {
    /// Fields chosen from a list or a box rather than typed.
    fn is_choice(self) -> bool {
        matches!(
            self,
            Key::EffortDriven | Key::Mode | Key::TaskType | Key::Constraint | Key::AccrueAt | Key::Calendar
        )
    }
}

type Values = BTreeMap<Key, String>;

/// Which dates the Task Details Form shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DateSet {
    Current,
    Baseline,
    Actual,
}

/// The table a pair of side-by-side tables is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Table {
    Resources,
    Links(Side),
}

/// What the form is showing, so a different one loads fresh fields.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Subject {
    Task { id: TaskId, kind: TaskFormKind, details: TaskDetails },
    Resource { id: ResourceId, kind: ResourceFormKind, details: ResourceDetails },
}

/// The form's values as the plan has them.
fn task_values(s: &AppState, row: usize, kind: TaskFormKind, details: TaskDetails) -> Values {
    let mut values = Values::new();
    let Some(task) = s.project.tasks.get(row) else {
        return values;
    };
    values.insert(Key::Name, s.current_cell_text(row, Column::Name));
    if kind != TaskFormKind::Name {
        values.insert(Key::Duration, s.current_cell_text(row, Column::Duration));
        values.insert(Key::Start, s.current_cell_text(row, Column::Start));
        values.insert(Key::Finish, s.current_cell_text(row, Column::Finish));
        values.insert(Key::Percent, format!("{}%", task.percent_complete));
        values.insert(Key::EffortDriven, flag(task.effort_driven));
        values.insert(Key::Mode, mode_value(task.mode).into());
        values.insert(Key::TaskType, index_of(&TaskType::ALL, task.task_type));
    }
    if kind == TaskFormKind::Details {
        values.insert(Key::Constraint, index_of(&ConstraintType::ALL, task.constraint));
        values.insert(
            Key::ConstraintDate,
            task.constraint_date.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default(),
        );
        values.insert(Key::Priority, task.priority.to_string());
    }
    if let Some((left, right)) = details.tables() {
        for table in [left, right] {
            match table {
                Table::Resources => {
                    let lines: Vec<(String, f64)> = task
                        .assignments
                        .iter()
                        .filter_map(|a| s.project.resource(a.resource).map(|r| (r.name.clone(), a.units)))
                        .collect();
                    // One blank row past the last, where Project lets a new
                    // one be typed.
                    for (at, (name, units)) in lines.iter().enumerate() {
                        values.insert(Key::ResourceName(at), name.clone());
                        values.insert(Key::Units(at), format!("{:.0}%", units * 100.0));
                    }
                    values.insert(Key::ResourceName(lines.len()), String::new());
                    values.insert(Key::Units(lines.len()), String::new());
                }
                Table::Links(side) => {
                    let lines = link_lines(&s.project, task.id, side);
                    for (at, line) in lines.iter().enumerate() {
                        values.insert(Key::LinkRow(side, at), (line.row + 1).to_string());
                        values.insert(Key::LinkType(side, at), line.kind.code().into());
                        values.insert(Key::LinkLag(side, at), line.lag.clone());
                    }
                    values.insert(Key::LinkRow(side, lines.len()), String::new());
                    values.insert(Key::LinkType(side, lines.len()), String::new());
                    values.insert(Key::LinkLag(side, lines.len()), String::new());
                }
            }
        }
    }
    if details == TaskDetails::Notes {
        values.insert(Key::Notes, task.notes.clone());
    }
    values
}

fn resource_values(s: &AppState, index: usize, kind: ResourceFormKind, details: ResourceDetails) -> Values {
    let mut values = Values::new();
    let Some(resource) = s.project.resources.get(index) else {
        return values;
    };
    values.insert(Key::Name, resource.name.clone());
    if kind == ResourceFormKind::Form {
        values.insert(Key::Initials, resource.initials.clone());
        values.insert(Key::MaxUnits, format!("{:.0}%", resource.max_units * 100.0));
        values.insert(Key::Group, resource.group.clone());
        values.insert(Key::Code, resource.code.clone());
        values.insert(Key::StandardRate, format!("{:.2}", resource.standard_rate));
        values.insert(Key::OvertimeRate, format!("{:.2}", resource.overtime_rate));
        values.insert(Key::CostPerUse, format!("{:.2}", resource.cost_per_use));
        values.insert(Key::AccrueAt, index_of(&AccrueAt::ALL, resource.accrue_at));
        values.insert(Key::Calendar, resource.base_calendar.clone());
    }
    if details == ResourceDetails::Notes {
        values.insert(Key::Notes, resource.notes.clone());
    }
    values
}

fn flag(on: bool) -> String {
    if on { "1" } else { "0" }.into()
}

fn mode_value(mode: TaskMode) -> &'static str {
    match mode {
        TaskMode::Manual => "Manual",
        TaskMode::Auto => "Auto",
    }
}

fn index_of<T: PartialEq>(all: &[T], value: T) -> String {
    all.iter().position(|v| *v == value).unwrap_or(0).to_string()
}

fn pick<T: Copy>(all: &[T], value: Option<&String>) -> Option<T> {
    all.get(value?.parse::<usize>().ok()?).copied()
}

/// A typed date, at the time of day Project gives a constraint of its kind:
/// the start of the working day for a start constraint, the end of it for a
/// finish constraint.
fn constraint_date(text: &str, kind: ConstraintType) -> Option<NaiveDateTime> {
    let date = NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok()?;
    let finish = matches!(
        kind,
        ConstraintType::FinishNoEarlierThan | ConstraintType::FinishNoLaterThan | ConstraintType::MustFinishOn
    );
    date.and_hms_opt(if finish { 17 } else { 8 }, 0, 0)
}

/// Apply a task form's edits: every field whose draft differs from what was
/// loaded, through the command the table would use where there is one.
fn apply_task(s: &mut AppState, row: usize, seed: &Values, draft: &Values) {
    let changed = |key: Key| draft.get(&key) != seed.get(&key);
    let text = |key: Key| draft.get(&key).cloned().unwrap_or_default();

    for (key, column) in [
        (Key::Name, Column::Name),
        (Key::Duration, Column::Duration),
        (Key::Start, Column::Start),
        (Key::Finish, Column::Finish),
    ] {
        if changed(key) {
            s.commit_cell(row, column, &text(key));
        }
    }

    // The scripted commands for these act on the selection, so they are used
    // when the form's task is the selection; a form following another pane
    // (the tasks of a resource) changes its own task directly.
    let alone = s.selection == [row];
    let percent = changed(Key::Percent).then(|| parse_percent(&text(Key::Percent))).flatten();
    let mode = changed(Key::Mode).then(|| if text(Key::Mode) == "Manual" { TaskMode::Manual } else { TaskMode::Auto });
    if alone {
        if let Some(percent) = percent {
            s.set_percent_complete(percent.round().min(100.0) as u8);
        }
        if let Some(mode) = mode {
            s.set_task_mode(mode);
        }
    }

    let direct = [Key::EffortDriven, Key::TaskType, Key::Constraint, Key::ConstraintDate, Key::Priority, Key::Notes]
        .into_iter()
        .any(&changed)
        || (!alone && (percent.is_some() || mode.is_some()));
    if direct {
        s.checkpoint_unscripted();
        let Some(task) = s.project.tasks.get_mut(row) else {
            return;
        };
        if !alone {
            if let Some(percent) = percent {
                task.percent_complete = percent.round().min(100.0) as u8;
            }
            if let Some(mode) = mode {
                task.manual_start = match mode {
                    TaskMode::Manual => Some(task.scheduled.start),
                    TaskMode::Auto => None,
                };
                task.mode = mode;
            }
        }
        if changed(Key::EffortDriven) {
            task.effort_driven = text(Key::EffortDriven) == "1";
        }
        if let Some(kind) = pick(&TaskType::ALL, draft.get(&Key::TaskType)).filter(|_| changed(Key::TaskType)) {
            task.task_type = kind;
        }
        if changed(Key::Constraint) || changed(Key::ConstraintDate) {
            let kind = pick(&ConstraintType::ALL, draft.get(&Key::Constraint)).unwrap_or(task.constraint);
            // Project fills a date the constraint needs from the task's
            // current dates when none is typed, and clears it for the two
            // constraints that take none.
            task.constraint_date = if kind.needs_date() {
                constraint_date(&text(Key::ConstraintDate), kind).or(Some(match kind {
                    ConstraintType::FinishNoEarlierThan | ConstraintType::FinishNoLaterThan | ConstraintType::MustFinishOn => {
                        task.scheduled.finish
                    }
                    _ => task.scheduled.start,
                }))
            } else {
                None
            };
            task.constraint = kind;
        }
        if changed(Key::Priority)
            && let Ok(priority) = text(Key::Priority).trim().parse::<u16>()
        {
            task.priority = priority.min(aop_core::MAX_PRIORITY);
        }
        if changed(Key::Notes) {
            task.notes = text(Key::Notes);
        }
        s.status = format!("Changed {} in the form", task.name);
        s.reschedule();
        s.dirty = true;
    }

    apply_resources(s, row, seed, draft);
    for side in [Side::Predecessors, Side::Successors] {
        let rows = |values: &Values| -> Vec<(String, String, String)> {
            (0..)
                .map_while(|at| {
                    let id = values.get(&Key::LinkRow(side, at))?;
                    let kind = values.get(&Key::LinkType(side, at)).cloned().unwrap_or_default();
                    let lag = values.get(&Key::LinkLag(side, at)).cloned().unwrap_or_default();
                    Some((id.clone(), kind, lag))
                })
                .collect()
        };
        let (before, after) = (rows(seed), rows(draft));
        if before != after {
            let column = match side {
                Side::Predecessors => Column::Predecessors,
                Side::Successors => Column::Successors,
            };
            s.commit_cell(row, column, &links_text(&after));
        }
    }
}

/// Apply a task form's resource table. A change of units alone keeps every
/// assignment as it is (its work, contour and rates) and changes the units;
/// anything else is the Resource Names column's edit, which books, unbooks
/// and creates resources the way typing in that column does.
fn apply_resources(s: &mut AppState, row: usize, seed: &Values, draft: &Values) {
    let rows = |values: &Values| -> Vec<(String, String)> {
        (0..)
            .map_while(|at| {
                let name = values.get(&Key::ResourceName(at))?;
                Some((name.clone(), values.get(&Key::Units(at)).cloned().unwrap_or_default()))
            })
            .collect()
    };
    let (before, after) = (rows(seed), rows(draft));
    if before == after {
        return;
    }
    let names = |rows: &[(String, String)]| -> Vec<String> {
        rows.iter().map(|(name, _)| name.trim().to_lowercase()).filter(|name| !name.is_empty()).collect()
    };
    if names(&before) == names(&after) {
        for ((name, was), (_, units)) in before.iter().zip(&after) {
            if was != units
                && let Some(percent) = parse_percent(units)
            {
                s.set_assignment_units(row, name.trim(), percent / 100.0);
            }
        }
    } else {
        s.commit_cell(row, Column::Resources, &resources_text(&after));
    }
}

/// Apply a resource form's edits, the Resource Sheet's own commands for the
/// fields it edits and a recorded change for the rest.
fn apply_resource(s: &mut AppState, index: usize, seed: &Values, draft: &Values) {
    let changed = |key: Key| draft.get(&key) != seed.get(&key);
    let text = |key: Key| draft.get(&key).cloned().unwrap_or_default();
    for (key, field) in [
        (Key::Name, "name"),
        (Key::Initials, "initials"),
        (Key::Group, "group"),
        (Key::MaxUnits, "max"),
        (Key::StandardRate, "rate"),
    ] {
        if changed(key) {
            s.commit_resource_cell(index, field, &text(key));
        }
    }
    let direct = [Key::Code, Key::OvertimeRate, Key::CostPerUse, Key::AccrueAt, Key::Calendar, Key::Notes]
        .into_iter()
        .any(&changed);
    if !direct {
        return;
    }
    s.checkpoint_unscripted();
    let Some(resource) = s.project.resources.get_mut(index) else {
        return;
    };
    if changed(Key::Code) {
        resource.code = text(Key::Code).trim().to_string();
    }
    if changed(Key::OvertimeRate)
        && let Some(rate) = parse_money(&text(Key::OvertimeRate))
    {
        resource.overtime_rate = rate.max(0.0);
    }
    if changed(Key::CostPerUse)
        && let Some(cost) = parse_money(&text(Key::CostPerUse))
    {
        resource.cost_per_use = cost.max(0.0);
    }
    if let Some(accrue) = pick(&AccrueAt::ALL, draft.get(&Key::AccrueAt)).filter(|_| changed(Key::AccrueAt)) {
        resource.accrue_at = accrue;
    }
    if changed(Key::Calendar) {
        resource.base_calendar = text(Key::Calendar);
    }
    if changed(Key::Notes) {
        resource.notes = text(Key::Notes);
    }
    s.status = format!("Changed {} in the form", resource.name);
    s.reschedule();
    s.dirty = true;
}

// ---- the view ------------------------------------------------------------

/// A form: filling the frame as the Task Form or Resource Form view, or in
/// the Details pane below another view.
pub struct FormsView {
    shared: Shared,
    /// In the Details pane, following the view above it.
    below: bool,
    /// Which of several items the form is on, when it steps through a list
    /// the other pane gives it (the tasks of the selected resource, the
    /// resources of the selected task) rather than through the selection.
    cursor: usize,
    /// The Task Details Form's Current, Baseline or Actual dates.
    dates: DateSet,
    /// What is loaded and the plan's values it loaded.
    loaded: Option<(Subject, Values)>,
    inputs: BTreeMap<Key, Entity<TextInput>>,
    choices: Values,
    /// Whether anything was changed since it was loaded, which holds the
    /// draft against the plan changing underneath.
    edited: bool,
    fields: Vec<Subscription>,
    _observer: Subscription,
}

/// The item a form is on, and where it is in what it steps through.
struct Current {
    subject: Option<Subject>,
    row: Option<usize>,
    /// "2 of 5" when stepping through a list the other pane gives.
    place: Option<(usize, usize)>,
    /// Whether that list is what Previous and Next step through.
    listed: bool,
}

impl FormsView {
    /// The form that fills the frame, for the Task Form and Resource Form
    /// views.
    pub fn new(shared: &Shared, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::make(shared, false, cx)
    }

    /// The form in the Details pane.
    pub fn below(shared: &Shared, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::make(shared, true, cx)
    }

    fn make(shared: &Shared, below: bool, cx: &mut Context<Self>) -> Self {
        Self {
            shared: shared.clone(),
            below,
            cursor: 0,
            dates: DateSet::Current,
            loaded: None,
            inputs: BTreeMap::new(),
            choices: Values::new(),
            edited: false,
            fields: Vec::new(),
            _observer: cx.observe(&shared.state, |_, _, cx| cx.notify()),
        }
    }

    /// Whether this form is a resource form.
    fn for_resources(&self, view: ViewKind) -> Option<bool> {
        if self.below {
            match details().lower? {
                Lower::TaskForm => Some(false),
                Lower::ResourceForm => Some(true),
                _ => None,
            }
        } else {
            Some(matches!(view, ViewKind::ResourceForm | ViewKind::ResourceAllocation))
        }
    }

    /// What the form is on. A form follows the selection of a view of its
    /// own kind above it; under a view of the other kind it steps through
    /// what that view's selection has: a resource's tasks, a task's
    /// resources.
    fn current(&self, s: &AppState, resources: bool) -> Current {
        let d = details();
        let listed = self.below && resources != is_resource_view(s.view);
        if resources {
            let (index, place) = if listed {
                let assigned: Vec<usize> = s
                    .primary()
                    .and_then(|row| s.project.tasks.get(row))
                    .map(|task| {
                        task.assignments
                            .iter()
                            .filter_map(|a| s.project.resources.iter().position(|r| r.id == a.resource))
                            .collect()
                    })
                    .unwrap_or_default();
                let at = self.cursor.min(assigned.len().saturating_sub(1));
                (assigned.get(at).copied(), (!assigned.is_empty()).then_some((at + 1, assigned.len())))
            } else {
                let count = s.project.resources.len();
                (s.selected_resource.filter(|&i| i < count).or((count > 0).then_some(0)), None)
            };
            let subject = index.map(|i| Subject::Resource {
                id: s.project.resources[i].id,
                kind: d.resource_form,
                details: d.resource_details,
            });
            Current { subject, row: index, place, listed }
        } else {
            let (row, place) = if listed {
                let resource = s
                    .selected_resource
                    .filter(|&i| i < s.project.resources.len())
                    .or((!s.project.resources.is_empty()).then_some(0))
                    .map(|i| s.project.resources[i].id);
                let rows: Vec<usize> = resource
                    .map(|id| {
                        (0..s.project.tasks.len())
                            .filter(|&row| {
                                !s.project.is_summary(row)
                                    && s.project.tasks[row].assignments.iter().any(|a| a.resource == id)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let at = self.cursor.min(rows.len().saturating_sub(1));
                (rows.get(at).copied(), (!rows.is_empty()).then_some((at + 1, rows.len())))
            } else {
                let count = s.project.tasks.len();
                (s.primary().filter(|&row| row < count).or_else(|| s.visible_rows().first().copied()), None)
            };
            let subject = row.map(|row| Subject::Task {
                id: s.project.tasks[row].id,
                kind: d.task_form,
                details: d.task_details,
            });
            Current { subject, row, place, listed }
        }
    }

    /// Load fresh fields for what the form is on.
    fn load(&mut self, subject: Subject, values: Values, cx: &mut Context<Self>) {
        self.inputs.clear();
        self.fields.clear();
        self.choices.clear();
        for (key, value) in &values {
            if key.is_choice() {
                self.choices.insert(*key, value.clone());
                continue;
            }
            let multi = *key == Key::Notes;
            let value = value.clone();
            let input = cx.new(|cx| {
                let mut input = if multi { TextInput::multi_line("", cx) } else { TextInput::new("", cx) };
                input.set_text(value, cx);
                input
            });
            self.fields.push(cx.subscribe(&input, |this, _, event: &TextInputEvent, cx| match event {
                TextInputEvent::Changed => this.edited = true,
                TextInputEvent::Submit => this.apply(cx),
                TextInputEvent::Cancel => this.revert(cx),
                TextInputEvent::Leave(_)
                | TextInputEvent::SubmitBack
                | TextInputEvent::SubmitEverywhere
                | TextInputEvent::Tab { .. } => {}
            }));
            self.inputs.insert(*key, input);
        }
        self.loaded = Some((subject, values));
        self.edited = false;
    }

    fn draft(&self, cx: &gpui::App) -> Values {
        let mut draft = self.choices.clone();
        for (key, input) in &self.inputs {
            draft.insert(*key, input.read(cx).text().to_string());
        }
        draft
    }

    /// OK: apply what was changed, as one step.
    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some((subject, seed)) = self.loaded.clone() else {
            return;
        };
        let draft = self.draft(cx);
        self.edited = false;
        self.loaded = None;
        cx.notify();
        if draft == seed {
            return;
        }
        self.shared.state.edit(cx, |s| match subject {
            Subject::Task { id, .. } => {
                if let Some(row) = s.project.index_of(id) {
                    apply_task(s, row, &seed, &draft);
                }
            }
            Subject::Resource { id, .. } => {
                if let Some(index) = s.project.resources.iter().position(|r| r.id == id) {
                    apply_resource(s, index, &seed, &draft);
                }
            }
        });
    }

    /// Cancel: the plan's values back in every field.
    fn revert(&mut self, cx: &mut Context<Self>) {
        self.loaded = None;
        self.edited = false;
        cx.notify();
    }

    fn choose(&mut self, key: Key, value: &str, cx: &mut Context<Self>) {
        self.choices.insert(key, value.to_string());
        self.edited = true;
        cx.notify();
    }

    /// Previous and Next. Like Project's, they apply the form's changes
    /// before moving.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.apply(cx);
        let state = self.shared.state.clone();
        let Some(resources) = self.for_resources(state.read(cx).view) else {
            return;
        };
        let current = self.current(state.read(cx), resources);
        if current.listed {
            let (at, count) = current.place.unwrap_or((1, 0));
            let next = if forward { at } else { at.saturating_sub(2) };
            if next < count {
                self.cursor = next;
            }
            cx.notify();
            return;
        }
        state.edit(cx, |s| {
            if resources {
                let order: Vec<usize> = (0..s.project.resources.len()).collect();
                if let Some(next) = step(&order, current.row, forward) {
                    s.selected_resource = Some(next);
                }
            } else if let Some(next) = step(&s.visible_rows(), current.row, forward) {
                s.select(next);
            }
        });
    }

    fn input(&self, key: Key) -> AnyElement {
        match self.inputs.get(&key) {
            Some(input) => input.clone().into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn select(&self, key: Key, id: &'static str, options: Vec<Choice>, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let value = self.choices.get(&key).cloned().unwrap_or_default();
        let form = cx.entity().downgrade();
        Select::new(id, value, options)
            .width(width)
            .on_change(move |value, _, cx| {
                let _ = form.update(cx, |form, cx| form.choose(key, value, cx));
            })
            .into_any_element()
    }
}

/// A label and its control, as a form sets them out across a line.
fn field(label: &str, width: f32, control: AnyElement, c: Colours) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(div().flex_none().text_color(c.ink_soft).whitespace_nowrap().child(label.to_string()))
        .child(div().w(px(width)).flex_none().child(control))
}

/// A line of fields, wrapping when the pane is narrow.
fn line() -> gpui::Div {
    div().flex().flex_wrap().items_center().gap_x(px(16.0)).gap_y(px(6.0))
}

fn text_cell(text: impl Into<SharedString>, width: f32, c: Colours) -> AnyElement {
    div()
        .w(px(width))
        .flex_none()
        .px(px(4.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_color(c.ink)
        .child(text.into())
        .into_any_element()
}

/// A table of the form: titles over rows, every cell a fixed width.
fn table(titles: &[(&str, f32)], rows: Vec<Vec<AnyElement>>, c: Colours) -> gpui::Div {
    let head = div().flex().h(px(22.0)).items_center().bg(c.surface_2).border_b_1().border_color(c.line).children(
        titles.iter().map(|(title, width)| {
            div()
                .w(px(*width))
                .flex_none()
                .px(px(4.0))
                .text_color(c.ink_soft)
                .whitespace_nowrap()
                .overflow_hidden()
                .child(title.to_string())
        }),
    );
    div()
        .flex()
        .flex_col()
        .border_1()
        .border_color(c.line)
        .rounded(px(4.0))
        .overflow_hidden()
        .child(head)
        .children(rows.into_iter().map(|cells| {
            div().flex().items_center().min_h(px(24.0)).border_b_1().border_color(c.line_soft).children(cells)
        }))
}

fn money(project: &Project, value: f64) -> String {
    format!("{}{value:.2}", project.currency_symbol)
}

fn when(at: NaiveDateTime) -> String {
    at.format("%a %Y-%m-%d").to_string()
}

/// What a task form shows that is not one of its fields.
struct TaskInfo {
    baseline: Option<(NaiveDateTime, NaiveDateTime)>,
    actual: (Option<NaiveDateTime>, Option<NaiveDateTime>),
    wbs: String,
}

impl TaskInfo {
    fn of(s: &AppState, row: usize) -> Self {
        let task = &s.project.tasks[row];
        Self {
            baseline: task.baselines[0].as_ref().map(|b| (b.start, b.finish)),
            actual: (task.actual_start, task.actual_finish),
            // A plan with no WBS codes of its own shows the outline position
            // Project derives one from.
            wbs: if task.wbs_code.is_empty() { (row + 1).to_string() } else { task.wbs_code.clone() },
        }
    }
}

impl FormsView {
    /// The fields above the tables of a task form.
    fn task_fields(&self, info: &TaskInfo, kind: TaskFormKind, c: Colours, cx: &mut Context<Self>) -> gpui::Div {
        let mut top = div().flex().flex_col().gap(px(6.0)).child(
            line().child(field("Name", 260.0, self.input(Key::Name), c)).when(kind != TaskFormKind::Name, |l| {
                let effort = self.choices.get(&Key::EffortDriven).is_some_and(|v| v == "1");
                let form = cx.entity().downgrade();
                l.child(field("Duration", 90.0, self.input(Key::Duration), c)).child(
                    Checkbox::new("form-effort", effort).label("Effort driven").on_toggle(move |on, _, cx| {
                        let _ = form.update(cx, |form, cx| form.choose(Key::EffortDriven, &flag(on), cx));
                    }),
                )
            }),
        );
        if kind == TaskFormKind::Name {
            return top;
        }
        let mode = self.select(
            Key::Mode,
            "form-mode",
            vec![Choice::new("Manual", TaskMode::Manual.label()), Choice::new("Auto", TaskMode::Auto.label())],
            170.0,
            cx,
        );
        let task_type = self.select(
            Key::TaskType,
            "form-type",
            TaskType::ALL.iter().enumerate().map(|(i, t)| Choice::new(i.to_string(), t.label())).collect(),
            130.0,
            cx,
        );
        let (start, finish): (AnyElement, AnyElement) = match self.dates {
            DateSet::Current => (self.input(Key::Start), self.input(Key::Finish)),
            DateSet::Baseline => (
                text_cell(info.baseline.map_or("NA".into(), |(start, _)| when(start)), 120.0, c),
                text_cell(info.baseline.map_or("NA".into(), |(_, finish)| when(finish)), 120.0, c),
            ),
            DateSet::Actual => (
                text_cell(info.actual.0.map_or("NA".into(), when), 120.0, c),
                text_cell(info.actual.1.map_or("NA".into(), when), 120.0, c),
            ),
        };
        let mut dates = line().child(field("Start", 120.0, start, c)).child(field("Finish", 120.0, finish, c));
        if kind == TaskFormKind::Details {
            let form = cx.entity().downgrade();
            let set = Select::new(
                "form-dates",
                match self.dates {
                    DateSet::Current => "current",
                    DateSet::Baseline => "baseline",
                    DateSet::Actual => "actual",
                },
                vec![Choice::new("current", "Current"), Choice::new("baseline", "Baseline"), Choice::new("actual", "Actual")],
            )
            .width(110.0)
            .on_change(move |value, _, cx| {
                let _ = form.update(cx, |form, cx| {
                    form.dates = match value {
                        "baseline" => DateSet::Baseline,
                        "actual" => DateSet::Actual,
                        _ => DateSet::Current,
                    };
                    cx.notify();
                });
            });
            dates = dates.child(set);
        }
        top = top
            .child(dates.child(field("Task type", 130.0, task_type, c)).child(field("% Complete", 60.0, self.input(Key::Percent), c)))
            .child(line().child(mode));
        if kind == TaskFormKind::Details {
            let constraint = self.select(
                Key::Constraint,
                "form-constraint",
                ConstraintType::ALL.iter().enumerate().map(|(i, k)| Choice::new(i.to_string(), k.label())).collect(),
                190.0,
                cx,
            );
            top = top.child(
                line()
                    .child(field("Constraint", 190.0, constraint, c))
                    .child(field("Date", 110.0, self.input(Key::ConstraintDate), c))
                    .child(field("Priority", 60.0, self.input(Key::Priority), c))
                    .child(field("WBS code", 90.0, text_cell(info.wbs.clone(), 90.0, c), c)),
            );
        }
        top
    }

    /// The tables (or notes) under a task form.
    fn task_tables(&self, s: &AppState, row: usize, details: TaskDetails, c: Colours) -> AnyElement {
        let project = &s.project;
        if let Some((left, right)) = details.tables() {
            return div()
                .flex()
                .flex_wrap()
                .gap(px(12.0))
                .child(self.edit_table(project, row, left, c))
                .child(self.edit_table(project, row, right, c))
                .into_any_element();
        }
        match details {
            TaskDetails::Notes => div().h(px(140.0)).child(self.input(Key::Notes)).into_any_element(),
            TaskDetails::Objects => objects(c),
            _ => {
                let sheet = CostSheet::build(project);
                let lines = task_assignments(project, &sheet, row);
                assignment_table(project, &lines, details_columns(details), false, c).into_any_element()
            }
        }
    }

    /// A resources or links table whose cells are fields.
    fn edit_table(&self, project: &Project, row: usize, table_kind: Table, c: Colours) -> gpui::Div {
        match table_kind {
            Table::Resources => {
                let lines: Vec<(usize, String)> = project.tasks[row]
                    .assignments
                    .iter()
                    .filter_map(|a| {
                        let at = project.resources.iter().position(|r| r.id == a.resource)?;
                        let work = match project.resources[at].kind {
                            ResourceKind::Work => format_work(a.work_over(project.tasks[row].duration_minutes)),
                            ResourceKind::Material => a.units.to_string(),
                            ResourceKind::Cost => String::new(),
                        };
                        Some((at, work))
                    })
                    .collect();
                let rows = (0..)
                    .take_while(|at| self.inputs.contains_key(&Key::ResourceName(*at)))
                    .map(|at| {
                        let (id, work) = lines
                            .get(at)
                            .map_or((String::new(), String::new()), |(index, work)| ((index + 1).to_string(), work.clone()));
                        vec![
                            text_cell(id, 36.0, c),
                            div().w(px(170.0)).flex_none().px(px(2.0)).child(self.input(Key::ResourceName(at))).into_any_element(),
                            div().w(px(70.0)).flex_none().px(px(2.0)).child(self.input(Key::Units(at))).into_any_element(),
                            text_cell(work, 70.0, c),
                        ]
                    })
                    .collect();
                table(&[("ID", 36.0), ("Resource Name", 170.0), ("Units", 70.0), ("Work", 70.0)], rows, c)
            }
            Table::Links(side) => {
                let lines = link_lines(project, project.tasks[row].id, side);
                let rows = (0..)
                    .take_while(|at| self.inputs.contains_key(&Key::LinkRow(side, *at)))
                    .map(|at| {
                        let name = lines.get(at).map(|l| l.name.clone()).unwrap_or_default();
                        vec![
                            div().w(px(50.0)).flex_none().px(px(2.0)).child(self.input(Key::LinkRow(side, at))).into_any_element(),
                            text_cell(name, 180.0, c),
                            div().w(px(50.0)).flex_none().px(px(2.0)).child(self.input(Key::LinkType(side, at))).into_any_element(),
                            div().w(px(80.0)).flex_none().px(px(2.0)).child(self.input(Key::LinkLag(side, at))).into_any_element(),
                        ]
                    })
                    .collect();
                let title = match side {
                    Side::Predecessors => "Predecessor Name",
                    Side::Successors => "Successor Name",
                };
                table(&[("ID", 50.0), (title, 180.0), ("Type", 50.0), ("Lag", 80.0)], rows, c)
            }
        }
    }

    /// The fields above the table of a resource form.
    fn resource_fields(&self, mut calendars: Vec<String>, kind: ResourceFormKind, c: Colours, cx: &mut Context<Self>) -> gpui::Div {
        let top = div().flex().flex_col().gap(px(6.0)).child(line().child(field("Name", 220.0, self.input(Key::Name), c)).when(
            kind == ResourceFormKind::Form,
            |l| {
                l.child(field("Initials", 60.0, self.input(Key::Initials), c))
                    .child(field("Max units", 70.0, self.input(Key::MaxUnits), c))
            },
        ));
        if kind == ResourceFormKind::Name {
            return top;
        }
        // The resource's own calendar stays on the list even when the plan
        // no longer has one of that name, so loading the form changes
        // nothing.
        if let Some(current) = self.choices.get(&Key::Calendar)
            && !calendars.contains(current)
        {
            calendars.insert(0, current.clone());
        }
        let calendar = self.select(
            Key::Calendar,
            "form-calendar",
            calendars.into_iter().map(|name| Choice::new(name.clone(), if name.is_empty() { "(Project calendar)".to_string() } else { name })).collect(),
            150.0,
            cx,
        );
        let accrue = self.select(
            Key::AccrueAt,
            "form-accrue",
            AccrueAt::ALL.iter().enumerate().map(|(i, a)| Choice::new(i.to_string(), a.label())).collect(),
            110.0,
            cx,
        );
        top.child(
            line()
                .child(field("Base cal", 150.0, calendar, c))
                .child(field("Group", 120.0, self.input(Key::Group), c))
                .child(field("Code", 80.0, self.input(Key::Code), c)),
        )
        .child(
            line()
                .child(field("Std rate", 80.0, self.input(Key::StandardRate), c))
                .child(field("Ovt rate", 80.0, self.input(Key::OvertimeRate), c))
                .child(field("Cost/use", 80.0, self.input(Key::CostPerUse), c))
                .child(field("Accrue at", 110.0, accrue, c)),
        )
    }

    fn resource_table(&self, s: &AppState, index: usize, details: ResourceDetails, c: Colours) -> AnyElement {
        let project = &s.project;
        let columns = match details {
            ResourceDetails::Notes => return div().h(px(140.0)).child(self.input(Key::Notes)).into_any_element(),
            ResourceDetails::Objects => return objects(c),
            ResourceDetails::Schedule => details_columns(TaskDetails::Schedule),
            ResourceDetails::Cost => details_columns(TaskDetails::Cost),
            ResourceDetails::Work => details_columns(TaskDetails::Work),
        };
        let sheet = CostSheet::build(project);
        let lines = resource_assignments(project, &sheet, index);
        assignment_table(project, &lines, columns, true, c).into_any_element()
    }

    /// The strip along the top: which form, which tables, where in the list,
    /// and the buttons.
    fn header(&self, resources: bool, current: &Current, c: Colours, cx: &mut Context<Self>) -> gpui::Div {
        let d = details();
        let state = self.shared.state.clone();
        let (kind, tables): (AnyElement, AnyElement) = if resources {
            let to_kind = state.clone();
            let to_details = state.clone();
            (
                Select::new(
                    "form-kind",
                    d.resource_form.label(),
                    ResourceFormKind::ALL.iter().map(|k| Choice::plain(k.label())).collect(),
                )
                .width(170.0)
                .on_change(move |value, _, cx| {
                    let kind = ResourceFormKind::ALL.into_iter().find(|k| k.label() == value);
                    choose(&to_kind, |d| d.resource_form = kind.unwrap_or(d.resource_form), cx);
                })
                .into_any_element(),
                Select::new(
                    "form-details",
                    d.resource_details.label(),
                    ResourceDetails::ALL.iter().map(|k| Choice::plain(k.label())).collect(),
                )
                .width(120.0)
                .on_change(move |value, _, cx| {
                    let pick = ResourceDetails::ALL.into_iter().find(|k| k.label() == value);
                    choose(&to_details, |d| d.resource_details = pick.unwrap_or(d.resource_details), cx);
                })
                .into_any_element(),
            )
        } else {
            let to_kind = state.clone();
            let to_details = state.clone();
            (
                Select::new("form-kind", d.task_form.label(), TaskFormKind::ALL.iter().map(|k| Choice::plain(k.label())).collect())
                    .width(170.0)
                    .on_change(move |value, _, cx| {
                        let kind = TaskFormKind::ALL.into_iter().find(|k| k.label() == value);
                        choose(&to_kind, |d| d.task_form = kind.unwrap_or(d.task_form), cx);
                    })
                    .into_any_element(),
                Select::new(
                    "form-details",
                    d.task_details.label(),
                    TaskDetails::ALL.iter().map(|k| Choice::plain(k.label())).collect(),
                )
                .width(200.0)
                .on_change(move |value, _, cx| {
                    let pick = TaskDetails::ALL.into_iter().find(|k| k.label() == value);
                    choose(&to_details, |d| d.task_details = pick.unwrap_or(d.task_details), cx);
                })
                .into_any_element(),
            )
        };
        let place = current.place.map(|(at, of)| format!("{at} of {of}")).unwrap_or_default();
        let has = current.subject.is_some();
        let (back, ahead, ok, cancel) = {
            let form = cx.entity().downgrade();
            let step_to = |forward: bool, form: WeakEntity<Self>| {
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    let _ = form.update(cx, |form, cx| form.step(forward, cx));
                }
            };
            let ok_form = form.clone();
            let cancel_form = form.clone();
            (
                Button::new("form-previous", "Previous").disabled(!has).on_click(step_to(false, form.clone())),
                Button::new("form-next", "Next").disabled(!has).on_click(step_to(true, form)),
                Button::new("form-ok", "OK").primary().disabled(!has).on_click(move |_, _, cx| {
                    let _ = ok_form.update(cx, |form, cx| form.apply(cx));
                }),
                Button::new("form-cancel", "Cancel").disabled(!has).on_click(move |_, _, cx| {
                    let _ = cancel_form.update(cx, |form, cx| form.revert(cx));
                }),
            )
        };
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(c.line)
            .bg(c.surface_2)
            .child(kind)
            .child(tables)
            .child(div().flex_1())
            .when(!place.is_empty(), |strip| strip.child(div().text_color(c.ink_faint).child(place)))
            .when(self.edited, |strip| strip.child(div().text_color(c.ink_faint).child("Changed")))
            .child(back)
            .child(ahead)
            .child(ok)
            .child(cancel)
    }
}

/// Which assignment columns a table choice shows, Project's for each.
fn details_columns(details: TaskDetails) -> &'static [Col] {
    match details {
        TaskDetails::Schedule => &[Col::Work, Col::LevelingDelay, Col::Delay, Col::Start, Col::Finish],
        TaskDetails::Cost => &[Col::Cost, Col::BaselineCost, Col::ActualCost, Col::RemainingCost],
        _ => &[
            Col::Units,
            Col::Work,
            Col::Overtime,
            Col::BaselineWork,
            Col::ActualWork,
            Col::RemainingWork,
        ],
    }
}

/// A column of an assignment table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Units,
    Work,
    Overtime,
    BaselineWork,
    ActualWork,
    RemainingWork,
    Cost,
    BaselineCost,
    ActualCost,
    RemainingCost,
    LevelingDelay,
    Delay,
    Start,
    Finish,
}

impl Col {
    fn title(self) -> (&'static str, f32) {
        match self {
            Col::Units => ("Units", 60.0),
            Col::Work => ("Work", 70.0),
            Col::Overtime => ("Ovt. Work", 70.0),
            Col::BaselineWork => ("Baseline Work", 90.0),
            Col::ActualWork => ("Act. Work", 70.0),
            Col::RemainingWork => ("Rem. Work", 70.0),
            Col::Cost => ("Cost", 90.0),
            Col::BaselineCost => ("Baseline Cost", 90.0),
            Col::ActualCost => ("Act. Cost", 90.0),
            Col::RemainingCost => ("Rem. Cost", 90.0),
            Col::LevelingDelay => ("Leveling Delay", 90.0),
            Col::Delay => ("Delay", 70.0),
            Col::Start => ("Scheduled Start", 120.0),
            Col::Finish => ("Scheduled Finish", 120.0),
        }
    }

    /// The cell. Baselines are kept for tasks, not for each assignment, so an
    /// assignment's baseline columns stay empty rather than show a share
    /// the plan never saved.
    fn text(self, project: &Project, line: &AssignmentLine) -> String {
        match self {
            Col::Units => match line.kind {
                ResourceKind::Work => format!("{:.0}%", line.units * 100.0),
                ResourceKind::Material => line.units.to_string(),
                ResourceKind::Cost => String::new(),
            },
            Col::Work if line.kind == ResourceKind::Material => line.units.to_string(),
            Col::Work | Col::Overtime | Col::ActualWork | Col::RemainingWork if line.kind != ResourceKind::Work => {
                String::new()
            }
            Col::Work => format_work(line.work),
            Col::Overtime => format_work(line.overtime),
            Col::ActualWork => format_work(line.actual_work),
            Col::RemainingWork => format_work(line.remaining_work),
            Col::BaselineWork | Col::BaselineCost => String::new(),
            Col::Cost => money(project, line.cost),
            Col::ActualCost => money(project, line.actual_cost),
            Col::RemainingCost => money(project, line.remaining_cost),
            Col::LevelingDelay => format_lag(line.leveling_delay, LagFormat::Elapsed),
            Col::Delay => format_duration(line.delay),
            Col::Start => when(line.start),
            Col::Finish => when(line.finish),
        }
    }
}

/// A read-only table of assignments: by resource under a task form, by
/// project and task under a resource form.
fn assignment_table(project: &Project, lines: &[AssignmentLine], columns: &[Col], by_task: bool, c: Colours) -> gpui::Div {
    let mut titles: Vec<(&str, f32)> = if by_task {
        vec![("Project", 120.0), ("ID", 36.0), ("Task Name", 200.0)]
    } else {
        vec![("ID", 36.0), ("Resource Name", 170.0)]
    };
    titles.extend(columns.iter().map(|col| col.title()));
    let rows = lines
        .iter()
        .map(|line| {
            let mut cells = if by_task {
                vec![
                    text_cell(project.name.clone(), 120.0, c),
                    text_cell((line.task_row + 1).to_string(), 36.0, c),
                    text_cell(project.tasks[line.task_row].name.clone(), 200.0, c),
                ]
            } else {
                vec![text_cell((line.resource_row + 1).to_string(), 36.0, c), text_cell(line.resource.clone(), 170.0, c)]
            };
            cells.extend(columns.iter().map(|col| text_cell(col.text(project, line), col.title().1, c)));
            cells
        })
        .collect();
    table(&titles, rows, c)
}

/// Project's Objects choice shows the pictures and documents embedded in a
/// task or resource. A plan here embeds none, so it says so.
fn objects(c: Colours) -> AnyElement {
    div()
        .p(px(12.0))
        .text_color(c.ink_faint)
        .child("No objects are embedded. Link a document with a hyperlink instead.")
        .into_any_element()
}

impl Render for FormsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let state = self.shared.state.clone();
        let view = state.read(cx).view;
        let Some(resources) = self.for_resources(view) else {
            return div().into_any_element();
        };
        let current = self.current(state.read(cx), resources);
        let Some((subject, row)) = current.subject.zip(current.row) else {
            self.loaded = None;
            let empty = if resources {
                "No resource to show. Add resources on the Resource Sheet, or assign one to the task."
            } else {
                "No task to show. Select a task, or assign this resource to one."
            };
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.header(resources, &current, c, cx))
                .child(crate::views::empty_state(empty, c))
                .into_any_element();
        };
        let values = {
            let s = state.read(cx);
            match subject {
                Subject::Task { kind, details, .. } => task_values(s, row, kind, details),
                Subject::Resource { kind, details, .. } => resource_values(s, row, kind, details),
            }
        };
        let stale = match &self.loaded {
            Some((loaded, seed)) => *loaded != subject || (!self.edited && *seed != values),
            None => true,
        };
        if stale {
            self.load(subject, values, cx);
        }

        let header = self.header(resources, &current, c, cx);
        // The tables need the plan and not the context; the fields need the
        // context for their lists' callbacks, so they take what they show
        // from the plan first.
        let body = match subject {
            Subject::Task { kind, details, .. } => {
                let (tables, info) = {
                    let s = state.read(cx);
                    (self.task_tables(s, row, details, c), TaskInfo::of(s, row))
                };
                div().flex().flex_col().gap(px(10.0)).child(self.task_fields(&info, kind, c, cx)).child(tables)
            }
            Subject::Resource { kind, details, .. } => {
                let (tables, calendars) = {
                    let s = state.read(cx);
                    let mut calendars = vec![s.project.calendar.name.clone()];
                    for name in s.project.calendars.iter().map(|cal| &cal.name) {
                        if !calendars.contains(name) {
                            calendars.push(name.clone());
                        }
                    }
                    (self.resource_table(s, row, details, c), calendars)
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(self.resource_fields(calendars, kind, c, cx))
                    .child(tables)
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(c.surface)
            .text_size(px(crate::theme::text::SMALL))
            .child(header)
            .child(div().id("form-body").flex_1().min_h_0().overflow_y_scroll().p(px(10.0)).child(body))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aop_core::{Assignment, MINUTES_PER_DAY};

    fn at(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).and_then(|date| date.and_hms_opt(h, 0, 0)).expect("a real date")
    }

    /// Two tasks of four days, the second after the first, from Monday 5
    /// January 2026; Ada full time on the first at 50 an hour, Bo half time.
    fn plan() -> Project {
        let mut project = Project::blank(at(2026, 1, 5, 8));
        let first = project.push_task("Design", 4 * MINUTES_PER_DAY);
        let second = project.push_task("Build", 4 * MINUTES_PER_DAY);
        project.links.push(aop_core::Link::finish_to_start(first, second));
        let ada = project.add_resource("Ada");
        let bo = project.add_resource("Bo");
        for resource in &mut project.resources {
            resource.standard_rate = 50.0;
        }
        project.tasks[0].assignments.push(Assignment::new(ada, 1.0));
        project.tasks[0].assignments.push(Assignment::new(bo, 0.5));
        project.tasks[1].assignments.push(Assignment::new(ada, 1.0));
        aop_core::schedule(&mut project).expect("it schedules");
        project
    }

    #[test]
    fn an_assignment_works_its_units_over_the_duration() {
        let project = plan();
        let sheet = CostSheet::build(&project);
        let lines = task_assignments(&project, &sheet, 0);
        assert_eq!(lines.len(), 2);
        // Project's rule of three: 4 days at 100% is 32 hours, at 50% is 16.
        assert_eq!(lines[0].work, 32 * 60);
        assert_eq!(lines[1].work, 16 * 60);
        assert!((lines[0].cost - 32.0 * 50.0).abs() < 1e-6);
        assert!((lines[1].cost - 16.0 * 50.0).abs() < 1e-6);
        // No delay, so each assignment runs exactly as long as its task.
        assert_eq!(lines[0].start, project.tasks[0].scheduled.start);
        assert_eq!(lines[0].finish, project.tasks[0].scheduled.finish);
        assert_eq!(lines[0].remaining_work, lines[0].work);
        assert_eq!(lines[0].actual_cost, 0.0);
    }

    #[test]
    fn task_progress_spreads_over_the_assignments() {
        let mut project = plan();
        project.tasks[0].percent_complete = 25;
        let sheet = CostSheet::build(&project);
        let lines = task_assignments(&project, &sheet, 0);
        // A quarter of each assignment's work and cost is done, the rest
        // remains, as Project spreads a task's % Complete.
        assert_eq!(lines[0].actual_work, 8 * 60);
        assert_eq!(lines[0].remaining_work, 24 * 60);
        assert!((lines[0].actual_cost - lines[0].cost * 0.25).abs() < 1e-6);
        assert!((lines[0].remaining_cost - lines[0].cost * 0.75).abs() < 1e-6);
    }

    #[test]
    fn per_use_cost_is_actual_once_work_begins() {
        let mut project = plan();
        project.resources[0].cost_per_use = 100.0;
        project.tasks[0].percent_complete = 10;
        let sheet = CostSheet::build(&project);
        let line = task_assignments(&project, &sheet, 0).remove(0);
        // Accrued at the start, so all of it is actual cost as soon as the
        // assignment has begun, and the rest by the share done.
        let expected = 100.0 + (line.cost - 100.0) * 0.1;
        assert!((line.actual_cost - expected).abs() < 1e-6, "{} vs {expected}", line.actual_cost);
    }

    #[test]
    fn a_resource_form_lists_every_task_the_resource_works_on() {
        let project = plan();
        let sheet = CostSheet::build(&project);
        let ada = resource_assignments(&project, &sheet, 0);
        assert_eq!(ada.iter().map(|l| l.task_row).collect::<Vec<_>>(), vec![0, 1]);
        let bo = resource_assignments(&project, &sheet, 1);
        assert_eq!(bo.iter().map(|l| l.task_row).collect::<Vec<_>>(), vec![0]);
    }

    #[test]
    fn link_tables_read_both_ends_of_one_link() {
        let project = plan();
        let into_build = link_lines(&project, project.tasks[1].id, Side::Predecessors);
        assert_eq!(into_build, vec![LinkLine { row: 0, name: "Design".into(), kind: LinkType::FS, lag: String::new() }]);
        let out_of_design = link_lines(&project, project.tasks[0].id, Side::Successors);
        assert_eq!(out_of_design[0].row, 1);
    }

    #[test]
    fn edited_tables_write_the_columns_own_language() {
        let rows = vec![
            ("Ada".to_string(), "100%".to_string()),
            ("Bo".to_string(), "50".to_string()),
            (String::new(), String::new()),
        ];
        assert_eq!(resources_text(&rows), "Ada,Bo[50%]");
        let links = vec![
            ("1".to_string(), "FS".to_string(), String::new()),
            ("2".to_string(), "SS".to_string(), String::new()),
            ("3".to_string(), "FS".to_string(), "2 days".to_string()),
            ("4".to_string(), "FF".to_string(), "-1d".to_string()),
            (String::new(), String::new(), String::new()),
        ];
        assert_eq!(links_text(&links), "1,2SS,3FS+2 days,4FF-1d");
    }

    #[test]
    fn edited_links_read_back_as_the_same_links() {
        let mut project = plan();
        let build = project.tasks[1].id;
        let text = links_text(&[("1".into(), "SS".into(), "1d".into())]);
        project.set_predecessor_text(build, &text);
        let lines = link_lines(&project, build, Side::Predecessors);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].kind, LinkType::SS);
        assert_eq!(project.predecessors_of(build)[0].lag_minutes, MINUTES_PER_DAY);
    }

    #[test]
    fn previous_and_next_stop_at_the_ends() {
        let order = [3, 5, 9];
        assert_eq!(step(&order, None, true), Some(3));
        assert_eq!(step(&order, Some(5), true), Some(9));
        assert_eq!(step(&order, Some(5), false), Some(3));
        assert_eq!(step(&order, Some(9), true), None);
        assert_eq!(step(&order, Some(3), false), None);
    }

    #[test]
    fn combinations_settle_into_a_view_and_its_details() {
        let (view, details) = settled(ViewKind::TaskEntry, Details::DEFAULT);
        assert_eq!(view, ViewKind::GanttChart);
        assert_eq!(details.lower, Some(Lower::TaskForm));
        assert_eq!(details.task_form, TaskFormKind::Form);

        let (view, details) = settled(ViewKind::ResourceAllocation, Details::DEFAULT);
        assert_eq!(view, ViewKind::ResourceUsage);
        assert_eq!(details.lower, Some(Lower::LevelingGantt));

        // The Leveling Gantt cannot share the one task table with the Gantt
        // Chart, so moving to it brings the form back below.
        let (_, details) = settled(ViewKind::GanttChart, details);
        assert_eq!(details.lower, Some(Lower::TaskForm));

        // A form filling the frame has nothing below it.
        let open = Details { lower: Some(Lower::TaskForm), ..Details::DEFAULT };
        assert_eq!(settled(ViewKind::TaskForm, open).1.lower, None);
    }

    #[test]
    fn any_single_pane_view_can_sit_below_but_not_under_itself() {
        let values: std::collections::HashSet<&str> = Lower::ALL.iter().map(|l| l.value()).collect();
        assert_eq!(values.len(), Lower::ALL.len(), "each choice has its own value");
        let below = Details { lower: Some(Lower::TaskUsage), ..Details::DEFAULT };
        assert_eq!(settled(ViewKind::GanttChart, below).1.lower, Some(Lower::TaskUsage));
        let (_, moved) = settled(ViewKind::TaskUsage, below);
        assert_eq!(moved.lower, Some(Lower::TaskForm), "not the same view twice");
        let graph = Details { lower: Some(Lower::ResourceGraph), ..Details::DEFAULT };
        assert_eq!(settled(ViewKind::ResourceSheet, graph).1.lower, Some(Lower::ResourceGraph));
        assert_eq!(Lower::ResourceGraph.label(), ViewKind::ResourceGraph.label());
    }

    #[test]
    fn constraint_dates_take_the_working_day_end_their_kind_needs() {
        let start = constraint_date("2026-03-02", ConstraintType::MustStartOn).unwrap();
        assert_eq!(start, at(2026, 3, 2, 8));
        let finish = constraint_date("2026-03-02", ConstraintType::FinishNoLaterThan).unwrap();
        assert_eq!(finish, at(2026, 3, 2, 17));
        assert_eq!(constraint_date("soon", ConstraintType::MustStartOn), None);
    }
}

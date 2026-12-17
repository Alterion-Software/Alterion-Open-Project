//! Tracking progress against the plan: Update Tasks, Mark on Track, Move
//! Task, Move Project, the Status Date and Go To.
//!
//! Owned by the tracking work (Package 2 in `docs/MSP-PARITY.md`). The
//! ribbon reaches everything here through the dialogs, the two menus and
//! `AppState::mark_on_track` below, so the rows of those menus can change
//! without the ribbon changing.
//!
//! The calculations live in `aop_core::update`, where they are tested
//! against Project's own results; this module collects what the planner
//! typed and hands it over.

use chrono::NaiveDateTime;
use gpui::{App, Context, Entity, FocusHandle, Focusable, Global, KeyDownEvent, Window, div, prelude::*, px};

use aop_core::update::{ProgressEdit, UpdateOptions};
use aop_core::{DurationUnit, DurationUnits, format_duration_with, parse_duration_with};

/// A duration typed into a tracking dialog, in the plan's own day and week
/// lengths.
fn parse_duration(text: &str, units: DurationUnits) -> Option<(i64, bool)> {
    parse_duration_with(text, DurationUnit::Days, units)
}

use crate::controls::{Button, Checkbox, Choice, MenuOption, Select, TextInput};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::keymap::Action;
use crate::state::{AppState, Dialog, Edit, format_date, parse_date};
use crate::workspace::{Shared, run_action};

/// How every date box in these dialogs shows a date: to the minute, so a
/// box left alone reads back as exactly the date it was given.
const BOX_FORMAT: &str = "%Y-%m-%d %H:%M";

fn boxed(at: Option<NaiveDateTime>) -> String {
    at.map(|at| at.format(BOX_FORMAT).to_string()).unwrap_or_else(|| "NA".into())
}

/// A text box holding `text`.
fn input(text: impl Into<String>, cx: &mut App) -> Entity<TextInput> {
    let text = text.into();
    cx.new(|cx| {
        let mut input = TextInput::new("", cx);
        input.set_text(text, cx);
        input
    })
}

/// A date box's value: `Ok(None)` for empty or NA, as Project writes a date
/// that is not there. A finish typed without a time means the end of that
/// working day rather than the start Project would never give a finish.
fn read_date(text: &str, finish: bool) -> Result<Option<NaiveDateTime>, ()> {
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("na") {
        return Ok(None);
    }
    let at = parse_date(text).ok_or(())?;
    if finish && !text.contains(':') {
        return Ok(at.date().and_hms_opt(17, 0, 0));
    }
    Ok(Some(at))
}

/// The rows of the Task tab's Mark on Track menu.
pub fn mark_on_track_menu() -> Vec<MenuOption> {
    vec![
        MenuOption::new("mark-on-track", "Mark on Track", "track"),
        MenuOption::new("update-project", "Update Tasks...", "update"),
        MenuOption::separator(),
        MenuOption::new("percent", "Mark complete (100%)", "100"),
        MenuOption::new("percent", "Mark 75% complete", "75"),
        MenuOption::new("percent", "Mark 50% complete", "50"),
        MenuOption::new("percent", "Mark 25% complete", "25"),
        MenuOption::new("clear", "Mark not started (0%)", "0"),
    ]
}

/// Act on a row of the Mark on Track menu.
pub fn pick_mark_on_track(state: &Entity<AppState>, value: &str, cx: &mut App) {
    match value {
        "track" => state.edit(cx, |s| s.mark_on_track()),
        "update" => run_action(state, Action::UpdateTasks, cx),
        percent => {
            let percent = percent.parse::<u8>().unwrap_or(100);
            state.edit(cx, |s| s.set_percent_complete(percent));
        }
    }
}

/// The rows of the Task tab's Move menu: the outline moves, then Project's
/// date moves, forward and back by a day, a week, four weeks or any span,
/// the incomplete parts to the status date, and to when the resources are
/// free.
pub fn move_menu() -> Vec<MenuOption> {
    vec![
        MenuOption::new("move", "Move up", "up"),
        MenuOption::new("move", "Move down", "down"),
        MenuOption::separator(),
        MenuOption::new("outline", "Indent", "indent"),
        MenuOption::new("outline", "Outdent", "outdent"),
        MenuOption::separator(),
        MenuOption::new("move", "Move Task Forward 1 Day", "forward-1d"),
        MenuOption::new("move", "Move Task Forward 1 Week", "forward-1w"),
        MenuOption::new("move", "Move Task Forward 4 Weeks", "forward-4w"),
        MenuOption::new("move", "Move Task Forward...", "forward-custom"),
        MenuOption::separator(),
        MenuOption::new("move", "Move Task Back 1 Day", "back-1d"),
        MenuOption::new("move", "Move Task Back 1 Week", "back-1w"),
        MenuOption::new("move", "Move Task Back 4 Weeks", "back-4w"),
        MenuOption::new("move", "Move Task Back...", "back-custom"),
        MenuOption::separator(),
        MenuOption::new("status-date", "Incomplete Parts to Status Date", "incomplete"),
        MenuOption::new("level", "When Resources Are Available", "resources"),
    ]
}

/// Which way the custom Move Task dialog opens, set by the menu row that
/// opened it. The dialog carries no payload, so this is how the row tells it.
struct MoveBack(bool);

impl Global for MoveBack {}

/// Act on a row of the Move menu.
pub fn pick_move(state: &Entity<AppState>, value: &str, cx: &mut App) {
    let (day, week) = {
        let options = &state.read(cx).project.options;
        (options.minutes_per_day.max(1), options.minutes_per_week.max(1))
    };
    match value {
        "up" => run_action(state, Action::MoveUp, cx),
        "down" => run_action(state, Action::MoveDown, cx),
        "indent" => run_action(state, Action::Indent, cx),
        "outdent" => run_action(state, Action::Outdent, cx),
        "forward-1d" => state.edit(cx, |s| s.move_tasks_by(day)),
        "forward-1w" => state.edit(cx, |s| s.move_tasks_by(week)),
        "forward-4w" => state.edit(cx, |s| s.move_tasks_by(4 * week)),
        "back-1d" => state.edit(cx, |s| s.move_tasks_by(-day)),
        "back-1w" => state.edit(cx, |s| s.move_tasks_by(-week)),
        "back-4w" => state.edit(cx, |s| s.move_tasks_by(-4 * week)),
        "incomplete" => state.edit(cx, |s| s.move_incomplete_to_status_date()),
        "resources" => state.edit(cx, |s| s.move_when_resources_available()),
        custom => {
            cx.set_global(MoveBack(custom == "back-custom"));
            state.edit(cx, |s| s.dialog = Some(Dialog::MoveTasks));
        }
    }
}

impl AppState {
    /// Project's Mark on Track: the selected tasks done as scheduled up to
    /// the status date, or up to today when the plan has none.
    pub fn mark_on_track(&mut self) {
        if self.selection.is_empty() {
            self.note("Select the tasks to mark on track first.");
            return;
        }
        let through = self.project.status_date.unwrap_or(self.project.current_date);
        let rows = self.selection.clone();
        // No command in the macro vocabulary names this, so the change log
        // gets what it left different, as rule 9 of ARCHITECTURE.md asks.
        self.owe_unscripted();
        self.update_project(UpdateOptions::complete_through(through).for_rows(rows));
    }

    /// Settle an edit worked out on a copy of the plan: the copy becomes the
    /// plan, as one undo step and one entry in the change log. Worked on a
    /// copy so an edit refused half way leaves nothing behind.
    fn take_edit(&mut self, edited: aop_core::Project, said: String) {
        self.checkpoint_unscripted();
        self.project = edited;
        self.reschedule();
        self.dirty = true;
        self.dialog = None;
        self.status = said;
    }

    /// Update Tasks: the same edit to every selected task, as Project applies
    /// the dialog to a multiple selection.
    pub fn update_tasks(&mut self, edit: ProgressEdit) {
        let rows: Vec<usize> = self.selection.iter().copied().filter(|&row| !self.project.is_summary(row)).collect();
        if rows.is_empty() {
            self.note("Select the tasks to update first. A summary task's progress comes from its subtasks.");
            return;
        }
        let mut edited = self.project.clone();
        for &row in &rows {
            if let Err(problem) = aop_core::update::update_task(&mut edited, row, &edit) {
                let name = edited.tasks.get(row).map(|task| task.name.clone()).unwrap_or_default();
                self.note(format!("{name}: {}.", problem.label()));
                return;
            }
        }
        let said = if rows.len() == 1 { "Task updated".to_string() } else { format!("{} tasks updated", rows.len()) };
        self.take_edit(edited, said);
    }

    /// Move Task forward (above zero) or back (below zero) by that much
    /// working time.
    pub fn move_tasks_by(&mut self, by_minutes: i64) {
        if self.selection.is_empty() {
            self.note("Select the tasks to move first.");
            return;
        }
        let rows = self.selection.clone();
        let mut edited = self.project.clone();
        match aop_core::update::move_tasks(&mut edited, &rows, by_minutes) {
            Ok(summary) if summary.moved.is_empty() => self.note(summary.describe()),
            Ok(summary) => self.take_edit(edited, summary.describe()),
            Err(error) => self.note(error.to_string()),
        }
    }

    /// Move > Incomplete Parts to Status Date: what has not been done by the
    /// status date starts after it, as Update Project's rescheduling does,
    /// for the selection. A move the planner asked for by name moves manually
    /// scheduled tasks too.
    pub fn move_incomplete_to_status_date(&mut self) {
        if self.selection.is_empty() {
            self.note("Select the tasks to move first.");
            return;
        }
        let after = self.project.status_date.unwrap_or(self.project.current_date);
        let rows = self.selection.clone();
        self.owe_unscripted();
        self.update_project(UpdateOptions::reschedule_after(after).for_rows(rows).moving_manually_scheduled());
    }

    /// Move > When Resources Are Available: level the selection, which is
    /// what Project does to answer it.
    pub fn move_when_resources_available(&mut self) {
        if self.selection.is_empty() {
            self.note("Select the tasks to move first.");
            return;
        }
        let rows = self.selection.clone();
        // Levelling a selection is not in the macro vocabulary, so the log
        // gets what it changed.
        self.owe_unscripted();
        self.level(aop_core::leveling::LevelScope::Selected(rows));
    }

    /// Project > Move Project.
    pub fn move_project_to(&mut self, new_start: NaiveDateTime, move_deadlines: bool) {
        let mut edited = self.project.clone();
        match aop_core::update::move_project(&mut edited, new_start, move_deadlines) {
            Ok(moved) => {
                let days = moved.shift.num_days();
                let said = match days {
                    0 => "The project already starts then".to_string(),
                    1 | -1 => format!("Project moved {} by 1 day", if days > 0 { "forward" } else { "back" }),
                    _ => format!("Project moved {} by {} days", if days > 0 { "forward" } else { "back" }, days.abs()),
                };
                self.take_edit(edited, said);
            }
            Err(error) => self.note(error.to_string()),
        }
    }

    /// Project > Status Date. `None` is Project's NA: progress is measured
    /// against the current date.
    pub fn set_status_date(&mut self, date: Option<NaiveDateTime>) {
        if self.project.status_date == date {
            self.dialog = None;
            return;
        }
        let mut edited = self.project.clone();
        edited.status_date = date;
        let said = match date {
            Some(date) => format!("Status date set to {}", format_date(date)),
            None => "Status date cleared".to_string(),
        };
        self.take_edit(edited, said);
    }
}

// ---------------------------------------------------------- Update Tasks

/// Update Tasks: percent complete, actual and remaining duration, and actual
/// start and finish for the selected tasks, in one place.
pub struct UpdateTasksDialog {
    shared: Shared,
    focus: FocusHandle,
    percent: Entity<TextInput>,
    actual: Entity<TextInput>,
    remaining: Entity<TextInput>,
    start: Entity<TextInput>,
    finish: Entity<TextInput>,
    /// What each box held when the dialog opened, so only boxes the planner
    /// typed over count as edits.
    shown: [String; 5],
    problem: Option<String>,
}

impl UpdateTasksDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // One task shows its figures; several start blank, as Project shows
        // them, since no one set of figures is all of theirs.
        let (progress, units) = {
            let s = shared.state.read(cx);
            let progress = match s.selection.as_slice() {
                [row] if !s.project.is_summary(*row) => aop_core::update::task_progress(&s.project, *row),
                _ => None,
            };
            (progress, s.project.duration_units())
        };
        let shown = match progress {
            Some(p) => [
                p.percent_complete.to_string(),
                format_duration_with(p.actual_duration_minutes, false, units),
                format_duration_with(p.remaining_duration_minutes, false, units),
                boxed(p.actual_start),
                boxed(p.actual_finish),
            ],
            None => Default::default(),
        };
        let percent = input(shown[0].clone(), cx);
        let focus = percent.read(cx).focus_handle(cx);
        take_focus(&focus, window, cx);
        Self {
            shared: shared.clone(),
            focus,
            percent,
            actual: input(shown[1].clone(), cx),
            remaining: input(shown[2].clone(), cx),
            start: input(shown[3].clone(), cx),
            finish: input(shown[4].clone(), cx),
            shown,
            problem: None,
        }
    }

    /// What was typed, or why it cannot be read.
    fn edit(&self, cx: &App) -> Result<ProgressEdit, String> {
        let typed = |at: usize, input: &Entity<TextInput>| {
            let text = input.read(cx).text().trim().to_string();
            (text != self.shown[at].trim()).then_some(text)
        };
        let units = self.shared.state.read(cx).project.duration_units();
        let mut edit = ProgressEdit::default();
        if let Some(text) = typed(0, &self.percent) {
            let value = text.trim_end_matches('%').trim().parse::<f64>().ok().filter(|p| (0.0..=100.0).contains(p));
            edit.percent_complete = Some(value.ok_or("% Complete is a number from 0 to 100.")?.round() as u8);
        }
        for (at, input, slot) in [(1, &self.actual, &mut edit.actual_duration_minutes), (2, &self.remaining, &mut edit.remaining_duration_minutes)] {
            if let Some(text) = typed(at, input) {
                let (minutes, _) = parse_duration(&text, units).ok_or(format!("\u{201c}{text}\u{201d} is not a duration."))?;
                *slot = Some(minutes);
            }
        }
        if let Some(text) = typed(3, &self.start) {
            edit.actual_start = read_date(&text, false).map_err(|_| format!("\u{201c}{text}\u{201d} is not a date."))?;
        }
        if let Some(text) = typed(4, &self.finish) {
            edit.actual_finish = read_date(&text, true).map_err(|_| format!("\u{201c}{text}\u{201d} is not a date."))?;
        }
        Ok(edit)
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        match self.edit(cx) {
            Ok(edit) if edit == ProgressEdit::default() => self.shared.state.edit(cx, |s| s.dialog = None),
            Ok(edit) => {
                self.shared.state.edit(cx, |s| s.update_tasks(edit));
                // A refusal leaves the dialog up with the reason in it.
                let state = self.shared.state.read(cx);
                if state.dialog == Some(Dialog::UpdateTasks) {
                    self.problem = Some(state.status.clone());
                }
            }
            Err(problem) => self.problem = Some(problem),
        }
        cx.notify();
    }
}

impl Render for UpdateTasksDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let (name, current) = {
            let s = state.read(cx);
            match s.selection.as_slice() {
                [row] => s
                    .project
                    .tasks
                    .get(*row)
                    .map(|task| {
                        let at = task.scheduled;
                        (
                            task.name.clone(),
                            format!(
                                "Duration {}. Current start {}, finish {}.",
                                format_duration_with(at.duration_minutes, false, s.project.duration_units()),
                                format_date(at.start),
                                format_date(at.finish)
                            ),
                        )
                    })
                    .unwrap_or_default(),
                rows => (format!("{} tasks selected", rows.len()), String::new()),
            }
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    this.apply(cx);
                    cx.stop_propagation();
                }
            }))
            .child(labelled("Name:", 130.0, div().child(name), cx))
            .when(!current.is_empty(), |d| d.child(note(current, false, cx)))
            .child(labelled("% Complete:", 130.0, self.percent.clone(), cx))
            .child(labelled("Actual duration:", 130.0, self.actual.clone(), cx))
            .child(labelled("Remaining duration:", 130.0, self.remaining.clone(), cx))
            .child(labelled("Actual start:", 130.0, self.start.clone(), cx))
            .child(labelled("Actual finish:", 130.0, self.finish.clone(), cx))
            .child(note(
                "Type into any one box and the others follow when you press OK. NA clears a date.",
                false,
                cx,
            ))
            .children(self.problem.clone().map(|problem| note(problem, true, cx)));
        let closing = state.clone();
        let foot = vec![
            Button::new("update-tasks-cancel", "Cancel")
                .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
                .into_any_element(),
            Button::new("update-tasks-ok", "OK")
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.apply(cx)))
                .into_any_element(),
        ];
        frame("Update Tasks", 460.0, &self.focus, body, foot, &state, cx)
    }
}

// ---------------------------------------------------------- Move Project

/// Move Project: a new start date for the whole plan, and whether the
/// deadlines go with it.
pub struct MoveProjectDialog {
    shared: Shared,
    focus: FocusHandle,
    start: Entity<TextInput>,
    move_deadlines: bool,
    problem: Option<String>,
}

impl MoveProjectDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let start = shared.state.read(cx).project.start_date;
        let start = input(start.format(BOX_FORMAT).to_string(), cx);
        let focus = start.read(cx).focus_handle(cx);
        take_focus(&focus, window, cx);
        // Project ticks Move deadlines when the dialog opens.
        Self { shared: shared.clone(), focus, start, move_deadlines: true, problem: None }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let text = self.start.read(cx).text().to_string();
        match read_date(&text, false) {
            Ok(Some(date)) => {
                let deadlines = self.move_deadlines;
                self.shared.state.edit(cx, |s| s.move_project_to(date, deadlines));
            }
            _ => self.problem = Some(format!("\u{201c}{}\u{201d} is not a date.", text.trim())),
        }
        cx.notify();
    }
}

impl Render for MoveProjectDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();
        let was = format_date(state.read(cx).project.start_date);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    this.apply(cx);
                    cx.stop_propagation();
                }
            }))
            .child(note(format!("The project starts on {was}."), false, cx))
            .child(labelled("New project start date:", 170.0, self.start.clone(), cx))
            .child(Checkbox::new("move-project-deadlines", self.move_deadlines).label("Move deadlines").on_toggle(
                move |on, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.move_deadlines = on;
                        cx.notify();
                    });
                },
            ))
            .child(note(
                "Constraint dates, manually scheduled starts and actual dates move by the same amount. \
                 Baselines stay as they were taken.",
                false,
                cx,
            ))
            .children(self.problem.clone().map(|problem| note(problem, true, cx)));
        let closing = state.clone();
        let foot = vec![
            Button::new("move-project-cancel", "Cancel")
                .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
                .into_any_element(),
            Button::new("move-project-ok", "OK")
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.apply(cx)))
                .into_any_element(),
        ];
        frame("Move Project", 460.0, &self.focus, body, foot, &state, cx)
    }
}

// ---------------------------------------------------------- Move Task

/// Move Task by a span the planner types, forward or back.
pub struct MoveTasksDialog {
    shared: Shared,
    focus: FocusHandle,
    by: Entity<TextInput>,
    back: bool,
    problem: Option<String>,
}

impl MoveTasksDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let back = cx.try_global::<MoveBack>().is_some_and(|global| global.0);
        let by = input("1d", cx);
        let focus = by.read(cx).focus_handle(cx);
        take_focus(&focus, window, cx);
        Self { shared: shared.clone(), focus, by, back, problem: None }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let text = self.by.read(cx).text().trim().to_string();
        let units = self.shared.state.read(cx).project.duration_units();
        match parse_duration(&text, units) {
            Some((minutes, _)) if minutes > 0 => {
                let by = if self.back { -minutes } else { minutes };
                self.shared.state.edit(cx, |s| {
                    s.move_tasks_by(by);
                    s.dialog = None;
                });
            }
            _ => self.problem = Some(format!("\u{201c}{text}\u{201d} is not a duration longer than nothing.")),
        }
        cx.notify();
    }
}

impl Render for MoveTasksDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();
        let which = if self.back { "back" } else { "forward" };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    this.apply(cx);
                    cx.stop_propagation();
                }
            }))
            .child(labelled(
                "Direction:",
                130.0,
                Select::new("move-task-way", which, vec![Choice::new("forward", "Forward"), Choice::new("back", "Back")])
                    .on_change(move |value, _, cx| {
                        let back = value == "back";
                        let _ = this.update(cx, |this, cx| {
                            this.back = back;
                            cx.notify();
                        });
                    }),
                cx,
            ))
            .child(labelled(format!("Move task {which} by:"), 130.0, self.by.clone(), cx))
            .child(note(
                "Working time, as durations are typed: 1d, 2w, 4h. A task that has not started is held at its new \
                 start with a Start No Earlier Than constraint; one under way moves only the part still to do.",
                false,
                cx,
            ))
            .children(self.problem.clone().map(|problem| note(problem, true, cx)));
        let closing = state.clone();
        let foot = vec![
            Button::new("move-task-cancel", "Cancel")
                .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
                .into_any_element(),
            Button::new("move-task-ok", "OK")
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.apply(cx)))
                .into_any_element(),
        ];
        frame(if self.back { "Move Task Back" } else { "Move Task Forward" }, 460.0, &self.focus, body, foot, &state, cx)
    }
}

// ---------------------------------------------------------- Status Date

/// Status Date: the date progress is measured against, or NA for today.
pub struct StatusDateDialog {
    shared: Shared,
    focus: FocusHandle,
    date: Entity<TextInput>,
    problem: Option<String>,
}

impl StatusDateDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let date = boxed(shared.state.read(cx).project.status_date);
        let date = input(date, cx);
        let focus = date.read(cx).focus_handle(cx);
        take_focus(&focus, window, cx);
        Self { shared: shared.clone(), focus, date, problem: None }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let text = self.date.read(cx).text().to_string();
        // A status date is the end of the day being reported on, so a date
        // typed alone means its evening, as Project stores it.
        match read_date(&text, true) {
            Ok(date) => self.shared.state.edit(cx, |s| s.set_status_date(date)),
            Err(()) => self.problem = Some(format!("\u{201c}{}\u{201d} is not a date.", text.trim())),
        }
        cx.notify();
    }
}

impl Render for StatusDateDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let blank = self.date.clone();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    this.apply(cx);
                    cx.stop_propagation();
                }
            }))
            .child(labelled("Select date:", 110.0, self.date.clone(), cx))
            .child(note(
                "Progress, Mark on Track and the progress lines are measured against this date. NA measures them \
                 against today.",
                false,
                cx,
            ))
            .children(self.problem.clone().map(|problem| note(problem, true, cx)));
        let closing = state.clone();
        let foot = vec![
            Button::new("status-na", "NA")
                .on_click(move |_, _, cx| blank.update(cx, |input, cx| input.set_text("NA", cx)))
                .into_any_element(),
            div().flex_1().into_any_element(),
            Button::new("status-cancel", "Cancel")
                .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
                .into_any_element(),
            Button::new("status-ok", "OK")
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.apply(cx)))
                .into_any_element(),
        ];
        frame("Status Date", 420.0, &self.focus, body, foot, &state, cx)
    }
}

// ---------------------------------------------------------- Go To

/// Go To (F5): a task by its ID, a date on the chart, or both.
pub struct GoToDialog {
    shared: Shared,
    focus: FocusHandle,
    id: Entity<TextInput>,
    date: Entity<TextInput>,
    problem: Option<String>,
}

impl GoToDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let id = input("", cx);
        let focus = id.read(cx).focus_handle(cx);
        take_focus(&focus, window, cx);
        Self { shared: shared.clone(), focus, id, date: input("", cx), problem: None }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let id_text = self.id.read(cx).text().trim().to_string();
        let date_text = self.date.read(cx).text().trim().to_string();
        let mut date = match read_date(&date_text, false) {
            Ok(date) => date,
            Err(()) => {
                self.problem = Some(format!("\u{201c}{date_text}\u{201d} is not a date."));
                cx.notify();
                return;
            }
        };
        if !id_text.is_empty() {
            // The ID is the row number, as Project numbers its rows.
            let count = self.shared.state.read(cx).project.tasks.len();
            let Some(row) = id_text.parse::<usize>().ok().filter(|id| (1..=count).contains(id)).map(|id| id - 1) else {
                self.problem = Some(format!("There is no task with ID {id_text}. IDs run from 1 to {count}."));
                cx.notify();
                return;
            };
            let line = self.shared.state.read(cx).layout_rows().iter().position(|shown| {
                matches!(shown, aop_core::grouping::GroupRow::Task(index) if *index == row)
            });
            let Some(line) = line else {
                self.problem = Some(format!(
                    "Task {id_text} is hidden by a filter or a collapsed summary. Show it and try again."
                ));
                cx.notify();
                return;
            };
            let lines = self.shared.state.read(cx).layout_rows().len();
            self.shared.state.edit(cx, |s| {
                s.select(row);
                s.status = format!("Went to task {}", row + 1);
            });
            crate::viewport::reveal(&self.shared.grid_scroll, line, lines, cx);
            // Project brings the task's bar into view as well as its row.
            date = date.or_else(|| self.shared.state.read(cx).project.tasks.get(row).map(|task| task.scheduled.start));
        }
        if let Some(date) = date {
            self.scroll_chart_to(date, cx);
        }
        self.shared.state.edit(cx, |s| s.dialog = None);
    }

    /// Slide the chart so `date` sits a little in from its left edge. The
    /// chart clamps the offset to its width when it next draws.
    fn scroll_chart_to(&self, date: NaiveDateTime, cx: &mut App) {
        let (origin, per_day) = {
            let s = self.shared.state.read(cx);
            (crate::gantt::chart_range(&s.project).0, s.zoom.px_per_day())
        };
        let left = ((date.date() - origin).num_days() as f64 - 1.0).max(0.0) * per_day;
        self.shared.chart_scroll.0.update(cx, |pane, cx| {
            pane.left = left;
            cx.notify();
        });
    }
}

impl Render for GoToDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    this.apply(cx);
                    cx.stop_propagation();
                }
            }))
            .child(labelled("ID:", 60.0, self.id.clone(), cx))
            .child(labelled("Date:", 60.0, self.date.clone(), cx))
            .child(note("An ID selects that task and scrolls to it; a date scrolls the chart there.", false, cx))
            .children(self.problem.clone().map(|problem| note(problem, true, cx)));
        let closing = state.clone();
        let foot = vec![
            Button::new("goto-cancel", "Cancel")
                .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
                .into_any_element(),
            Button::new("goto-ok", "OK")
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.apply(cx)))
                .into_any_element(),
        ];
        frame("Go To", 380.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 1, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    #[test]
    fn a_date_box_reads_na_as_no_date_and_a_bare_finish_as_the_evening() {
        assert_eq!(read_date("NA", false), Ok(None));
        assert_eq!(read_date("  ", true), Ok(None));
        assert_eq!(read_date("2026-01-05", false), Ok(Some(at(5, 8))));
        assert_eq!(read_date("2026-01-05", true), Ok(Some(at(5, 17))));
        assert_eq!(read_date("2026-01-05 12:00", true), Ok(Some(at(5, 12))));
        assert_eq!(read_date("soon", false), Err(()));
        assert_eq!(boxed(Some(at(5, 8))), "2026-01-05 08:00");
    }

    fn plan() -> AppState {
        let mut state = AppState::new();
        for name in ["Dig", "Pour", "Cure"] {
            state.append_task(name);
        }
        state
    }

    #[test]
    fn update_tasks_writes_every_selected_task_as_one_undo_step() {
        let mut state = plan();
        state.selection = vec![0, 1];
        state.update_tasks(ProgressEdit { percent_complete: Some(100), ..Default::default() });
        assert!(state.project.tasks[..2].iter().all(|task| task.percent_complete == 100));
        assert_eq!(state.project.tasks[2].percent_complete, 0);
        state.undo();
        assert!(state.project.tasks.iter().all(|task| task.percent_complete == 0));
    }

    #[test]
    fn a_refused_update_leaves_the_plan_alone_and_says_why() {
        let mut state = plan();
        state.selection = vec![0];
        let edit = ProgressEdit { actual_start: Some(at(9, 8)), actual_finish: Some(at(5, 8)), ..Default::default() };
        state.update_tasks(edit);
        assert_eq!(state.project.tasks[0].actual_start, None);
        assert!(state.status.contains("before the actual start"));
    }

    #[test]
    fn the_status_date_is_set_and_cleared() {
        let mut state = plan();
        state.set_status_date(Some(at(7, 17)));
        assert_eq!(state.project.status_date, Some(at(7, 17)));
        state.set_status_date(None);
        assert_eq!(state.project.status_date, None);
    }
}

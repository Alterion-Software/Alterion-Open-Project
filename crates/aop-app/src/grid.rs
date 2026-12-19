//! The task table.
//!
//! Columns are configurable: the list in `AppState::columns` decides which
//! fields appear, in what order and at what width, so the same component draws
//! the Entry table, a cost table, or anything else the user assembles.
//!
//! Rows can be dragged to reorder, and dropping onto the middle of a row nests
//! the dragged block underneath it.
//!
//! ```text
//!   +-- heading (pinned: not in the box that scrolls) ----------------+
//!   | Id | i | Mode | Task Name          | Duration | Start | ...     |  grips between titles
//!   +-- body (clips; rows placed at line * ROW_H - top, x - shift) ---+
//!   |  only the lines in view are built, from the cached layout rows  |
//!   |  one hit test for the whole body: line from y, column from x    |
//!   +-- rail (sideways strip) ----------------------------------------+
//! ```
//!
//! **Scrolling.** The vertical position is not this table's: it is
//! `Shared::grid_scroll`, which the chart reads and writes as well, so the two
//! panes are placed by one number and cannot drift apart a row. The table
//! builds the handful of lines that number puts on screen, which is what keeps
//! a plan of a hundred and fifty thousand rows as quick as one of thirty.
//! `viewport::virtual_rows` (gpui's `uniform_list`) is not used here because it
//! keeps its own scroll position, and a second position to be kept in step
//! with the chart is the fault this arrangement exists to rule out. The
//! sideways position is the table's own (`shift`), with its strip along the
//! bottom.
//!
//! **Pointer.** The body is one hit area rather than a listener per cell:
//! which line and which column a point falls on is arithmetic, and it is the
//! same arithmetic for a click, a drag, a hover and the pointer other people
//! see. A drag (a column edge, a column title, the strip, a row) is followed by
//! listeners on the whole window while it lasts, so a pointer faster than the
//! thing it is dragging cannot drop it.

use std::cell::Cell as StdCell;
use std::rc::Rc;

use aop_core::grouping::GroupRow;
use aop_core::{Align, Field, TaskMode, format_work};
use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, Entity, Focusable as _, FontWeight, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, SharedString,
    Subscription, WeakEntity, Window, canvas, div, prelude::*, px,
};

use crate::controls::{Direction, TextInput, TextInputEvent, Tooltip};
use crate::floating::{self, MenuItem};
use crate::gantt::ROW_H;
use crate::state::{AppState, Column, ColumnKey, ColumnSpec, Dialog, DropWhere, Edit};
use crate::taskfields::{CellTarget, TaskField, duration_text};
use crate::theme::{ActiveTheme, Colours, text};
use crate::viewport::{self, ColumnDrag, RAIL_H};
use crate::workspace::Shared;

/// Where in a row's height the pointer sits decides how a drop is applied.
fn drop_zone(offset_y: f64) -> DropWhere {
    if offset_y < ROW_H * 0.32 {
        DropWhere::Above
    } else if offset_y > ROW_H * 0.68 {
        DropWhere::Below
    } else {
        DropWhere::Into
    }
}

/// The cell editor a field opens, if it can be typed into at all.
fn editor_for(field: Field) -> Option<Column> {
    match field {
        Field::Name => Some(Column::Name),
        Field::Duration => Some(Column::Duration),
        Field::Start => Some(Column::Start),
        Field::Finish => Some(Column::Finish),
        Field::Predecessors => Some(Column::Predecessors),
        Field::Successors => Some(Column::Successors),
        Field::ResourceNames => Some(Column::Resources),
        _ => None,
    }
}

/// The cell editor a picker field opens.
///
/// Fields edited by a floating picker rather than by a text box alone. Every
/// one of these names other rows, so a list with the outline visible is the
/// only way to pick one without knowing its number by heart. The picker still
/// takes typed numbers, for planners who do.
///
/// One place says which column a field belongs to, so the grid cannot open the
/// predecessor picker over a Successors cell.
fn popup_column(field: Field) -> Option<Column> {
    match field {
        Field::Predecessors => Some(Column::Predecessors),
        Field::Successors => Some(Column::Successors),
        Field::ResourceNames => Some(Column::Resources),
        _ => None,
    }
}

/// Whether a column is one the picker popup also writes to.
fn is_picker(column: Column) -> bool {
    matches!(column, Column::Predecessors | Column::Successors | Column::Resources)
}

/// Which cell an editor is typing into.
///
/// The cells `AppState::editing` names, which the picker and the people in a
/// live session follow, and the rest, which this table opens on its own and
/// writes through `taskfields`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditTarget {
    Core(Column),
    More(CellTarget),
}

/// The editor a column's cells open on a double click, if any.
fn target_for(spec: &ColumnSpec, project: &aop_core::Project) -> Option<EditTarget> {
    match spec.key {
        ColumnKey::Task(field) if field.typed(project) => Some(EditTarget::More(CellTarget::Task(field))),
        ColumnKey::Task(_) => None,
        ColumnKey::Core(field) => match field {
            Field::Work => Some(EditTarget::More(CellTarget::Work)),
            Field::Wbs => Some(EditTarget::More(CellTarget::Wbs)),
            field if crate::taskfields::typed_core_field(field) => Some(EditTarget::More(CellTarget::Core(field))),
            field => editor_for(field).map(EditTarget::Core),
        },
    }
}

/// What a picker cell's text box reads: the links with their lag formats,
/// or the resource names.
fn picker_text(s: &AppState, row: usize, column: Column) -> String {
    let Some(id) = s.project.tasks.get(row).map(|t| t.id) else {
        return String::new();
    };
    match column {
        Column::Predecessors => s.project.predecessor_text(id),
        Column::Successors => s.project.successor_text(id),
        _ => s.cell_text(row, column),
    }
}

thread_local! {
    /// Where the open cell editor is on screen, from its last paint.
    ///
    /// The picker popup closes on a click outside it, and the cell's own text
    /// box is outside it, so the popup asks this before closing: typing in the
    /// cell and ticking in the list are one edit, and a click into the cell
    /// must not end it.
    static EDITOR_CELL: StdCell<Option<Bounds<Pixels>>> = const { StdCell::new(None) };
}

/// Whether a window position falls on the cell whose editor is open.
pub fn editor_cell_contains(at: Point<Pixels>) -> bool {
    EDITOR_CELL.with(|cell| cell.get().is_some_and(|bounds| bounds.contains(&at)))
}

/// The text box standing in for a cell while it is being edited.
struct CellEditor {
    row: usize,
    target: EditTarget,
    input: Entity<TextInput>,
    /// A cell the picker also writes to. Its text follows the plan whenever
    /// the picker changes something, and it is not committed on blur, because
    /// moving into one of the picker's own fields blurs it.
    picker: bool,
    /// `AppState::picker_edits` as last caught up with.
    seen_edits: u64,
    _subscriptions: Vec<Subscription>,
}

/// A column title being dragged to a new place.
#[derive(Debug, Clone, Copy)]
struct TitleDrag {
    from: usize,
    start_x: f32,
    /// Where it would land, once the pointer has moved far enough to be a
    /// drag rather than a click.
    to: Option<usize>,
}

/// What a point in the body falls on.
#[derive(Debug, Clone, Copy)]
struct Hit {
    line: usize,
    /// Across the table's own columns, not the pane.
    x: f64,
    /// Down the line it is on.
    within: f64,
    column: Option<usize>,
}

/// The task table.
pub struct TaskGrid {
    shared: Shared,
    /// Every line the panes draw, bands included, as of the last change to the
    /// plan. Worked out once per change rather than once per frame: a scroll
    /// redraws every frame and the plan has not changed.
    rows: Rc<Vec<GroupRow>>,
    /// How far the table is scrolled sideways.
    shift: f64,
    /// Where the body is on screen, from its last paint, for hit testing.
    body: Rc<StdCell<Option<Bounds<Pixels>>>>,
    /// Which column edge is being dragged, where from, and its width then.
    column_drag: ColumnDrag,
    title_drag: Option<TitleDrag>,
    /// The sideways strip's thumb being dragged: where the pointer started and
    /// what the shift was then.
    rail_drag: Option<(f32, f64)>,
    editor: Option<CellEditor>,
    /// The column whose AutoFilter list is open, and where it opens.
    autofilter: Option<(usize, Point<Pixels>)>,
    /// The selected row as last seen, so a selection made anywhere (the
    /// keyboard, the chart, a search) is brought into view once.
    last_primary: Option<usize>,
    /// Every task's WBS code, worked out in one pass per change to the plan
    /// while a WBS column is shown, and empty otherwise.
    wbs: Rc<Vec<String>>,
    _observers: Vec<Subscription>,
}

/// Every task's WBS code, when a column shows them.
fn wbs_column_codes(s: &AppState) -> Rc<Vec<String>> {
    let shown = s.columns.iter().any(|c| c.key == ColumnKey::Core(Field::Wbs));
    Rc::new(if shown { aop_core::outline_code::wbs_codes(&s.project) } else { Vec::new() })
}

impl TaskGrid {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = shared.state.clone();
        let observers = vec![
            cx.observe_in(&state, window, |this, _, window, cx| {
                this.after_state_changed(window, cx);
                cx.notify();
            }),
            cx.observe(&shared.grid_scroll.0, |_, _, cx| cx.notify()),
            cx.observe(&shared.hovered.0, |_, _, cx| cx.notify()),
        ];
        let (rows, primary, wbs) = {
            let s = state.read(cx);
            (Rc::new(s.layout_rows()), s.primary(), wbs_column_codes(s))
        };
        Self {
            shared: shared.clone(),
            rows,
            shift: 0.0,
            body: Rc::new(StdCell::new(None)),
            column_drag: None,
            title_drag: None,
            rail_drag: None,
            editor: None,
            autofilter: None,
            last_primary: primary,
            wbs,
            _observers: observers,
        }
    }

    fn state(&self) -> &Entity<AppState> {
        &self.shared.state
    }

    /// Everything that follows from a change to the plan: the lines, the cell
    /// editor, a scroll position the plan has shrunk out from under, and the
    /// selection brought into view.
    fn after_state_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (rows, primary, wbs) = {
            let s = self.state().read(cx);
            (Rc::new(s.layout_rows()), s.primary(), wbs_column_codes(s))
        };
        self.rows = rows;
        self.wbs = wbs;
        let count = self.rows.len();
        // Collapsing a summary near the bottom can leave the panes scrolled
        // past the end of what is left; this pulls them back.
        viewport::scroll_rows(&self.shared.grid_scroll, 0.0, count, cx);
        if primary != self.last_primary {
            self.last_primary = primary;
            if let Some(row) = primary
                && let Some(line) = self
                    .rows
                    .iter()
                    .position(|line| matches!(line, GroupRow::Task(index) if *index == row))
            {
                viewport::reveal(&self.shared.grid_scroll, line, count, cx);
            }
        }
        self.sync_editor(window, cx);
    }

    // ---- the cell editor ----------------------------------------------------

    /// Open, follow or close the cell editor to match `AppState::editing`.
    fn sync_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editing = self.state().read(cx).editing;
        // An editor whose cell is no longer the one being edited was closed
        // from somewhere else: the picker's Done, a click outside it, a
        // command. Whatever was typed is kept, as leaving a cell keeps it.
        // A cell this table opened on its own gives way only to another
        // cell being opened.
        if let Some(editor) = &self.editor {
            let still = match editor.target {
                EditTarget::Core(column) => Some((editor.row, column)) == editing,
                EditTarget::More(_) => editing.is_none(),
            };
            if !still {
                self.finish_editor(true, cx);
            }
        }
        let Some((row, column)) = editing else {
            return;
        };
        let (edits, text) = {
            let s = self.state().read(cx);
            (s.picker_edits, picker_text(s, row, column))
        };
        if let Some(editor) = &mut self.editor {
            // The picker writes to the plan directly, so when a box is ticked
            // the text here has to catch up. The counter is what says a change
            // came from the picker rather than from anywhere else, so an
            // unrelated change never overwrites what is being typed.
            if editor.picker && editor.seen_edits != edits {
                editor.seen_edits = edits;
                editor.input.update(cx, |input, cx| input.set_text(text, cx));
            }
            return;
        }
        self.open_editor(row, EditTarget::Core(column), window, cx);
    }

    /// Open a cell that `AppState::editing` does not name, closing whatever
    /// cell was open first.
    fn open_own_editor(&mut self, row: usize, target: CellTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_editor(true, cx);
        if self.state().read(cx).editing.is_some() {
            self.state().edit(cx, |s| s.editing = None);
        }
        self.state().edit(cx, |s| s.select(row));
        self.open_editor(row, EditTarget::More(target), window, cx);
    }

    fn open_editor(&mut self, row: usize, target: EditTarget, window: &mut Window, cx: &mut Context<Self>) {
        let picker = matches!(target, EditTarget::Core(column) if is_picker(column));
        let (initial, edits) = {
            let s = self.state().read(cx);
            let initial = match target {
                // The links with their lag formats, which the plan's own
                // reading of the cell would turn into plain working time.
                EditTarget::Core(column) if picker => picker_text(s, row, column),
                EditTarget::Core(column) => initial_text(s, row, column),
                EditTarget::More(target) => target.editable_text(s, row),
            };
            (initial, s.picker_edits)
        };
        let input = cx.new(|cx| {
            let mut input = TextInput::new("", cx);
            input.set_text(initial, cx);
            input
        });
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let mut subscriptions = vec![cx.subscribe_in(&input, window, |this, input, event, _window, cx| {
            this.on_editor_event(input.clone(), *event, cx)
        })];
        if !picker {
            // Clicking anywhere else, the ribbon included, moves the focus,
            // and leaving a cell keeps what was typed in it.
            let focus = input.read(cx).focus_handle(cx);
            subscriptions.push(cx.on_blur(&focus, window, |this, _window, cx| {
                this.finish_editor(true, cx);
            }));
        }
        self.editor = Some(CellEditor {
            row,
            target,
            input,
            picker,
            seen_edits: edits,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    fn on_editor_event(&mut self, input: Entity<TextInput>, event: TextInputEvent, cx: &mut Context<Self>) {
        if self.editor.as_ref().is_none_or(|editor| editor.input != input) {
            return;
        }
        match event {
            TextInputEvent::Changed => {
                // What is being typed, for anybody else with this plan open.
                // Its own entity rather than a field on the plan, so a
                // keystroke never redraws the window, and never anywhere near
                // the change log: an abandoned edit must not become a
                // permanent record of something that never happened.
                let text = input.read(cx).text().to_string();
                self.shared.drafting.0.update(cx, |draft, _| *draft = Some(text));
            }
            TextInputEvent::Submit => {
                let row = self.editor.as_ref().map(|editor| editor.row);
                self.finish_editor(true, cx);
                // "Move selection after enter": on to the row below.
                if let Some(row) = row {
                    self.state().edit(cx, |s| {
                        if s.advanced.move_after_enter && row + 1 < s.project.tasks.len() {
                            s.select(row + 1);
                        }
                    });
                }
            }
            TextInputEvent::Cancel => self.finish_editor(false, cx),
            TextInputEvent::Leave(direction @ (Direction::Up | Direction::Down)) => {
                let row = self.editor.as_ref().map(|editor| editor.row);
                self.finish_editor(true, cx);
                if let Some(row) = row {
                    self.state().edit(cx, |s| {
                        let next = if matches!(direction, Direction::Up) { row.checked_sub(1) } else { Some(row + 1) };
                        if let Some(next) = next.filter(|next| *next < s.project.tasks.len()) {
                            s.select(next);
                        }
                    });
                }
            }
            // Left and Right never leave a cell editor, and Shift or Ctrl with
            // Enter, and Tab, have never meant anything in one.
            _ => {}
        }
    }

    /// Close the cell editor, keeping what was typed when `commit` says so.
    ///
    /// Safe to call however many ways an editor ends at once (Enter, then the
    /// blur that follows it): the first call takes the editor and the rest
    /// find nothing. If something else has already opened a different cell,
    /// that cell stays open; committing this one must not close it.
    fn finish_editor(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        EDITOR_CELL.with(|cell| cell.set(None));
        // Cleared however the editor goes. The cell is released by the same
        // act, so nobody is left looking at half a word somebody abandoned two
        // minutes ago.
        self.shared.drafting.0.update(cx, |draft, _| *draft = None);
        let text = editor.input.read(cx).text().to_string();
        let row = editor.row;
        let column = match editor.target {
            EditTarget::More(target) => {
                if commit {
                    self.state().edit(cx, |s| s.commit_target(row, target, &text));
                }
                cx.notify();
                return;
            }
            EditTarget::Core(column) => column,
        };
        // Names are corrected as Project's AutoCorrect corrects them, on the
        // way into the plan.
        let text = if commit && column == Column::Name {
            crate::dialogs::autocorrect::correct(&text, cx)
        } else {
            text
        };
        self.state().edit(cx, |s| {
            let after = s.editing.filter(|open| *open != (row, column));
            if commit {
                if row >= s.project.tasks.len() {
                    // The blank line at the bottom: typing there makes a task.
                    if !text.trim().is_empty() {
                        s.append_task(text.trim());
                    }
                } else if editor.picker && text == picker_text(s, row, column) {
                    // Only when it says something different from the plan.
                    // Ticking a box in the picker changes the plan and
                    // refreshes this text, and committing the text again on
                    // the way out would write the old value back over it.
                } else {
                    // The cells whose values the engine settles: a duration
                    // against the task type, and people through assign and
                    // unassign.
                    match column {
                        Column::Duration => s.commit_duration(row, &text),
                        Column::Resources => s.commit_resources(row, &text),
                        _ => s.commit_cell(row, column, &text),
                    }
                }
            }
            s.editing = after;
        });
        cx.notify();
    }

    // ---- hit testing --------------------------------------------------------

    /// How wide the locked first column is while the table is scrolled
    /// sideways; nothing when it is not locked or not scrolled.
    fn frozen(&self, s: &AppState) -> f64 {
        if s.lock_first_column && self.shift > 0.5 { s.columns.first().map_or(0.0, |c| c.width) } else { 0.0 }
    }

    fn columns_x(s: &AppState) -> Vec<f64> {
        let mut edge = 0.0;
        s.columns
            .iter()
            .map(|column| {
                let left = edge;
                edge += column.width;
                left
            })
            .collect()
    }

    fn hit(&self, at: Point<Pixels>, cx: &App) -> Option<Hit> {
        let body = self.body.get()?;
        if !body.contains(&at) {
            return None;
        }
        let top = self.shared.grid_scroll.0.read(cx).top;
        let along = f64::from(f32::from(at.x - body.origin.x));
        let s = self.state().read(cx);
        // Over a locked first column the table has not moved.
        let x = if along < self.frozen(s) { along } else { along + self.shift };
        let y = f64::from(f32::from(at.y - body.origin.y)) + top;
        if y < 0.0 {
            return None;
        }
        let line = (y / ROW_H).floor() as usize;
        let s = self.state().read(cx);
        let mut edge = 0.0;
        let mut column = None;
        for (index, spec) in s.columns.iter().enumerate() {
            edge += spec.width;
            if x < edge {
                column = Some(index);
                break;
            }
        }
        Some(Hit { line, x, within: y - line as f64 * ROW_H, column })
    }

    fn body_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A click on the open editor's own cell belongs to the editor.
        if self.editor.is_some() && editor_cell_contains(event.position) {
            return;
        }
        let Some(hit) = self.hit(event.position, cx) else {
            return;
        };
        // A click anywhere else in the table is the editor losing the focus,
        // and is handled as that first, so the cell it was editing is
        // committed before whatever this click does next.
        self.finish_editor(true, cx);

        let (tasks, line, summary, collapsed_at, own) = {
            let s = self.state().read(cx);
            let spec = hit.column.and_then(|index| s.columns.get(index));
            // A column of a field `Field` does not list, and the editor its
            // cells open: these are opened here rather than through
            // `AppState::editing`.
            let own = spec.map(|spec| (spec.key, target_for(spec, &s.project)));
            let line = self.rows.get(hit.line).cloned();
            let (summary, twisty_at) = match &line {
                Some(GroupRow::Task(index)) => {
                    let x = Self::columns_x(s);
                    let at = hit.column.map_or(0.0, |c| x[c]);
                    (
                        s.project.is_summary(*index),
                        at + 6.0 + s.project.tasks[*index].outline_level as f64 * 12.0,
                    )
                }
                _ => (false, 0.0),
            };
            (s.project.tasks.len(), line, summary, twisty_at, own)
        };
        let Some((key, target)) = own else {
            return;
        };
        let (field, extra) = match key {
            ColumnKey::Core(field) => (Some(field), None),
            ColumnKey::Task(field) => (None, Some(field)),
        };
        let state = self.state().clone();
        match line {
            None if hit.line == self.rows.len() => {
                // The blank line at the bottom, where typing creates a task.
                if field == Some(Field::Name) {
                    state.edit(cx, |s| s.editing = Some((tasks, Column::Name)));
                }
            }
            None | Some(GroupRow::Band { .. }) => {}
            Some(GroupRow::Task(index)) => {
                let (x, y) = (f64::from(f32::from(event.position.x)), f64::from(f32::from(event.position.y)));
                if event.click_count >= 2 {
                    // Yes/No fields flip on a double click, as Effort Driven
                    // does, and the hyperlink fields open Insert Hyperlink.
                    if let Some(flag @ (Field::HideBar | Field::Rollup)) = field {
                        state.edit(cx, |s| {
                            s.select(index);
                            let on = flag.value(&s.project, index, s.date_pattern()) == "Yes";
                            s.commit_target(index, CellTarget::Core(flag), if on { "No" } else { "Yes" });
                        });
                        return;
                    }
                    if matches!(field, Some(Field::Hyperlink | Field::HyperlinkAddress)) {
                        state.edit(cx, |s| {
                            s.select(index);
                            s.dialog = Some(Dialog::Hyperlink);
                        });
                        return;
                    }
                    if extra == Some(TaskField::EffortDriven) {
                        state.edit(cx, |s| {
                            s.select(index);
                            s.toggle_effort_driven(index);
                        });
                        return;
                    }
                    if let Some(EditTarget::More(target)) = target {
                        self.open_own_editor(index, target, window, cx);
                        return;
                    }
                    if extra.is_some() {
                        // Worked out rather than typed: the task's own
                        // information, as any other read-only cell opens.
                        state.edit(cx, |s| s.dialog = Some(Dialog::TaskInformation(index)));
                        return;
                    }
                    let Some(field) = field else {
                        return;
                    };
                    match field {
                        // These open a picker, not a text box.
                        field if popup_column(field).is_some() => {
                            let column = popup_column(field).unwrap_or(Column::Predecessors);
                            state.edit(cx, |s| s.edit_cell_at(index, column, x, y));
                        }
                        Field::TaskMode => state.edit(cx, |s| {
                            let next = if s.project.tasks[index].mode == TaskMode::Auto {
                                TaskMode::Manual
                            } else {
                                TaskMode::Auto
                            };
                            s.select(index);
                            s.set_task_mode(next);
                        }),
                        field => state.edit(cx, |s| match editor_for(field) {
                            // "Edit directly in cell" off: the task's own
                            // form, rather than a text box in the cell.
                            Some(_) if !s.advanced.edit_in_cell => s.dialog = Some(Dialog::TaskInformation(index)),
                            Some(column) => s.editing = Some((index, column)),
                            // A recurring task opens the series, as it does in
                            // Project, rather than the summary row's own form.
                            None if s.project.tasks[index].recurrence.is_some() => {
                                s.dialog = Some(Dialog::RecurringTask(Some(index)))
                            }
                            None => s.dialog = Some(Dialog::TaskInformation(index)),
                        }),
                    }
                    return;
                }
                // The twisty in front of a summary's name folds it.
                if field == Some(Field::Name) && summary && (collapsed_at - 2.0..collapsed_at + 14.0).contains(&hit.x) {
                    state.edit(cx, |s| s.toggle_collapse(index));
                    return;
                }
                let toggle = event.modifiers.control || event.modifiers.platform;
                let extend = event.modifiers.shift;
                state.edit(cx, |s| {
                    // Which column the cursor is on, for the commands that act
                    // on a column rather than a whole row. A column of a field
                    // `Field` does not list has nothing for them to act on.
                    s.fill_field = field;
                    // Predecessors and resources name other rows, so one click
                    // opens the list rather than making the planner recall a
                    // number.
                    if let Some(column) = field.and_then(popup_column) {
                        s.select(index);
                        s.edit_cell_at(index, column, x, y);
                    } else if toggle {
                        s.toggle_selection(index);
                    } else if extend {
                        s.extend_selection(index);
                    } else if field == Some(Field::Id) {
                        // The ID cell doubles as the drag handle, unless
                        // Options > Advanced turns cell drag and drop off.
                        s.select(index);
                        if s.advanced.drag_and_drop {
                            s.begin_drag(index);
                        }
                    } else {
                        s.select(index);
                    }
                });
            }
        }
    }

    fn body_context_menu(&mut self, event: &MouseDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.hit(event.position, cx) else {
            return;
        };
        if let Some(GroupRow::Task(index)) = self.rows.get(hit.line).cloned() {
            self.finish_editor(true, cx);
            let (x, y) = (f64::from(f32::from(event.position.x)), f64::from(f32::from(event.position.y)));
            self.state().edit(cx, |s| s.open_task_menu(index, x, y));
        }
    }

    fn body_mouse_move(&mut self, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.hit(event.position, cx) else {
            return;
        };
        let line = self.rows.get(hit.line).cloned();
        let hovered = match line {
            Some(GroupRow::Task(index)) => Some(index),
            _ => None,
        };
        if *self.shared.hovered.0.read(cx) != hovered {
            self.shared.hovered.0.update(cx, |at, cx| {
                *at = hovered;
                cx.notify();
            });
        }
        let (dragging, drop_target, last) = {
            let s = self.state().read(cx);
            (s.drag_row.is_some(), s.drop_target, s.project.tasks.len().checked_sub(1))
        };
        match line {
            Some(GroupRow::Task(index)) => {
                // Where this planner's pointer is, for the others in a live
                // session. Kept out of the plan's state so that moving a mouse
                // across the table does not redraw it; the live timer picks it
                // up a few times a second.
                let at = self.state().read(cx).table_pointer(index, hit.x);
                if *self.shared.pointing.0.read(cx) != Some(at) {
                    self.shared.pointing.0.update(cx, |pointing, _| *pointing = Some(at));
                }
                if dragging && self.column_drag.is_none() {
                    let target = (index, drop_zone(hit.within));
                    if drop_target != Some(target) {
                        self.state().edit(cx, |s| s.hover_drop(target.0, target.1));
                    }
                }
            }
            // Past the last row, the block goes to the end.
            None if dragging && hit.line >= self.rows.len() => {
                if let Some(last) = last
                    && drop_target != Some((last, DropWhere::Below))
                {
                    self.state().edit(cx, |s| s.hover_drop(last, DropWhere::Below));
                }
            }
            _ => {}
        }
    }

    fn body_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let (mut across, mut down) = viewport::wheel_travel(event);
        // A mouse has one wheel; Shift turns it sideways.
        if event.modifiers.shift && across == 0.0 {
            across = down;
            down = 0.0;
        }
        if down != 0.0 {
            viewport::scroll_rows(&self.shared.grid_scroll, down, self.rows.len(), cx);
        }
        if across != 0.0 {
            self.shift_to(self.shift + across, cx);
        }
        cx.stop_propagation();
    }

    /// How wide the body is, from its last paint.
    fn port_width(&self) -> f64 {
        self.body.get().map_or(viewport::ASSUMED_WIDTH, |b| f64::from(f32::from(b.size.width)))
    }

    fn shift_to(&mut self, to: f64, cx: &mut Context<Self>) {
        let reach = self.state().read(cx).grid_width();
        let next = to.clamp(0.0, (reach - self.port_width()).max(0.0));
        if (next - self.shift).abs() >= 0.5 {
            self.shift = next;
            cx.notify();
        }
    }

    // ---- drags --------------------------------------------------------------

    fn dragging(&self, cx: &App) -> bool {
        self.column_drag.is_some()
            || self.title_drag.is_some()
            || self.rail_drag.is_some()
            || self.state().read(cx).drag_row.is_some()
    }

    fn drag_moved(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let x = f32::from(at.x);
        if let Some((column, from_x, from_width)) = self.column_drag {
            let moved = x as f64 - from_x;
            self.state().edit(cx, |s| s.set_column_width(column, from_width + moved));
        }
        if let Some((from_x, from_shift)) = self.rail_drag {
            // The thumb stands for the pane as a share of the table, so one
            // pixel of thumb is worth content-over-port pixels of table.
            let port = self.port_width();
            let reach = self.state().read(cx).grid_width();
            if port > 1.0 && reach > port {
                self.shift_to(from_shift + (x - from_x) as f64 * reach / port, cx);
            }
        }
        if let Some(mut drag) = self.title_drag
            && (drag.to.is_some() || (x - drag.start_x).abs() > 4.0)
        {
            let target = self.body.get().map(|body| {
                let along = f64::from(f32::from(at.x - body.origin.x)) + self.shift;
                let s = self.state().read(cx);
                let mut edge = 0.0;
                let mut found = s.columns.len().saturating_sub(1);
                for (index, spec) in s.columns.iter().enumerate() {
                    edge += spec.width;
                    if along < edge {
                        found = index;
                        break;
                    }
                }
                if along < 0.0 { 0 } else { found }
            });
            if target != drag.to {
                drag.to = target.or(Some(drag.from));
                self.title_drag = Some(drag);
                cx.notify();
            }
        }
    }

    fn drag_ended(&mut self, cx: &mut Context<Self>) {
        self.column_drag = None;
        self.rail_drag = None;
        if let Some(drag) = self.title_drag.take()
            && let Some(to) = drag.to
            && to != drag.from
        {
            // One step at a time through the same command the column menu's
            // Move Left and Move Right use, so a dragged column is recorded
            // exactly as a moved one is.
            self.state().edit(cx, |s| {
                let mut at = drag.from;
                while at != to {
                    let step: isize = if to > at { 1 } else { -1 };
                    s.move_column(at, step);
                    at = (at as isize + step) as usize;
                }
            });
        }
        if self.state().read(cx).drag_row.is_some() {
            // A row drag can end anywhere.
            self.state().edit(cx, |s| s.finish_drag());
        }
        cx.notify();
    }

    /// Listeners on the whole window while a drag lasts.
    fn drag_sheet(grid: WeakEntity<Self>) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moving = grid.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = moving.update(cx, |this, cx| this.drag_moved(event.position, cx));
                    }
                });
                let ending = grid.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = ending.update(cx, |this, cx| this.drag_ended(cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    // ---- drawing ------------------------------------------------------------

    fn heading(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let s = self.state().read(cx);
        let columns = s.columns.clone();
        let lines = (s.grid_rows, s.grid_columns);
        let starts = Self::columns_x(s);
        let table_width = s.grid_width();
        let drag = self.title_drag;
        // As tall as the chart's timescale beside it, so the rows line up.
        let header_h = crate::gantt::header_height(s);

        let looks: Vec<_> = columns.iter().map(|column| column.look(&s.project)).collect();
        let filtered_fields: Vec<Field> = columns
            .iter()
            .filter_map(|column| column.field())
            .filter(|field| !s.autofilter_ticked(*field).is_empty())
            .collect();
        let frozen = self.frozen(s);
        let heading = s.text_styles.style_of(aop_core::textstyle::StyleTarget::ColumnHeader);
        let palette = cx.theme().palette;
        let heading_bg = palette.resolve(&heading.background).filter(|_| !heading.background.trim().is_empty());
        let heading_ink = palette.resolve(&heading.colour).filter(|_| !heading.colour.trim().is_empty());
        let titles = columns.iter().zip(looks).enumerate().map(|(index, (column, look))| {
            let field = column.field();
            let state = self.state().clone();
            let grid = cx.entity().downgrade();
            let moving = drag.is_some_and(|d| d.to.is_some() && d.from == index);
            let landing = drag.is_some_and(|d| d.to == Some(index) && d.from != index);
            div()
                .id(("th", index))
                .flex_none()
                .relative()
                .w(px(column.width as f32))
                .h_full()
                .px(px(6.0))
                .py(px(2.0))
                .flex()
                .items_center()
                .map(|th| match look.title_align {
                    Align::Left => th,
                    Align::Centre => th.justify_center(),
                    Align::Right => th.justify_end(),
                })
                .overflow_hidden()
                .when(!look.wrap, |th| th.whitespace_nowrap())
                .bg(if landing { c.accent_dim } else { heading_bg.unwrap_or(c.grid_header) })
                .when_some(heading_ink, |th, ink| th.text_color(ink))
                .map(|th| styled_text(th, &heading))
                .when(moving, |th| th.opacity(0.5))
                .border_r_1()
                .border_b_1()
                .border_color(if lines.1 { c.grid_line } else { gpui::transparent_black() })
                .tooltip(Tooltip::text(look.description.clone()))
                .on_mouse_down(MouseButton::Right, move |event, _, cx| {
                    let (x, y) = (f64::from(f32::from(event.position.x)), f64::from(f32::from(event.position.y)));
                    state.edit(cx, |s| s.open_column_menu(index, x, y));
                    cx.stop_propagation();
                })
                .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                    let start_x = f32::from(event.position.x);
                    let double = event.click_count >= 2;
                    let _ = grid.update(cx, |this, cx| {
                        this.finish_editor(true, cx);
                        if double {
                            // Project opens Field Settings on a double click
                            // on a column's title.
                            this.title_drag = None;
                            this.state().edit(cx, |s| s.dialog = Some(Dialog::FieldSettings(index)));
                        } else {
                            this.title_drag = Some(TitleDrag { from: index, start_x, to: None });
                        }
                        cx.notify();
                    });
                })
                // Two columns are titled with a symbol unless they have been
                // given a title of their own; the rest with their name.
                .child(div().flex_1().min_w_0().flex().items_center().map(|th| match look.title_align {
                    Align::Left => th,
                    Align::Centre => th.justify_center(),
                    Align::Right => th.justify_end(),
                }).child(match field {
                    Some(Field::Indicators) if column.extra.title.is_none() => {
                        crate::icons::icon("col-indicators", 13.0, cx).into_any_element()
                    }
                    Some(Field::TaskMode) if column.extra.title.is_none() => {
                        crate::icons::icon("col-mode", 13.0, cx).into_any_element()
                    }
                    _ => div()
                        .overflow_hidden()
                        .when(!look.wrap, |title| title.text_ellipsis())
                        .when(look.wrap, |title| title.line_height(px(13.0)))
                        .child(look.title)
                        .into_any_element(),
                }))
                .children(field.filter(|f| autofilters(*f) && column.width >= 40.0).map(|f| {
                    let grid = cx.entity().downgrade();
                    let filtered = !filtered_fields.is_empty() && filtered_fields.contains(&f);
                    div()
                        .id(("autofilter", index))
                        .flex_none()
                        .ml(px(2.0))
                        .rounded(px(2.0))
                        .when(filtered, |b| b.bg(c.accent_dim))
                        .hover(move |b| b.bg(c.hover))
                        .tooltip(Tooltip::text(if filtered { "Filtered: AutoFilter" } else { "AutoFilter" }))
                        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                            cx.stop_propagation();
                            let at = event.position;
                            let _ = grid.update(cx, |this, cx| {
                                this.finish_editor(true, cx);
                                this.title_drag = None;
                                this.autofilter = Some((index, at));
                                cx.notify();
                            });
                        })
                        .child(
                            crate::icons::icon("caret-down", 11.0, cx)
                                .text_color(if filtered { c.accent } else { c.ink_faint }),
                        )
                }))
        });

        // The grips sit on the boundaries, half over each neighbour, so they
        // are drawn after every title: a title drawn later would cover the
        // half of the grip that reaches into it.
        let grips = columns.iter().enumerate().map(|(index, column)| {
            let edge = starts[index] + column.width;
            let state = self.state().clone();
            let grid = cx.entity().downgrade();
            let width = column.width;
            div()
                .id(("grip", index))
                .absolute()
                .top_0()
                .h_full()
                .left(px((edge - 5.0) as f32))
                .w(px(9.0))
                .cursor(CursorStyle::ResizeLeftRight)
                .group("grip")
                .tooltip(Tooltip::text("Drag to resize; double-click resets every column"))
                .child(
                    div()
                        .absolute()
                        .top(px(5.0))
                        .bottom(px(5.0))
                        .left(px(4.0))
                        .w(px(1.0))
                        .hover(move |line| line.bg(c.accent)),
                )
                .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                    cx.stop_propagation();
                    if event.click_count >= 2 {
                        state.edit(cx, |s| s.reset_columns());
                        return;
                    }
                    let from_x = f64::from(f32::from(event.position.x));
                    let _ = grid.update(cx, |this, cx| {
                        this.finish_editor(true, cx);
                        this.column_drag = Some((index, from_x, width));
                        cx.notify();
                    });
                })
        });

        let mut titles: Vec<AnyElement> = titles.map(|title| title.into_any_element()).collect();
        let first_title = (frozen > 0.0 && !titles.is_empty()).then(|| titles.remove(0));
        div()
            .flex_none()
            .h(px(header_h as f32))
            .w_full()
            .relative()
            .overflow_hidden()
            .bg(c.surface)
            .text_size(px(text::SMALL))
            .font_weight(FontWeight::MEDIUM)
            .text_color(c.ink_soft)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(-self.shift as f32))
                    .h_full()
                    .w(px(table_width as f32))
                    .flex()
                    .when(frozen > 0.0, |row| row.child(div().flex_none().w(px(frozen as f32))))
                    .children(titles)
                    .children(grips),
            )
            // Lock First Column: the first title stays put while the rest
            // scroll under it.
            .children(first_title.map(|first| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(px(frozen as f32))
                    .overflow_hidden()
                    .bg(c.grid_header)
                    .shadow_sm()
                    .child(first)
            }))
    }

    fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let reach = self.state().read(cx).grid_width();
        let port = self.port_width();
        let grid = cx.entity().downgrade();
        let shift = self.shift;
        let held = self.rail_drag.is_some();
        div()
            .flex_none()
            .h(px(RAIL_H as f32))
            .w_full()
            .relative()
            .bg(c.surface_2)
            .border_t_1()
            .border_color(c.line)
            .when_some(crate::panes::thumb_span(shift, port, reach), |rail, (from, share)| {
                rail.child(
                    div()
                        .id("grid-rail-thumb")
                        .absolute()
                        .bottom(px(2.0))
                        .h(px(7.0))
                        .min_w(px(24.0))
                        .left(gpui::relative(from as f32))
                        .w(gpui::relative(share as f32))
                        .rounded(px(5.0))
                        .bg(c.ink_faint)
                        .opacity(if held { 0.8 } else { 0.5 })
                        .hover(|thumb| thumb.opacity(0.8))
                        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                            cx.stop_propagation();
                            let x = f32::from(event.position.x);
                            let _ = grid.update(cx, |this, cx| {
                                this.rail_drag = Some((x, shift));
                                cx.notify();
                            });
                        }),
                )
            })
    }

    fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let scroll = *self.shared.grid_scroll.0.read(cx);
        let hovered = *self.shared.hovered.0.read(cx);
        let rows = self.rows.clone();
        let s = self.state().read(cx);
        let table_width = s.grid_width();
        let starts = Self::columns_x(s);
        // The blank line at the bottom is a line like any other for deciding
        // what is on screen.
        let lines = viewport::lines_in_view(scroll.top, scroll.height, rows.len() + 1);
        let frozen = self.frozen(s);
        let look = Look::of(s, c, hovered);
        let mut drawn: Vec<AnyElement> = Vec::with_capacity(lines.len());
        for line in lines {
            let y = line as f64 * ROW_H - scroll.top;
            let row = match rows.get(line) {
                Some(GroupRow::Band { label, count, work_minutes, cost, depth }) => {
                    band(&look, label, *count, *work_minutes, *cost, *depth, table_width)
                }
                Some(GroupRow::Task(index)) => self.task_row(s, &look, &starts, *index, cx),
                None => self.add_row(s, &look, cx),
            };
            drawn.push(
                div()
                    .absolute()
                    .top(px(y as f32))
                    .left(px(-self.shift as f32))
                    .w(px(table_width as f32))
                    .h(px(ROW_H as f32))
                    .child(row)
                    .into_any_element(),
            );
            // Lock First Column: the row's first cell again, unmoved, over the
            // scrolled row. Drawn under its own id so its cells do not share
            // the moving row's.
            if frozen > 0.0 {
                let copy = match rows.get(line) {
                    Some(GroupRow::Band { label, count, work_minutes, cost, depth }) => {
                        band(&look, label, *count, *work_minutes, *cost, *depth, table_width)
                    }
                    Some(GroupRow::Task(index)) => self.task_row(s, &look, &starts, *index, cx),
                    None => self.add_row(s, &look, cx),
                };
                drawn.push(
                    div()
                        .id(("frozen-row", line))
                        .absolute()
                        .top(px(y as f32))
                        .left_0()
                        .w(px(frozen as f32))
                        .h(px(ROW_H as f32))
                        .overflow_hidden()
                        .bg(c.surface)
                        .shadow_sm()
                        .child(div().w(px(table_width as f32)).h_full().child(copy))
                        .into_any_element(),
                );
            }
        }

        // Other people's pointers, in the rows' own coordinates and moved by
        // the same two numbers the rows are, so they travel with the rows they
        // are on and are clipped with them.
        let cursors = s.live.is_some().then(|| {
            div()
                .absolute()
                .top(px(-scroll.top as f32))
                .left(px(-self.shift as f32))
                .child(crate::cursors::table_cursors(s))
        });

        let body = self.body.clone();
        let grid_scroll = self.shared.grid_scroll.clone();
        let measure = canvas(
            move |bounds, _, cx| {
                body.set(Some(bounds));
                let height = f64::from(f32::from(bounds.size.height));
                if (grid_scroll.0.read(cx).height - height).abs() >= 0.5 {
                    // After this frame rather than during it: both panes read
                    // the height to decide what to draw.
                    let grid_scroll = grid_scroll.clone();
                    cx.defer(move |cx| viewport::measured(&grid_scroll, height, cx));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let _ = window;

        div()
            .id("grid-body")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(c.surface)
            .text_size(px(text::BODY))
            .text_color(c.ink)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::body_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::body_context_menu))
            .on_mouse_move(cx.listener(Self::body_mouse_move))
            .on_scroll(cx.listener(Self::body_scroll))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !*inside && this.shared.hovered.0.read(cx).is_some() {
                    this.shared.hovered.0.update(cx, |at, cx| {
                        *at = None;
                        cx.notify();
                    });
                }
            }))
            .child(measure)
            .children(drawn)
            .children(cursors)
    }

    fn task_row(&self, s: &AppState, look: &Look, starts: &[f64], index: usize, cx: &App) -> AnyElement {
        let c = look.c;
        let project = &s.project;
        let task = &project.tasks[index];
        let summary = project.is_summary(index);
        let selected = s.is_selected(index);
        let critical = s.show_critical && aop_core::issues::shows_as_critical(project, index);
        let dragging = s.drag_row == Some(index);
        let drop = s.drop_target.filter(|(target, _)| *target == index).map(|(_, mode)| mode);

        // The category's look first, then whatever the planner set on this row
        // on top. Only the parts actually set are applied: leaving one unset
        // means "the theme's", not "black".
        let style = s.text_styles.style_for(project, index);
        let palette = cx.theme().palette;
        let row_bg = if selected {
            Some(c.selection)
        } else if look.hovered == Some(index) {
            Some(c.hover)
        } else if s.is_highlighted(index) {
            // A highlight filter's mark (View, Highlight).
            Some(c.accent_dim)
        } else if style.background.trim().is_empty() {
            None
        } else {
            palette.resolve(&style.background)
        };
        let ink = if !task.active {
            c.ink_faint
        } else if style.colour.trim().is_empty() {
            c.ink
        } else {
            palette.resolve(&style.colour).unwrap_or(c.ink)
        };

        let cells = s.columns.iter().enumerate().map(|(position, column)| {
            let editing_here = self
                .editor
                .as_ref()
                .filter(|editor| editor.row == index && Some(editor.target) == target_for(column, project));
            let align = data_align(column);
            let cell = cell_frame(look, column.width, align);
            if let Some(editor) = editing_here {
                return self.editor_cell(look, editor, column.width, cx);
            }
            let field = match column.key {
                ColumnKey::Task(extra) => {
                    return task_field_cell(cell, project, index, extra, look, position).into_any_element();
                }
                ColumnKey::Core(field) => field,
            };
            let plain = |text: String| div().min_w_0().overflow_hidden().text_ellipsis().child(text).into_any_element();
            let body: AnyElement = match field {
                Field::Id => {
                    let heading = s.text_styles.style_of(aop_core::textstyle::StyleTarget::RowHeader);
                    let header_bg = palette.resolve(&heading.background).filter(|_| !heading.background.trim().is_empty());
                    let header_ink = palette.resolve(&heading.colour).filter(|_| !heading.colour.trim().is_empty());
                    return styled_text(cell, &heading)
                        .id(("rownum", index))
                        .justify_center()
                        .bg(if selected { c.accent_dim } else { header_bg.unwrap_or(c.grid_header) })
                        .text_color(if selected { c.accent_bright } else { header_ink.unwrap_or(c.ink_faint) })
                        .when(heading.size_pt <= 0.0, |cell| cell.text_size(px(text::SMALL)))
                        .cursor(CursorStyle::OpenHand)
                        .hover(move |cell| cell.bg(c.surface_4).text_color(c.accent_bright))
                        // A critical row is marked on its number, down the
                        // left edge, where it does not fight the row's colour.
                        .when(critical, |cell| {
                            cell.child(
                                div().absolute().left_0().top_0().h_full().w(px(2.0)).bg(c.bar_critical_edge),
                            )
                        })
                        .child(SharedString::from(format!("{}", index + 1)))
                        .into_any_element();
                }
                // Options > Advanced, "Show indicators" off: the column
                // stays, empty.
                Field::Indicators if !s.advanced.show_indicators => {
                    return cell.into_any_element();
                }
                Field::Indicators => {
                    let tip = indicator_tooltip(project, index, task.scheduled.cost, &look.currency);
                    return cell
                        .id(("ind", index))
                        .tooltip(Tooltip::text(tip))
                        .child(indicator_glyph(project, index, c))
                        .into_any_element();
                }
                Field::TaskMode => {
                    // A hand for placed by a person, a bolt for placed by the
                    // scheduler. Two triangles told you a row differed from its
                    // neighbour without saying how.
                    let auto = task.mode == TaskMode::Auto;
                    let label = task.mode.label();
                    return cell
                        .id(("mode", index))
                        .tooltip(Tooltip::text(label))
                        .child(
                            crate::icons::icon(if auto { "mode-auto" } else { "mode-manual" }, 13.0, cx)
                                .text_color(if auto { c.ink_faint } else { c.contextual }),
                        )
                        .into_any_element();
                }
                Field::Name => {
                    let indent = task.outline_level as f32 * 12.0;
                    let text = if task.name.is_empty() {
                        String::new()
                    } else if look.show_wbs {
                        format!("{}  {}", project.wbs(index), task.name)
                    } else {
                        task.name.clone()
                    };
                    // The twisty in front of the name takes its own room, and
                    // the indent takes more the deeper the task sits.
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .pl(px(indent))
                        .min_w_0()
                        .child(
                            div()
                                .w(px(12.0))
                                .flex_none()
                                .flex()
                                .justify_center()
                                .text_size(px(8.0))
                                .text_color(c.ink_faint)
                                .when(summary, |twisty| {
                                    twisty.child(if task.collapsed { "\u{25b6}" } else { "\u{25bc}" })
                                }),
                        )
                        .child(div().min_w_0().overflow_hidden().text_ellipsis().child(text))
                        .into_any_element()
                }
                // Yes/No fields read better as a tick than as the word.
                Field::Critical | Field::Milestone | Field::Summary | Field::Active | Field::HideBar | Field::Rollup => {
                    let on = field.value(project, index, look.pattern) == "Yes";
                    let colour = match field {
                        Field::Critical => c.warn,
                        Field::Active => c.ink_soft,
                        _ => c.accent,
                    };
                    div().when(on, |tick| tick.text_color(colour).child("\u{2713}")).into_any_element()
                }
                // Elapsed durations in elapsed units, links with their lag
                // formats, and WBS codes as the mask and typed codes make them.
                Field::Duration => plain(duration_text(project.duration_units(), task)),
                Field::Predecessors => plain(project.predecessor_text(task.id)),
                Field::Successors => plain(project.successor_text(task.id)),
                Field::Wbs => plain(self.wbs.get(index).cloned().unwrap_or_else(|| project.wbs(index))),
                _ => div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(field.value(project, index, look.pattern))
                    .into_any_element(),
            };
            cell.child(body).into_any_element()
        });

        // What a screen reader says for the row: its ID, name and dates, and
        // whether it is a summary, selected or critical.
        let spoken = {
            let task = &project.tasks[index];
            let mut said = format!(
                "Task {}, {}, {} to {}",
                task.id,
                task.name,
                crate::state::format_date(task.scheduled.start),
                crate::state::format_date(task.scheduled.finish)
            );
            if summary {
                said.push_str(", summary");
            }
            if task.scheduled.critical {
                said.push_str(", critical");
            }
            said
        };
        let mut row = div()
            .id(("task-row", index))
            .role(gpui::Role::Row)
            .aria_label(spoken)
            .aria_row_index(index + 1)
            .aria_selected(selected)
            .relative()
            .size_full()
            .flex()
            .text_color(ink)
            .when_some(row_bg, |row, bg| row.bg(bg))
            .when(summary, |row| row.font_weight(FontWeight::SEMIBOLD))
            .when(!task.active, |row| row.line_through())
            .when(dragging, |row| row.opacity(0.45))
            .children(cells);
        // Only the parts the planner actually set.
        if style.bold {
            row = row.font_weight(FontWeight::BOLD);
        }
        if style.italic {
            row = row.italic();
        }
        if style.underline {
            row = row.underline();
        }
        // A row nobody gave a family is set in the system's own sans serif,
        // the same family the Font box names for it.
        let family = style.family.trim();
        row = row.font_family(SharedString::from(if family.is_empty() {
            crate::fonts::system_default()
        } else {
            family
        }.to_string()));
        if style.size_pt > 0.0 {
            row = row.text_size(px(style.size_pt * 4.0 / 3.0));
        }
        let _ = starts;
        // Where a dragged row would land: a line above, a line below, or a box
        // around the row it would be nested under.
        row.when_some(drop, |row, mode| {
            row.child(match mode {
                DropWhere::Above => div().absolute().top_0().left_0().w_full().h(px(2.0)).bg(c.accent),
                DropWhere::Below => div().absolute().bottom_0().left_0().w_full().h(px(2.0)).bg(c.accent),
                DropWhere::Into => div().absolute().top_0().left_0().size_full().border_1().border_color(c.accent),
            })
        })
        .into_any_element()
    }

    /// The cell an editor has replaced.
    fn editor_cell(&self, look: &Look, editor: &CellEditor, width: f64, cx: &App) -> AnyElement {
        let c = look.c;
        let record = canvas(
            |bounds, _, _| EDITOR_CELL.with(|cell| cell.set(Some(bounds))),
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let caret = editor.picker.then(|| {
            let state = self.state().clone();
            // Says out loud that there is a list behind this cell. Clicking it
            // brings the list over to where the pointer is.
            div()
                .id("picker-caret")
                .flex_none()
                .w(px(16.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(c.ink_soft)
                .hover(move |caret| caret.text_color(c.accent_bright))
                .tooltip(Tooltip::text("Choose from a list"))
                .child(crate::icons::icon("caret-down", 12.0, cx).text_color(c.ink_soft))
                .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    let (x, y) = (f64::from(f32::from(event.position.x)), f64::from(f32::from(event.position.y)));
                    state.edit(cx, |s| {
                        s.popup_at = (x, y);
                    });
                })
        });
        cell_frame(look, width, Align::Left)
            .px(px(0.0))
            .font_weight(FontWeight::NORMAL)
            .child(record)
            .child(div().flex_1().min_w_0().child(editor.input.clone()))
            .children(caret)
            .into_any_element()
    }

    /// The blank row at the bottom, where typing creates a task.
    fn add_row(&self, s: &AppState, look: &Look, cx: &App) -> AnyElement {
        let c = look.c;
        let new_row = s.project.tasks.len();
        let cells = s.columns.iter().map(|column| {
            if let Some(editor) = self
                .editor
                .as_ref()
                .filter(|editor| editor.row == new_row && column.key == ColumnKey::Core(Field::Name))
            {
                return self.editor_cell(look, editor, column.width, cx);
            }
            let cell = cell_frame(look, column.width, Align::Left);
            match column.field() {
                Some(Field::Id) => cell
                    .justify_center()
                    .bg(c.grid_header)
                    .text_size(px(text::SMALL))
                    .child(SharedString::from(format!("{}", new_row + 1)))
                    .into_any_element(),
                Some(Field::Name) => cell.child(div().pl(px(12.0)).child("Click to add a task")).into_any_element(),
                _ => cell.into_any_element(),
            }
        });
        div()
            .size_full()
            .flex()
            .italic()
            .text_color(c.ink_faint)
            .children(cells)
            .into_any_element()
    }
}

/// What every row of one frame is drawn with, worked out once per frame.
struct Look {
    c: Colours,
    /// The hairline colour, or nothing when the grid lines are switched off.
    lines: Hsla,
    row_lines: Hsla,
    hovered: Option<usize>,
    show_wbs: bool,
    pattern: &'static str,
    currency: String,
}

impl Look {
    fn of(s: &AppState, c: Colours, hovered: Option<usize>) -> Self {
        Look {
            c,
            lines: if s.grid_columns { c.grid_line } else { gpui::transparent_black() },
            row_lines: if s.grid_rows { c.grid_line } else { gpui::transparent_black() },
            hovered,
            show_wbs: s.show_outline_number,
            pattern: s.date_pattern(),
            currency: s.project.currency_symbol.clone(),
        }
    }
}

/// An empty cell of the table: its width, its hairlines and its alignment.
fn cell_frame(look: &Look, width: f64, align: Align) -> gpui::Div {
    div()
        .flex_none()
        .relative()
        .w(px(width as f32))
        .h_full()
        .px(px(6.0))
        .flex()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .map(|cell| match align {
            Align::Left => cell,
            Align::Right => cell.justify_end(),
            Align::Centre => cell.justify_center(),
        })
        .border_r_1()
        .border_color(look.lines)
        .child(div().absolute().left_0().bottom_0().w_full().h(px(1.0)).bg(look.row_lines))
}

/// How a column's values sit, with Field Settings' Align data applied.
fn data_align(spec: &ColumnSpec) -> Align {
    spec.extra.data_align.unwrap_or_else(|| match spec.key {
        ColumnKey::Core(field) => field.align(),
        ColumnKey::Task(field) => field.align(),
    })
}

/// A cell of a field `Field` does not list.
///
/// A custom field with graphical indicators shows its indicator rather than
/// its value, as Project does, with the value and the indicator's meaning in
/// the tooltip; Yes/No fields read as a tick.
fn task_field_cell(
    cell: gpui::Div,
    project: &aop_core::Project,
    index: usize,
    field: TaskField,
    look: &Look,
    position: usize,
) -> gpui::Stateful<gpui::Div> {
    let c = look.c;
    let cell = cell.id(SharedString::from(format!("cell-{index}-{position}")));
    if let TaskField::Custom(slot) = field
        && let Some(indicator) = aop_core::formula::indicator_cell(project, index, slot)
    {
        let value = field.value(project, index, look.pattern);
        let tip = if indicator.meaning.trim().is_empty() { value } else { format!("{}: {value}", indicator.meaning) };
        return cell.tooltip(Tooltip::text(tip)).child(indicator.glyph);
    }
    let value = field.value(project, index, look.pattern);
    let flag = field == TaskField::EffortDriven
        || matches!(field, TaskField::Custom(slot) if slot.kind == aop_core::custom::CustomKind::Flag);
    if flag {
        let on = value.eq_ignore_ascii_case("yes");
        return cell.child(div().when(on, |tick| tick.text_color(c.accent).child("\u{2713}")));
    }
    cell.role(gpui::Role::Cell).aria_label(value.clone()).child(div().min_w_0().overflow_hidden().text_ellipsis().child(value))
}

/// A grouping band: a heading line with the group's totals.
fn band(look: &Look, label: &str, count: usize, work_minutes: i64, cost: f64, depth: usize, width: f64) -> AnyElement {
    let c = look.c;
    let indent = 12.0 + depth as f32 * 14.0;
    let noun = if count == 1 { "task" } else { "tasks" };
    let totals = format!(
        "{count} {noun}  \u{00b7}  {}  \u{00b7}  {}{cost:.2}",
        format_work(work_minutes),
        look.currency,
    );
    div()
        .w(px(width as f32))
        .h_full()
        .flex()
        .items_center()
        .pl(px(indent))
        .bg(c.grid_header)
        .border_b_1()
        .border_color(look.row_lines)
        .text_size(px(text::SMALL))
        .text_color(c.ink_soft)
        .whitespace_nowrap()
        .overflow_hidden()
        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c.ink).child(label.to_string()))
        .child(div().ml(px(10.0)).child(totals))
        .into_any_element()
}

/// What a cell's text box starts with.
fn initial_text(s: &AppState, row: usize, column: Column) -> String {
    let Some(task) = s.project.tasks.get(row) else {
        return String::new();
    };
    match column {
        Column::Name => task.name.clone(),
        // Dates are edited in an unambiguous form, whatever the display format
        // happens to be set to.
        Column::Start => task.scheduled.start.format("%Y-%m-%d").to_string(),
        Column::Finish => task.scheduled.finish.format("%Y-%m-%d").to_string(),
        Column::Duration => duration_text(s.project.duration_units(), task),
        Column::Predecessors | Column::Successors | Column::Resources => s.cell_text(row, column),
    }
}

fn indicator_glyph(project: &aop_core::Project, index: usize, c: Colours) -> AnyElement {
    use aop_core::view::tips::Indicator;
    let Some(mark) = Indicator::of(project, index) else {
        return div().into_any_element();
    };
    let ink = crate::paint::token(&c, mark.ink());
    let quiet = matches!(mark, Indicator::Critical { acknowledged: true });
    div().text_color(ink).when(quiet, |d| d.opacity(0.55)).child(mark.glyph()).into_any_element()
}

fn indicator_tooltip(project: &aop_core::Project, index: usize, cost: f64, currency: &str) -> String {
    aop_core::view::tips::indicator_tooltip(project, index, cost, currency, crate::state::date_pattern_in_use())
}

impl Render for TaskGrid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        // Narrowing a column can leave the table scrolled past its new edge.
        let reach = self.state().read(cx).grid_width();
        self.shift = self.shift.clamp(0.0, (reach - self.port_width()).max(0.0));
        let dragging = self.dragging(cx);
        let resizing = self.column_drag.is_some();
        let sheet = dragging.then(|| Self::drag_sheet(cx.entity().downgrade()));

        div()
            .id("task-grid")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(c.surface)
            .when(resizing, |grid| grid.cursor(CursorStyle::ResizeLeftRight))
            .child(self.heading(cx))
            .child(self.body(window, cx))
            .child(self.rail(cx))
            .children(sheet)
            .children(self.autofilter_menu(cx))
    }
}

/// Whether a column's heading offers an AutoFilter list: every field but the
/// ones drawn as symbols and the row number, as in Project.
fn autofilters(field: Field) -> bool {
    !matches!(field, Field::Id | Field::Indicators | Field::TaskMode)
}

/// How many values an AutoFilter list shows before it sends the planner to
/// More Filters.
const AUTOFILTER_VALUES: usize = 30;

impl TaskGrid {
    /// The open AutoFilter list: sort the view by the column, clear its
    /// filter, and tick the values to show.
    fn autofilter_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (index, at) = self.autofilter?;
        let s = self.state().read(cx);
        let column = s.columns.get(index)?;
        let field = column.field()?;
        let title = column.look(&s.project).title;
        let ticked = s.autofilter_ticked(field);
        let values = s.autofilter_values(field);
        let state = self.state().clone();
        let sort = |descending: bool| {
            let state = state.clone();
            move |_: &mut Window, cx: &mut App| {
                state.edit(cx, |s| s.set_view_sort(aop_core::tables::SortSpec::by(field, descending)))
            }
        };
        let mut items = vec![
            MenuItem::new("Sort Ascending").icon("sort").on_click(sort(false)),
            MenuItem::new("Sort Descending").icon("sort").on_click(sort(true)),
            MenuItem::separator(),
        ];
        if !ticked.is_empty() {
            let clearing = state.clone();
            items.push(
                MenuItem::new(format!("Clear Filter from {title}"))
                    .icon("clear")
                    .on_click(move |_, cx| clearing.edit(cx, |s| s.clear_autofilter(field))),
            );
        }
        let more = state.clone();
        items.push(MenuItem::new("Filters...").icon("filter").on_click(move |_, cx| more.edit(cx, |s| s.dialog = Some(Dialog::Filters))));
        items.push(MenuItem::separator());
        let shown = values.len().min(AUTOFILTER_VALUES);
        for value in values.into_iter().take(shown) {
            let toggling = state.clone();
            let caption = if value.trim().is_empty() { "(Blanks)".to_string() } else { value.clone() };
            items.push(
                MenuItem::new(caption)
                    .checked(ticked.contains(&value))
                    .on_click(move |_, cx| toggling.edit(cx, |s| s.toggle_autofilter(field, &value))),
            );
        }
        let grid = cx.entity().downgrade();
        Some(
            floating::menu(
                at,
                items,
                move |_, cx| {
                    let _ = grid.update(cx, |this, cx| {
                        this.autofilter = None;
                        cx.notify();
                    });
                },
                cx,
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;
    use aop_core::MINUTES_PER_DAY;

    /// A four row outline: Phase / Child A / Child B / Standalone, so exactly
    /// one of the four rows is a summary.
    fn outlined() -> AppState {
        let mut state = AppState::new();
        state.project.tasks.clear();
        state.project.links.clear();
        for name in ["Phase", "Child A", "Child B", "Standalone"] {
            state.project.push_task(name, MINUTES_PER_DAY);
        }
        state.project.tasks[1].outline_level = 1;
        state.project.tasks[2].outline_level = 1;
        state.reschedule();
        state
    }

    fn task_indices(rows: &[GroupRow]) -> Vec<usize> {
        rows.iter()
            .filter_map(|row| match row {
                &GroupRow::Task(index) => Some(index),
                GroupRow::Band { .. } => None,
            })
            .collect()
    }

    #[test]
    fn with_no_grouping_the_layout_is_the_visible_rows_and_nothing_more() {
        // Both panes lay out from `layout_rows`, so an ungrouped plan has to
        // come back exactly as `visible_rows` drew it: one extra or missing
        // line here would slide every bar in the chart off its row.
        let state = outlined();
        let layout = state.layout_rows();
        let visible = state.visible_rows();
        assert_eq!(task_indices(&layout), visible);
        assert_eq!(layout.len(), visible.len(), "no bands when nothing groups");
    }

    #[test]
    fn a_grouped_layout_still_holds_every_leaf_row_exactly_once() {
        // A band is a heading, not a task, so grouping adds lines without ever
        // dropping or repeating one of the rows the plan actually has.
        let mut state = outlined();
        state.set_group_by("duration");
        let layout = state.layout_rows();
        let leaves = (0..state.project.tasks.len())
            .filter(|&index| !state.project.is_summary(index))
            .count();
        assert_eq!(task_indices(&layout).len(), leaves);
        assert!(layout.len() > leaves, "the bands take lines of their own");
    }

    #[test]
    fn the_middle_of_a_row_nests_and_its_edges_insert() {
        assert_eq!(drop_zone(1.0), DropWhere::Above);
        assert_eq!(drop_zone(ROW_H / 2.0), DropWhere::Into);
        assert_eq!(drop_zone(ROW_H - 1.0), DropWhere::Below);
    }

    #[test]
    fn only_the_cells_that_name_other_rows_open_a_picker() {
        assert_eq!(popup_column(Field::Predecessors), Some(Column::Predecessors));
        assert_eq!(popup_column(Field::Successors), Some(Column::Successors));
        assert_eq!(popup_column(Field::ResourceNames), Some(Column::Resources));
        assert_eq!(popup_column(Field::Name), None);
        for field in [Field::Predecessors, Field::Successors, Field::ResourceNames] {
            assert!(is_picker(editor_for(field).unwrap()));
        }
    }

    #[test]
    fn work_wbs_and_the_newer_task_fields_open_an_editor_of_their_own() {
        let state = outlined();
        let project = &state.project;
        assert_eq!(target_for(&ColumnSpec::new(Field::Work), project), Some(EditTarget::More(CellTarget::Work)));
        assert_eq!(target_for(&ColumnSpec::new(Field::Wbs), project), Some(EditTarget::More(CellTarget::Wbs)));
        assert_eq!(
            target_for(&ColumnSpec::of_task_field(TaskField::Priority), project),
            Some(EditTarget::More(CellTarget::Task(TaskField::Priority)))
        );
        assert_eq!(target_for(&ColumnSpec::of_task_field(TaskField::LevelingDelay), project), None);
        assert_eq!(target_for(&ColumnSpec::new(Field::Duration), project), Some(EditTarget::Core(Column::Duration)));
    }
}

/// Bold, italic, underline, family and size from a Text Style, only where
/// set: an unset part leaves the theme's.
fn styled_text<E: Styled>(mut element: E, style: &aop_core::textstyle::TextStyle) -> E {
    if style.bold {
        element = element.font_weight(FontWeight::BOLD);
    }
    if style.italic {
        element = element.italic();
    }
    if style.underline {
        element = element.underline();
    }
    if !style.family.trim().is_empty() {
        element = element.font_family(SharedString::from(style.family.trim().to_string()));
    }
    if style.size_pt > 0.0 {
        element = element.text_size(px(style.size_pt * 4.0 / 3.0));
    }
    element
}

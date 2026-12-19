//! The views other than the Gantt chart.
//!
//! PORT: from dioxus-ref/src/views.rs
//!
//! `ViewHost` draws whichever single-pane view `state.view` names: the
//! resource sheet, task and resource usage, the network diagram, the
//! calendar, the team planner and the report pages. `SpellingPanel` is the
//! spelling checker that floats beside the plan.
//!
//! Every view here is worked out from the whole plan (a usage sheet flattens
//! every task and its bookings, the team planner packs every bar), and a plan
//! can have a hundred and fifty thousand rows. So what a view is built from is
//! worked out once per change to the plan and kept (`Built`), not once per
//! frame: the window redraws for a pointer moving over anything, and none of
//! that should cost a pass over the plan. What is drawn from it is only what
//! is on screen. The sheets are `viewport::virtual_rows`; the drawn views
//! (network, team planner) and the report tables cull against their scroll
//! position.
//!
//! The critical path report is drawn here as a page. The chart of the chain
//! beside it is the panes' business (`panes::Panes`), as it was the split's in
//! the old build.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime};
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, FocusHandle, Focusable, Hsla, MouseButton,
    PathBuilder, ScrollHandle, SharedString, Stateful, Subscription, TextAlign, TextRun,
    UniformListScrollHandle, Window, canvas, div, point, prelude::*, px, relative, size,
};

use aop_core::agile::{Basis, Metrics};
use aop_core::{
    CriticalStep, Resource, ResourceId, ResourceKind, format_duration, format_work,
};
#[cfg(test)]
use aop_core::Assignment;

use crate::controls::{Button, Checkbox, TextInput, TextInputEvent, Tooltip};
use crate::state::{AppState, Dialog, Edit, ViewKind, format_date};
use crate::theme::{ActiveTheme, Colours};
use crate::usage::{Detail, Key, Phasing, cell_text, column_label, column_width};
use crate::workspace::Shared;

// The views of the parity work, each in the module of the work that owns it
// (see `docs/MSP-PARITY.md`), so that work on one never touches this file.
pub(crate) mod forms;
pub(crate) mod gantt_format;
pub(crate) mod persisted;
mod relationship;
mod resource_graph;
pub(crate) mod view_format;

// ------------------------------------------------------------ cost rules

pub(crate) use aop_core::view::usage::booking_cost;
use aop_core::view::usage::booking_work;

// -------------------------------------------------------------- the host

/// What a view is drawn from, worked out once per change to the plan.
enum Built {
    ResourceSheet(Rc<SheetFigures>),
    TaskUsage(Rc<Vec<TaskLine>>, Rc<Phasing>),
    ResourceUsage(Rc<Vec<ResourceLine>>, Rc<Phasing>),
    Network(Rc<NetworkLayout>),
    Calendar(Rc<Vec<Month>>),
    Team(Rc<TeamLayout>),
    Agile(Rc<Metrics>),
    Critical(Rc<CriticalFigures>),
    Nothing,
}

/// Which cell an editor is open in.
#[derive(Debug, Clone, Copy, PartialEq)]
enum EditTarget {
    /// A Resource Sheet cell, by row and the field's key.
    Resource { index: usize, field: &'static str },
    /// A Work cell of a usage view: the line, the timescale column, and the
    /// minutes the cell held when the edit began.
    Usage { key: Key, column: usize, old: f64 },
}

/// The cell editor of the resource sheet and the usage views: which cell,
/// and the input in it.
struct CellEditor {
    target: EditTarget,
    input: Entity<TextInput>,
    /// Where the keyboard was before the editor took it, so it goes back
    /// there when the edit is over rather than to nowhere.
    prior: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

/// Whichever single-pane view `state.view` names.
pub struct ViewHost {
    shared: Shared,
    /// Set whenever the plan changes, so `built` is worked out again on the
    /// next frame rather than on every frame.
    stale: bool,
    built: Option<(ViewKind, Built)>,
    /// The palette `built` was worked out in. The team planner's layout
    /// carries its colours, and following the desktop between light and dark
    /// changes the palette without touching the plan.
    built_colours: Option<Colours>,
    editor: Option<CellEditor>,
    /// The scroll of the drawn views and the report pages. A fresh one per
    /// view, so switching views does not carry one view's position into
    /// another of a different size.
    scroll: ScrollHandle,
    list: UniformListScrollHandle,
    /// The Report tab's dashboards, which build off the interface thread and
    /// so keep their own state between frames.
    report: Entity<crate::reporting::ReportView>,
    /// The parity work's views, each its own entity with its own state.
    forms: Entity<forms::FormsView>,
    resource_graph: Entity<resource_graph::ResourceGraphView>,
    relationship: Entity<relationship::RelationshipView>,
    /// Which detail rows the usage views show under each line.
    details: Rc<Vec<Detail>>,
    /// The view this host always draws, for one in the Details pane;
    /// `None` draws whichever view the state names.
    pinned: Option<ViewKind>,
    /// The Add Details panel, when open, and the detail picked in it.
    add_details: Option<Option<Detail>>,
    /// The usage views' sideways scroll, read to draw only the timescale
    /// columns in sight.
    usage_x: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl ViewHost {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&shared.state, |this, _, cx| {
                this.stale = true;
                cx.notify();
            }),
            // Pointing at a row of the critical path lights up its bar in the
            // chart beside it, and the other way round.
            cx.observe(&shared.hovered.0, |_, _, cx| cx.notify()),
        ];
        Self {
            shared: shared.clone(),
            stale: true,
            built: None,
            built_colours: None,
            editor: None,
            scroll: ScrollHandle::new(),
            list: UniformListScrollHandle::new(),
            report: cx.new(|cx| crate::reporting::ReportView::new(shared, cx)),
            forms: cx.new(|cx| forms::FormsView::new(shared, window, cx)),
            resource_graph: cx.new(|cx| resource_graph::ResourceGraphView::new(shared, window, cx)),
            relationship: cx.new(|cx| relationship::RelationshipView::new(shared, window, cx)),
            details: Rc::new(vec![Detail::Work]),
            pinned: None,
            add_details: None,
            usage_x: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    /// A host that always draws `view`, whatever the state names: the
    /// Details pane's when a view is chosen for it.
    pub fn pinned(shared: &Shared, view: ViewKind, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut host = Self::new(shared, window, cx);
        host.pinned = Some(view);
        host
    }

    /// The view drawn: the pinned one, or the state's.
    fn shown(&self, cx: &App) -> ViewKind {
        self.pinned.unwrap_or(self.shared.state.read(cx).view)
    }

    /// Work out what the current view is drawn from, if the plan or the view
    /// changed since it last was.
    fn refresh(&mut self, view: ViewKind, cx: &App) {
        let same_view = self.built.as_ref().is_some_and(|(kind, _)| *kind == view);
        let same_colours = self.built_colours.as_ref() == Some(cx.colours());
        if same_view && same_colours && !self.stale {
            return;
        }
        self.built_colours = Some(*cx.colours());
        if !same_view {
            self.scroll = ScrollHandle::new();
            self.list = UniformListScrollHandle::new();
            self.usage_x = ScrollHandle::new();
        }
        self.stale = false;
        let s = self.shared.state.read(cx);
        let built = match view {
            ViewKind::ResourceSheet => Built::ResourceSheet(Rc::new(sheet_figures(s))),
            ViewKind::TaskUsage => Built::TaskUsage(
                Rc::new(task_lines(&s.project)),
                Rc::new(Phasing::build(&s.project, crate::usage::period_for(s.zoom), s.leveling.basis)),
            ),
            ViewKind::ResourceUsage => Built::ResourceUsage(
                Rc::new(resource_lines(&s.project)),
                Rc::new(Phasing::build(&s.project, crate::usage::period_for(s.zoom), s.leveling.basis)),
            ),
            ViewKind::NetworkDiagram | ViewKind::DescriptiveNetwork => Built::Network(Rc::new(network_layout(&s.project))),
            ViewKind::CalendarView => Built::Calendar(Rc::new(calendar_months(s))),
            ViewKind::TeamPlanner => Built::Team(Rc::new(team_layout(s, cx.colours()))),
            ViewKind::Burndown | ViewKind::Burnup | ViewKind::Velocity => {
                Built::Agile(Rc::new(aop_core::agile::metrics(&s.project, s.iteration_days)))
            }
            ViewKind::CriticalPath => Built::Critical(Rc::new(critical_figures(&s.project))),
            _ => Built::Nothing,
        };
        self.built = Some((view, built));
    }

    /// Open, keep or close the cell editor to match the state. For the
    /// resource sheet the state says which cell is being edited (so anything
    /// can start an edit); a usage cell's editor is opened by the cell itself
    /// and lasts while its view is up. The editor is this view's, because a
    /// text input is an entity with a focus and that has no place in the
    /// plan's state.
    fn reconcile_editor(&mut self, view: ViewKind, window: &mut Window, cx: &mut Context<Self>) {
        // The calendar is drawn by a free function the dispatch hands only
        // its figures, so the plan it edits is left where it can find it.
        PLAN.with(|plan| *plan.borrow_mut() = Some(self.shared.state.downgrade()));
        let wanted = {
            let s = self.shared.state.read(cx);
            match (view, s.selected_resource, s.editing_resource_field.as_deref()) {
                (ViewKind::ResourceSheet, Some(index), Some(field)) => {
                    editable_field(field).map(|field| EditTarget::Resource { index, field })
                }
                _ => None,
            }
        };
        let usage_view = matches!(view, ViewKind::TaskUsage | ViewKind::ResourceUsage);
        match (self.editor.as_ref().map(|e| e.target), wanted) {
            (Some(open), Some(target)) if open == target => {}
            (_, Some(target)) => self.open_editor(target, window, cx),
            (Some(EditTarget::Usage { .. }), None) if usage_view => {}
            (Some(_), None) => self.editor = None,
            (None, None) => {}
        }
    }

    fn open_editor(&mut self, target: EditTarget, window: &mut Window, cx: &mut Context<Self>) {
        let initial = {
            let s = self.shared.state.read(cx);
            match target {
                EditTarget::Resource { index, field } => match s.project.resources.get(index) {
                    Some(resource) => resource_edit_text(&s.project, resource, field),
                    None => return,
                },
                EditTarget::Usage { old, .. } => cell_text(Detail::Work, old, false, ""),
            }
        };
        let input = cx.new(|cx| {
            let mut input = TextInput::new("", cx);
            input.set_text(initial, cx);
            input.select_everything(cx);
            input
        });
        let prior = window.focused(cx);
        let focus = input.read(cx).focus_handle(cx);
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => this.finish_edit(true, Some(window), cx),
                TextInputEvent::Cancel => this.finish_edit(false, Some(window), cx),
                _ => {}
            }),
            // Clicking away keeps what was typed, as leaving a cell does in
            // every spreadsheet.
            cx.on_blur(&focus, window, |this, _, cx| this.finish_edit(true, None, cx)),
        ];
        // After this frame, so the input is in the tree when it takes the
        // keyboard.
        window.defer(cx, move |window, cx| window.focus(&focus, cx));
        self.editor = Some(CellEditor { target, input, prior, _subscriptions: subscriptions });
    }

    /// Open the editor on a usage view's Work cell.
    fn edit_usage_cell(&mut self, key: Key, column: usize, old: f64, window: &mut Window, cx: &mut Context<Self>) {
        self.open_editor(EditTarget::Usage { key, column, old }, window, cx);
        cx.notify();
    }

    /// End the cell edit, writing it to the plan when `keep`. Settles once:
    /// the editor is taken first, so the blur that follows a commit by Enter
    /// finds nothing left to commit.
    fn finish_edit(&mut self, keep: bool, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        let text = editor.input.read(cx).text().to_string();
        // A resource name is corrected as a task name is, on its way in.
        let text = match editor.target {
            EditTarget::Resource { field: "name", .. } if keep => crate::dialogs::autocorrect::correct(&text, cx),
            _ => text,
        };
        match editor.target {
            EditTarget::Resource { index, field } => self.shared.state.edit(cx, |s| {
                if keep {
                    s.set_resource_field(index, field, &text);
                }
                s.selected_resource = None;
                // Cleared too, or the next single click on a row would reopen
                // an editor in the same column.
                s.editing_resource_field = None;
            }),
            EditTarget::Usage { key, column, old } => {
                if keep {
                    self.shared.state.edit(cx, |s| {
                        let per_day = s.project.options.minutes_per_day;
                        match parse_work_cell(&text, per_day) {
                            Some(minutes) => s.set_usage_work_in(key, column, old, minutes),
                            None => s.note(format!("{} is not an amount of work. Type hours, such as 6h.", text.trim())),
                        }
                    });
                }
            }
        }
        if let (Some(window), Some(prior)) = (window, editor.prior.as_ref()) {
            window.focus(prior, cx);
        }
        cx.notify();
    }
}

thread_local! {
    /// The plan the views edit, for the parts drawn by free functions.
    static PLAN: std::cell::RefCell<Option<gpui::WeakEntity<AppState>>> = const { std::cell::RefCell::new(None) };
}

/// The plan the views edit, when a view has been drawn.
fn plan() -> Option<Entity<AppState>> {
    PLAN.with(|plan| plan.borrow().as_ref().and_then(|weak| weak.upgrade()))
}

/// Work typed into a usage cell, in minutes: hours by default as Project
/// reads a bare number there, or with a unit (m, h, d, w). Blank is none.
fn parse_work_cell(text: &str, minutes_per_day: i64) -> Option<f64> {
    let text = text.trim().to_lowercase();
    if text.is_empty() {
        return Some(0.0);
    }
    let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: f64 = number.parse().ok()?;
    let per = match unit.trim() {
        "" | "h" | "hr" | "hrs" | "hour" | "hours" => 60.0,
        "m" | "min" | "mins" | "minute" | "minutes" => 1.0,
        "d" | "day" | "days" => minutes_per_day as f64,
        "w" | "wk" | "wks" | "week" | "weeks" => minutes_per_day as f64 * 5.0,
        _ => return None,
    };
    (number >= 0.0).then_some(number * per)
}

/// The resource fields the sheet edits in place, by their key.
fn editable_field(field: &str) -> Option<&'static str> {
    resource_column(field).filter(|column| column.editable).map(|column| column.key)
}

impl Render for ViewHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.shown(cx);
        let owned: Option<gpui::AnyView> = match view {
            ViewKind::Report => Some(self.report.clone().into()),
            ViewKind::ResourceGraph => Some(self.resource_graph.clone().into()),
            ViewKind::RelationshipDiagram => Some(self.relationship.clone().into()),
            // Task Entry and Resource Allocation never get here: the panes
            // settle each into its top view and the Details pane (`forms::
            // settle`) as soon as it is set, before anything is drawn.
            ViewKind::TaskForm | ViewKind::ResourceForm => Some(self.forms.clone().into()),
            _ => None,
        };
        if let Some(owned) = owned {
            return div().size_full().flex().flex_col().overflow_hidden().child(owned);
        }
        self.refresh(view, cx);
        self.reconcile_editor(view, window, cx);
        let c = *cx.colours();

        let body: AnyElement = match self.built.as_ref().map(|(_, built)| built) {
            Some(Built::ResourceSheet(figures)) => self.resource_sheet(figures.clone(), c, cx),
            Some(Built::TaskUsage(lines, phasing)) => self.task_usage(lines.clone(), phasing.clone(), c, cx),
            Some(Built::ResourceUsage(lines, phasing)) => {
                self.resource_usage(lines.clone(), phasing.clone(), c, cx)
            }
            Some(Built::Network(layout)) => self.network(layout.clone(), c, cx),
            Some(Built::Calendar(months)) => calendar(months.clone(), c),
            Some(Built::Team(layout)) => self.team_planner(layout.clone(), c),
            Some(Built::Agile(metrics)) => self.report(view, metrics.clone(), c, cx),
            Some(Built::Critical(figures)) => self.critical_page(figures.clone(), c, cx),
            Some(Built::Nothing) | None => empty_state("Nothing to show in this view.", c).into_any_element(),
        };
        div().size_full().flex().flex_col().overflow_hidden().child(body)
    }
}

/// Said in the middle of a pane that has nothing to draw.
pub(crate) fn empty_state(text: &'static str, c: Colours) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .text_size(px(13.0))
        .line_height(relative(1.7))
        .text_color(c.ink_faint)
        .children(text.lines().map(|line| div().child(line)))
}

/// A hint under a sheet, saying what the empty sheet is for.
pub(crate) fn hint(text: &'static str, c: Colours) -> Div {
    div()
        .p(px(14.0))
        .text_size(px(11.0))
        .line_height(relative(1.5))
        .text_color(c.ink_soft)
        .child(text)
}

// ------------------------------------------------------------------ sheets

const SHEET_ROW_H: f32 = 22.0;
const SHEET_HEAD_H: f32 = 34.0;

/// The column heading row of a sheet.
pub(crate) fn sheet_head(widths: &[f32], titles: &[impl Into<SharedString> + Clone], c: Colours) -> Div {
    div().flex().flex_none().children(widths.iter().zip(titles).map(|(width, title)| {
        div()
            .w(px(*width))
            .h(px(SHEET_HEAD_H))
            .flex_none()
            .flex()
            .items_center()
            .px(px(7.0))
            .bg(c.grid_header)
            .border_r_1()
            .border_b_1()
            .border_color(c.grid_line)
            .text_size(px(11.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(c.ink_soft)
            .whitespace_nowrap()
            .child({
                let title: SharedString = title.clone().into();
                title
            })
    }))
}

/// One cell of a sheet row.
pub(crate) fn sheet_cell(width: f32, c: Colours) -> Div {
    div()
        .w(px(width))
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .px(px(7.0))
        .border_r_1()
        .border_b_1()
        .border_color(c.grid_line)
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
}

/// A sheet: a pinned heading over a virtualised list of rows, the pair
/// sliding sideways together when the window is narrower than the columns.
fn sheet(
    id: &'static str,
    widths: &[f32],
    titles: &[SharedString],
    count: usize,
    handle: &UniformListScrollHandle,
    c: Colours,
    row: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> Stateful<Div> {
    let total: f32 = widths.iter().sum();
    div()
        .id(id)
        .size_full()
        .overflow_x_scroll()
        .bg(c.surface)
        .text_size(px(12.0))
        .text_color(c.ink)
        .child(
            div()
                .w(px(total))
                .h_full()
                .flex()
                .flex_col()
                .child(sheet_head(widths, titles, c))
                .child(
                    crate::viewport::virtual_rows(SharedString::from(format!("{id}-rows")), count, row)
                        .track_scroll(handle)
                        .flex_1(),
                ),
        )
}

// ---- resource sheet

/// One field the Resource Sheet can show, under the name Project gives it.
struct ResColumn {
    /// The key the sheet's editor and the state know the field by.
    key: &'static str,
    /// Project's field name, which tables name their columns by and which is
    /// the column's heading unless the table gives another.
    name: &'static str,
    width: f32,
    /// Typed into on a double click. Totals worked out from the tasks are
    /// not.
    editable: bool,
}

const fn res(key: &'static str, name: &'static str, width: f32, editable: bool) -> ResColumn {
    ResColumn { key, name, width, editable }
}

/// Every resource field the sheet knows.
const RES_COLUMNS: [ResColumn; 36] = [
    res("id", "ID", 40.0, false),
    res("indicators", "Indicators", 34.0, false),
    res("name", "Resource Name", 190.0, true),
    res("kind", "Type", 80.0, true),
    res("material", "Material Label", 90.0, true),
    res("initials", "Initials", 70.0, true),
    res("group", "Group", 110.0, true),
    res("max", "Max. Units", 84.0, true),
    res("rate", "Std. Rate", 100.0, true),
    res("ovt", "Ovt. Rate", 100.0, true),
    res("per_use", "Cost/Use", 84.0, true),
    res("accrue", "Accrue At", 90.0, true),
    res("calendar", "Base Calendar", 120.0, true),
    res("code", "Code", 80.0, true),
    res("email", "Email Address", 160.0, true),
    res("generic", "Generic", 70.0, true),
    res("booking", "Booking Type", 96.0, true),
    res("active", "Active", 64.0, true),
    res("hyperlink", "Hyperlink", 120.0, true),
    res("address", "Hyperlink Address", 160.0, true),
    res("cost", "Cost", 100.0, false),
    res("baseline_cost", "Baseline Cost", 100.0, false),
    res("cost_variance", "Cost Variance", 100.0, false),
    res("actual_cost", "Actual Cost", 100.0, false),
    res("remaining_cost", "Remaining Cost", 100.0, false),
    res("work", "Work", 90.0, false),
    res("percent", "% Comp.", 70.0, false),
    res("overtime", "Overtime Work", 90.0, false),
    res("baseline_work", "Baseline Work", 90.0, false),
    res("work_variance", "Work Variance", 90.0, false),
    res("actual_work", "Actual Work", 90.0, false),
    res("remaining_work", "Remaining Work", 100.0, false),
    res("peak", "Peak", 70.0, false),
    res("overallocated", "Overallocated", 90.0, false),
    res("notes", "Notes", 200.0, true),
    res("booked", "Work Booked", 100.0, false),
];

/// The field a key or a Project field name stands for. Tables name fields
/// the way Project does, with the odd short form beside it.
fn resource_column(name: &str) -> Option<&'static ResColumn> {
    let wanted = name.trim();
    let alias = match wanted {
        "Name" => "Resource Name",
        "Material" => "Material Label",
        "Std Rate" | "Standard Rate" => "Std. Rate",
        "Ovt Rate" | "Overtime Rate" => "Ovt. Rate",
        "Max Units" | "Maximum Units" => "Max. Units",
        "Email" => "Email Address",
        other => other,
    };
    RES_COLUMNS.iter().find(|c| c.key == wanted || c.name.eq_ignore_ascii_case(alias))
}

/// The Entry table, which a plan that names no table shows.
const ENTRY_TABLE: [&str; 14] = [
    "ID",
    "Indicators",
    "Resource Name",
    "Type",
    "Material Label",
    "Initials",
    "Group",
    "Max. Units",
    "Std. Rate",
    "Ovt. Rate",
    "Cost/Use",
    "Accrue At",
    "Base Calendar",
    "Code",
];

/// The columns of the Resource Sheet's table, with the heading each is
/// shown under. A table the plan defines or edits wins over the built-in one
/// of the same name; fields the sheet does not know are left out rather
/// than drawn empty.
fn sheet_columns(project: &aop_core::Project) -> Vec<SheetColumn> {
    let table = crate::dialogs::tables::applied_resource_table(project);
    let mut columns: Vec<SheetColumn> = Vec::new();
    if table.columns.is_empty() {
        columns.extend(ENTRY_TABLE.iter().filter_map(|n| resource_column(n)).map(|c| (c, c.name.to_string(), c.width, None)));
        return columns;
    }
    // Project's sheets lead with the ID whatever the table says.
    if let Some(id) = resource_column("ID") {
        columns.push((id, id.name.to_string(), id.width, None));
    }
    for column in &table.columns {
        if let Some(known) = resource_column(&column.field).filter(|c| c.key != "id") {
            let title = if column.title.is_empty() { known.name.to_string() } else { column.title.clone() };
            let width = if column.width > 0.0 { column.width.max(30.0) } else { known.width };
            columns.push((known, title, width, column.align_data));
        }
    }
    columns
}

/// A column of the Resource Sheet: the field, its heading, its width, and
/// where its values sit when the table says (otherwise numbers to the right
/// and words to the left).
type SheetColumn = (&'static ResColumn, String, f32, Option<aop_core::tables::ColumnAlign>);

/// What the resource sheet adds up from the tasks, per resource by row.
#[derive(Default, Clone, Copy)]
struct ResourceTotals {
    work: f64,
    cost: f64,
    actual_work: f64,
    actual_cost: f64,
    baseline_work: f64,
    baseline_cost: f64,
    overtime: f64,
    /// The most units booked at any one time.
    peak: f64,
}

/// What the resource sheet shows beside each resource's own fields.
struct SheetFigures {
    columns: Vec<SheetColumn>,
    /// The rows in order, after the resource filter and group in force.
    lines: Vec<crate::filters::ResourceLine>,
    /// The resources a highlight filter marks.
    marked: HashSet<usize>,
    totals: Vec<ResourceTotals>,
    /// Booked past what they have. Called out in the warning colour, as in
    /// Project.
    over: Vec<bool>,
}

/// The most units a resource's bookings add up to at one instant, each
/// booking held at its units from start to finish.
fn peak_units(spans: &mut [(NaiveDateTime, NaiveDateTime, f64)]) -> f64 {
    let mut events: Vec<(NaiveDateTime, f64)> = Vec::with_capacity(spans.len() * 2);
    for (start, finish, units) in spans.iter() {
        if finish > start {
            events.push((*start, *units));
            events.push((*finish, -*units));
        }
    }
    // Ends sort before starts at the same instant: one task finishing where
    // the next begins is not a double booking.
    events.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let (mut now, mut peak) = (0.0_f64, 0.0_f64);
    for (_, change) in events {
        now += change;
        peak = peak.max(now);
    }
    peak
}

fn sheet_figures(s: &AppState) -> SheetFigures {
    let project = &s.project;
    let overallocated: HashSet<ResourceId> = s
        .report
        .as_ref()
        .map(|r| r.overallocations.iter().map(|o| o.resource).collect())
        .unwrap_or_default();
    let costs = aop_core::cost::CostSheet::build(project);
    let mut totals: HashMap<ResourceId, ResourceTotals> = HashMap::new();
    let mut spans: HashMap<ResourceId, Vec<(NaiveDateTime, NaiveDateTime, f64)>> = HashMap::new();
    for index in 0..project.tasks.len() {
        if project.is_summary(index) {
            continue;
        }
        let task = &project.tasks[index];
        let Some(phasing) = costs.task(index) else {
            continue;
        };
        let task_work: f64 = phasing.assignments.iter().filter(|a| a.kind == ResourceKind::Work).map(|a| a.work.total()).sum();
        let task_cost: f64 = phasing.assignments.iter().map(|a| a.cost.total()).sum();
        let done = task.percent_complete as f64 / 100.0;
        for phased in &phasing.assignments {
            let Some(assignment) = task.assignments.get(phased.assignment) else {
                continue;
            };
            let entry = totals.entry(phased.resource).or_default();
            let work = if phased.kind == ResourceKind::Work { phased.work.total() } else { 0.0 };
            let cost = phased.cost.total();
            entry.work += work;
            entry.cost += cost;
            // Actuals the planner entered on the assignment win; without them
            // the task's percent complete says how much is done, as Project
            // spreads it.
            entry.actual_work +=
                if assignment.actual_work_minutes > 0 { assignment.actual_work_minutes as f64 } else { work * done };
            entry.actual_cost += if assignment.actual_cost > 0.0 { assignment.actual_cost } else { cost * done };
            entry.overtime += assignment.overtime_work_minutes as f64;
            if let Some(base) = task.baselines[0].as_ref() {
                if task_work > 0.0 {
                    entry.baseline_work += base.work_minutes as f64 * work / task_work;
                }
                if task_cost > 0.0 {
                    entry.baseline_cost += base.cost * cost / task_cost;
                }
            }
            if phased.kind == ResourceKind::Work {
                spans.entry(phased.resource).or_default().push((
                    task.scheduled.start,
                    task.scheduled.finish,
                    assignment.units,
                ));
            }
        }
    }
    for (id, spans) in &mut spans {
        if let Some(entry) = totals.get_mut(id) {
            entry.peak = peak_units(spans);
        }
    }
    let shape = crate::filters::resource_view();
    SheetFigures {
        columns: sheet_columns(project),
        lines: crate::filters::resource_lines(project, &shape),
        marked: crate::filters::highlighted_resources(project, &shape),
        totals: project.resources.iter().map(|r| totals.get(&r.id).copied().unwrap_or_default()).collect(),
        over: project.resources.iter().map(|r| overallocated.contains(&r.id)).collect(),
    }
}

fn yes_no(value: bool) -> String {
    if value { "Yes".into() } else { "No".into() }
}

/// What a resource's cell shows.
fn resource_cell_text(
    project: &aop_core::Project,
    resource: &Resource,
    totals: &ResourceTotals,
    over: bool,
    key: &str,
) -> String {
    let money = |value: f64| format!("{}{value:.2}", project.currency_symbol);
    let work = |minutes: f64| {
        if resource.kind == ResourceKind::Work { format_work(minutes.round() as i64) } else { format!("{minutes:.2}") }
    };
    match key {
        "rate" => resource.rate_label(&project.currency_symbol),
        "ovt" => match resource.kind {
            ResourceKind::Work => format!("{}/hr", money(resource.overtime_rate)),
            _ => String::new(),
        },
        "per_use" if resource.kind == ResourceKind::Cost => String::new(),
        "per_use" => money(resource.cost_per_use),
        "max" if resource.kind != ResourceKind::Work => String::new(),
        "cost" => money(totals.cost),
        "baseline_cost" => money(totals.baseline_cost),
        "cost_variance" => money(totals.cost - totals.baseline_cost),
        "actual_cost" => money(totals.actual_cost),
        "remaining_cost" => money(totals.cost - totals.actual_cost),
        "work" | "booked" => work(totals.work),
        "percent" => {
            let percent = if totals.work > 0.0 { totals.actual_work / totals.work * 100.0 } else { 0.0 };
            format!("{percent:.0}%")
        }
        "overtime" => work(totals.overtime),
        "baseline_work" => work(totals.baseline_work),
        "work_variance" => work(totals.work - totals.baseline_work),
        "actual_work" => work(totals.actual_work),
        "remaining_work" => work(totals.work - totals.actual_work),
        "peak" if resource.kind != ResourceKind::Work => String::new(),
        "peak" => format!("{:.0}%", totals.peak * 100.0),
        "overallocated" => yes_no(over),
        "indicators" => String::new(),
        other => resource_edit_text(project, resource, other),
    }
}

/// The text a resource field is edited as, which is also how the plain
/// fields are shown.
fn resource_edit_text(project: &aop_core::Project, resource: &Resource, key: &str) -> String {
    match key {
        "id" => project.resources.iter().position(|r| r.id == resource.id).map(|i| (i + 1).to_string()).unwrap_or_default(),
        "name" => resource.name.clone(),
        "kind" => resource.kind.label().to_string(),
        "material" => resource.material_label.clone(),
        "initials" => resource.initials.clone(),
        "group" => resource.group.clone(),
        "max" => project.options.units_text(resource.max_units),
        "rate" => format!("{:.2}", resource.standard_rate),
        "ovt" => format!("{:.2}", resource.overtime_rate),
        "per_use" => format!("{:.2}", resource.cost_per_use),
        "accrue" => resource.accrue_at.label().to_string(),
        "calendar" => {
            if resource.base_calendar.is_empty() {
                project.calendar.name.clone()
            } else {
                resource.base_calendar.clone()
            }
        }
        "code" => resource.code.clone(),
        "email" => resource.email.clone(),
        "generic" => yes_no(resource.generic),
        "booking" => resource.booking.label().to_string(),
        "active" => yes_no(resource.active),
        "hyperlink" => resource.hyperlink.as_ref().map(|h| h.text.clone()).unwrap_or_default(),
        "address" => resource.hyperlink.as_ref().map(|h| h.address.clone()).unwrap_or_default(),
        "notes" => resource.notes.lines().next().unwrap_or_default().to_string(),
        _ => String::new(),
    }
}

/// A money amount typed into a cell, with any currency sign or per-hour
/// suffix dropped.
fn parse_money(text: &str) -> Option<f64> {
    let cleaned: String = text.split('/').next().unwrap_or("").chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
    cleaned.parse().ok().filter(|v: &f64| v.is_finite())
}

/// Yes or No typed into a cell, as Project's Yes/No fields take it.
fn parse_yes_no(text: &str) -> Option<bool> {
    match text.trim().to_lowercase().as_str() {
        "yes" | "y" | "true" | "1" => Some(true),
        "no" | "n" | "false" | "0" => Some(false),
        _ => None,
    }
}

/// The member of `all` whose label the typed text starts, ignoring case,
/// so "pro" picks Prorated as Project's dropdowns do.
fn pick_label<T: Copy>(all: &[T], label: impl Fn(T) -> &'static str, text: &str) -> Option<T> {
    let typed = text.trim().to_lowercase();
    if typed.is_empty() {
        return None;
    }
    all.iter().copied().find(|item| label(*item).to_lowercase().starts_with(&typed))
}

impl AppState {
    /// Type a value into a Resource Sheet cell.
    ///
    /// The fields the macro vocabulary names go through its command so a
    /// script replays them; the rest are written to the log as a patch. Text
    /// the field cannot take (a rate of "fast") changes nothing, as Project
    /// refuses it.
    pub fn set_resource_field(&mut self, index: usize, key: &str, text: &str) {
        let Some(resource) = self.project.resources.get(index) else {
            return;
        };
        let text = text.trim();
        if resource_edit_text(&self.project, resource, key) == text {
            return;
        }
        if matches!(key, "name" | "initials" | "group" | "max" | "rate") {
            self.commit_resource_cell(index, key, text);
            return;
        }
        if key == "kind" {
            if let Some(kind) = pick_label(&ResourceKind::ALL, ResourceKind::label, text) {
                self.commit_resource_cell(index, key, kind.label());
            }
            return;
        }
        let calendars: Vec<String> =
            std::iter::once(self.project.calendar.name.clone()).chain(self.project.calendars.iter().map(|c| c.name.clone())).collect();
        let project_calendar = self.project.calendar.name.clone();
        let mut changed = self.project.resources[index].clone();
        let ok = match key {
            "material" => {
                changed.material_label = text.to_string();
                true
            }
            "code" => {
                changed.code = text.to_string();
                true
            }
            "email" => {
                changed.email = text.to_string();
                true
            }
            "ovt" => parse_money(text).map(|v| changed.overtime_rate = v).is_some(),
            "per_use" => parse_money(text).map(|v| changed.cost_per_use = v).is_some(),
            "accrue" => pick_label(&aop_core::AccrueAt::ALL, aop_core::AccrueAt::label, text).map(|v| changed.accrue_at = v).is_some(),
            "booking" => pick_label(&aop_core::BookingType::ALL, aop_core::BookingType::label, text).map(|v| changed.booking = v).is_some(),
            "generic" => parse_yes_no(text).map(|v| changed.generic = v).is_some(),
            "active" => parse_yes_no(text).map(|v| changed.active = v).is_some(),
            "calendar" => match calendars.iter().find(|name| name.eq_ignore_ascii_case(text)) {
                // The project calendar is kept as no name, which is what a
                // resource that never chose one says.
                Some(name) if *name == project_calendar => {
                    changed.base_calendar.clear();
                    true
                }
                Some(name) => {
                    changed.base_calendar = name.clone();
                    true
                }
                None => false,
            },
            "hyperlink" | "address" => {
                let mut link = changed.hyperlink.clone().unwrap_or_default();
                if key == "hyperlink" {
                    link.text = text.to_string();
                } else {
                    link.address = text.to_string();
                }
                changed.hyperlink = (!link.text.is_empty() || !link.address.is_empty()).then_some(link);
                true
            }
            "notes" => {
                // The sheet shows the first line; typing replaces that line
                // and keeps the rest of the note.
                let rest: Vec<&str> = changed.notes.lines().skip(1).collect();
                changed.notes = std::iter::once(text).chain(rest).collect::<Vec<_>>().join("\n");
                true
            }
            _ => false,
        };
        if !ok {
            self.note(format!("{text} is not a value this field takes."));
            return;
        }
        let name = changed.name.clone();
        self.checkpoint_unscripted();
        self.project.resources[index] = changed;
        self.status = format!("Changed {name}");
        self.reschedule();
        self.dirty = true;
    }
}

impl ViewHost {
    fn resource_sheet(&self, figures: Rc<SheetFigures>, c: Colours, cx: &App) -> AnyElement {
        let state = self.shared.state.clone();
        let count = state.read(cx).project.resources.len();
        let editor = self.editor.as_ref().and_then(|e| match e.target {
            EditTarget::Resource { index, field } => Some((index, field, e.input.clone())),
            EditTarget::Usage { .. } => None,
        });
        let widths: Vec<f32> = figures.columns.iter().map(|(_, _, w, _)| *w).collect();
        let titles: Vec<SharedString> = figures.columns.iter().map(|(_, t, _, _)| SharedString::from(t.clone())).collect();
        let lines = figures.lines.len();

        let table = sheet(
            "resource-sheet",
            &widths,
            &titles,
            // One more for the row that adds a resource.
            lines + 1,
            &self.list,
            c,
            move |line, _, cx| match figures.lines.get(line) {
                Some(crate::filters::ResourceLine::Heading(text, n)) => {
                    band_row(line, text, *n, figures.columns.iter().map(|(_, _, w, _)| *w).sum(), c)
                }
                Some(crate::filters::ResourceLine::Resource(index)) => {
                    resource_row(&state, &figures, editor.as_ref(), *index, c, cx)
                }
                // The row that adds one, under whatever the filter left.
                None => resource_row(&state, &figures, editor.as_ref(), count, c, cx),
            },
        );
        if count == 0 {
            // Nothing to scroll, so the hint can sit under the one row there is.
            return div()
                .size_full()
                .flex()
                .flex_col()
                .bg(c.surface)
                .child(div().h(px(SHEET_HEAD_H + SHEET_ROW_H)).flex_none().child(table))
                .child(hint(
                    "Add people, equipment or materials here, then book them onto tasks from the Resource Names column or the Assign Resources dialog.",
                    c,
                ))
                .into_any_element();
        }
        table.into_any_element()
    }
}

/// A group's heading across the Resource Sheet, as Project bands a grouped
/// sheet.
fn band_row(line: usize, text: &str, count: usize, width: f32, c: Colours) -> AnyElement {
    div()
        .id(("res-band", line))
        .flex()
        .items_center()
        .w(px(width))
        .h(px(SHEET_ROW_H))
        .px(px(7.0))
        .bg(c.grid_header)
        .border_b_1()
        .border_color(c.grid_line)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c.ink_soft)
        .child(format!("{text} ({count})"))
        .into_any_element()
}

fn resource_row(
    state: &Entity<AppState>,
    figures: &SheetFigures,
    editor: Option<&(usize, &'static str, Entity<TextInput>)>,
    index: usize,
    c: Colours,
    cx: &App,
) -> AnyElement {
    let s = state.read(cx);
    let columns = &figures.columns;
    let Some(resource) = s.project.resources.get(index) else {
        // The row that adds one.
        let add = state.clone();
        return div()
            .id(("res-add", index))
            .flex()
            .h(px(SHEET_ROW_H))
            .text_color(c.ink_faint)
            .italic()
            .children(columns.iter().enumerate().map(|(at, (column, _, width, _))| {
                let cell = sheet_cell(*width, c);
                if column.key == "id" {
                    cell.child(format!("{}", index + 1)).into_any_element()
                } else if column.key == "name" {
                    let add = add.clone();
                    cell.id(("res-add-cell", at))
                        .hover(move |st| st.bg(c.hover))
                        .on_click(move |_, _, cx| add.edit(cx, |s| s.add_resource("New Resource")))
                        .child("Click to add a resource")
                        .into_any_element()
                } else {
                    cell.into_any_element()
                }
            }))
            .into_any_element();
    };
    let selected = s.selected_resource == Some(index);
    let over = figures.over.get(index).copied().unwrap_or(false);
    let totals = figures.totals.get(index).copied().unwrap_or_default();

    let marked = figures.marked.contains(&index);
    let cell = |column: &'static ResColumn, width: f32, align: Option<aop_core::tables::ColumnAlign>| -> AnyElement {
        let field = column.key;
        if let Some((_, _, input)) = editor.filter(|(row, f, _)| *row == index && *f == field) {
            // Clicks inside the editor must not reach the row underneath:
            // selecting a row ends the edit, so moving the caret with the
            // mouse would otherwise throw away what was being typed.
            return sheet_cell(width, c)
                .id(SharedString::from(format!("res-edit-{field}")))
                .px(px(1.0))
                .on_click(|_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(input.clone())
                .into_any_element();
        }
        if field == "indicators" {
            let notes = !resource.notes.trim().is_empty();
            return sheet_cell(width, c)
                .gap(px(2.0))
                .when(over, |cell| cell.child(crate::icons::icon("warning", 12.0, cx).text_color(c.warn)))
                .when(notes, |cell| cell.child(crate::icons::icon("notes", 12.0, cx)))
                .into_any_element();
        }
        let shown = resource_cell_text(&s.project, resource, &totals, over, field);
        let numeric = !matches!(
            field,
            "name" | "kind" | "material" | "initials" | "group" | "accrue" | "calendar" | "code" | "email" | "booking"
                | "hyperlink" | "address" | "notes" | "generic" | "active" | "overallocated"
        );
        let base = match align {
            Some(aop_core::tables::ColumnAlign::Left) => sheet_cell(width, c),
            Some(aop_core::tables::ColumnAlign::Center) => sheet_cell(width, c).justify_center(),
            Some(aop_core::tables::ColumnAlign::Right) => sheet_cell(width, c).justify_end(),
            None => sheet_cell(width, c).when(numeric, |cell| cell.justify_end()),
        };
        if !column.editable {
            return base.child(shown).into_any_element();
        }
        let state = state.clone();
        base.id(SharedString::from(format!("res-{index}-{field}")))
            .on_click(move |event, _, cx| {
                if event.click_count() >= 2 {
                    // The cell's double click is an edit, not the row's
                    // dialog.
                    cx.stop_propagation();
                    state.edit(cx, |s| {
                        s.selected_resource = Some(index);
                        s.editing_resource_field = Some(field.to_string());
                    });
                }
            })
            .child(shown)
            .into_any_element()
    };

    let select = state.clone();
    let menu = state.clone();
    div()
        .id(("res-row", index))
        .flex()
        .h(px(SHEET_ROW_H))
        .when(over, |row| row.text_color(c.warn).font_weight(gpui::FontWeight::SEMIBOLD))
        .when(!resource.active, |row| row.text_color(c.ink_faint))
        .when(selected, |row| row.bg(c.selection))
        .when(!selected && marked, |row| row.bg(c.accent_dim))
        .when(!selected, |row| row.hover(move |st| st.bg(c.hover)))
        .on_click(move |event, _, cx| {
            if event.click_count() >= 2 {
                select.edit(cx, |s| {
                    s.selected_resource = Some(index);
                    s.editing_resource_field = None;
                    s.dialog = Some(Dialog::ResourceInformation { row: index, tab: 0 });
                });
            } else {
                select.edit(cx, |s| {
                    s.selected_resource = Some(index);
                    s.editing_resource_field = None;
                });
            }
        })
        .on_mouse_down(MouseButton::Right, move |event, _, cx| {
            let at = event.position;
            menu.edit(cx, |s| s.open_resource_menu(index, f32::from(at.x) as f64, f32::from(at.y) as f64));
        })
        .children(columns.iter().map(|(column, _, width, align)| cell(column, *width, *align)))
        .into_any_element()
}

// ---- task usage

const TASK_USAGE_WIDTHS: [f32; 6] = [46.0, 320.0, 100.0, 110.0, 130.0, 130.0];
const TASK_USAGE_TITLES: [&str; 6] = ["ID", "Task Name", "Work", "Duration", "Start", "Finish"];

use aop_core::view::usage::{ResourceLine, TaskLine, resource_line_key, task_line_key, task_lines};

impl ViewHost {
    fn task_usage(&self, lines: Rc<Vec<TaskLine>>, phasing: Rc<Phasing>, c: Colours, cx: &mut Context<Self>) -> AnyElement {
        let state = self.shared.state.clone();
        let count = lines.len();
        let height = self.details.len() as f32 * SHEET_ROW_H;
        let keys = lines.clone();
        let table = usage_table(
            self.shared.state.clone(),
            UsageSheet {
                id: "task-usage",
                widths: &TASK_USAGE_WIDTHS,
                titles: &TASK_USAGE_TITLES,
                count,
                details: self.details.clone(),
                phasing: phasing.clone(),
                editor: self.usage_editor(),
                host: cx.entity().downgrade(),
            },
            UsageScroll { list: &self.list, across: &self.usage_x },
            c,
            move |at, _, cx| task_usage_row(&state, lines[at], at, height, c, cx),
            move |at, project| task_line_key(project, keys[at]).map(|(key, units)| (key, units, None)),
        );
        let currency = self.shared.state.read(cx).project.currency_symbol.clone();
        let budget = match (phasing.budget_cost(), phasing.budget_work_minutes()) {
            (cost, work) if cost > 0.0 || work > 0.0 => format!(
                "Project summary: Budget Cost {currency}{cost:.2}, Budget Work {}.",
                format_work(work.round() as i64)
            ),
            _ => String::new(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(c.surface)
            .child(self.detail_strip(budget, c, cx))
            .children(self.add_details_panel(c, cx))
            .child(div().flex_1().min_h_0().child(table))
            .into_any_element()
    }

    /// The usage cell being typed into, if any.
    fn usage_editor(&self) -> Option<(Key, usize, Entity<TextInput>)> {
        self.editor.as_ref().and_then(|e| match e.target {
            EditTarget::Usage { key, column, .. } => Some((key, column, e.input.clone())),
            EditTarget::Resource { .. } => None,
        })
    }

    /// The tick boxes choosing which details show under each line, as
    /// Project's Format tab Details group and Add Details dialog have them,
    /// and a note beside them.
    fn detail_strip(&self, note: String, c: Colours, cx: &mut Context<Self>) -> Div {
        let shown = self.details.clone();
        let host = cx.entity().downgrade();
        div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap_x(px(14.0))
            .gap_y(px(4.0))
            .px(px(10.0))
            .py(px(6.0))
            .min_h(px(30.0))
            .border_b_1()
            .border_color(c.line)
            .text_size(px(11.0))
            .text_color(c.ink_soft)
            .child("Details:")
            .children(Detail::ALL.iter().map(|detail| {
                let detail = *detail;
                let on = shown.contains(&detail);
                Checkbox::new(SharedString::from(format!("usage-detail-{}", detail.label())), on)
                    .label(detail.label())
                    .on_toggle({
                        let host = host.clone();
                        move |on, _, cx| {
                            let _ = host.update(cx, |this, cx| {
                                // Kept in the order they were shown, as Add Details orders them.
                                let mut details: Vec<Detail> = this.details.as_ref().clone();
                                if on {
                                    aop_core::view::usage::show_detail(&mut details, detail);
                                } else {
                                    aop_core::view::usage::hide_detail(&mut details, detail);
                                }
                                this.details = Rc::new(details);
                                cx.notify();
                            });
                        }
                    })
            }))
            .child(Button::new("usage-add-details", "Add Details...").on_click(cx.listener(|this, _, _, cx| {
                this.add_details = if this.add_details.is_some() { None } else { Some(None) };
                cx.notify();
            })))
            .child(div().text_color(c.ink_faint).child("Double-click a Work cell to type hours into it."))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(note))
    }
}

impl ViewHost {
    /// Project's Add Details dialog, as a panel under the strip: the details
    /// not shown, the ones shown in their order, and Show, Hide and Move.
    fn add_details_panel(&self, c: Colours, cx: &mut Context<Self>) -> Option<Div> {
        let picked = self.add_details?;
        let shown = self.details.clone();
        let item = |detail: Detail, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("add-detail-{}", detail.label())))
                .px(px(6.0))
                .py(px(2.0))
                .cursor_pointer()
                .when(picked == Some(detail), |row| row.bg(c.selection))
                .hover(move |row| row.bg(c.hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.add_details = Some(Some(detail));
                    cx.notify();
                }))
                .child(detail.label())
        };
        let list = |title: &'static str, items: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .w(px(200.0))
                .child(div().text_color(c.ink_soft).mb(px(4.0)).child(title))
                .child(div().flex().flex_col().h(px(150.0)).overflow_hidden().border_1().border_color(c.line).children(items))
        };
        let available: Vec<AnyElement> =
            Detail::ALL.iter().filter(|d| !shown.contains(d)).map(|d| item(*d, cx).into_any_element()).collect();
        let showing: Vec<AnyElement> = shown.iter().map(|d| item(*d, cx).into_any_element()).collect();
        let act = |id: &'static str, label: &'static str, change: fn(&mut Vec<Detail>, Detail), cx: &mut Context<Self>| {
            Button::new(id, label).disabled(picked.is_none()).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(Some(detail)) = this.add_details {
                    let mut details = this.details.as_ref().clone();
                    change(&mut details, detail);
                    this.details = Rc::new(details);
                    cx.notify();
                }
            }))
        };
        Some(
            div()
                .flex()
                .flex_none()
                .gap(px(12.0))
                .px(px(10.0))
                .py(px(8.0))
                .border_b_1()
                .border_color(c.line)
                .text_size(px(11.0))
                .child(list("Available fields", available))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .pt(px(18.0))
                        .child(act("add-detail-show", "Show >>", aop_core::view::usage::show_detail, cx))
                        .child(act("add-detail-hide", "<< Hide", aop_core::view::usage::hide_detail, cx)),
                )
                .child(list("Show these fields", showing))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .pt(px(18.0))
                        .child(act("add-detail-up", "Move Up", |d, x| aop_core::view::usage::move_detail(d, x, true), cx))
                        .child(act("add-detail-down", "Move Down", |d, x| aop_core::view::usage::move_detail(d, x, false), cx))
                        .child(Button::new("add-detail-close", "Close").on_click(cx.listener(|this, _, _, cx| {
                            this.add_details = None;
                            cx.notify();
                        }))),
                ),
        )
    }
}

fn task_usage_row(state: &Entity<AppState>, line: TaskLine, at: usize, height: f32, c: Colours, cx: &App) -> AnyElement {
    let project = &state.read(cx).project;
    let w = TASK_USAGE_WIDTHS;
    let row = div().id(("tu", at)).flex().h(px(height)).hover(move |st| st.bg(c.hover));
    match line {
        TaskLine::Task { index } => {
            let Some(task) = project.tasks.get(index) else {
                return row.into_any_element();
            };
            let summary = project.is_summary(index);
            let indent = task.outline_level as f32 * 14.0;
            row.child(sheet_cell(w[0], c).child(format!("{}", index + 1)))
                .child(
                    sheet_cell(w[1], c)
                        .pl(px(indent + 6.0))
                        .when(summary, |cell| cell.font_weight(gpui::FontWeight::BOLD))
                        .child(task.name.clone()),
                )
                .child(sheet_cell(w[2], c).child(format_work(task.scheduled.work_minutes)))
                .child(sheet_cell(w[3], c).child(format_duration(task.scheduled.duration_minutes)))
                .child(sheet_cell(w[4], c).child(format_date(task.scheduled.start)))
                .child(sheet_cell(w[5], c).child(format_date(task.scheduled.finish)))
                .into_any_element()
        }
        TaskLine::Booking { task: index, assignment } => {
            let Some(task) = project.tasks.get(index) else {
                return row.into_any_element();
            };
            let Some(assignment) = task.assignments.get(assignment) else {
                return row.into_any_element();
            };
            let indent = task.outline_level as f32 * 14.0;
            let resource = project.resource(assignment.resource);
            let name = resource.map(|r| r.name.clone()).unwrap_or_default();
            // A material or a cost resource books no work, so hours beside it
            // would be a number the scheduler never counted.
            let work = match resource {
                Some(r) if r.kind == ResourceKind::Work => {
                    format_work(booking_work(r, assignment, task.duration_minutes))
                }
                _ => String::new(),
            };
            row.text_color(c.ink_soft)
                .child(sheet_cell(w[0], c))
                .child(sheet_cell(w[1], c).pl(px(indent + 28.0)).italic().child(name))
                .child(sheet_cell(w[2], c).child(work))
                .child(sheet_cell(w[3], c).child(project.options.units_text(assignment.units)))
                .child(sheet_cell(w[4], c).child(format_date(task.scheduled.start)))
                .child(sheet_cell(w[5], c).child(format_date(task.scheduled.finish)))
                .into_any_element()
        }
    }
}

// ---- the time-phased half of the usage views

/// The Details column between a usage sheet's fields and its timescale.
const DETAILS_W: f32 = 96.0;

/// What a usage line's time-phased cells are read from: the line, whether
/// its work is units rather than time, and the resource whose overbooked
/// periods are marked on it.
type UsageKey = Option<(Key, bool, Option<ResourceId>)>;

/// What a usage sheet shows: its element id, its field columns, how many
/// lines it has, which details each line breaks into, and the time-phased
/// values.
struct UsageSheet {
    id: &'static str,
    widths: &'static [f32],
    titles: &'static [&'static str],
    count: usize,
    details: Rc<Vec<Detail>>,
    phasing: Rc<Phasing>,
    /// The Work cell being typed into, if one is: its line, its column and
    /// the input.
    editor: Option<(Key, usize, Entity<TextInput>)>,
    /// The view, which opens the editor on a double click.
    host: gpui::WeakEntity<ViewHost>,
}

/// The scroll handles of a usage sheet: down the lines, and across the
/// periods.
struct UsageScroll<'a> {
    list: &'a UniformListScrollHandle,
    across: &'a ScrollHandle,
}

/// A usage sheet: the fields on the left as in `sheet`, then a Details
/// column, then one column per period of the shared timescale. Only the
/// columns scrolled into sight are drawn.
fn usage_table(
    state: Entity<AppState>,
    sheet: UsageSheet,
    scroll: UsageScroll,
    c: Colours,
    row: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    key: impl Fn(usize, &aop_core::Project) -> UsageKey + 'static,
) -> Stateful<Div> {
    let UsageSheet { id, widths, titles, count, details, phasing, editor, host } = sheet;
    let UsageScroll { list, across: hscroll } = scroll;
    let fields_w: f32 = widths.iter().sum();
    let column_w = column_width(phasing.period);
    let columns = phasing.periods.len();
    let total = fields_w + DETAILS_W + columns as f32 * column_w;
    let height = details.len() as f32 * SHEET_ROW_H;

    // The columns in sight, with a few either side so a scroll does not
    // arrive at blank cells.
    let in_sight = {
        let hscroll = hscroll.clone();
        move || {
            let scrolled = -f32::from(hscroll.offset().x);
            let width = f32::from(hscroll.bounds().size.width);
            let width = if width > 0.0 { width } else { crate::viewport::ASSUMED_WIDTH as f32 };
            let first = ((scrolled - fields_w - DETAILS_W) / column_w).floor().max(0.0) as usize;
            let last = ((scrolled + width - fields_w - DETAILS_W) / column_w).ceil().max(0.0) as usize + 2;
            (first.saturating_sub(2).min(columns), last.min(columns))
        }
    };
    let (first, last) = in_sight();
    let head_cell = |w: f32, text: String| {
        div()
            .w(px(w))
            .h(px(SHEET_HEAD_H))
            .flex_none()
            .flex()
            .items_center()
            .px(px(7.0))
            .bg(c.grid_header)
            .border_r_1()
            .border_b_1()
            .border_color(c.grid_line)
            .text_size(px(11.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(c.ink_soft)
            .whitespace_nowrap()
            .overflow_hidden()
            .child(text)
    };
    let head = div()
        .flex()
        .flex_none()
        .child(sheet_head(widths, titles, c))
        .child(head_cell(DETAILS_W, "Details".into()))
        .child(div().w(px(first as f32 * column_w)).flex_none())
        .children((first..last).map(|i| head_cell(column_w, column_label(phasing.period, phasing.periods[i]))));

    let rows = crate::viewport::virtual_rows(SharedString::from(format!("{id}-rows")), count, move |at, window, cx| {
        let fields = row(at, window, cx);
        let (first, last) = in_sight();
        let project = &state.read(cx).project;
        let line = key(at, project);
        let currency = project.currency_symbol.clone();
        let label_cell = div()
            .w(px(DETAILS_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_b_1()
            .border_color(c.grid_line)
            .text_size(px(11.0))
            .text_color(c.ink_soft)
            .when(line.is_some(), |cell| {
                cell.children(details.iter().map(|d| div().h(px(SHEET_ROW_H)).px(px(7.0)).flex().items_center().child(d.label())))
            });
        let values: Vec<Rc<Vec<f64>>> = match line {
            Some((k, _, _)) => details.iter().map(|d| phasing.values(project, k, *d)).collect(),
            None => Vec::new(),
        };
        // Work is typed on a task or an assignment, never on a summary or a
        // resource's total, which add up the lines under them.
        let typeable = match line {
            Some((Key::Task(index), false, _)) => !project.is_summary(index),
            Some((Key::Assignment { .. } | Key::Booking { .. }, false, _)) => true,
            _ => false,
        };
        let cells = (first..last).map(|i| {
            let overbooked = line.and_then(|(_, _, r)| r).is_some_and(|r| phasing.overloaded_in(r, i));
            div()
                .w(px(column_w))
                .h_full()
                .flex_none()
                .flex()
                .flex_col()
                .border_r_1()
                .border_b_1()
                .border_color(c.grid_line)
                .when(overbooked, |cell| cell.bg(c.danger_bg).text_color(c.danger))
                .children(details.iter().zip(values.iter()).enumerate().map(|(d, (detail, series))| {
                    let units = line.is_some_and(|(_, units, _)| units);
                    let value = series.get(i).copied().unwrap_or(0.0);
                    let cell = div()
                        .id(SharedString::from(format!("uc-{at}-{i}-{d}")))
                        .h(px(SHEET_ROW_H))
                        .px(px(5.0))
                        .flex()
                        .items_center()
                        .justify_end()
                        .whitespace_nowrap();
                    let Some((key, _, _)) = line.filter(|_| typeable && detail.is_editable()) else {
                        return cell.child(cell_text(*detail, value, units, &currency)).into_any_element();
                    };
                    if let Some((_, _, input)) = editor.as_ref().filter(|(k, column, _)| *k == key && *column == i) {
                        return cell
                            .px(px(1.0))
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(input.clone())
                            .into_any_element();
                    }
                    let host = host.clone();
                    cell.hover(move |st| st.bg(c.hover))
                        .on_click(move |event, window, cx| {
                            if event.click_count() >= 2 {
                                let _ = host.update(cx, |this, cx| this.edit_usage_cell(key, i, value, window, cx));
                            }
                        })
                        .child(cell_text(*detail, value, units, &currency))
                        .into_any_element()
                }))
        });
        div()
            .flex()
            .h(px(height))
            .child(fields)
            .child(label_cell)
            .child(div().w(px(first as f32 * column_w)).flex_none())
            .children(cells)
            .into_any_element()
    })
    .track_scroll(list)
    .flex_1();

    div()
        .id(id)
        .size_full()
        .overflow_x_scroll()
        .track_scroll(hscroll)
        .bg(c.surface)
        .text_size(px(12.0))
        .text_color(c.ink)
        .child(div().w(px(total)).h_full().flex().flex_col().child(head).child(rows))
}

// ---- resource usage

const RESOURCE_USAGE_WIDTHS: [f32; 8] = [40.0, 300.0, 90.0, 110.0, 80.0, 110.0, 130.0, 130.0];
const RESOURCE_USAGE_TITLES: [&str; 8] =
    ["ID", "Resource Name", "Type", "Work", "Units", "Cost", "Start", "Finish"];

/// Resource Usage's rows, with the resource filter in force.
fn resource_lines(project: &aop_core::Project) -> Vec<ResourceLine> {
    aop_core::view::usage::resource_lines(project, crate::filters::resource_view().filter.as_ref())
}

impl ViewHost {
    fn resource_usage(&self, lines: Rc<Vec<ResourceLine>>, phasing: Rc<Phasing>, c: Colours, cx: &mut Context<Self>) -> AnyElement {
        let state = self.shared.state.clone();
        let empty = state.read(cx).project.resources.is_empty();
        let count = lines.len();
        let height = self.details.len() as f32 * SHEET_ROW_H;
        let keys = lines.clone();
        let over = phasing.clone();
        let table = usage_table(
            self.shared.state.clone(),
            UsageSheet {
                id: "resource-usage",
                widths: &RESOURCE_USAGE_WIDTHS,
                titles: &RESOURCE_USAGE_TITLES,
                count,
                details: self.details.clone(),
                phasing: phasing.clone(),
                editor: self.usage_editor(),
                host: cx.entity().downgrade(),
            },
            UsageScroll { list: &self.list, across: &self.usage_x },
            c,
            move |at, _, cx| resource_usage_row(&state, &lines[at], &over, at, height, c, cx),
            move |at, project| resource_line_key(project, &keys[at]),
        );
        let basis = self.shared.state.read(cx).leveling.basis;
        let (resources, stretches) = phasing.overload_counts();
        let note = if resources == 0 {
            format!("No resource is overallocated, judged {}.", crate::usage::basis_label(basis))
        } else {
            format!(
                "{resources} resource{} overallocated in {stretches} period{}, judged {} (the leveling basis). Overbooked periods are marked in red.",
                if resources == 1 { "" } else { "s" },
                if stretches == 1 { "" } else { "s" },
                crate::usage::basis_label(basis)
            )
        };
        let level = self.shared.state.clone();
        let strip = self.detail_strip(note, c, cx).when(resources > 0, |strip| {
            strip.child(
                Button::new("usage-level-all", "Level All")
                    .on_click(move |_, _, cx| level.edit(cx, |s| s.level(aop_core::leveling::LevelScope::EntireProject))),
            )
        });
        let table = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(c.surface)
            .child(strip)
            .children(self.add_details_panel(c, cx))
            .child(div().flex_1().min_h_0().child(table));
        if empty {
            let rows = count.min(12) as f32;
            return div()
                .size_full()
                .flex()
                .flex_col()
                .bg(c.surface)
                .child(div().h(px(SHEET_HEAD_H + 30.0 + rows * height)).flex_none().child(table))
                .child(hint(
                    "Nobody is booked on this plan yet. Add resources on the Resource Sheet, then book them onto tasks from the Resource Names column.",
                    c,
                ))
                .into_any_element();
        }
        table.into_any_element()
    }
}

fn resource_usage_row(
    state: &Entity<AppState>,
    line: &ResourceLine,
    phasing: &Phasing,
    at: usize,
    height: f32,
    c: Colours,
    cx: &App,
) -> AnyElement {
    let project = &state.read(cx).project;
    let currency = project.currency_symbol.clone();
    let w = RESOURCE_USAGE_WIDTHS;
    let row = div().id(("ru", at)).flex().h(px(height)).hover(move |st| st.bg(c.hover));
    // A resource heads the bookings under it, so it is ruled off from the
    // group above rather than left to run into it.
    let head = |row: Stateful<Div>| row.border_t_1().border_color(c.line);
    match line {
        ResourceLine::Head { index, work, cost, span } => {
            let Some(resource) = project.resources.get(*index) else {
                return row.into_any_element();
            };
            let over = phasing.is_overallocated(resource.id);
            head(row)
                .when(over, |row| row.text_color(c.danger))
                .child(sheet_cell(w[0], c).child(format!("{}", index + 1)))
                .child(sheet_cell(w[1], c).font_weight(gpui::FontWeight::BOLD).child(resource.name.clone()))
                .child(sheet_cell(w[2], c).child(resource.kind.label()))
                .child(sheet_cell(w[3], c).when(resource.kind == ResourceKind::Work, |cell| cell.child(format_work(*work))))
                // Units belong to the bookings, not to the resource: what it is
                // capable of is the sheet's business, not this view's.
                .child(sheet_cell(w[4], c))
                .child(sheet_cell(w[5], c).child(format!("{currency}{cost:.2}")))
                .child(sheet_cell(w[6], c).children(span.map(|(start, _)| format_date(start))))
                .child(sheet_cell(w[7], c).children(span.map(|(_, finish)| format_date(finish))))
                .into_any_element()
        }
        ResourceLine::Idle => row
            .text_color(c.ink_soft)
            .child(sheet_cell(w[0], c))
            .child(sheet_cell(w[1], c).pl(px(28.0)).italic().child("Not booked on anything"))
            .children(w[2..].iter().map(|width| sheet_cell(*width, c)))
            .into_any_element(),
        ResourceLine::Booking { resource, task, assignment } => {
            let (Some(resource), Some(row_task)) = (project.resources.get(*resource), project.tasks.get(*task)) else {
                return row.into_any_element();
            };
            let units = assignment.units;
            let work = booking_work(resource, assignment, row_task.duration_minutes);
            let cost = booking_cost(resource, assignment, row_task.duration_minutes);
            row.text_color(c.ink_soft)
                .child(sheet_cell(w[0], c).child(format!("{}", task + 1)))
                .child(sheet_cell(w[1], c).pl(px(28.0)).child(row_task.name.clone()))
                .child(sheet_cell(w[2], c))
                .child(sheet_cell(w[3], c).when(resource.kind == ResourceKind::Work, |cell| cell.child(format_work(work))))
                .child(sheet_cell(w[4], c).child(format!("{:.0}%", units * 100.0)))
                .child(sheet_cell(w[5], c).child(format!("{currency}{cost:.2}")))
                .child(sheet_cell(w[6], c).child(format_date(row_task.scheduled.start)))
                .child(sheet_cell(w[7], c).child(format_date(row_task.scheduled.finish)))
                .into_any_element()
        }
        ResourceLine::UnassignedHead => head(row)
            .child(sheet_cell(w[0], c))
            .child(sheet_cell(w[1], c).font_weight(gpui::FontWeight::BOLD).child("Unassigned"))
            .children(w[2..].iter().map(|width| sheet_cell(*width, c)))
            .into_any_element(),
        ResourceLine::Unassigned { task } => {
            let Some(row_task) = project.tasks.get(*task) else {
                return row.into_any_element();
            };
            row.text_color(c.ink_soft)
                .child(sheet_cell(w[0], c).child(format!("{}", task + 1)))
                .child(sheet_cell(w[1], c).pl(px(28.0)).child(row_task.name.clone()))
                .child(sheet_cell(w[2], c))
                .child(sheet_cell(w[3], c))
                .child(sheet_cell(w[4], c))
                .child(sheet_cell(w[5], c).child(format!("{currency}{:.2}", row_task.fixed_cost)))
                .child(sheet_cell(w[6], c).child(format_date(row_task.scheduled.start)))
                .child(sheet_cell(w[7], c).child(format_date(row_task.scheduled.finish)))
                .into_any_element()
        }
    }
}

// --------------------------------------------------------- culling helper

/// The part of a scrolled drawing that is on screen, in the drawing's own
/// coordinates, widened by a margin so a scroll does not arrive at bare
/// canvas. Before the first layout the handle knows no size, so a generous
/// one is assumed, as `viewport::ASSUMED_HEIGHT` does for the grid.
fn visible(handle: &ScrollHandle, inset: f32) -> Bounds<f32> {
    const MARGIN: f32 = 300.0;
    let offset = handle.offset();
    let bounds = handle.bounds();
    let (w, h) = if f32::from(bounds.size.width) > 0.0 {
        (f32::from(bounds.size.width), f32::from(bounds.size.height))
    } else {
        (crate::viewport::ASSUMED_WIDTH as f32, crate::viewport::ASSUMED_HEIGHT as f32)
    };
    Bounds {
        origin: point(-f32::from(offset.x) - inset - MARGIN, -f32::from(offset.y) - inset - MARGIN),
        size: size(w + 2.0 * MARGIN, h + 2.0 * MARGIN),
    }
}

fn overlaps(view: &Bounds<f32>, x: f32, y: f32, w: f32, h: f32) -> bool {
    x + w >= view.origin.x
        && x <= view.origin.x + view.size.width
        && y + h >= view.origin.y
        && y <= view.origin.y + view.size.height
}

// --------------------------------------------------------- network diagram

// Where the boxes go and how the links run is `aop_core::view::network`.
use aop_core::view::network::{NETWORK_PAD, NetworkLayout, box_size, link_label};

fn network_layout(project: &aop_core::Project) -> NetworkLayout {
    aop_core::view::network::network_layout(project, view_format::options().network)
}

/// A Network Diagram box being dragged onto another to link the two.
struct NetDrag {
    task: usize,
    name: String,
}

impl ViewHost {
    fn network(&self, layout: Rc<NetworkLayout>, c: Colours, cx: &App) -> AnyElement {
        if layout.nodes.is_empty() {
            return empty_state("Add tasks to see the network diagram", c).bg(c.bg).into_any_element();
        }
        let s = self.shared.state.read(cx);
        let project = &s.project;
        let descriptive = self.pinned.unwrap_or(s.view) == ViewKind::DescriptiveNetwork;
        let options = layout.options;
        let (node_w, node_h) = box_size(descriptive, options.collapsed);
        let place = move |column: usize, row: usize| aop_core::view::network::place(column, row, (node_w, node_h));
        let (width, height) = aop_core::view::network::extent(&layout, (node_w, node_h));
        let view = visible(&self.scroll, NETWORK_PAD);
        let names = |index: usize| -> String {
            project.tasks[index]
                .assignments
                .iter()
                .filter_map(|a| project.resource(a.resource).map(|r| r.name.clone()))
                .collect::<Vec<_>>()
                .join(", ")
        };

        let nodes: Vec<AnyElement> = layout
            .nodes
            .iter()
            .map(|&(index, column, row)| (index, place(column, row)))
            .filter(|(_, (x, y))| overlaps(&view, *x, *y, node_w, node_h))
            .filter_map(|(index, (x, y))| {
                let task = project.tasks.get(index)?;
                let summary = project.is_summary(index);
                let milestone = task.is_milestone();
                let critical = s.show_critical && aop_core::issues::shows_as_critical(project, index);
                let selected = s.is_selected(index);
                let edge = if critical { c.bar_critical_edge } else { c.bar_edge };
                let line = |left: String, right: Option<String>| {
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(6.0))
                        .text_color(c.ink_soft)
                        .child(div().truncate().child(left))
                        .children(right.map(|r| div().flex_none().child(r)))
                };
                let field = |label: &str, value: String| line(format!("{label} {value}"), None);
                let title = div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c.ink)
                    .truncate()
                    .child(if options.collapsed { format!("{}  {}", index + 1, task.name) } else { task.name.clone() });
                let mut body = div()
                    .id(("net-box", index))
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(node_w))
                    .h(px(node_h))
                    .px(px(6.0))
                    .py(px(4.0))
                    .border_1()
                    .border_color(edge)
                    .bg(if selected { c.selection } else { c.surface })
                    .text_size(px(10.0))
                    .line_height(relative(1.4))
                    .overflow_hidden()
                    .cursor_pointer()
                    .child(title);
                // Box styles by kind of task, as Project's Box Styles tell
                // them apart: a milestone's box is round-cornered and heavy, a
                // summary's has a heavy top, any other a heavy left edge.
                body = if milestone {
                    body.rounded(px(12.0)).border_2()
                } else if summary {
                    body.rounded(px(1.0)).border_t_3()
                } else {
                    body.rounded(px(3.0)).border_l_3()
                };
                if !options.collapsed {
                    body = if descriptive {
                        body.child(field("Start:", format_date(task.scheduled.start)))
                            .child(field("Finish:", format_date(task.scheduled.finish)))
                            .child(field("Duration:", format_duration(task.scheduled.duration_minutes)))
                            .child(field("Complete:", format!("{}%", task.percent_complete)))
                            .child(field("Resources:", names(index)))
                            .child(field("ID:", format!("{}", index + 1)))
                    } else {
                        body.child(line(format!("Start: {}", format_date(task.scheduled.start)), Some(format!("ID: {}", index + 1))))
                            .child(line(
                                format!("Finish: {}", format_date(task.scheduled.finish)),
                                Some(format!("Dur: {}", format_duration(task.scheduled.duration_minutes))),
                            ))
                            .child(line(format!("Res: {}", names(index)), None))
                    };
                }
                let state = self.shared.state.clone();
                let linker = self.shared.state.clone();
                let drag = NetDrag { task: index, name: task.name.clone() };
                Some(
                    body.on_click(move |event, _, cx| {
                        state.edit(cx, |s| {
                            s.select(index);
                            if event.click_count() >= 2 {
                                s.dialog = Some(Dialog::TaskInformation(index));
                            }
                        })
                    })
                    .on_drag(drag, |drag: &NetDrag, _, _, cx| {
                        let colours = *cx.colours();
                        let text = SharedString::from(format!("Link from {}", drag.name));
                        cx.new(|_| DragGhost { text, colours })
                    })
                    .drag_over::<NetDrag>(move |style, _, _, _| style.border_color(c.accent))
                    // Dragging one box onto another links them, finish to
                    // start, as in Project.
                    .on_drop(move |drag: &NetDrag, _, cx| {
                        if drag.task == index {
                            return;
                        }
                        let from = drag.task;
                        linker.edit(cx, |s| {
                            if let Some(id) = s.project.tasks.get(from).map(|t| t.id) {
                                s.set_link(index, id, aop_core::LinkType::FS, 0);
                            }
                        });
                    })
                    .into_any_element(),
                )
            })
            .collect();

        let arrows = layout.clone();
        let colour = c.link_arrow;
        let ink = c.ink_soft;
        let mark = c.ink;
        // What each shown box has done, for its progress mark.
        let progress: Vec<u8> = if options.progress_marks {
            layout.nodes.iter().map(|&(index, _, _)| project.tasks.get(index).map_or(0, |t| t.percent_complete)).collect()
        } else {
            Vec::new()
        };
        let links = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);
                for link in &arrows.links {
                    let (Some(from), Some(to)) = (arrows.nodes.get(link.from), arrows.nodes.get(link.to)) else {
                        continue;
                    };
                    let (fx, fy) = place(from.1, from.2);
                    let (tx, ty) = place(to.1, to.2);
                    let route = aop_core::view::network::route((fx, fy), (tx, ty), (node_w, node_h), arrows.options.straight_links);
                    let ((sx, sy), (ex, ey)) = (route.points[0], route.head);
                    let (left, right) = (sx.min(ex), sx.max(ex));
                    let (top, bottom) = (sy.min(ey), sy.max(ey));
                    if !overlaps(&view, left, top, right - left, bottom - top) {
                        continue;
                    }
                    let mut line = PathBuilder::stroke(px(1.2));
                    line.move_to(point(px(ox + sx), px(oy + sy)));
                    for &(x, y) in &route.points[1..] {
                        line.line_to(point(px(ox + x), px(oy + y)));
                    }
                    if let Ok(path) = line.build() {
                        window.paint_path(path, colour);
                    }
                    let mut head = PathBuilder::fill();
                    head.move_to(point(px(ox + ex - 6.0), px(oy + ey - 3.5)));
                    head.line_to(point(px(ox + ex - 6.0), px(oy + ey + 3.5)));
                    head.line_to(point(px(ox + ex), px(oy + ey)));
                    head.close();
                    if let Ok(path) = head.build() {
                        window.paint_path(path, colour);
                    }
                    if arrows.options.link_labels {
                        let (lx, ly) = route.label_at;
                        paint_label(link_label(link.kind, link.lag_minutes), (ox + lx + 3.0, oy + ly - 3.0), 9.0, ink, 0.0, window, cx);
                    }
                }
                // Project's progress marks: one diagonal through a started
                // box, a cross through a finished one.
                for (n, &(_, column, row)) in arrows.nodes.iter().enumerate() {
                    let Some(&done) = progress.get(n).filter(|done| **done > 0) else {
                        continue;
                    };
                    let (x, y) = place(column, row);
                    if !overlaps(&view, x, y, node_w, node_h) {
                        continue;
                    }
                    let (x, y) = (ox + x, oy + y);
                    let mut first = PathBuilder::stroke(px(1.0));
                    first.move_to(point(px(x), px(y + node_h)));
                    first.line_to(point(px(x + node_w), px(y)));
                    if let Ok(path) = first.build() {
                        window.paint_path(path, mark);
                    }
                    if done >= 100 {
                        let mut second = PathBuilder::stroke(px(1.0));
                        second.move_to(point(px(x), px(y)));
                        second.line_to(point(px(x + node_w), px(y + node_h)));
                        if let Ok(path) = second.build() {
                            window.paint_path(path, mark);
                        }
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        div()
            .id("network-pane")
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .bg(c.bg)
            .p(px(NETWORK_PAD))
            .child(div().relative().w(px(width)).h(px(height)).children(nodes).child(links))
            .into_any_element()
    }
}

// ----------------------------------------------------------- calendar view

// The page itself is `aop_core::view::calendar`.
use aop_core::view::calendar::{CalendarScene as Month, Chip, step_anchor};
#[cfg(test)]
use aop_core::view::calendar::calendar_span;

fn calendar_months(s: &AppState) -> Vec<Month> {
    let options = view_format::options().calendar;
    vec![aop_core::view::calendar::calendar_page(&s.project, &options, s.primary(), s.show_critical)]
}

/// A calendar bar being dragged to another day.
struct CalDrag {
    task: usize,
    from: NaiveDate,
    name: String,
}

impl AppState {
    /// Move a task's start by whole days, pinned with Start No Earlier Than
    /// as typing a start or dragging a bar pins it. The start lands on the
    /// next working time if the day it reaches is not one.
    pub fn shift_task_start(&mut self, task: usize, days: i64) {
        let Some(start) = self.project.tasks.get(task).map(|t| t.scheduled.start) else {
            return;
        };
        if days == 0 || self.project.is_summary(task) {
            return;
        }
        let moved = self.project.calendar.next_working_instant(start + Duration::days(days));
        self.commit_cell(task, crate::state::Column::Start, &moved.format("%Y-%m-%d %H:%M").to_string());
    }
}

fn calendar(months: Rc<Vec<Month>>, c: Colours) -> AnyElement {
    let Some(page) = months.first() else {
        return empty_state("Nothing to show in this view.", c).into_any_element();
    };
    let state = plan();
    let line_h = 18.0;
    let cell_h = 24.0 + page.lines as f32 * line_h + 14.0;
    let (anchor, range) = (page.anchor, page.range);
    let nav = |id: &'static str, label: &'static str, change: Rc<dyn Fn(&mut view_format::ViewOptions)>| {
        let state = state.clone();
        Button::new(id, label).on_click(move |_, _, cx| {
            if let Some(state) = &state {
                let change = change.clone();
                view_format::update_options(state, cx, move |o| change(o));
            }
        })
    };
    let header = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .mb(px(10.0))
        .child(nav("cal-prev", "Previous", Rc::new(move |o| o.calendar.anchor = Some(step_anchor(range, anchor, false)))))
        .child(nav("cal-next", "Next", Rc::new(move |o| o.calendar.anchor = Some(step_anchor(range, anchor, true)))))
        .child(
            div()
                .px(px(8.0))
                .text_size(px(14.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(c.ink)
                .child(page.label.clone()),
        )
        .child(div().flex_1())
        .child(nav("cal-month", "Month", Rc::new(|o| o.calendar.range = aop_core::view::calendar::CalendarRange::Month)).selected(range == aop_core::view::calendar::CalendarRange::Month))
        .child(nav("cal-week", "Week", Rc::new(|o| o.calendar.range = aop_core::view::calendar::CalendarRange::Week)).selected(range == aop_core::view::calendar::CalendarRange::Week))
        .child(
            nav("cal-custom", "Custom", Rc::new(move |o| {
                // Each press of Custom shows a week more, two to six, as
                // Project's Custom range takes a count of weeks.
                let weeks = match o.calendar.range {
                    aop_core::view::calendar::CalendarRange::Weeks(n) if n < 6 => n + 1,
                    _ => 2,
                };
                o.calendar.range = aop_core::view::calendar::CalendarRange::Weeks(weeks);
            }))
            .selected(matches!(range, aop_core::view::calendar::CalendarRange::Weeks(_))),
        );
    let names = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let dows = (0..7).map(|d| names[(usize::from(page.week_start) + d) % 7]).map(|name| {
        div()
            .bg(c.grid_header)
            .border_r_1()
            .border_b_1()
            .border_color(c.grid_line)
            .px(px(6.0))
            .py(px(5.0))
            .text_size(px(11.0))
            .text_color(c.ink_soft)
            .text_center()
            .child(name)
    });
    let days = page.weeks.iter().flatten().enumerate().map(|(d, day)| {
        let date = day.date;
        let mover = state.clone();
        div()
            .id(("cal-day", d))
            .h(px(cell_h))
            .p(px(3.0))
            .border_r_1()
            .border_b_1()
            .border_color(c.grid_line)
            .text_size(px(10.0))
            .overflow_hidden()
            .when(!day.working, |cell| cell.bg(c.nonworking))
            .when(day.outside, |cell| cell.opacity(0.55))
            .drag_over::<CalDrag>(move |style, _, _, _| style.bg(c.hover))
            // Dropping a bar on a day moves the task by the days between.
            .on_drop(move |drag: &CalDrag, _, cx| {
                let days = (date - drag.from).num_days();
                let task = drag.task;
                if let Some(state) = &mover {
                    state.edit(cx, |s| s.shift_task_start(task, days));
                }
            })
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(c.ink_faint)
                    .text_right()
                    .child(if date.day() == 1 { date.format("%-d %b").to_string() } else { format!("{}", date.day()) }),
            )
            .children(day.chips.iter().map(|chip| {
                let (fill, ink) = { let (fill, ink) = chip.kind.colours(); (crate::paint::token(&c, fill), crate::paint::token(&c, ink)) };
                let task = chip.task;
                let select = state.clone();
                let drag = CalDrag { task, from: date, name: chip.name.clone() };
                div()
                    .id(SharedString::from(format!("chip-{d}-{task}")))
                    .h(px(line_h - 2.0))
                    .bg(fill)
                    .text_color(ink)
                    .rounded(px(2.0))
                    .px(px(4.0))
                    .mb(px(2.0))
                    .truncate()
                    .when(matches!(chip.kind, Chip::Milestone), |el| el.border_1().border_color(c.ink_soft))
                    .cursor_grab()
                    .tooltip(Tooltip::text(chip.name.clone()))
                    .on_click(move |event, _, cx| {
                        if let Some(state) = &select {
                            state.edit(cx, |s| {
                                s.select(task);
                                if event.click_count() >= 2 {
                                    s.dialog = Some(Dialog::TaskInformation(task));
                                }
                            });
                        }
                    })
                    .on_drag(drag, |drag: &CalDrag, _, _, cx| {
                        let colours = *cx.colours();
                        let text = SharedString::from(drag.name.clone());
                        cx.new(|_| DragGhost { text, colours })
                    })
                    .child(chip.text.clone())
            }))
            .when(day.more > 0, |cell| {
                cell.child(div().text_color(c.ink_soft).italic().child(format!("+{} more", day.more)))
            })
    });
    div()
        .id("calendar-pane")
        .size_full()
        .overflow_y_scroll()
        .bg(c.surface)
        .p(px(12.0))
        .child(header)
        .child(
            div()
                .grid()
                .grid_cols(7)
                .border_l_1()
                .border_t_1()
                .border_color(c.grid_line)
                .children(dows)
                .children(days),
        )
        .into_any_element()
}

// ------------------------------------------------------------ team planner

// The packing, the band heights and the label rules are
// `aop_core::view::team`; what is here turns its theme tokens into colours.
use aop_core::view::team::{BAR_H, LABEL_GAP, NAME_COL_W};
#[cfg(test)]
use aop_core::view::team::{BAND_PAD, SUB_ROW_GAP, Slot};
#[cfg(test)]
use aop_core::view::team::{MAX_SUB_ROWS, Packed, Span, band_height, cap_note, fit_bar_label, pack_band, row_y};

/// One bar, ready to draw.
struct BarView {
    task: usize,
    name: String,
    x: f64,
    y: f64,
    w: f64,
    fill: Hsla,
    ink: Hsla,
    /// The name written in the bar, empty when the bar is too narrow for it.
    inside: String,
    /// The name written in the clear space after the bar, used only when it
    /// will not fit inside.
    outside: String,
}

impl BarView {
    fn of(bar: aop_core::view::team::TeamBar, fill: Hsla, ink: Hsla) -> Self {
        BarView { task: bar.task, name: bar.name, x: bar.x, y: bar.y, w: bar.w, fill, ink, inside: bar.inside, outside: bar.outside }
    }
}

/// One band, ready to draw: every position already worked out.
struct BandView {
    /// The resource the band is, or none for the unassigned tasks.
    resource: Option<ResourceId>,
    y: f64,
    height: f64,
    fill: Hsla,
    name: String,
    name_ink: Hsla,
    italic: bool,
    detail: String,
    detail_ink: Hsla,
    note: String,
    bars: Vec<BarView>,
}

/// Settle where a placed bar's label goes (`team::bar_view`), in colours.
#[cfg(test)]
fn bar_view(name: &str, slot: &Slot, band_y: f64, fill: Hsla, ink: Hsla, chart_right: f64) -> BarView {
    use aop_core::view::theme::Token;
    BarView::of(aop_core::view::team::bar_view(name, slot, band_y, Token::Bar, Token::OnBar, chart_right), fill, ink)
}

struct TeamLayout {
    bands: Vec<BandView>,
    total_w: f64,
    height: f64,
    /// The timescale the bars are drawn at, to turn a drag back into days.
    px_per_day: f64,
    /// The selected tasks, outlined where their bars are.
    selected: HashSet<usize>,
}

fn team_layout(s: &AppState, c: &Colours) -> TeamLayout {
    let project = &s.project;
    // Which resources are booked past what they have.
    let overallocated: HashSet<ResourceId> = s
        .report
        .as_ref()
        .map(|report| report.overallocations.iter().map(|o| o.resource).collect())
        .unwrap_or_default();
    let scene = aop_core::view::team::team_layout(project, s.zoom.px_per_day(), s.show_critical, &overallocated);
    let ink = |t| crate::paint::token(c, t);
    let bands = scene
        .bands
        .into_iter()
        .map(|band| BandView {
            resource: band.resource,
            y: band.y,
            height: band.height,
            fill: ink(band.fill),
            name: band.name,
            name_ink: ink(band.name_ink),
            italic: band.italic,
            detail: band.detail,
            detail_ink: ink(band.detail_ink),
            note: band.note,
            bars: band.bars.into_iter().map(|bar| { let (f, i) = (ink(bar.fill), ink(bar.ink)); BarView::of(bar, f, i) }).collect(),
        })
        .collect();
    TeamLayout {
        bands,
        total_w: scene.total_w,
        height: scene.height,
        px_per_day: scene.px_per_day,
        selected: s.selection.iter().copied().collect(),
    }
}

impl ViewHost {
    fn team_planner(&self, layout: Rc<TeamLayout>, c: Colours) -> AnyElement {
        if layout.bands.len() <= 1 {
            return empty_state("No resources yet.\nAdd them on the Resource tab, then book them onto tasks.", c)
                .bg(c.bg)
                .into_any_element();
        }
        let selected_rows = &layout.selected;
        let view = visible(&self.scroll, 0.0);
        let total_w = layout.total_w as f32;
        let mut children: Vec<AnyElement> = Vec::new();
        for (b, band) in layout.bands.iter().enumerate() {
            let (y, h) = (band.y as f32, band.height as f32);
            if !overlaps(&view, 0.0, y, total_w, h) {
                continue;
            }
            children.push(
                div()
                    .absolute()
                    .left_0()
                    .top(px(y))
                    .w(px(total_w))
                    .h(px(h))
                    .bg(band.fill)
                    .border_t_1()
                    .border_color(c.grid_line)
                    .into_any_element(),
            );
            // The name sits at the top of the band. Centred, it would float
            // away from its own first bar as soon as a busy resource grew the
            // band to a dozen rows.
            let text = |top: f32, size: f32, ink: Hsla, words: String| {
                div()
                    .absolute()
                    .left(px(8.0))
                    .top(px(y + top))
                    .w(px(NAME_COL_W as f32 - 16.0))
                    .text_size(px(size))
                    .text_color(ink)
                    .truncate()
                    .child(words)
            };
            children.push(text(3.0, 11.0, band.name_ink, band.name.clone()).when(band.italic, |t| t.italic()).into_any_element());
            children.push(text(17.0, 9.5, band.detail_ink, band.detail.clone()).into_any_element());
            if !band.note.is_empty() {
                children.push(text(29.0, 9.5, c.warn, band.note.clone()).into_any_element());
            }
            for bar in &band.bars {
                let (x, by, w) = (bar.x as f32, bar.y as f32, bar.w as f32);
                if !overlaps(&view, x, by, w + 200.0, BAR_H as f32) {
                    continue;
                }
                let drag = TeamDrag {
                    task: bar.task,
                    from: band.resource,
                    bar_x: bar.x,
                    grab: Rc::new(std::cell::Cell::new(0.0)),
                    name: bar.name.clone(),
                };
                let select = self.shared.state.clone();
                let task = bar.task;
                let selected = selected_rows.contains(&task);
                children.push(
                    div()
                        .id(SharedString::from(format!("tpb{b}-{}", bar.task)))
                        .absolute()
                        .left(px(x))
                        .top(px(by))
                        .w(px(w))
                        .h(px(BAR_H as f32))
                        .rounded(px(2.0))
                        .bg(bar.fill)
                        .when(selected, |el| el.border_1().border_color(c.ink))
                        .cursor_grab()
                        .tooltip(Tooltip::text(bar.name.clone()))
                        .on_click(move |event, _, cx| {
                            select.edit(cx, |s| {
                                s.select(task);
                                if event.click_count() >= 2 {
                                    s.dialog = Some(Dialog::TaskInformation(task));
                                }
                            })
                        })
                        .on_drag(drag, |drag: &TeamDrag, offset, _, cx| {
                            drag.grab.set(f32::from(offset.x));
                            let colours = *cx.colours();
                            let text = SharedString::from(drag.name.clone());
                            cx.new(|_| DragGhost { text, colours })
                        })
                        .when(!bar.inside.is_empty(), |el| {
                            el.child(
                                div()
                                    .pl(px(5.0))
                                    .text_size(px(10.0))
                                    .line_height(px(BAR_H as f32))
                                    .text_color(bar.ink)
                                    .whitespace_nowrap()
                                    .child(bar.inside.clone()),
                            )
                        })
                        .into_any_element(),
                );
                if !bar.outside.is_empty() {
                    children.push(
                        div()
                            .absolute()
                            .left(px(x + w + LABEL_GAP as f32))
                            .top(px(by))
                            .h(px(BAR_H as f32))
                            .text_size(px(10.0))
                            .line_height(px(BAR_H as f32))
                            .text_color(c.ink_soft)
                            .whitespace_nowrap()
                            .child(bar.outside.clone())
                            .into_any_element(),
                    );
                }
            }
        }
        let height = layout.height as f32;
        children.push(
            div()
                .absolute()
                .left(px(NAME_COL_W as f32 - 5.0))
                .top_0()
                .w(px(1.0))
                .h(px(height))
                .bg(c.line)
                .into_any_element(),
        );

        // Where the drawing sits on screen, caught as it is laid out, so a
        // drop can be turned back into a band and a day.
        let origin = Rc::new(std::cell::Cell::new(point(px(0.0), px(0.0))));
        let catch = origin.clone();
        children.push(
            canvas(move |bounds, _, _| catch.set(bounds.origin), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .into_any_element(),
        );
        let state = self.shared.state.clone();
        let drop_layout = layout.clone();
        div()
            .id("team-planner")
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .bg(c.surface)
            .child(
                div()
                    .relative()
                    .w(px(total_w))
                    .h(px(height))
                    .children(children)
                    .on_drop(move |drag: &TeamDrag, window, cx| {
                        let at = window.mouse_position() - origin.get();
                        let (x, y) = (f32::from(at.x) as f64, f32::from(at.y) as f64);
                        // Over no band (below the last one) only the dates move.
                        let to = drop_layout.bands.iter().find(|b| y >= b.y && y < b.y + b.height).map(|b| b.resource);
                        let moved_px = x - drag.grab.get() as f64 - drag.bar_x;
                        let days = if drop_layout.px_per_day > 0.0 { (moved_px / drop_layout.px_per_day).round() as i64 } else { 0 };
                        let prevent = view_format::options().prevent_overallocations;
                        let (task, from) = (drag.task, drag.from);
                        state.edit(cx, |s| s.team_planner_drop(task, from, to, days, prevent));
                    }),
            )
            .into_any_element()
    }
}

/// A Team Planner bar being dragged: which task, which band it left, where
/// its left edge was, and where on it the pointer took hold.
struct TeamDrag {
    task: usize,
    from: Option<ResourceId>,
    bar_x: f64,
    grab: Rc<std::cell::Cell<f32>>,
    name: String,
}

/// What follows the pointer while a bar or a box is dragged.
struct DragGhost {
    text: SharedString,
    colours: Colours,
}

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colours;
        div()
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(2.0))
            .bg(c.bar)
            .text_color(c.on_bar)
            .text_size(px(10.0))
            .opacity(0.85)
            .whitespace_nowrap()
            .child(self.text.clone())
    }
}

impl AppState {
    /// A Team Planner bar let go: onto another resource's band it changes
    /// hands, onto the unassigned band it loses that resource, and moved
    /// sideways it starts that many days later or earlier, pinned with a
    /// Start No Earlier Than as a dragged Gantt bar is. With Prevent
    /// Overallocations on, the task then waits until its people are free,
    /// as Project's planner keeps it from double booking anyone.
    ///
    /// `to` is the band it landed in: `None` for outside every band,
    /// `Some(None)` for the unassigned one. All of it is one undo step.
    pub fn team_planner_drop(
        &mut self,
        task: usize,
        from: Option<ResourceId>,
        to: Option<Option<ResourceId>>,
        days: i64,
        prevent: bool,
    ) {
        let Some(row) = self.project.tasks.get(task) else {
            return;
        };
        let reassign = to.filter(|to| *to != from);
        if reassign.is_none() && days == 0 {
            return;
        }
        let name_of = |id: ResourceId| self.project.resource(id).map(|r| r.name.clone());
        let units = from.and_then(|id| row.assignments.iter().find(|a| a.resource == id)).map_or(1.0, |a| a.units);
        let from_name = from.and_then(name_of);
        let to_name = reassign.flatten().and_then(name_of);
        let already = reassign.flatten().is_some_and(|id| row.assignments.iter().any(|a| a.resource == id));
        self.as_one_step(|s| {
            if reassign.is_some() {
                if let Some(name) = &from_name {
                    s.unassign_resource(task, name);
                }
                if let (Some(name), false) = (&to_name, already) {
                    s.assign_resource_by_name(task, name, units);
                }
            }
            s.shift_task_start(task, days);
            if prevent {
                s.level(aop_core::leveling::LevelScope::Selected(vec![task]));
            }
        });
    }
}

// ----------------------------------------------------------------- reports

use aop_core::view::charts::{Plot, axis_tick, nice_peak};

/// What the numbers up an axis are counting, said once and in the unit they
/// are scaled to. A count of tasks is already its own unit, so naming it twice
/// only adds noise.
fn measure_title(basis: Basis, what: &str, peak: i64) -> String {
    match basis {
        Basis::Count => format!("tasks {what}"),
        Basis::Work => format!("work {what} ({})", basis.axis_unit(peak).0),
    }
}

/// How far off the plan the page is, in words, from the one drift figure.
fn against_plan(metrics: &Metrics) -> String {
    use std::cmp::Ordering;
    let drift = metrics.against_plan();
    match drift.cmp(&0) {
        Ordering::Equal => "on plan".into(),
        Ordering::Greater => format!("{} behind", metrics.basis.format(drift)),
        Ordering::Less => format!("{} ahead", metrics.basis.format(-drift)),
    }
}

/// Write a label into a canvas. `anchor` is where `x` sits in the text: 0 at
/// its start, 0.5 at its middle, 1 at its end, as SVG's `text-anchor` put it.
/// `y` is the baseline, again as SVG had it, so the coordinates carried over
/// from the old charts land where they did.
pub(crate) fn paint_label(text: String, (x, y): (f32, f32), size_px: f32, colour: Hsla, anchor: f32, window: &mut Window, cx: &mut App) {
    if text.is_empty() {
        return;
    }
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color: colour,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(text.into(), px(size_px), &[run], None);
    let width = f32::from(line.width);
    let line_height = size_px * 1.25;
    let origin = point(px(x - width * anchor), px(y - size_px * 0.95));
    let _ = line.paint(origin, px(line_height), TextAlign::Left, None, window, cx);
}

/// A line through some points.
pub(crate) fn stroke_points(points: &[(f64, f64)], ox: f32, oy: f32, width: f32, dash: Option<[f32; 2]>, colour: Hsla, window: &mut Window) {
    if points.len() < 2 {
        return;
    }
    let mut builder = PathBuilder::stroke(px(width));
    if let Some([on, off]) = dash {
        builder = builder.dash_array(&[px(on), px(off)]);
    }
    for (i, (x, y)) in points.iter().enumerate() {
        let at = point(px(ox + *x as f32), px(oy + *y as f32));
        if i == 0 { builder.move_to(at) } else { builder.line_to(at) }
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, colour);
    }
}

pub(crate) fn hline(x1: f32, x2: f32, y: f32, width: f32, colour: Hsla, window: &mut Window) {
    window.paint_quad(gpui::fill(Bounds::new(point(px(x1), px(y - width / 2.0)), size(px(x2 - x1), px(width))), colour));
}

pub(crate) fn vline(x: f32, y1: f32, y2: f32, width: f32, colour: Hsla, window: &mut Window) {
    window.paint_quad(gpui::fill(Bounds::new(point(px(x - width / 2.0), px(y1)), size(px(width), px(y2 - y1))), colour));
}

/// What a burn chart draws, beyond its axes.
struct BurnSeries {
    peak: i64,
    dates: Vec<NaiveDate>,
    basis: Basis,
    status_index: Option<usize>,
    lines: Vec<Series>,
}

/// One line of a burn chart: its values, its width, its dash (on and off
/// lengths) if it has one, and its colour.
type Series = (Vec<i64>, f32, Option<[f32; 2]>, Hsla);

/// The chart of a burn report: the axes (gridlines, the values up the side,
/// the dates along the bottom), the status date rule and the series, drawn to
/// whatever width the card has.
fn burn_chart(series: BurnSeries, c: Colours) -> impl IntoElement {
    const H: f32 = 300.0;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let plot = Plot::new(f32::from(bounds.size.width) as f64, H as f64);
            let count = series.dates.len();
            let (_, per_unit) = series.basis.axis_unit(series.peak);
            let left = ox + plot.left as f32;
            let right = left + plot.inner_w() as f32;
            let top = oy + plot.top as f32;
            let base = top + plot.inner_h() as f32;

            // Horizontal gridlines with the value they stand for.
            let steps = 4;
            for step in 0..=steps {
                let value = series.peak * step / steps;
                let y = base - (step as f32 / steps as f32) * plot.inner_h() as f32;
                hline(left, right, y, 1.0, c.grid_line, window);
                paint_label(axis_tick(value, per_unit), (left - 9.0, y + 3.5), 9.5, c.ink_faint, 1.0, window, cx);
            }
            // The axes themselves, drawn heavier than the gridlines.
            vline(left, top, base, 1.5, c.line, window);
            hline(left, right, base, 1.5, c.line, window);

            // Six dates at most: more overlap and stop being readable.
            let stride = (count / 5).max(1);
            for (index, date) in series.dates.iter().enumerate().filter(|(i, _)| i % stride == 0) {
                let (x, _) = plot.point(index, count, 0, series.peak);
                let x = ox + x as f32;
                vline(x, base, base + 4.0, 1.0, c.line, window);
                paint_label(date.format("%d %b").to_string(), (x, base + 16.0), 9.5, c.ink_faint, 0.5, window, cx);
            }

            // The day the report is written against, so that the actual series
            // stopping there reads as "nothing has happened yet" rather than as
            // a chart that gave up.
            if let Some(index) = series.status_index {
                let (x, _) = plot.point(index, count, 0, series.peak);
                let x = ox + x as f32;
                let mut rule = PathBuilder::stroke(px(1.0)).dash_array(&[px(3.0), px(3.0)]);
                rule.move_to(point(px(x), px(top)));
                rule.line_to(point(px(x), px(base)));
                if let Ok(path) = rule.build() {
                    window.paint_path(path, c.contextual);
                }
                paint_label("status date".into(), (x - 4.0, top + 9.0), 9.5, c.ink_faint, 1.0, window, cx);
            }

            for (values, width, dash, colour) in &series.lines {
                let points = plot.partial_points(values, count, series.peak);
                stroke_points(&points, ox, oy, *width, *dash, *colour, window);
            }
        },
    )
    .w_full()
    .h(px(H))
    .my(px(10.0))
}

/// A key entry: a short swatch and what it stands for. Dashed in the key when
/// it is dashed on the chart: a solid swatch beside a dashed line is a legend
/// that points at the wrong series.
pub(crate) fn legend_entry(label: &'static str, colour: Hsla, dashed: bool) -> Div {
    let swatch = if dashed {
        div().w(px(14.0)).h(px(3.0)).flex().gap(px(4.0)).child(div().w(px(5.0)).h_full().bg(colour)).child(div().w(px(5.0)).h_full().bg(colour))
    } else {
        div().w(px(14.0)).h(px(3.0)).rounded(px(2.0)).bg(colour)
    };
    div().flex().items_center().gap(px(6.0)).child(swatch).child(label)
}

pub(crate) fn legend(entries: Vec<Div>, c: Colours) -> Div {
    div().flex().gap(px(14.0)).text_size(px(10.5)).text_color(c.ink_soft).children(entries)
}

/// Said when there is nothing to draw, rather than drawing empty axes and
/// leaving the reader to wonder what went wrong.
pub(crate) fn chart_note(text: &'static str, c: Colours) -> Div {
    div().mt(px(6.0)).mb(px(8.0)).text_size(px(11.0)).line_height(relative(1.5)).text_color(c.ink_soft).child(text)
}

/// What the numbers up the side of a chart are counting, said once. The old
/// chart wrote this rotated up the axis; text here is not rotated, so it heads
/// the chart instead.
fn axis_title(text: String, c: Colours) -> Div {
    div().text_size(px(9.5)).text_color(c.ink_soft).child(text)
}

/// The headline figures a report opens with.
pub(crate) fn figures(cells: Vec<(&'static str, String)>, c: Colours) -> Div {
    div().flex().flex_wrap().gap(px(10.0)).mb(px(16.0)).children(cells.into_iter().map(|(label, value)| {
        div()
            .flex_1()
            .flex_basis(px(150.0))
            .min_w(px(150.0))
            .bg(c.surface_2)
            .border_1()
            .border_color(c.line)
            .rounded(px(8.0))
            .px(px(14.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(div().text_size(px(19.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(c.ink).child(value))
            .child(div().text_size(px(9.5)).text_color(c.ink_faint).child(label.to_uppercase()))
    }))
}

pub(crate) fn report_head(title: &'static str, sub: String, c: Colours) -> Div {
    div()
        .mb(px(16.0))
        .child(div().text_size(px(22.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(c.ink).mb(px(6.0)).child(title))
        .child(div().max_w(px(760.0)).text_size(px(12.0)).line_height(relative(1.6)).text_color(c.ink_soft).child(sub))
}

pub(crate) fn chart_box(c: Colours) -> Div {
    div().border_1().border_color(c.line).rounded(px(8.0)).bg(c.surface_3).p(px(14.0)).mb(px(18.0))
}

pub(crate) fn section(title: &'static str, c: Colours) -> Div {
    div()
        .text_size(px(13.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c.ink)
        .mb(px(8.0))
        .pb(px(6.0))
        .border_b_1()
        .border_color(c.line)
        .child(title)
}

/// A column of a report table: its width (fixed, or a share of what is left)
/// and whether it holds numbers, which sit to the right.
#[derive(Clone, Copy)]
pub(crate) struct Col {
    title: &'static str,
    fixed: Option<f32>,
    numeric: bool,
}

pub(crate) const fn col(title: &'static str) -> Col {
    Col { title, fixed: None, numeric: false }
}

pub(crate) const fn num(title: &'static str) -> Col {
    Col { title, fixed: None, numeric: true }
}

pub(crate) const fn narrow(title: &'static str, width: f32) -> Col {
    Col { title, fixed: Some(width), numeric: false }
}

const REP_ROW_H: f32 = 28.0;
const REP_HEAD_H: f32 = 26.0;

pub(crate) fn rep_cell(column: Col, c: Colours) -> Div {
    let cell = div().px(px(8.0)).overflow_hidden().whitespace_nowrap().text_ellipsis();
    let cell = match column.fixed {
        Some(width) => cell.w(px(width)).flex_none(),
        None => cell.flex_1().flex_basis(px(0.0)),
    };
    let _ = c;
    if column.numeric { cell.flex().justify_end() } else { cell }
}

fn rep_head_row(columns: &[Col], c: Colours) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(REP_HEAD_H))
        .border_b_1()
        .border_color(c.line)
        .text_size(px(9.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c.ink_faint)
        .children(columns.iter().map(|column| rep_cell(*column, c).child(column.title.to_uppercase())))
}

/// A report table, drawing only the rows the page has scrolled to.
///
/// A report table can be as long as the plan (the critical path through a
/// plan of a hundred thousand tasks is thousands of rows), so it is culled
/// against the page's scroll like the grid is, with spacers standing in for
/// the rows above and below. The table's place on the page is read from the
/// last layout; before there is one it is taken to start at the top.
pub(crate) fn rep_table(
    columns: &'static [Col],
    count: usize,
    page: &ScrollHandle,
    index_on_page: usize,
    c: Colours,
    mut row: impl FnMut(usize) -> Stateful<Div>,
) -> Div {
    let viewport = page.bounds();
    let height = if f32::from(viewport.size.height) > 0.0 {
        f32::from(viewport.size.height)
    } else {
        crate::viewport::ASSUMED_HEIGHT as f32
    };
    // How far above the top of the page's window the table's first row is.
    // A child's bounds are where layout put it before the scroll, so the
    // scroll is added back to the window's top to compare like with like.
    let window_top = f32::from(viewport.origin.y) - f32::from(page.offset().y);
    let scrolled_into = page
        .bounds_for_item(index_on_page)
        .map(|table| window_top - f32::from(table.origin.y) - REP_HEAD_H)
        .unwrap_or(0.0)
        .max(0.0);
    const OVERSCAN: usize = 8;
    let first = ((scrolled_into / REP_ROW_H) as usize).saturating_sub(OVERSCAN).min(count);
    let end = (first + (height / REP_ROW_H).ceil() as usize + 2 * OVERSCAN).min(count);

    div()
        .w_full()
        .flex()
        .flex_col()
        .text_size(px(11.5))
        .text_color(c.ink)
        .child(rep_head_row(columns, c))
        .child(div().h(px(first as f32 * REP_ROW_H)))
        .children((first..end).map(|i| {
            row(i)
                .flex()
                .items_center()
                .h(px(REP_ROW_H))
                .border_b_1()
                .border_color(c.line_soft)
                .hover(move |st| st.bg(c.hover))
        }))
        .child(div().h(px((count - end) as f32 * REP_ROW_H)))
}

/// The scrolling page every report is drawn on.
pub(crate) fn report_pane(handle: &ScrollHandle, children: Vec<AnyElement>, c: Colours) -> AnyElement {
    div()
        .id("reports-pane")
        .size_full()
        .overflow_y_scroll()
        .track_scroll(handle)
        .p(px(14.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .bg(c.surface)
        .children(children)
        .into_any_element()
}

const BURNDOWN_COLUMNS: [Col; 4] = [col("Date"), num("Remaining"), num("Ideal"), num("Variance")];
const BURNUP_COLUMNS: [Col; 4] = [col("Date"), num("Completed"), num("Remaining"), num("Scope")];
const ITERATION_COLUMNS: [Col; 9] = [
    narrow("#", 40.0),
    col("Iteration"),
    col("From"),
    col("To"),
    num("Tasks"),
    num("Finished"),
    num("Planned"),
    num("Delivered"),
    col("Status"),
];
const CRITICAL_COLUMNS: [Col; 6] =
    [narrow("#", 40.0), col("Task"), col("Joined by"), col("Start"), col("Finish"), num("Duration")];

impl ViewHost {
    /// A report page: the figures first, then the chart, then the detail.
    ///
    /// A chart on its own says a shape but not a number, which is why each of
    /// these leads with the figures it is drawn from and closes with the rows
    /// behind them. That is the difference between a graph and a report.
    fn report(&self, view: ViewKind, metrics: Rc<Metrics>, c: Colours, cx: &App) -> AnyElement {
        if self.shared.state.read(cx).project.tasks.is_empty() {
            return empty_state("Nothing to report yet.\nAdd tasks first.", c).bg(c.bg).into_any_element();
        }
        let children = match view {
            ViewKind::Burndown => self.burndown(&metrics, c),
            ViewKind::Burnup => self.burnup(&metrics, c),
            _ => self.velocity(&metrics, c),
        };
        report_pane(&self.scroll, children, c)
    }

    fn burndown(&self, metrics: &Metrics, c: Colours) -> Vec<AnyElement> {
        let basis = metrics.basis;
        let peak = nice_peak(
            metrics.points.iter().map(|p| p.remaining.unwrap_or(0).max(p.ideal_remaining)).max().unwrap_or(1),
        );
        // The ideal runs the length of the plan; the actual stops at the status
        // date, because past it nothing has had the chance to happen.
        let ideal: Vec<i64> = metrics.points.iter().map(|p| p.ideal_remaining).collect();
        let actual: Vec<i64> = metrics.points.iter().filter_map(|p| p.remaining).collect();
        let dates: Vec<NaiveDate> = metrics.points.iter().map(|p| p.date).collect();
        let status_index = metrics.points.iter().position(|p| p.date == metrics.status_date);
        let comparison = if metrics.ideal_from_baseline {
            "The ideal line is the baseline's own remaining curve, stepping down on the dates the baseline said each task would finish."
        } else {
            "No baseline has been taken, so the ideal line is a straight run from the total to zero. Set a baseline to compare against what was planned."
        };
        let note = if dates.len() < 2 {
            Some("The plan is one day long, so there is no line to draw across it yet. The figures above are the whole story.")
        } else if actual.len() < 2 {
            Some("The status date is on or before the plan's first day, so there is no progress to draw yet.")
        } else {
            None
        };
        let short = actual.len() < 2;

        // Only the days the actual line covers: the ideal runs on past the
        // status date, but a row of it beside an empty Remaining says nothing.
        let rows: Vec<(NaiveDate, i64, i64)> = metrics
            .points
            .iter()
            .filter_map(|p| p.remaining.map(|remaining| (p.date, remaining, p.ideal_remaining)))
            .collect();
        let count = rows.len();
        let table = rep_table(&BURNDOWN_COLUMNS, count, &self.scroll, 4, c, move |i| {
            let (date, remaining, ideal) = rows[i];
            let variance = remaining - ideal;
            let words = if variance == 0 {
                "on plan".to_string()
            } else if variance > 0 {
                format!("{} behind", basis.format(variance))
            } else {
                format!("{} ahead", basis.format(-variance))
            };
            div()
                .id(("bd", i))
                .child(rep_cell(BURNDOWN_COLUMNS[0], c).child(date.format("%d %b %Y").to_string()))
                .child(rep_cell(BURNDOWN_COLUMNS[1], c).child(basis.format(remaining)))
                .child(rep_cell(BURNDOWN_COLUMNS[2], c).child(basis.format(ideal)))
                .child(rep_cell(BURNDOWN_COLUMNS[3], c).child(words))
        });

        vec![
            report_head(
                "Burndown",
                format!(
                    "{} still to do, day by day. The actual line stops at the status date: nothing after it has happened yet. {comparison}",
                    basis.label()
                ),
                c,
            )
            .into_any_element(),
            figures(
                vec![
                    ("Total", basis.format(metrics.total)),
                    ("Remaining", basis.format(metrics.remaining())),
                    ("Complete", format!("{:.0}%", metrics.percent_complete())),
                    ("Against plan", against_plan(metrics)),
                ],
                c,
            )
            .into_any_element(),
            chart_box(c)
                .child(axis_title(measure_title(basis, "remaining", peak), c))
                .child(burn_chart(
                    BurnSeries {
                        peak,
                        dates: dates.clone(),
                        basis,
                        status_index,
                        lines: vec![
                            (ideal, 1.5, Some([5.0, 4.0]), c.ink_faint),
                            (if short { Vec::new() } else { actual }, 2.5, None, c.accent_bright),
                        ],
                    },
                    c,
                ))
                .children(note.map(|text| chart_note(text, c)))
                .child(legend(vec![legend_entry("Ideal", c.ink_faint, true), legend_entry("Remaining", c.accent_bright, false)], c))
                .into_any_element(),
            section("Day by day, to the status date", c).into_any_element(),
            table.into_any_element(),
        ]
    }

    fn burnup(&self, metrics: &Metrics, c: Colours) -> Vec<AnyElement> {
        let basis = metrics.basis;
        let peak = nice_peak(metrics.points.iter().map(|p| p.scope).max().unwrap_or(1));
        let done: Vec<i64> = metrics.points.iter().filter_map(|p| p.completed).collect();
        let scope: Vec<i64> = metrics.points.iter().map(|p| p.scope).collect();
        let dates: Vec<NaiveDate> = metrics.points.iter().map(|p| p.date).collect();
        let status_index = metrics.points.iter().position(|p| p.date == metrics.status_date);

        // The one scope movement that can be shown without a history of the plan.
        let fourth = match metrics.scope_change() {
            Some(0) => ("Since baseline", "unchanged".to_string()),
            Some(change) if change > 0 => ("Since baseline", format!("{} added", basis.format(change))),
            Some(change) => ("Since baseline", format!("{} dropped", basis.format(-change))),
            None => (
                "Forecast finish",
                metrics.projected_finish.map(|d| d.format("%d %b %Y").to_string()).unwrap_or_else(|| "not yet".into()),
            ),
        };
        let note = if dates.len() < 2 {
            Some("The plan is one day long, so there is no line to draw across it yet. The figures above are the whole story.")
        } else if done.len() < 2 {
            Some("The status date is on or before the plan's first day, so there is nothing completed to draw yet.")
        } else {
            None
        };

        let rows: Vec<(NaiveDate, i64, i64, i64)> =
            metrics.points.iter().filter_map(|p| Some((p.date, p.completed?, p.remaining?, p.scope))).collect();
        let count = rows.len();
        let table = rep_table(&BURNUP_COLUMNS, count, &self.scroll, 4, c, move |i| {
            let (date, done, remaining, scope) = rows[i];
            div()
                .id(("bu", i))
                .child(rep_cell(BURNUP_COLUMNS[0], c).child(date.format("%d %b %Y").to_string()))
                .child(rep_cell(BURNUP_COLUMNS[1], c).child(basis.format(done)))
                .child(rep_cell(BURNUP_COLUMNS[2], c).child(basis.format(remaining)))
                .child(rep_cell(BURNUP_COLUMNS[3], c).child(basis.format(scope)))
        });

        vec![
            report_head(
                "Burnup",
                format!(
                    "{} completed, rising towards the plan's total. The scope line is that total as it stands today: no record is kept of when scope was added, so it cannot rise part way along. What the plan has gained or lost since the baseline is the figure beside it.",
                    basis.label()
                ),
                c,
            )
            .into_any_element(),
            figures(
                vec![
                    ("Scope", basis.format(metrics.total)),
                    ("Completed", basis.format(metrics.completed)),
                    ("Remaining", basis.format(metrics.remaining())),
                    fourth,
                ],
                c,
            )
            .into_any_element(),
            chart_box(c)
                .child(axis_title(measure_title(basis, "done", peak), c))
                .child(burn_chart(
                    BurnSeries {
                        peak,
                        dates,
                        basis,
                        status_index,
                        lines: vec![(scope, 1.5, None, c.ink_faint), (done, 2.5, None, c.bar_progress)],
                    },
                    c,
                ))
                .children(note.map(|text| chart_note(text, c)))
                .child(legend(vec![legend_entry("Scope", c.ink_faint, false), legend_entry("Completed", c.bar_progress, false)], c))
                .into_any_element(),
            section("Day by day, to the status date", c).into_any_element(),
            table.into_any_element(),
        ]
    }

    fn velocity(&self, metrics: &Metrics, c: Colours) -> Vec<AnyElement> {
        let basis = metrics.basis;
        let today = metrics.status_date;
        // A velocity chart shows the iterations that have happened. One that has
        // not started yet has no velocity to report, only a plan.
        let shown: Vec<&aop_core::agile::Iteration> =
            metrics.iterations.iter().filter(|iteration| iteration.start <= today).collect();
        let fastest = shown
            .iter()
            .map(|i| i.planned.max(i.completed))
            .max()
            .unwrap_or(1)
            .max(metrics.average_velocity)
            .max(1);
        let average = metrics.average_velocity;
        let cadence = if metrics.iterations_declared {
            "Iterations are the sprints the plan declares."
        } else {
            "The plan declares no sprints, so iterations are fixed windows from its start."
        };

        // Planned behind, completed in front, so the gap between them is the
        // thing you read rather than two bars to compare by eye.
        const CHART_H: f32 = 260.0;
        const AXIS_W: f32 = 78.0;
        const FOOT: f32 = 16.0;
        let (_, per_unit) = basis.axis_unit(fastest);
        let scale = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);
                let w = f32::from(bounds.size.width);
                let inner = CHART_H - FOOT;
                // The scale the bars are read against. Bars with no axis show
                // which iteration was busiest but not by how much.
                for step in 0..=4 {
                    let value = fastest * step / 4;
                    let y = oy + inner * (1.0 - step as f32 / 4.0);
                    hline(ox + AXIS_W, ox + w, y, 1.0, c.grid_line, window);
                    paint_label(axis_tick(value, per_unit), (ox + 66.0, y + 3.5), 9.5, c.ink_faint, 1.0, window, cx);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        // The average, which is the line a velocity chart is actually read
        // against: without it a column of bars says which iteration was
        // busiest and nothing about whether the team is holding its pace.
        let average_line = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                if average <= 0 {
                    return;
                }
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);
                let w = f32::from(bounds.size.width);
                let inner = CHART_H - FOOT;
                let share = (average as f32 / fastest as f32).min(1.0);
                let y = oy + inner * (1.0 - share);
                let mut line = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.0), px(4.0)]);
                line.move_to(point(px(ox + AXIS_W), px(y)));
                line.line_to(point(px(ox + w), px(y)));
                if let Ok(path) = line.build() {
                    window.paint_path(path, c.accent_bright);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let bars = shown.iter().map(|iteration| {
            let planned = (iteration.planned as f32 / fastest as f32).min(1.0);
            let done = (iteration.completed as f32 / fastest as f32).min(1.0);
            // The iteration in progress is not a finished number, so it is
            // drawn as one still being filled in rather than as a delivered
            // total.
            let running = iteration.is_running(today);
            div()
                .id(("vel", iteration.number))
                .flex_1()
                .min_w(px(10.0))
                .h_full()
                .relative()
                .tooltip(Tooltip::text(format!("{}: {} to {}", iteration.name, iteration.start, iteration.end)))
                .child(div().absolute().bottom_0().left_0().right_0().h(relative(planned)).rounded_t(px(3.0)).bg(c.bar).opacity(0.35))
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(relative(done))
                        .rounded_t(px(3.0))
                        .bg(c.bar_progress)
                        .when(running, |bar| bar.opacity(0.55)),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(px(-15.0))
                        .left_0()
                        .right_0()
                        .text_center()
                        .text_size(px(9.5))
                        .text_color(c.ink_faint)
                        .child(format!("{}", iteration.number)),
                )
        });
        let chart = div()
            .relative()
            .h(px(CHART_H))
            .my(px(10.0))
            .child(scale)
            .child(div().absolute().top_0().bottom(px(FOOT)).left(px(AXIS_W)).right_0().flex().items_end().gap(px(6.0)).children(bars))
            .child(average_line);

        let iterations = metrics.iterations.clone();
        let count = iterations.len();
        let table = rep_table(&ITERATION_COLUMNS, count, &self.scroll, 4, c, move |i| {
            let iteration = &iterations[i];
            let status = if iteration.is_finished(today) {
                "Closed"
            } else if iteration.is_running(today) {
                "In progress"
            } else {
                "Not started"
            };
            let cols = ITERATION_COLUMNS;
            div()
                .id(("it", i))
                .child(rep_cell(cols[0], c).child(format!("{}", iteration.number)))
                .child(rep_cell(cols[1], c).child(iteration.name.clone()))
                .child(rep_cell(cols[2], c).child(iteration.start.format("%d %b %Y").to_string()))
                .child(rep_cell(cols[3], c).child(iteration.end.format("%d %b %Y").to_string()))
                .child(rep_cell(cols[4], c).child(format!("{}", iteration.planned_tasks)))
                .child(rep_cell(cols[5], c).child(format!("{}", iteration.completed_tasks)))
                .child(rep_cell(cols[6], c).child(basis.format(iteration.planned)))
                .child(rep_cell(cols[7], c).child(basis.format(iteration.completed)))
                .child(rep_cell(cols[8], c).child(status))
        });

        vec![
            report_head(
                "Velocity",
                format!(
                    "{} delivered per iteration. Only tasks reported finished count, because a task half done was not delivered, and each is credited to the iteration its actual finish falls in, or its scheduled finish where the plan records no actual. A planning aid for forecasting the next iteration, not a measure of anybody's productivity. {cadence}",
                    basis.label()
                ),
                c,
            )
            .into_any_element(),
            figures(
                vec![
                    ("Average", basis.format(metrics.average_velocity)),
                    ("Iterations", format!("{} of {} closed", metrics.closed_iterations(), metrics.iterations.len())),
                    ("Not yet finished", basis.format(metrics.incomplete)),
                    (
                        "Forecast finish",
                        metrics.projected_finish.map(|d| d.format("%d %b %Y").to_string()).unwrap_or_else(|| "not yet".into()),
                    ),
                ],
                c,
            )
            .into_any_element(),
            chart_box(c)
                // What the bars are counting, so a bar can be read as a
                // quantity rather than only against the bar beside it.
                .child(axis_title(measure_title(basis, "delivered", fastest), c))
                .child(chart)
                .when(shown.is_empty(), |b| b.child(chart_note("No iteration has started yet, so there is no velocity to show.", c)))
                .child(legend(
                    vec![
                        legend_entry("Planned", c.bar, false),
                        legend_entry("Delivered", c.bar_progress, false),
                        legend_entry("Average", c.accent_bright, true),
                    ],
                    c,
                ))
                .into_any_element(),
            section("By iteration", c).into_any_element(),
            table.into_any_element(),
        ]
    }
}

// ---- critical path

struct CriticalFigures {
    path: Vec<CriticalStep>,
    minutes: i64,
    zero_slack: usize,
}

/// One task of the chain, as its row in the table shows it.
#[derive(Clone)]
struct ChainRow {
    row: usize,
    name: String,
    joint: String,
    start: String,
    finish: String,
    duration: String,
}

fn critical_figures(project: &aop_core::Project) -> CriticalFigures {
    let path = aop_core::critical_path(project);
    // The elapsed working span, not the sum of the task durations. A chain
    // carrying a ten day lag occupies twelve days and did two days of work, and
    // the figure is labelled as the span, so it has to be the span.
    let minutes = aop_core::critical_path_span_minutes(project, &path);
    // The scheduler's own answer, not the warning list's. Dismissing a
    // critical warning changes the colour a bar is drawn in; it does not give
    // the task slack, so it must not change the count either.
    let zero_slack =
        (0..project.tasks.len()).filter(|&i| !project.is_summary(i) && project.tasks[i].scheduled.critical).count();
    CriticalFigures { path, minutes, zero_slack }
}

impl ViewHost {
    /// The critical path as a page: the chain, then every task on it.
    fn critical_page(&self, figures_of: Rc<CriticalFigures>, c: Colours, cx: &App) -> AnyElement {
        let s = self.shared.state.read(cx);
        let project = &s.project;
        if project.tasks.is_empty() {
            return empty_state("Nothing to report yet.\nAdd tasks first.", c).bg(c.bg).into_any_element();
        }
        let hovered = *self.shared.hovered.0.read(cx);
        let swatch = cx.theme().palette.resolve(&project.bar_styles.critical).unwrap_or(c.danger);

        let mut children = vec![
            report_head(
                "Critical path",
                "The longest chain of dependent tasks, which is what sets the finish date. Every task on it has zero slack, so any delay here moves the whole project. Tasks with slack can move without doing that.".into(),
                c,
            )
            .into_any_element(),
            figures(
                vec![
                    ("Path length", format_duration(figures_of.minutes)),
                    ("Tasks on path", figures_of.path.len().to_string()),
                    ("Zero slack", figures_of.zero_slack.to_string()),
                    ("Project finish", format_date(project.finish_date)),
                ],
                c,
            )
            .into_any_element(),
        ];

        if figures_of.path.is_empty() {
            children.push(
                empty_state("Nothing is critical: every task has slack.", c).h(px(160.0)).into_any_element(),
            );
            return report_pane(&self.scroll, children, c);
        }

        children.push(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .mb(px(18.0))
                .text_size(px(11.0))
                .line_height(relative(1.5))
                .text_color(c.ink_soft)
                // The chart beside this draws the chain in the plan's own
                // critical bar colour, so the swatch takes it from there rather
                // than naming a colour the reader is not looking at.
                .child(div().flex_none().w(px(20.0)).h(px(10.0)).rounded(px(2.0)).bg(swatch))
                .child(div().min_w_0().child("The chart beside this is the chain, in order. Every task on it has zero slack, so delaying any one of them moves the project finish."))
                .into_any_element(),
        );
        children.push(section("Task by task", c).into_any_element());

        // The rows hold what they show, so the culled table can build any of
        // them without going back to the plan.
        let rows: Vec<ChainRow> = figures_of
            .path
            .iter()
            .filter_map(|step| {
                let task = project.tasks.get(step.index)?;
                Some(ChainRow {
                    row: step.index,
                    name: task.name.clone(),
                    joint: step
                        .link_from_previous
                        .map(|kind| kind.label().to_string())
                        .unwrap_or_else(|| "starts the path".into()),
                    start: format_date(task.scheduled.start),
                    finish: format_date(task.scheduled.finish),
                    duration: format_duration(task.scheduled.duration_minutes),
                })
            })
            .collect();
        let count = rows.len();
        let hover = self.shared.hovered.clone();
        let table_index = children.len();
        let cols = CRITICAL_COLUMNS;
        children.push(
            rep_table(&CRITICAL_COLUMNS, count, &self.scroll, table_index, c, move |i| {
                let ChainRow { row, name, joint, start, finish, duration } = rows[i].clone();
                let hot = hovered == Some(row);
                let hover = hover.clone();
                // Pointing at a row lights up its bar in the chart beside
                // this, and the other way round. The two panes are one answer
                // read two ways.
                div()
                    .id(("cp", i))
                    .when(hot, |r| r.bg(c.selection).border_1().border_color(c.accent_bright))
                    .on_hover(move |inside, _, cx| {
                        hover.0.update(cx, |hovered, cx| {
                            if *inside {
                                *hovered = Some(row);
                            } else if *hovered == Some(row) {
                                *hovered = None;
                            }
                            cx.notify();
                        });
                    })
                    .child(rep_cell(cols[0], c).child(format!("{}", i + 1)))
                    .child(rep_cell(cols[1], c).child(name))
                    .child(rep_cell(cols[2], c).text_color(c.ink_soft).child(joint))
                    .child(rep_cell(cols[3], c).child(start))
                    .child(rep_cell(cols[4], c).child(finish))
                    .child(rep_cell(cols[5], c).child(duration))
            })
            .into_any_element(),
        );
        report_pane(&self.scroll, children, c)
    }
}

// ---------------------------------------------------------------- spelling

/// The spelling panel: what the dictionary does not recognise, and what to do
/// about each one.
///
/// It floats beside the plan rather than replacing it. Correcting a word means
/// seeing the row it sits in, and a full screen list of mistakes takes away the
/// very thing being corrected.
///
/// The dictionary is built from the machine's own word lists, so this also has
/// to cope with there being none, which on a lean install is the normal case
/// rather than an error.
pub struct SpellingPanel {
    shared: Shared,
    /// Loaded once, off the interface thread: assembling it means reading a
    /// hundred thousand words. `None` until it has landed.
    dictionary: Option<aop_core::spelling::Dictionary>,
    sources: Vec<String>,
    /// The words to review, kept until the plan or the dictionary changes.
    found: Option<Rc<Vec<aop_core::spelling::Misspelling>>>,
    /// Which catalogue entry is downloading, if one is.
    busy: Option<usize>,
    /// What the last download or removal said, and whether it went well.
    outcome: Option<(bool, String)>,
    list: UniformListScrollHandle,
    /// Whether the word lists have been asked for. The panel is built with
    /// the window but read only once it is first opened, so a session that
    /// never checks spelling never reads a word list.
    requested: bool,
    _subscriptions: Vec<Subscription>,
}

impl SpellingPanel {
    pub fn new(shared: &Shared, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&shared.state, |this, _, cx| {
            this.found = None;
            cx.notify();
        })];
        Self {
            shared: shared.clone(),
            dictionary: None,
            sources: Vec::new(),
            found: None,
            busy: None,
            outcome: None,
            list: UniformListScrollHandle::new(),
            requested: false,
            _subscriptions: subscriptions,
        }
    }

    /// Read the word lists again, on a thread, and put the answer in place
    /// when it lands. `fresh` rebuilds rather than taking the cached list.
    fn reload(&self, fresh: bool, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        crate::cloud::off_thread(
            cx,
            move || {
                let dictionary = if fresh { crate::dictionary::rebuild() } else { crate::dictionary::load() };
                (dictionary, crate::dictionary::describe_sources())
            },
            move |outcome, cx| {
                let _ = me.update(cx, |this, cx| {
                    if let Some((dictionary, sources)) = outcome {
                        this.dictionary = Some(dictionary);
                        this.sources = sources;
                    } else {
                        this.dictionary = Some(Default::default());
                    }
                    this.found = None;
                    cx.notify();
                });
            },
        );
    }

    fn download(&mut self, entry: usize, cx: &mut Context<Self>) {
        self.busy = Some(entry);
        cx.notify();
        let me = cx.entity().downgrade();
        crate::cloud::off_thread_async(
            cx,
            move || async move {
                let item = &crate::dictionary::CATALOGUE[entry];
                let result = crate::dictionary::download(item).await;
                let rebuilt = result.is_ok().then(crate::dictionary::rebuild);
                (result, rebuilt, crate::dictionary::describe_sources())
            },
            move |outcome, cx| {
                let _ = me.update(cx, |this, cx| {
                    this.busy = None;
                    let name = crate::dictionary::CATALOGUE[entry].name;
                    match outcome {
                        Some((Ok(bytes), rebuilt, sources)) => {
                            this.outcome = Some((
                                true,
                                format!("{name} installed, {:.1} MB, checksum verified.", bytes as f64 / 1_048_576.0),
                            ));
                            if let Some(dictionary) = rebuilt {
                                this.dictionary = Some(dictionary);
                            }
                            this.sources = sources;
                            this.found = None;
                        }
                        Some((Err(complaint), _, _)) => this.outcome = Some((false, complaint)),
                        None => this.outcome = Some((false, format!("Downloading {name} failed."))),
                    }
                    cx.notify();
                });
            },
        );
    }

    fn remove(&mut self, entry: usize, cx: &mut Context<Self>) {
        let item = &crate::dictionary::CATALOGUE[entry];
        crate::dictionary::remove(item);
        self.outcome = Some((true, format!("Removed {}.", item.name)));
        self.reload(true, cx);
        cx.notify();
    }

    fn found(&mut self, cx: &App) -> Rc<Vec<aop_core::spelling::Misspelling>> {
        if let Some(found) = &self.found {
            return found.clone();
        }
        let found = match &self.dictionary {
            Some(dictionary) => {
                let s = self.shared.state.read(cx);
                aop_core::spelling::check(&s.project, dictionary, &s.ignored_words)
            }
            None => Vec::new(),
        };
        let found = Rc::new(found);
        self.found = Some(found.clone());
        found
    }

    /// The dictionaries that can be fetched, and the ones already here.
    ///
    /// Downloading is always the user's choice. Nothing is fetched at start up
    /// and nothing is bundled, which is what keeps a word list's licence off
    /// this product while still letting a machine with none become useful.
    fn shelf(&self, c: Colours, cx: &mut Context<Self>) -> Div {
        let note = self.outcome.as_ref().map(|(ok, message)| {
            div()
                .mt(px(10.0))
                .mb(px(4.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(6.0))
                .text_size(px(11.5))
                .border_1()
                .text_color(c.ink)
                .when(*ok, |n| n.bg(c.accent_dim).border_color(c.accent_line))
                .when(!*ok, |n| n.bg(c.danger_bg).border_color(c.danger))
                .child(message.clone())
        });
        let count = crate::dictionary::CATALOGUE.len();
        let rows = crate::dictionary::CATALOGUE.iter().enumerate().map(|(i, entry)| {
            let installed = entry.is_installed();
            let working = self.busy == Some(i);
            let size = entry.bytes as f64 / 1_048_576.0;
            let action: AnyElement = if working {
                div().text_size(px(11.0)).text_color(c.accent_bright).child("Downloading\u{2026}").into_any_element()
            } else if installed {
                small_button(("dict-remove", i), "Remove", false, c)
                    .on_click(cx.listener(move |this, _, _, cx| this.remove(i, cx)))
                    .into_any_element()
            } else {
                small_button(("dict-get", i), "Download", true, c)
                    .when(self.busy.is_none(), |b| b.on_click(cx.listener(move |this, _, _, cx| this.download(i, cx))))
                    .when(self.busy.is_some(), |b| b.opacity(0.4))
                    .into_any_element()
            };
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .px(px(2.0))
                .py(px(7.0))
                .when(i + 1 < count, |r| r.border_b_1().border_color(c.line_soft))
                .child(div().flex_1().min_w_0().text_size(px(12.0)).text_color(c.ink).child(entry.name))
                .child(div().font_family(cx.theme().mono.clone()).text_size(px(10.5)).text_color(c.ink_faint).child(entry.code))
                .child(div().min_w(px(58.0)).text_right().text_size(px(10.5)).text_color(c.ink_faint).child(format!("{size:.1} MB")))
                .child(action)
        });
        div()
            .mb(px(14.0))
            .child(card_head("Dictionaries", "downloaded on request, never bundled".into(), c))
            .children(note)
            .child(div().mt(px(8.0)).children(rows))
    }
}

/// The small buttons of the spelling panel: a filled one for the thing to do
/// and a plain one for the rest. `.spell-fix` and `.spell-skip` in the old
/// sheet.
fn small_button(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, primary: bool, c: Colours) -> Stateful<Div> {
    let (bg, border, ink, hover) =
        if primary { (c.accent, c.accent, c.on_accent, c.accent_bright) } else { (c.surface_3, c.line, c.ink, c.hover) };
    div()
        .id(id)
        .flex_none()
        .px(px(10.0))
        .py(px(3.0))
        .rounded(px(4.0))
        .text_size(px(11.0))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(ink)
        .when(primary, |b| b.font_weight(gpui::FontWeight::SEMIBOLD))
        .hover(move |s| s.bg(hover))
        .child(label.into())
}

fn card_head(title: &'static str, note: String, c: Colours) -> Div {
    div()
        .flex()
        .items_baseline()
        .justify_between()
        .gap(px(10.0))
        .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(c.ink).child(title))
        .child(div().min_w_0().text_size(px(11.0)).text_color(c.ink_faint).child(note))
}

/// One row of the list of words to review, fixed in height so the list can
/// be virtualised.
const SPELL_ROW_H: f32 = 38.0;

impl Render for SpellingPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !std::mem::replace(&mut self.requested, true) {
            self.reload(false, cx);
        }
        let c = *cx.colours();
        let state = self.shared.state.clone();
        let loading = self.dictionary.is_none();
        let known = self.dictionary.as_ref().map_or(0, |d| d.len());
        let found = self.found(cx);

        let close = state.clone();
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .pl(px(14.0))
            .pr(px(10.0))
            .py(px(9.0))
            .border_b_1()
            .border_color(c.line)
            .bg(c.surface_3)
            .child(div().text_size(px(12.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(c.ink).child("Spelling"))
            .child(
                Button::icon_only("spell-close", "x")
                    .icon_size(13.0)
                    .tooltip("Close")
                    .on_click(move |_, _, cx| close.edit(cx, |s| s.spelling_open = false)),
            );

        let no_dictionary = (!loading && known == 0).then(|| {
            div()
                .mb(px(14.0))
                .child(card_head("No dictionary yet", String::new(), c))
                .child(
                    div()
                        .mt(px(10.0))
                        .max_w(px(720.0))
                        .text_size(px(11.0))
                        .line_height(relative(1.6))
                        .text_color(c.ink_soft)
                        .child("No word list is shipped with the application: the usual ones are licensed in ways that would spread to this product. It reads whatever the machine already has, and this one has none. Fetch one below, or install one with your package manager."),
                )
        });

        // As tall as the rows, but never taller than leaves the rest of the
        // panel in view: the list scrolls inside itself, as it did before.
        let room = (f32::from(window.viewport_size().height) - 300.0).max(SPELL_ROW_H * 3.0);
        let list_h = (found.len() as f32 * SPELL_ROW_H).min(room);
        let rows_state = state.clone();
        let rows_found = found.clone();
        let me = cx.entity().downgrade();
        let list: AnyElement = if loading {
            div().h(px(140.0)).flex().items_center().justify_center().text_size(px(12.0)).text_color(c.ink_faint).child("Reading the word lists\u{2026}").into_any_element()
        } else if found.is_empty() {
            div().h(px(140.0)).flex().items_center().justify_center().text_size(px(12.0)).text_color(c.ink_faint).child("Nothing to correct.").into_any_element()
        } else {
            crate::viewport::virtual_rows("spell-list", found.len(), move |slot, _, _| {
                spell_row(&rows_state, &me, &rows_found, slot, c)
            })
            .track_scroll(&self.list)
            .mt(px(10.0))
            .h(px(list_h))
            .into_any_element()
        };

        let rescan = cx.listener(|this, _, _, cx| this.reload(true, cx));
        let foot = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .mt(px(14.0))
            .pt(px(10.0))
            .border_t_1()
            .border_color(c.line)
            .text_size(px(10.5))
            .text_color(c.ink_faint)
            .child(div().min_w_0().child(if self.sources.is_empty() {
                "No word list found on this machine.".to_string()
            } else {
                format!("Built from {} word list(s) on this machine.", self.sources.len())
            }))
            .child(small_button("spell-rescan", "Rescan", false, c).tooltip(Tooltip::text("Read the machine's word lists again")).on_click(rescan));

        let body = div()
            .id("spell-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(14.0))
            .pt(px(12.0))
            .pb(px(14.0))
            .children(no_dictionary)
            .child(self.shelf(c, cx))
            .child(
                div()
                    .child(card_head("Spelling", format!("{} to review \u{00b7} {known} words known", found.len()), c))
                    .child(list)
                    .child(foot),
            );

        // Floats over the right of the workspace: the plan stays visible,
        // because a correction only makes sense next to the row it belongs to.
        div()
            .id("spell-panel")
            .absolute()
            .top(px(108.0))
            .right(px(12.0))
            .bottom(px(34.0))
            .w(px(460.0))
            .max_w(window.viewport_size().width - px(24.0))
            .occlude()
            .flex()
            .flex_col()
            .border_1()
            .border_color(c.line)
            .rounded(px(9.0))
            .bg(c.surface_4)
            .shadow(cx.theme().shadow())
            .overflow_hidden()
            .child(head)
            .child(body)
    }
}

fn spell_row(
    state: &Entity<AppState>,
    panel: &gpui::WeakEntity<SpellingPanel>,
    found: &[aop_core::spelling::Misspelling],
    slot: usize,
    c: Colours,
) -> AnyElement {
    let Some(item) = found.get(slot) else {
        return div().into_any_element();
    };
    let place = item.place;
    let suggestions = item.suggestions.iter().take(3).enumerate().map(|(k, suggestion)| {
        let state = state.clone();
        let from = item.word.clone();
        let to = suggestion.clone();
        small_button(SharedString::from(format!("fix-{slot}-{k}")), suggestion.clone(), true, c)
            .on_click(move |_, _, cx| state.edit(cx, |s| s.correct_spelling(place, &from, &to)))
    });
    let ignore = {
        let state = state.clone();
        let word = item.word.clone();
        small_button(("spell-ignore", slot), "Ignore", false, c).on_click(move |_, _, cx| state.edit(cx, |s| s.ignore_word(&word)))
    };
    let learn = {
        let panel = panel.clone();
        let word = item.word.clone();
        small_button(("spell-learn", slot), "Add to dictionary", false, c)
            .tooltip(Tooltip::text("Remember this word on this machine"))
            .on_click(move |_, _, cx| {
                // Written to the word list for next time, and put into the one
                // already loaded, or the word stays flagged until a rescan.
                crate::dictionary::remember(&word);
                let _ = panel.update(cx, |this, cx| {
                    if let Some(dictionary) = this.dictionary.as_mut() {
                        dictionary.add(&word);
                    }
                    this.found = None;
                    cx.notify();
                });
            })
    };
    div()
        .flex()
        .items_center()
        .gap(px(14.0))
        .h(px(SPELL_ROW_H))
        .px(px(4.0))
        .border_b_1()
        .border_color(c.line_soft)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_baseline()
                .gap(px(10.0))
                .overflow_hidden()
                .child(
                    div()
                        .flex_none()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_size(px(12.5))
                        .text_color(c.warn)
                        .underline()
                        .child(item.word.clone()),
                )
                .child(div().flex_none().text_size(px(10.0)).text_color(c.ink_faint).whitespace_nowrap().child(item.place.label()))
                .child(div().flex_1().min_w_0().text_size(px(11.0)).text_color(c.ink_soft).truncate().child(item.context.clone())),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.0))
                .children(suggestions)
                .when(item.suggestions.is_empty(), |acts| {
                    acts.child(div().text_size(px(10.5)).italic().text_color(c.ink_faint).child("no suggestion"))
                })
                .child(ignore)
                .child(learn),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_fits_its_bar_is_shown_whole() {
        assert_eq!(fit_bar_label("Kickoff", 200.0), "Kickoff");
    }

    #[test]
    fn a_name_too_long_for_its_bar_is_cut_rather_than_left_to_overrun() {
        // Left alone it would run across the bars beside it and read as
        // belonging to the wrong task.
        let cut = fit_bar_label("Deliver workstream one and review", 80.0);
        assert!(cut.ends_with('\u{2026}'));
        assert!(cut.chars().count() < "Deliver workstream one and review".chars().count());
    }

    #[test]
    fn a_bar_with_no_room_shows_nothing_rather_than_an_ellipsis() {
        // A lone "…" says less than a bar with the name on hover.
        assert_eq!(fit_bar_label("Kickoff", 12.0), "");
        assert_eq!(fit_bar_label("Kickoff", 0.0), "");
    }

    #[test]
    fn a_negative_width_is_handled_rather_than_panicking() {
        assert_eq!(fit_bar_label("Kickoff", -50.0), "");
    }

    fn resource(kind: ResourceKind, rate: f64, per_use: f64) -> Resource {
        let mut resource = Resource::new(1, "Someone");
        resource.kind = kind;
        resource.standard_rate = rate;
        resource.cost_per_use = per_use;
        resource
    }

    #[test]
    fn a_work_booking_is_charged_by_the_hour_plus_its_per_use_fee() {
        // Two days at full time, charged at the rate, with the call-out fee
        // the scheduler also charges.
        let cost = booking_cost(&resource(ResourceKind::Work, 50.0, 25.0), &Assignment::new(1, 1.0), 960);
        assert!((cost - (16.0 * 50.0 + 25.0)).abs() < 0.01);
    }

    #[test]
    fn a_material_is_charged_by_the_unit_rather_than_by_the_hour() {
        // Hours times rate against a material invents a cost out of how long
        // the task runs, which the plan's own totals never counted.
        let cost = booking_cost(&resource(ResourceKind::Material, 12.0, 30.0), &Assignment::new(1, 5.0), 4800);
        assert!((cost - (5.0 * 12.0 + 30.0)).abs() < 0.01);
    }

    #[test]
    fn a_cost_resource_is_a_lump_sum_with_nothing_added_on_top() {
        let cost = booking_cost(&resource(ResourceKind::Cost, 400.0, 99.0), &Assignment::new(1, 2.0), 4800);
        assert!((cost - 800.0).abs() < 0.01, "the per-use fee is not charged again");
    }

    #[test]
    fn only_a_work_resource_books_work() {
        assert_eq!(booking_work(&resource(ResourceKind::Work, 0.0, 0.0), &Assignment::new(1, 0.5), 960), 480);
        assert_eq!(booking_work(&resource(ResourceKind::Material, 0.0, 0.0), &Assignment::new(1, 5.0), 960), 0);
        assert_eq!(booking_work(&resource(ResourceKind::Cost, 0.0, 0.0), &Assignment::new(1, 1.0), 960), 0);
    }

    #[test]
    fn a_series_that_stops_early_is_drawn_on_the_full_axis() {
        // The actual line ends at the status date. Drawn over its own length
        // it would stretch across the whole chart and read as complete.
        let plot = Plot::new(200.0, 100.0);
        let short = plot.partial_points(&[10, 5], 5, 10);
        let full = plot.partial_points(&[10, 5], 2, 10);
        assert_ne!(short, full, "half a series must not fill the width");
        let last = short.last().copied().unwrap_or_default();
        assert!((last.0 - (plot.left + plot.inner_w() / 4.0)).abs() < 0.01);
        assert!((last.1 - (plot.top + plot.inner_h() / 2.0)).abs() < 0.01);
    }

    #[test]
    fn an_axis_names_its_unit_once_and_a_count_names_it_never_twice() {
        assert_eq!(measure_title(Basis::Work, "remaining", 4800), "work remaining (days)");
        assert_eq!(measure_title(Basis::Count, "remaining", 12), "tasks remaining");
    }

    /// A bar wanting the pixels `left..right`, named by a task index so the
    /// packing can be read back task by task.
    fn span(task: usize, left: f64, right: f64) -> Span {
        Span { task, left, right }
    }

    /// The sub-row the packing gave one task.
    fn row_of(packed: &Packed, task: usize) -> usize {
        packed
            .slots
            .iter()
            .find(|slot| slot.task == task)
            .map(|slot| slot.row)
            .unwrap_or_else(|| panic!("task {task} was not placed"))
    }

    #[test]
    fn tasks_that_overlap_in_time_are_stacked_rather_than_drawn_on_top_of_each_other() {
        // The whole bug: one y per resource put every bar on the same line, so
        // a busy resource read as a single unreadable smear.
        let packed = pack_band(&[span(0, 0.0, 100.0), span(1, 50.0, 150.0)], MAX_SUB_ROWS);
        assert_eq!(packed.rows, 2);
        assert_ne!(row_of(&packed, 0), row_of(&packed, 1));
    }

    #[test]
    fn tasks_that_only_touch_share_a_sub_row() {
        // One finishing exactly where the next starts is not an overlap, and
        // opening a row for it would waste the height.
        let packed = pack_band(&[span(0, 0.0, 100.0), span(1, 100.0, 200.0)], MAX_SUB_ROWS);
        assert_eq!(packed.rows, 1);
        assert_eq!(row_of(&packed, 0), row_of(&packed, 1));
    }

    #[test]
    fn bars_arriving_out_of_order_still_pack_into_the_fewest_rows() {
        // First-fit only reaches the minimum if the bars are taken in start
        // order, which the packing does for itself rather than trusting its
        // caller to have sorted them.
        let packed = pack_band(&[span(0, 200.0, 300.0), span(1, 0.0, 100.0), span(2, 100.0, 200.0)], MAX_SUB_ROWS);
        assert_eq!(packed.rows, 1);
        assert_eq!(packed.slots.len(), 3);
    }

    #[test]
    fn a_resource_with_nothing_booked_still_gets_a_band() {
        // Seeing who is idle is half the point of the view, so an empty
        // resource keeps a row's worth of height rather than collapsing.
        let packed = pack_band(&[], MAX_SUB_ROWS);
        assert_eq!(packed.rows, 0);
        assert!(packed.slots.is_empty());
        assert_eq!(band_height(0), band_height(1));
    }

    #[test]
    fn a_band_is_as_tall_as_the_sub_rows_it_used() {
        let packed =
            pack_band(&[span(0, 0.0, 100.0), span(1, 10.0, 110.0), span(2, 20.0, 120.0)], MAX_SUB_ROWS);
        assert_eq!(packed.rows, 3);
        assert_eq!(band_height(packed.rows), BAND_PAD * 2.0 + 3.0 * BAR_H + 2.0 * SUB_ROW_GAP);
        // Every bar sits clear of the one above it.
        assert_eq!(row_y(0.0, 1) - row_y(0.0, 0), BAR_H + SUB_ROW_GAP);
    }

    #[test]
    fn the_row_cap_counts_what_it_turns_away_rather_than_dropping_it_in_silence() {
        // A band a thousand rows deep is a wall to scroll past, but work that
        // vanishes without a word is worse than work that is merely off screen.
        let all: Vec<Span> = (0..MAX_SUB_ROWS + 8).map(|i| span(i, i as f64, i as f64 + 1000.0)).collect();
        let packed = pack_band(&all, MAX_SUB_ROWS);
        assert_eq!(packed.rows, MAX_SUB_ROWS);
        assert_eq!(packed.slots.len(), MAX_SUB_ROWS);
        assert_eq!(packed.turned_away, 8);
        assert!(cap_note(packed.turned_away).contains('8'));
        assert!(cap_note(0).is_empty());
    }

    #[test]
    fn a_bar_knows_how_much_clear_space_follows_it_in_its_own_row() {
        let packed = pack_band(&[span(0, 0.0, 100.0), span(1, 160.0, 200.0)], MAX_SUB_ROWS);
        let first = packed.slots.iter().find(|slot| slot.task == 0).map(|slot| slot.room_right);
        assert_eq!(first, Some(60.0));
        let last = packed.slots.iter().find(|slot| slot.task == 1).map(|slot| slot.room_right);
        assert_eq!(last, Some(f64::INFINITY), "nothing follows the last bar in a row");
    }

    #[test]
    fn a_bar_too_narrow_for_its_name_writes_it_in_the_space_beside_it() {
        // Otherwise it is an unlabelled stub, which on a dense plan is most of
        // them: a wall of grey with nothing to read.
        let narrow = Slot { task: 0, left: 200.0, right: 204.0, row: 0, room_right: 300.0 };
        let view = bar_view("Kickoff", &narrow, 0.0, gpui::black(), gpui::white(), 1000.0);
        assert!(view.inside.is_empty(), "nothing fits in four pixels");
        assert_eq!(view.outside, "Kickoff");
    }

    #[test]
    fn a_label_beside_a_bar_never_runs_over_the_bar_that_follows_it() {
        let crowded = Slot { task: 0, left: 200.0, right: 204.0, row: 0, room_right: 6.0 };
        let view = bar_view("Kickoff", &crowded, 0.0, gpui::black(), gpui::white(), 1000.0);
        assert!(view.outside.is_empty());
        // Nor off the end of the chart, when it is the last bar in its row.
        let at_edge = Slot { task: 0, left: 200.0, right: 204.0, row: 0, room_right: f64::INFINITY };
        let view = bar_view("Kickoff", &at_edge, 0.0, gpui::black(), gpui::white(), 210.0);
        assert!(view.outside.is_empty());
    }

    #[test]
    fn a_bar_wide_enough_keeps_its_name_inside_itself() {
        let wide = Slot { task: 0, left: 200.0, right: 400.0, row: 2, room_right: 500.0 };
        let view = bar_view("Kickoff", &wide, 40.0, gpui::black(), gpui::white(), 1000.0);
        assert_eq!(view.inside, "Kickoff");
        assert!(view.outside.is_empty(), "one label, not two");
        assert_eq!(view.y, row_y(40.0, 2));
        assert_eq!(view.w, 200.0);
    }

    #[test]
    fn work_typed_into_a_usage_cell_reads_as_hours_unless_it_says_otherwise() {
        assert_eq!(parse_work_cell("6", 480), Some(360.0));
        assert_eq!(parse_work_cell("6h", 480), Some(360.0));
        assert_eq!(parse_work_cell("30m", 480), Some(30.0));
        assert_eq!(parse_work_cell("1.5d", 480), Some(720.0));
        assert_eq!(parse_work_cell("1w", 480), Some(2400.0));
        assert_eq!(parse_work_cell("", 480), Some(0.0));
        assert_eq!(parse_work_cell("lots", 480), None);
    }

    fn at(day: u32, hour: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 3, day).unwrap().and_hms_opt(hour, 0, 0).unwrap()
    }

    #[test]
    fn peak_units_add_up_only_bookings_that_overlap() {
        // Half time all week, full time on Tuesday, and a booking that starts
        // exactly where Tuesday's ends.
        let mut spans = vec![(at(2, 8), at(6, 17), 0.5), (at(3, 8), at(3, 17), 1.0), (at(3, 17), at(4, 17), 1.0)];
        assert_eq!(peak_units(&mut spans), 1.5);
    }

    #[test]
    fn a_table_can_name_a_resource_field_by_its_project_name_or_short_form() {
        assert_eq!(resource_column("Std. Rate").map(|c| c.key), Some("rate"));
        assert_eq!(resource_column("Name").map(|c| c.key), Some("name"));
        assert_eq!(resource_column("Material").map(|c| c.key), Some("material"));
        assert!(resource_column("Peak").is_some_and(|c| !c.editable));
        assert!(resource_column("Flavour").is_none());
    }

    #[test]
    fn every_resource_sheet_field_takes_what_project_takes() {
        let mut state = AppState::new();
        state.add_resource("Ada");
        state.set_resource_field(0, "ovt", "$45.50/hr");
        state.set_resource_field(0, "per_use", "12");
        state.set_resource_field(0, "accrue", "end");
        state.set_resource_field(0, "booking", "pro");
        state.set_resource_field(0, "generic", "yes");
        state.set_resource_field(0, "material", "tonnes");
        state.set_resource_field(0, "kind", "mat");
        let ada = &state.project.resources[0];
        assert_eq!(ada.overtime_rate, 45.5);
        assert_eq!(ada.cost_per_use, 12.0);
        assert_eq!(ada.accrue_at, aop_core::AccrueAt::End);
        assert_eq!(ada.booking, aop_core::BookingType::Proposed);
        assert!(ada.generic);
        assert_eq!(ada.material_label, "tonnes");
        assert_eq!(ada.kind, ResourceKind::Material);
    }

    #[test]
    fn a_value_a_field_cannot_take_changes_nothing() {
        let mut state = AppState::new();
        state.add_resource("Ada");
        let before = state.project.resources[0].overtime_rate;
        state.set_resource_field(0, "ovt", "fast");
        state.set_resource_field(0, "accrue", "whenever");
        assert_eq!(state.project.resources[0].overtime_rate, before);
        assert_eq!(state.project.resources[0].accrue_at, aop_core::AccrueAt::Prorated);
    }

    #[test]
    fn the_project_calendar_is_kept_as_no_base_calendar() {
        let mut state = AppState::new();
        state.add_resource("Ada");
        let project_calendar = state.project.calendar.name.clone();
        state.set_resource_field(0, "calendar", &project_calendar.to_uppercase());
        assert!(state.project.resources[0].base_calendar.is_empty());
        state.set_resource_field(0, "calendar", "No Such Calendar");
        assert!(state.project.resources[0].base_calendar.is_empty());
    }

    fn two_people() -> (AppState, usize, ResourceId, ResourceId) {
        let mut state = AppState::new();
        state.add_resource("Ada");
        state.add_resource("Grace");
        let row = state.append_task("Survey");
        state.assign_resource_by_name(row, "Ada", 0.5);
        let (ada, grace) = (state.project.resources[0].id, state.project.resources[1].id);
        (state, row, ada, grace)
    }

    #[test]
    fn dropping_a_bar_on_another_resource_hands_the_task_over_at_the_same_units() {
        let (mut state, row, ada, grace) = two_people();
        state.team_planner_drop(row, Some(ada), Some(Some(grace)), 0, false);
        let task = &state.project.tasks[row];
        assert_eq!(task.assignments.len(), 1);
        assert_eq!(task.assignments[0].resource, grace);
        assert_eq!(task.assignments[0].units, 0.5);
        // One drop is one step to undo.
        state.undo();
        assert_eq!(state.project.tasks[row].assignments[0].resource, ada);
    }

    #[test]
    fn dropping_a_bar_on_the_unassigned_band_takes_the_resource_off() {
        let (mut state, row, ada, _) = two_people();
        state.team_planner_drop(row, Some(ada), Some(None), 0, false);
        assert!(state.project.tasks[row].assignments.is_empty());
    }

    #[test]
    fn dropping_a_bar_sideways_moves_its_start_and_pins_it() {
        let (mut state, row, ada, _) = two_people();
        let before = state.project.tasks[row].scheduled.start;
        state.team_planner_drop(row, Some(ada), Some(Some(ada)), 7, false);
        let task = &state.project.tasks[row];
        assert_eq!(task.constraint, aop_core::ConstraintType::StartNoEarlierThan);
        assert!(task.scheduled.start >= before + Duration::days(7));
        assert_eq!(task.assignments[0].resource, ada);
    }

    #[test]
    fn a_drop_that_goes_nowhere_changes_nothing() {
        let (mut state, row, ada, _) = two_people();
        let before = state.project.tasks[row].clone();
        state.team_planner_drop(row, Some(ada), Some(Some(ada)), 0, false);
        state.team_planner_drop(row, Some(ada), None, 0, false);
        let after = &state.project.tasks[row];
        assert_eq!(after.assignments, before.assignments);
        assert_eq!(after.constraint, before.constraint);
    }

    #[test]
    fn a_month_page_runs_from_the_monday_before_the_first_to_the_sunday_after_the_last() {
        // March 2026 starts on a Sunday and ends on a Tuesday.
        let (from, weeks, label) = calendar_span(aop_core::view::calendar::CalendarRange::Month, NaiveDate::from_ymd_opt(2026, 3, 18).unwrap(), 0);
        assert_eq!(from, NaiveDate::from_ymd_opt(2026, 2, 23).unwrap());
        assert_eq!(weeks, 6);
        assert_eq!(label, "March 2026");
        let (from, weeks, _) = calendar_span(aop_core::view::calendar::CalendarRange::Weeks(3), NaiveDate::from_ymd_opt(2026, 3, 18).unwrap(), 0);
        assert_eq!((from, weeks), (NaiveDate::from_ymd_opt(2026, 3, 16).unwrap(), 3));
    }

    #[test]
    fn a_calendar_page_starts_its_weeks_on_the_plans_first_day_of_the_week() {
        // Sunday first (6 counted from Monday): March 2026 starts on a
        // Sunday, so its page starts on the first itself and needs five weeks.
        let (from, weeks, _) = calendar_span(aop_core::view::calendar::CalendarRange::Month, NaiveDate::from_ymd_opt(2026, 3, 18).unwrap(), 6);
        assert_eq!(from, NaiveDate::from_ymd_opt(2026, 3, 1).unwrap());
        assert_eq!(weeks, 5);
        // Wednesday 18 March, in a week starting on Saturday.
        let (from, _, _) = calendar_span(aop_core::view::calendar::CalendarRange::Week, NaiveDate::from_ymd_opt(2026, 3, 18).unwrap(), 5);
        assert_eq!(from, NaiveDate::from_ymd_opt(2026, 3, 14).unwrap());
    }

    #[test]
    fn the_calendar_arrows_step_by_the_range_shown() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        assert_eq!(step_anchor(aop_core::view::calendar::CalendarRange::Month, day, true), NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
        assert_eq!(step_anchor(aop_core::view::calendar::CalendarRange::Month, day, false), NaiveDate::from_ymd_opt(2026, 11, 1).unwrap());
        assert_eq!(step_anchor(aop_core::view::calendar::CalendarRange::Week, day, true), day + Duration::days(7));
        assert_eq!(step_anchor(aop_core::view::calendar::CalendarRange::Weeks(2), day, false), day - Duration::days(14));
    }

    #[test]
    fn moving_a_task_on_the_calendar_moves_its_start_by_the_days_between() {
        let mut state = AppState::new();
        let row = state.append_task("Survey");
        let before = state.project.tasks[row].scheduled.start;
        state.shift_task_start(row, 14);
        assert_eq!(state.project.tasks[row].scheduled.start.date(), (before + Duration::days(14)).date());
    }

    #[test]
    fn links_run_left_to_right_in_the_network_layout() {
        let mut state = AppState::new();
        let a = state.append_task("Dig");
        let b = state.append_task("Pour");
        let id = state.project.tasks[a].id;
        state.set_link(b, id, aop_core::LinkType::FS, 0);
        let layout = network_layout(&state.project);
        let column = |row: usize| layout.nodes.iter().find(|n| n.0 == row).map(|n| n.1);
        assert!(column(a) < column(b));
        assert_eq!(layout.links.len(), 1);
    }

    #[test]
    fn a_link_label_names_its_type_and_any_lag() {
        assert_eq!(link_label(aop_core::LinkType::FS, 0), "FS");
        assert!(link_label(aop_core::LinkType::SS, 480).starts_with("SS +"));
        assert!(link_label(aop_core::LinkType::FF, -480).starts_with("FF -"));
    }
}

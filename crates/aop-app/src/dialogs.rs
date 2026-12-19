//! Modal dialogs: Task Information, Project Information, Assign Resources,
//! Change Working Time, and the message and about boxes.
//!
//! PORT: from dioxus-ref/src/dialogs.rs. Every dialog the old host matched on
//! is here, drawn through `floating::modal`.
//!
//! The old file was a set of components, each mounted fresh when its dialog
//! opened, so whatever was half typed lived in signals that died with it. One
//! host stays mounted here, so the same lifetime is kept by hand: the host
//! remembers which `Dialog` its form was built for, and builds a new one (new
//! text inputs, new subscriptions) the moment `state.dialog` names a different
//! one. Closing a dialog and opening the same one again therefore starts from
//! the plan, not from the abandoned edit, exactly as before.
//!
//! Keyboard: Enter does what the dialog's primary button does, Escape closes
//! it, and Tab moves between its text fields in the order they are laid out,
//! staying inside the dialog rather than wandering off into the grid behind it.

use std::collections::HashMap;
use std::path::PathBuf;

use chrono::Datelike;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, EntityId, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, SharedString, Subscription, Window, div, prelude::*, px, relative,
};

use aop_core::holidays;
use aop_core::textstyle::{StyleTarget, TextStyle};
use aop_core::update::UpdateOptions;
use aop_core::{
    CalendarTarget, ConstraintType, DayShifts, Field, FieldGroup, ResourceKind, ScheduleFrom, TaskMode,
    format_duration, format_work,
};

use crate::backstage::{Browse, BrowserEvent, FileBrowser};
use alterion_shell::backstage::{opt_check, setting};
use alterion_shell::dialogs::{form_row, grow, hint, sync_row, tick};
use crate::controls::{Button, Choice, Select, TextInput, TextInputEvent};
use crate::popups::{LinkEnd, LinkPicker, ResourcePicker};
use crate::state::{AppState, ColumnSpec, Dialog, Edit, PendingAction, QatCommand, format_date, parse_date};
use crate::theme::{ActiveTheme, Colours, text};
use crate::workspace::Shared;

mod assignment;
mod barstyles;
mod baseline;
mod calendar;
mod codes;
mod fields;
mod leveling;
mod rates;

// The dialogs of the parity work, each a view of its own in the module of
// the work that owns it (see `docs/MSP-PARITY.md`), drawn by
// `extra_dialogs` rather than by this host.
pub(crate) mod autocorrect;
pub(crate) mod clipboard_special;
pub(crate) mod compare;
pub(crate) mod gridlines;
pub(crate) mod hyperlink;
pub(crate) mod organizer;
pub(crate) mod best_practice;
pub(crate) mod outlook;
pub(crate) mod password;
pub(crate) mod page_setup;
pub(crate) mod pool;
pub(crate) mod report_designer;
pub(crate) mod sorting;
pub(crate) mod tables;
pub(crate) mod timeline_format;
pub(crate) mod timescale;
pub(crate) mod tracking;

use calendar::CalendarForm;
use fields::CustomForm;

/// What `Dialog::SyncBehind` holds, lent to the dialog that asks about it.
struct Behind<'a> {
    head: i64,
    sentence: &'a str,
    differences: &'a [aop_core::compare::Difference],
    changes: &'a [aop_core::history::Change],
    replayed: usize,
    asked: usize,
    more: bool,
}

/// Whichever dialog `state.dialog` names, as a modal.
pub struct DialogHost {
    shared: Shared,
    /// Held by the dialog's content, so Enter, Escape and Tab reach it when
    /// no text field has the keyboard.
    focus: FocusHandle,
    /// The dialog the form below was built for, and the form.
    open: Option<(Dialog, Form)>,
    /// A count of dialogs opened, carried in the modal's id. gpui keeps a
    /// scroll offset per element id, so with one id for every dialog a new
    /// one opened scrolled to where the last was left, its top cut off.
    opened: usize,
    /// The form's text inputs and borrowed views, dropped with it.
    subscriptions: Vec<Subscription>,
    /// Tab or Shift+Tab pressed in one of the form's fields, waiting for the
    /// next frame to move the keyboard on: the field says so through its
    /// events, which arrive without the window that focus needs.
    tab_pending: Option<bool>,
}

/// What a dialog keeps between frames: the edits not yet applied, and the
/// views it borrows. Everything else is read from the plan as it is drawn.
enum Form {
    /// Nothing held: the dialog shows the plan and its buttons act on it.
    Plain,
    /// The thing the dialog was opened for has gone (a deleted task, a
    /// version no longer kept), said in place of the form.
    Gone { title: &'static str, body: &'static str },
    Task(Box<TaskForm>),
    Resource(Box<ResourceForm>),
    Project(Box<ProjectForm>),
    Assign { new_name: Entity<TextInput> },
    Calendar(Box<CalendarForm>),
    Update(UpdateForm),
    Level(Box<leveling::LevelForm>),
    ClearLevel { selected: bool },
    Baseline(baseline::BaselineForm),
    Assignment(Box<assignment::AssignmentForm>),
    Codes(Box<codes::CodeForm>),
    Wbs(codes::WbsForm),
    Styles { target: StyleTarget },
    Drawing { text: Entity<TextInput>, width: Entity<TextInput> },
    /// Insert Project: the file browser, and Project's "Link to project"
    /// and "Read only" choices, which the pick reads when it lands.
    Subproject { browser: Entity<FileBrowser>, link: bool, read_only: bool },
    Column { search: Entity<TextInput> },
    Custom(Box<CustomForm>),
    External(ExternalForm),
    Bars { hex: Vec<(String, Entity<TextInput>)> },
    Template { project: Box<aop_core::Project>, report: Option<aop_core::schedule::ScheduleReport> },
}

struct TaskForm {
    row: usize,
    tab: usize,
    name: Entity<TextInput>,
    duration: Entity<TextInput>,
    /// General's Estimated box, beside Duration.
    estimated: bool,
    /// General's Start and Finish, as the dialog opened on them, so OK only
    /// pins a date that was actually typed over, as typing in the grid does.
    start: Entity<TextInput>,
    finish: Entity<TextInput>,
    start_was: String,
    finish_was: String,
    percent: Entity<TextInput>,
    notes: Entity<TextInput>,
    constraint: ConstraintType,
    constraint_date: Entity<TextInput>,
    deadline: Entity<TextInput>,
    mode: TaskMode,
    calendar: String,
    ignore_resource_calendars: bool,
    priority: Entity<TextInput>,
    stop: Entity<TextInput>,
    resume: Entity<TextInput>,
    task_type: aop_core::TaskType,
    effort_driven: bool,
    /// The code as the dialog opened on it, so OK only writes one that was
    /// actually typed over.
    wbs_was: String,
    wbs: Entity<TextInput>,
    fixed_cost: Entity<TextInput>,
    fixed_cost_accrual: aop_core::AccrueAt,
    /// General's Inactive, Hide task bar and Rollup boxes, and Advanced's
    /// Mark task as milestone and Earned value method.
    active: bool,
    hide_bar: bool,
    rollup: bool,
    marked_milestone: bool,
    earned_value_method: aop_core::earned_value::EarnedValueMethod,
    /// The Custom Fields tab: one box per field, and what it held.
    custom: Vec<CustomRow>,
    /// The same pickers the grid opens, so there is one way to set a
    /// dependency or an assignment rather than two that behave differently.
    predecessors: Entity<LinkPicker>,
    successors: Entity<LinkPicker>,
    resources: Entity<ResourcePicker>,
}

struct ResourceForm {
    row: usize,
    tab: usize,
    name: Entity<TextInput>,
    initials: Entity<TextInput>,
    email: Entity<TextInput>,
    group: Entity<TextInput>,
    code: Entity<TextInput>,
    kind: ResourceKind,
    max_units: Entity<TextInput>,
    budget: bool,
    availability: Vec<rates::AvailabilityRow>,
    /// Which of the rate tables A to E the Costs tab shows.
    rate_tab: usize,
    rates: [Vec<rates::RateRow>; aop_core::RATE_TABLE_COUNT],
    accrue_at: aop_core::AccrueAt,
    notes: Entity<TextInput>,
    /// General's Material label, Generic, Inactive and Booking type.
    material_label: Entity<TextInput>,
    generic: bool,
    active: bool,
    booking: aop_core::parity::BookingType,
    /// The Custom Fields tab, and the slot picked to add a value to.
    custom: Vec<CustomRow>,
    adding: aop_core::custom::Slot,
}

/// One row of a Custom Fields tab: the slot, its title, the box, and what
/// the box held when the dialog opened, so only a value typed over is
/// written. A field worked out by a formula has no box to type in.
struct CustomRow {
    slot: aop_core::custom::Slot,
    title: String,
    value: Entity<TextInput>,
    was: String,
    formula: bool,
}

struct ProjectForm {
    name: Entity<TextInput>,
    start: Entity<TextInput>,
    finish: Entity<TextInput>,
    schedule_from: ScheduleFrom,
    current: Entity<TextInput>,
    status: Entity<TextInput>,
    priority: Entity<TextInput>,
    subject: Entity<TextInput>,
    author: Entity<TextInput>,
    manager: Entity<TextInput>,
    company: Entity<TextInput>,
    category: Entity<TextInput>,
    keywords: Entity<TextInput>,
    comments: Entity<TextInput>,
    hyperlink_base: Entity<TextInput>,
}

struct UpdateForm {
    // Two modes, one date field, exactly as Project puts it.
    rescheduling: bool,
    whole_only: bool,
    selected_only: bool,
    move_manual: bool,
    when: Entity<TextInput>,
}

struct ExternalForm {
    reference: Entity<TextInput>,
    label: Entity<TextInput>,
    when: Entity<TextInput>,
    /// One date box per recorded dependency, made when it is first drawn.
    dates: Vec<(u32, Entity<TextInput>)>,
}

/// One dialog's parts, assembled by `render` into the modal.
struct Shape {
    title: SharedString,
    width: f32,
    tabs: Option<AnyElement>,
    body: AnyElement,
    foot: Vec<AnyElement>,
}

impl Shape {
    fn new(title: impl Into<SharedString>, width: f32, body: impl IntoElement) -> Self {
        Self { title: title.into(), width, tabs: None, body: body.into_any_element(), foot: Vec::new() }
    }

    fn tabs(mut self, tabs: impl IntoElement) -> Self {
        self.tabs = Some(tabs.into_any_element());
        self
    }

    fn foot(mut self, button: impl IntoElement) -> Self {
        self.foot.push(button.into_any_element());
        self
    }

    /// The gap that pushes the buttons after it to the right.
    fn spacer(mut self) -> Self {
        self.foot.push(div().flex_1().into_any_element());
        self
    }
}

impl DialogHost {
    pub fn new(shared: &Shared, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&shared.state, |this, state, cx| {
            // The workspace stops drawing the host the moment the dialog
            // closes, so render never sees that frame. The form is dropped
            // here instead, or opening the same dialog again would bring back
            // the edits that were cancelled.
            if state.read(cx).dialog.is_none() && this.open.is_some() {
                this.open = None;
                this.subscriptions.clear();
            }
            cx.notify();
        })
        .detach();
        Self { shared: shared.clone(), focus: cx.focus_handle(), open: None, opened: 0, subscriptions: Vec::new(), tab_pending: None }
    }

    fn state(&self) -> Entity<AppState> {
        self.shared.state.clone()
    }

    /// Close the dialog without doing anything, which is what the close
    /// button, a click on the scrim, Escape and every Cancel mean.
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.shared.state.edit(cx, |s| s.dialog = None);
    }

    /// A text field belonging to the current form. Escape in it closes the
    /// dialog, Enter and typing are answered by `submitted` and `changed`.
    fn input(
        &mut self,
        placeholder: &str,
        value: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        self.make_input(placeholder, value.into(), false, cx)
    }

    fn make_input(
        &mut self,
        placeholder: &str,
        value: String,
        multi_line: bool,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let placeholder = placeholder.to_string();
        let input = cx.new(|cx| {
            let mut input = if multi_line {
                TextInput::multi_line(placeholder, cx)
            } else {
                TextInput::new(placeholder, cx)
            };
            input.set_text(value, cx);
            input
        });
        let subscription = cx.subscribe(&input, |this, input, event: &TextInputEvent, cx| {
            let id = input.entity_id();
            match event {
                TextInputEvent::Submit => this.submitted(id, cx),
                // Shift and Enter answers the dialog, as it does anywhere
                // else in it; Enter alone is the field's own.
                TextInputEvent::SubmitBack => this.confirm(cx),
                TextInputEvent::Cancel => this.dismiss(cx),
                TextInputEvent::Changed => this.changed(id, cx),
                TextInputEvent::Tab { back } => {
                    this.tab_pending = Some(*back);
                    cx.notify();
                }
                TextInputEvent::SubmitEverywhere | TextInputEvent::Leave(_) => {}
            }
        });
        self.subscriptions.push(subscription);
        input
    }

    /// Build the form for a dialog that has just opened.
    fn build(&mut self, dialog: &Dialog, window: &mut Window, cx: &mut Context<Self>) -> Form {
        let shared = self.shared.clone();
        match dialog {
            Dialog::TaskInformation(row) => self.task_form(*row, window, cx),
            Dialog::ResourceInformation { row, tab } => self.resource_form(*row, *tab, cx),
            Dialog::ProjectInformation => {
                let p = shared.state.read(cx).project.clone();
                let day = |d: chrono::NaiveDateTime| d.format("%Y-%m-%d").to_string();
                Form::Project(Box::new(ProjectForm {
                    name: self.input("", p.name.clone(), cx),
                    start: self.input("YYYY-MM-DD", day(p.start_date), cx),
                    finish: self.input("YYYY-MM-DD", day(p.finish_date), cx),
                    schedule_from: p.schedule_from,
                    current: self.input("YYYY-MM-DD", day(p.current_date), cx),
                    status: self.input("YYYY-MM-DD (optional)", p.status_date.map(day).unwrap_or_default(), cx),
                    priority: self.input("0 to 1000", p.priority.to_string(), cx),
                    subject: self.input("", p.subject.clone(), cx),
                    author: self.input("", p.author.clone(), cx),
                    manager: self.input("", p.manager.clone(), cx),
                    company: self.input("", p.company.clone(), cx),
                    category: self.input("", p.category.clone(), cx),
                    keywords: self.input("", p.keywords.clone(), cx),
                    comments: self.make_input("", p.comments.clone(), true, cx),
                    hyperlink_base: self.input("", p.hyperlink_base.clone(), cx),
                }))
            }
            Dialog::AssignResources => Form::Assign { new_name: self.input("Name", "", cx) },
            Dialog::ChangeWorkingTime => self.calendar_form(window, cx),
            Dialog::UpdateProject => {
                let today = {
                    let s = shared.state.read(cx);
                    s.project.status_date.unwrap_or(s.project.start_date)
                };
                Form::Update(UpdateForm {
                    rescheduling: false,
                    whole_only: false,
                    selected_only: false,
                    move_manual: false,
                    when: self.input("YYYY-MM-DD", today.format("%Y-%m-%d").to_string(), cx),
                })
            }
            Dialog::LevelingOptions => self.level_form(cx),
            Dialog::ClearLeveling => Form::ClearLevel { selected: false },
            Dialog::SetBaseline | Dialog::ClearBaseline => {
                Form::Baseline(baseline::BaselineForm::new(shared.state.read(cx).selection.len() > 1))
            }
            Dialog::AssignmentInformation { row, resource } => self.assignment_form(*row, *resource, cx),
            Dialog::OutlineCodes => self.code_form(cx),
            Dialog::WbsCode => self.wbs_form(cx),
            Dialog::TextStyles => Form::Styles { target: StyleTarget::All },
            Dialog::FormatDrawing(id) => {
                let found = shared.state.read(cx).project.drawings.iter().find(|d| d.id == *id).cloned();
                match found {
                    Some(drawing) => Form::Drawing {
                        text: self.input("", drawing.text.clone(), cx),
                        width: self.input("", drawing.style.line_width.to_string(), cx),
                    },
                    None => Form::Gone { title: "Format Drawing", body: "That drawing is no longer there." },
                }
            }
            Dialog::InsertSubproject => {
                let browser = cx.new(|cx| FileBrowser::new(&shared, Browse::Pick, None, window, cx));
                let picked = cx.subscribe(&browser, |this, _, event: &BrowserEvent, cx| {
                    let BrowserEvent::Picked(path) = event;
                    let path = path.clone();
                    let (link, read_only) = this.subproject_choices();
                    this.shared.state.edit(cx, |s| s.insert_subproject(path, link, read_only));
                });
                self.subscriptions.push(picked);
                // Linked by default, as Project's Insert Project dialog is.
                Form::Subproject { browser, link: true, read_only: false }
            }
            Dialog::InsertColumn(_) => Form::Column { search: self.input("Search fields", "", cx) },
            Dialog::CustomFields => self.custom_form(cx),
            Dialog::ExternalDependencies => {
                let start = shared.state.read(cx).project.start_date.format("%Y-%m-%d").to_string();
                Form::External(ExternalForm {
                    reference: self.input("Reference, e.g. PO-4471", "", cx),
                    label: self.input("What it is", "", cx),
                    when: self.input("YYYY-MM-DD", start, cx),
                    dates: Vec::new(),
                })
            }
            Dialog::BarStyles => Form::Bars { hex: Vec::new() },
            Dialog::TemplatePreview(id) => {
                // Built and scheduled once, when the dialog opens, so the
                // preview shows real dates without redoing it every frame.
                let start = crate::state::next_monday(chrono::Local::now().naive_local().date())
                    .and_hms_opt(8, 0, 0)
                    .expect("valid time");
                match aop_core::templates::by_id(id) {
                    Some(spec) => {
                        let mut project = aop_core::templates::build(spec, start);
                        let report = aop_core::schedule(&mut project).ok();
                        Form::Template { project: Box::new(project), report }
                    }
                    None => Form::Gone { title: "Preview", body: "That template is not available." },
                }
            }
            Dialog::RestoreVersion(index) => {
                if shared.state.read(cx).versions.get(*index).is_some() {
                    Form::Plain
                } else {
                    Form::Gone { title: "Go back to a version", body: "That version is no longer kept." }
                }
            }
            _ => Form::Plain,
        }
    }

    fn task_form(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> Form {
        let shared = self.shared.clone();
        let Some(task) = shared.state.read(cx).project.tasks.get(row).cloned() else {
            return Form::Gone { title: "Task Information", body: "That task no longer exists." };
        };
        let date = |d: Option<chrono::NaiveDateTime>| d.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default();
        let wbs_was = aop_core::outline_code::wbs_code(&shared.state.read(cx).project, row);
        let tab = shared.state.update(cx, |s, _| s.task_info_tab.take()).unwrap_or(0);
        let when = |d: chrono::NaiveDateTime| d.format("%Y-%m-%d %H:%M").to_string();
        let (start_was, finish_was) = (when(task.scheduled.start), when(task.scheduled.finish));
        Form::Task(Box::new(TaskForm {
            row,
            tab,
            estimated: task.estimated,
            start: self.input("YYYY-MM-DD HH:MM", start_was.clone(), cx),
            finish: self.input("YYYY-MM-DD HH:MM", finish_was.clone(), cx),
            start_was,
            finish_was,
            name: self.input("", task.name.clone(), cx),
            duration: self.input("", aop_core::format_duration_with(task.duration_minutes, false, shared.state.read(cx).project.duration_units()), cx),
            percent: self.input("", task.percent_complete.to_string(), cx),
            notes: self.make_input("", task.notes.clone(), true, cx),
            constraint: task.constraint,
            constraint_date: self.input("YYYY-MM-DD", date(task.constraint_date), cx),
            deadline: self.input("YYYY-MM-DD", date(task.deadline), cx),
            mode: task.mode,
            calendar: task.calendar.clone(),
            ignore_resource_calendars: task.ignore_resource_calendars,
            priority: self.input("", task.priority.to_string(), cx),
            stop: self.input("NA", date(task.stop), cx),
            resume: self.input("NA", date(task.resume), cx),
            task_type: task.task_type,
            effort_driven: task.effort_driven,
            wbs: self.input("", wbs_was.clone(), cx),
            wbs_was,
            fixed_cost: self.input("", format!("{:.2}", task.fixed_cost), cx),
            fixed_cost_accrual: task.fixed_cost_accrual,
            active: task.active,
            hide_bar: task.hide_bar,
            rollup: task.rollup,
            marked_milestone: task.marked_milestone,
            earned_value_method: task.earned_value_method,
            custom: {
                let fields = shared.state.read(cx).project.custom_fields.clone();
                self.custom_rows(&task.custom, &fields, cx)
            },
            predecessors: cx.new(|cx| LinkPicker::new(&shared, row, LinkEnd::Predecessors, window, cx)),
            successors: cx.new(|cx| LinkPicker::new(&shared, row, LinkEnd::Successors, window, cx)),
            resources: cx.new(|cx| ResourcePicker::new(&shared, row, window, cx)),
        }))
    }

    fn resource_form(&mut self, row: usize, tab: usize, cx: &mut Context<Self>) -> Form {
        let Some(resource) = self.shared.state.read(cx).project.resources.get(row).cloned() else {
            return Form::Gone { title: "Resource Information", body: "That resource no longer exists." };
        };
        let rates = self.rate_rows(&resource, cx);
        let availability = self.availability_rows(&resource, cx);
        Form::Resource(Box::new(ResourceForm {
            row,
            tab: tab.min(3),
            name: self.input("", resource.name.clone(), cx),
            initials: self.input("", resource.initials.clone(), cx),
            email: self.input("", resource.email.clone(), cx),
            group: self.input("", resource.group.clone(), cx),
            code: self.input("", resource.code.clone(), cx),
            kind: resource.kind,
            max_units: self.input("", format!("{:.0}%", resource.max_units * 100.0), cx),
            budget: resource.budget,
            availability,
            rate_tab: 0,
            rates,
            accrue_at: resource.accrue_at,
            notes: self.make_input("", resource.notes.clone(), true, cx),
            material_label: self.input("tonnes, sheets, litres", resource.material_label.clone(), cx),
            generic: resource.generic,
            active: resource.active,
            booking: resource.booking,
            // The plan's field definitions name a task's slots; a resource's
            // slots keep their own names, Text1 and so on, as Project shows
            // them until its resource fields are renamed.
            custom: {
                let fields = self.shared.state.read(cx).project.resource_custom_fields.clone();
                self.custom_rows(&resource.custom, &fields, cx)
            },
            adding: aop_core::custom::Slot::new(aop_core::custom::CustomKind::Text, 1),
        }))
    }

    /// The rows of a Custom Fields tab: every field the plan has put to use,
    /// and every slot this task or resource holds a value in, in slot order.
    fn custom_rows(
        &mut self,
        values: &aop_core::custom::CustomValues,
        fields: &aop_core::custom::CustomFields,
        cx: &mut Context<Self>,
    ) -> Vec<CustomRow> {
        let mut slots: Vec<aop_core::custom::Slot> =
            fields.values().filter(|field| field.is_in_use()).map(|field| field.slot).collect();
        slots.extend(values.keys().copied());
        slots.sort();
        slots.dedup();
        slots
            .into_iter()
            .map(|slot| {
                let field = fields.get(&slot);
                let was = values.get(&slot).cloned().unwrap_or_default();
                CustomRow {
                    slot,
                    title: field.map_or_else(|| slot.default_title(), |field| field.title()),
                    value: self.input("", was.clone(), cx),
                    was,
                    formula: field.is_some_and(|field| !field.formula.trim().is_empty()),
                }
            })
            .collect()
    }

    /// The text fields of what is on screen, in the order they are laid out.
    fn tab_order(&self) -> Vec<Entity<TextInput>> {
        let Some((_, form)) = &self.open else { return Vec::new() };
        match form {
            Form::Task(f) => match f.tab {
                0 => vec![
                    f.name.clone(),
                    f.duration.clone(),
                    f.percent.clone(),
                    f.start.clone(),
                    f.finish.clone(),
                    f.priority.clone(),
                    f.stop.clone(),
                    f.resume.clone(),
                ],
                4 => vec![f.constraint_date.clone(), f.deadline.clone(), f.wbs.clone(), f.fixed_cost.clone()],
                5 => vec![f.notes.clone()],
                6 => f.custom.iter().filter(|row| !row.formula).map(|row| row.value.clone()).collect(),
                _ => Vec::new(),
            },
            Form::Resource(f) => match f.tab {
                0 => {
                    let mut order = vec![
                        f.name.clone(),
                        f.initials.clone(),
                        f.email.clone(),
                        f.group.clone(),
                        f.code.clone(),
                        f.max_units.clone(),
                    ];
                    // The label box is only drawn for a material.
                    if f.kind == ResourceKind::Material {
                        order.push(f.material_label.clone());
                    }
                    for row in &f.availability {
                        order.extend([row.from.clone(), row.to.clone(), row.units.clone()]);
                    }
                    order
                }
                1 => f.rates[f.rate_tab]
                    .iter()
                    .flat_map(|row| [row.from.clone(), row.standard.clone(), row.overtime.clone(), row.per_use.clone()])
                    .collect(),
                2 => vec![f.notes.clone()],
                _ => f.custom.iter().map(|row| row.value.clone()).collect(),
            },
            Form::Project(f) => vec![
                f.name.clone(),
                f.start.clone(),
                f.finish.clone(),
                f.current.clone(),
                f.status.clone(),
                f.priority.clone(),
                f.subject.clone(),
                f.author.clone(),
                f.manager.clone(),
                f.company.clone(),
                f.category.clone(),
                f.keywords.clone(),
                f.comments.clone(),
                f.hyperlink_base.clone(),
            ],
            Form::Assign { new_name } => vec![new_name.clone()],
            Form::Calendar(f) => {
                let mut order = vec![f.holiday_name.clone(), f.holiday_from.clone(), f.holiday_to.clone()];
                if f.importing && f.found.is_some() {
                    order.push(f.first_input.clone());
                    order.push(f.last_input.clone());
                }
                order
            }
            Form::Update(f) => vec![f.when.clone()],
            Form::Drawing { text, width } => vec![text.clone(), width.clone()],
            Form::Column { search } => vec![search.clone()],
            Form::Custom(f) => {
                let mut order = vec![f.name.clone(), f.values.clone(), f.formula.clone()];
                order.extend(f.against.iter().cloned());
                order
            }
            Form::Level(f) => vec![f.from.clone(), f.to.clone()],
            Form::Assignment(f) => match f.tab {
                0 => vec![f.work.clone(), f.units.clone(), f.delay.clone(), f.overtime.clone()],
                1 => vec![f.actual_work.clone(), f.percent_work.clone(), f.actual_cost.clone()],
                _ => vec![f.notes.clone()],
            },
            Form::Codes(f) => vec![f.alias.clone(), f.values.clone()],
            Form::Wbs(f) => vec![f.prefix.clone()],
            Form::External(f) => {
                let mut order = vec![f.reference.clone(), f.label.clone(), f.when.clone()];
                order.extend(f.dates.iter().map(|(_, input)| input.clone()));
                order
            }
            Form::Bars { hex } => hex.iter().map(|(_, input)| input.clone()).collect(),
            _ => Vec::new(),
        }
    }

    /// Tab and Shift+Tab: the next or previous field, wrapping, and never
    /// out of the dialog.
    fn tab(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.tab_order();
        if order.is_empty() {
            return;
        }
        let at = order.iter().position(|input| input.focus_handle(cx).is_focused(window));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(at), false) => (at + 1) % order.len(),
            (Some(at), true) => (at + order.len() - 1) % order.len(),
        };
        let handle = order[next].focus_handle(cx);
        window.focus(&handle, cx);
        order[next].update(cx, |input, cx| input.select_everything(cx));
    }

    /// Enter in a single line field. Most fields mean "OK"; the few that sit
    /// beside their own button (Add, a year, a date) mean that button.
    fn submitted(&mut self, id: EntityId, cx: &mut Context<Self>) {
        enum Then {
            Nothing,
            Confirm,
            Close,
            AddException,
            AddExternal,
        }
        let state = self.state();
        let then = match self.open.as_ref().map(|(_, form)| form) {
            Some(Form::Assign { new_name }) if new_name.entity_id() == id => {
                let name = new_name.read(cx).text().trim().to_string();
                if !name.is_empty() {
                    state.edit(cx, |s| s.add_resource(&name));
                    new_name.update(cx, |input, cx| input.set_text("", cx));
                }
                Then::Nothing
            }
            // The year boxes settle as they are typed, so Enter has nothing
            // left to do there.
            Some(Form::Calendar(f)) => {
                if [f.holiday_name.entity_id(), f.holiday_from.entity_id(), f.holiday_to.entity_id()].contains(&id) {
                    Then::AddException
                } else {
                    Then::Nothing
                }
            }
            Some(Form::External(f)) => {
                if [f.reference.entity_id(), f.label.entity_id(), f.when.entity_id()].contains(&id) {
                    Then::AddExternal
                } else {
                    Then::Nothing
                }
            }
            // These write as they are typed, so Enter is only "done".
            Some(Form::Drawing { .. }) | Some(Form::Custom(_)) | Some(Form::Bars { .. }) => Then::Close,
            _ => Then::Confirm,
        };
        match then {
            Then::Nothing => {}
            Then::Confirm => self.confirm(cx),
            Then::Close => self.dismiss(cx),
            Then::AddException => self.add_exception(cx),
            Then::AddExternal => self.add_external(cx),
        }
    }

    /// Typing in a field. Most forms keep the text until OK; the ones that
    /// change the plan as they go (the drawing, a custom field, a date that
    /// is already recorded, a colour) write it here.
    fn changed(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if matches!(self.open, Some((_, Form::Custom(_)))) {
            self.custom_changed(id, cx);
            return;
        }
        let state = self.state();
        let Some((dialog, form)) = self.open.as_mut() else { return };
        match form {
            Form::Drawing { text, width } => {
                let Dialog::FormatDrawing(drawing) = dialog.clone() else { return };
                if text.entity_id() == id {
                    let value = text.read(cx).text().to_string();
                    state.edit(cx, |s| s.amend_drawing(drawing, move |d| d.text = value));
                } else if width.entity_id() == id
                    && let Ok(value) = width.read(cx).text().trim().parse::<f64>()
                {
                    let value = value.clamp(0.0, 12.0);
                    state.edit(cx, |s| s.amend_drawing(drawing, move |d| d.style.line_width = value));
                }
            }
            Form::Calendar(f) => {
                if f.first_input.entity_id() == id {
                    if let Ok(year) = f.first_input.read(cx).text().trim().parse::<i32>() {
                        f.first_year = year;
                    }
                } else if f.last_input.entity_id() == id
                    && let Ok(year) = f.last_input.read(cx).text().trim().parse::<i32>()
                {
                    f.last_year = year;
                }
                cx.notify();
            }
            Form::External(f) => {
                // A recorded date is written once it reads as a whole date,
                // so a half typed one is not taken for a different day.
                if let Some((entry, input)) = f.dates.iter().find(|(_, input)| input.entity_id() == id) {
                    let typed = input.read(cx).text().trim().to_string();
                    if typed.len() == 10
                        && let Some(date) = parse_date(&typed)
                    {
                        let entry = *entry;
                        state.edit(cx, |s| s.update_external(entry, |e| e.available = date));
                    }
                } else {
                    // The Add button follows what is typed.
                    cx.notify();
                }
            }
            Form::Bars { hex } => {
                if let Some((label, input)) = hex.iter().find(|(_, input)| input.entity_id() == id) {
                    let typed = input.read(cx).text().trim().to_string();
                    // Only a whole #rrggbb is written: that is the form the
                    // plan stores, and a half typed one is not a colour.
                    if typed.len() == 7 && typed.starts_with('#') && crate::theme::parse_colour(&typed).is_some() {
                        let label = label.clone();
                        state.edit(cx, |s| s.set_bar_colour(&label, &typed));
                    }
                }
            }
            // The preview and the lookup table's problems follow what is typed.
            Form::Column { .. } | Form::Codes(_) | Form::Wbs(_) => cx.notify(),
            _ => {}
        }
    }

    /// What Enter means with nothing more particular to do: the dialog's
    /// primary button. Dialogs whose primary button destroys something
    /// (replacing a file, going back to a version, installing) leave Enter
    /// alone, so a stray key is never the thing that answered.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        let state = self.state();
        let Some((dialog, _)) = &self.open else { return };
        match dialog.clone() {
            Dialog::TaskInformation(_) => self.apply_task(cx),
            Dialog::ResourceInformation { .. } => self.apply_resource(cx),
            Dialog::ProjectInformation => self.apply_project(cx),
            Dialog::UpdateProject => self.apply_update(cx),
            Dialog::LevelingOptions => self.apply_leveling(false, cx),
            Dialog::ClearLeveling => self.apply_clear_leveling(cx),
            Dialog::SetBaseline => self.apply_baseline(false, cx),
            Dialog::ClearBaseline => self.apply_baseline(true, cx),
            Dialog::AssignmentInformation { .. } => self.apply_assignment(cx),
            Dialog::OutlineCodes => self.apply_outline_codes(cx),
            Dialog::WbsCode => self.apply_wbs_mask(cx),
            Dialog::UnsavedChanges(action) => state.edit(cx, |s| s.save_then(action)),
            Dialog::Recover(found) => state.edit(cx, |s| s.recover(found)),
            Dialog::TemplatePreview(id) => {
                if matches!(self.open, Some((_, Form::Template { .. }))) {
                    state.edit(cx, |s| {
                        s.dialog = None;
                        s.guard(PendingAction::NewFromTemplate(id));
                    });
                } else {
                    self.dismiss(cx);
                }
            }
            Dialog::FixIssue => {
                let remedy = state.read(cx).remedy();
                match remedy {
                    Some(remedy) => state.edit(cx, |s| s.apply_remedy(&remedy)),
                    None => self.dismiss(cx),
                }
            }
            Dialog::InsertColumn(at) => {
                if let Some(field) = self.first_column_match(cx) {
                    state.edit(cx, |s| {
                        s.insert_column(at, crate::state::ColumnKey::Core(field));
                        s.dialog = None;
                    });
                }
            }
            Dialog::OpenLink(share) => {
                if state.read(cx).working.is_none() {
                    crate::collaborate::open_link(&state, cx, share);
                }
            }
            Dialog::FreshCopy { .. } => {
                if state.read(cx).working.is_none() {
                    crate::collaborate::fresh_copy(&state, cx);
                }
            }
            Dialog::SyncBehind { head, differences, changes, replayed, asked, .. } => {
                crate::collaborate::accept_incoming(&state, cx, head, differences, changes, replayed, asked);
            }
            Dialog::ConfirmOverwrite { .. } | Dialog::RestoreVersion(_) | Dialog::UpdateAvailable | Dialog::UpdateLinks => {}
            Dialog::ChangeWorkingTime => {
                let importing = matches!(&self.open, Some((_, Form::Calendar(f))) if f.importing);
                if !importing {
                    self.dismiss(cx);
                }
            }
            _ => self.dismiss(cx),
        }
    }

    // ---------------------------------------------------------- appliers

    fn apply_task(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::Task(f))) = &self.open else { return };
        let row = f.row;
        let new_name = f.name.read(cx).text().to_string();
        let new_duration = f.duration.read(cx).text().to_string();
        let new_percent = f.percent.read(cx).text().to_string();
        let new_notes = f.notes.read(cx).text().to_string();
        let new_constraint = f.constraint;
        let new_constraint_date = f.constraint_date.read(cx).text().to_string();
        let new_deadline = f.deadline.read(cx).text().to_string();
        let (new_mode, new_calendar, new_ignore) = (f.mode, f.calendar.clone(), f.ignore_resource_calendars);
        let new_priority = f.priority.read(cx).text().trim().parse::<u16>().ok();
        let (new_stop, new_resume) = (parse_date(f.stop.read(cx).text()), parse_date(f.resume.read(cx).text()));
        let (new_type, new_effort) = (f.task_type, f.effort_driven);
        let new_wbs = f.wbs.read(cx).text().trim().to_string();
        let wbs_typed = new_wbs != f.wbs_was;
        let new_fixed_cost = money(f.fixed_cost.read(cx).text()).ok();
        let new_accrual = f.fixed_cost_accrual;
        let (new_active, new_hide_bar, new_rollup) = (f.active, f.hide_bar, f.rollup);
        let (new_milestone, new_ev_method) = (f.marked_milestone, f.earned_value_method);
        let new_custom = typed_custom(&f.custom, cx);
        let new_estimated = f.estimated;
        let typed_start = Some(f.start.read(cx).text().trim().to_string()).filter(|t| *t != f.start_was);
        let typed_finish = Some(f.finish.read(cx).text().trim().to_string()).filter(|t| *t != f.finish_was);
        self.shared.state.edit(cx, |writer| {
            writer.checkpoint_unscripted();
            // Held to the plan's mask, so a code it refuses is said and left
            // alone while everything else on the dialog still goes in.
            if wbs_typed
                && let Err(problem) = aop_core::outline_code::set_wbs_code(&mut writer.project, row, &new_wbs, true)
            {
                writer.note(format!("WBS code not changed: {problem}."));
            }
            let units = writer.project.duration_units();
            if let Some(target) = writer.project.tasks.get_mut(row) {
                target.name = new_name;
                if let Some((minutes, estimated)) =
                    aop_core::parse_duration_with(&new_duration, writer.project.options.duration_entry_unit, units)
                {
                    target.duration_minutes = minutes;
                    target.estimated = estimated || new_estimated;
                } else {
                    target.estimated = new_estimated;
                }
                if let Ok(value) = new_percent.trim_end_matches('%').trim().parse::<f64>() {
                    target.percent_complete = value.clamp(0.0, 100.0) as u8;
                }
                target.notes = new_notes;
                target.mode = new_mode;
                target.constraint = new_constraint;
                target.constraint_date =
                    if new_constraint.needs_date() { parse_date(&new_constraint_date) } else { None };
                target.deadline = parse_date(&new_deadline);
                target.calendar = new_calendar;
                target.ignore_resource_calendars = new_ignore;
                if let Some(priority) = new_priority {
                    target.priority = priority.min(aop_core::MAX_PRIORITY);
                }
                target.stop = new_stop;
                target.resume = new_resume;
                target.task_type = new_type;
                target.effort_driven = new_effort;
                if let Some(cost) = new_fixed_cost {
                    target.fixed_cost = cost;
                }
                target.fixed_cost_accrual = new_accrual;
                target.active = new_active;
                target.hide_bar = new_hide_bar;
                target.rollup = new_rollup;
                target.marked_milestone = new_milestone;
                target.earned_value_method = new_ev_method;
            }
            // A Start or Finish typed here pins the task as typing it in the
            // grid does: Start No Earlier Than or Finish No Earlier Than.
            if let Some(text) = typed_start {
                match aop_core::command::typed_start(&writer.project, &text) {
                    Some(date) => {
                        let target = &mut writer.project.tasks[row];
                        target.constraint = ConstraintType::StartNoEarlierThan;
                        target.constraint_date = Some(date);
                        if target.mode == TaskMode::Manual {
                            target.manual_start = Some(date);
                        }
                    }
                    None => writer.note("Start not changed: that date could not be read."),
                }
            }
            if let Some(text) = typed_finish {
                match aop_core::command::typed_finish(&writer.project, row, &text) {
                    Some(date) => {
                        let target = &mut writer.project.tasks[row];
                        target.constraint = ConstraintType::FinishNoEarlierThan;
                        target.constraint_date = Some(date);
                    }
                    None => writer.note("Finish not changed: that date could not be read."),
                }
            }
            // A value outside a field's lookup list is said and left out,
            // as a cell in the grid refuses it, and the rest still goes in.
            for (slot, value) in new_custom {
                let refused = writer.project.custom_fields.get(&slot).filter(|field| !field.accepts(&value)).map(|field| field.title());
                if let Some(title) = refused {
                    writer.note(format!("{title} not changed: \u{201c}{value}\u{201d} is not in its list."));
                } else if let Some(target) = writer.project.tasks.get_mut(row) {
                    put_custom_value(&mut target.custom, slot, value);
                }
            }
            writer.reschedule();
            writer.dialog = None;
        });
    }

    /// Assignment Information from the Resources tab. The task's own edits
    /// are kept first, as Project keeps them when one dialog opens another.
    fn open_assignment(&mut self, row: usize, resource: aop_core::ResourceId, cx: &mut Context<Self>) {
        self.apply_task(cx);
        self.shared.state.edit(cx, |s| s.dialog = Some(Dialog::AssignmentInformation { row, resource }));
    }

    /// Resource Information's Custom Fields tab: a box for the slot picked,
    /// empty, so typing into it gives the resource a value there.
    fn add_custom_row(&mut self, cx: &mut Context<Self>) {
        let slot = match &self.open {
            Some((_, Form::Resource(f))) if !f.custom.iter().any(|row| row.slot == f.adding) => f.adding,
            _ => return,
        };
        let value = self.input("", "", cx);
        if let Some((_, Form::Resource(f))) = &mut self.open {
            f.custom.push(CustomRow { slot, title: slot.default_title(), value, was: String::new(), formula: false });
            f.custom.sort_by_key(|row| row.slot);
        }
        cx.notify();
    }

    fn apply_resource(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::Resource(f))) = &self.open else { return };
        let row = f.row;
        let read = |input: &Entity<TextInput>| input.read(cx).text().to_string();
        let (new_name, new_initials, new_email) = (read(&f.name), read(&f.initials), read(&f.email));
        let (new_group, new_code, new_kind) = (read(&f.group), read(&f.code), f.kind);
        let (new_units, new_notes) = (read(&f.max_units), read(&f.notes));
        let (new_budget, new_accrue) = (f.budget, f.accrue_at);
        let new_rates = std::array::from_fn(|table| {
            let rows: Vec<[String; 4]> = f.rates[table]
                .iter()
                .map(|row| rates::texts([&row.from, &row.standard, &row.overtime, &row.per_use], cx))
                .collect();
            rates::read_rates(&rows)
        });
        let availability: Vec<[String; 3]> =
            f.availability.iter().map(|row| rates::texts([&row.from, &row.to, &row.units], cx)).collect();
        let new_availability = rates::read_availability(&availability);
        let new_label = read(&f.material_label).trim().to_string();
        let (new_generic, new_active, new_booking) = (f.generic, f.active, f.booking);
        let new_custom = typed_custom(&f.custom, cx);
        self.shared.state.edit(cx, |writer| {
            writer.checkpoint_unscripted();
            if let Some(target) = writer.project.resources.get_mut(row) {
                target.name = new_name;
                target.initials = new_initials;
                target.email = new_email;
                target.group = new_group;
                target.code = new_code;
                target.kind = new_kind;
                if let Ok(units) = new_units.trim_end_matches('%').trim().parse::<f64>() {
                    // Typed as a percentage because that is how the sheet shows it.
                    target.max_units = (units / 100.0).max(0.0);
                }
                rates::store_rates(target, new_rates);
                target.accrue_at = new_accrue;
                target.budget = new_budget;
                target.availability = new_availability;
                target.notes = new_notes;
                // Only a material is counted in anything, so the label is
                // kept for a material alone, as Project greys it out for the
                // other two.
                target.material_label = if new_kind == ResourceKind::Material { new_label } else { String::new() };
                target.generic = new_generic;
                target.active = new_active;
                target.booking = new_booking;
                for (slot, value) in new_custom {
                    put_custom_value(&mut target.custom, slot, value);
                }
            }
            // A value outside a resource field's lookup list is taken back
            // out and said, as the task side does.
            let refused: Vec<(aop_core::custom::Slot, String)> = writer
                .project
                .resources
                .get(row)
                .map(|r| {
                    r.custom
                        .iter()
                        .filter_map(|(slot, value)| {
                            let field = writer.project.resource_custom_fields.get(slot)?;
                            (!field.accepts(value)).then(|| (*slot, field.title()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            for (slot, title) in refused {
                if let Some(target) = writer.project.resources.get_mut(row) {
                    target.custom.remove(&slot);
                }
                writer.note(format!("{title} not changed: that value is not in its list."));
            }
            writer.reschedule();
            writer.dialog = None;
        });
    }

    fn apply_project(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::Project(f))) = &self.open else { return };
        let text = |input: &Entity<TextInput>| input.read(cx).text().trim().to_string();
        let new_name = text(&f.name);
        let new_start = parse_date(&text(&f.start));
        let new_finish = parse_date(&text(&f.finish));
        let new_from = f.schedule_from;
        let new_current = parse_date(&text(&f.current));
        let new_status = parse_date(&text(&f.status));
        let priority_text = text(&f.priority);
        let new_priority = priority_text.parse::<u16>().ok().filter(|p| *p <= aop_core::parity::MAX_PRIORITY);
        let properties = [
            text(&f.subject),
            text(&f.author),
            text(&f.manager),
            text(&f.company),
            text(&f.category),
            text(&f.keywords),
            f.comments.read(cx).text().to_string(),
            text(&f.hyperlink_base),
        ];
        if new_priority.is_none() {
            self.state().edit(cx, |s| s.note("Priority must be a whole number from 0 to 1000."));
            return;
        }
        let from_finish = new_from == ScheduleFrom::ProjectFinishDate;
        if (from_finish && new_finish.is_none()) || (!from_finish && new_start.is_none()) {
            self.state().edit(cx, |s| s.note("That date could not be read. Use YYYY-MM-DD."));
            return;
        }
        self.shared.state.edit(cx, |writer| {
            writer.checkpoint_unscripted();
            let p = &mut writer.project;
            p.name = new_name;
            let [subject, author, manager, company, category, keywords, comments, hyperlink_base] = properties;
            p.subject = subject;
            p.author = author;
            p.manager = manager;
            p.company = company;
            p.category = category;
            p.keywords = keywords;
            p.comments = comments;
            p.hyperlink_base = hyperlink_base;
            if let Some(priority) = new_priority {
                p.priority = priority;
            }
            if let Some(date) = new_current {
                p.current_date = date;
            }
            p.status_date = new_status;
            if let (true, Some(finish)) = (from_finish, new_finish) {
                let at_end = finish.date().and_time(writer.project.options.default_end_time);
                let _ = aop_core::schedule::set_project_finish(&mut writer.project, at_end);
            } else {
                writer.project.schedule_from = new_from;
                if let Some(date) = new_start {
                    writer.project.start_date = date;
                }
            }
            writer.dirty = true;
            writer.reschedule();
            writer.dialog = None;
        });
    }

    fn apply_update(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::Update(f))) = &self.open else { return };
        let state = self.state();
        let Some(date) = parse_date(f.when.read(cx).text()) else {
            state.edit(cx, |s| s.note("That date could not be read. Use YYYY-MM-DD."));
            return;
        };
        let mut options = if f.rescheduling {
            let options = UpdateOptions::reschedule_after(date);
            if f.move_manual { options.moving_manually_scheduled() } else { options }
        } else {
            let options = UpdateOptions::complete_through(date);
            if f.whole_only { options.whole_tasks_only() } else { options }
        };
        if f.selected_only {
            let rows = state.read(cx).selection.clone();
            options = options.for_rows(rows);
        }
        state.edit(cx, |s| s.update_project(options));
    }

    fn add_external(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::External(f))) = &self.open else { return };
        let reference = f.reference.read(cx).text().to_string();
        let label = f.label.read(cx).text().to_string();
        if reference.trim().is_empty() {
            return;
        }
        let Some(date) = parse_date(f.when.read(cx).text()) else { return };
        let (reference_input, label_input) = (f.reference.clone(), f.label.clone());
        self.shared.state.edit(cx, |s| {
            s.add_external(&reference, &label, date);
        });
        reference_input.update(cx, |input, cx| input.set_text("", cx));
        label_input.update(cx, |input, cx| input.set_text("", cx));
    }

    /// The first field the search matches that is not already a column.
    fn first_column_match(&self, cx: &App) -> Option<Field> {
        let Some((_, Form::Column { search })) = &self.open else { return None };
        let needle = search.read(cx).text().to_lowercase();
        let shown: Vec<Field> = self.shared.state.read(cx).columns.iter().filter_map(ColumnSpec::field).collect();
        FieldGroup::ORDER
            .iter()
            .flat_map(|group| Field::ALL.iter().copied().filter(move |f| f.group() == *group))
            .filter(|f| field_matches(*f, &needle))
            .find(|f| !shown.contains(f))
    }

    /// A listener that changes the open form and redraws.
    fn on_form<E: 'static, F: Fn(&mut Form, &mut Context<Self>) + 'static>(
        cx: &mut Context<Self>,
        change: F,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static + use<E, F> {
        let this = cx.entity().downgrade();
        move |_: &E, _, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some((_, form)) = &mut this.open {
                    change(form, cx);
                }
                cx.notify();
            });
        }
    }

    /// The same for a control that hands over a chosen value.
    fn on_pick<F: Fn(&mut Form, &str, &mut Context<Self>) + 'static>(
        cx: &mut Context<Self>,
        change: F,
    ) -> impl Fn(&str, &mut Window, &mut App) + 'static + use<F> {
        let this = cx.entity().downgrade();
        move |value, _, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some((_, form)) = &mut this.open {
                    change(form, value, cx);
                }
                cx.notify();
            });
        }
    }

    /// The same for a tick box row, which hands over nothing.
    fn on_toggle<F: Fn(&mut Form) + 'static>(
        cx: &mut Context<Self>,
        change: F,
    ) -> impl Fn(&mut Window, &mut App) + 'static + use<F> {
        let this = cx.entity().downgrade();
        move |_, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some((_, form)) = &mut this.open {
                    change(form);
                }
                cx.notify();
            });
        }
    }
}

impl Render for DialogHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(dialog) = self.shared.state.read(cx).dialog.clone() else {
            // The workspace only mounts the host while a dialog is up; this
            // is the frame it closes on, and the form goes with it.
            self.open = None;
            self.subscriptions.clear();
            return div().into_any_element();
        };
        if let Some(view) = crate::extra_dialogs::take_over(&dialog, &self.shared, cx) {
            self.open = None;
            return view;
        }
        if self.open.as_ref().is_none_or(|(built_for, _)| *built_for != dialog) {
            self.subscriptions.clear();
            self.open = None;
            let form = self.build(&dialog, window, cx);
            self.open = Some((dialog.clone(), form));
            self.opened = self.opened.wrapping_add(1);
            // The first field takes the keyboard, or the dialog itself when
            // it has none, so Enter and Escape answer it straight away.
            let first = self.tab_order().into_iter().next().map(|input| input.focus_handle(cx));
            let handle = first.unwrap_or_else(|| self.focus.clone());
            window.defer(cx, move |window, cx| window.focus(&handle, cx));
        }

        if let Some(back) = self.tab_pending.take() {
            self.tab(back, window, cx);
        }

        let Some((built_for, mut form)) = self.open.take() else {
            return div().into_any_element();
        };
        let shape = self.shape(&built_for, &mut form, window, cx);
        self.open = Some((built_for, form));

        let c = *cx.colours();
        let Shape { title, width, tabs, body, foot } = shape;
        let content = div()
            .id("dialog-content")
            .role(gpui::Role::Dialog)
            .aria_label(title.clone())
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::workspace::Cancel, _, cx| this.dismiss(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let keys = &event.keystroke;
                let plain = !(keys.modifiers.control || keys.modifiers.alt || keys.modifiers.platform);
                match keys.key.as_str() {
                    "enter" if plain => {
                        this.confirm(cx);
                        cx.stop_propagation();
                    }
                    "tab" if plain => {
                        this.tab(keys.modifiers.shift, window, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            // The modal pads its body; the tab strip and the button row run
            // edge to edge as `.dlg-tabs` and `.dlg-foot` did, so the padding
            // is taken back here and given to the body alone.
            .m(px(-16.0))
            // Shrinks to the panel, so only the body scrolls: the tab strip
            // and the button row stay put however far the body is scrolled.
            .min_h_0()
            .flex_shrink_1()
            .flex()
            .flex_col()
            .text_size(px(text::BODY))
            .text_color(c.ink)
            .children(tabs.map(|t| div().flex_none().child(t)))
            .child(div().id(("dialog-body", self.opened)).flex_1().min_h_0().overflow_y_scroll().p(px(16.0)).child(body))
            .when(!foot.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .px(px(14.0))
                        .py(px(11.0))
                        .border_t_1()
                        .border_color(c.line)
                        .bg(c.surface_2)
                        .children(foot),
                )
            });
        let state = self.state();
        crate::floating::modal(
            ("dialog", self.opened),
            title,
            width,
            content,
            move |_, cx| state.edit(cx, |s| s.dialog = None),
            cx,
        )
        .into_any_element()
    }
}

// ------------------------------------------------------------- the dialogs

impl DialogHost {
    fn shape(&mut self, dialog: &Dialog, form: &mut Form, window: &mut Window, cx: &mut Context<Self>) -> Shape {
        if let Form::Gone { title, body } = form {
            return self.message_box(title, body, cx);
        }
        match dialog {
            Dialog::TaskInformation(_) => self.task_information(form, cx),
            Dialog::ResourceInformation { .. } => self.resource_information(form, cx),
            Dialog::ProjectInformation => self.project_information(form, cx),
            Dialog::ProjectStatistics => self.project_statistics(cx),
            Dialog::AssignResources => self.assign_resources(form, cx),
            Dialog::ChangeWorkingTime => self.change_working_time(form, cx),
            Dialog::UpdateProject => self.update_project(form, cx),
            Dialog::LevelingOptions => self.leveling_options(form, cx),
            Dialog::ClearLeveling => self.clear_leveling_dialog(form, cx),
            Dialog::SetBaseline => self.set_baseline_dialog(form, cx),
            Dialog::ClearBaseline => self.clear_baseline_dialog(form, cx),
            Dialog::AssignmentInformation { .. } => self.assignment_information(form, cx),
            Dialog::OutlineCodes => self.outline_codes(form, cx),
            Dialog::WbsCode => self.wbs_code_definition(form, cx),
            Dialog::TextStyles => self.text_styles(form, window, cx),
            Dialog::Layout => self.layout(cx),
            Dialog::FormatDrawing(id) => self.format_drawing(*id, form, cx),
            Dialog::InsertSubproject => self.insert_subproject(form, cx),
            Dialog::LinksBetweenProjects => self.links_between_projects(cx),
            Dialog::History => self.history(cx),
            Dialog::AiConsent => self.ai_consent(cx),
            Dialog::AiSession => self.ai_session(cx),
            Dialog::TemplatePreview(id) => self.template_preview(id, form, cx),
            Dialog::CustomizeQat => self.customize_qat(cx),
            Dialog::BarStyles => self.bar_styles(form, window, cx),
            Dialog::FixIssue => self.fix_issue(cx),
            Dialog::InsertColumn(at) => self.insert_column(*at, form, cx),
            Dialog::CustomFields => self.custom_fields(form, cx),
            Dialog::ExternalDependencies => self.external_dependencies(form, window, cx),
            Dialog::UnsavedChanges(action) => self.unsaved_changes(action, cx),
            Dialog::Recover(found) => self.recover(found, cx),
            Dialog::SyncBehind { head, sentence, differences, changes, replayed, asked, more } => {
                let behind = Behind {
                    head: *head,
                    sentence,
                    differences,
                    changes,
                    replayed: *replayed,
                    asked: *asked,
                    more: *more,
                };
                self.sync_behind(behind, cx)
            }
            Dialog::SyncAhead { head, cursor } => self.sync_ahead(*head, *cursor, cx),
            Dialog::OpenLink(share) => self.open_link(share, cx),
            Dialog::FreshCopy { why } => self.fresh_copy(why, cx),
            Dialog::RestoreVersion(index) => self.restore_version(*index, cx),
            Dialog::HealthCheck => self.health_check(cx),
            Dialog::UpdateAvailable => self.update_available(cx),
            Dialog::ConfirmOverwrite { path, beside } => self.confirm_overwrite(path, beside, cx),
            Dialog::UpdateLinks => self.update_links(cx),
            Dialog::Message { title, body } => self.message_box(title, body, cx),
            // Drawn by `extra_dialogs`, which `render` hands them to first.
            Dialog::PertEntry
            | Dialog::PertWeights
            | Dialog::ScheduleRisk
            | Dialog::FindReplace { .. }
            | Dialog::Filters
            | Dialog::Groups
            | Dialog::UpdateTasks
            | Dialog::MoveProject
            | Dialog::MoveTasks
            | Dialog::StatusDate
            | Dialog::GoTo
            | Dialog::SortBy
            | Dialog::Tables
            | Dialog::TableDefinition
            | Dialog::Views
            | Dialog::ViewDefinition
            | Dialog::Timescale
            | Dialog::Gridlines
            | Dialog::ProgressLines
            | Dialog::Organizer
            | Dialog::ShareResources
            | Dialog::CompareProjects
            | Dialog::NewReport
            | Dialog::PasteSpecial
            | Dialog::Hyperlink
            | Dialog::AutoCorrect
            | Dialog::PageSetup
            | Dialog::MacroSecurity
            | Dialog::Macros
            | Dialog::ImportOutlook
            | Dialog::FilePassword { .. }
            | Dialog::ProtectPassword
            | Dialog::BestPractice
            | Dialog::TimelineFormat => self.message_box("", "", cx),
            Dialog::RecurringTask(_) | Dialog::FieldSettings(_) => { let (title, width, body) = crate::taskdialogs::hosted(dialog, &self.shared, window, cx); Shape::new(title, width, body) }
        }
    }

    /// Cancel, which every dialog with edits offers.
    fn cancel_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("dlg-cancel", "Cancel").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss(cx)))
    }

    /// The one button of a dialog that only shows things.
    fn close_button(&self, label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new("dlg-close", label)
            .primary()
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss(cx)))
    }

    // ---------------------------------------------------- message boxes

    fn message_box(&mut self, title: &str, body: &str, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let body = div()
            .flex()
            .gap(px(12.0))
            .items_start()
            .child(crate::icons::icon("warning", 28.0, cx).text_color(c.contextual).flex_none())
            .child(div().flex_1().min_w_0().line_height(px(18.0)).child(body.to_string()));
        Shape::new(title.to_string(), 470.0, body).foot(self.close_button("OK", cx))
    }

    /// Ask what to do with unsaved work before something throws it away.
    ///
    /// The wording names the plan and what is about to happen, because the
    /// whole point of the question is that the answer is not recoverable:
    /// Don't Save cannot be undone once the plan is gone.
    fn unsaved_changes(&mut self, action: &PendingAction, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let (name, saved_to) = {
            let s = self.shared.state.read(cx);
            (s.project.name.clone(), s.file_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default())
        };
        let what = action.describe();
        let body = div()
            .flex()
            .gap(px(14.0))
            .items_start()
            .child(crate::icons::icon("warning", 28.0, cx).text_color(c.contextual).flex_none())
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .line_height(px(19.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).mb(px(4.0)).child(format!("Save changes to \"{name}\"?")))
                    .child(
                        div()
                            .text_color(c.ink_soft)
                            .text_size(px(12.0))
                            .child("Your changes will be lost if you continue without saving."),
                    )
                    .when(!saved_to.is_empty(), |d| {
                        d.child(div().text_color(c.ink_faint).text_size(px(11.0)).mt(px(6.0)).child(saved_to))
                    }),
            );
        // Each button owns its own copy, since a click handler outlives this
        // render.
        let (state, discard, save) = (self.state(), action.clone(), action.clone());
        let save_state = state.clone();
        Shape::new("Alterion Open Project", 470.0, body)
            .foot(
                Button::new("unsaved-cancel", format!("Cancel {what}"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss(cx))),
            )
            .foot(
                Button::new("unsaved-discard", "Don't Save")
                    .danger()
                    .on_click(move |_, _, cx| state.edit(cx, |s| s.carry_out(discard.clone()))),
            )
            .foot(
                Button::new("unsaved-save", "Save")
                    .primary()
                    .on_click(move |_, _, cx| save_state.edit(cx, |s| s.save_then(save.clone()))),
            )
    }

    /// The question an AI assistant's first connection of a session asks.
    ///
    /// Nothing about the plan has been read when this is on screen: the
    /// endpoint holds the assistant's calls until it is answered. Closing it
    /// any other way than with a button is a no, which the timer in `mcp`
    /// sees and passes on.
    fn ai_consent(&mut self, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let body = div()
            .flex()
            .gap(px(14.0))
            .items_start()
            .child(crate::icons::icon("account", 28.0, cx).text_color(c.accent).flex_none())
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .line_height(px(19.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .mb(px(4.0))
                            .child("An AI assistant wants to read and edit your plans in Alterion Open Project."),
                    )
                    .child(div().text_color(c.ink_soft).text_size(px(12.0)).child(
                        "It connected from this computer. Everything it changes appears as you watch, can be undone, \
                         and is recorded in the change log as \"AI assistant\".",
                    )),
            );
        let (always_state, session_state) = (self.state(), self.state());
        Shape::new("AI assistant", 500.0, body)
            .foot(Button::new("ai-deny", "Deny").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                crate::mcp::answer(crate::mcp::Decision::Deny);
                this.dismiss(cx);
            })))
            .foot(Button::new("ai-always", "Always allow").on_click(move |_, _, cx| {
                crate::mcp::answer(crate::mcp::Decision::AllowAlways);
                always_state.edit(cx, |s| {
                    s.ai_always_allow = true;
                    s.dialog = None;
                });
            }))
            .foot(Button::new("ai-session", "Allow for this session").primary().on_click(move |_, _, cx| {
                crate::mcp::answer(crate::mcp::Decision::AllowSession);
                session_state.edit(cx, |s| s.dialog = None);
            }))
    }

    /// What the "AI connected" chip in the title bar opens.
    fn ai_session(&mut self, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let body = div()
            .line_height(px(19.0))
            .child(div().font_weight(FontWeight::SEMIBOLD).mb(px(4.0)).child("An AI assistant is connected."))
            .child(div().text_color(c.ink_soft).text_size(px(12.0)).child(
                "It can read and edit the open plan. Disconnecting closes its connection; if it connects again, \
                 you are asked again, unless you chose Always allow.",
            ));
        Shape::new("AI assistant", 440.0, body)
            .foot(
                Button::new("ai-keep", "Keep connected")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss(cx))),
            )
            .foot(Button::new("ai-disconnect", "Disconnect").danger().on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    crate::mcp::disconnect();
                    this.dismiss(cx);
                },
            )))
    }

    /// Offer back work left behind by a session that never finished.
    ///
    /// The offer is deliberately not automatic. Loading it without asking
    /// would replace whatever the user opened the application to look at, and
    /// a snapshot is not necessarily the version they want.
    fn recover(&mut self, found: &crate::recovery::Recovered, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let origin = found
            .origin
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "a plan that was never saved".into());
        let body = div()
            .flex()
            .gap(px(14.0))
            .items_start()
            .child(crate::icons::icon("history", 28.0, cx).text_color(c.accent_bright).flex_none())
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .line_height(px(19.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .mb(px(4.0))
                            .child(format!("\"{}\" was not saved before it closed.", found.name)),
                    )
                    .child(div().text_color(c.ink_soft).text_size(px(12.0)).child(
                        "A snapshot of it was kept. Opening it brings the changes back unsaved, so you choose where they go.",
                    ))
                    .child(div().text_color(c.ink_faint).text_size(px(11.0)).mt(px(6.0)).child(format!("From {origin}"))),
            );
        let (state, take, drop) = (self.state(), found.clone(), found.clone());
        let drop_state = state.clone();
        Shape::new("Recover unsaved work", 470.0, body)
            .foot(Button::new("recover-discard", "Discard").danger().on_click(move |_, _, cx| {
                crate::recovery::clear(&drop.snapshot);
                drop_state.edit(cx, |s| s.dialog = None);
            }))
            .foot(
                Button::new("recover-take", "Recover")
                    .primary()
                    .on_click(move |_, _, cx| state.edit(cx, |s| s.recover(take.clone()))),
            )
    }

    /// Saving would write over a file that is already there.
    ///
    /// Three answers rather than two. Replacing is what somebody usually
    /// means when they type a name that already exists, but not always, and
    /// the way out has to be as easy as the way through or people stop
    /// reading the question. The suggested name is worked out before the
    /// question is asked, so the button can say exactly what it will do
    /// rather than promising to pick something.
    fn update_links(&mut self, cx: &mut Context<Self>) -> Shape {
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .line_height(px(18.0))
            .child("This plan has linked inserted projects. Read them again now, so their rows show what the files hold today?")
            .child("Not now keeps what was saved with this plan; Project > Refresh reads them later.");
        let state = self.state();
        Shape::new("Update links", 460.0, body)
            .foot(Button::new("dlg-cancel", "Not now").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss(cx))))
            .spacer()
            .foot(Button::new("update-links", "Update").on_click(move |_, _, cx| state.edit(cx, |s| s.update_links_now())))
    }

    fn confirm_overwrite(&mut self, path: &std::path::Path, beside: &std::path::Path, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let name_of = |p: &std::path::Path| {
            p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string())
        };
        let existing = name_of(path);
        let suggested = name_of(beside);
        let folder = path.parent().map(|dir| dir.display().to_string()).unwrap_or_default();
        // Only offered when a free name was actually found. A folder holding
        // every numbered name up to the bound is stranger than the question
        // itself, and a button that might not work is worse than one fewer.
        let can_keep_both = beside != path;
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .line_height(px(18.0))
            .child(div().text_color(c.ink_soft).text_size(px(11.0)).child(format!("In {folder}.")))
            .child("Replacing it cannot be undone: the file on disk is gone, whatever is in this plan.")
            .when(can_keep_both, |d| {
                d.child(div().text_color(c.ink_soft).text_size(px(11.0)).child(format!("Keeping both saves as {suggested}.")))
            });
        let mut shape = Shape::new(format!("{existing} already exists"), 460.0, body)
            .foot(self.cancel_button(cx))
            .spacer();
        if can_keep_both {
            let (state, beside) = (self.state(), beside.to_path_buf());
            shape = shape.foot(Button::new("overwrite-beside", format!("Save as {suggested}")).on_click(
                move |_, _, cx| {
                    state.edit(cx, |s| {
                        s.dialog = None;
                        s.save_to(beside.clone());
                    })
                },
            ));
        }
        let (state, path) = (self.state(), path.to_path_buf());
        shape.foot(Button::new("overwrite-replace", "Replace").danger().on_click(move |_, _, cx| {
            state.edit(cx, |s| {
                s.dialog = None;
                s.save_to(path.clone());
            })
        }))
    }

    // ------------------------------------------------- task information

    fn task_information(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Task(f) = form else { return self.message_box("Task Information", "", cx) };
        let c = *cx.colours();
        let row = f.row;
        let (currency, is_summary, calendar_choices, live) = {
            let s = self.shared.state.read(cx);
            // An empty name is what "the project's" is stored as, so the
            // picker offers it under the project calendar's own name rather
            // than blank.
            let mut choices = vec![Choice::new("", format!("Project calendar ({})", s.project.calendar.name))];
            for calendar in s.project.calendars.iter() {
                choices.push(Choice::plain(calendar.name.clone()));
            }
            (
                s.project.currency_symbol.clone(),
                s.project.is_summary(row),
                choices,
                s.project.tasks.get(row).map(|t| t.scheduled),
            )
        };

        let tabs = tab_strip(
            "task-tab",
            &["General", "Predecessors", "Successors", "Resources", "Advanced", "Notes", "Custom Fields"],
            f.tab,
            |index| {
                Self::on_form(cx, move |form, _| {
                    if let Form::Task(f) = form {
                        f.tab = index;
                    }
                })
            },
            c,
        );

        let body: AnyElement = match f.tab {
            // ---- General ----
            0 => {
                let duration = if is_summary {
                    shown(f.duration.read(cx).text().to_string(), c).into_any_element()
                } else {
                    f.duration.clone().into_any_element()
                };
                let mut grid = Vec::new();
                if let Some(scheduled) = live {
                    grid = vec![
                        ("Total slack", format_duration(scheduled.total_slack_minutes.abs())),
                        ("Critical", if scheduled.critical { "Yes".into() } else { "No".into() }),
                        ("Work", format_work(scheduled.work_minutes)),
                        ("Cost", format!("{currency}{:.2}", scheduled.cost)),
                    ];
                }
                div()
                    .child(form_row("Name", c).child(grow(f.name.clone())))
                    .child(
                        form_row("Duration", c)
                            .child(div().w(px(150.0)).child(duration))
                            .child(opt_check(
                                "task-estimated",
                                "Estimated",
                                f.estimated,
                                Self::on_toggle(cx, |form| {
                                    if let Form::Task(f) = form {
                                        f.estimated = !f.estimated;
                                    }
                                }),
                                cx,
                            ))
                            .child(inline_label("Percent complete", c))
                            .child(div().w(px(70.0)).child(f.percent.clone())),
                    )
                    .child(if is_summary {
                        form_row("Start", c)
                            .child(shown(f.start_was.clone(), c))
                            .child(inline_label("Finish", c))
                            .child(shown(f.finish_was.clone(), c))
                    } else {
                        form_row("Start", c)
                            .child(div().w(px(150.0)).child(f.start.clone()))
                            .child(inline_label("Finish", c))
                            .child(div().w(px(150.0)).child(f.finish.clone()))
                    })
                    .child(
                        form_row("Priority", c)
                            .child(div().w(px(70.0)).child(f.priority.clone()))
                            .child(unit("0 to 1000; 1000 is never levelled".into(), c)),
                    )
                    .child(
                        form_row("Stop", c)
                            .child(div().w(px(130.0)).child(f.stop.clone()))
                            .child(inline_label("Resume", c))
                            .child(div().w(px(130.0)).child(f.resume.clone())),
                    )
                    .child(
                        form_row("Schedule mode", c).child(
                            Select::new("task-mode", f.mode.label(), vec![
                                Choice::plain(TaskMode::Auto.label()),
                                Choice::plain(TaskMode::Manual.label()),
                            ])
                            .on_change(Self::on_pick(cx, |form, picked, _| {
                                if let Form::Task(f) = form {
                                    f.mode = if picked == TaskMode::Manual.label() { TaskMode::Manual } else { TaskMode::Auto };
                                }
                            })),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .mt(px(4.0))
                            .child(opt_check(
                                "task-inactive",
                                "Inactive",
                                !f.active,
                                Self::on_toggle(cx, |form| {
                                    if let Form::Task(f) = form {
                                        f.active = !f.active;
                                    }
                                }),
                                cx,
                            ))
                            .child(opt_check(
                                "task-hide-bar",
                                "Hide task bar",
                                f.hide_bar,
                                Self::on_toggle(cx, |form| {
                                    if let Form::Task(f) = form {
                                        f.hide_bar = !f.hide_bar;
                                    }
                                }),
                                cx,
                            ))
                            .child(opt_check(
                                "task-rollup",
                                "Rollup",
                                f.rollup,
                                Self::on_toggle(cx, |form| {
                                    if let Form::Task(f) = form {
                                        f.rollup = !f.rollup;
                                    }
                                }),
                                cx,
                            )),
                    )
                    .child(div().mt(px(16.0)).child(info_grid(grid, c)))
                    .into_any_element()
            }
            // ---- Predecessors ----
            1 => f.predecessors.clone().into_any_element(),
            // ---- Successors ----
            // The same picker again, pointed the other way. A successor is
            // the link this task is the predecessor of, so the tab that sets
            // one is the tab that sets a predecessor read backwards.
            2 => f.successors.clone().into_any_element(),
            // ---- Resources ----
            3 => {
                let booked: Vec<(aop_core::ResourceId, String)> = {
                    let s = self.shared.state.read(cx);
                    s.project
                        .tasks
                        .get(row)
                        .map(|task| {
                            task.assignments
                                .iter()
                                .map(|a| {
                                    let name = s.project.resource(a.resource).map(|r| r.name.clone()).unwrap_or_default();
                                    (a.resource, name)
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                };
                div()
                    .child(f.resources.clone())
                    .when(!booked.is_empty(), |d| {
                        d.child(sub("Assignment details", c).mt(px(14.0))).children(booked.into_iter().enumerate().map(
                            |(at, (resource, name))| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .py(px(3.0))
                                    .child(div().flex_1().min_w_0().child(name))
                                    .child(Button::new(("task-assignment-info", at), "Assignment Information...").on_click(
                                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            this.open_assignment(row, resource, cx)
                                        }),
                                    ))
                            },
                        ))
                    })
                    .into_any_element()
            }
            // ---- Advanced ----
            4 => {
                let needs_date = f.constraint.needs_date();
                let date: AnyElement = if needs_date {
                    grow(f.constraint_date.clone()).into_any_element()
                } else {
                    shown(f.constraint_date.read(cx).text().to_string(), c).opacity(0.5).into_any_element()
                };
                div()
                    .child(
                        form_row("Constrain task", c).child(
                            Select::new(
                                "task-constraint",
                                f.constraint.label(),
                                ConstraintType::ALL.iter().map(|k| Choice::plain(k.label())).collect(),
                            )
                            .on_change(Self::on_pick(cx, |form, picked, _| {
                                if let Form::Task(f) = form
                                    && let Some(found) = ConstraintType::ALL.iter().find(|k| k.label() == picked)
                                {
                                    f.constraint = *found;
                                }
                            })),
                        ),
                    )
                    .child(form_row("Constraint date", c).child(date))
                    .child(form_row("Deadline", c).child(grow(f.deadline.clone())))
                    .child(hint(
                        "A deadline does not move the task. It shows up as negative slack when the schedule runs past it.",
                        c,
                    ))
                    .child(
                        form_row("Task type", c)
                            .child(
                                div().w(px(160.0)).child(
                                    Select::new(
                                        "task-type",
                                        f.task_type.label(),
                                        aop_core::TaskType::ALL.iter().map(|t| Choice::plain(t.label())).collect(),
                                    )
                                    .on_change(Self::on_pick(cx, |form, picked, _| {
                                        if let Form::Task(f) = form
                                            && let Some(found) = aop_core::TaskType::ALL.iter().find(|t| t.label() == picked)
                                        {
                                            f.task_type = *found;
                                            // Project ties the two: a fixed work task is always
                                            // effort driven.
                                            if *found == aop_core::TaskType::FixedWork {
                                                f.effort_driven = true;
                                            }
                                        }
                                    })),
                                ),
                            )
                            .child(div().ml(px(12.0)).child(opt_check(
                                "task-effort-driven",
                                "Effort driven",
                                f.effort_driven,
                                Self::on_toggle(cx, |form| {
                                    if let Form::Task(f) = form
                                        && f.task_type != aop_core::TaskType::FixedWork
                                    {
                                        f.effort_driven = !f.effort_driven;
                                    }
                                }),
                                cx,
                            ))),
                    )
                    .child(
                        form_row("Earned value method", c)
                            .child(
                                div().w(px(180.0)).child(
                                    Select::new(
                                        "task-ev-method",
                                        f.earned_value_method.label(),
                                        aop_core::earned_value::EarnedValueMethod::ALL
                                            .iter()
                                            .map(|m| Choice::plain(m.label()))
                                            .collect(),
                                    )
                                    .on_change(Self::on_pick(cx, |form, picked, _| {
                                        if let Form::Task(f) = form
                                            && let Some(found) = aop_core::earned_value::EarnedValueMethod::ALL
                                                .iter()
                                                .find(|m| m.label() == picked)
                                        {
                                            f.earned_value_method = *found;
                                        }
                                    })),
                                ),
                            )
                            .child(div().ml(px(12.0)).child(opt_check(
                                "task-marked-milestone",
                                "Mark task as milestone",
                                f.marked_milestone,
                                Self::on_toggle(cx, |form| {
                                    if let Form::Task(f) = form {
                                        f.marked_milestone = !f.marked_milestone;
                                    }
                                }),
                                cx,
                            ))),
                    )
                    .child(form_row("WBS code", c).child(grow(f.wbs.clone())))
                    .child(
                        form_row("Fixed cost", c)
                            .child(div().w(px(110.0)).child(f.fixed_cost.clone()))
                            .child(inline_label("Fixed cost accrual", c))
                            .child(
                                div().w(px(120.0)).child(
                                    Select::new(
                                        "task-accrual",
                                        f.fixed_cost_accrual.label(),
                                        aop_core::AccrueAt::ALL.iter().map(|a| Choice::plain(a.label())).collect(),
                                    )
                                    .on_change(Self::on_pick(cx, |form, picked, _| {
                                        if let Form::Task(f) = form
                                            && let Some(found) = aop_core::AccrueAt::ALL.iter().find(|a| a.label() == picked)
                                        {
                                            f.fixed_cost_accrual = *found;
                                        }
                                    })),
                                ),
                            ),
                    )
                    .child(heading("Calendar", c))
                    .child(
                        form_row("Work to", c).child(
                            Select::new("task-calendar", f.calendar.clone(), calendar_choices).on_change(
                                Self::on_pick(cx, |form, picked, _| {
                                    if let Form::Task(f) = form {
                                        f.calendar = picked.to_string();
                                    }
                                }),
                            ),
                        ),
                    )
                    .child(opt_check(
                        "task-ignore-calendars",
                        "Scheduling ignores resource calendars",
                        f.ignore_resource_calendars,
                        Self::on_toggle(cx, |form| {
                            if let Form::Task(f) = form {
                                f.ignore_resource_calendars = !f.ignore_resource_calendars;
                            }
                        }),
                        cx,
                    ))
                    .child(hint(
                        "The task is worked only in time that is working in both this calendar and every assigned \
                         person's, unless the box is ticked. The box does nothing until a calendar other than the \
                         project's is chosen.",
                        c,
                    ))
                    .into_any_element()
            }
            // ---- Notes ----
            5 => div().min_h(px(200.0)).child(f.notes.clone()).into_any_element(),
            // ---- Custom Fields ----
            _ => custom_table(&f.custom, "No custom fields are in use. Rename or define one under Custom Fields to see it here.", c),
        };

        Shape::new("Task Information", 600.0, div().min_h(px(260.0)).child(body))
            .tabs(tabs)
            .foot(self.cancel_button(cx))
            .foot(
                Button::new("task-ok", "OK")
                    .primary()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_task(cx))),
            )
    }

    // --------------------------------------------- resource information

    fn resource_information(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Resource(f) = form else { return self.message_box("Resource Information", "", cx) };
        let c = *cx.colours();
        let row = f.row;

        // What this person is already carrying, so the dialog is not just a
        // form.
        let (currency, assigned_minutes, assigned_cost, assigned_tasks) = {
            let s = self.shared.state.read(cx);
            let project = &s.project;
            let (mut minutes, mut cost, mut tasks) = (0i64, 0.0f64, Vec::new());
            if let Some(resource) = project.resources.get(row) {
                for task in &project.tasks {
                    for assignment in &task.assignments {
                        if assignment.resource != resource.id {
                            continue;
                        }
                        if resource.kind == aop_core::ResourceKind::Work {
                            let share = (task.scheduled.work_minutes as f64 * assignment.units).round() as i64;
                            minutes += share;
                            cost += share as f64 / 60.0 * resource.standard_rate;
                        } else {
                            // A material is priced per unit and a cost
                            // resource is an amount; neither is an hourly rate.
                            cost += crate::views::booking_cost(resource, assignment, task.scheduled.duration_minutes);
                        }
                        tasks.push((task.name.clone(), assignment.units));
                    }
                }
            }
            (project.currency_symbol.clone(), minutes, cost, tasks)
        };

        let tabs = tab_strip(
            "resource-tab",
            &["General", "Costs", "Notes", "Custom Fields"],
            f.tab,
            |index| {
                Self::on_form(cx, move |form, _| {
                    if let Form::Resource(f) = form {
                        f.tab = index;
                    }
                })
            },
            c,
        );

        let body: AnyElement = match f.tab {
            // ---- General ----
            0 => {
                let units: AnyElement = if f.kind == ResourceKind::Work {
                    f.max_units.clone().into_any_element()
                } else {
                    shown(f.max_units.read(cx).text().to_string(), c).opacity(0.5).into_any_element()
                };
                div()
                    .child(
                        form_row("Name", c)
                            .child(grow(f.name.clone()))
                            .child(inline_label("Initials", c))
                            .child(div().w(px(70.0)).child(f.initials.clone())),
                    )
                    .child(form_row("Email", c).child(grow(f.email.clone())))
                    .child(
                        form_row("Group", c)
                            .child(grow(f.group.clone()))
                            .child(inline_label("Code", c))
                            .child(div().w(px(110.0)).child(f.code.clone())),
                    )
                    .child(
                        form_row("Type", c)
                            .child(
                                div().flex_1().child(
                                    Select::new(
                                        "resource-kind",
                                        match f.kind {
                                            ResourceKind::Work => "work",
                                            ResourceKind::Material => "material",
                                            ResourceKind::Cost => "cost",
                                        },
                                        vec![
                                            Choice::new("work", "Work"),
                                            Choice::new("material", "Material"),
                                            Choice::new("cost", "Cost"),
                                        ],
                                    )
                                    .on_change(Self::on_pick(cx, |form, picked, _| {
                                        if let Form::Resource(f) = form {
                                            f.kind = match picked {
                                                "material" => ResourceKind::Material,
                                                "cost" => ResourceKind::Cost,
                                                _ => ResourceKind::Work,
                                            };
                                        }
                                    })),
                                ),
                            )
                            .child(inline_label("Max units", c))
                            .child(div().w(px(80.0)).child(units)),
                    )
                    .child(hint(
                        "Max units is how much of this person the plan may book at once. 100% is one full-time unit, \
                         50% is half time, 300% is a crew of three.",
                        c,
                    ))
                    .child(
                        form_row("Material label", c)
                            .child(if f.kind == ResourceKind::Material {
                                grow(f.material_label.clone()).into_any_element()
                            } else {
                                shown(f.material_label.read(cx).text().to_string(), c).opacity(0.5).into_any_element()
                            })
                            .child(inline_label("Booking type", c))
                            .child(
                                div().w(px(130.0)).child(
                                    Select::new(
                                        "resource-booking",
                                        f.booking.label(),
                                        aop_core::parity::BookingType::ALL.iter().map(|b| Choice::plain(b.label())).collect(),
                                    )
                                    .on_change(Self::on_pick(cx, |form, picked, _| {
                                        if let Form::Resource(f) = form
                                            && let Some(found) =
                                                aop_core::parity::BookingType::ALL.iter().find(|b| b.label() == picked)
                                        {
                                            f.booking = *found;
                                        }
                                    })),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .mt(px(8.0))
                            .child(opt_check(
                                "resource-budget",
                                "Budget",
                                f.budget,
                                Self::on_toggle(cx, |form| {
                                    if let Form::Resource(f) = form {
                                        f.budget = !f.budget;
                                    }
                                }),
                                cx,
                            ))
                            .child(opt_check(
                                "resource-generic",
                                "Generic",
                                f.generic,
                                Self::on_toggle(cx, |form| {
                                    if let Form::Resource(f) = form {
                                        f.generic = !f.generic;
                                    }
                                }),
                                cx,
                            ))
                            .child(opt_check(
                                "resource-inactive",
                                "Inactive",
                                !f.active,
                                Self::on_toggle(cx, |form| {
                                    if let Form::Resource(f) = form {
                                        f.active = !f.active;
                                    }
                                }),
                                cx,
                            )),
                    )
                    .child(self.availability_table(f, cx))
                    .into_any_element()
            }
            // ---- Costs ----
            1 => div()
                .child(self.cost_tables(f, &currency, cx))
                .child(sep(c))
                .child(
                    form_row("Assigned work", c)
                        .child(div().child(format_duration(assigned_minutes)))
                        .child(inline_label("Cost so far", c))
                        .child(div().child(format!("{currency}{assigned_cost:.2}"))),
                )
                .child(hint(
                    "Cost so far is this person's share of the work already booked, at the standard rate. It \
                     updates when the rates above are saved.",
                    c,
                ))
                .child(if assigned_tasks.is_empty() {
                    hint("Not assigned to anything yet.", c).into_any_element()
                } else {
                    list_box(
                        assigned_tasks
                            .iter()
                            .take(12)
                            .map(|(name, units)| {
                                div()
                                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(name.clone()))
                                    .child(div().child(format!("{:.0}%", units * 100.0)))
                            })
                            .collect(),
                        c,
                    )
                    .into_any_element()
                })
                .into_any_element(),
            // ---- Notes ----
            2 => div().min_h(px(200.0)).child(f.notes.clone()).into_any_element(),
            // ---- Custom Fields ----
            _ => {
                let listed: Vec<aop_core::custom::Slot> = f.custom.iter().map(|row| row.slot).collect();
                let choices: Vec<Choice> = every_slot()
                    .into_iter()
                    .filter(|slot| !listed.contains(slot))
                    .map(|slot| Choice::plain(slot.default_title()))
                    .collect();
                div()
                    .child(custom_table(&f.custom, "This resource holds nothing in its custom fields.", c))
                    .child(
                        form_row("Add a value to", c)
                            .child(
                                div().w(px(140.0)).child(
                                    Select::new("resource-custom-slot", f.adding.default_title(), choices).on_change(
                                        Self::on_pick(cx, |form, picked, _| {
                                            if let Form::Resource(f) = form
                                                && let Some(slot) =
                                                    every_slot().into_iter().find(|slot| slot.default_title() == picked)
                                            {
                                                f.adding = slot;
                                            }
                                        }),
                                    ),
                                ),
                            )
                            .child(
                                Button::new("resource-custom-add", "Add")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_custom_row(cx))),
                            ),
                    )
                    .into_any_element()
            }
        };

        Shape::new(
            "Resource Information",
            640.0,
            div().id("resource-body").min_h(px(260.0)).max_h(px(560.0)).overflow_y_scroll().child(body),
        )
            .tabs(tabs)
            .foot(self.cancel_button(cx))
            .foot(
                Button::new("resource-ok", "OK")
                    .primary()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_resource(cx))),
            )
    }

    // ---------------------------------------------- project information

    fn project_information(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Project(f) = form else { return self.message_box("Project Information", "", cx) };
        let c = *cx.colours();
        let (calendar, currency, report) = {
            let s = self.shared.state.read(cx);
            (s.project.calendar.name.clone(), s.project.currency_symbol.clone(), s.report.clone())
        };
        // Budget figures only exist once a budget resource is on the project
        // summary, so the sheet is built only for a plan that has one.
        let budget = {
            let project = &self.shared.state.read(cx).project;
            (!project.budget_assignments.is_empty()).then(|| {
                let sheet = aop_core::cost::CostSheet::build(project);
                (sheet.budget_cost(), sheet.budget_work_minutes().round() as i64)
            })
        };
        let mut statistics: Vec<(&'static str, String)> = match &report {
            Ok(report) => vec![
                ("Finish", format_date(report.finish)),
                ("Duration", format_duration(report.duration_minutes)),
                ("Critical tasks", report.critical_task_count.to_string()),
                ("Work", format_work(report.total_work_minutes)),
                ("Cost", format!("{currency}{:.2}", report.total_cost)),
            ],
            Err(_) => Vec::new(),
        };
        if let Some((cost, work)) = budget {
            statistics.push(("Budget cost", format!("{currency}{cost:.2}")));
            statistics.push(("Budget work", format_work(work)));
        }
        let body = div()
            .child(form_row("Project name", c).child(grow(f.name.clone())))
            .child(if f.schedule_from == ScheduleFrom::ProjectFinishDate {
                form_row("Start date", c).child(shown(f.start.read(cx).text().to_string(), c))
            } else {
                form_row("Start date", c).child(grow(f.start.clone()))
            })
            .child(if f.schedule_from == ScheduleFrom::ProjectFinishDate {
                form_row("Finish date", c).child(grow(f.finish.clone()))
            } else {
                form_row("Finish date", c).child(shown(f.finish.read(cx).text().to_string(), c))
            })
            .child(
                form_row("Schedule from", c).child(
                    Select::new(
                        "project-from",
                        if f.schedule_from == ScheduleFrom::ProjectFinishDate {
                            "Project Finish Date"
                        } else {
                            "Project Start Date"
                        },
                        vec![Choice::plain("Project Start Date"), Choice::plain("Project Finish Date")],
                    )
                    .on_change(Self::on_pick(cx, |form, picked, _| {
                        if let Form::Project(f) = form {
                            f.schedule_from = if picked.starts_with("Project Finish") {
                                ScheduleFrom::ProjectFinishDate
                            } else {
                                ScheduleFrom::ProjectStartDate
                            };
                        }
                    })),
                ),
            )
            .child(form_row("Current date", c).child(grow(f.current.clone())))
            .child(form_row("Status date", c).child(grow(f.status.clone())))
            .child(form_row("Calendar", c).child(shown(calendar, c)))
            .child(form_row("Priority", c).child(grow(f.priority.clone())))
            .child(heading("Advanced Properties", c))
            .child(form_row("Subject", c).child(grow(f.subject.clone())))
            .child(form_row("Author", c).child(grow(f.author.clone())))
            .child(form_row("Manager", c).child(grow(f.manager.clone())))
            .child(form_row("Company", c).child(grow(f.company.clone())))
            .child(form_row("Category", c).child(grow(f.category.clone())))
            .child(form_row("Keywords", c).child(grow(f.keywords.clone())))
            .child(form_row("Comments", c).child(grow(f.comments.clone())))
            .child(form_row("Hyperlink base", c).child(grow(f.hyperlink_base.clone())))
            .child(heading("Statistics", c))
            .child(match &report {
                Ok(_) => info_grid(statistics, c).into_any_element(),
                Err(message) => div()
                    .flex()
                    .gap(px(18.0))
                    .text_size(px(12.0))
                    .child(div().w(px(180.0)).flex_none().text_color(c.ink_soft).child("Schedule"))
                    .child(div().flex_1().text_color(c.bar_critical).child(message.clone()))
                    .into_any_element(),
            });
        Shape::new("Project Information", 520.0, body)
            .foot(Button::new("project-statistics", "Statistics...").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.shared.state.edit(cx, |s| s.dialog = Some(Dialog::ProjectStatistics))
                },
            )))
            .foot(self.cancel_button(cx))
            .foot(
            Button::new("project-ok", "OK")
                .primary()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_project(cx))),
        )
    }

    /// Project Statistics: start and finish as scheduled, baselined, actual
    /// and their variance, then duration, work and cost by the same four
    /// readings, as Project's dialog shows them.
    fn project_statistics(&mut self, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let (stats, currency, name) = {
            let s = self.shared.state.read(cx);
            (aop_core::baselines::statistics(&s.project), s.project.currency_symbol.clone(), s.project.name.clone())
        };
        let na = || "NA".to_string();
        let date = |d: Option<chrono::NaiveDateTime>| d.map(format_date).unwrap_or_else(na);
        let days = |m: i64| format!("{}{}", if m < 0 { "-" } else { "" }, format_duration(m.abs()));
        let cell = |text: String, head: bool| {
            div()
                .w(px(110.0))
                .flex_none()
                .text_color(if head { c.ink_soft } else { c.ink })
                .child(text)
        };
        let row = |label: &str, cells: Vec<String>| {
            div()
                .flex()
                .gap(px(8.0))
                .child(cell(label.to_string(), true))
                .children(cells.into_iter().map(|text| cell(text, false)))
        };
        let head = |labels: &[&str]| {
            div().flex().gap(px(8.0)).child(cell(String::new(), true)).children(
                labels.iter().map(|label| cell(label.to_string(), true).font_weight(FontWeight::SEMIBOLD)),
            )
        };
        let (start_var, finish_var) = stats.variance.map_or((na(), na()), |(s, f)| (days(s), days(f)));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .text_size(px(12.0))
            .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).mb(px(6.0)).child(name))
            .child(head(&["Start", "Finish"]))
            .child(row("Current", vec![format_date(stats.current.0), format_date(stats.current.1)]))
            .child(row("Baseline", vec![date(stats.baseline.map(|b| b.0)), date(stats.baseline.map(|b| b.1))]))
            .child(row("Actual", vec![date(stats.actual.0), date(stats.actual.1)]))
            .child(row("Variance", vec![start_var, finish_var]))
            .child(div().h(px(8.0)))
            .child(head(&["Duration", "Work", "Cost"]))
            .children(["Current", "Baseline", "Actual", "Remaining"].into_iter().enumerate().map(|(i, label)| {
                row(
                    label,
                    vec![
                        days(stats.duration[i]),
                        format_work(stats.work[i]),
                        format!("{currency}{:.2}", stats.cost[i]),
                    ],
                )
            }))
            .child(div().h(px(8.0)))
            .child(format!(
                "Percent complete: Duration {}%, Work {}%",
                stats.percent_complete, stats.work_complete
            ));
        Shape::new("Project Statistics", 520.0, body).foot(self.close_button("Close", cx))
    }

    // ------------------------------------------------- assign resources

    fn assign_resources(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Assign { new_name } = form else { return self.message_box("Assign Resources", "", cx) };
        let c = *cx.colours();
        let (task_name, resources, booked) = {
            let s = self.shared.state.read(cx);
            let task = s.primary().and_then(|r| s.project.tasks.get(r));
            let task_name = task.map(|t| t.name.clone()).unwrap_or_else(|| "No task selected".into());
            let booked: Vec<u32> = task.map(|t| t.assignments.iter().map(|a| a.resource).collect()).unwrap_or_default();
            let resources: Vec<(usize, u32, String, String, String)> = s
                .project
                .resources
                .iter()
                .enumerate()
                .map(|(index, r)| (index, r.id, r.name.clone(), r.group.clone(), r.rate_label(&s.project.currency_symbol)))
                .collect();
            (task_name, resources, booked)
        };
        // Units and cost of each booking on the task, as the dialog's own
        // columns show them.
        let (row, units_of, cost_of, names, currency) = {
            let s = self.shared.state.read(cx);
            let row = s.primary();
            let task = row.and_then(|r| s.project.tasks.get(r));
            let units_of: Vec<(u32, f64)> =
                task.map(|t| t.assignments.iter().map(|a| (a.resource, a.units)).collect()).unwrap_or_default();
            let sheet = aop_core::cost::CostSheet::build(&s.project);
            let cost_of: Vec<(u32, f64)> = row
                .and_then(|r| sheet.task(r))
                .map(|p| p.assignments.iter().map(|a| (a.resource, a.cost.total())).collect())
                .unwrap_or_default();
            let names: Vec<String> = s.project.resources.iter().map(|r| r.name.clone()).collect();
            (row, units_of, cost_of, names, s.project.currency_symbol.clone())
        };
        const UNITS: [&str; 8] = ["25%", "50%", "75%", "100%", "125%", "150%", "200%", "300%"];

        let columns: [(&str, Option<f32>); 7] = [
            ("", Some(34.0)),
            ("Resource Name", None),
            ("Group", Some(90.0)),
            ("Std. Rate", Some(90.0)),
            ("Units", Some(84.0)),
            ("Cost", Some(80.0)),
            ("Replace with", Some(130.0)),
        ];
        let table: AnyElement = if resources.is_empty() {
            hint("There are no resources yet. Add one below.", c).into_any_element()
        } else {
            let rows = resources
                .into_iter()
                .map(|(index, id, name, group, rate)| {
                    let assigned = booked.contains(&id);
                    let state = self.state();
                    let units = units_of.iter().find(|(r, _)| *r == id).map(|(_, u)| *u);
                    let cost = cost_of.iter().filter(|(r, _)| *r == id).map(|(_, c)| *c).sum::<f64>();
                    let units_cell = match (row, units) {
                        (Some(row), Some(units)) => {
                            let state = self.state();
                            let person = name.clone();
                            Select::new(
                                ("assign-units", index),
                                format!("{:.0}%", units * 100.0),
                                UNITS.iter().map(|u| Choice::plain(*u)).collect(),
                            )
                            .on_change(move |picked, _, cx| {
                                if let Ok(percent) = picked.trim_end_matches('%').parse::<f64>() {
                                    state.edit(cx, |s| s.set_assignment_units(row, &person, percent / 100.0));
                                }
                            })
                            .into_any_element()
                        }
                        _ => div().into_any_element(),
                    };
                    let replace_cell = match (row, assigned) {
                        (Some(row), true) => {
                            let state = self.state();
                            let person = name.clone();
                            let others: Vec<Choice> =
                                names.iter().filter(|n| **n != name).map(|n| Choice::plain(n.clone())).collect();
                            Select::new(("assign-replace", index), "Replace...", others)
                                .on_change(move |picked, _, cx| {
                                    state.edit(cx, |s| s.replace_assignment(row, &person, picked));
                                })
                                .into_any_element()
                        }
                        _ => div().into_any_element(),
                    };
                    div()
                        .id(("assign-row", index))
                        .flex()
                        .when(assigned, |r| r.bg(c.selection))
                        .hover(move |s| s.bg(c.hover))
                        .child(
                            cell(columns[0].1, c)
                                .id(("assign-tick", index))
                                .cursor_pointer()
                                .on_click(move |_, _, cx| state.edit(cx, |s| s.toggle_assignment(index)))
                                .child(tick(assigned, c, cx)),
                        )
                        .child(cell(columns[1].1, c).child(name))
                        .child(cell(columns[2].1, c).child(group))
                        .child(cell(columns[3].1, c).child(rate))
                        .child(cell(columns[4].1, c).child(units_cell))
                        .child(cell(columns[5].1, c).child(if assigned { format!("{currency}{cost:.2}") } else { String::new() }))
                        .child(cell(columns[6].1, c).child(replace_cell))
                        .into_any_element()
                })
                .collect();
            table(&columns, rows, c).into_any_element()
        };

        let body = div()
            .child(form_row("Task", c).child(shown(task_name, c)))
            .child(table)
            .child(
                form_row("Add resource", c)
                    .mt(px(14.0))
                    .child(grow(new_name.clone()))
                    .child(Button::new("assign-add", "Add").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some((_, Form::Assign { new_name })) = &this.open {
                            let id = new_name.entity_id();
                            this.submitted(id, cx);
                        }
                    }))),
            )
            .child(hint("Tick a resource to book or unbook it on the selected task. Units and Replace change a booking in place.", c));
        Shape::new("Assign Resources", 760.0, body).foot(self.close_button("Close", cx))
    }

    // ---------------------------------------------------- update project

    fn update_project(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Update(f) = form else { return self.message_box("Update Project", "", cx) };
        let c = *cx.colours();
        let has_selection = !self.shared.state.read(cx).selection.is_empty();
        let mut body = div()
            .min_h(px(280.0))
            .child(
                form_row("Action", c).child(
                    Select::new(
                        "update-action",
                        if f.rescheduling { "reschedule" } else { "complete" },
                        vec![
                            Choice::new("complete", "Update work as complete through"),
                            Choice::new("reschedule", "Reschedule uncompleted work to start after"),
                        ],
                    )
                    .on_change(Self::on_pick(cx, |form, picked, _| {
                        if let Form::Update(f) = form {
                            f.rescheduling = picked == "reschedule";
                        }
                    })),
                ),
            )
            .child(form_row("Date", c).child(div().w(px(160.0)).child(f.when.clone())))
            .child(sep(c));
        if f.rescheduling {
            body = body
                .child(opt_check(
                    "update-manual",
                    "Move manually scheduled tasks too",
                    f.move_manual,
                    Self::on_toggle(cx, |form| {
                        if let Form::Update(f) = form {
                            f.move_manual = !f.move_manual;
                        }
                    }),
                    cx,
                ))
                .child(hint(
                    "Work that has not started moves to begin after the date. A task already part done keeps the \
                     work it has done, and the rest picks up after the date. Manually scheduled tasks stay where \
                     they were put unless the box above is ticked.",
                    c,
                ));
        } else {
            body = body
                .child(opt_check(
                    "update-whole",
                    "Set 0% or 100% complete only",
                    f.whole_only,
                    Self::on_toggle(cx, |form| {
                        if let Form::Update(f) = form {
                            f.whole_only = !f.whole_only;
                        }
                    }),
                    cx,
                ))
                .child(hint(
                    if f.whole_only {
                        "Only tasks that finished on or before the date are marked complete. Everything else is left \
                         exactly as it is."
                    } else {
                        "Each task gets the share of its working time that falls before the date, so a task halfway \
                         through reads about 50%. This assumes the plan was followed, and will overwrite progress \
                         already reported."
                    },
                    c,
                ));
        }
        body = body
            .child(sep(c))
            .child(opt_check(
                "update-selected",
                "Selected tasks only",
                f.selected_only,
                Self::on_toggle(cx, |form| {
                    if let Form::Update(f) = form {
                        f.selected_only = !f.selected_only;
                    }
                }),
                cx,
            ))
            .when(f.selected_only && !has_selection, |d| {
                d.child(hint("Nothing is selected, so this would update nothing.", c))
            });
        Shape::new("Update Project", 600.0, body).foot(self.cancel_button(cx)).foot(
            Button::new("update-ok", "OK")
                .primary()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_update(cx))),
        )
    }

    // -------------------------------------------------------- text styles

    fn text_styles(&mut self, form: &mut Form, window: &mut Window, cx: &mut Context<Self>) -> Shape {
        let Form::Styles { target } = form else { return self.message_box("Text Styles", "", cx) };
        let c = *cx.colours();
        let target = *target;
        // Read back whatever this category already carries, so the boxes
        // show the current answer rather than a blank form.
        let current = self.shared.state.read(cx).text_styles.style_of(target);
        let state = self.state();
        let emphasis = |id: &'static str, glyph: &'static str, tip: &'static str, on: bool, flip: fn(&mut TextStyle, bool)| {
            let state = state.clone();
            Button::icon_only(id, glyph)
                .selected(on)
                .tooltip(tip)
                .on_click(move |_, _, cx| amend(&state, target, cx, |s| flip(s, !on)))
        };
        let colour_choices: Vec<Choice> = STYLE_COLOURS.iter().map(|(name, token)| Choice::new(*token, *name)).collect();
        let default_font = format!("Default ({})", crate::fonts::system_default());
        let fonts: Vec<Choice> = std::iter::once(Choice::new("", default_font))
            .chain(crate::fonts::families().iter().map(|family| Choice::plain(family.as_str())))
            .collect();
        let sizes: Vec<Choice> = std::iter::once(Choice::new("0", "Theme default"))
            .chain(["8", "9", "10", "11", "12", "14", "16", "18"].iter().map(|size| Choice::plain(*size)))
            .collect();
        let pick = |apply: fn(&mut TextStyle, &str)| {
            let state = state.clone();
            move |picked: &str, _: &mut Window, cx: &mut App| amend(&state, target, cx, |s| apply(s, picked))
        };

        // The preview carries the style the way the grid draws it.
        let palette = cx.theme().palette;
        let mut preview = div()
            .px(px(9.0))
            .py(px(3.0))
            .border_1()
            .border_color(c.grid_line)
            .text_color(palette.resolve(&current.colour).unwrap_or(c.ink))
            .when(current.bold, |d| d.font_weight(FontWeight::BOLD))
            .when(current.italic, |d| d.italic())
            .when(current.underline, |d| d.underline())
            .when(current.size_pt > 0.0, |d| d.text_size(px(current.size_pt * 4.0 / 3.0)))
            .font_family(SharedString::from(if current.family.trim().is_empty() {
                crate::fonts::system_default().to_string()
            } else {
                current.family.clone()
            }))
            .child("Design the foundations");
        if let Some(fill) = palette.resolve(&current.background) {
            preview = preview.bg(fill);
        }
        let _ = window;

        let body = div()
            .min_h(px(300.0))
            .child(
                form_row("Item to change", c).child(
                    Select::new(
                        "style-target",
                        format!("{target:?}"),
                        StyleTarget::ALL.iter().map(|entry| Choice::new(format!("{entry:?}"), entry.label())).collect(),
                    )
                    .on_change(Self::on_pick(cx, |form, picked, _| {
                        if let Form::Styles { target } = form
                            && let Some(found) = StyleTarget::ALL.iter().find(|t| format!("{t:?}") == picked)
                        {
                            *target = *found;
                        }
                    })),
                ),
            )
            .child(sep(c))
            .child(
                form_row("Emphasis", c)
                    .child(emphasis("style-bold", "bold", "Bold", current.bold, |s, v| s.bold = v))
                    .child(emphasis("style-italic", "italic", "Italic", current.italic, |s, v| s.italic = v))
                    .child(emphasis("style-underline", "underline", "Underline", current.underline, |s, v| {
                        s.underline = v
                    })),
            )
            .child(
                form_row("Font", c)
                    .child(
                        Select::new("style-font", current.family.clone(), fonts)
                            .width(180.0)
                            .on_change(pick(|s, v| s.family = v.to_string())),
                    )
                    .child(inline_label("Size", c))
                    .child(
                        Select::new(
                            "style-size",
                            if current.size_pt > 0.0 { format!("{:.0}", current.size_pt) } else { "0".to_string() },
                            sizes,
                        )
                        .width(180.0)
                        .on_change(pick(|s, v| s.size_pt = v.parse::<f32>().unwrap_or(0.0))),
                    ),
            )
            .child(form_row("Text colour", c).child(
                Select::new("style-colour", current.colour.clone(), colour_choices.clone())
                    .on_change(pick(|s, v| s.colour = v.to_string())),
            ))
            .child(form_row("Fill", c).child(
                Select::new("style-fill", current.background.clone(), colour_choices)
                    .on_change(pick(|s, v| s.background = v.to_string())),
            ))
            .child(sep(c))
            .child(form_row("Preview", c).child(preview))
            .child(hint(
                "A category's look sits under a row's own formatting, so a row you have coloured by hand keeps its \
                 colour. All applies first, then the category, so setting a font on All changes every row that has \
                 not been told otherwise.",
                c,
            ));
        let reset_state = self.state();
        Shape::new("Text Styles", 640.0, body)
            .foot(Button::new("style-reset", "Reset this item").on_click(move |_, _, cx| {
                reset_state.edit(cx, |writer| {
                    writer.text_styles.clear(target);
                    writer.dirty = true;
                })
            }))
            .foot(self.close_button("Close", cx))
    }

    // ------------------------------------------------------------- layout

    fn layout(&mut self, cx: &mut Context<Self>) -> Shape {
        use aop_core::barstyle::{GanttLayout, LinkStyle};
        let c = *cx.colours();
        let (round_bars, show_links, bar_text, rows, columns, status_line, bars) = {
            let s = self.shared.state.read(cx);
            let bars = s.project.bar_style_rows.layout.clone();
            (s.round_bars, s.show_links, s.bar_text, s.grid_rows, s.grid_columns, s.grid_status_date, bars)
        };
        let flip = |edit: fn(&mut AppState)| {
            let state = self.state();
            move |_: &mut Window, cx: &mut App| keep(&state, cx, edit)
        };
        // The options kept with the plan, unlike the ones above them, which
        // are this copy's settings. Each change is its own undo step and goes
        // into the change log, as the Bar Styles dialog's changes do.
        let plan = |change: fn(&mut GanttLayout)| {
            let state = self.state();
            move |_: &mut Window, cx: &mut App| state.edit(cx, |s| s.format_chart(|f| change(&mut f.layout)))
        };
        let pick = |apply: fn(&mut GanttLayout, &str)| {
            let state = self.state();
            move |picked: &str, _: &mut Window, cx: &mut App| {
                let picked = picked.to_string();
                state.edit(cx, |s| s.format_chart(|f| apply(&mut f.layout, &picked)));
            }
        };

        let links = [(LinkStyle::Elbow, "Elbows"), (LinkStyle::Straight, "Straight lines"), (LinkStyle::Hidden, "No links")];
        let link_choices = links.iter().map(|(style, label)| Choice::new(format!("{style:?}"), *label)).collect();
        let heights = std::iter::once(Choice::new("0", "The chart's own"))
            .chain(GanttLayout::HEIGHTS.iter().map(|h| Choice::new(h.to_string(), format!("{h}"))))
            .collect();
        let dates = std::iter::once(Choice::new("", "The plan's date format"))
            .chain(crate::state::DATE_FORMATS.iter().map(|(sample, pattern)| Choice::new(*pattern, *sample)))
            .collect();

        let body = div()
            .min_h(px(280.0))
            .child(sub("Links", c))
            .child(form_row("Link style", c).child(
                Select::new("layout-link-style", format!("{:?}", bars.link_style), link_choices).on_change(pick(|l, v| {
                    l.link_style = match v {
                        "Straight" => LinkStyle::Straight,
                        "Hidden" => LinkStyle::Hidden,
                        _ => LinkStyle::Elbow,
                    }
                })),
            ))
            .child(sep(c))
            .child(sub("Bars", c))
            .child(form_row("Date format", c).child(
                Select::new("layout-date-format", bars.date_format.clone(), dates).on_change(pick(|l, v| l.date_format = v.to_string())),
            ))
            .child(form_row("Bar height", c).child(
                Select::new("layout-bar-height", bars.bar_height.to_string(), heights)
                    .on_change(pick(|l, v| l.bar_height = v.parse().unwrap_or(0))),
            ))
            .child(opt_check(
                "layout-roll-up",
                "Always roll up Gantt bars",
                bars.always_roll_up,
                plan(|l| l.always_roll_up = !l.always_roll_up),
                cx,
            ))
            .child(opt_check("layout-splits", "Show bar splits", !bars.hide_splits, plan(|l| l.hide_splits = !l.hide_splits), cx))
            .child(opt_check("layout-round", "Round bars to whole days", round_bars, flip(|s| s.round_bars = !s.round_bars), cx))
            .child(opt_check("layout-text", "Show the text beside each bar", bar_text, flip(|s| s.bar_text = !s.bar_text), cx))
            .child(opt_check("layout-links", "Draw dependency arrows", show_links, flip(|s| s.show_links = !s.show_links), cx))
            .child(hint(
                "Rounding draws a bar to whole days, so half a day of work still reads as a day wide. It changes the \
                 picture only, never the schedule. The link style, date format, bar height, roll up and splits are \
                 kept with the plan; the rest are this copy's own.",
                c,
            ))
            .child(sep(c))
            .child(sub("Gridlines", c))
            .child(opt_check("layout-rows", "Row lines", rows, flip(|s| s.grid_rows = !s.grid_rows), cx))
            .child(opt_check("layout-columns", "Column lines", columns, flip(|s| s.grid_columns = !s.grid_columns), cx))
            .child(opt_check(
                "layout-status",
                "Status date line",
                status_line,
                flip(|s| s.grid_status_date = !s.grid_status_date),
                cx,
            ));
        Shape::new("Layout", 560.0, body).foot(self.close_button("Close", cx))
    }

    // ----------------------------------------------------- format drawing

    /// One annotation shape: what it says, and how it looks.
    ///
    /// Everything is applied as it is changed rather than on OK, because the
    /// shape is visible behind the dialog and watching it change is the point.
    fn format_drawing(&mut self, id: aop_core::draw::DrawingId, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        use aop_core::draw::{LineStyle, ShapeKind};
        let Form::Drawing { text, width } = form else { return self.message_box("Format Drawing", "", cx) };
        let c = *cx.colours();
        let drawing = self.shared.state.read(cx).project.drawings.iter().find(|d| d.id == id).cloned();
        let Some(drawing) = drawing else {
            return self.message_box("Format Drawing", "That drawing is no longer there.", cx);
        };
        let holds_text = drawing.kind == ShapeKind::TextBox;
        let closed = matches!(drawing.kind, ShapeKind::Rectangle | ShapeKind::Oval | ShapeKind::TextBox);
        let state = self.state();
        let amend_with = |apply: fn(&mut aop_core::draw::Drawing, &str)| {
            let state = state.clone();
            move |picked: &str, _: &mut Window, cx: &mut App| {
                let picked = picked.to_string();
                state.edit(cx, |s| s.amend_drawing(id, move |d| apply(d, &picked)));
            }
        };

        let mut body = div().min_h(px(250.0));
        if holds_text {
            body = body.child(form_row("Text", c).child(grow(text.clone()))).child(sep(c));
        }
        body = body
            .child(form_row("Line colour", c).child(
                Select::new(
                    "drawing-line",
                    drawing.style.line_colour.clone(),
                    STYLE_COLOURS.iter().map(|(name, token)| Choice::new(*token, *name)).collect(),
                )
                .on_change(amend_with(|d, v| d.style.line_colour = v.to_string())),
            ))
            .child(
                form_row("Line style", c)
                    .child(
                        div().flex_1().child(
                            Select::new(
                                "drawing-style",
                                match drawing.style.line_style {
                                    LineStyle::Solid => "solid",
                                    LineStyle::Dashed => "dashed",
                                    LineStyle::Dotted => "dotted",
                                },
                                vec![
                                    Choice::new("solid", "Solid"),
                                    Choice::new("dashed", "Dashed"),
                                    Choice::new("dotted", "Dotted"),
                                ],
                            )
                            .on_change(amend_with(|d, v| {
                                d.style.line_style = match v {
                                    "dashed" => LineStyle::Dashed,
                                    "dotted" => LineStyle::Dotted,
                                    _ => LineStyle::Solid,
                                }
                            })),
                        ),
                    )
                    .child(inline_label("Width", c))
                    .child(div().w(px(70.0)).child(width.clone())),
            );
        if closed {
            body = body.child(form_row("Fill", c).child(
                Select::new(
                    "drawing-fill",
                    drawing.style.fill_colour.clone(),
                    std::iter::once(Choice::new("", "None"))
                        .chain(STYLE_COLOURS.iter().skip(1).map(|(name, token)| Choice::new(*token, *name)))
                        .collect(),
                )
                .on_change(amend_with(|d, v| d.style.fill_colour = v.to_string())),
            ));
        }
        let (behind_state, lock_state) = (state.clone(), state.clone());
        let (behind, locked) = (drawing.behind_bars, drawing.locked);
        body = body
            .child(sep(c))
            .child(opt_check(
                "drawing-behind",
                "Draw behind the task bars",
                behind,
                move |_, cx| behind_state.edit(cx, |s| s.amend_drawing(id, move |d| d.behind_bars = !behind)),
                cx,
            ))
            .child(opt_check(
                "drawing-lock",
                "Lock so it cannot be dragged",
                locked,
                move |_, cx| lock_state.edit(cx, |s| s.amend_drawing(id, move |d| d.locked = !locked)),
                cx,
            ))
            .child(hint(
                "A shape drawn over a bar hides it. Sending it behind is how a highlight sits under the bar it is \
                 marking rather than covering it.",
                c,
            ));
        let delete_state = state.clone();
        Shape::new(format!("Format {}", drawing.kind.label()), 560.0, body)
            .foot(Button::new("drawing-delete", "Delete").danger().on_click(move |_, _, cx| {
                delete_state.edit(cx, |writer| {
                    writer.selected_drawing = Some(id);
                    writer.delete_selected_drawing();
                    writer.dialog = None;
                })
            }))
            .foot(self.close_button("Close", cx))
    }

    // -------------------------------------------------- insert subproject

    /// The Link and Read only choices of the open Insert Project dialog.
    fn subproject_choices(&self) -> (bool, bool) {
        match &self.open {
            Some((_, Form::Subproject { link, read_only, .. })) => (*link, *read_only && *link),
            _ => (false, false),
        }
    }

    fn insert_subproject(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Subproject { browser, link, read_only } = form else {
            return self.message_box("Insert Subproject", "", cx);
        };
        let (link, read_only) = (*link, *read_only);
        let c = *cx.colours();
        let recent = self.shared.state.read(cx).recent.clone();
        let said = if link {
            "The plan you pick comes in as a summary row with its tasks beneath it, at the row selected here. It \
             stays linked: opening this plan reads the file again, and saving this plan writes changes back to it \
             unless it is read only."
        } else {
            "The plan you pick comes in as a summary row with its tasks beneath it, at the row selected here. It \
             is copied in, not linked, so saving this plan never writes to the other file."
        };
        let choices = div()
            .flex()
            .items_center()
            .gap(px(16.0))
            .mb(px(10.0))
            .child(opt_check(
                "sub-link",
                "Link to project",
                link,
                Self::on_toggle(cx, |form| {
                    if let Form::Subproject { link, .. } = form {
                        *link = !*link;
                    }
                }),
                cx,
            ))
            .child(opt_check(
                "sub-read-only",
                "Read only",
                read_only && link,
                Self::on_toggle(cx, |form| {
                    if let Form::Subproject { link: true, read_only, .. } = form {
                        *read_only = !*read_only;
                    }
                }),
                cx,
            ));
        let mut body = div()
            .min_h(px(340.0))
            .child(hint(said, c).mt(px(0.0)).mb(px(10.0)))
            .child(choices);
        if !recent.is_empty() {
            body = body
                .child(div().flex().flex_col().children(recent.iter().take(5).enumerate().map(|(index, entry)| {
                    let (target, state) = (entry.path.clone(), self.state());
                    recent_row(("sub-recent", index), "subproject", entry.name.clone(), c, cx).on_click(move |_, _, cx| {
                        state.edit(cx, |s| s.insert_subproject(target.clone(), link, read_only && link))
                    })
                })))
                .child(sep(c));
        }
        body = body.child(browser.clone());
        Shape::new("Insert Subproject", 720.0, body).foot(self.cancel_button(cx))
    }

    // --------------------------------------------- links between projects

    fn links_between_projects(&mut self, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        // Two kinds of reach outside this plan: work waiting on another
        // system, and rows that came in from another plan.
        let (waiting, inserted) = {
            let s = self.shared.state.read(cx);
            let project = &s.project;
            let mut waiting: Vec<[String; 4]> = Vec::new();
            for task in &project.tasks {
                for id in &task.external_predecessors {
                    if let Some(entry) = project.external.iter().find(|e| e.id == *id) {
                        waiting.push([
                            task.name.clone(),
                            entry.reference.clone(),
                            entry.label.clone(),
                            entry.available.format("%Y-%m-%d").to_string(),
                        ]);
                    }
                }
            }
            let inserted: Vec<[String; 2]> = project
                .tasks
                .iter()
                .enumerate()
                .filter(|(index, _)| project.is_summary(*index))
                .filter_map(|(_, task)| {
                    // The subproject reader leaves this note on the summary
                    // row, which is the only record that the rows came from
                    // elsewhere.
                    task.notes
                        .lines()
                        .find_map(|line| line.strip_prefix("Inserted from "))
                        .map(|rest| [task.name.clone(), rest.trim_end_matches('.').to_string()])
                })
                .collect();
            (waiting, inserted)
        };

        let mut body = div()
            .child(hint(
                "Everything in this plan that reaches outside it. Nothing here is checked against the other side, so \
                 a date shown is the one recorded here, not one read back from another system.",
                c,
            )
            .mt(px(0.0))
            .mb(px(12.0)))
            .child(sub("Waiting on something outside the plan", c));
        if waiting.is_empty() {
            body = body.child(hint("Nothing in this plan waits on an outside dependency.", c));
        } else {
            let columns: [(&str, Option<f32>); 4] =
                [("Task", None), ("Reference", None), ("What it is", None), ("Expected", None)];
            body = body.child(table(&columns, plain_rows(waiting, &columns, c), c));
        }
        body = body.child(sep(c)).child(sub("Rows brought in from another plan", c));
        if inserted.is_empty() {
            body = body.child(hint("No subprojects have been inserted.", c));
        } else {
            let columns: [(&str, Option<f32>); 2] = [("Summary row", None), ("Came from", None)];
            body = body.child(table(&columns, plain_rows(inserted, &columns, c), c)).child(hint(
                "Inserted rows are a copy taken at the time. Changes made to the other file afterwards do not appear \
                 here.",
                c,
            ));
        }
        let state = self.state();
        Shape::new("Links Between Projects", 680.0, body)
            .foot(
                Button::new("links-external", "External Dependencies")
                    .on_click(move |_, _, cx| state.edit(cx, |s| s.dialog = Some(Dialog::ExternalDependencies))),
            )
            .foot(self.close_button("Close", cx))
    }

    // ---------------------------------------------------------- change log

    /// Everything that has been done to this plan, newest first.
    ///
    /// The command each entry holds is shown beside the sentence about it,
    /// because the command is the part that replays and the part a planner
    /// can check. A summary on its own would be a description of the plan's
    /// history rather than the history itself.
    fn history(&mut self, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let mono = cx.theme().mono.clone();
        // How many entries the panel will show at once. A long session runs
        // to thousands, and a list nobody can scroll to the end of is not a
        // list.
        const SHOWN: usize = 250;
        let (entries, kept, unsent) = {
            let s = self.shared.state.read(cx);
            let log = &s.project.history;
            let entries: Vec<(String, String, String, String, usize)> = log
                .recent(SHOWN)
                .map(|change| {
                    (
                        change.at.format("%Y-%m-%d %H:%M").to_string(),
                        change.author.clone(),
                        change.summary.clone(),
                        change.first_line().to_string(),
                        change.command_count(),
                    )
                })
                .collect();
            (entries, log.len(), log.unsent().len())
        };
        let mut body = div()
            .child(hint(
                "Every edit made to this plan, newest first, kept as the command that made it. The command is what a \
                 replay runs and what the panel shows, so what is stored and what is read are the same thing.",
                c,
            )
            .mt(px(0.0))
            .mb(px(12.0)))
            .child(
                div()
                    .flex()
                    .gap(px(14.0))
                    .text_size(px(12.0))
                    .child(format!("{kept} change(s) recorded"))
                    .child(div().text_color(c.accent_bright).child(format!("{unsent} not yet copied to a server"))),
            )
            .child(hint(
                "Nothing sends them anywhere yet. The count is here because it is the work a shared plan would have \
                 to catch up on.",
                c,
            )
            .mt(px(4.0)));
        if entries.is_empty() {
            body = body.child(hint("Nothing has been changed in this plan yet.", c));
        } else {
            let shown = entries.len();
            let columns: [(&str, Option<f32>); 4] =
                [("When", Some(128.0)), ("Who", Some(132.0)), ("What it did", None), ("Command", Some(250.0))];
            let rows = entries
                .into_iter()
                .map(|(when, who, what, command, count)| {
                    div()
                        .flex()
                        .child(cell(columns[0].1, c).text_color(c.ink_soft).whitespace_nowrap().child(when))
                        .child(cell(columns[1].1, c).child(who))
                        .child(cell(columns[2].1, c).child(what))
                        .child(
                            cell(columns[3].1, c)
                                .whitespace_nowrap()
                                .child(
                                    div()
                                        .flex()
                                        .child(
                                            div()
                                                .font_family(mono.clone())
                                                .text_size(px(11.0))
                                                .text_color(c.accent)
                                                .overflow_hidden()
                                                .child(command),
                                        )
                                        // One entry, several commands: a
                                        // grouped step was one thing the
                                        // planner did.
                                        .when(count > 1, |d| {
                                            d.child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(c.ink_faint)
                                                    .child(format!(" and {} more", count - 1)),
                                            )
                                        }),
                                ),
                        )
                        .into_any_element()
                })
                .collect();
            body = body.child(div().mt(px(12.0)).child(table(&columns, rows, c)));
            if kept > shown {
                body = body.child(hint(format!("Showing the most recent {shown} of {kept}."), c));
            }
        }
        Shape::new("Change Log", 800.0, body).foot(self.close_button("Close", cx))
    }

    // --------------------------------------------------- template preview

    /// Preview a starter template, with a real chart of what it will create.
    fn template_preview(&mut self, id: &str, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Template { project, report } = form else { return self.message_box("Preview", "", cx) };
        let Some(spec) = aop_core::templates::by_id(id) else {
            return self.message_box("Preview", "That template is not available.", cx);
        };
        let c = *cx.colours();
        let mut stats = vec![
            ("Tasks", project.tasks.len().to_string()),
            ("Links", project.links.len().to_string()),
            ("Resources", project.resources.len().to_string()),
        ];
        if let Some(report) = report {
            stats.extend([
                ("Duration", format_duration(report.duration_minutes)),
                ("Finish", format_date(report.finish)),
                ("Critical tasks", report.critical_task_count.to_string()),
                ("Work", format_work(report.total_work_minutes)),
            ]);
        }
        let outline = (0..project.tasks.len()).map(|index| {
            let task = &project.tasks[index];
            let indent = task.outline_level as f32 * 16.0;
            div()
                .flex()
                .border_b_1()
                .border_color(c.grid_line)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .py(px(4.0))
                        .pl(px(indent + 8.0))
                        .when(project.is_summary(index), |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(task.name.clone()),
                )
                .child(div().w(px(90.0)).py(px(4.0)).child(format_duration(task.scheduled.duration_minutes)))
                .child(div().w(px(110.0)).py(px(4.0)).child(format_date(task.scheduled.start)))
        });
        let body = div()
            .child(div().text_size(px(12.5)).text_color(c.ink_soft).mb(px(14.0)).child(spec.description))
            .child(
                div()
                    .bg(c.surface_2)
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(5.0))
                    .mb(px(16.0))
                    .child(crate::preview::mini_gantt(project, 760.0, 260.0, 40, &crate::preview::DARK, true)),
            )
            .child(info_grid(stats, c))
            .child(heading("Outline", c).mb(px(7.0)))
            .child(
                div()
                    .id("template-outline")
                    .max_h(px(210.0))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(4.0))
                    .text_size(px(12.0))
                    .children(outline),
            );
        let (state, create) = (self.state(), id.to_string());
        Shape::new(format!("Preview: {}", spec.name), 812.0, body).foot(self.cancel_button(cx)).foot(
            Button::new("template-create", "Create").primary().on_click(move |_, _, cx| {
                state.edit(cx, |s| {
                    s.dialog = None;
                    s.guard(PendingAction::NewFromTemplate(create.clone()));
                })
            }),
        )
    }

    // ----------------------------------------------- quick access toolbar

    /// Choose which commands sit on the Quick Access Toolbar, and their order.
    fn customize_qat(&mut self, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let current = self.shared.state.read(cx).qat.clone();
        let available = QatCommand::ALL.into_iter().enumerate().map(|(index, command)| {
            let on = current.contains(&command);
            let state = self.state();
            div()
                .id(("qat-all", index))
                .flex()
                .items_center()
                .gap(px(7.0))
                .h(px(30.0))
                .px(px(10.0))
                .text_size(px(11.0))
                .hover(move |s| s.bg(c.hover))
                .on_click(move |_, _, cx| state.edit(cx, |s| s.toggle_qat(command)))
                .child(tick(on, c, cx))
                .child(div().w(px(18.0)).flex().justify_center().child(crate::icons::icon(command.glyph(), 15.0, cx).text_color(c.accent)))
                .child(command.label())
        });
        let count = current.len();
        // Keyed by where it sits, not by what it is, as the old list was:
        // these rows hold no focus and no state of their own, so a move is two
        // rows whose contents changed.
        let on_bar: AnyElement = if current.is_empty() {
            hint("The toolbar is empty.", c).p(px(12.0)).mt(px(0.0)).into_any_element()
        } else {
            div()
                .children(current.iter().copied().enumerate().map(|(index, command)| {
                    let (up, down, remove) = (self.state(), self.state(), self.state());
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .h(px(34.0))
                        .px(px(10.0))
                        .border_b_1()
                        .border_color(c.line_soft)
                        .hover(move |s| s.bg(c.hover))
                        .child(div().w(px(18.0)).flex().justify_center().child(crate::icons::icon(command.glyph(), 15.0, cx).text_color(c.accent)))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(command.label()))
                        .child(
                            div()
                                .flex()
                                .gap(px(2.0))
                                .child(
                                    Button::new(("qat-up", index), "\u{2191}")
                                        .ghost()
                                        .tooltip("Move up")
                                        .disabled(index == 0)
                                        .on_click(move |_, _, cx| up.edit(cx, |s| s.move_qat(command, -1))),
                                )
                                .child(
                                    Button::new(("qat-down", index), "\u{2193}")
                                        .ghost()
                                        .tooltip("Move down")
                                        .disabled(index + 1 == count)
                                        .on_click(move |_, _, cx| down.edit(cx, |s| s.move_qat(command, 1))),
                                )
                                .child(
                                    Button::icon_only(("qat-remove", index), "x")
                                        .tooltip("Remove")
                                        .on_click(move |_, _, cx| remove.edit(cx, |s| s.toggle_qat(command))),
                                ),
                        )
                }))
                .into_any_element()
        };
        let column_head = |label: &'static str| {
            div().text_size(px(12.0)).text_color(c.ink_soft).mb(px(8.0)).font_weight(FontWeight::SEMIBOLD).child(label)
        };
        let body = div()
            .child(hint("Ticked commands appear next to the title, in the order shown on the right.", c).mt(px(0.0)).mb(px(14.0)))
            .child(
                div()
                    .flex()
                    .gap(px(18.0))
                    .items_start()
                    .child(
                        div().flex_1().child(column_head("Available commands")).child(
                            div()
                                .id("qat-available")
                                .border_1()
                                .border_color(c.line)
                                .rounded(px(4.0))
                                .max_h(px(320.0))
                                .overflow_y_scroll()
                                .children(available),
                        ),
                    )
                    .child(
                        div().flex_1().child(column_head("On the toolbar")).child(
                            div()
                                .id("qat-on-bar")
                                .border_1()
                                .border_color(c.line)
                                .rounded(px(5.0))
                                .max_h(px(320.0))
                                .overflow_y_scroll()
                                .child(on_bar),
                        ),
                    ),
            );
        let state = self.state();
        Shape::new("Customize Quick Access Toolbar", 680.0, body)
            .foot(Button::new("qat-reset", "Reset").on_click(move |_, _, cx| state.edit(cx, |s| s.reset_qat())))
            .foot(self.close_button("Close", cx))
    }

    // ------------------------------------------------------------- repair

    /// Offer a repair for a plan that will not schedule, showing exactly what
    /// it would change before anything is touched.
    fn fix_issue(&mut self, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let remedy = self.shared.state.read(cx).remedy();
        let Some(remedy) = remedy else {
            let body = div()
                .flex()
                .gap(px(12.0))
                .items_start()
                .child(crate::icons::icon("mark-on-track", 26.0, cx).text_color(c.accent).flex_none())
                .child(div().min_w_0().line_height(px(18.0)).child("There is nothing to fix. The plan schedules cleanly."));
            return Shape::new("Fix issue", 470.0, body).foot(self.close_button("Close", cx));
        };
        let fix_head = |label: &'static str| {
            div().text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(c.ink_soft).mt(px(20.0)).mb(px(8.0)).child(label)
        };
        let count = remedy.changes.len();
        let body = div()
            .child(
                div()
                    .flex()
                    .gap(px(12.0))
                    .items_start()
                    .px(px(14.0))
                    .py(px(12.0))
                    .rounded(px(5.0))
                    .bg(c.danger_bg)
                    .border_1()
                    .border_color(c.danger)
                    .child(crate::icons::icon("warning", 20.0, cx).text_color(c.danger))
                    .child(div().flex_1().line_height(px(18.0)).child(remedy.problem.clone())),
            )
            .child(fix_head("What this will do"))
            .child(div().text_size(px(12.5)).line_height(px(19.0)).child(remedy.action.clone()))
            .child(fix_head("Changes"))
            .child(div().border_1().border_color(c.line).rounded(px(5.0)).overflow_hidden().children(
                remedy.changes.iter().enumerate().map(|(index, change)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(12.0))
                        .py(px(8.0))
                        .when(index + 1 < count, |d| d.border_b_1().border_color(c.line_soft))
                        .child(crate::icons::icon("clear", 13.0, cx).text_color(c.danger))
                        .child(change.clone())
                }),
            ))
            .child(hint("Nothing has changed yet. Applying this can be undone with Ctrl+Z.", c));
        let state = self.state();
        Shape::new("Fix issue", 600.0, body).foot(self.cancel_button(cx)).foot(
            Button::new("fix-apply", "Apply the fix")
                .primary()
                .on_click(move |_, _, cx| state.edit(cx, |s| s.apply_remedy(&remedy))),
        )
    }

    // ------------------------------------------------------ insert column

    /// Pick a field to show as a column, the way Project's Insert Column
    /// works: every field, grouped, searchable, with a line saying what it
    /// holds.
    fn insert_column(&mut self, at: usize, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Column { search } = form else { return self.message_box("Insert Column", "", cx) };
        let c = *cx.colours();
        let shown: Vec<Field> = self.shared.state.read(cx).columns.iter().filter_map(ColumnSpec::field).collect();
        let needle = search.read(cx).text().to_lowercase();
        let mut list = div()
            .id("field-list")
            .border_1()
            .border_color(c.line)
            .rounded(px(5.0))
            .max_h(px(380.0))
            .overflow_y_scroll();
        for group in FieldGroup::ORDER {
            let matching: Vec<Field> =
                Field::ALL.iter().copied().filter(|f| f.group() == group).filter(|f| field_matches(*f, &needle)).collect();
            if matching.is_empty() {
                continue;
            }
            list = list.child(
                div()
                    .bg(c.surface_2)
                    .border_b_1()
                    .border_color(c.line)
                    .px(px(12.0))
                    .py(px(7.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.ink_soft)
                    .child(group.label().to_uppercase()),
            );
            for field in matching {
                let already = shown.contains(&field);
                let state = self.state();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("field-{field:?}")))
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .px(px(12.0))
                        .py(px(8.0))
                        .border_b_1()
                        .border_color(c.line_soft)
                        .when(already, |d| d.opacity(0.5))
                        .when(!already, |d| {
                            d.hover(move |s| s.bg(c.accent_dim)).on_click(move |_, _, cx| {
                                state.edit(cx, |s| {
                                    s.insert_column(at, crate::state::ColumnKey::Core(field));
                                    s.dialog = None;
                                })
                            })
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_size(px(12.5)).child(field.label()))
                                .child(div().text_size(px(11.0)).text_color(c.ink_faint).mt(px(2.0)).child(field.description())),
                        )
                        .when(already, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_size(px(10.0))
                                    .text_color(c.accent)
                                    .border_1()
                                    .border_color(c.accent_line)
                                    .rounded(px(3.0))
                                    .px(px(6.0))
                                    .child("Shown"),
                            )
                        }),
                );
            }
        }
        let list = crate::taskdialogs::insert_column_rows(list, at, &needle, &self.state(), cx);
        let body = div()
            .child(div().mb(px(12.0)).child(search.clone()))
            .child(list)
            .child(hint(
                "The new column goes in before the one that was right-clicked. Drag a column edge to resize it, and \
                 right-click a heading to move or hide it.",
                c,
            ));
        let state = self.state();
        Shape::new("Insert Column", 660.0, body)
            .foot(Button::new("column-reset", "Reset table").on_click(move |_, _, cx| state.edit(cx, |s| s.reset_columns())))
            .spacer()
            .foot(self.cancel_button(cx))
    }

    // ---------------------------------------------- external dependencies

    /// Things outside the plan that work waits on, and which tasks wait on
    /// them.
    ///
    /// A reference and a date, nothing more. Nothing here goes looking for
    /// the truth of it: the plan records what it was told, so it stays
    /// openable by someone with no access to the system the reference came
    /// from.
    fn external_dependencies(&mut self, form: &mut Form, window: &mut Window, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let mono = cx.theme().mono.clone();
        let (entries, row, task_name, waiting, users) = {
            let s = self.shared.state.read(cx);
            let row = s.primary();
            let task = row.and_then(|r| s.project.tasks.get(r));
            let waiting: Vec<u32> = task.map(|t| t.external_predecessors.clone()).unwrap_or_default();
            let users: HashMap<u32, usize> = s
                .project
                .external
                .iter()
                .map(|entry| {
                    (entry.id, s.project.tasks.iter().filter(|t| t.external_predecessors.contains(&entry.id)).count())
                })
                .collect();
            (
                s.project.external.clone(),
                row,
                task.map(|t| t.name.clone()).unwrap_or_else(|| "No task selected".into()),
                waiting,
                users,
            )
        };
        // A date box per entry, kept in step with the plan while it is not
        // being typed in.
        let missing: Vec<(u32, String)> = match form {
            Form::External(f) => entries
                .iter()
                .filter(|e| !f.dates.iter().any(|(id, _)| *id == e.id))
                .map(|e| (e.id, e.available.format("%Y-%m-%d").to_string()))
                .collect(),
            _ => Vec::new(),
        };
        let made: Vec<(u32, Entity<TextInput>)> =
            missing.into_iter().map(|(id, date)| (id, self.input("YYYY-MM-DD", date, cx))).collect();
        let Form::External(f) = form else { return self.message_box("External Dependencies", "", cx) };
        f.dates.extend(made);
        f.dates.retain(|(id, _)| entries.iter().any(|e| e.id == *id));
        for entry in &entries {
            let date = entry.available.format("%Y-%m-%d").to_string();
            if let Some((_, input)) = f.dates.iter().find(|(id, _)| *id == entry.id)
                && !input.focus_handle(cx).is_focused(window)
                && input.read(cx).text() != date
            {
                input.update(cx, |input, cx| input.set_text(date, cx));
            }
        }

        let can_add = !f.reference.read(cx).text().trim().is_empty() && parse_date(f.when.read(cx).text()).is_some();
        let mut body = div()
            .child(hint(
                "Something outside this plan that work waits on: a purchase order, a permit, a delivery, a sign-off \
                 held in another system. Work cannot start before the date given, and the date is not checked against \
                 anything.",
                c,
            )
            .mt(px(0.0))
            .mb(px(12.0)))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .mb(px(14.0))
                    .child(grow(f.reference.clone()))
                    .child(grow(f.label.clone()))
                    .child(div().w(px(150.0)).child(f.when.clone()))
                    .child(
                        Button::new("ext-add", "Add")
                            .primary()
                            .disabled(!can_add)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_external(cx))),
                    ),
            );
        if entries.is_empty() {
            body = body.child(
                div()
                    .h(px(120.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(c.ink_faint)
                    .child("Nothing recorded yet."),
            );
        } else {
            let rows = entries.iter().map(|entry| {
                let id = entry.id;
                let held = waiting.contains(&id);
                let date = f.dates.iter().find(|(e, _)| *e == id).map(|(_, input)| input.clone());
                let (toggle_state, remove_state) = (self.state(), self.state());
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .border_1()
                    .border_color(c.line_soft)
                    .rounded(px(4.0))
                    .bg(c.surface_2)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(10.0))
                            .child(div().font_family(mono.clone()).text_size(px(11.5)).text_color(c.accent).child(entry.reference.clone()))
                            .child(div().min_w_0().text_size(px(12.0)).child(entry.label.clone()))
                            .child(div().w(px(132.0)).children(date))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(c.ink_faint)
                                    .child(format!("{} task(s) waiting", users.get(&id).copied().unwrap_or(0))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_none()
                            .when_some(row, |d, row| {
                                d.child(
                                    Button::new(("ext-wait", id as usize), if held { "Stop waiting" } else { "This task waits" })
                                        .kind(if held { crate::controls::ButtonKind::Normal } else { crate::controls::ButtonKind::Primary })
                                        .on_click(move |_, _, cx| toggle_state.edit(cx, |s| s.toggle_external_on(row, id))),
                                )
                            })
                            .child(
                                Button::icon_only(("ext-remove", id as usize), "x")
                                    .tooltip("Remove, and unhook every task waiting on it")
                                    .on_click(move |_, _, cx| remove_state.edit(cx, |s| s.remove_external(id))),
                            ),
                    )
            });
            body = body
                .child(heading("Recorded", c).mt(px(0.0)))
                .child(div().flex().flex_col().gap(px(4.0)).children(rows))
                .child(hint(format!("Selected task: {task_name}"), c));
        }
        Shape::new("External Dependencies", 680.0, body).foot(self.close_button("Close", cx))
    }

    // ------------------------------------------------------ collaborating

    /// Somebody pushed first. What they did, and the choice about it.
    ///
    /// The decision this whole design exists to offer, so it is a dialog with
    /// the difference in it rather than a message saying a sync failed. Both
    /// answers are real: taking their work replays this planner's on top of
    /// it, and keeping this copy for now leaves everything exactly where it
    /// is.
    fn sync_behind(&mut self, behind: Behind, cx: &mut Context<Self>) -> Shape {
        let Behind { head, sentence, differences, changes, replayed, asked, more } = behind;
        let c = *cx.colours();
        // How much of the difference the panel will list. A first sync
        // against a busy plan runs to hundreds, and the sentence above already
        // says how big it is; the list is for recognising the work, not for
        // reading all of it.
        const SHOWN: usize = 60;
        let grouped = aop_core::compare::group_by_task(differences);
        let listed = grouped.tasks.len() + grouped.plan.len();
        let who: Vec<String> = {
            let mut names: Vec<String> = changes.iter().map(|change| change.author.clone()).collect();
            names.sort();
            names.dedup();
            names.retain(|name| !name.trim().is_empty());
            names
        };
        let by = match who.len() {
            0 => "Somebody else".to_string(),
            1 => who[0].clone(),
            _ => format!("{} and {} other(s)", who[0], who.len() - 1),
        };
        // Worked out before the question is asked, so the answer is against
        // something real: a command that will not replay here means the two
        // copies have already parted, and accepting would leave the plan half
        // theirs.
        let drifted = replayed < asked;

        let mut body = div().child(
            div()
                .line_height(px(19.0))
                .child(format!("{by} pushed work to the server before this copy did. The server is at change {head}. Their work: {sentence}")),
        );
        if drifted {
            body = body.child(drift(
                format!(
                    "{} of the {asked} commands that came in will not run against this copy of the plan. Bringing \
                     them in would leave it part theirs and part yours, so it will be refused and a fresh whole plan \
                     offered instead.",
                    asked - replayed
                ),
                c,
                cx,
            ));
        }
        if listed == 0 {
            body = body.child(hint("Their changes do not alter anything this copy can see.", c));
        } else {
            let group = |subject: String, lines: Vec<String>| {
                div()
                    .px(px(12.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(c.line_soft)
                    .child(div().text_size(px(12.0)).mb(px(3.0)).child(subject))
                    .children(lines.into_iter().map(|line| {
                        div().text_size(px(11.5)).text_color(c.ink_soft).pl(px(12.0)).line_height(px(18.0)).child(line)
                    }))
            };
            let mut list = div().mt(px(12.0)).border_1().border_color(c.line).rounded(px(6.0)).bg(c.surface_3).overflow_hidden();
            for task in grouped.tasks.iter().take(SHOWN) {
                list = list.child(group(task.name.clone(), task.differences.iter().map(difference_line).collect()));
            }
            if !grouped.plan.is_empty() {
                list = list.child(group("Resource sheet".to_string(), grouped.plan.iter().map(difference_line).collect()));
            }
            body = body.child(list);
            if grouped.tasks.len() > SHOWN {
                body = body.child(hint(format!("Showing {SHOWN} of the {} tasks they touched.", grouped.tasks.len()), c));
            }
        }
        if more {
            body = body.child(hint(
                "There is more waiting beyond this batch. Taking these and syncing again brings the rest.",
                c,
            ));
        }
        body = body.child(hint(
            "Nothing here has been changed yet. Taking their work keeps yours: it is put back on top afterwards and \
             sent in the same step. Whichever you choose, the plan as it stands now is kept in History and Sync first.",
            c,
        ));
        let (keep_state, take_state) = (self.state(), self.state());
        let (differences, changes) = (differences.to_vec(), changes.to_vec());
        Shape::new("Somebody else changed this plan first", 760.0, body)
            .foot(Button::new("sync-keep", "Keep mine for now").on_click(move |_, _, cx| {
                keep_state.edit(cx, |writer| {
                    writer.dialog = None;
                    writer.cloud_message = Some(
                        "Their changes were left on the server. Nothing here has been sent or changed. Sync again \
                         when you are ready to take them."
                            .into(),
                    );
                })
            }))
            .foot(Button::new("sync-take", "Take theirs and put mine on top").primary().on_click(move |_, _, cx| {
                crate::collaborate::accept_incoming(
                    &take_state,
                    cx,
                    head,
                    differences.clone(),
                    changes.clone(),
                    replayed,
                    asked,
                );
            }))
    }

    /// This copy's cursor is past the server's, so it is not the plan it
    /// thinks.
    ///
    /// Refused rather than reconciled. Pushing would interleave two histories
    /// that only look alike, and there is no answer to offer here that is not
    /// a guess about which of two plans somebody meant.
    fn sync_ahead(&mut self, head: i64, cursor: i64, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let body = div()
            .flex()
            .gap(px(14.0))
            .items_start()
            .child(crate::icons::icon("warning", 28.0, cx).text_color(c.danger).flex_none())
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .line_height(px(19.0))
                    .child(format!(
                        "This copy has read up to change {cursor}, but the server's log only reaches {head}. A copy \
                         cannot have read further than there is to read, so these are two different logs that share \
                         an address."
                    ))
                    .child(
                        "Nothing has been sent. Pushing would lay this plan's history into somebody else's and leave \
                         both wrong.",
                    )
                    .child(
                        "This usually means the project on the server was rebuilt, or this file was linked to a \
                         different project of the same name. Unlink it and put it on the server again, or take a fresh \
                         copy of the plan the server does hold.",
                    ),
            );
        Shape::new("This is not the plan the server holds", 600.0, body).foot(self.close_button("Close", cx))
    }

    /// A link somebody opened, and what opening it would do.
    ///
    /// The server is the first thing on the page and the largest, because it
    /// is the part that is not this planner's choice. A link is an instruction
    /// from whoever sent it to go and talk to a host they picked, and the
    /// difference between opening a plan and being pointed at somebody else's
    /// server is whether that host was shown before the request went.
    ///
    /// It is also honest about what a link is and is not. It admits nobody by
    /// itself: it says where a plan is, and the server says who may have it.
    /// What lets somebody in is an invitation the owner sent to their email
    /// address, which opening the link claims on their behalf. Saying that
    /// here is better than a refusal from the server that reads like the plan
    /// is missing.
    fn open_link(&mut self, share: &crate::cloud::share::Share, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let mono = cx.theme().mono.clone();
        let (waiting, dirty, configured, dunespan) = {
            let s = self.shared.state.read(cx);
            (
                s.working.is_some(),
                s.dirty,
                s.collaborate_server.trim().to_string(),
                s.key_for(&share.server) == crate::cloud::dunespan::Key::DuneSpan,
            )
        };
        // Named only when it differs, since agreeing with the setting is the
        // ordinary case and saying so every time would bury the case that
        // matters. A DuneSpan the planner connected themselves is a server
        // they already chose, so it is not one to warn them about.
        let elsewhere =
            (!dunespan && !configured.is_empty() && configured != share.server).then_some(configured);
        let mut body = div()
            .child(sync_row("This link points at", share.server.to_string(), Some(c.accent), Some(mono.clone()), c))
            .child(sync_row("and asks for the plan", share.project.to_string(), Some(c.accent), Some(mono), c))
            .child(div().mt(px(12.0)).line_height(px(19.0)).child(if dunespan {
                "This is a project on the DuneSpan you connected. Opening it asks DuneSpan for the plan with your \
                 DuneSpan token and shows what comes back. Whether you can open it, and whether you can change it, \
                 is decided by the project's team on DuneSpan."
            } else {
                "Opening it asks that server for the plan and shows what comes back. If you are not in this plan yet, \
                 it also presents this account, in case whoever owns the plan has invited the address you sign in \
                 with. The link by itself grants nothing: without an invitation the server will say the plan is not \
                 yours to open."
            }));
        if let Some(configured) = elsewhere {
            body = body.child(drift(
                format!(
                    "This is not the server this copy is set to, which is {configured}. Opening the link will use the \
                     address in the link for this plan from now on. Only carry on if you know that server."
                ),
                c,
                cx,
            ));
        }
        if dirty {
            body = body.child(drift(
                "The plan on screen has changes that are not saved, and opening this one replaces it. Save it first if \
                 you want to keep them.",
                c,
                cx,
            ));
        }
        let shape = Shape::new("Open a plan from a link", 640.0, body).foot(self.cancel_button(cx));
        if waiting {
            shape.foot(Button::new("link-open", "Fetching...").primary().disabled(true))
        } else {
            let (state, asked) = (self.state(), share.clone());
            shape.foot(
                Button::new("link-open", "Open the plan")
                    .primary()
                    .on_click(move |_, _, cx| crate::collaborate::open_link(&state, cx, asked.clone())),
            )
        }
    }

    /// Replaying is no longer possible, so only a whole plan will do.
    ///
    /// The offer is deliberate rather than automatic: fetching replaces
    /// everything on screen, and doing that without asking is how a planner
    /// loses an afternoon to a button they pressed for a different reason.
    fn fresh_copy(&mut self, why: &str, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let waiting = self.shared.state.read(cx).working.is_some();
        let body = div()
            .flex()
            .gap(px(14.0))
            .items_start()
            .child(crate::icons::icon("warning", 28.0, cx).text_color(c.warn).flex_none())
            .child(
                div().flex_1().min_w_0().flex().flex_col().gap(px(10.0)).line_height(px(19.0)).child(why.to_string()).child(
                    "Fetching one replaces what is on screen with the server's copy. The plan as it stands now is kept \
                     first, and is in History and Sync if you want it back.",
                ),
            );
        let shape = Shape::new("This copy needs a fresh plan", 640.0, body).foot(
            Button::new("fresh-later", "Not now").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss(cx))),
        );
        if waiting {
            shape.foot(Button::new("fresh-fetch", "Fetching...").primary().disabled(true))
        } else {
            let state = self.state();
            shape.foot(
                Button::new("fresh-fetch", "Fetch a fresh copy")
                    .primary()
                    .on_click(move |_, _, cx| crate::collaborate::fresh_copy(&state, cx)),
            )
        }
    }

    /// Put the plan back to one of its versions.
    ///
    /// Named for what it does and confirmed on its own, because it is the one
    /// action in History and Sync that changes the plan. A restore that
    /// happened on a single click of a row would be a list somebody could not
    /// browse.
    fn restore_version(&mut self, index: usize, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let found = {
            let s = self.shared.state.read(cx);
            s.versions.get(index).map(|snapshot| {
                (
                    snapshot.at.format("%Y-%m-%d %H:%M").to_string(),
                    snapshot.author.clone(),
                    snapshot.taken.label(),
                    snapshot.plan.tasks.len(),
                    aop_core::compare::summarise(&s.versions.changed_after(index, &s.project)).sentence(),
                    s.versions.compared_with(index),
                    s.link.is_some(),
                )
            })
        };
        let Some((when, author, label, tasks, sentence, against, shared)) = found else {
            return self.message_box("Go back to a version", "That version is no longer kept.", cx);
        };
        let body = div()
            .child(div().line_height(px(19.0)).child(format!(
                "This replaces the plan on screen with the one kept at {when} by {author} ({label}), which has {tasks} \
                 task(s)."
            )))
            .child(
                div()
                    .mt(px(12.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .border_1()
                    .border_color(c.accent_line)
                    .rounded(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .text_color(c.accent_bright)
                            .child(crate::icons::icon("compare", 15.0, cx).text_color(c.accent_bright).flex_none())
                            .child(div().min_w_0().child(format!("Compared with {against}"))),
                    )
                    .child(div().mt(px(6.0)).line_height(px(18.0)).child(sentence)),
            )
            .child(hint(
                "The change log is kept as it is. Going back is one more thing that was done, not a reason to forget \
                 the record of the rest, and it can be undone.",
                c,
            ))
            .when(shared, |d| {
                d.child(hint(
                    "This plan is on a server. Going back cannot be sent as a command, so the server is not told: sync \
                     afterwards to see what it makes of it.",
                    c,
                ))
            });
        let state = self.state();
        Shape::new("Go back to a version", 600.0, body).foot(self.cancel_button(cx)).foot(
            Button::new("restore-go", "Go back to this version")
                .danger()
                .on_click(move |_, _, cx| state.edit(cx, |s| s.restore_version(index))),
        )
    }

    /// What the health check found, one question at a time.
    ///
    /// A list with a result each rather than one verdict, because which
    /// question failed is the diagnosis: "server reachable, identity provider
    /// unreachable" points at a name or a firewall, and "could not connect"
    /// points at nothing.
    fn health_check(&mut self, cx: &mut Context<Self>) -> Shape {
        use crate::cloud::health::Outcome;
        let c = *cx.colours();
        let (checks, running) = {
            let s = self.shared.state.read(cx);
            (s.health.clone(), s.working.is_some())
        };
        let mut body = div().child(
            hint(
                "Each question is asked and answered on its own. The server's own check needs no sign in, so it still \
                 answers when signing in is the thing that is broken.",
                c,
            )
            .mt(px(0.0)),
        );
        if running && checks.is_empty() {
            body = body.child(div().mt(px(14.0)).child("Asking..."));
        } else if checks.is_empty() {
            body = body.child(div().mt(px(14.0)).child("Nothing has been checked yet."));
        } else {
            body = body
                .child(div().mt(px(12.0)).flex().flex_col().children(checks.iter().map(|check| {
                    // Not checked is its own thing rather than a pale pass: a
                    // check that did not run has not said anything.
                    let (ink, fill) = match check.outcome {
                        Outcome::Good => (c.accent_bright, c.accent_dim),
                        Outcome::Warning => (c.warn, c.surface_3),
                        Outcome::Bad => (c.danger, c.danger_bg),
                        Outcome::NotChecked => (c.ink_faint, c.surface_2),
                    };
                    div()
                        .flex()
                        .items_start()
                        .gap(px(12.0))
                        .py(px(8.0))
                        .border_b_1()
                        .border_color(c.line_soft)
                        .child(
                            div()
                                .w(px(86.0))
                                .flex_none()
                                .flex()
                                .justify_center()
                                .py(px(2.0))
                                .rounded(px(3.0))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink)
                                .bg(fill)
                                .child(check.outcome.label()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_size(px(12.0)).child(check.asked))
                                .child(div().text_size(px(11.0)).text_color(c.ink_soft).mt(px(2.0)).child(check.detail.clone())),
                        )
                })))
                .child(hint(
                    "Worth quoting in a bug report: the server's name and version above, and which of these lines \
                     failed. No part of any sign in token is shown here, or written anywhere this application logs.",
                    c,
                ));
        }
        let shape = Shape::new("Check Collaborate", 680.0, body);
        let shape = if running {
            shape.foot(Button::new("health-again", "Checking...").disabled(true))
        } else {
            let state = self.state();
            shape.foot(
                Button::new("health-again", "Check again").on_click(move |_, _, cx| crate::collaborate::health(&state, cx)),
            )
        };
        shape.foot(self.close_button("Close", cx))
    }

    /// A newer release, and what this copy is allowed to do about it.
    ///
    /// The refusals are the interesting part. A copy a package manager
    /// installed is told the new version exists and told the command that
    /// fetches it, rather than being given a button that would write over
    /// files pacman owns and leave the next system upgrade to clean up after
    /// it. A plan with unsaved changes stops the install too: it replaces the
    /// running program, and work that only exists in this window would go
    /// with it.
    fn update_available(&mut self, cx: &mut Context<Self>) -> Shape {
        use crate::updates::Installed;
        let c = *cx.colours();
        let mono = cx.theme().mono.clone();
        let (found, message, working, ready, blocked) = {
            let s = self.shared.state.read(cx);
            (s.update_found.clone(), s.update_message.clone(), s.updating, s.update_ready.clone(), s.update_blocked())
        };
        let why = |text: String| div().mt(px(12.0)).text_size(px(11.0)).line_height(px(16.5)).text_color(c.ink_soft).child(text);

        let mut body = div();
        match (&found, &ready) {
            (_, Some(Installed::Downloaded { installer, .. })) => {
                body = body
                    .child(
                        hint(
                            "The installer has been downloaded and checked against the checksum published with it. \
                             Installing closes this application, which is what frees its files to be replaced, and \
                             starts the new version when it is done.",
                            c,
                        )
                        .mt(px(0.0)),
                    )
                    .child(sync_row("Installer", installer.display().to_string(), Some(c.accent), Some(mono.clone()), c));
                // Closing is no longer something to walk through a wizard
                // first: this window goes the moment the button is pressed,
                // so anything unsaved has to be said before it rather than
                // after.
                if let Some(blocked) = &blocked {
                    body = body.child(why(blocked.clone()));
                }
            }
            (Some(found), _) => {
                body = body
                    .child(sync_row("Installed", crate::identity::IDENTITY.version.to_string(), None, None, c))
                    .child(sync_row("Available", found.version.to_string(), Some(c.accent_bright), None, c));
                if let Some(artefact) = &found.artefact {
                    body = body.child(sync_row("Download", artefact.name.clone(), Some(c.accent), Some(mono.clone()), c));
                }
                body = body.child(sync_row("Release page", found.page.to_string(), Some(c.accent), Some(mono.clone()), c));
                body = match &blocked {
                    Some(blocked) => body.child(why(blocked.clone())),
                    None => body.child(hint(
                        "The download is checked against the checksum published beside it, and refused if it does not \
                         match. The current version is kept, so a new one that will not start can be put back.",
                        c,
                    )),
                };
            }
            (None, _) => {
                body = body.child(
                    hint(
                        message
                            .clone()
                            .unwrap_or_else(|| format!("Version {} is the newest there is.", crate::identity::IDENTITY.version)),
                        c,
                    )
                    .mt(px(0.0)),
                );
            }
        }
        if working {
            body = body.child(hint("Fetching and checking the new version...", c));
        } else if let Some(message) = message.clone().filter(|_| found.is_some()) {
            body = body.child(why(message));
        }

        let state = self.state();
        let ask_state = state.clone();
        let mut shape = Shape::new("Update", 500.0, body)
            .foot(
                Button::new("update-check", "Check again")
                    .disabled(working)
                    .on_click(move |_, _, cx| crate::updates::ask_in_background(&ask_state, cx)),
            )
            .spacer();
        if let Some(Installed::Downloaded { installer, sha256 }) = ready {
            let run_state = state.clone();
            shape = shape.foot(
                Button::new("update-install", "Install and restart")
                    .primary()
                    .disabled(blocked.is_some() || working)
                    .on_click(move |_, _, cx| match crate::updates::run_installer(&installer, &sha256) {
                        Ok(()) => run_state.edit(cx, |s| s.quit_requested = true),
                        // Refusing to run it is the point of checking, so say
                        // so rather than closing on a failure.
                        Err(why) => run_state.edit(cx, |s| s.update_message = Some(why)),
                    }),
            );
        } else if found.as_ref().is_some_and(|found| found.installable()) {
            let install_state = state.clone();
            shape = shape.foot(
                Button::new("update-install", "Install it")
                    .primary()
                    .disabled(blocked.is_some() || working)
                    .on_click(move |_, _, cx| crate::updates::install_in_background(&install_state, cx)),
            );
        }
        // Offered for any release that was found, including one this copy
        // will not install itself: somebody told to run a package manager
        // command is exactly the person who may want to be left alone about
        // this version and told about the next.
        if found.is_some() {
            let skip_state = state.clone();
            shape = shape.foot(
                Button::new("update-skip", "Skip this version")
                    .disabled(working)
                    .tooltip("This version is never offered again. Later versions still are.")
                    .on_click(move |_, _, cx| {
                        skip_state.edit(cx, |writer| {
                            writer.skip_the_found_version();
                            writer.dialog = None;
                        })
                    }),
            );
        }
        // What closing the dialog has always meant, said out loud. Leaving it
        // as a dismissal makes "ask me again" the one answer of the three with
        // no button, which reads as though it were not an answer at all.
        shape.foot(
            Button::new("update-close", if found.is_some() { "Not now" } else { "Close" })
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss(cx))),
        )
    }
}

// ------------------------------------------------------------- helpers

/// Flip a display choice and write it straight to the config.
///
/// These follow the planner rather than the plan, so they belong in the
/// config file, not in the saved project.
fn keep(state: &Entity<AppState>, cx: &mut App, edit: fn(&mut AppState)) {
    let settings = state.edit(cx, |s| {
        edit(s);
        s.settings()
    });
    settings.save();
}

/// Colours offered for text and fill, as palette tokens so both themes work.
const STYLE_COLOURS: [(&str, &str); 8] = [
    ("Theme default", ""),
    ("Muted", "var(--ink-soft)"),
    ("Critical", "var(--danger)"),
    ("Accent", "var(--accent)"),
    ("Warning", "var(--warning)"),
    ("Success", "var(--success)"),
    ("Ink", "var(--ink)"),
    ("Surface", "var(--surface)"),
];

/// Change one field of a category's style, dropping the entry entirely when
/// nothing is left set, so an untouched category stays absent rather than
/// holding an empty record.
fn amend(state: &Entity<AppState>, target: StyleTarget, cx: &mut App, edit: impl FnOnce(&mut TextStyle)) {
    state.edit(cx, |writer| {
        let mut style = writer.text_styles.style_of(target);
        edit(&mut style);
        if style.is_unset() {
            writer.text_styles.clear(target);
        } else {
            writer.text_styles.set(target, style);
        }
        writer.dirty = true;
    });
}

/// Read a rate the planner typed, tolerating a currency symbol and separators.
fn money(text: &str) -> Result<f64, std::num::ParseFloatError> {
    let cleaned: String = text.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    if cleaned.is_empty() {
        return Ok(0.0);
    }
    cleaned.parse::<f64>()
}

/// A custom field's name and lookup list, as the two text boxes show them.
fn custom_field_text(state: &Entity<AppState>, kind: aop_core::custom::CustomKind, number: u8, cx: &App) -> (String, String) {
    let slot = aop_core::custom::Slot::new(kind, number);
    let s = state.read(cx);
    s.project
        .custom_defs(s.custom_fields_resources)
        .get(&slot)
        .map(|field| {
            (field.title.clone(), field.lookup.iter().map(|v| v.value.clone()).collect::<Vec<_>>().join("\n"))
        })
        .unwrap_or_default()
}

/// Every write to a custom field goes through here, so the plan is only
/// touched once per edit and an emptied slot is dropped rather than kept.
fn put_custom(state: &Entity<AppState>, slot: aop_core::custom::Slot, updated: aop_core::custom::CustomField, cx: &mut App) {
    state.edit(cx, |writer| {
        writer.checkpoint_unscripted();
        let resources = writer.custom_fields_resources;
        if updated.is_in_use() {
            writer.project.custom_defs_mut(resources).insert(slot, updated);
        } else {
            writer.project.custom_defs_mut(resources).remove(&slot);
        }
        writer.dirty = true;
    });
}

/// The Custom Fields boxes typed over since the dialog opened, trimmed. A
/// field worked out by a formula is never among them.
fn typed_custom(rows: &[CustomRow], cx: &App) -> Vec<(aop_core::custom::Slot, String)> {
    rows.iter()
        .filter(|row| !row.formula)
        .filter_map(|row| {
            let value = row.value.read(cx).text().trim().to_string();
            (value != row.was.trim()).then_some((row.slot, value))
        })
        .collect()
}

/// Write one custom value. An emptied box removes the value rather than
/// keeping an empty one, so a cleared field costs nothing in the saved plan.
fn put_custom_value(values: &mut aop_core::custom::CustomValues, slot: aop_core::custom::Slot, value: String) {
    if value.is_empty() {
        values.remove(&slot);
    } else {
        values.insert(slot, value);
    }
}

/// A Custom Fields tab: each field's title beside its value, the value in a
/// box unless a formula works it out.
fn custom_table(rows: &[CustomRow], empty: &'static str, c: Colours) -> AnyElement {
    if rows.is_empty() {
        return hint(empty, c).into_any_element();
    }
    div()
        .id("custom-fields-tab")
        .max_h(px(360.0))
        .overflow_y_scroll()
        .children(rows.iter().map(|row| {
            let value: AnyElement = if row.formula {
                shown(format!("{} (worked out by its formula)", row.was), c).opacity(0.6).into_any_element()
            } else {
                grow(row.value.clone()).into_any_element()
            };
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .min_h(px(30.0))
                .child(
                    div()
                        .w(px(170.0))
                        .flex_none()
                        .text_color(c.ink_soft)
                        .child(if row.title == row.slot.default_title() {
                            row.title.clone()
                        } else {
                            format!("{} ({})", row.title, row.slot.default_title())
                        }),
                )
                .child(div().flex_1().min_w_0().child(value))
        }))
        .into_any_element()
}

/// Every spare slot, in Project's order, for the picker that adds a value
/// to a slot the Custom Fields tab does not list yet.
fn every_slot() -> Vec<aop_core::custom::Slot> {
    aop_core::custom::CustomKind::ALL
        .iter()
        .flat_map(|kind| (1..=kind.count()).map(|number| aop_core::custom::Slot::new(*kind, number)))
        .collect()
}

fn field_matches(field: Field, needle: &str) -> bool {
    needle.is_empty()
        || field.label().to_lowercase().contains(needle)
        || field.description().to_lowercase().contains(needle)
}

/// One difference as a line, with the task named once by the group above it.
///
/// Written here rather than on `Difference` because the wording belongs to
/// this dialog: the same difference reads differently in a change log, where
/// it is something that was done, and in this question, where it is
/// something somebody is being asked to accept.
fn difference_line(difference: &aop_core::compare::Difference) -> String {
    use aop_core::compare::Difference as D;
    match difference {
        D::TaskAdded { .. } => "added".to_string(),
        D::TaskRemoved { .. } => "removed".to_string(),
        D::TaskMoved { from, to, .. } => format!("moved from row {} to row {}", from + 1, to + 1),
        D::FieldChanged { field, before, after, .. } => format!("{}: {before} to {after}", field.label()),
        D::LinkAdded { kind, .. } => format!("now waits on another task ({})", kind.code()),
        D::LinkRemoved { kind, .. } => format!("no longer waits on another task ({})", kind.code()),
        D::LinkChanged { before_kind, after_kind, .. } => {
            format!("the task it waits on changed from {} to {}", before_kind.code(), after_kind.code())
        }
        D::ResourceAdded { name, .. } => format!("{name} added to the resource sheet"),
        D::ResourceRemoved { name, .. } => format!("{name} taken off the resource sheet"),
        D::ResourceChanged { field, before, after, .. } => format!("{}: {before} to {after}", field.label()),
        D::AssignmentAdded { resource_name, units, .. } => format!("{resource_name} assigned at {:.0}%", units * 100.0),
        D::AssignmentRemoved { resource_name, .. } => format!("{resource_name} taken off it"),
        D::AssignmentChanged { resource_name, before_units, after_units, .. } => {
            format!("{resource_name} from {:.0}% to {:.0}%", before_units * 100.0, after_units * 100.0)
        }
    }
}

// ---------------------------------------------------------- the old sheet

/// `.dlg-tabs`: the strip of page tabs under the title.
fn tab_strip<L: Fn(&ClickEvent, &mut Window, &mut App) + 'static>(
    id: &'static str,
    labels: &[&'static str],
    active: usize,
    mut listener: impl FnMut(usize) -> L,
    c: Colours,
) -> Div {
    div()
        .flex()
        .gap(px(3.0))
        .px(px(14.0))
        .pt(px(9.0))
        .bg(c.surface_2)
        .border_b_1()
        .border_color(c.line)
        .children(labels.iter().enumerate().map(|(index, label)| {
            let on = index == active;
            div()
                .id((id, index))
                .px(px(14.0))
                .py(px(5.0))
                .rounded_t(px(4.0))
                .border_1()
                .border_b_0()
                .text_size(px(text::BODY))
                .map(|t| {
                    if on {
                        t.bg(c.surface).border_color(c.line).text_color(c.accent_bright).mb(px(-1.0))
                    } else {
                        t.border_color(gpui::transparent_black())
                            .text_color(c.ink_soft)
                            .hover(move |s| s.bg(c.hover).text_color(c.ink))
                    }
                })
                .on_click(listener(index))
                .child(*label)
        }))
}

/// A second label inside a row, `label { style: "width: auto; margin-left: 12px" }`.
fn inline_label(label: &'static str, c: Colours) -> Div {
    div().ml(px(12.0)).flex_none().text_color(c.ink_soft).child(label)
}

/// A value shown in the shape of an input that cannot be edited: a read-only
/// field, or one the old form disabled.
fn shown(value: impl Into<SharedString>, c: Colours) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h(px(25.0))
        .flex()
        .items_center()
        .px(px(6.0))
        .bg(c.surface_2)
        .border_1()
        .border_color(c.line)
        .rounded(px(crate::theme::metrics::RADIUS))
        .text_color(c.ink_soft)
        .overflow_hidden()
        .whitespace_nowrap()
        .child(value.into())
}

/// `.unit`: the trailing unit beside a number box.
fn unit(value: String, c: Colours) -> Div {
    div().text_size(px(11.0)).text_color(c.ink_soft).child(value)
}

/// `.sep`.
fn sep(c: Colours) -> Div {
    div().h(px(1.0)).my(px(14.0)).bg(c.grid_line)
}

/// `.dlg-sub`.
fn sub(value: &'static str, c: Colours) -> Div {
    div().mb(px(8.0)).text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(c.ink).child(value)
}

/// The section headings the old dialogs wrote as `h3`.
fn heading(value: &'static str, c: Colours) -> Div {
    div().mt(px(18.0)).mb(px(8.0)).text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(c.ink).child(value)
}

/// `.bs-field`: a small label above its control.
fn labelled(label: &'static str, control: impl IntoElement, c: Colours) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .mb(px(12.0))
        .child(div().text_size(px(11.0)).text_color(c.ink_soft).child(label))
        .child(control)
}

/// `.info-grid`: a key column 180 wide and the values beside it.
fn info_grid(pairs: Vec<(&'static str, String)>, c: Colours) -> Div {
    div().flex().flex_col().gap(px(9.0)).text_size(px(12.0)).children(pairs.into_iter().map(|(key, value)| {
        div()
            .flex()
            .gap(px(18.0))
            .child(div().w(px(180.0)).flex_none().text_color(c.ink_soft).child(key))
            .child(div().flex_1().min_w_0().child(value))
    }))
}

/// `.info-alert`: something to read before going on, with a warning mark.
fn alert(value: impl Into<SharedString>, c: Colours, cx: &App) -> Div {
    div()
        .flex()
        .gap(px(12.0))
        .items_start()
        .px(px(14.0))
        .py(px(11.0))
        .mt(px(10.0))
        .rounded(px(5.0))
        .bg(c.surface_2)
        .border_1()
        .border_color(c.line)
        .child(crate::icons::icon("warning", 18.0, cx).text_color(c.danger).flex_none())
        .child(div().flex_1().min_w_0().line_height(px(18.0)).child(value.into()))
}

/// `.sync-drift`: a warning inside a collaborating dialog.
fn drift(value: impl Into<SharedString>, c: Colours, cx: &App) -> Div {
    div()
        .flex()
        .gap(px(10.0))
        .items_start()
        .mt(px(12.0))
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(5.0))
        .bg(c.surface_3)
        .border_1()
        .border_color(c.warn)
        .text_size(px(12.0))
        .child(crate::icons::icon("warning", 16.0, cx).text_color(c.warn).flex_none())
        .child(div().flex_1().min_w_0().line_height(px(18.0)).child(value.into()))
}

/// A radio button row: the round mark of a choice of one, as Project's
/// dialogs use for "Entire project" and "Selected tasks".
fn radio(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    pick: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> gpui::Stateful<Div> {
    let c = *cx.colours();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(7.0))
        .py(px(3.0))
        .cursor_pointer()
        .on_click(move |_, window, cx| pick(window, cx))
        .child(
            div()
                .size(px(12.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(if on { c.accent } else { c.ink_faint })
                .when(on, |d| d.child(div().size(px(6.0)).rounded_full().bg(c.accent))),
        )
        .child(div().min_w_0().text_size(px(text::BODY)).child(label.into()))
}

/// `.dlg-list`: a short bordered list, alternate rows shaded.
fn list_box(rows: Vec<Div>, c: Colours) -> gpui::Stateful<Div> {
    div()
        .id("dlg-list")
        .mt(px(8.0))
        .max_h(px(150.0))
        .overflow_y_scroll()
        .border_1()
        .border_color(c.grid_line)
        .rounded(px(3.0))
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            row.flex()
                .items_center()
                .gap(px(10.0))
                .px(px(9.0))
                .py(px(4.0))
                .text_size(px(12.0))
                .when(index % 2 == 1, |r| r.bg(c.hover))
        }))
}

/// `.recent-row`: a glyph and a name, the rows of the Open page.
fn recent_row(id: impl Into<gpui::ElementId>, glyph: &'static str, name: String, c: Colours, cx: &App) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.0))
        .h(px(36.0))
        .px(px(10.0))
        .rounded(px(4.0))
        .hover(move |s| s.bg(c.hover))
        .child(crate::icons::icon(glyph, 20.0, cx).text_color(c.accent).flex_none())
        .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_size(px(13.0)).child(name))
}

/// One cell of an `.assign-table`, a fixed width or a share of the rest.
fn cell(width: Option<f32>, c: Colours) -> Div {
    let cell = div().px(px(7.0)).py(px(4.0)).border_r_1().border_b_1().border_color(c.grid_line).overflow_hidden();
    match width {
        Some(width) => cell.w(px(width)).flex_none(),
        None => cell.flex_1().min_w_0(),
    }
}

/// `.assign-table`: a heading row, then the rows given, each a flex of cells
/// made with the same widths.
fn table(columns: &[(&'static str, Option<f32>)], rows: Vec<AnyElement>, c: Colours) -> Div {
    div()
        .flex()
        .flex_col()
        .border_t_1()
        .border_l_1()
        .border_color(c.grid_line)
        .text_size(px(12.0))
        .child(
            div()
                .flex()
                .bg(c.grid_header)
                .text_color(c.ink_soft)
                .children(columns.iter().map(|(label, width)| cell(*width, c).child(*label))),
        )
        .children(rows)
}

/// Rows of plain text for `table`.
fn plain_rows<const N: usize>(rows: Vec<[String; N]>, columns: &[(&'static str, Option<f32>); N], c: Colours) -> Vec<AnyElement> {
    rows.into_iter()
        .map(|row| {
            div()
                .flex()
                .children(row.into_iter().zip(columns.iter()).map(|(value, (_, width))| cell(*width, c).child(value)))
                .into_any_element()
        })
        .collect()
}

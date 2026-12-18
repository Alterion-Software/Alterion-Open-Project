//! Named tables and views: More Tables, Table Definition, More Views and
//! View Definition, and the View tab's Tables menu.
//!
//! Owned by the tables work (Package 1 in `docs/MSP-PARITY.md`), which also
//! owns `aop_core::tables`, where what the planner defines is kept and where
//! Project's built-in tables are listed. The ribbon takes the Tables menu's
//! rows from here, so the built-in tables can be listed without the ribbon
//! changing.
//!
//! Applying a table is a view setting, like widening a column: it changes
//! the columns on screen and nothing in the plan, so it is not logged. Saving
//! or deleting a table or view definition is an edit to the plan, undone by
//! Undo and written in the change log, the way a saved filter is.

use gpui::{AnyElement, App, Context, Entity, FocusHandle, Global, SharedString, Window, div, prelude::*, px};

use aop_core::Field;
use aop_core::tables::{ColumnAlign, TableColumn, TableDefinition, ViewDefinition};

use crate::controls::{Button, Checkbox, Choice, MenuOption, Select, TextInput};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::filters::{
    BUILT_IN_GROUPS, BuiltIn, FilterKind, Params, ResourceFilter, ResourceFilterApplied, ResourceGroup, built_in_group,
};
use crate::state::{AppState, ColumnKey, ColumnSpec, Dialog, Edit, ViewKind};
use crate::taskfields::TaskField;
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

// ------------------------------------------------------------ fields by name

/// The name a table stores a column's field under: `Field`'s variant name,
/// or the app's script name for the fields only the app knows. The two never
/// overlap, which the macro vocabulary already relies on.
pub fn column_name(key: ColumnKey) -> String {
    match key {
        ColumnKey::Core(field) => format!("{field:?}"),
        ColumnKey::Task(field) => field.script_name(),
    }
}

/// The column a stored name means. A variant name first, then a script name,
/// then a field's label, so a table typed by hand still finds its fields.
pub fn column_key(name: &str) -> Option<ColumnKey> {
    let name = name.trim();
    Field::ALL
        .into_iter()
        .find(|field| format!("{field:?}").eq_ignore_ascii_case(name))
        .map(ColumnKey::Core)
        .or_else(|| TaskField::from_script_name(name).map(ColumnKey::Task))
        .or_else(|| Field::named(name).filter(|field| *field != Field::TaskPriority).map(ColumnKey::Core))
}

/// A table's columns as the grid draws them. A column naming a field this
/// build does not know is left out rather than drawn empty.
pub fn table_columns(table: &TableDefinition) -> Vec<ColumnSpec> {
    table
        .columns
        .iter()
        .filter_map(|column| {
            let mut spec = ColumnSpec::of(column_key(&column.field)?);
            if column.width > 0.0 {
                spec.width = f64::from(column.width);
            }
            if !column.title.trim().is_empty() {
                spec.extra.title = Some(column.title.clone());
            }
            // Unset leaves the field's own alignment, as Field Settings does.
            if let Some(align) = column.align_data {
                spec.extra.data_align = Some(engine_align(align));
            }
            if let Some(align) = column.align_title {
                spec.extra.title_align = Some(engine_align(align));
            }
            Some(spec)
        })
        .collect()
}

/// The table as the columns on screen describe it, for Save Fields as a New
/// Table and for telling which table is applied.
fn columns_as_table(name: &str, columns: &[ColumnSpec]) -> TableDefinition {
    TableDefinition::new(
        name,
        false,
        columns
            .iter()
            .map(|spec| TableColumn {
                align_data: spec.extra.data_align.map(table_align),
                align_title: spec.extra.title_align.map(table_align),
                ..TableColumn::new(column_name(spec.key), spec.extra.title.clone().unwrap_or_default(), spec.width as f32)
            })
            .collect(),
    )
}

/// A table column's alignment as the grid's Field Settings hold it.
fn engine_align(align: ColumnAlign) -> aop_core::Align {
    match align {
        ColumnAlign::Left => aop_core::Align::Left,
        ColumnAlign::Center => aop_core::Align::Centre,
        ColumnAlign::Right => aop_core::Align::Right,
    }
}

/// The grid's alignment as a table column stores it.
fn table_align(align: aop_core::Align) -> ColumnAlign {
    match align {
        aop_core::Align::Left => ColumnAlign::Left,
        aop_core::Align::Centre => ColumnAlign::Center,
        aop_core::Align::Right => ColumnAlign::Right,
    }
}

/// The resource fields a resource table can show, by Project's names. The
/// Resource Sheet reads them (Package 4).
const RESOURCE_FIELDS: [&str; 26] = [
    "Indicators",
    "Resource Name",
    "Type",
    "Material Label",
    "Initials",
    "Group",
    "Max. Units",
    "Peak",
    "Std. Rate",
    "Ovt. Rate",
    "Cost/Use",
    "Accrue At",
    "Base Calendar",
    "Code",
    "Cost",
    "Baseline Cost",
    "Cost Variance",
    "Actual Cost",
    "Remaining Cost",
    "Work",
    "Overtime Work",
    "Baseline Work",
    "Work Variance",
    "Actual Work",
    "Remaining Work",
    "Hyperlink",
];

// ------------------------------------------------------------ state glue

/// The resource table applied to the resource views: Entry until another is
/// applied. Its name is the view option the Resource Sheet's Format menu
/// sets too (`view_format::ViewOptions::resource_table`), so the Tables menu,
/// More Tables and the Format menu all change the one setting, and it is
/// saved with the plan's other view settings.
pub fn applied_resource_table(project: &aop_core::Project) -> TableDefinition {
    let name = crate::views::view_format::options().resource_table;
    let name = if name.trim().is_empty() { "Entry".to_string() } else { name };
    project
        .tables
        .table(&name, true)
        .or_else(|| project.tables.table("Entry", true))
        .unwrap_or_else(|| TableDefinition::new("Entry", true, Vec::new()))
}

/// Show a resource table in the resource views, redrawing them.
fn apply_resource_table(state: &Entity<AppState>, name: &str, cx: &mut App) {
    let name = name.to_string();
    crate::views::view_format::update_options(state, cx, |o| o.resource_table = name);
}

/// What Table Definition opens on: the table being edited, whether it is a
/// new one, and whether it is the one on screen (so saving it shows it).
struct TableDraft {
    table: TableDefinition,
    original: Option<String>,
    on_screen: bool,
}

impl Global for TableDraft {}

/// What View Definition opens on.
struct ViewDraft {
    view: ViewDefinition,
    original: Option<String>,
    combination: bool,
}

impl Global for ViewDraft {}

impl AppState {
    /// Show a task table's columns. Not an edit to the plan.
    pub fn apply_table(&mut self, name: &str) {
        let Some(table) = self.project.tables.table(name, false) else {
            return;
        };
        let columns = table_columns(&table);
        if columns.is_empty() {
            return;
        }
        self.columns = columns;
        self.table_pane_width = self.grid_width();
        self.lock_first_column = table.lock_first_column;
        self.status = format!("Table: {}", table.name);
    }

    /// The task table whose columns are on screen, if they are one.
    pub fn current_table(&self) -> Option<String> {
        let shown: Vec<String> = self.columns.iter().map(|c| column_name(c.key)).collect();
        self.project.tables.all_tables(false).into_iter().find_map(|table| {
            let fields: Vec<String> =
                table.columns.iter().filter_map(|c| column_key(&c.field)).map(column_name).collect();
            (fields == shown).then_some(table.name)
        })
    }

    /// Keep a table definition in the plan, replacing the one it was opened
    /// from when it is renamed.
    pub fn save_table_definition(&mut self, table: TableDefinition, original: Option<&str>) {
        let name = table.name.clone();
        self.checkpoint_unscripted();
        if let Some(old) = original.filter(|old| !old.eq_ignore_ascii_case(&name)) {
            self.project.tables.delete_table(old, table.for_resources);
        }
        let locked = table.lock_first_column;
        let showing = !table.for_resources && self.current_table().is_some_and(|shown| shown.eq_ignore_ascii_case(&name));
        self.project.tables.save_table(table);
        if showing {
            self.lock_first_column = locked;
        }
        self.status = format!("Table \"{name}\" saved");
    }

    pub fn delete_table_definition(&mut self, name: &str, for_resources: bool) {
        if !self.project.tables.tables.iter().any(|t| t.for_resources == for_resources && t.name == name) {
            return;
        }
        self.checkpoint_unscripted();
        self.project.tables.delete_table(name, for_resources);
        self.status = format!("Table \"{name}\" deleted");
    }

    pub fn save_view_definition(&mut self, view: ViewDefinition, original: Option<&str>) {
        let name = view.name.clone();
        self.checkpoint_unscripted();
        if let Some(old) = original.filter(|old| !old.eq_ignore_ascii_case(&name)) {
            self.project.tables.delete_view(old);
        }
        self.project.tables.save_view(view);
        self.status = format!("View \"{name}\" saved");
    }

    pub fn delete_view_definition(&mut self, name: &str) {
        if !self.project.tables.views.iter().any(|v| v.name == name) {
            return;
        }
        self.checkpoint_unscripted();
        self.project.tables.delete_view(name);
        self.status = format!("View \"{name}\" deleted");
    }

    /// Show a view by name: a defined one with its screen, table, filter and
    /// group, or a built-in one. A combination shows its top view here; the
    /// split pane reads the definition's `details` for the bottom one.
    pub fn apply_view(&mut self, name: &str) {
        self.apply_view_within(name, 0);
    }

    /// `apply_view`, `depth` views deep in combinations naming other
    /// defined views, which stops a combination naming itself through
    /// another from going round for ever.
    fn apply_view_within(&mut self, name: &str, depth: usize) {
        let Some(view) = self.project.tables.views.iter().find(|v| v.name.eq_ignore_ascii_case(name)).cloned() else {
            if let Some(kind) = view_kind(name) {
                self.view = kind;
            }
            return;
        };
        if let Some(bottom) = view.details.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            // A combination: its primary view, built in or defined, with the
            // view named for the Details pane below it. A defined view in
            // the pane is drawn on its screen.
            if depth < 4 && !view.screen.eq_ignore_ascii_case(&view.name) {
                self.apply_view_within(&view.screen, depth + 1);
            }
            let screen = self
                .project
                .tables
                .views
                .iter()
                .find(|v| v.name.eq_ignore_ascii_case(bottom))
                .map_or_else(|| bottom.to_string(), |v| v.screen.clone());
            self.status = if crate::views::forms::show_below(&screen) {
                format!("View: {}", view.name)
            } else {
                format!("View: {} (the Details pane shows the forms and the Leveling Gantt, not {bottom})", view.name)
            };
            return;
        }
        if let Some(kind) = view_kind(&view.screen) {
            self.view = kind;
        }
        if is_resource_view(self.view) {
            // A resource view's table, filter and group are the resource
            // ones, which the resource views keep apart from the task table.
            if !view.table.is_empty() {
                let table = view.table.clone();
                crate::views::view_format::change_options(|o| o.resource_table = table);
            }
            let filter = named_resource_filter(&view.filter, view.highlight_filter);
            let group = ResourceGroup::named(&view.group).unwrap_or_default();
            crate::filters::change_resource_view(|v| {
                v.filter = filter;
                v.group = group;
            });
        } else {
            if !view.table.is_empty() {
                self.apply_table(&view.table);
            }
            self.apply_named_filter_as(&view.filter, view.highlight_filter);
            self.apply_named_group(&view.group);
        }
        self.status = format!("View: {}", view.name);
    }

    /// Apply a filter by its name, built in or defined, highlighting rather
    /// than hiding when `highlight` (a view definition's Highlight filter
    /// box). Empty or All Tasks clears the filter. A built-in that asks a
    /// question applies with no answer, which shows everything it would ask
    /// about.
    pub fn apply_named_filter_as(&mut self, name: &str, highlight: bool) {
        let name = name.trim();
        if name.is_empty() {
            self.clear_filters();
            return;
        }
        if let Some(def) = self.project.filters.iter().find(|f| f.name.eq_ignore_ascii_case(name)).cloned() {
            self.apply_filter(FilterKind::Custom(def), highlight);
        } else if let Some(which) =
            BuiltIn::ALL.into_iter().find(|b| b.label().trim_end_matches("...").eq_ignore_ascii_case(name))
        {
            self.apply_filter(FilterKind::BuiltIn(which, Params::default()), highlight);
        }
    }

    pub fn apply_named_group(&mut self, name: &str) {
        let name = name.trim();
        if let Some(group) = self.project.groups.iter().find(|g| g.name.eq_ignore_ascii_case(name)).cloned() {
            self.apply_group(&group.name, Some(group.spec));
        } else if let Some((label, spec)) = BUILT_IN_GROUPS
            .iter()
            .position(|(label, _)| label.eq_ignore_ascii_case(name))
            .and_then(built_in_group)
        {
            self.apply_group(label, spec);
        } else {
            self.apply_group("No Group", None);
        }
    }
}

// ------------------------------------------------------------ views by name

/// The views More Views lists, in Project's order (by name).
const VIEWS: [ViewKind; 21] = [
    ViewKind::BarRollup,
    ViewKind::CalendarView,
    ViewKind::DescriptiveNetwork,
    ViewKind::DetailGantt,
    ViewKind::GanttChart,
    ViewKind::LevelingGantt,
    ViewKind::MilestoneRollup,
    ViewKind::MultipleBaselinesGantt,
    ViewKind::NetworkDiagram,
    ViewKind::RelationshipDiagram,
    ViewKind::ResourceAllocation,
    ViewKind::ResourceForm,
    ViewKind::ResourceGraph,
    ViewKind::ResourceSheet,
    ViewKind::ResourceUsage,
    ViewKind::TaskEntry,
    ViewKind::TaskForm,
    ViewKind::TaskSheet,
    ViewKind::TaskUsage,
    ViewKind::TeamPlanner,
    ViewKind::TrackingGantt,
];

/// The resource filter a view definition names, ready to apply. Empty and
/// All Resources are no filter, and so is a filter that asks a question,
/// which with no answer would show everything it asks about.
fn named_resource_filter(name: &str, highlight: bool) -> Option<ResourceFilterApplied> {
    let which = ResourceFilter::ALL.into_iter().find(|f| f.name().eq_ignore_ascii_case(name.trim()))?;
    (which != ResourceFilter::AllResources && !which.asks()).then(|| ResourceFilterApplied {
        which,
        highlight,
        ..Default::default()
    })
}

pub(crate) fn view_kind(name: &str) -> Option<ViewKind> {
    VIEWS.into_iter().find(|kind| kind.label().eq_ignore_ascii_case(name.trim()))
}

/// Whether a view shows resources rather than tasks, so a table for it is a
/// resource table.
fn is_resource_view(kind: ViewKind) -> bool {
    matches!(
        kind,
        ViewKind::ResourceSheet
            | ViewKind::ResourceUsage
            | ViewKind::ResourceForm
            | ViewKind::ResourceGraph
            | ViewKind::ResourceAllocation
            | ViewKind::TeamPlanner
    )
}

// ------------------------------------------------------------ Tables menu

/// The rows of the View tab's Tables menu: the built-in tables Project lists
/// there, Reset to Default, Save Fields as a New Table and More Tables.
///
/// Over a resource view the menu lists Project's resource tables instead,
/// as Project's does, and picking one shows it in the resource views.
pub fn tables_menu() -> Vec<MenuOption> {
    let names: &[&str] = if is_resource_view(crate::views::forms::shown_view()) {
        &["Cost", "Entry", "Hyperlink", "Summary", "Usage", "Work"]
    } else {
        &["Cost", "Entry", "Hyperlink", "Schedule", "Summary", "Tracking", "Usage", "Variance", "Work"]
    };
    let mut rows: Vec<MenuOption> = names.iter().map(|name| MenuOption::new("tables", name, name)).collect();
    rows.push(MenuOption::separator());
    rows.push(MenuOption::new("tables", "Reset to Default", "reset"));
    rows.push(MenuOption::new("tables", "Save Fields as a New Table...", "save"));
    rows.push(MenuOption::new("tables", "More Tables...", "more"));
    rows
}

/// Act on a row of the Tables menu.
pub fn pick_table(state: &Entity<AppState>, value: &str, cx: &mut App) {
    if is_resource_view(state.read(cx).view) {
        match value {
            "more" => state.edit(cx, |s| s.dialog = Some(Dialog::Tables)),
            "reset" => apply_resource_table(state, "", cx),
            "save" => {
                let table = TableDefinition { name: "Table 1".into(), ..applied_resource_table(&state.read(cx).project) };
                cx.set_global(TableDraft { table, original: None, on_screen: true });
                state.edit(cx, |s| s.dialog = Some(Dialog::TableDefinition));
            }
            name => apply_resource_table(state, name, cx),
        }
        return;
    }
    match value {
        "more" => state.edit(cx, |s| s.dialog = Some(Dialog::Tables)),
        "reset" => state.edit(cx, |s| s.reset_columns()),
        "save" => {
            let table = columns_as_table("Table 1", &state.read(cx).columns);
            cx.set_global(TableDraft { table, original: None, on_screen: true });
            state.edit(cx, |s| s.dialog = Some(Dialog::TableDefinition));
        }
        name => state.edit(cx, |s| s.apply_table(name)),
    }
}

// ------------------------------------------------------------ list helpers

fn input(text: impl Into<String>, cx: &mut App) -> Entity<TextInput> {
    let text = text.into();
    cx.new(|cx| {
        let mut input = TextInput::new("", cx);
        input.set_text(text, cx);
        input
    })
}

fn list_row(id: impl Into<gpui::ElementId>, caption: String, picked: bool, cx: &App, on: impl Fn(&mut App) + 'static) -> AnyElement {
    let c = *cx.colours();
    div()
        .id(id)
        .h(px(24.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .rounded(px(3.0))
        .when(picked, |r| r.bg(c.selection))
        .when(!picked, |r| r.hover(move |s| s.bg(c.hover)))
        .on_click(move |_, _, cx| on(cx))
        .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(caption))
        .into_any_element()
}

fn list_box(id: &'static str, rows: Vec<AnyElement>, cx: &App) -> AnyElement {
    let c = *cx.colours();
    div()
        .id(id)
        .h(px(260.0))
        .overflow_y_scroll()
        .border_1()
        .border_color(c.line)
        .rounded(px(4.0))
        .p(px(3.0))
        .children(rows)
        .into_any_element()
}

fn button(id: &'static str, label: &'static str, on: impl Fn(&mut App) + 'static) -> AnyElement {
    Button::new(id, label).on_click(move |_, _, cx| on(cx)).into_any_element()
}

// ------------------------------------------------------------ More Tables

/// More Tables: every built-in and defined table for tasks or resources, to
/// apply, define, edit, copy or delete.
pub struct TablesDialog {
    shared: Shared,
    focus: FocusHandle,
    resources: bool,
    picked: Option<String>,
}

impl TablesDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let s = shared.state.read(cx);
        let resources = is_resource_view(s.view);
        let picked = if resources {
            Some(applied_resource_table(&s.project).name)
        } else {
            s.current_table()
        };
        Self { shared: shared.clone(), focus, resources, picked }
    }

    /// Open Table Definition on the picked table, a copy of it, or a new one.
    fn define(&self, mode: Define, cx: &mut App) {
        let s = self.shared.state.read(cx);
        let picked = self.picked.as_ref().and_then(|name| s.project.tables.table(name, self.resources));
        let draft = match (mode, picked) {
            (Define::New, _) | (_, None) => TableDraft {
                table: TableDefinition::new(
                    "Table 1",
                    self.resources,
                    vec![TableColumn::new(if self.resources { "Resource Name" } else { "Name" }, "", 0.0)],
                ),
                original: None,
                on_screen: false,
            },
            (Define::Copy, Some(table)) => TableDraft {
                table: TableDefinition { name: format!("Copy of {}", table.name), ..table },
                original: None,
                on_screen: false,
            },
            (Define::Edit, Some(table)) => {
                let on_screen = if self.resources {
                    applied_resource_table(&s.project).name.eq_ignore_ascii_case(&table.name)
                } else {
                    s.current_table().as_deref() == Some(table.name.as_str())
                };
                TableDraft { original: Some(table.name.clone()), table, on_screen }
            }
        };
        cx.set_global(draft);
        self.shared.state.edit(cx, |s| s.dialog = Some(Dialog::TableDefinition));
    }
}

#[derive(Clone, Copy)]
enum Define {
    New,
    Edit,
    Copy,
}

impl Render for TablesDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();
        let tables = state.read(cx).project.tables.all_tables(self.resources);
        let own: Vec<String> =
            state.read(cx).project.tables.tables.iter().filter(|t| t.for_resources == self.resources).map(|t| t.name.clone()).collect();

        let rows: Vec<AnyElement> = tables
            .iter()
            .enumerate()
            .map(|(i, table)| {
                let name = table.name.clone();
                let pick = this.clone();
                let caption = if own.contains(&name) && aop_core::tables::is_built_in(&name, self.resources) {
                    format!("{name} (changed)")
                } else {
                    name.clone()
                };
                list_row(("tbl", i), caption, self.picked.as_deref() == Some(name.as_str()), cx, move |cx| {
                    let name = name.clone();
                    let _ = pick.update(cx, |t, cx| {
                        t.picked = Some(name);
                        cx.notify();
                    });
                })
            })
            .collect();

        let side = |resources: bool, label: &'static str, id: &'static str| {
            let flip = this.clone();
            Checkbox::new(id, self.resources == resources).label(label).on_toggle(move |_, _, cx| {
                let _ = flip.update(cx, |t, cx| {
                    t.resources = resources;
                    t.picked = None;
                    cx.notify();
                });
            })
        };
        let picked_own = self.picked.as_ref().is_some_and(|name| own.contains(name));
        let (new, edit, copy, delete) = (this.clone(), this.clone(), this.clone(), this.clone());
        let organizer = state.clone();
        let side_buttons = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w(px(110.0))
            .child(button("tbl-new", "New...", move |cx| {
                let _ = new.update(cx, |t, cx| t.define(Define::New, cx));
            }))
            .child(button("tbl-edit", "Edit...", move |cx| {
                let _ = edit.update(cx, |t, cx| t.define(Define::Edit, cx));
            }))
            .child(button("tbl-copy", "Copy...", move |cx| {
                let _ = copy.update(cx, |t, cx| t.define(Define::Copy, cx));
            }))
            .child(
                Button::new("tbl-delete", "Delete")
                    .disabled(!picked_own)
                    .tooltip("Delete the plan's own table; a changed built-in table goes back to Project's")
                    .on_click(move |_, _, cx| {
                        let _ = delete.update(cx, |t, cx| {
                            if let Some(name) = t.picked.clone() {
                                let resources = t.resources;
                                t.shared.state.edit(cx, |s| s.delete_table_definition(&name, resources));
                            }
                            cx.notify();
                        });
                    }),
            )
            .child(button("tbl-organizer", "Organizer...", move |cx| {
                organizer.edit(cx, |s| s.dialog = Some(Dialog::Organizer));
            }));

        let body = div()
            .child(div().flex().gap(px(16.0)).mb(px(8.0)).child(side(false, "Task", "tbl-task")).child(side(true, "Resource", "tbl-resource")))
            .child(div().flex().gap(px(10.0)).child(div().flex_1().child(list_box("tbl-list", rows, cx))).child(side_buttons));

        let applying = this.clone();
        let closing = state.clone();
        let foot = vec![
            Button::new("tbl-apply", "Apply")
                .primary()
                .disabled(self.picked.is_none())
                .on_click(move |_, _, cx| {
                    let _ = applying.update(cx, |t, cx| {
                        let Some(name) = t.picked.clone() else {
                            return;
                        };
                        if t.resources {
                            apply_resource_table(&t.shared.state, &name, cx);
                            t.shared.state.edit(cx, |s| s.dialog = None);
                        } else {
                            t.shared.state.edit(cx, |s| {
                                s.apply_table(&name);
                                s.dialog = None;
                            });
                        }
                    });
                })
                .into_any_element(),
            Button::new("dlg-close", "Close")
                .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
                .into_any_element(),
        ];
        frame("More Tables", 480.0, &self.focus, body, foot, &state, cx)
    }
}

// ------------------------------------------------------------ Table Definition

/// One row of the definition's column list.
struct ColumnRow {
    field: String,
    title: Entity<TextInput>,
    width: Entity<TextInput>,
    align_data: Option<ColumnAlign>,
    align_title: Option<ColumnAlign>,
    wrap_header: bool,
}

impl ColumnRow {
    /// A row for a new column showing `field`.
    fn fresh(field: &str, cx: &mut App) -> Self {
        ColumnRow {
            field: field.to_string(),
            title: input("", cx),
            width: input("", cx),
            align_data: None,
            align_title: None,
            wrap_header: true,
        }
    }
}

/// The choices of an Align list: the field's own alignment, then the three.
fn align_choices(unset: &'static str) -> Vec<Choice> {
    std::iter::once(Choice::new("", unset))
        .chain(ColumnAlign::ORDER.iter().map(|align| Choice::plain(align.label())))
        .collect()
}

/// Table Definition: the table's name and its columns, each with a field, a
/// title and a width, in order.
pub struct TableDefinitionDialog {
    shared: Shared,
    focus: FocusHandle,
    name: Entity<TextInput>,
    for_resources: bool,
    original: Option<String>,
    on_screen: bool,
    rows: Vec<ColumnRow>,
    lock_first_column: bool,
    picked: usize,
    problem: Option<String>,
}

impl TableDefinitionDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let draft = cx.try_global::<TableDraft>().map(|d| (d.table.clone(), d.original.clone(), d.on_screen));
        let (table, original, on_screen) = draft.unwrap_or_else(|| {
            let s = shared.state.read(cx);
            (columns_as_table("Table 1", &s.columns), None, false)
        });
        let rows = table
            .columns
            .iter()
            .map(|column| ColumnRow {
                field: column.field.clone(),
                title: input(column.title.clone(), cx),
                width: input(if column.width > 0.0 { format!("{:.0}", column.width) } else { String::new() }, cx),
                align_data: column.align_data,
                align_title: column.align_title,
                wrap_header: column.wrap_header,
            })
            .collect();
        Self {
            shared: shared.clone(),
            focus,
            name: input(table.name.clone(), cx),
            for_resources: table.for_resources,
            original,
            on_screen,
            rows,
            lock_first_column: table.lock_first_column,
            picked: 0,
            problem: None,
        }
    }

    fn field_choices(&self, cx: &App) -> Vec<Choice> {
        if self.for_resources {
            return RESOURCE_FIELDS.iter().map(|name| Choice::plain(*name)).collect();
        }
        let project = &self.shared.state.read(cx).project;
        Field::ALL
            .into_iter()
            .map(|field| Choice::new(format!("{field:?}"), field.label()))
            .chain(TaskField::every().into_iter().map(|field| Choice::new(field.script_name(), field.label(project))))
            .collect()
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.problem = Some("A table needs a name.".into());
            cx.notify();
            return;
        }
        let mut columns = Vec::new();
        for row in &self.rows {
            let typed = row.width.read(cx).text().trim().to_string();
            let width = if typed.is_empty() {
                0.0
            } else {
                match typed.parse::<f32>() {
                    Ok(width) if width > 0.0 => width,
                    _ => {
                        self.problem = Some(format!("\u{201c}{typed}\u{201d} is not a width."));
                        cx.notify();
                        return;
                    }
                }
            };
            columns.push(TableColumn {
                align_data: row.align_data,
                align_title: row.align_title,
                wrap_header: row.wrap_header,
                ..TableColumn::new(row.field.clone(), row.title.read(cx).text().trim().to_string(), width)
            });
        }
        if columns.is_empty() {
            self.problem = Some("A table needs at least one column.".into());
            cx.notify();
            return;
        }
        let table = TableDefinition {
            lock_first_column: self.lock_first_column,
            ..TableDefinition::new(name.clone(), self.for_resources, columns)
        };
        let original = self.original.clone();
        let show = self.on_screen;
        let resources = self.for_resources;
        self.shared.state.edit(cx, |s| {
            s.save_table_definition(table, original.as_deref());
            if show && resources {
                crate::views::view_format::change_options(|o| o.resource_table = name);
            } else if show {
                s.apply_table(&name);
            }
            s.dialog = Some(Dialog::Tables);
        });
    }

    fn move_row(&mut self, delta: isize, cx: &mut Context<Self>) {
        let to = self.picked as isize + delta;
        if to >= 0 && (to as usize) < self.rows.len() {
            self.rows.swap(self.picked, to as usize);
            self.picked = to as usize;
        }
        cx.notify();
    }
}

impl Render for TableDefinitionDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();
        let choices = self.field_choices(cx);

        let heading = div()
            .flex()
            .gap(px(6.0))
            .text_size(px(10.0))
            .text_color(c.ink_faint)
            .child(div().w(px(220.0)).child("FIELD NAME"))
            .child(div().w(px(96.0)).child("ALIGN DATA"))
            .child(div().w(px(60.0)).child("WIDTH"))
            .child(div().flex_1().child("TITLE"))
            .child(div().w(px(96.0)).child("ALIGN TITLE"))
            .child(div().w(px(56.0)).child("WRAP"));
        let rows = self.rows.iter().enumerate().map(|(i, row)| {
            let (picker, chooser) = (this.clone(), this.clone());
            let (data_aligner, title_aligner, wrapper) = (this.clone(), this.clone(), this.clone());
            let align_value = |align: Option<ColumnAlign>| align.map_or(String::new(), |a| a.label().to_string());
            div()
                .id(("tdef-row", i))
                .flex()
                .items_center()
                .gap(px(6.0))
                .p(px(2.0))
                .rounded(px(3.0))
                .when(i == self.picked, |r| r.bg(c.selection))
                .on_click(move |_, _, cx| {
                    let _ = picker.update(cx, |t, cx| {
                        t.picked = i;
                        cx.notify();
                    });
                })
                .child(div().w(px(220.0)).child(Select::new(("tdef-field", i), row.field.clone(), choices.clone()).on_change(
                    move |value, _, cx| {
                        let value = value.to_string();
                        let _ = chooser.update(cx, |t, cx| {
                            if let Some(row) = t.rows.get_mut(i) {
                                row.field = value;
                            }
                            t.picked = i;
                            cx.notify();
                        });
                    },
                )))
                .child(div().w(px(96.0)).child(
                    Select::new(("tdef-align-data", i), align_value(row.align_data), align_choices("Field's own")).on_change(
                        move |value, _, cx| {
                            let align = ColumnAlign::named(value);
                            let _ = data_aligner.update(cx, |t, cx| {
                                if let Some(row) = t.rows.get_mut(i) {
                                    row.align_data = align;
                                }
                                cx.notify();
                            });
                        },
                    ),
                ))
                .child(div().w(px(60.0)).child(row.width.clone()))
                .child(div().flex_1().min_w_0().child(row.title.clone()))
                .child(div().w(px(96.0)).child(
                    Select::new(("tdef-align-title", i), align_value(row.align_title), align_choices("Center")).on_change(
                        move |value, _, cx| {
                            let align = ColumnAlign::named(value);
                            let _ = title_aligner.update(cx, |t, cx| {
                                if let Some(row) = t.rows.get_mut(i) {
                                    row.align_title = align;
                                }
                                cx.notify();
                            });
                        },
                    ),
                ))
                .child(div().w(px(56.0)).child(Checkbox::new(("tdef-wrap", i), row.wrap_header).on_toggle(
                    move |on, _, cx| {
                        let _ = wrapper.update(cx, |t, cx| {
                            if let Some(row) = t.rows.get_mut(i) {
                                row.wrap_header = on;
                            }
                            cx.notify();
                        });
                    },
                )))
        });

        let (adding, removing, up, down) = (this.clone(), this.clone(), this.clone(), this.clone());
        let for_resources = self.for_resources;
        let row_buttons = div()
            .flex()
            .gap(px(6.0))
            .mt(px(6.0))
            .child(button("tdef-insert", "Insert Row", move |cx| {
                let _ = adding.update(cx, |t, cx| {
                    let row = ColumnRow::fresh(if for_resources { "Resource Name" } else { "Name" }, cx);
                    let at = (t.picked + 1).min(t.rows.len());
                    t.rows.insert(at, row);
                    t.picked = at;
                    cx.notify();
                });
            }))
            .child(button("tdef-delete", "Delete Row", move |cx| {
                let _ = removing.update(cx, |t, cx| {
                    if t.picked < t.rows.len() {
                        t.rows.remove(t.picked);
                        t.picked = t.picked.min(t.rows.len().saturating_sub(1));
                    }
                    cx.notify();
                });
            }))
            .child(button("tdef-up", "Move Up", move |cx| {
                let _ = up.update(cx, |t, cx| t.move_row(-1, cx));
            }))
            .child(button("tdef-down", "Move Down", move |cx| {
                let _ = down.update(cx, |t, cx| t.move_row(1, cx));
            }));

        let body = div()
            .child(labelled("Name:", 80.0, self.name.clone(), cx))
            .child(note(if self.for_resources { "A resource table." } else { "A task table." }, false, cx))
            .child(
                div()
                    .id("tdef-rows")
                    .mt(px(8.0))
                    .h(px(280.0))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(4.0))
                    .p(px(4.0))
                    .child(heading)
                    .children(rows),
            )
            .child(row_buttons)
            .child(div().mt(px(8.0)).child({
                let locker = this.clone();
                Checkbox::new("tdef-lock", self.lock_first_column).label("Lock first column").on_toggle(move |on, _, cx| {
                    let _ = locker.update(cx, |t, cx| {
                        t.lock_first_column = on;
                        cx.notify();
                    });
                })
            }))
            .children(self.problem.clone().map(|p| note(p, true, cx)));

        let back = state.clone();
        let foot = vec![
            Button::new("tdef-ok", "OK").primary().on_click(cx.listener(|t, _, _, cx| t.save(cx))).into_any_element(),
            Button::new("tdef-cancel", "Cancel")
                .on_click(move |_, _, cx| back.edit(cx, |s| s.dialog = Some(Dialog::Tables)))
                .into_any_element(),
        ];
        frame("Table Definition", 820.0, &self.focus, body, foot, &state, cx)
    }
}

// ------------------------------------------------------------ More Views

/// More Views: every built-in and defined view, to apply, define, edit or
/// copy.
pub struct ViewsDialog {
    shared: Shared,
    focus: FocusHandle,
    picked: Option<String>,
}

impl ViewsDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let picked = Some(shared.state.read(cx).view.label().to_string());
        Self { shared: shared.clone(), focus, picked }
    }

    fn names(&self, cx: &App) -> Vec<String> {
        let s = self.shared.state.read(cx);
        let mut names: Vec<String> = VIEWS.iter().map(|kind| kind.label().to_string()).collect();
        for view in &s.project.tables.views {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(&view.name)) {
                names.push(view.name.clone());
            }
        }
        names.sort_by_key(|n| n.to_lowercase());
        names
    }

    fn define(&self, mode: Define, combination: bool, cx: &mut App) {
        let s = self.shared.state.read(cx);
        let picked = self.picked.clone().unwrap_or_default();
        let existing = s.project.tables.views.iter().find(|v| v.name.eq_ignore_ascii_case(&picked)).cloned();
        // A built-in view edited for the first time starts from what it
        // shows now.
        let built = || ViewDefinition {
            name: picked.clone(),
            screen: view_kind(&picked).map_or("Gantt Chart", ViewKind::label).to_string(),
            table: if view_kind(&picked).is_some_and(is_resource_view) { String::new() } else { "Entry".into() },
            ..ViewDefinition::default()
        };
        let draft = match mode {
            Define::New => ViewDraft {
                view: ViewDefinition {
                    name: "View 1".into(),
                    screen: "Gantt Chart".into(),
                    table: "Entry".into(),
                    details: combination.then(|| "Task Form".to_string()),
                    ..ViewDefinition::default()
                },
                original: None,
                combination,
            },
            Define::Copy => {
                let view = existing.unwrap_or_else(built);
                ViewDraft {
                    combination: view.details.is_some(),
                    view: ViewDefinition { name: format!("Copy of {}", view.name), ..view },
                    original: None,
                }
            }
            Define::Edit => {
                let view = existing.unwrap_or_else(built);
                ViewDraft { combination: view.details.is_some(), original: Some(view.name.clone()), view }
            }
        };
        cx.set_global(draft);
        self.shared.state.edit(cx, |s| s.dialog = Some(Dialog::ViewDefinition));
    }
}

impl Render for ViewsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();
        let names = self.names(cx);
        let rows: Vec<AnyElement> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let pick = this.clone();
                let name = name.clone();
                list_row(("view", i), name.clone(), self.picked.as_deref() == Some(name.as_str()), cx, move |cx| {
                    let name = name.clone();
                    let _ = pick.update(cx, |t, cx| {
                        t.picked = Some(name);
                        cx.notify();
                    });
                })
            })
            .collect();
        let own = self
            .picked
            .as_ref()
            .is_some_and(|name| state.read(cx).project.tables.views.iter().any(|v| v.name.eq_ignore_ascii_case(name)));
        let (single, combination, edit, copy, delete) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone());
        let organizer = state.clone();
        let side_buttons = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w(px(130.0))
            .child(button("view-new", "New Single...", move |cx| {
                let _ = single.update(cx, |t, cx| t.define(Define::New, false, cx));
            }))
            .child(button("view-new-combo", "New Combination...", move |cx| {
                let _ = combination.update(cx, |t, cx| t.define(Define::New, true, cx));
            }))
            .child(button("view-edit", "Edit...", move |cx| {
                let _ = edit.update(cx, |t, cx| t.define(Define::Edit, false, cx));
            }))
            .child(button("view-copy", "Copy...", move |cx| {
                let _ = copy.update(cx, |t, cx| t.define(Define::Copy, false, cx));
            }))
            .child(Button::new("view-delete", "Delete").disabled(!own).on_click(move |_, _, cx| {
                let _ = delete.update(cx, |t, cx| {
                    if let Some(name) = t.picked.clone() {
                        t.shared.state.edit(cx, |s| s.delete_view_definition(&name));
                    }
                    cx.notify();
                });
            }))
            .child(button("view-organizer", "Organizer...", move |cx| {
                organizer.edit(cx, |s| s.dialog = Some(Dialog::Organizer));
            }));
        let body = div().flex().gap(px(10.0)).child(div().flex_1().child(list_box("view-list", rows, cx))).child(side_buttons);
        let applying = this.clone();
        let closing = state.clone();
        let foot = vec![
            Button::new("view-apply", "Apply")
                .primary()
                .disabled(self.picked.is_none())
                .on_click(move |_, _, cx| {
                    let _ = applying.update(cx, |t, cx| {
                        if let Some(name) = t.picked.clone() {
                            t.shared.state.edit(cx, |s| {
                                s.apply_view(&name);
                                s.dialog = None;
                            });
                        }
                    });
                })
                .into_any_element(),
            Button::new("dlg-close", "Close")
                .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
                .into_any_element(),
        ];
        frame("More Views", 500.0, &self.focus, body, foot, &state, cx)
    }
}

// ------------------------------------------------------------ View Definition

/// View Definition: a single view (screen, table, group, filter) or a
/// combination (primary view and details pane).
pub struct ViewDefinitionDialog {
    shared: Shared,
    focus: FocusHandle,
    name: Entity<TextInput>,
    original: Option<String>,
    combination: bool,
    view: ViewDefinition,
    problem: Option<String>,
}

impl ViewDefinitionDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let draft = cx.try_global::<ViewDraft>().map(|d| (d.view.clone(), d.original.clone(), d.combination));
        let (view, original, combination) = draft.unwrap_or_else(|| {
            (
                ViewDefinition {
                    name: "View 1".into(),
                    screen: "Gantt Chart".into(),
                    table: "Entry".into(),
                    ..ViewDefinition::default()
                },
                None,
                false,
            )
        });
        Self { shared: shared.clone(), focus, name: input(view.name.clone(), cx), original, combination, view, problem: None }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.problem = Some("A view needs a name.".into());
            cx.notify();
            return;
        }
        if view_kind(&name).is_some() && self.original.as_deref().is_none_or(|o| !o.eq_ignore_ascii_case(&name)) {
            self.problem = Some(format!("\u{201c}{name}\u{201d} is the name of a built-in view; edit that view instead."));
            cx.notify();
            return;
        }
        let mut view = self.view.clone();
        view.name = name;
        if !self.combination {
            view.details = None;
        }
        let original = self.original.clone();
        self.shared.state.edit(cx, |s| {
            s.save_view_definition(view, original.as_deref());
            s.dialog = Some(Dialog::Views);
        });
    }

    fn set(&mut self, change: impl FnOnce(&mut ViewDefinition), cx: &mut Context<Self>) {
        change(&mut self.view);
        cx.notify();
    }
}

impl Render for ViewDefinitionDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();
        let s = state.read(cx);
        let views: Vec<Choice> = VIEWS
            .iter()
            .map(|kind| Choice::plain(kind.label()))
            .chain(s.project.tables.views.iter().map(|v| Choice::plain(v.name.clone())))
            .collect();
        let resources = view_kind(&self.view.screen).is_some_and(is_resource_view);
        let tables: Vec<Choice> =
            s.project.tables.all_tables(resources).into_iter().map(|t| Choice::plain(t.name)).collect();
        // A resource screen is filtered and grouped by the resource filters
        // and groups; the defined ones are task filters and groups.
        let (filters, groups): (Vec<Choice>, Vec<Choice>) = if resources {
            (
                std::iter::once(Choice::new("", "All Resources"))
                    .chain(ResourceFilter::ALL.iter().skip(1).filter(|f| !f.asks()).map(|f| Choice::plain(f.name())))
                    .collect(),
                std::iter::once(Choice::new("", "No Group"))
                    .chain(ResourceGroup::ALL.iter().skip(1).map(|g| Choice::plain(g.label())))
                    .collect(),
            )
        } else {
            (
                std::iter::once(Choice::new("", "All Tasks"))
                    .chain(BuiltIn::ALL.iter().skip(1).map(|b| Choice::plain(b.label().trim_end_matches("..."))))
                    .chain(s.project.filters.iter().map(|f| Choice::plain(f.name.clone())))
                    .collect(),
                std::iter::once(Choice::new("", "No Group"))
                    .chain(BUILT_IN_GROUPS.iter().skip(1).map(|(name, _)| Choice::plain(*name)))
                    .chain(s.project.groups.iter().map(|g| Choice::plain(g.name.clone())))
                    .collect(),
            )
        };

        let pick = |id: &'static str, value: String, choices: Vec<Choice>, write: fn(&mut ViewDefinition, String)| {
            let target = this.clone();
            Select::new(id, value, choices).on_change(move |value, _, cx| {
                let value = value.to_string();
                let _ = target.update(cx, |t, cx| t.set(|v| write(v, value), cx));
            })
        };

        let mut body = div().child(labelled("Name:", 110.0, self.name.clone(), cx));
        if self.combination {
            body = body
                .child(labelled(
                    "Primary View:",
                    110.0,
                    pick("vdef-top", self.view.screen.clone(), views.clone(), |v, value| v.screen = value),
                    cx,
                ))
                .child(labelled(
                    "Details Pane:",
                    110.0,
                    pick("vdef-bottom", self.view.details.clone().unwrap_or_default(), views, |v, value| {
                        v.details = Some(value)
                    }),
                    cx,
                ))
                .child(note("The primary view is drawn above the details pane.", false, cx));
        } else {
            let screens: Vec<Choice> = VIEWS
                .iter()
                .filter(|kind| !matches!(kind, ViewKind::TaskEntry | ViewKind::ResourceAllocation))
                .map(|kind| Choice::plain(kind.label()))
                .collect();
            body = body
                .child(labelled("Screen:", 110.0, pick("vdef-screen", self.view.screen.clone(), screens, |v, value| v.screen = value), cx))
                .child(labelled("Table:", 110.0, pick("vdef-table", self.view.table.clone(), tables, |v, value| v.table = value), cx))
                .child(labelled("Group:", 110.0, pick("vdef-group", self.view.group.clone(), groups, |v, value| v.group = value), cx))
                .child(labelled("Filter:", 110.0, pick("vdef-filter", self.view.filter.clone(), filters, |v, value| v.filter = value), cx))
                .child({
                    let target = this.clone();
                    Checkbox::new("vdef-highlight", self.view.highlight_filter).label("Highlight filter").on_toggle(
                        move |on, _, cx| {
                            let _ = target.update(cx, |t, cx| t.set(|v| v.highlight_filter = on, cx));
                        },
                    )
                });
        }
        let body = body.child(div().mt(px(8.0)).child({
            let target = this.clone();
            Checkbox::new("vdef-menu", self.view.show_in_menu).label("Show in menu").on_toggle(move |on, _, cx| {
                let _ = target.update(cx, |t, cx| t.set(|v| v.show_in_menu = on, cx));
            })
        }));
        let body = body.children(self.problem.clone().map(|p| note(SharedString::from(p), true, cx)));

        let back = state.clone();
        let foot = vec![
            Button::new("vdef-ok", "OK").primary().on_click(cx.listener(|t, _, _, cx| t.save(cx))).into_any_element(),
            Button::new("vdef-cancel", "Cancel")
                .on_click(move |_, _, cx| back.edit(cx, |s| s.dialog = Some(Dialog::Views)))
                .into_any_element(),
        ];
        frame("View Definition", 480.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_first_column_follows_the_table_on_screen() {
        let mut state = AppState::new();
        assert!(state.lock_first_column, "locked by default, as in Project");
        let mut table = state.project.tables.table("Cost", false).expect("the Cost table");
        table.lock_first_column = false;
        state.project.tables.save_table(table.clone());
        state.apply_table("Cost");
        assert!(!state.lock_first_column);
        table.lock_first_column = true;
        state.save_table_definition(table, Some("Cost"));
        assert!(state.lock_first_column, "saving the table on screen applies it");
    }

    #[test]
    fn every_built_in_task_table_resolves_every_column() {
        for table in aop_core::tables::built_in_tables(false) {
            for column in &table.columns {
                assert!(column_key(&column.field).is_some(), "{}: {}", table.name, column.field);
            }
            assert_eq!(table_columns(&table).len(), table.columns.len());
        }
    }

    #[test]
    fn a_column_name_reads_back_as_the_same_column() {
        for field in Field::ALL {
            let key = ColumnKey::Core(field);
            assert_eq!(column_key(&column_name(key)), Some(key));
        }
        for field in TaskField::every() {
            let key = ColumnKey::Task(field);
            assert_eq!(column_key(&column_name(key)), Some(key));
        }
        // Priority is the app's typed column, not the engine's hidden one.
        assert_eq!(column_key("Priority"), Some(ColumnKey::Task(TaskField::Priority)));
    }

    #[test]
    fn applying_a_table_shows_its_columns_and_titles_and_is_not_an_edit() {
        let mut state = AppState::new();
        state.append_task("Design");
        state.write_unscripted();
        let logged = state.project.history.recent(50).count();
        state.apply_table("Cost");
        assert_eq!(state.columns[0].key, ColumnKey::Core(Field::Name));
        assert_eq!(state.columns[3].extra.title.as_deref(), Some("Total Cost"));
        assert_eq!(state.current_table().as_deref(), Some("Cost"));
        state.write_unscripted();
        assert_eq!(state.project.history.recent(50).count(), logged);
        state.apply_table("Entry");
        assert_eq!(state.current_table().as_deref(), Some("Entry"));
    }

    #[test]
    fn a_defined_table_and_view_are_saved_undone_and_applied() {
        let mut state = AppState::new();
        state.append_task("Design");
        let table = TableDefinition::new("Mine", false, vec![
            TableColumn::new("Name", "", 0.0),
            TableColumn::new("Contact", "Who", 120.0),
        ]);
        state.save_table_definition(table, None);
        state.write_unscripted();
        state.save_view_definition(
            ViewDefinition {
                name: "Contacts".into(),
                screen: "Task Sheet".into(),
                table: "Mine".into(),
                filter: "Milestones".into(),
                group: "Status".into(),
                ..ViewDefinition::default()
            },
            None,
        );
        state.write_unscripted();
        state.apply_view("Contacts");
        assert_eq!(state.view, ViewKind::TaskSheet);
        assert_eq!(state.columns.len(), 2);
        assert_eq!(state.columns[1].width, 120.0);
        assert_eq!(state.filter_caption(), "Milestones");
        assert!(state.group_by.is_some());
        state.undo();
        assert!(state.project.tables.views.is_empty(), "Undo takes the view back");
        assert_eq!(state.project.tables.tables.len(), 1);
    }

    #[test]
    fn a_combination_view_puts_its_details_view_in_the_details_pane() {
        let mut state = AppState::new();
        state.append_task("Design");
        state.save_view_definition(
            ViewDefinition {
                name: "Check".into(),
                screen: "Gantt Chart".into(),
                details: Some("Task Details Form".into()),
                ..ViewDefinition::default()
            },
            None,
        );
        state.apply_view("Check");
        assert_eq!(state.view, ViewKind::GanttChart);
        let details = crate::views::forms::details();
        assert_eq!(details.lower, Some(crate::views::forms::Lower::TaskForm));
        assert_eq!(details.task_form, crate::views::forms::TaskFormKind::Details);
    }

    #[test]
    fn a_resource_view_definition_applies_the_resource_table_filter_and_group() {
        let mut state = AppState::new();
        state.save_view_definition(
            ViewDefinition {
                name: "Costs".into(),
                screen: "Resource Sheet".into(),
                table: "Cost".into(),
                filter: "Resources - Work".into(),
                group: "Resource Type".into(),
                highlight_filter: true,
                ..ViewDefinition::default()
            },
            None,
        );
        state.apply_view("Costs");
        assert_eq!(state.view, ViewKind::ResourceSheet);
        assert_eq!(applied_resource_table(&state.project).name, "Cost");
        let view = crate::filters::resource_view();
        let filter = view.filter.expect("the view's filter");
        assert_eq!(filter.which, ResourceFilter::ResourcesWork);
        assert!(filter.highlight);
        assert_eq!(view.group, ResourceGroup::ResourceType);
    }

    #[test]
    fn the_resource_table_is_one_setting_with_entry_as_its_default() {
        let state = AppState::new();
        assert_eq!(applied_resource_table(&state.project).name, "Entry");
        crate::views::view_format::change_options(|o| o.resource_table = "Work".into());
        assert_eq!(applied_resource_table(&state.project).name, "Work");
        // A name with no table behind it falls back to Entry.
        crate::views::view_format::change_options(|o| o.resource_table = "Nothing".into());
        assert_eq!(applied_resource_table(&state.project).name, "Entry");
    }

    #[test]
    fn a_table_columns_alignment_reaches_the_grid() {
        let mut column = TableColumn::new("Name", "", 0.0);
        column.align_data = Some(ColumnAlign::Right);
        let table = TableDefinition::new("Mine", false, vec![column]);
        let specs = table_columns(&table);
        assert_eq!(specs[0].extra.data_align, Some(aop_core::Align::Right));
        assert_eq!(specs[0].extra.title_align, None);
        assert_eq!(columns_as_table("Mine", &specs).columns[0].align_data, Some(ColumnAlign::Right));
    }
}

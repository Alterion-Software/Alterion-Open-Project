//! Named tables, view definitions and the view's sort: Project's More Tables,
//! More Views and Sort By.
//!
//! A table is a named set of columns a sheet can show; a view is a screen, a
//! table, a filter and a group put together under a name, or two views put one
//! above the other. The built-in ones are Project's and are not stored; what is
//! stored here is only what the planner defined or changed, so a plan that
//! never defines one carries nothing. A stored table with a built-in table's
//! name is the planner's edited copy of it and wins over the built-in, as the
//! copy in a plan wins over the global one in Project.
//!
//! The sort is stored with the plan for the same reason Project saves it with
//! the view: reopening the plan shows the rows in the order they were left in.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::fields::Field;
use crate::model::{Project, Task};

/// Where a column's text sits: Table Definition's Align Data and Align
/// Title choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColumnAlign {
    Left,
    Center,
    Right,
}

impl ColumnAlign {
    pub const ORDER: [ColumnAlign; 3] = [ColumnAlign::Left, ColumnAlign::Center, ColumnAlign::Right];

    pub fn label(self) -> &'static str {
        match self {
            ColumnAlign::Left => "Left",
            ColumnAlign::Center => "Center",
            ColumnAlign::Right => "Right",
        }
    }

    /// The alignment a label names, as the dialog's lists give it.
    pub fn named(name: &str) -> Option<ColumnAlign> {
        ColumnAlign::ORDER.into_iter().find(|align| align.label().eq_ignore_ascii_case(name.trim()))
    }
}

/// One column of a table: which field, under what title, and how wide.
///
/// The settings added after the first saved plans (alignment, header
/// wrapping) are skipped at their defaults, so a table that never changed
/// them is saved exactly as before.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TableColumn {
    /// The field's stable name: `Field`'s variant name for the engine's
    /// fields, the app's script name for the rest (`TaskType`, `Priority`).
    pub field: String,
    /// The heading shown instead of the field's name. Empty means the name.
    #[serde(default)]
    pub title: String,
    /// Width in points. Zero means the field's own width.
    pub width: f32,
    /// Where the values sit. `None` is the field's own alignment, which is
    /// what Project's built-in tables use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align_data: Option<ColumnAlign>,
    /// Where the heading sits. `None` is centred, Project's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align_title: Option<ColumnAlign>,
    /// Let a long heading run onto a second line rather than be cut off.
    /// Project's Header Wrapping, on by default.
    #[serde(default = "crate::parity::default_true", skip_serializing_if = "is_true")]
    pub wrap_header: bool,
}

/// Whether a flag is at its default of on, so it need not be saved.
fn is_true(value: &bool) -> bool {
    *value
}

impl TableColumn {
    /// A column showing `field`, everything else at its default.
    pub fn new(field: impl Into<String>, title: impl Into<String>, width: f32) -> Self {
        TableColumn { field: field.into(), title: title.into(), width, align_data: None, align_title: None, wrap_header: true }
    }

    fn titled(field: &str, title: &str) -> Self {
        TableColumn::new(field, title, 0.0)
    }
}

/// A table: built in, or defined under More Tables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableDefinition {
    pub name: String,
    /// A resource table rather than a task table.
    #[serde(default)]
    pub for_resources: bool,
    pub columns: Vec<TableColumn>,
    /// Keep the first column on screen while the sheet scrolls sideways.
    /// Project's "Lock first column", on by default.
    #[serde(default = "crate::parity::default_true", skip_serializing_if = "is_true")]
    pub lock_first_column: bool,
}

impl TableDefinition {
    /// A table of these columns, everything else at its default.
    pub fn new(name: impl Into<String>, for_resources: bool, columns: Vec<TableColumn>) -> Self {
        TableDefinition { name: name.into(), for_resources, columns, lock_first_column: true }
    }
}

/// A view the planner defined under More Views.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewDefinition {
    pub name: String,
    /// The screen it is drawn on, by the name of the built-in view.
    pub screen: String,
    /// The table, filter and group it applies. Empty means none.
    #[serde(default)]
    pub table: String,
    #[serde(default)]
    pub filter: String,
    #[serde(default)]
    pub group: String,
    /// For a combination view, the view shown in the bottom pane.
    #[serde(default)]
    pub details: Option<String>,
    /// List the view on the View tab's menus, not only under More Views.
    /// Project's "Show in menu", on by default.
    #[serde(default = "crate::parity::default_true", skip_serializing_if = "is_true")]
    pub show_in_menu: bool,
    /// Apply the filter as a highlight, marking the rows that pass rather
    /// than hiding the rest. Project's "Highlight filter".
    #[serde(default, skip_serializing_if = "crate::parity::is_false")]
    pub highlight_filter: bool,
}

impl Default for ViewDefinition {
    fn default() -> Self {
        ViewDefinition {
            name: String::new(),
            screen: String::new(),
            table: String::new(),
            filter: String::new(),
            group: String::new(),
            details: None,
            show_in_menu: true,
            highlight_filter: false,
        }
    }
}

/// One level of a sort: the field and the direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortKey {
    pub field: Field,
    #[serde(default, skip_serializing_if = "crate::parity::is_false")]
    pub descending: bool,
}

/// What Sort By sets: up to three keys, and whether subtasks stay under
/// their summaries. Sorting by ID with the outline kept is no sort at all,
/// which is how Project's Reset leaves a view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortSpec {
    pub keys: Vec<SortKey>,
    /// Keep outline structure: each summary's subtasks are sorted among
    /// themselves and stay beneath it. Off sorts every row as one list.
    #[serde(default = "crate::parity::default_true")]
    pub keep_outline: bool,
}

impl SortSpec {
    /// Sort by one field, keeping the outline, as the Sort menu's rows do.
    pub fn by(field: Field, descending: bool) -> Self {
        SortSpec { keys: vec![SortKey { field, descending }], keep_outline: true }
    }

    /// Whether the sort leaves rows in ID order with the outline intact,
    /// which is the same as not sorting.
    pub fn is_identity(&self) -> bool {
        self.keep_outline && self.keys.iter().all(|key| key.field == Field::Id && !key.descending)
    }

    /// How two rows compare: each key in turn, and ID last, so rows that
    /// agree on every key keep their order, as Project keeps it.
    pub fn compare(&self, project: &Project, a: usize, b: usize) -> Ordering {
        self.keys
            .iter()
            .fold(Ordering::Equal, |order, key| {
                order.then_with(|| crate::grouping::compare_rows(project, a, b, key.field, key.descending))
            })
            .then(a.cmp(&b))
    }
}

/// Everything the planner defined: tables, views, and the sort in force.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TableLibrary {
    #[serde(default)]
    pub tables: Vec<TableDefinition>,
    #[serde(default)]
    pub views: Vec<ViewDefinition>,
    /// Sort By's sort of the task views. `None` is ID order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<SortSpec>,
}

impl TableLibrary {
    /// Whether nothing has been defined, so a saved plan need not carry it.
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty() && self.views.is_empty() && self.sort.is_none()
    }

    /// The table of that name: the plan's own when it has one, otherwise the
    /// built-in one.
    pub fn table(&self, name: &str, for_resources: bool) -> Option<TableDefinition> {
        self.tables
            .iter()
            .find(|t| t.for_resources == for_resources && t.name.eq_ignore_ascii_case(name))
            .cloned()
            .or_else(|| built_in_tables(for_resources).into_iter().find(|t| t.name.eq_ignore_ascii_case(name)))
    }

    /// Every table More Tables lists for one side: the built-in ones, with the
    /// plan's edited copies in their place, then the plan's own, by name.
    pub fn all_tables(&self, for_resources: bool) -> Vec<TableDefinition> {
        let mut all: Vec<TableDefinition> = built_in_tables(for_resources)
            .into_iter()
            .map(|built| self.table(&built.name, for_resources).unwrap_or(built))
            .collect();
        for own in self.tables.iter().filter(|t| t.for_resources == for_resources) {
            if !all.iter().any(|t| t.name.eq_ignore_ascii_case(&own.name)) {
                all.push(own.clone());
            }
        }
        all.sort_by_key(|t| t.name.to_lowercase());
        all
    }

    /// Keep a table, replacing one of the same name on the same side.
    pub fn save_table(&mut self, table: TableDefinition) {
        match self
            .tables
            .iter_mut()
            .find(|t| t.for_resources == table.for_resources && t.name.eq_ignore_ascii_case(&table.name))
        {
            Some(slot) => *slot = table,
            None => self.tables.push(table),
        }
    }

    /// Delete the plan's table of that name. A built-in table cannot be
    /// deleted; deleting an edited copy of one puts the built-in back.
    pub fn delete_table(&mut self, name: &str, for_resources: bool) -> bool {
        let before = self.tables.len();
        self.tables.retain(|t| !(t.for_resources == for_resources && t.name.eq_ignore_ascii_case(name)));
        self.tables.len() != before
    }

    pub fn save_view(&mut self, view: ViewDefinition) {
        match self.views.iter_mut().find(|v| v.name.eq_ignore_ascii_case(&view.name)) {
            Some(slot) => *slot = view,
            None => self.views.push(view),
        }
    }

    pub fn delete_view(&mut self, name: &str) -> bool {
        let before = self.views.len();
        self.views.retain(|v| !v.name.eq_ignore_ascii_case(name));
        self.views.len() != before
    }
}

/// Whether a name is one of Project's built-in tables for that side.
pub fn is_built_in(name: &str, for_resources: bool) -> bool {
    built_in_tables(for_resources).iter().any(|t| t.name.eq_ignore_ascii_case(name))
}

/// Build a built-in table out of (field, title) pairs, an empty title being
/// the field's own name.
fn table(name: &str, for_resources: bool, columns: &[(&str, &str)]) -> TableDefinition {
    TableDefinition::new(name, for_resources, columns.iter().map(|(field, title)| TableColumn::titled(field, title)).collect())
}

/// Project's built-in tables, with Project's columns and column titles.
///
/// Task tables name their fields by `Field` variant name, or by the app's
/// script name for the fields only the app knows (`TaskType`, `Priority`,
/// `LevelingDelay`, `ActualDuration`, `RemainingDuration`,
/// `PercentWorkComplete`, `Stop`, `Resume`). Resource tables name theirs by
/// Project's field names, which the Resource Sheet reads.
pub fn built_in_tables(for_resources: bool) -> Vec<TableDefinition> {
    if for_resources {
        return built_in_resource_tables();
    }
    vec![
        table(
            "Entry",
            false,
            &[
                ("Indicators", ""),
                ("TaskMode", ""),
                ("Name", ""),
                ("Duration", ""),
                ("Start", ""),
                ("Finish", ""),
                ("Predecessors", ""),
                ("ResourceNames", ""),
            ],
        ),
        table(
            "Cost",
            false,
            &[
                ("Name", ""),
                ("FixedCost", ""),
                ("FixedCostAccrual", ""),
                ("Cost", "Total Cost"),
                ("BaselineCost", "Baseline"),
                ("BaselineCostVariance", "Variance"),
                ("ActualCost", "Actual"),
                ("RemainingCost", "Remaining"),
            ],
        ),
        table(
            "Work",
            false,
            &[
                ("Name", ""),
                ("Work", ""),
                ("BaselineWork", "Baseline"),
                ("WorkVariance", "Variance"),
                ("ActualWork", "Actual"),
                ("RemainingWork", "Remaining"),
                ("PercentWorkComplete", "% W. Comp."),
            ],
        ),
        table(
            "Schedule",
            false,
            &[
                ("Name", ""),
                ("Start", ""),
                ("Finish", ""),
                ("LateStart", ""),
                ("LateFinish", ""),
                ("FreeSlack", ""),
                ("TotalSlack", ""),
            ],
        ),
        table(
            "Tracking",
            false,
            &[
                ("Name", ""),
                ("ActualStart", "Act. Start"),
                ("ActualFinish", "Act. Finish"),
                ("PercentComplete", "% Comp."),
                ("PhysicalPercentComplete", "Phys. % Comp."),
                ("ActualDuration", "Act. Dur."),
                ("RemainingDuration", "Rem. Dur."),
                ("ActualCost", "Act. Cost"),
                ("ActualWork", "Act. Work"),
            ],
        ),
        table(
            "Variance",
            false,
            &[
                ("Name", ""),
                ("Start", ""),
                ("Finish", ""),
                ("BaselineStart", ""),
                ("BaselineFinish", ""),
                ("StartVariance", "Start Var."),
                ("FinishVariance", "Finish Var."),
            ],
        ),
        table(
            "Summary",
            false,
            &[
                ("Name", ""),
                ("Duration", ""),
                ("Start", ""),
                ("Finish", ""),
                ("PercentComplete", "% Comp."),
                ("Cost", ""),
                ("Work", ""),
            ],
        ),
        table(
            "Usage",
            false,
            &[
                ("Indicators", ""),
                ("Name", ""),
                ("Work", ""),
                ("Duration", ""),
                ("Start", ""),
                ("Finish", ""),
            ],
        ),
        table(
            "Baseline",
            false,
            &[
                ("Name", ""),
                ("BaselineDuration", "Baseline Dur."),
                ("BaselineStart", ""),
                ("BaselineFinish", ""),
                ("BaselineWork", ""),
                ("BaselineCost", ""),
            ],
        ),
        table(
            "Earned Value",
            false,
            &[
                ("Name", ""),
                ("PlannedValue", "Planned Value - PV (BCWS)"),
                ("EarnedValue", "Earned Value - EV (BCWP)"),
                ("ActualCost", "AC (ACWP)"),
                ("ScheduleVariance", "SV"),
                ("CostVariance", "CV"),
                ("Eac", "EAC"),
                ("Bac", "BAC"),
                ("Vac", "VAC"),
            ],
        ),
        table(
            "Earned Value Cost Indicators",
            false,
            &[
                ("Name", ""),
                ("PlannedValue", "Planned Value - PV (BCWS)"),
                ("EarnedValue", "Earned Value - EV (BCWP)"),
                ("CostVariance", "CV"),
                ("CostVariancePercent", "CV%"),
                ("Cpi", "CPI"),
                ("Bac", "BAC"),
                ("Eac", "EAC"),
                ("Vac", "VAC"),
                ("Tcpi", "TCPI"),
            ],
        ),
        table(
            "Earned Value Schedule Indicators",
            false,
            &[
                ("Name", ""),
                ("PlannedValue", "Planned Value - PV (BCWS)"),
                ("EarnedValue", "Earned Value - EV (BCWP)"),
                ("ScheduleVariance", "SV"),
                ("ScheduleVariancePercent", "SV%"),
                ("Spi", "SPI"),
            ],
        ),
        table(
            "Constraint Dates",
            false,
            &[("Name", ""), ("Duration", ""), ("ConstraintType", ""), ("ConstraintDate", "")],
        ),
        table(
            "Delay",
            false,
            &[
                ("Indicators", ""),
                ("Name", ""),
                ("LevelingDelay", ""),
                ("Duration", ""),
                ("Start", ""),
                ("Finish", ""),
                ("Successors", ""),
                ("ResourceNames", ""),
            ],
        ),
        table(
            "Export",
            false,
            &[
                ("Id", ""),
                ("UniqueId", ""),
                ("Name", ""),
                ("Duration", ""),
                ("TaskType", ""),
                ("OutlineLevel", ""),
                ("BaselineDuration", ""),
                ("Predecessors", ""),
                ("Start", ""),
                ("Finish", ""),
                ("EarlyStart", ""),
                ("EarlyFinish", ""),
                ("LateStart", ""),
                ("LateFinish", ""),
                ("FreeSlack", ""),
                ("TotalSlack", ""),
                ("LevelingDelay", ""),
                ("PercentComplete", ""),
                ("ActualStart", ""),
                ("ActualFinish", ""),
                ("BaselineStart", ""),
                ("BaselineFinish", ""),
                ("ConstraintType", ""),
                ("ConstraintDate", ""),
                ("Stop", ""),
                ("Resume", ""),
                ("Created", ""),
                ("Work", ""),
                ("BaselineWork", ""),
                ("ActualWork", ""),
                ("Cost", ""),
                ("FixedCost", ""),
                ("BaselineCost", ""),
                ("ActualCost", ""),
                ("RemainingCost", ""),
                ("Wbs", ""),
                ("Priority", ""),
                ("Milestone", ""),
                ("Summary", ""),
                ("Rollup", ""),
                ("Contact", ""),
                ("Hyperlink", ""),
                ("HyperlinkAddress", ""),
                ("Notes", ""),
            ],
        ),
        table(
            "Hyperlink",
            false,
            &[("Indicators", ""), ("Name", ""), ("Hyperlink", ""), ("HyperlinkAddress", "Address")],
        ),
        table(
            "Rollup Table",
            false,
            &[
                ("Indicators", ""),
                ("Name", ""),
                ("Duration", ""),
                ("Rollup", ""),
                ("HideBar", ""),
                ("Start", ""),
                ("Finish", ""),
                ("Predecessors", ""),
                ("ResourceNames", ""),
            ],
        ),
    ]
}

/// Project's built-in resource tables.
fn built_in_resource_tables() -> Vec<TableDefinition> {
    let entry_columns: &[(&str, &str)] = &[
        ("Indicators", ""),
        ("Resource Name", ""),
        ("Type", ""),
        ("Material Label", "Material"),
        ("Initials", ""),
        ("Group", ""),
        ("Max. Units", ""),
        ("Std. Rate", ""),
        ("Ovt. Rate", ""),
        ("Cost/Use", ""),
        ("Accrue At", ""),
        ("Base Calendar", ""),
        ("Code", ""),
    ];
    vec![
        table("Entry", true, entry_columns),
        table(
            "Entry - Material Resources",
            true,
            &[
                ("Indicators", ""),
                ("Resource Name", ""),
                ("Material Label", "Material"),
                ("Initials", ""),
                ("Group", ""),
                ("Std. Rate", ""),
                ("Cost/Use", ""),
                ("Accrue At", ""),
                ("Code", ""),
            ],
        ),
        table(
            "Entry - Work Resources",
            true,
            &[
                ("Indicators", ""),
                ("Resource Name", ""),
                ("Initials", ""),
                ("Group", ""),
                ("Max. Units", ""),
                ("Std. Rate", ""),
                ("Ovt. Rate", ""),
                ("Cost/Use", ""),
                ("Accrue At", ""),
                ("Base Calendar", ""),
                ("Code", ""),
            ],
        ),
        table(
            "Cost",
            true,
            &[
                ("Resource Name", ""),
                ("Cost", ""),
                ("Baseline Cost", ""),
                ("Cost Variance", "Variance"),
                ("Actual Cost", ""),
                ("Remaining Cost", "Remaining"),
            ],
        ),
        table(
            "Earned Value",
            true,
            &[
                ("Resource Name", ""),
                ("BCWS", "Planned Value - PV (BCWS)"),
                ("BCWP", "Earned Value - EV (BCWP)"),
                ("ACWP", "AC (ACWP)"),
                ("SV", ""),
                ("CV", ""),
                ("EAC", ""),
                ("BAC", ""),
                ("VAC", ""),
            ],
        ),
        table("Hyperlink", true, &[("Indicators", ""), ("Resource Name", ""), ("Hyperlink", ""), ("Hyperlink Address", "Address")]),
        table(
            "Summary",
            true,
            &[
                ("Resource Name", ""),
                ("Group", ""),
                ("Max. Units", ""),
                ("Peak", "Peak"),
                ("Std. Rate", ""),
                ("Ovt. Rate", ""),
                ("Cost", ""),
                ("Work", ""),
            ],
        ),
        table("Usage", true, &[("Indicators", ""), ("Resource Name", ""), ("Work", "")]),
        table(
            "Work",
            true,
            &[
                ("Resource Name", ""),
                ("% Comp.", "% Comp."),
                ("Work", ""),
                ("Overtime Work", "Overtime"),
                ("Baseline Work", "Baseline"),
                ("Work Variance", "Variance"),
                ("Actual Work", "Actual"),
                ("Remaining Work", "Remaining"),
            ],
        ),
    ]
}

// ---------------------------------------------------------------- sorting

/// The order Sort By shows `rows` in, out of rows already in outline order
/// (the visible rows, after collapsing and filtering).
///
/// With the outline kept, each run of siblings is sorted among themselves and
/// every task's subtasks travel with it, beneath it; without, every row is
/// sorted as one list and the outline is not shown, as in Project.
pub fn sorted_rows(project: &Project, rows: &[usize], spec: &SortSpec) -> Vec<usize> {
    if spec.is_identity() {
        return rows.to_vec();
    }
    if !spec.keep_outline {
        let mut flat = rows.to_vec();
        flat.sort_by(|&a, &b| spec.compare(project, a, b));
        return flat;
    }
    let mut out = Vec::with_capacity(rows.len());
    sort_siblings(project, rows, spec, &mut out);
    out
}

/// Sort one run of rows that share a parent, each with its subtasks.
///
/// A row's block is the row and every row after it that sits deeper in the
/// outline; the next row at the same depth or shallower starts the next
/// block. That holds just as well on a filtered list, where some rows of a
/// block are missing.
fn sort_siblings(project: &Project, rows: &[usize], spec: &SortSpec, out: &mut Vec<usize>) {
    let level = |index: usize| project.tasks.get(index).map_or(0, |t| t.outline_level);
    let mut blocks: Vec<&[usize]> = Vec::new();
    let mut start = 0;
    while start < rows.len() {
        let head = level(rows[start]);
        let mut end = start + 1;
        while end < rows.len() && level(rows[end]) > head {
            end += 1;
        }
        blocks.push(&rows[start..end]);
        start = end;
    }
    blocks.sort_by(|a, b| spec.compare(project, a[0], b[0]));
    for block in blocks {
        out.push(block[0]);
        sort_siblings(project, &block[1..], spec, out);
    }
}

/// Sort By's "Permanently renumber tasks": the plan's tasks put in the
/// sorted order, so the IDs follow it. The outline is always kept, because a
/// subtask moved out from under its summary would change which summary it
/// belongs to. Links name tasks by unique ID, so they survive the move.
pub fn renumbered(project: &Project, spec: &SortSpec) -> Vec<Task> {
    let every: Vec<usize> = (0..project.tasks.len()).collect();
    let kept = SortSpec { keys: spec.keys.clone(), keep_outline: true };
    sorted_rows(project, &every, &kept).into_iter().map(|index| project.tasks[index].clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Task;

    fn plan() -> Project {
        let start = chrono::NaiveDate::from_ymd_opt(2026, 8, 17).unwrap().and_hms_opt(8, 0, 0).unwrap();
        let mut project = Project::blank(start);
        // Two phases, each with two subtasks of different lengths.
        let rows = [("Phase B", 0, 0), ("b long", 1, 5), ("b short", 1, 1), ("Phase A", 0, 0), ("a mid", 1, 3), ("a tiny", 1, 2)];
        for (n, (name, level, days)) in rows.into_iter().enumerate() {
            let mut task = Task::new(n as u32 + 1, name, days * 480);
            task.outline_level = level;
            project.tasks.push(task);
        }
        crate::schedule::schedule(&mut project).unwrap();
        project
    }

    fn names(project: &Project, rows: &[usize]) -> Vec<String> {
        rows.iter().map(|&i| project.tasks[i].name.clone()).collect()
    }

    #[test]
    fn keeping_the_outline_sorts_siblings_and_keeps_subtasks_under_their_summary() {
        let project = plan();
        let rows: Vec<usize> = (0..project.tasks.len()).collect();
        let spec = SortSpec::by(Field::Name, false);
        assert_eq!(
            names(&project, &sorted_rows(&project, &rows, &spec)),
            ["Phase A", "a mid", "a tiny", "Phase B", "b long", "b short"]
        );
        let by_duration = SortSpec::by(Field::Duration, false);
        assert_eq!(
            names(&project, &sorted_rows(&project, &rows, &by_duration))[..3],
            ["Phase A", "a tiny", "a mid"]
        );
    }

    #[test]
    fn without_the_outline_every_row_is_one_list() {
        let project = plan();
        let rows: Vec<usize> = (0..project.tasks.len()).collect();
        let spec = SortSpec { keys: vec![SortKey { field: Field::Name, descending: true }], keep_outline: false };
        assert_eq!(
            names(&project, &sorted_rows(&project, &rows, &spec)),
            ["Phase B", "Phase A", "b short", "b long", "a tiny", "a mid"]
        );
    }

    #[test]
    fn a_tie_falls_to_the_next_key_and_then_to_id_order() {
        let mut project = plan();
        project.tasks[4].duration_minutes = 2 * 480;
        crate::schedule::schedule(&mut project).unwrap();
        let rows = vec![4, 5];
        let spec = SortSpec::by(Field::Duration, false);
        assert_eq!(sorted_rows(&project, &rows, &spec), vec![4, 5]);
        let spec = SortSpec {
            keys: vec![SortKey { field: Field::Duration, descending: false }, SortKey { field: Field::Name, descending: true }],
            keep_outline: true,
        };
        assert_eq!(sorted_rows(&project, &rows, &spec), vec![5, 4]);
    }

    #[test]
    fn sorting_by_id_is_no_sort() {
        let project = plan();
        let rows: Vec<usize> = (0..project.tasks.len()).collect();
        assert!(SortSpec::by(Field::Id, false).is_identity());
        assert_eq!(sorted_rows(&project, &rows, &SortSpec::by(Field::Id, false)), rows);
    }

    #[test]
    fn renumbering_moves_the_tasks_and_keeps_their_unique_ids() {
        let project = plan();
        let tasks = renumbered(&project, &SortSpec::by(Field::Name, false));
        let order: Vec<&str> = tasks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(order, ["Phase A", "a mid", "a tiny", "Phase B", "b long", "b short"]);
        assert_eq!(tasks[0].id, project.tasks[3].id);
    }

    #[test]
    fn every_built_in_table_names_real_columns_and_an_edited_copy_wins() {
        for table in built_in_tables(false) {
            assert!(!table.columns.is_empty(), "{} has no columns", table.name);
        }
        let names: Vec<String> = built_in_tables(false).into_iter().map(|t| t.name).collect();
        for wanted in [
            "Entry", "Cost", "Work", "Schedule", "Tracking", "Variance", "Summary", "Usage", "Baseline",
            "Earned Value", "Earned Value Cost Indicators", "Earned Value Schedule Indicators",
            "Constraint Dates", "Delay", "Export", "Hyperlink", "Rollup Table",
        ] {
            assert!(names.iter().any(|n| n == wanted), "missing {wanted}");
        }
        let mut library = TableLibrary::default();
        assert!(library.is_empty());
        let mut cost = library.table("cost", false).unwrap();
        cost.columns.truncate(2);
        library.save_table(cost);
        assert_eq!(library.table("Cost", false).unwrap().columns.len(), 2);
        assert_eq!(library.all_tables(false).len(), built_in_tables(false).len());
        assert!(library.delete_table("Cost", false));
        assert_eq!(library.table("Cost", false).unwrap().columns.len(), 8);
        assert!(is_built_in("Delay", false));
        assert!(!is_built_in("Delay", true));
    }

    #[test]
    fn engine_fields_in_the_built_in_tables_are_fields_the_engine_has() {
        // Names the app resolves itself, because only it has those fields.
        let app_only = [
            "TaskType", "Priority", "LevelingDelay", "ActualDuration", "RemainingDuration",
            "PercentWorkComplete", "Stop", "Resume",
        ];
        for table in built_in_tables(false) {
            for column in table.columns {
                assert!(
                    app_only.contains(&column.field.as_str()) || Field::named(&column.field).is_some(),
                    "{}: {} is not a field",
                    table.name,
                    column.field
                );
            }
        }
    }

    #[test]
    fn a_sort_is_saved_with_the_plan_and_an_old_plan_has_none() {
        let library: TableLibrary = serde_json::from_str("{}").unwrap();
        assert!(library.sort.is_none());
        let library = TableLibrary { sort: Some(SortSpec::by(Field::Finish, true)), ..TableLibrary::default() };
        let text = serde_json::to_string(&library).unwrap();
        let back: TableLibrary = serde_json::from_str(&text).unwrap();
        assert_eq!(back, library);
    }

    #[test]
    fn a_table_and_view_saved_before_the_new_settings_read_and_save_unchanged() {
        let table = r#"{"name":"Mine","for_resources":false,"columns":[{"field":"Name","title":"","width":200.0}]}"#;
        let read: TableDefinition = serde_json::from_str(table).unwrap();
        assert!(read.lock_first_column);
        assert!(read.columns[0].wrap_header);
        assert_eq!(read.columns[0].align_data, None);
        assert_eq!(serde_json::to_string(&read).unwrap(), table);

        let view = r#"{"name":"Mine","screen":"Gantt Chart","table":"Entry","filter":"","group":"","details":null}"#;
        let read: ViewDefinition = serde_json::from_str(view).unwrap();
        assert!(read.show_in_menu);
        assert!(!read.highlight_filter);
        assert_eq!(serde_json::to_string(&read).unwrap(), view);
    }

    #[test]
    fn the_new_table_and_view_settings_are_kept_when_changed() {
        let mut table = TableDefinition::new("Mine", false, vec![TableColumn::new("Name", "", 0.0)]);
        table.lock_first_column = false;
        table.columns[0].align_data = Some(ColumnAlign::Right);
        table.columns[0].align_title = Some(ColumnAlign::Left);
        table.columns[0].wrap_header = false;
        let back: TableDefinition = serde_json::from_str(&serde_json::to_string(&table).unwrap()).unwrap();
        assert_eq!(back, table);
        let view = ViewDefinition { name: "V".into(), show_in_menu: false, highlight_filter: true, ..Default::default() };
        let back: ViewDefinition = serde_json::from_str(&serde_json::to_string(&view).unwrap()).unwrap();
        assert_eq!(back, view);
    }
}

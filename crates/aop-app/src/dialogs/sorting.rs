//! Sort By, and the View tab's Sort and Outline menus.
//!
//! Owned by the editing work (Package 9 in `docs/MSP-PARITY.md`). The
//! ribbon takes both menus' rows from here, so Show Level 1 to 9 and a
//! view-only sort can be added without the ribbon changing.
//!
//! A sort is Project's: it orders the rows the views show and leaves the
//! task IDs alone, unless Sort By is told to renumber the tasks for good. The
//! sort is kept in the plan (`aop_core::tables::TableLibrary::sort`), as
//! Project saves it with the view, so it is an edit that Undo takes back and
//! the change log records.

use gpui::{App, Context, Entity, FocusHandle, Window, div, prelude::*, px};

use aop_core::Field;
use aop_core::tables::{SortKey, SortSpec};

use crate::controls::{Button, Checkbox, Choice, MenuOption, Select};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::keymap::Action;
use crate::state::{AppState, Dialog, Edit};
use crate::workspace::{Shared, run_action};

/// The rows of the View tab's Sort menu, Project's own.
pub fn sort_menu() -> Vec<MenuOption> {
    vec![
        MenuOption::new("sort", "by Start Date", "start"),
        MenuOption::new("sort", "by Finish Date", "finish"),
        MenuOption::new("sort", "by Priority", "priority"),
        MenuOption::new("sort", "by Cost", "cost"),
        MenuOption::new("sort", "by ID", "id"),
        MenuOption::separator(),
        MenuOption::new("sort", "Sort By...", "by"),
    ]
}

/// The sort a Sort menu row stands for. Project sorts Priority and Cost
/// from the largest down and the dates from the earliest up.
fn menu_sort(value: &str) -> Option<SortSpec> {
    Some(match value {
        "start" => SortSpec::by(Field::Start, false),
        "finish" => SortSpec::by(Field::Finish, false),
        "priority" => SortSpec::by(Field::TaskPriority, true),
        "cost" => SortSpec::by(Field::Cost, true),
        "id" => SortSpec::by(Field::Id, false),
        _ => return None,
    })
}

/// Act on a row of the Sort menu.
pub fn pick_sort(state: &Entity<AppState>, value: &str, cx: &mut App) {
    match menu_sort(value) {
        Some(spec) => state.edit(cx, |s| s.set_view_sort(spec)),
        None => state.edit(cx, |s| s.dialog = Some(Dialog::SortBy)),
    }
}

/// The rows of the View tab's Outline menu: the commands it had, then
/// Project's Show Level rows.
pub fn outline_menu() -> Vec<MenuOption> {
    let mut rows = vec![
        MenuOption::new("outline", "All Subtasks", "expand"),
        MenuOption::new("outline", "Hide Subtasks", "hide"),
        MenuOption::new("outline", "Collapse all", "collapse"),
        MenuOption::separator(),
        MenuOption::new("outline", "Indent selection", "indent"),
        MenuOption::new("outline", "Outdent selection", "outdent"),
        MenuOption::separator(),
    ];
    for level in 1..=9 {
        rows.push(MenuOption::new("outline", &format!("Level {level}"), &format!("level{level}")));
    }
    rows
}

/// Act on a row of the Outline menu.
pub fn pick_outline(state: &Entity<AppState>, value: &str, cx: &mut App) {
    if let Some(level) = value.strip_prefix("level").and_then(|n| n.parse::<u16>().ok()) {
        state.edit(cx, |s| s.show_outline_level(level));
        return;
    }
    match value {
        "collapse" => run_action(state, Action::CollapseAll, cx),
        "hide" => run_action(state, Action::HideSubtasks, cx),
        "indent" => run_action(state, Action::Indent, cx),
        "outdent" => run_action(state, Action::Outdent, cx),
        _ => run_action(state, Action::ExpandAll, cx),
    }
}

impl AppState {
    /// Sort the task views, leaving the IDs alone. Sorting by ID with the
    /// outline kept takes the sort away, as Project's Reset does.
    pub fn set_view_sort(&mut self, spec: SortSpec) {
        let wanted = (!spec.is_identity()).then_some(spec);
        if self.project.tables.sort == wanted {
            return;
        }
        self.checkpoint_unscripted();
        self.status = match &wanted {
            Some(spec) => format!("Sorted by {}", sort_caption(spec)),
            None => "Sorted by ID".to_string(),
        };
        self.project.tables.sort = wanted;
    }

    /// Sort By with "Permanently renumber tasks": the tasks move, so their
    /// IDs follow the sort, and the view goes back to ID order. Subtasks stay
    /// under their summaries; links name tasks by unique ID, so they hold.
    pub fn renumber_by(&mut self, spec: &SortSpec) {
        if self.project.tasks.len() < 2 {
            return;
        }
        self.checkpoint_unscripted();
        self.project.tasks = aop_core::tables::renumbered(&self.project, spec);
        self.project.tables.sort = None;
        self.selection.clear();
        self.reschedule();
        self.status = format!("Renumbered by {}", sort_caption(spec));
    }

    /// Project's Outline, Show Level n: every summary at level n or deeper is
    /// collapsed and every one above it expanded, so the outline shows down
    /// to level n.
    pub fn show_outline_level(&mut self, level: u16) {
        let wanted: Vec<bool> = (0..self.project.tasks.len())
            .map(|index| self.project.is_summary(index) && self.project.tasks[index].outline_level + 1 >= level)
            .collect();
        if self.project.tasks.iter().zip(&wanted).all(|(task, collapse)| task.collapsed == *collapse) {
            return;
        }
        self.checkpoint_unscripted();
        for (task, collapse) in self.project.tasks.iter_mut().zip(wanted) {
            task.collapsed = collapse;
        }
        self.selection.clear();
        self.status = format!("Showing outline level {level}");
    }
}

fn sort_caption(spec: &SortSpec) -> String {
    spec.keys.iter().map(|key| key.field.label()).collect::<Vec<_>>().join(", then ")
}

/// The fields Sort By offers: every column's field, Priority included.
fn sort_fields() -> Vec<Field> {
    Field::ALL.into_iter().filter(|f| *f != Field::Indicators).chain([Field::TaskPriority]).collect()
}

fn field_choices(optional: bool) -> Vec<Choice> {
    optional
        .then(|| Choice::new("", "(none)"))
        .into_iter()
        .chain(sort_fields().into_iter().map(|field| Choice::new(format!("{field:?}"), field.label())))
        .collect()
}

/// Sort By: up to three fields, each up or down, the outline kept or not,
/// and the choice to renumber the tasks for good.
pub struct SortByDialog {
    shared: Shared,
    focus: FocusHandle,
    keys: [Option<SortKey>; 3],
    renumber: bool,
    keep_outline: bool,
}

impl SortByDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let spec = shared
            .state
            .read(cx)
            .project
            .tables
            .sort
            .clone()
            .unwrap_or_else(|| SortSpec::by(Field::Id, false));
        let mut keys = [None; 3];
        for (slot, key) in keys.iter_mut().zip(spec.keys) {
            *slot = Some(key);
        }
        Self { shared: shared.clone(), focus, keys, renumber: false, keep_outline: spec.keep_outline }
    }

    fn spec(&self) -> SortSpec {
        let keys: Vec<SortKey> = self.keys.iter().flatten().copied().collect();
        let keys = if keys.is_empty() { vec![SortKey { field: Field::Id, descending: false }] } else { keys };
        SortSpec { keys, keep_outline: self.keep_outline || self.renumber }
    }

    fn sort(&mut self, cx: &mut Context<Self>) {
        let spec = self.spec();
        let renumber = self.renumber;
        self.shared.state.edit(cx, |s| {
            if renumber {
                s.renumber_by(&spec);
            } else {
                s.set_view_sort(spec);
            }
            s.dialog = None;
        });
    }

    fn key_row(&self, slot: usize, cx: &mut Context<Self>) -> gpui::Div {
        let this = cx.entity().downgrade();
        let key = self.keys[slot];
        let (picker, up, down) = (this.clone(), this.clone(), this.clone());
        let value = key.map(|k| format!("{:?}", k.field)).unwrap_or_default();
        let descending = key.is_some_and(|k| k.descending);
        let caption = if slot == 0 { "Sort by" } else { "Then by" };
        let direction = |id: &'static str, label: &'static str, on: bool, desc: bool, target: gpui::WeakEntity<Self>| {
            Checkbox::new((id, slot), on).label(label).on_toggle(move |_, _, cx| {
                let _ = target.update(cx, |t, cx| {
                    if let Some(key) = t.keys[slot].as_mut() {
                        key.descending = desc;
                    }
                    cx.notify();
                });
            })
        };
        div().child(labelled(
            caption,
            70.0,
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(div().w(px(220.0)).child(Select::new(("sort-field", slot), value, field_choices(slot > 0)).on_change(
                    move |value, _, cx| {
                        let field = Field::named(value);
                        let _ = picker.update(cx, |t, cx| {
                            t.keys[slot] = field.map(|field| SortKey {
                                field,
                                descending: t.keys[slot].is_some_and(|k| k.descending),
                            });
                            cx.notify();
                        });
                    },
                )))
                .child(direction("sort-asc", "Ascending", key.is_some() && !descending, false, up))
                .child(direction("sort-desc", "Descending", descending, true, down)),
            cx,
        ))
    }
}

impl Render for SortByDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();
        let (renumbering, keeping, resetting) = (this.clone(), this.clone(), this.clone());
        let body = div()
            .child(self.key_row(0, cx))
            .child(self.key_row(1, cx))
            .child(self.key_row(2, cx))
            .child(
                div()
                    .mt(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(Checkbox::new("sort-renumber", self.renumber).label("Permanently renumber tasks").on_toggle(
                        move |on, _, cx| {
                            let _ = renumbering.update(cx, |t, cx| {
                                t.renumber = on;
                                cx.notify();
                            });
                        },
                    ))
                    .child(
                        Checkbox::new("sort-outline", self.keep_outline || self.renumber)
                            .label("Keep outline structure")
                            .on_toggle(move |on, _, cx| {
                                let _ = keeping.update(cx, |t, cx| {
                                    if !t.renumber {
                                        t.keep_outline = on;
                                    }
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .child(note(
                if self.renumber {
                    "The tasks move and take new IDs. Subtasks stay under their summaries."
                } else {
                    "The rows are shown in this order; the task IDs do not change."
                },
                false,
                cx,
            ));
        let closing = state.clone();
        let foot = vec![
            Button::new("sort-reset", "Reset")
                .on_click(move |_, _, cx| {
                    let _ = resetting.update(cx, |t, cx| {
                        t.keys = [Some(SortKey { field: Field::Id, descending: false }), None, None];
                        t.keep_outline = true;
                        t.renumber = false;
                        cx.notify();
                    });
                })
                .into_any_element(),
            Button::new("sort-go", "Sort").primary().on_click(cx.listener(|t, _, _, cx| t.sort(cx))).into_any_element(),
            Button::new("sort-cancel", "Cancel")
                .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
                .into_any_element(),
        ];
        frame("Sort", 560.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> AppState {
        let mut state = AppState::new();
        for name in ["Charlie", "Alpha", "Bravo"] {
            state.append_task(name);
        }
        state.write_unscripted();
        state
    }

    fn shown(state: &AppState) -> Vec<String> {
        state.visible_rows().iter().map(|&i| state.project.tasks[i].name.clone()).collect()
    }

    #[test]
    fn a_view_sort_orders_the_rows_and_leaves_the_ids_alone() {
        let mut state = plan();
        state.set_view_sort(SortSpec::by(Field::Name, false));
        state.write_unscripted();
        assert_eq!(shown(&state), ["Alpha", "Bravo", "Charlie"]);
        assert_eq!(state.project.tasks[0].name, "Charlie", "the tasks keep their IDs");
        assert!(state.project.history.recent(1).any(|change| change.summary.starts_with("Sorted by")));
        state.set_view_sort(SortSpec::by(Field::Id, false));
        assert_eq!(shown(&state), ["Charlie", "Alpha", "Bravo"]);
        assert!(state.project.tables.sort.is_none());
    }

    #[test]
    fn renumbering_moves_the_tasks_and_undo_moves_them_back() {
        let mut state = plan();
        state.renumber_by(&SortSpec::by(Field::Name, true));
        state.write_unscripted();
        let names: Vec<&str> = state.project.tasks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Charlie", "Bravo", "Alpha"]);
        state.renumber_by(&SortSpec::by(Field::Name, false));
        state.write_unscripted();
        assert_eq!(state.project.tasks[0].name, "Alpha");
        state.undo();
        assert_eq!(state.project.tasks[0].name, "Charlie");
    }

    #[test]
    fn show_level_collapses_summaries_at_and_below_the_level() {
        let mut state = plan();
        state.project.tasks[1].outline_level = 1;
        state.project.tasks[2].outline_level = 2;
        state.show_outline_level(1);
        assert!(state.project.tasks[0].collapsed);
        assert_eq!(shown(&state), ["Charlie"]);
        state.show_outline_level(2);
        assert!(!state.project.tasks[0].collapsed && state.project.tasks[1].collapsed);
        assert_eq!(shown(&state), ["Charlie", "Alpha"]);
        state.show_outline_level(9);
        assert_eq!(shown(&state).len(), 3);
    }

    #[test]
    fn the_sort_menu_sorts_priority_and_cost_from_the_top() {
        assert_eq!(menu_sort("priority"), Some(SortSpec::by(Field::TaskPriority, true)));
        assert!(menu_sort("id").is_some_and(|spec| spec.is_identity()));
        assert_eq!(menu_sort("by"), None);
    }
}

//! Find and Replace, as Project's dialogs have them: find what, in which
//! field, with which test, searching down or up, matching case or not; and
//! with Replace, replace with, Replace and Replace All.
//!
//! Finding reads every field the table can show, formatted the way the table
//! shows it. Replacing writes through the same commits the table's cells use,
//! so a replaced Duration or Start is scheduled exactly as a typed one is, and
//! Replace All is one step to undo.

use gpui::{App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Window, div, prelude::*, px};

use aop_core::Field;

use crate::controls::{Button, Checkbox, Choice, Select, TextInput};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use aop_core::filter::{Test, passes_test};
use crate::state::{AppState, Column, Edit};
use crate::workspace::Shared;

/// What to look for, and how.
#[derive(Debug, Clone, PartialEq)]
pub struct Search {
    pub what: String,
    pub field: Field,
    pub test: Test,
    pub down: bool,
    pub match_case: bool,
}

/// The fields Replace can write, and the cell commit each goes through.
/// `None` for Notes, which has no cell editor and is written directly.
fn replaceable(field: Field) -> Option<Option<Column>> {
    Some(match field {
        Field::Name => Some(Column::Name),
        Field::Duration => Some(Column::Duration),
        Field::Start => Some(Column::Start),
        Field::Finish => Some(Column::Finish),
        Field::Predecessors => Some(Column::Predecessors),
        Field::Successors => Some(Column::Successors),
        Field::ResourceNames => Some(Column::Resources),
        Field::Notes => None,
        _ => return None,
    })
}

fn matches(cell: &str, search: &Search, date_format: &str) -> bool {
    if search.match_case {
        match search.test {
            Test::Contains => return cell.contains(&search.what),
            Test::NotContains => return !cell.contains(&search.what),
            Test::Equals => return cell.trim() == search.what.trim(),
            Test::NotEquals => return cell.trim() != search.what.trim(),
            _ => {}
        }
    }
    passes_test(cell, search.test, &search.what, "", date_format)
}

/// `cell` with `what` replaced by `with`: every occurrence for a contains
/// search, the whole value otherwise.
fn replaced(cell: &str, search: &Search, with: &str) -> String {
    if search.test != Test::Contains || search.what.is_empty() {
        return with.to_string();
    }
    if search.match_case {
        return cell.replace(&search.what, with);
    }
    let lower = cell.to_lowercase();
    let needle = search.what.to_lowercase();
    // Lower-casing can change a character's length in bytes, and then the
    // positions found in the lowered text are not positions in the cell.
    if lower.len() != cell.len() {
        return cell.replace(&search.what, with);
    }
    let mut out = String::new();
    let mut at = 0;
    while let Some(found) = lower[at..].find(&needle) {
        let start = at + found;
        out.push_str(&cell[at..start]);
        out.push_str(with);
        at = start + needle.len();
    }
    out.push_str(&cell[at..]);
    out
}

impl AppState {
    /// Select the next row, after the selected one, that matches. Wraps
    /// round the plan, as Project's Find Next does.
    pub fn find_next(&mut self, search: &Search) -> bool {
        let rows = self.visible_rows();
        if rows.is_empty() {
            self.status = "Nothing to search.".into();
            return false;
        }
        let format = self.date_pattern();
        let here = self.primary().and_then(|row| rows.iter().position(|r| *r == row));
        let n = rows.len();
        let order: Vec<usize> = (1..=n)
            .map(|step| match (here, search.down) {
                (Some(h), true) => (h + step) % n,
                (Some(h), false) => (h + n * 2 - step) % n,
                (None, true) => (step - 1) % n,
                (None, false) => (n - step) % n,
            })
            .collect();
        let found = order
            .into_iter()
            .map(|at| rows[at])
            .find(|&row| matches(&search.field.value(&self.project, row, format), search, format));
        match found {
            Some(row) => {
                self.select(row);
                self.scroll_to_task();
                self.status = format!("Found in row {}", row + 1);
                true
            }
            None => {
                self.status = format!("Project cannot find \"{}\" in {}.", search.what, search.field.label());
                false
            }
        }
    }

    /// Replace in one row, if it matches and the field can be written.
    fn replace_row(&mut self, row: usize, search: &Search, with: &str) -> bool {
        let Some(column) = replaceable(search.field) else {
            return false;
        };
        let format = self.date_pattern();
        let cell = search.field.value(&self.project, row, format);
        if !matches(&cell, search, format) {
            return false;
        }
        let value = replaced(&cell, search, with);
        match column {
            Some(column) => self.commit_cell(row, column, &value),
            None => {
                self.checkpoint_unscripted();
                if let Some(task) = self.project.tasks.get_mut(row) {
                    task.notes = value;
                }
            }
        }
        true
    }

    /// Replace in the selected row, then find the next match.
    pub fn replace_current(&mut self, search: &Search, with: &str) {
        if replaceable(search.field).is_none() {
            self.status = format!("{} cannot be replaced.", search.field.label());
            return;
        }
        if let Some(row) = self.primary() {
            self.replace_row(row, search, with);
        }
        self.find_next(search);
    }

    /// Replace in every matching row, as one step.
    pub fn replace_all(&mut self, search: &Search, with: &str) -> usize {
        if replaceable(search.field).is_none() {
            self.status = format!("{} cannot be replaced.", search.field.label());
            return 0;
        }
        let rows = self.visible_rows();
        let count = self.as_one_step(|s| rows.into_iter().filter(|&row| s.replace_row(row, search, with)).count());
        self.status = format!("Replaced {count} occurrence{}", if count == 1 { "" } else { "s" });
        count
    }
}

/// The tests Find offers: Project's Find has these six.
const FIND_TESTS: [Test; 6] =
    [Test::Contains, Test::Equals, Test::NotEquals, Test::NotContains, Test::Greater, Test::Less];

pub struct FindDialog {
    shared: Shared,
    focus: FocusHandle,
    replace: bool,
    what: Entity<TextInput>,
    with: Entity<TextInput>,
    field: Field,
    test: Test,
    down: bool,
    match_case: bool,
}

impl FindDialog {
    pub fn new(shared: &Shared, replace: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let what = cx.new(|cx| TextInput::new("", cx));
        let focus = what.read(cx).focus_handle(cx);
        take_focus(&focus, window, cx);
        Self {
            shared: shared.clone(),
            focus,
            replace,
            what,
            with: cx.new(|cx| TextInput::new("", cx)),
            field: Field::Name,
            test: Test::Contains,
            down: true,
            match_case: false,
        }
    }

    fn search(&self, cx: &App) -> Search {
        Search {
            what: self.what.read(cx).text().to_string(),
            field: self.field,
            test: self.test,
            down: self.down,
            match_case: self.match_case,
        }
    }

    fn find_next(&mut self, cx: &mut Context<Self>) {
        let search = self.search(cx);
        self.shared.state.edit(cx, |s| {
            s.find_next(&search);
        });
    }
}

impl Focusable for FindDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FindDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();
        let (pick_field, pick_test, pick_dir, tick) = (this.clone(), this.clone(), this.clone(), this.clone());
        let can_replace = replaceable(self.field).is_some();

        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    this.find_next(cx);
                    cx.stop_propagation();
                }
            }))
            .child(labelled("Find what:", 100.0, self.what.clone(), cx));
        if self.replace {
            body = body.child(labelled("Replace with:", 100.0, self.with.clone(), cx));
        }
        body = body
            .child(labelled(
                "Look in field:",
                100.0,
                Select::new(
                    "find-field",
                    format!("{}", Field::ALL.iter().position(|f| *f == self.field).unwrap_or(0)),
                    Field::ALL.iter().enumerate().map(|(i, f)| Choice::new(i.to_string(), f.label())).collect(),
                )
                .on_change(move |v, _, cx| {
                    if let Some(field) = v.parse::<usize>().ok().and_then(|i| Field::ALL.get(i).copied()) {
                        let _ = pick_field.update(cx, |t, cx| {
                            t.field = field;
                            cx.notify();
                        });
                    }
                }),
                cx,
            ))
            .child(labelled(
                "Test:",
                100.0,
                Select::new("find-test", self.test.label(), FIND_TESTS.iter().map(|t| Choice::plain(t.label())).collect())
                    .on_change(move |v, _, cx| {
                        if let Some(test) = Test::from_label(v) {
                            let _ = pick_test.update(cx, |t, cx| {
                                t.test = test;
                                cx.notify();
                            });
                        }
                    }),
                cx,
            ))
            .child(labelled(
                "Search:",
                100.0,
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.0))
                    .child(
                        Select::new("find-dir", if self.down { "Down" } else { "Up" }, vec![Choice::plain("Down"), Choice::plain("Up")])
                            .width(100.0)
                            .on_change(move |v, _, cx| {
                                let down = v == "Down";
                                let _ = pick_dir.update(cx, |t, cx| {
                                    t.down = down;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(Checkbox::new("find-case", self.match_case).label("Match case").on_toggle(move |on, _, cx| {
                        let _ = tick.update(cx, |t, cx| {
                            t.match_case = on;
                            cx.notify();
                        });
                    })),
                cx,
            ));
        if self.replace && !can_replace {
            body = body.child(note(format!("{} is worked out by the schedule and cannot be replaced.", self.field.label()), true, cx));
        }
        let status = state.read(cx).status.clone();
        body = body.child(note(status, false, cx));

        let mut foot = Vec::new();
        if self.replace {
            foot.push(
                Button::new("find-replace-all", "Replace All")
                    .disabled(!can_replace)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let (search, with) = (this.search(cx), this.with.read(cx).text().to_string());
                        this.shared.state.edit(cx, |s| {
                            s.replace_all(&search, &with);
                        });
                    }))
                    .into_any_element(),
            );
            foot.push(
                Button::new("find-replace", "Replace")
                    .disabled(!can_replace)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let (search, with) = (this.search(cx), this.with.read(cx).text().to_string());
                        this.shared.state.edit(cx, |s| s.replace_current(&search, &with));
                    }))
                    .into_any_element(),
            );
        } else {
            let to_replace = state.clone();
            foot.push(
                Button::new("find-to-replace", "Replace...")
                    .on_click(move |_, _, cx| {
                        to_replace.edit(cx, |s| s.dialog = Some(crate::state::Dialog::FindReplace { replace: true }))
                    })
                    .into_any_element(),
            );
        }
        foot.push(Button::new("find-next", "Find Next").primary().on_click(cx.listener(|this, _, _, cx| this.find_next(cx))).into_any_element());
        let close = state.clone();
        foot.push(Button::new("find-close", "Close").on_click(move |_, _, cx| close.edit(cx, |s| s.dialog = None)).into_any_element());

        frame(if self.replace { "Replace" } else { "Find" }, 480.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(what: &str, test: Test) -> Search {
        Search { what: what.into(), field: Field::Name, test, down: true, match_case: false }
    }

    fn plan() -> AppState {
        let mut state = AppState::new();
        for name in ["Pour slab", "Frame walls", "Pour roof"] {
            state.append_task(name);
        }
        state
    }

    #[test]
    fn find_next_moves_down_and_wraps() {
        let mut state = plan();
        let s = search("pour", Test::Contains);
        assert!(state.find_next(&s));
        let first = state.primary().unwrap();
        assert!(state.find_next(&s));
        let second = state.primary().unwrap();
        assert_ne!(first, second);
        assert!(state.find_next(&s));
        assert_eq!(state.primary(), Some(first));
        assert!(!state.find_next(&search("concrete", Test::Contains)));
    }

    #[test]
    fn replace_all_keeps_the_case_of_the_rest_and_is_one_step() {
        let mut state = plan();
        let count = state.replace_all(&search("POUR", Test::Contains), "Cast");
        assert_eq!(count, 2);
        let names: Vec<&str> = state.project.tasks.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"Cast slab") && names.contains(&"Cast roof"));
        state.undo();
        assert!(state.project.tasks.iter().any(|t| t.name == "Pour slab"));
        assert!(state.project.tasks.iter().any(|t| t.name == "Pour roof"));
    }

    #[test]
    fn a_calculated_field_is_not_replaced() {
        let mut state = plan();
        let mut s = search("1", Test::Contains);
        s.field = Field::TotalSlack;
        assert_eq!(state.replace_all(&s, "2"), 0);
    }
}

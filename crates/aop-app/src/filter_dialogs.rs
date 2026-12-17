//! More Filters and More Groups, with the Filter Definition and Group
//! Definition forms each opens for New, Edit and Copy.
//!
//! The lists hold Project's built-in filters and groups first and the ones
//! the planner defined after them. A filter that asks a question before it
//! applies (Date Range, Task Range, Using Resource) asks it on the same page,
//! under the list, rather than in a second dialog.

use gpui::{AnyElement, App, Context, Entity, FocusHandle, Focusable, Window, div, prelude::*, px};

use aop_core::Field;
use aop_core::grouping::GroupBy;

use crate::controls::{Button, Checkbox, Choice, Select, TextInput};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use aop_core::filter::{FilterDef, FilterRow, GroupDef, Test};

use crate::filters::{BUILT_IN_GROUPS, BuiltIn, FilterKind, Params, ResourceFilter, ResourceFilterApplied, built_in_group};
use crate::state::{Edit, parse_date};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

fn input(text: impl Into<String>, cx: &mut App) -> Entity<TextInput> {
    let text = text.into();
    cx.new(|cx| {
        let mut input = TextInput::new("", cx);
        input.set_text(text, cx);
        input
    })
}

fn field_choices() -> Vec<Choice> {
    Field::ALL.iter().enumerate().map(|(i, f)| Choice::new(i.to_string(), f.label())).collect()
}

fn field_key(field: Field) -> String {
    Field::ALL.iter().position(|f| *f == field).unwrap_or(0).to_string()
}

fn field_from(key: &str) -> Option<Field> {
    key.parse::<usize>().ok().and_then(|i| Field::ALL.get(i).copied())
}

/// One row of a list: its caption, whether it is picked, and what picking
/// it does.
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

fn list_box(rows: Vec<AnyElement>, cx: &App) -> AnyElement {
    let c = *cx.colours();
    div()
        .id("more-list")
        .h(px(240.0))
        .overflow_y_scroll()
        .border_1()
        .border_color(c.line)
        .rounded(px(4.0))
        .p(px(3.0))
        .children(rows)
        .into_any_element()
}

// ------------------------------------------------------------ More Filters

#[derive(Debug, Clone, Copy, PartialEq)]
enum Picked {
    BuiltIn(BuiltIn),
    Custom(usize),
    /// Over a resource view the list is Project's resource filters.
    Resource(ResourceFilter),
}

/// A row of the Filter Definition form.
struct RowEdit {
    and: bool,
    field: Field,
    test: Test,
    value: Entity<TextInput>,
    upper: Entity<TextInput>,
}

struct Definition {
    /// The name it was saved under, when editing rather than creating.
    original: Option<String>,
    name: Entity<TextInput>,
    rows: Vec<RowEdit>,
    show_summary_rows: bool,
}

pub struct FiltersDialog {
    shared: Shared,
    focus: FocusHandle,
    picked: Picked,
    from: Entity<TextInput>,
    to: Entity<TextInput>,
    first_id: Entity<TextInput>,
    last_id: Entity<TextInput>,
    amount: Entity<TextInput>,
    /// Group's question: which group.
    group_name: Entity<TextInput>,
    resource: Option<usize>,
    defining: Option<Definition>,
    problem: Option<String>,
}

impl FiltersDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let picked = if crate::views::forms::is_resource_view(shared.state.read(cx).view) {
            Picked::Resource(crate::filters::resource_view().filter.map_or(ResourceFilter::AllResources, |f| f.which))
        } else {
            Picked::BuiltIn(BuiltIn::AllTasks)
        };
        Self {
            shared: shared.clone(),
            focus,
            picked,
            from: input("", cx),
            to: input("", cx),
            first_id: input("1", cx),
            last_id: input("1", cx),
            amount: input("0", cx),
            group_name: input("", cx),
            resource: None,
            defining: None,
            problem: None,
        }
    }

    /// The picked filter with its questions answered, or what is missing.
    fn chosen(&self, cx: &App) -> Result<FilterKind, String> {
        match self.picked {
            // Resource filters are answered by `chosen_resource`.
            Picked::Resource(_) => Err("Pick a task filter.".into()),
            Picked::Custom(i) => self
                .shared
                .state
                .read(cx)
                .project
                .filters
                .get(i)
                .cloned()
                .map(FilterKind::Custom)
                .ok_or_else(|| "That filter is no longer defined.".to_string()),
            Picked::BuiltIn(which) => {
                let mut params = Params::default();
                if which.asks_dates() {
                    params.from = parse_date(self.from.read(cx).text());
                    params.to = parse_date(self.to.read(cx).text());
                    if params.from.is_none() || params.to.is_none() {
                        return Err("Type both dates.".into());
                    }
                }
                if which.asks_date() {
                    params.from = parse_date(self.from.read(cx).text());
                    if params.from.is_none() {
                        return Err("Type a date.".into());
                    }
                }
                if which.asks_resource() {
                    let s = self.shared.state.read(cx);
                    params.resource = self.resource.and_then(|i| s.project.resources.get(i)).map(|r| r.id);
                    if params.resource.is_none() {
                        return Err("Show tasks using: pick a resource.".into());
                    }
                }
                match which {
                    BuiltIn::TaskRange => {
                        let id = |i: &Entity<TextInput>| i.read(cx).text().trim().parse::<usize>().ok();
                        match (id(&self.first_id), id(&self.last_id)) {
                            (Some(a), Some(b)) => {
                                params.first_id = a;
                                params.last_id = b;
                            }
                            _ => return Err("Show tasks with IDs from and to: type two task IDs.".into()),
                        }
                    }
                    BuiltIn::CostGreaterThan => {
                        let typed: String =
                            self.amount.read(cx).text().chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
                        match typed.parse::<f64>() {
                            Ok(amount) => params.amount = amount,
                            Err(_) => return Err("Show tasks that cost more than: type an amount.".into()),
                        }
                    }
                    _ => {}
                }
                Ok(FilterKind::BuiltIn(which, params))
            }
        }
    }

    /// The picked resource filter with its question answered, or what is
    /// missing.
    fn chosen_resource(&self, which: ResourceFilter, highlight: bool, cx: &App) -> Result<ResourceFilterApplied, String> {
        let mut applied = ResourceFilterApplied { which, highlight, ..Default::default() };
        match which {
            ResourceFilter::Group => {
                applied.text = self.group_name.read(cx).text().trim().to_string();
                if applied.text.is_empty() {
                    return Err("Group name: type the group to show.".into());
                }
            }
            ResourceFilter::ResourceRange => {
                let id = |i: &Entity<TextInput>| i.read(cx).text().trim().parse::<usize>().ok();
                match (id(&self.first_id), id(&self.last_id)) {
                    (Some(a), Some(b)) => {
                        applied.first = a;
                        applied.last = b;
                    }
                    _ => return Err("Show resources with IDs from and to: type two resource IDs.".into()),
                }
            }
            _ => {}
        }
        Ok(applied)
    }

    fn apply(&mut self, highlight: bool, cx: &mut Context<Self>) {
        if let Picked::Resource(which) = self.picked {
            match self.chosen_resource(which, highlight, cx) {
                Ok(applied) => {
                    let filter = (which != ResourceFilter::AllResources).then_some(applied);
                    crate::filters::set_resource_view(&self.shared.state, cx, |v| v.filter = filter);
                    self.shared.state.edit(cx, |s| s.dialog = None);
                }
                Err(problem) => {
                    self.problem = Some(problem);
                    cx.notify();
                }
            }
            return;
        }
        match self.chosen(cx) {
            Ok(kind) => self.shared.state.edit(cx, |s| {
                s.apply_filter(kind, highlight);
                s.dialog = None;
            }),
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
            }
        }
    }

    fn open_definition(&mut self, from: Option<FilterDef>, copy: bool, cx: &mut Context<Self>) {
        let def = from.unwrap_or(FilterDef { name: "Filter 1".into(), rows: vec![FilterRow::default()], show_summary_rows: true });
        let name = if copy { format!("Copy of {}", def.name) } else { def.name.clone() };
        let rows = def
            .rows
            .iter()
            .map(|row| RowEdit { and: row.and, field: row.field, test: row.test, value: input(row.value.clone(), cx), upper: input(row.upper.clone(), cx) })
            .collect();
        self.defining = Some(Definition {
            original: (!copy).then_some(def.name).filter(|_| self.is_custom()),
            name: input(name, cx),
            rows,
            show_summary_rows: def.show_summary_rows,
        });
        self.problem = None;
        cx.notify();
    }

    fn is_custom(&self) -> bool {
        matches!(self.picked, Picked::Custom(_))
    }

    fn picked_definition(&self, cx: &App) -> Option<FilterDef> {
        match self.picked {
            Picked::Custom(i) => self.shared.state.read(cx).project.filters.get(i).cloned(),
            Picked::BuiltIn(_) | Picked::Resource(_) => None,
        }
    }

    fn save_definition(&mut self, cx: &mut Context<Self>) {
        let Some(def) = self.defining.as_ref() else {
            return;
        };
        let name = def.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.problem = Some("A filter needs a name.".into());
            cx.notify();
            return;
        }
        let rows: Vec<FilterRow> = def
            .rows
            .iter()
            .map(|r| FilterRow {
                and: r.and,
                field: r.field,
                test: r.test,
                value: r.value.read(cx).text().to_string(),
                upper: r.upper.read(cx).text().to_string(),
            })
            .collect();
        let made = FilterDef { name: name.clone(), rows, show_summary_rows: def.show_summary_rows };
        let original = def.original.clone();
        self.shared.state.edit(cx, |s| {
            if let Some(old) = original.filter(|old| *old != name) {
                s.delete_filter_definition(&old);
            }
            s.save_filter_definition(made);
        });
        let at = self.shared.state.read(cx).project.filters.iter().position(|f| f.name == name);
        if let Some(at) = at {
            self.picked = Picked::Custom(at);
        }
        self.defining = None;
        self.problem = None;
        cx.notify();
    }

    fn definition_form(&self, def: &Definition, cx: &mut Context<Self>) -> gpui::Div {
        let c = *cx.colours();
        let this = cx.entity().downgrade();
        let mut rows = div().flex().flex_col().gap(px(4.0)).mt(px(8.0)).child(
            div()
                .flex()
                .gap(px(6.0))
                .text_size(px(10.0))
                .text_color(c.ink_faint)
                .child(div().w(px(70.0)).child("AND/OR"))
                .child(div().w(px(170.0)).child("FIELD NAME"))
                .child(div().w(px(180.0)).child("TEST"))
                .child(div().flex_1().child("VALUE(S)")),
        );
        for (i, row) in def.rows.iter().enumerate() {
            let (joiner, picker, tester, remover) = (this.clone(), this.clone(), this.clone(), this.clone());
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(70.0)).when(i > 0, |d| {
                        d.child(
                            Select::new(("flt-and", i), if row.and { "And" } else { "Or" }, vec![Choice::plain("And"), Choice::plain("Or")])
                                .on_change(move |v, _, cx| {
                                    let and = v == "And";
                                    let _ = joiner.update(cx, |t, cx| {
                                        if let Some(r) = t.defining.as_mut().and_then(|d| d.rows.get_mut(i)) {
                                            r.and = and;
                                        }
                                        cx.notify();
                                    });
                                }),
                        )
                    }))
                    .child(div().w(px(170.0)).child(Select::new(("flt-field", i), field_key(row.field), field_choices()).on_change(
                        move |v, _, cx| {
                            if let Some(field) = field_from(v) {
                                let _ = picker.update(cx, |t, cx| {
                                    if let Some(r) = t.defining.as_mut().and_then(|d| d.rows.get_mut(i)) {
                                        r.field = field;
                                    }
                                    cx.notify();
                                });
                            }
                        },
                    )))
                    .child(div().w(px(180.0)).child(
                        Select::new(("flt-test", i), row.test.label(), Test::ALL.iter().map(|t| Choice::plain(t.label())).collect())
                            .on_change(move |v, _, cx| {
                                if let Some(test) = Test::from_label(v) {
                                    let _ = tester.update(cx, |t, cx| {
                                        if let Some(r) = t.defining.as_mut().and_then(|d| d.rows.get_mut(i)) {
                                            r.test = test;
                                        }
                                        cx.notify();
                                    });
                                }
                            }),
                    ))
                    .child(div().flex_1().min_w_0().child(row.value.clone()))
                    .when(row.test.ranged(), |d| d.child(div().flex_1().min_w_0().child(row.upper.clone())))
                    .child(Button::icon_only(("flt-remove", i), "win-close").tooltip("Delete Row").on_click(move |_, _, cx| {
                        let _ = remover.update(cx, |t, cx| {
                            if let Some(d) = t.defining.as_mut()
                                && d.rows.len() > 1
                            {
                                d.rows.remove(i);
                            }
                            cx.notify();
                        });
                    })),
            );
        }
        let adder = this.clone();
        let summary = this.clone();
        div()
            .child(labelled("Name:", 60.0, def.name.clone(), cx))
            .child(rows)
            .child(
                div().mt(px(6.0)).child(Button::new("flt-add-row", "Add Row").on_click(move |_, _, cx| {
                    let _ = adder.update(cx, |t, cx| {
                        let row = RowEdit {
                            and: true,
                            field: Field::Name,
                            test: Test::Contains,
                            value: input("", cx),
                            upper: input("", cx),
                        };
                        if let Some(d) = t.defining.as_mut() {
                            d.rows.push(row);
                        }
                        cx.notify();
                    });
                })),
            )
            .child(div().mt(px(8.0)).child(Checkbox::new("flt-summary", def.show_summary_rows).label("Show related summary rows").on_toggle(
                move |on, _, cx| {
                    let _ = summary.update(cx, |t, cx| {
                        if let Some(d) = t.defining.as_mut() {
                            d.show_summary_rows = on;
                        }
                        cx.notify();
                    });
                },
            )))
    }

    fn questions(&self, cx: &App) -> Option<gpui::Div> {
        match self.picked {
            Picked::Resource(ResourceFilter::Group) => {
                return Some(div().child(labelled("Group name:", 240.0, self.group_name.clone(), cx)));
            }
            Picked::Resource(ResourceFilter::ResourceRange) => {
                return Some(
                    div()
                        .child(labelled("Show resources with IDs from:", 240.0, self.first_id.clone(), cx))
                        .child(labelled("To:", 240.0, self.last_id.clone(), cx)),
                );
            }
            _ => {}
        }
        let Picked::BuiltIn(which) = self.picked else {
            return None;
        };
        Some(match which {
            BuiltIn::DateRange => div()
                .child(labelled("Show tasks that start or finish after:", 240.0, self.from.clone(), cx))
                .child(labelled("And before:", 240.0, self.to.clone(), cx)),
            BuiltIn::UsingResourceInDateRange => div()
                .child(labelled("Show tasks that start or finish after:", 240.0, self.from.clone(), cx))
                .child(labelled("And before:", 240.0, self.to.clone(), cx)),
            BuiltIn::ShouldStartFinishBy => div()
                .child(labelled("Start by:", 240.0, self.from.clone(), cx))
                .child(labelled("Finish by:", 240.0, self.to.clone(), cx)),
            BuiltIn::ShouldStartBy => div().child(labelled("Start by:", 240.0, self.from.clone(), cx)),
            BuiltIn::CreatedAfter => div().child(labelled("Show tasks created after:", 240.0, self.from.clone(), cx)),
            BuiltIn::CostGreaterThan => {
                div().child(labelled("Show tasks whose cost is greater than:", 240.0, self.amount.clone(), cx))
            }
            BuiltIn::TaskRange => div()
                .child(labelled("Show tasks with IDs from:", 240.0, self.first_id.clone(), cx))
                .child(labelled("To:", 240.0, self.last_id.clone(), cx)),
            _ => return None,
        })
    }
}

impl Focusable for FiltersDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FiltersDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();

        if let Some(def) = self.defining.take() {
            let form = self.definition_form(&def, cx).children(self.problem.clone().map(|p| note(p, true, cx)));
            self.defining = Some(def);
            let back = this.clone();
            let foot = vec![
                Button::new("flt-save", "Save").primary().on_click(cx.listener(|t, _, _, cx| t.save_definition(cx))).into_any_element(),
                Button::new("flt-def-cancel", "Cancel")
                    .on_click(move |_, _, cx| {
                        let _ = back.update(cx, |t, cx| {
                            t.defining = None;
                            t.problem = None;
                            cx.notify();
                        });
                    })
                    .into_any_element(),
            ];
            return frame("Filter Definition", 760.0, &self.focus, form, foot, &state, cx).into_any_element();
        }

        // Over a resource view, the resource filters, with Highlight, Apply
        // and their questions; the defined filters are task filters.
        if matches!(self.picked, Picked::Resource(_)) {
            let rows: Vec<AnyElement> = ResourceFilter::ALL
                .iter()
                .map(|which| {
                    let which = *which;
                    let pick = this.clone();
                    let picked = self.picked == Picked::Resource(which);
                    list_row(("flt-res", which as usize), which.label().to_string(), picked, cx, move |cx| {
                        let _ = pick.update(cx, |t, cx| {
                            t.picked = Picked::Resource(which);
                            t.problem = None;
                            cx.notify();
                        });
                    })
                })
                .collect();
            let body = div()
                .child(list_box(rows, cx))
                .children(self.questions(cx).map(|q| q.mt(px(10.0))))
                .children(self.problem.clone().map(|p| note(p, true, cx)));
            let close = state.clone();
            let foot = vec![
                Button::new("flt-highlight", "Highlight").on_click(cx.listener(|t, _, _, cx| t.apply(true, cx))).into_any_element(),
                Button::new("flt-apply", "Apply").primary().on_click(cx.listener(|t, _, _, cx| t.apply(false, cx))).into_any_element(),
                Button::new("flt-cancel", "Cancel").on_click(move |_, _, cx| close.edit(cx, |s| s.dialog = None)).into_any_element(),
            ];
            return frame("More Filters", 560.0, &self.focus, body, foot, &state, cx).into_any_element();
        }

        let custom: Vec<String> = state.read(cx).project.filters.iter().map(|f| f.name.clone()).collect();
        let mut rows: Vec<AnyElement> = BuiltIn::ALL
            .iter()
            .map(|which| {
                let which = *which;
                let pick = this.clone();
                list_row(("flt-built", which as usize), which.label().to_string(), self.picked == Picked::BuiltIn(which), cx, move |cx| {
                    let _ = pick.update(cx, |t, cx| {
                        t.picked = Picked::BuiltIn(which);
                        t.problem = None;
                        cx.notify();
                    });
                })
            })
            .collect();
        rows.extend(custom.iter().enumerate().map(|(i, name)| {
            let pick = this.clone();
            list_row(("flt-custom", i), name.clone(), self.picked == Picked::Custom(i), cx, move |cx| {
                let _ = pick.update(cx, |t, cx| {
                    t.picked = Picked::Custom(i);
                    t.problem = None;
                    cx.notify();
                });
            })
        }));

        let chooser = this.clone();
        let asks_resource = matches!(self.picked, Picked::BuiltIn(which) if which.asks_resource());
        let questions = if asks_resource {
            let names: Vec<Choice> = state
                .read(cx)
                .project
                .resources
                .iter()
                .enumerate()
                .map(|(i, r)| Choice::new(i.to_string(), r.name.clone()))
                .collect();
            Some(div().child(labelled(
                "Show tasks using:",
                240.0,
                Select::new("flt-resource", self.resource.map(|i| i.to_string()).unwrap_or_default(), names).on_change(
                    move |v, _, cx| {
                        let picked = v.parse::<usize>().ok();
                        let _ = chooser.update(cx, |t, cx| {
                            t.resource = picked;
                            cx.notify();
                        });
                    },
                ),
                cx,
            )).children(self.questions(cx)))
        } else {
            self.questions(cx)
        };

        let body = div()
            .child(list_box(rows, cx))
            .children(questions.map(|q| q.mt(px(10.0))))
            .children(self.problem.clone().map(|p| note(p, true, cx)));

        let custom_def = self.picked_definition(cx);
        let (edit_def, copy_def) = (custom_def.clone(), custom_def.clone());
        let delete_name = custom_def.as_ref().map(|d| d.name.clone());
        let deleter = this.clone();
        let delete_state = state.clone();
        let close = state.clone();
        let foot = vec![
            Button::new("flt-new", "New...").on_click(cx.listener(|t, _, _, cx| {
                t.picked = Picked::BuiltIn(BuiltIn::AllTasks);
                t.open_definition(None, false, cx)
            })).into_any_element(),
            Button::new("flt-edit", "Edit...")
                .disabled(edit_def.is_none())
                .on_click(cx.listener(move |t, _, _, cx| t.open_definition(edit_def.clone(), false, cx)))
                .into_any_element(),
            Button::new("flt-copy", "Copy...")
                .disabled(copy_def.is_none())
                .on_click(cx.listener(move |t, _, _, cx| t.open_definition(copy_def.clone(), true, cx)))
                .into_any_element(),
            Button::new("flt-delete", "Delete")
                .disabled(delete_name.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(name) = delete_name.clone() {
                        delete_state.edit(cx, |s| s.delete_filter_definition(&name));
                        let _ = deleter.update(cx, |t, cx| {
                            t.picked = Picked::BuiltIn(BuiltIn::AllTasks);
                            cx.notify();
                        });
                    }
                })
                .into_any_element(),
            Button::new("flt-highlight", "Highlight").on_click(cx.listener(|t, _, _, cx| t.apply(true, cx))).into_any_element(),
            Button::new("flt-apply", "Apply").primary().on_click(cx.listener(|t, _, _, cx| t.apply(false, cx))).into_any_element(),
            Button::new("flt-cancel", "Cancel").on_click(move |_, _, cx| close.edit(cx, |s| s.dialog = None)).into_any_element(),
        ];
        frame("More Filters", 560.0, &self.focus, body, foot, &state, cx).into_any_element()
    }
}

// ------------------------------------------------------------ More Groups

#[derive(Debug, Clone, Copy, PartialEq)]
enum GroupPick {
    BuiltIn(usize),
    Custom(usize),
}

struct GroupForm {
    original: Option<String>,
    name: Entity<TextInput>,
    field: Field,
    ascending: bool,
    then_by: Option<Field>,
}

pub struct GroupsDialog {
    shared: Shared,
    focus: FocusHandle,
    picked: GroupPick,
    defining: Option<GroupForm>,
    problem: Option<String>,
}

impl GroupsDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        Self { shared: shared.clone(), focus, picked: GroupPick::BuiltIn(0), defining: None, problem: None }
    }

    fn spec(&self, cx: &App) -> (String, Option<GroupBy>) {
        match self.picked {
            GroupPick::BuiltIn(i) => {
                let (name, spec) = built_in_group(i.min(BUILT_IN_GROUPS.len() - 1)).unwrap_or(("No Group", None));
                (name.to_string(), spec)
            }
            GroupPick::Custom(i) => match self.shared.state.read(cx).project.groups.get(i) {
                Some(g) => (g.name.clone(), Some(g.spec.clone())),
                None => ("No Group".into(), None),
            },
        }
    }

    fn open_form(&mut self, from: Option<GroupDef>, copy: bool, cx: &mut Context<Self>) {
        let def = from.unwrap_or(GroupDef { name: "Group 1".into(), spec: GroupBy::new(Field::Duration) });
        self.defining = Some(GroupForm {
            original: (!copy && matches!(self.picked, GroupPick::Custom(_))).then(|| def.name.clone()),
            name: input(if copy { format!("Copy of {}", def.name) } else { def.name.clone() }, cx),
            field: def.spec.field,
            ascending: def.spec.ascending,
            then_by: def.spec.then_by,
        });
        cx.notify();
    }

    fn picked_definition(&self, cx: &App) -> Option<GroupDef> {
        match self.picked {
            GroupPick::Custom(i) => self.shared.state.read(cx).project.groups.get(i).cloned(),
            GroupPick::BuiltIn(_) => None,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.defining.as_ref() else {
            return;
        };
        let name = form.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.problem = Some("A group needs a name.".into());
            cx.notify();
            return;
        }
        let def = GroupDef { name: name.clone(), spec: GroupBy { field: form.field, ascending: form.ascending, then_by: form.then_by } };
        let original = form.original.clone();
        self.shared.state.edit(cx, |s| {
            if let Some(old) = original.filter(|old| *old != name) {
                s.delete_group_definition(&old);
            }
            s.save_group_definition(def);
        });
        if let Some(at) = self.shared.state.read(cx).project.groups.iter().position(|g| g.name == name) {
            self.picked = GroupPick::Custom(at);
        }
        self.defining = None;
        self.problem = None;
        cx.notify();
    }
}

impl Focusable for GroupsDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for GroupsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();

        if let Some(form) = self.defining.as_ref() {
            let (by, order, then) = (this.clone(), this.clone(), this.clone());
            let mut then_choices = vec![Choice::new("none", "(none)")];
            then_choices.extend(field_choices());
            let body = div()
                .child(labelled("Name:", 90.0, form.name.clone(), cx))
                .child(labelled(
                    "Group By",
                    90.0,
                    Select::new("grp-field", field_key(form.field), field_choices()).on_change(move |v, _, cx| {
                        if let Some(field) = field_from(v) {
                            let _ = by.update(cx, |t, cx| {
                                if let Some(f) = t.defining.as_mut() {
                                    f.field = field;
                                }
                                cx.notify();
                            });
                        }
                    }),
                    cx,
                ))
                .child(labelled(
                    "Order",
                    90.0,
                    Select::new("grp-order", if form.ascending { "Ascending" } else { "Descending" }, vec![Choice::plain("Ascending"), Choice::plain("Descending")])
                        .on_change(move |v, _, cx| {
                            let ascending = v == "Ascending";
                            let _ = order.update(cx, |t, cx| {
                                if let Some(f) = t.defining.as_mut() {
                                    f.ascending = ascending;
                                }
                                cx.notify();
                            });
                        }),
                    cx,
                ))
                .child(labelled(
                    "Then By",
                    90.0,
                    Select::new("grp-then", form.then_by.map(field_key).unwrap_or_else(|| "none".into()), then_choices).on_change(move |v, _, cx| {
                        let field = field_from(v);
                        let _ = then.update(cx, |t, cx| {
                            if let Some(f) = t.defining.as_mut() {
                                f.then_by = field;
                            }
                            cx.notify();
                        });
                    }),
                    cx,
                ))
                .children(self.problem.clone().map(|p| note(p, true, cx)));
            let back = this.clone();
            let foot = vec![
                Button::new("grp-save", "Save").primary().on_click(cx.listener(|t, _, _, cx| t.save(cx))).into_any_element(),
                Button::new("grp-def-cancel", "Cancel")
                    .on_click(move |_, _, cx| {
                        let _ = back.update(cx, |t, cx| {
                            t.defining = None;
                            cx.notify();
                        });
                    })
                    .into_any_element(),
            ];
            return frame("Group Definition", 480.0, &self.focus, body, foot, &state, cx).into_any_element();
        }

        let custom: Vec<String> = state.read(cx).project.groups.iter().map(|g| g.name.clone()).collect();
        let mut rows: Vec<AnyElement> = BUILT_IN_GROUPS
            .iter()
            .enumerate()
            .map(|(i, (name, _))| {
                let pick = this.clone();
                list_row(("grp-built", i), name.to_string(), self.picked == GroupPick::BuiltIn(i), cx, move |cx| {
                    let _ = pick.update(cx, |t, cx| {
                        t.picked = GroupPick::BuiltIn(i);
                        cx.notify();
                    });
                })
            })
            .collect();
        rows.extend(custom.iter().enumerate().map(|(i, name)| {
            let pick = this.clone();
            list_row(("grp-custom", i), name.clone(), self.picked == GroupPick::Custom(i), cx, move |cx| {
                let _ = pick.update(cx, |t, cx| {
                    t.picked = GroupPick::Custom(i);
                    cx.notify();
                });
            })
        }));

        let custom_def = self.picked_definition(cx);
        let (edit_def, copy_def) = (custom_def.clone(), custom_def.clone());
        let delete_name = custom_def.as_ref().map(|d| d.name.clone());
        let (deleter, delete_state, close) = (this.clone(), state.clone(), state.clone());
        let foot = vec![
            Button::new("grp-new", "New...").on_click(cx.listener(|t, _, _, cx| {
                t.picked = GroupPick::BuiltIn(0);
                t.open_form(None, false, cx)
            })).into_any_element(),
            Button::new("grp-edit", "Edit...")
                .disabled(edit_def.is_none())
                .on_click(cx.listener(move |t, _, _, cx| t.open_form(edit_def.clone(), false, cx)))
                .into_any_element(),
            Button::new("grp-copy", "Copy...")
                .disabled(copy_def.is_none())
                .on_click(cx.listener(move |t, _, _, cx| t.open_form(copy_def.clone(), true, cx)))
                .into_any_element(),
            Button::new("grp-delete", "Delete")
                .disabled(delete_name.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(name) = delete_name.clone() {
                        delete_state.edit(cx, |s| s.delete_group_definition(&name));
                        let _ = deleter.update(cx, |t, cx| {
                            t.picked = GroupPick::BuiltIn(0);
                            cx.notify();
                        });
                    }
                })
                .into_any_element(),
            Button::new("grp-apply", "Apply")
                .primary()
                .on_click(cx.listener(|t, _, _, cx| {
                    let (name, spec) = t.spec(cx);
                    t.shared.state.edit(cx, |s| {
                        s.apply_group(&name, spec);
                        s.dialog = None;
                    });
                }))
                .into_any_element(),
            Button::new("grp-cancel", "Cancel").on_click(move |_, _, cx| close.edit(cx, |s| s.dialog = None)).into_any_element(),
        ];
        frame("More Groups", 480.0, &self.focus, list_box(rows, cx), foot, &state, cx).into_any_element()
    }
}

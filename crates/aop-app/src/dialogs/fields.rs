//! Custom Fields: rename a spare field, give it a lookup list or a formula,
//! choose what summary rows show, and set up its graphical indicators.
//!
//! Everything here is written to the plan as it is changed, as before, with
//! one exception: a formula is only written once it reads as a formula. What
//! is typed is checked with `formula::validate` on every key, and the reason
//! it is refused is shown under the box, which is what Project's Formula
//! dialog does when OK is pressed.

use aop_core::custom::{CustomField, CustomKind, Indicator, IndicatorRow, LookupValue, Rollup, Slot, Test};

use super::*;

pub(super) struct CustomForm {
    pub kind: CustomKind,
    pub number: u8,
    /// Set when another slot is picked, so the boxes are filled from it on
    /// the next frame rather than keeping the last slot's words.
    pub refresh: bool,
    pub name: Entity<TextInput>,
    pub values: Entity<TextInput>,
    pub formula: Entity<TextInput>,
    /// Why the formula typed is refused, or `None` when it is accepted.
    pub formula_problem: Option<String>,
    /// Which of the three indicator sets is on show.
    pub set: IndicatorRow,
    /// One value box per indicator in the set on show, made again whenever
    /// the set or the slot changes or an indicator is added or removed.
    pub against: Vec<Entity<TextInput>>,
    pub rebuild: bool,
}

/// The marks an indicator can show, standing in for Project's image list.
const GLYPHS: [(&str, &str); 14] = [
    ("\u{25cf}", "Filled circle"),
    ("\u{25cb}", "Hollow circle"),
    ("\u{25c6}", "Diamond"),
    ("\u{25b2}", "Up triangle"),
    ("\u{25bc}", "Down triangle"),
    ("\u{25a0}", "Square"),
    ("\u{2605}", "Star"),
    ("\u{2713}", "Check mark"),
    ("\u{2717}", "Cross"),
    ("\u{2691}", "Flag"),
    ("\u{263a}", "Smiling face"),
    ("\u{2639}", "Frowning face"),
    ("!", "Exclamation"),
    ("?", "Question"),
];

const SETS: [(IndicatorRow, &str, &str); 3] = [
    (IndicatorRow::Nonsummary, "nonsummary", "Nonsummary rows"),
    (IndicatorRow::Summary, "summary", "Summary rows"),
    (IndicatorRow::ProjectSummary, "project", "Project summary"),
];

/// The set on show, or `None` while it inherits from the one above it.
fn own_set(field: &CustomField, set: IndicatorRow) -> Option<&Vec<Indicator>> {
    match set {
        IndicatorRow::Nonsummary => Some(&field.indicators),
        IndicatorRow::Summary => field.summary_indicators.as_ref(),
        IndicatorRow::ProjectSummary => field.project_summary_indicators.as_ref(),
    }
}

fn own_set_mut(field: &mut CustomField, set: IndicatorRow) -> Option<&mut Vec<Indicator>> {
    match set {
        IndicatorRow::Nonsummary => Some(&mut field.indicators),
        IndicatorRow::Summary => field.summary_indicators.as_mut(),
        IndicatorRow::ProjectSummary => field.project_summary_indicators.as_mut(),
    }
}

/// Why a formula is refused, worded for the line under the box.
pub(super) fn formula_problem(project: &aop_core::Project, text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    aop_core::formula::validate(project, text).err().map(|error| error.to_string())
}

fn field_of(state: &Entity<AppState>, slot: Slot, cx: &App) -> CustomField {
    let s = state.read(cx);
    s.project.custom_defs(s.custom_fields_resources).get(&slot).cloned().unwrap_or_else(|| CustomField::new(slot))
}

impl DialogHost {
    pub(super) fn custom_form(&mut self, cx: &mut Context<Self>) -> Form {
        let kind = CustomKind::Text;
        let slot = Slot::new(kind, 1);
        let field = field_of(&self.shared.state, slot, cx);
        let (title, values) = custom_field_text(&self.shared.state, kind, 1, cx);
        Form::Custom(Box::new(CustomForm {
            kind,
            number: 1,
            refresh: false,
            name: self.input(&slot.default_title(), title, cx),
            values: self.make_input("", values, true, cx),
            formula: self.make_input("e.g. [Cost] - [Baseline Cost]", field.formula.clone(), true, cx),
            formula_problem: None,
            set: IndicatorRow::Nonsummary,
            against: Vec::new(),
            rebuild: true,
        }))
    }

    /// Typing in one of the Custom Fields boxes.
    pub(super) fn custom_changed(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let state = self.state();
        let Some((_, Form::Custom(f))) = &mut self.open else { return };
        let slot = Slot::new(f.kind, f.number);
        let mut field = field_of(&state, slot, cx);
        if f.name.entity_id() == id {
            field.title = f.name.read(cx).text().to_string();
        } else if f.values.entity_id() == id {
            field.lookup = f
                .values
                .read(cx)
                .text()
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| LookupValue { value: line.to_string(), description: String::new() })
                .collect();
        } else if f.formula.entity_id() == id {
            let text = f.formula.read(cx).text().to_string();
            f.formula_problem = formula_problem(&state.read(cx).project, &text);
            cx.notify();
            if f.formula_problem.is_some() {
                return;
            }
            field.formula = text.trim().to_string();
        } else if let Some(at) = f.against.iter().position(|input| input.entity_id() == id) {
            let typed = f.against[at].read(cx).text().to_string();
            match own_set_mut(&mut field, f.set).and_then(|set| set.get_mut(at)) {
                Some(indicator) => indicator.against = typed,
                None => return,
            }
        } else {
            return;
        }
        put_custom(&state, slot, field, cx);
    }

    /// Change the indicator set on show, then write the field.
    fn on_indicators<F: Fn(&mut Vec<Indicator>) + 'static>(
        cx: &mut Context<Self>,
        state: Entity<AppState>,
        slot: Slot,
        set: IndicatorRow,
        rebuild: bool,
        change: F,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, _, cx| {
            let mut field = field_of(&state, slot, cx);
            if let Some(list) = own_set_mut(&mut field, set) {
                change(list);
                put_custom(&state, slot, field, cx);
            }
            if rebuild {
                let _ = this.update(cx, |this, cx| {
                    if let Some((_, Form::Custom(f))) = &mut this.open {
                        f.rebuild = true;
                    }
                    cx.notify();
                });
            }
        }
    }

    /// Set up the plan's spare fields.
    ///
    /// Laid out the way Project's is: pick a type, pick a slot, then say what
    /// it is for. The slots are fixed rather than freely named so that a
    /// column, a filter or an export written against `Text3` still finds
    /// `Text3` in a plan that has been passed to someone else.
    pub(super) fn custom_fields(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Custom(f) = form else { return self.message_box("Custom Fields", "", cx) };
        let c = *cx.colours();
        let mono = cx.theme().mono.clone();
        let slot = Slot::new(f.kind, f.number);
        let state = self.state();
        if f.refresh {
            f.refresh = false;
            let (title, values) = custom_field_text(&state, f.kind, f.number, cx);
            let formula = field_of(&state, slot, cx).formula;
            // Made again rather than refilled, so the placeholder names the
            // new slot as well.
            f.name = self.input(&slot.default_title(), title, cx);
            f.values.update(cx, |input, cx| input.set_text(values, cx));
            f.formula.update(cx, |input, cx| input.set_text(formula, cx));
            f.formula_problem = None;
            f.rebuild = true;
        }
        let (field, in_use) = {
            let s = state.read(cx);
            let defs = s.project.custom_defs(s.custom_fields_resources);
            let field = defs.get(&slot).cloned().unwrap_or_else(|| CustomField::new(slot));
            let in_use: Vec<(Slot, String)> = defs
                .iter()
                .filter(|(_, field)| field.is_in_use())
                .map(|(slot, field)| (*slot, field.title()))
                .collect();
            (field, in_use)
        };
        let shown_set: Vec<Indicator> = field.indicators_for(f.set).to_vec();
        let owns_set = own_set(&field, f.set).is_some();
        if f.rebuild || f.against.len() != shown_set.len() {
            f.rebuild = false;
            f.against = shown_set.iter().map(|i| self.input("value", i.against.clone(), cx)).collect();
        }
        let kind = f.kind;

        let resources = state.read(cx).custom_fields_resources;
        let which = |label: &'static str, on: bool, cx: &mut Context<Self>| {
            let state = state.clone();
            let this = cx.entity().downgrade();
            Button::new(SharedString::from(format!("cf-for-{label}")), label)
                .when(on, |b| b.primary())
                .on_click(move |_, _, cx| {
                    state.update(cx, |s, _| s.custom_fields_resources = label == "Resource");
                    let _ = this.update(cx, |this, cx| {
                        if let Some((_, Form::Custom(f))) = &mut this.open {
                            f.refresh = true;
                        }
                        cx.notify();
                    });
                })
        };
        let pickers = div()
            .flex()
            .gap(px(14.0))
            .mb(px(6.0))
            .child(div().flex().gap(px(4.0)).items_end().child(which("Task", !resources, cx)).child(which("Resource", resources, cx)))
            .child(
                div().flex_1().child(labelled(
                    "Type",
                    Select::new("cf-kind", kind.label(), CustomKind::ALL.iter().map(|k| Choice::plain(k.label())).collect())
                        .on_change(Self::on_pick(cx, |form, value, _| {
                            if let Form::Custom(f) = form
                                && let Some(picked) = CustomKind::ALL.into_iter().find(|k| k.label() == value)
                            {
                                f.kind = picked;
                                // Slot 12 does not exist for a type with ten.
                                if f.number > picked.count() {
                                    f.number = 1;
                                }
                                f.refresh = true;
                            }
                        })),
                    c,
                )),
            )
            .child(
                div().flex_1().child(labelled(
                    "Field",
                    Select::new(
                        "cf-slot",
                        slot.default_title(),
                        (1..=kind.count()).map(|n| Choice::plain(format!("{}{}", kind.label(), n))).collect(),
                    )
                    .on_change(Self::on_pick(cx, |form, value, _| {
                        if let Form::Custom(f) = form {
                            let digits: String = value.chars().filter(|c| c.is_ascii_digit()).collect();
                            if let Ok(n) = digits.parse::<u8>() {
                                f.number = n;
                                f.refresh = true;
                            }
                        }
                    })),
                    c,
                )),
            );

        let allowed = kind.rollups();
        let rollup_state = state.clone();
        let rollup_field = field.clone();
        let only_state = state.clone();
        let only_field = field.clone();

        // ---- the formula, checked as it is typed ----
        let verdict = match (&f.formula_problem, field.formula.trim().is_empty()) {
            (Some(problem), _) => hint(format!("Not saved: {problem}."), c).text_color(c.danger),
            (None, true) => hint("No formula: the value is typed.", c),
            (None, false) => hint("The formula reads correctly and is in use.", c).text_color(c.accent),
        };

        // ---- indicators ----
        let set_label = SETS.iter().find(|(s, ..)| *s == f.set).map_or("nonsummary", |(_, value, _)| value);
        let set_picker = Select::new(
            "cf-indicator-set",
            set_label,
            SETS.iter().map(|(_, value, label)| Choice::new(*value, *label)).collect(),
        )
        .on_change(Self::on_pick(cx, |form, picked, _| {
            if let Form::Custom(f) = form
                && let Some((set, ..)) = SETS.iter().find(|(_, value, _)| *value == picked)
            {
                f.set = *set;
                f.rebuild = true;
            }
        }));
        let inherit: Option<(&'static str, bool)> = match f.set {
            IndicatorRow::Nonsummary => None,
            IndicatorRow::Summary => Some(("Summary rows inherit criteria from nonsummary rows", !owns_set)),
            IndicatorRow::ProjectSummary => Some(("Project summary inherits criteria from summary rows", !owns_set)),
        };
        let set = f.set;
        let inherit_row = inherit.map(|(label, on)| {
            let (inherit_state, inherit_field) = (state.clone(), field.clone());
            opt_check(
                "cf-inherit",
                label,
                on,
                {
                    let this = cx.entity().downgrade();
                    move |_, cx| {
                        let mut updated = inherit_field.clone();
                        // Turning inheritance off starts from what was being
                        // inherited, so nothing visible changes until edited.
                        let copied = updated.indicators_for(set).to_vec();
                        let slot_of = match set {
                            IndicatorRow::Summary => &mut updated.summary_indicators,
                            _ => &mut updated.project_summary_indicators,
                        };
                        *slot_of = if on { Some(copied) } else { None };
                        put_custom(&inherit_state, slot, updated, cx);
                        let _ = this.update(cx, |this, cx| {
                            if let Some((_, Form::Custom(f))) = &mut this.open {
                                f.rebuild = true;
                            }
                            cx.notify();
                        });
                    }
                },
                cx,
            )
        });

        let count = shown_set.len();
        let criteria: Vec<AnyElement> = shown_set
            .iter()
            .enumerate()
            .map(|(at, indicator)| {
                let test_state = state.clone();
                let test = Select::new(
                    ("cf-test", at),
                    indicator.test.label(),
                    Test::ALL.iter().map(|t| Choice::plain(t.label())).collect(),
                )
                .disabled(!owns_set)
                .on_change(move |picked, _, cx| {
                    if let Some(found) = Test::ALL.iter().find(|t| t.label() == picked) {
                        let mut updated = field_of(&test_state, slot, cx);
                        if let Some(row) = own_set_mut(&mut updated, set).and_then(|list| list.get_mut(at)) {
                            row.test = *found;
                            put_custom(&test_state, slot, updated, cx);
                        }
                    }
                });
                let glyph_state = state.clone();
                let glyph = Select::new(
                    ("cf-glyph", at),
                    indicator.glyph.clone(),
                    GLYPHS.iter().map(|(mark, name)| Choice::new(*mark, format!("{mark}  {name}"))).collect(),
                )
                .disabled(!owns_set)
                .on_change(move |picked, _, cx| {
                    let mut updated = field_of(&glyph_state, slot, cx);
                    if let Some(row) = own_set_mut(&mut updated, set).and_then(|list| list.get_mut(at)) {
                        row.glyph = picked.to_string();
                        row.meaning = GLYPHS.iter().find(|(mark, _)| *mark == picked).map(|(_, n)| n.to_string()).unwrap_or_default();
                        put_custom(&glyph_state, slot, updated, cx);
                    }
                });
                let value: AnyElement = match f.against.get(at) {
                    Some(input) if owns_set && !matches!(indicator.test, Test::IsAnyValue | Test::IsEmpty | Test::IsNotEmpty) => {
                        input.clone().into_any_element()
                    }
                    _ => div().text_color(c.ink_faint).child(indicator.against.clone()).into_any_element(),
                };
                let up = Button::new(("cf-up", at), "Up")
                    .ghost()
                    .tooltip("Move up")
                    .disabled(!owns_set || at == 0)
                    .on_click(Self::on_indicators(cx, state.clone(), slot, set, true, move |list| {
                        if at > 0 && at < list.len() {
                            list.swap(at, at - 1);
                        }
                    }));
                let down = Button::new(("cf-down", at), "Down")
                    .ghost()
                    .tooltip("Move down")
                    .disabled(!owns_set || at + 1 >= count)
                    .on_click(Self::on_indicators(cx, state.clone(), slot, set, true, move |list| {
                        if at + 1 < list.len() {
                            list.swap(at, at + 1);
                        }
                    }));
                let remove = Button::icon_only(("cf-remove", at), "x")
                    .tooltip("Remove")
                    .disabled(!owns_set)
                    .on_click(Self::on_indicators(cx, state.clone(), slot, set, true, move |list| {
                        if at < list.len() {
                            list.remove(at);
                        }
                    }));
                div()
                    .flex()
                    .items_center()
                    .child(cell(Some(190.0), c).child(test))
                    .child(cell(None, c).child(value))
                    .child(cell(Some(150.0), c).child(glyph))
                    .child(cell(Some(140.0), c).flex().gap(px(2.0)).child(up).child(down).child(remove))
                    .into_any_element()
            })
            .collect();

        let mut body = div()
            .child(pickers)
            .child(setting("Name", "What the column is called. Leave empty to keep the slot name.", f.name.clone(), cx))
            .child(heading("Custom attributes", c))
            .child(sub("Lookup", c))
            .child(hint("One value per line. Leave empty to accept anything typed.", c).mt(px(0.0)).mb(px(8.0)))
            .child(div().min_h(px(70.0)).font_family(mono.clone()).text_size(px(11.5)).child(f.values.clone()))
            .child(opt_check(
                "cf-only",
                "Only allow these values",
                field.lookup_only,
                move |_, cx| {
                    let mut updated = only_field.clone();
                    updated.lookup_only = !updated.lookup_only;
                    put_custom(&only_state, slot, updated, cx);
                },
                cx,
            ))
            .child(sub("Formula", c).mt(px(12.0)))
            .child(
                hint("Field names go in square brackets, as in Project: [Duration] / 480, IIf([% Complete] = 100, \"Done\", \"\").", c)
                    .mt(px(0.0))
                    .mb(px(8.0)),
            )
            .child(div().min_h(px(54.0)).font_family(mono).text_size(px(11.5)).child(f.formula.clone()))
            .child(verdict)
            .child(heading("Calculation for task and group summary rows", c))
            .child(setting(
                "Summary rows",
                "None shows what was typed. Use formula runs the formula on the summary row's own fields.",
                Select::new("cf-rollup", field.rollup.label(), allowed.iter().map(|r| Choice::plain(r.label())).collect())
                    .on_change(move |value, _, cx| {
                        if let Some(picked) = allowed.iter().find(|r| r.label() == value) {
                            let mut updated = rollup_field.clone();
                            updated.rollup = *picked;
                            put_custom(&rollup_state, slot, updated, cx);
                        }
                    }),
                cx,
            ))
            .when(field.rollup == Rollup::Formula && field.formula.trim().is_empty(), |d| {
                d.child(hint("Use formula needs a formula above; until there is one, summary rows stay empty.", c))
            })
            .child(heading("Values to display: graphical indicators", c))
            .child(form_row("Criteria for", c).child(div().w(px(200.0)).child(set_picker)))
            .children(inherit_row)
            .child(
                hint("The first test a value passes picks the mark, so put a catch-all last. A value may name a field: [Baseline Finish].", c)
                    .mt(px(4.0))
                    .mb(px(8.0)),
            )
            .child(table(
                &[("Test for", Some(190.0)), ("Value(s)", None), ("Image", Some(150.0)), ("", Some(140.0))],
                criteria,
                c,
            ))
            .child(div().mt(px(8.0)).child(
                Button::new("cf-add-indicator", "Add an indicator").disabled(!owns_set).on_click(Self::on_indicators(
                    cx,
                    state.clone(),
                    slot,
                    set,
                    true,
                    |list| {
                        list.push(Indicator {
                            test: Test::IsNotEmpty,
                            against: String::new(),
                            glyph: GLYPHS[0].0.into(),
                            meaning: GLYPHS[0].1.into(),
                        })
                    },
                )),
            ));
        if !in_use.is_empty() {
            body = body.child(heading("In use in this plan", c)).child(div().flex().flex_wrap().gap(px(6.0)).children(
                in_use.into_iter().map(|(used, title)| {
                    let chip_mono = cx.theme().mono.clone();
                    div()
                        .id(SharedString::from(format!("cf-chip-{}", used.default_title())))
                        .flex()
                        .items_baseline()
                        .gap(px(7.0))
                        .px(px(9.0))
                        .py(px(4.0))
                        .border_1()
                        .border_color(c.line)
                        .rounded(px(4.0))
                        .bg(c.surface_2)
                        .hover(move |s| s.border_color(c.accent_line))
                        .on_click(Self::on_form(cx, move |form, _| {
                            if let Form::Custom(f) = form {
                                f.kind = used.kind;
                                f.number = used.number;
                                f.refresh = true;
                            }
                        }))
                        .child(div().text_size(px(11.5)).child(title))
                        .child(div().text_size(px(9.5)).text_color(c.ink_faint).font_family(chip_mono).child(used.default_title()))
                }),
            ));
        }
        let open_state = state.clone();
        Shape::new("Custom Fields", 720.0, div().id("cf-scroll").max_h(px(620.0)).overflow_y_scroll().child(body))
            .foot(Button::new("cf-outline-codes", "Outline Codes...").on_click(move |_, _, cx| {
                open_state.edit(cx, |s| s.dialog = Some(Dialog::OutlineCodes))
            }))
            .spacer()
            .foot(self.close_button("Done", cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_formula_naming_no_field_is_refused_and_a_good_one_is_not() {
        let project = AppState::new().project;
        assert!(formula_problem(&project, "[Not A Field] + 1").is_some());
        assert!(formula_problem(&project, "[Duration] / 480").is_none());
        assert!(formula_problem(&project, "   ").is_none(), "empty means typed, not wrong");
    }

    #[test]
    fn summary_sets_inherit_until_they_have_their_own() {
        let mut field = CustomField::new(Slot::new(CustomKind::Number, 1));
        assert!(own_set(&field, IndicatorRow::Summary).is_none());
        assert!(own_set_mut(&mut field, IndicatorRow::Nonsummary).is_some());
        field.summary_indicators = Some(Vec::new());
        assert!(own_set(&field, IndicatorRow::Summary).is_some());
        assert!(own_set(&field, IndicatorRow::ProjectSummary).is_none());
    }

    #[test]
    fn all_fourteen_tests_are_offered() {
        assert_eq!(Test::ALL.len(), 14);
    }
}

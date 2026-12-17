//! Bar Styles: the rows of Project's Bar Styles dialog for the Gantt view on
//! screen, Format Bar for the selected tasks, and the chart's palette.
//!
//! Owned by the Gantt formatting work (Package 3 in `docs/MSP-PARITY.md`).
//! The rows live on the plan (`aop_core::barstyle`); the chart draws them.
//! Everything is applied as it is changed rather than on OK, as the drawing
//! dialog does, because the chart is visible behind the dialog and watching
//! it change is the point; each change is its own undo step.

use gpui::Global;

use aop_core::barstyle::{
    BarEnd, BarFormat, BarStyleRow, BaseColours, COLOURS, CONDITIONS, DateField, EndKind, EndShape, GanttKind, MiddleShape, Pattern,
};

use super::*;

/// Which row of the table is being edited, and which half of the editor is
/// up. Kept apart from the plan: it is where the planner is looking, not
/// part of what they made.
#[derive(Default)]
struct BarStylesUi {
    row: usize,
    text_page: bool,
}

impl Global for BarStylesUi {}

/// The label the name field is filed under among the dialog's inputs. It
/// can never be a whole `#rrggbb`, so the colour handling passes it by.
const NAME_FIELD: &str = "@row-name";

/// The view whose rows the dialog edits: the Gantt view on screen, or the
/// Gantt Chart's when another kind of view is up.
fn editing(s: &AppState) -> GanttKind {
    crate::gantt::gantt_kind(crate::gantt::drawn_view(s)).unwrap_or(GanttKind::GanttChart)
}

impl AppState {
    /// Change the rows a Gantt view draws with, starting from Project's rows
    /// for it when the plan has none of its own yet.
    pub fn edit_bar_rows(&mut self, kind: GanttKind, change: impl FnOnce(&mut Vec<BarStyleRow>)) {
        let palette = self.project.bar_styles.clone();
        self.format_chart(|f| {
            let mut rows = f.effective_rows(kind, &BaseColours::of(&palette));
            change(&mut rows);
            // A list emptied by hand is still the planner's list, so it is
            // kept as one row with no conditions rather than read as a
            // request for Project's rows back.
            if rows.is_empty() {
                rows.push(BarStyleRow { show_for: Vec::new(), ..BarStyleRow::default() });
            }
            f.set_rows(kind, rows);
        });
    }

    /// Project's Format Bar: one change to the bars of every selected task.
    pub fn format_bars(&mut self, change: impl Fn(&mut BarFormat)) {
        let ids: Vec<aop_core::TaskId> = self.selection.iter().filter_map(|&row| self.project.tasks.get(row).map(|t| t.id)).collect();
        if ids.is_empty() {
            self.note("Select the tasks whose bars to format first.");
            return;
        }
        self.format_chart(|f| {
            for id in ids {
                let mut format = f.bars.get(&id).cloned().unwrap_or_default();
                change(&mut format);
                if format.is_empty() {
                    f.bars.remove(&id);
                } else {
                    f.bars.insert(id, format);
                }
            }
        });
    }
}

/// The choices for an enum list, by `Debug` name and label.
fn choices<T: std::fmt::Debug + Copy>(all: &[T], label: impl Fn(T) -> String) -> Vec<Choice> {
    all.iter().map(|v| Choice::new(format!("{v:?}"), label(*v))).collect()
}

fn find<T: std::fmt::Debug + Copy>(all: &[T], picked: &str) -> Option<T> {
    all.iter().copied().find(|v| format!("{v:?}") == picked)
}

fn colour_choices() -> Vec<Choice> {
    COLOURS.iter().map(|(name, value)| Choice::new(*value, *name)).collect()
}

fn field_choices() -> Vec<Choice> {
    std::iter::once(Choice::new("", "(none)")).chain(Field::ALL.iter().map(|f| Choice::new(format!("{f:?}"), f.label()))).collect()
}

fn date_choices() -> Vec<Choice> {
    DateField::all().into_iter().map(|d| Choice::new(format!("{d:?}"), d.label())).collect()
}

/// How a row's middle and ends read in the table.
fn appearance(row: &BarStyleRow) -> String {
    let mut parts = Vec::new();
    if row.start.shape != EndShape::None {
        parts.push(row.start.shape.label().to_string());
    }
    if row.middle != MiddleShape::None {
        parts.push(format!("{} {}", row.middle.label(), row.pattern.label().to_lowercase()));
    }
    if row.end.shape != EndShape::None {
        parts.push(row.end.shape.label().to_string());
    }
    parts.join(" / ")
}

impl DialogHost {
    /// Project's Bar Styles dialog, with Format Bar and the palette below.
    pub(super) fn bar_styles(&mut self, form: &mut Form, window: &mut Window, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let (fields, current, kind, rows, selected, view_label, own) = {
            let s = self.shared.state.read(cx);
            let fields: Vec<(String, String)> =
                s.project.bar_styles.fields().iter().map(|(label, value)| (label.to_string(), value.to_string())).collect();
            let kind = editing(s);
            let library = &s.project.bar_style_rows;
            let rows = library.effective_rows(kind, &BaseColours::of(&s.project.bar_styles));
            (fields, s.gantt_style, kind, rows, s.selection.len(), kind.key(), library.rows_for(kind).is_some())
        };
        let ui = cx.try_global::<BarStylesUi>().map_or((0, false), |u| (u.row, u.text_page));
        let picked = ui.0.min(rows.len().saturating_sub(1));
        let row = rows.get(picked).cloned().unwrap_or_default();

        // One field per colour, made once, and brought back in line with the
        // plan whenever it is not the one being typed in (a palette was
        // picked, or Reset pressed). The row's name field is filed with them.
        let mut wanted = fields.clone();
        wanted.push((NAME_FIELD.to_string(), row.name.clone()));
        let missing: Vec<(String, String)> = match form {
            Form::Bars { hex } => wanted.iter().filter(|(label, _)| !hex.iter().any(|(l, _)| l == label)).cloned().collect(),
            _ => Vec::new(),
        };
        let made: Vec<(String, Entity<TextInput>)> =
            missing.into_iter().map(|(label, value)| (label, self.input("#rrggbb", value, cx))).collect();
        let Form::Bars { hex } = form else { return self.message_box("Bar Styles", "", cx) };
        hex.extend(made);
        for (label, value) in &wanted {
            if let Some((_, input)) = hex.iter().find(|(l, _)| l == label)
                && !input.focus_handle(cx).is_focused(window)
                && input.read(cx).text() != value
            {
                let value = value.clone();
                input.update(cx, |input, cx| input.set_text(value, cx));
            }
        }
        let name_input = hex.iter().find(|(l, _)| l == NAME_FIELD).map(|(_, input)| input.clone());

        // ---- the table of rows
        let state = self.state();
        let pick_row = |n: usize| {
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                cx.set_global(BarStylesUi { row: n, text_page: cx.try_global::<BarStylesUi>().is_some_and(|u| u.text_page) });
                cx.refresh_windows();
            }
        };
        let cell = |w: f32, text: String| div().w(px(w)).flex_none().overflow_hidden().whitespace_nowrap().child(text);
        let header = div()
            .flex()
            .px(px(6.0))
            .py(px(3.0))
            .text_size(px(11.0))
            .text_color(c.ink_soft)
            .bg(c.surface_2)
            .child(cell(130.0, "Name".into()))
            .child(cell(190.0, "Appearance".into()))
            .child(cell(190.0, "Show For ... Tasks".into()))
            .child(cell(36.0, "Row".into()))
            .child(cell(100.0, "From".into()))
            .child(cell(100.0, "To".into()));
        let table_rows = rows.iter().enumerate().map(|(n, r)| {
            let swatch = crate::theme::Palette::resolve(cx.theme().palette, &r.colour).unwrap_or(c.bar);
            div()
                .id(("bar-style-row", n))
                .flex()
                .items_center()
                .px(px(6.0))
                .py(px(2.0))
                .text_size(px(11.5))
                .when(n == picked, |d| d.bg(c.accent_dim))
                .hover(move |d| d.bg(c.hover))
                .on_click(pick_row(n))
                .child(cell(130.0, r.name.clone()))
                .child(
                    div()
                        .w(px(190.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .overflow_hidden()
                        .child(div().w(px(22.0)).h(px(8.0)).flex_none().rounded(px(2.0)).bg(swatch))
                        .child(div().whitespace_nowrap().child(appearance(r))),
                )
                .child(cell(190.0, r.show_for_text()))
                .child(cell(36.0, r.bar_row().to_string()))
                .child(cell(100.0, r.from.label()))
                .child(cell(100.0, r.to.label()))
        });
        let table = div()
            .id("bar-style-table")
            .border_1()
            .border_color(c.line)
            .rounded(px(3.0))
            .child(header)
            .child(div().id("bar-style-rows").max_h(px(190.0)).overflow_y_scroll().children(table_rows));

        let edit = move |state: &Entity<AppState>, cx: &mut App, change: Box<dyn FnOnce(&mut BarStyleRow)>| {
            state.edit(cx, |s| {
                s.edit_bar_rows(kind, |rows| {
                    if let Some(row) = rows.get_mut(picked) {
                        change(row);
                    }
                })
            });
        };
        let row_buttons = {
            let (a, b, d, e, f) = (state.clone(), state.clone(), state.clone(), state.clone(), state.clone());
            div()
                .flex()
                .gap(px(6.0))
                .mt(px(6.0))
                .child(Button::new("bs-insert", "Insert Row").on_click(move |_, _, cx| {
                    a.edit(cx, |s| {
                        s.edit_bar_rows(kind, |rows| {
                            let at = (picked + 1).min(rows.len());
                            rows.insert(at, BarStyleRow { name: "New style".into(), ..BarStyleRow::default() });
                        })
                    });
                    cx.set_global(BarStylesUi { row: picked + 1, text_page: false });
                }))
                .child(Button::new("bs-cut", "Delete Row").on_click(move |_, _, cx| {
                    b.edit(cx, |s| {
                        s.edit_bar_rows(kind, |rows| {
                            if picked < rows.len() {
                                rows.remove(picked);
                            }
                        })
                    });
                }))
                .child(Button::new("bs-up", "Move Up").disabled(picked == 0).on_click(move |_, _, cx| {
                    d.edit(cx, |s| s.edit_bar_rows(kind, |rows| rows.swap(picked, picked.saturating_sub(1))));
                    cx.set_global(BarStylesUi { row: picked.saturating_sub(1), text_page: false });
                }))
                .child(Button::new("bs-down", "Move Down").disabled(picked + 1 >= rows.len()).on_click(move |_, _, cx| {
                    e.edit(cx, |s| {
                        s.edit_bar_rows(kind, |rows| {
                            if picked + 1 < rows.len() {
                                rows.swap(picked, picked + 1);
                            }
                        })
                    });
                    cx.set_global(BarStylesUi { row: picked + 1, text_page: false });
                }))
                .child(div().flex_1())
                .child(Button::new("bs-builtin", "Project's Rows").disabled(!own).tooltip("Draw this view with the rows Project ships for it").on_click(move |_, _, cx| {
                    f.edit(cx, |s| s.format_chart(|lib| lib.set_rows(kind, Vec::new())));
                }))
        };

        // ---- the editor for the picked row
        let select = |id: &'static str, value: String, list: Vec<Choice>, change: fn(&mut BarStyleRow, &str)| {
            let state = state.clone();
            Select::new(id, value, list).on_change(move |picked_value, _, cx| {
                let picked_value = picked_value.to_string();
                edit(&state, cx, Box::new(move |row| change(row, &picked_value)));
            })
        };
        let line = |label: &'static str, control: AnyElement| {
            div().flex().items_center().gap(px(8.0)).min_h(px(28.0)).child(div().w(px(70.0)).flex_none().text_color(c.ink_soft).child(label)).child(div().flex_1().child(control))
        };
        let rename = {
            let state = state.clone();
            let input = name_input.clone();
            Button::new("bs-rename", "Rename").on_click(move |_, _, cx| {
                let Some(input) = &input else { return };
                let name = input.read(cx).text().trim().to_string();
                edit(&state, cx, Box::new(move |row| row.name = name));
            })
        };
        let conditions = CONDITIONS.iter().enumerate().map(|(n, condition)| {
            // Each condition cycles through off, on, and on with Not before it.
            let on = row.show_for.iter().any(|c| c == condition);
            let not = row.show_for.iter().any(|c| c.strip_prefix("Not ") == Some(condition));
            let label = if not { format!("Not {condition}") } else { condition.to_string() };
            let state = state.clone();
            let condition = condition.to_string();
            Button::new(("bs-cond", n), label).selected(on || not).on_click(move |_, _, cx| {
                let condition = condition.clone();
                edit(&state, cx, Box::new(move |row| {
                    let negated = format!("Not {condition}");
                    if row.show_for.contains(&condition) {
                        row.show_for.retain(|c| *c != condition);
                        row.show_for.push(negated);
                    } else if row.show_for.contains(&negated) {
                        row.show_for.retain(|c| *c != negated);
                    } else {
                        row.show_for.push(condition);
                    }
                }));
            })
        });
        let page_tabs = div()
            .flex()
            .gap(px(4.0))
            .child(Button::new("bs-page-bars", "Bars").selected(!ui.1).on_click(move |_, _, cx| cx.set_global(BarStylesUi { row: picked, text_page: false })))
            .child(Button::new("bs-page-text", "Text").selected(ui.1).on_click(move |_, _, cx| cx.set_global(BarStylesUi { row: picked, text_page: true })));
        let page = if ui.1 {
            let slot = |id: &'static str, label: &'static str, value: Option<Field>, set: fn(&mut BarStyleRow, &str)| {
                line(label, select(id, value.map(|f| format!("{f:?}")).unwrap_or_default(), field_choices(), set).into_any_element())
            };
            div()
                .flex()
                .flex_col()
                .child(slot("bs-t-left", "Left:", row.text.left, |r, v| r.text.left = Field::ALL.iter().copied().find(|f| format!("{f:?}") == v)))
                .child(slot("bs-t-right", "Right:", row.text.right, |r, v| r.text.right = Field::ALL.iter().copied().find(|f| format!("{f:?}") == v)))
                .child(slot("bs-t-top", "Top:", row.text.top, |r, v| r.text.top = Field::ALL.iter().copied().find(|f| format!("{f:?}") == v)))
                .child(slot("bs-t-bottom", "Bottom:", row.text.bottom, |r, v| r.text.bottom = Field::ALL.iter().copied().find(|f| format!("{f:?}") == v)))
                .child(slot("bs-t-inside", "Inside:", row.text.inside, |r, v| r.text.inside = Field::ALL.iter().copied().find(|f| format!("{f:?}") == v)))
        } else {
            let shapes = choices(&EndShape::ALL, |s| s.label().to_string());
            let kinds = choices(&EndKind::ALL, |k| k.label().to_string());
            let column = |title: &'static str| div().flex_1().flex().flex_col().gap(px(2.0)).child(div().text_size(px(11.0)).text_color(c.ink_soft).child(title));
            div()
                .flex()
                .gap(px(10.0))
                .child(
                    column("Start")
                        .child(select("bs-s-shape", format!("{:?}", row.start.shape), shapes.clone(), |r, v| r.start.shape = find(&EndShape::ALL, v).unwrap_or_default()))
                        .child(select("bs-s-kind", format!("{:?}", row.start.kind), kinds.clone(), |r, v| r.start.kind = find(&EndKind::ALL, v).unwrap_or_default()))
                        .child(select("bs-s-colour", row.start.colour.clone(), colour_choices(), |r, v| r.start.colour = v.to_string())),
                )
                .child(
                    column("Middle")
                        .child(select("bs-m-shape", format!("{:?}", row.middle), choices(&MiddleShape::ALL, |m| m.label().to_string()), |r, v| r.middle = find(&MiddleShape::ALL, v).unwrap_or_default()))
                        .child(select("bs-m-pattern", format!("{:?}", row.pattern), choices(&Pattern::ALL, |p| p.label().to_string()), |r, v| r.pattern = find(&Pattern::ALL, v).unwrap_or_default()))
                        .child(select("bs-m-colour", row.colour.clone(), colour_choices(), |r, v| r.colour = v.to_string())),
                )
                .child(
                    column("End")
                        .child(select("bs-e-shape", format!("{:?}", row.end.shape), shapes, |r, v| r.end.shape = find(&EndShape::ALL, v).unwrap_or_default()))
                        .child(select("bs-e-kind", format!("{:?}", row.end.kind), kinds, |r, v| r.end.kind = find(&EndKind::ALL, v).unwrap_or_default()))
                        .child(select("bs-e-colour", row.end.colour.clone(), colour_choices(), |r, v| r.end.colour = v.to_string())),
                )
        };
        let editor = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .mt(px(10.0))
            .child(line("Name:", div().flex().gap(px(6.0)).child(div().flex_1().children(name_input)).child(rename).into_any_element()))
            .child(line(
                "Row:",
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(select("bs-row", row.bar_row().to_string(), (1..=4).map(|n: u8| Choice::plain(n.to_string())).collect(), |r, v| r.row = v.parse().unwrap_or(1)))
                    .child(select("bs-from", format!("{:?}", row.from), date_choices(), |r, v| {
                        if let Some(d) = DateField::all().into_iter().find(|d| format!("{d:?}") == v) {
                            r.from = d;
                        }
                    }))
                    .child(select("bs-to", format!("{:?}", row.to), date_choices(), |r, v| {
                        if let Some(d) = DateField::all().into_iter().find(|d| format!("{d:?}") == v) {
                            r.to = d;
                        }
                    }))
                    .into_any_element(),
            ))
            .child(line("Show for:", div().flex().flex_wrap().gap(px(3.0)).children(conditions).into_any_element()))
            .child(page_tabs)
            .child(page);

        // ---- Format Bar, for the selected tasks
        let format_bar = {
            let bars = |id: &'static str, value: String, list: Vec<Choice>, change: fn(&mut BarFormat, &str)| {
                let state = state.clone();
                Select::new(id, value, list).on_change(move |picked_value, _, cx| {
                    let picked_value = picked_value.to_string();
                    state.edit(cx, |s| s.format_bars(|f| change(f, &picked_value)));
                })
            };
            let reset = state.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(bars("fb-colour", String::new(), colour_choices(), |f, v| f.colour = v.to_string()))
                        .child(bars("fb-middle", String::new(), choices(&MiddleShape::ALL, |m| m.label().to_string()), |f, v| f.middle = find(&MiddleShape::ALL, v)))
                        .child(bars("fb-pattern", String::new(), choices(&Pattern::ALL, |p| p.label().to_string()), |f, v| f.pattern = find(&Pattern::ALL, v)))
                        .child(bars("fb-start", String::new(), choices(&EndShape::ALL, |s| s.label().to_string()), |f, v| {
                            f.start = find(&EndShape::ALL, v).map(|shape| BarEnd { shape, ..BarEnd::default() })
                        }))
                        .child(bars("fb-end", String::new(), choices(&EndShape::ALL, |s| s.label().to_string()), |f, v| {
                            f.end = find(&EndShape::ALL, v).map(|shape| BarEnd { shape, ..BarEnd::default() })
                        })),
                )
                .child(
                    div().flex().gap(px(8.0)).items_center().child(Button::new("fb-reset", "Reset").disabled(selected == 0).on_click(move |_, _, cx| {
                        reset.edit(cx, |s| s.format_bars(|f| *f = BarFormat::default()))
                    })).child(hint(
                        if selected == 0 { "Select tasks to give their bars a look of their own." } else { "Colour, middle, pattern, start and end for the selected tasks, over their bar styles." },
                        c,
                    ).min_w_0()),
                )
        };

        // ---- the palette
        let palettes = aop_core::BarStyles::PRESETS.iter().enumerate().map(|(index, (name, colours))| {
            let state = self.state();
            let colour = |at: usize| crate::theme::parse_colour(colours[at]).unwrap_or(c.bar);
            let bar = |at: usize, width: f32, left: f32| {
                div().h(px(4.0)).rounded(px(2.0)).flex_none().bg(colour(at)).w(relative(width)).ml(relative(left))
            };
            div()
                .id(("bar-preset", index))
                .w(px(78.0))
                .h(px(54.0))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(4.0))
                .px(px(6.0))
                .border_1()
                .border_color(if index == current { c.accent } else { c.line })
                .rounded(px(4.0))
                .bg(c.surface_2)
                .hover(move |s| s.border_color(c.accent_line).bg(c.surface_3))
                .tooltip(crate::controls::Tooltip::text(*name))
                .on_click(move |_, _, cx| state.edit(cx, |s| s.apply_bar_preset(index)))
                .child(bar(2, 0.88, 0.0))
                .child(bar(0, 0.46, 0.08))
                .child(bar(1, 0.38, 0.34))
                .child(bar(0, 0.30, 0.60))
        });
        let colour_rows = fields.iter().map(|(label, value)| {
            let swatch = crate::theme::parse_colour(value).unwrap_or(c.surface_2);
            let input = hex.iter().find(|(l, _)| l == label).map(|(_, input)| input.clone());
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .py(px(5.0))
                .border_b_1()
                .border_color(c.line_soft)
                .child(div().w(px(30.0)).h(px(14.0)).rounded(px(3.0)).border_1().border_color(c.line).bg(swatch))
                .child(div().flex_1().text_size(px(12.0)).child(label.clone()))
                .child(div().w(px(110.0)).children(input))
        });

        let body = div()
            .id("bar-styles-body")
            .max_h(px(620.0))
            .overflow_y_scroll()
            .child(heading("Bar styles", c).mt(px(0.0)).mb(px(6.0)))
            .child(hint(
                if own {
                    format!("The {view_label} view's own rows.")
                } else {
                    format!("The {view_label} view draws with Project's rows. Change one to give the view rows of its own.")
                },
                c,
            ))
            .child(table)
            .child(row_buttons)
            .child(editor)
            .child(heading("Format Bar", c).mt(px(18.0)).mb(px(6.0)))
            .child(format_bar)
            .child(heading("Palettes", c).mt(px(18.0)).mb(px(10.0)))
            .child(div().flex().flex_wrap().gap(px(8.0)).children(palettes))
            .child(heading("Individual colours", c).mt(px(18.0)).mb(px(6.0)))
            .children(colour_rows)
            .child(hint(
                "The palette colours the chart's own drawing and Project's rows. Critical task colour is only used while Critical Tasks is switched on, from the Format tab.",
                c,
            ));
        let state = self.state();
        Shape::new("Bar Styles", 820.0, body)
            .foot(Button::new("bars-reset", "Reset colours").on_click(move |_, _, cx| state.edit(cx, |s| s.apply_bar_preset(0))))
            .foot(self.close_button("Close", cx))
    }
}

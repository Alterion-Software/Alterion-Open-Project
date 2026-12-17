//! New Report and the report designer.
//!
//! Owned by the reports work (Package 7 in `docs/MSP-PARITY.md`).
//!
//! Project's New Report starts a report from one of four layouts (Blank,
//! Chart, Table, Comparison) and its Report Design tab and Field List pane
//! then shape it: charts and tables over tasks or resources, the fields each
//! shows, a filter, an outline level, a sort, the chart type, and text boxes.
//! This dialog is both. The designs live on the plan (`Project::report_designs`),
//! so every change is a plan edit, undoable and logged as rule 9 of
//! ARCHITECTURE.md asks, and the Report view draws them.

use gpui::{App, Context, Entity, FocusHandle, Focusable, Subscription, Window, div, prelude::*, px};

use aop_core::reports::{
    ChartType, ElementKind, NewReport, ReportDesign, ReportElement, ReportField, ReportFilter,
    ReportSource,
};

use crate::controls::{Button, Checkbox, Choice, Select, TextInput, TextInputEvent};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::reporting::ReportKind;
use crate::state::{AppState, Edit, ViewKind};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

impl AppState {
    /// Add a report to the plan, laid out from one of Project's starting
    /// points, and say which place it took.
    pub fn add_report_design(&mut self, name: &str, start: NewReport) -> usize {
        let base = if name.trim().is_empty() { "Report" } else { name.trim() };
        let name = self.project.report_designs.unused_name(base);
        self.checkpoint_unscripted();
        self.project.report_designs.designs.push(ReportDesign::new(&name, start));
        self.status = format!("Added the report {name}.");
        self.project.report_designs.designs.len() - 1
    }

    /// Change one report. Nothing is recorded when the change leaves it as
    /// it was, so a click that changes nothing is not an undo step.
    pub fn edit_report_design(&mut self, index: usize, change: impl FnOnce(&mut ReportDesign)) {
        let Some(design) = self.project.report_designs.designs.get(index) else {
            return;
        };
        let mut changed = design.clone();
        change(&mut changed);
        if &changed == design {
            return;
        }
        self.checkpoint_unscripted();
        self.project.report_designs.designs[index] = changed;
    }

    /// Copy a report under a name of its own, as the Organizer copies one.
    pub fn copy_report_design(&mut self, index: usize) -> Option<usize> {
        let mut copy = self.project.report_designs.designs.get(index)?.clone();
        copy.name = self.project.report_designs.unused_name(&format!("Copy of {}", copy.name));
        self.checkpoint_unscripted();
        self.status = format!("Copied the report as {}.", copy.name);
        self.project.report_designs.designs.push(copy);
        Some(self.project.report_designs.designs.len() - 1)
    }

    /// Delete a report. A Report view showing it moves to the Project
    /// Overview, and one showing a report further down the list keeps
    /// showing that report at its new place.
    pub fn delete_report_design(&mut self, index: usize) {
        if index >= self.project.report_designs.designs.len() {
            return;
        }
        self.checkpoint_unscripted();
        let gone = self.project.report_designs.designs.remove(index);
        if let ReportKind::Designed(shown) = self.report_page {
            let shown = usize::from(shown);
            if shown == index {
                self.report_page = ReportKind::ProjectOverview;
            } else if shown > index {
                self.report_page = ReportKind::Designed((shown - 1) as u16);
            }
        }
        self.status = format!("Deleted the report {}.", gone.name);
    }
}

/// New Report: start a report, and design the plan's reports.
pub struct NewReportDialog {
    shared: Shared,
    focus: FocusHandle,
    /// The name for a new report, or the new name for the one picked.
    name: Entity<TextInput>,
    /// The picked box's title, and a text box's text.
    title: Entity<TextInput>,
    text: Entity<TextInput>,
    design: Option<usize>,
    element: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl NewReportDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| TextInput::new("Report name", cx));
        let title = cx.new(|cx| TextInput::new("Title", cx));
        let text = cx.new(|cx| TextInput::multi_line("Text", cx));
        let focus = name.read(cx).focus_handle(cx);
        take_focus(&focus, window, cx);
        // Enter in the title keeps what was typed; the text box is several
        // lines, so its Apply button does.
        let subscriptions = vec![cx.subscribe(&title, |this: &mut Self, _, event: &TextInputEvent, cx| {
            if *event == TextInputEvent::Submit {
                this.commit(cx);
            }
        })];
        // Open on the report being viewed, when it is a designed one, since
        // that is the one a planner reaching for the designer means to change.
        let shown = match shared.state.read(cx).report_page {
            ReportKind::Designed(index) if shared.state.read(cx).view == ViewKind::Report => Some(usize::from(index)),
            _ => None,
        };
        let mut dialog = Self {
            shared: shared.clone(),
            focus,
            name,
            title,
            text,
            design: None,
            element: None,
            _subscriptions: subscriptions,
        };
        if let Some(index) = shown {
            dialog.pick_design(index, cx);
        }
        dialog
    }

    fn designs(&self, cx: &App) -> Vec<ReportDesign> {
        self.shared.state.read(cx).project.report_designs.designs.clone()
    }

    fn picked_element(&self, cx: &App) -> Option<ReportElement> {
        let designs = self.designs(cx);
        designs.get(self.design?)?.elements.get(self.element?).cloned()
    }

    /// Write the title and text inputs into the box they were loaded from.
    fn commit(&mut self, cx: &mut Context<Self>) {
        let (Some(design), Some(element)) = (self.design, self.element) else {
            return;
        };
        let title = self.title.read(cx).text().to_string();
        let text = self.text.read(cx).text().to_string();
        self.shared.state.edit(cx, |s| {
            s.edit_report_design(design, |d| {
                if let Some(e) = d.elements.get_mut(element) {
                    e.title = title;
                    if e.kind == ElementKind::Text {
                        e.text = text;
                    }
                }
            });
        });
    }

    fn pick_design(&mut self, index: usize, cx: &mut Context<Self>) {
        self.commit(cx);
        let Some(design) = self.designs(cx).get(index).cloned() else {
            return;
        };
        self.design = Some(index);
        self.name.update(cx, |input, cx| input.set_text(design.name.clone(), cx));
        self.load_element(if design.elements.is_empty() { None } else { Some(0) }, cx);
    }

    fn pick_element(&mut self, index: usize, cx: &mut Context<Self>) {
        self.commit(cx);
        self.load_element(Some(index), cx);
    }

    fn load_element(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.element = index;
        let (title, text) = self
            .picked_element(cx)
            .map(|e| (e.title, e.text))
            .unwrap_or_default();
        self.title.update(cx, |input, cx| input.set_text(title, cx));
        self.text.update(cx, |input, cx| input.set_text(text, cx));
        cx.notify();
    }

    fn create(&mut self, start: NewReport, cx: &mut Context<Self>) {
        self.commit(cx);
        let name = self.name.read(cx).text().to_string();
        let index = self.shared.state.edit(cx, |s| s.add_report_design(&name, start));
        self.pick_design(index, cx);
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        let Some(design) = self.design else {
            return;
        };
        let name = self.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        // Another report's name would make the Custom menu list two rows
        // that read the same.
        let taken = self
            .designs(cx)
            .iter()
            .enumerate()
            .any(|(i, d)| i != design && d.name.eq_ignore_ascii_case(&name));
        if taken {
            self.shared.state.edit(cx, |s| s.note(format!("Another report is already called {name}.")));
            return;
        }
        self.shared.state.edit(cx, |s| s.edit_report_design(design, |d| d.name = name));
    }

    fn change_element(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ReportElement)) {
        self.commit(cx);
        let (Some(design), Some(element)) = (self.design, self.element) else {
            return;
        };
        self.shared.state.edit(cx, |s| {
            s.edit_report_design(design, |d| {
                if let Some(e) = d.elements.get_mut(element) {
                    change(e);
                }
            });
        });
    }

    fn add_element(&mut self, kind: ElementKind, cx: &mut Context<Self>) {
        self.commit(cx);
        let Some(design) = self.design else {
            return;
        };
        let element = match kind {
            ElementKind::Chart => ReportElement::chart("Chart"),
            ElementKind::Table => ReportElement::table("Table"),
            ElementKind::Text => ReportElement::text("Text", ""),
        };
        let mut at = 0;
        self.shared.state.edit(cx, |s| {
            s.edit_report_design(design, |d| {
                d.elements.push(element);
                at = d.elements.len() - 1;
            });
        });
        self.load_element(Some(at), cx);
    }

    /// Move the picked box up (`-1`) or down (`1`) the page.
    fn move_element(&mut self, by: isize, cx: &mut Context<Self>) {
        self.commit(cx);
        let (Some(design), Some(element)) = (self.design, self.element) else {
            return;
        };
        let Some(to) = element.checked_add_signed(by) else {
            return;
        };
        let count = self.designs(cx).get(design).map_or(0, |d| d.elements.len());
        if to >= count {
            return;
        }
        self.shared.state.edit(cx, |s| s.edit_report_design(design, |d| d.elements.swap(element, to)));
        self.element = Some(to);
        cx.notify();
    }

    fn remove_element(&mut self, cx: &mut Context<Self>) {
        let (Some(design), Some(element)) = (self.design, self.element) else {
            return;
        };
        self.shared.state.edit(cx, |s| {
            s.edit_report_design(design, |d| {
                if element < d.elements.len() {
                    d.elements.remove(element);
                }
            });
        });
        let left = self.designs(cx).get(design).map_or(0, |d| d.elements.len());
        self.load_element(if left == 0 { None } else { Some(element.min(left - 1)) }, cx);
    }

    fn view_report(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        let Some(index) = self.design.and_then(|d| u16::try_from(d).ok()) else {
            return;
        };
        self.shared.state.edit(cx, |s| {
            s.show_report(ReportKind::Designed(index));
            s.dialog = None;
        });
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        let Some(design) = self.design else {
            return;
        };
        if let Some(index) = self.shared.state.edit(cx, |s| s.copy_report_design(design)) {
            self.pick_design(index, cx);
        }
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(design) = self.design else {
            return;
        };
        self.shared.state.edit(cx, |s| s.delete_report_design(design));
        self.design = None;
        self.load_element(None, cx);
        self.name.update(cx, |input, cx| input.set_text("", cx));
    }

    /// The settings of the picked chart or table: Project's Field List.
    fn field_list(&self, element: &ReportElement, cx: &mut Context<Self>) -> gpui::Div {
        let this = cx.entity().downgrade();
        let c = *cx.colours();
        let source = element.source;
        let chart = element.kind == ElementKind::Chart;

        let on = this.clone();
        let sources = Select::new(
            "rd-source",
            if source == ReportSource::Tasks { "tasks" } else { "resources" },
            vec![Choice::new("tasks", "Tasks"), Choice::new("resources", "Resources")],
        )
        .width(200.0)
        .on_change(move |value, _, cx| {
            let source = if value == "resources" { ReportSource::Resources } else { ReportSource::Tasks };
            let _ = on.update(cx, |this, cx| {
                this.change_element(cx, |e| {
                    e.source = source;
                    // A field or filter the other kind of row lacks would
                    // otherwise sit there doing nothing.
                    e.fields.retain(|f| f.applies_to(source));
                    if !e.filter.applies_to(source) {
                        e.filter = ReportFilter::All;
                    }
                    if e.sort.is_some_and(|f| !f.applies_to(source)) {
                        e.sort = None;
                    }
                    if source == ReportSource::Resources {
                        e.outline_level = 0;
                    }
                });
            });
        });

        let on = this.clone();
        let filters = Select::new(
            "rd-filter",
            index_of(&ReportFilter::ALL, element.filter),
            ReportFilter::ALL
                .iter()
                .enumerate()
                .filter(|(_, f)| f.applies_to(source))
                .map(|(i, f)| Choice::new(i.to_string(), f.label()))
                .collect(),
        )
        .width(200.0)
        .on_change(move |value, _, cx| {
            if let Some(&filter) = value.parse::<usize>().ok().and_then(|i| ReportFilter::ALL.get(i)) {
                let _ = on.update(cx, |this, cx| this.change_element(cx, |e| e.filter = filter));
            }
        });

        let on = this.clone();
        let outline = Select::new(
            "rd-outline",
            element.outline_level.to_string(),
            std::iter::once(Choice::new("0", "All Subtasks"))
                .chain((1..=9).map(|n| Choice::new(n.to_string(), format!("Level {n}"))))
                .collect(),
        )
        .width(200.0)
        .disabled(source == ReportSource::Resources)
        .on_change(move |value, _, cx| {
            if let Ok(level) = value.parse::<u8>() {
                let _ = on.update(cx, |this, cx| this.change_element(cx, |e| e.outline_level = level));
            }
        });

        let on = this.clone();
        let sort = Select::new(
            "rd-sort",
            element.sort.map_or_else(|| "none".to_string(), |f| index_of(&ReportField::ALL, f)),
            std::iter::once(Choice::new("none", "No sort"))
                .chain(
                    ReportField::ALL
                        .iter()
                        .enumerate()
                        .filter(|(_, f)| f.applies_to(source))
                        .map(|(i, f)| Choice::new(i.to_string(), f.label())),
                )
                .collect(),
        )
        .width(200.0)
        .on_change(move |value, _, cx| {
            let field = value.parse::<usize>().ok().and_then(|i| ReportField::ALL.get(i).copied());
            let _ = on.update(cx, |this, cx| this.change_element(cx, |e| e.sort = field));
        });
        let on = this.clone();
        let descending = Checkbox::new("rd-desc", element.sort_descending)
            .label("Descending")
            .on_toggle(move |checked, _, cx| {
                let _ = on.update(cx, |this, cx| this.change_element(cx, |e| e.sort_descending = checked));
            });

        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(labelled("Show:", 110.0, sources, cx))
            .child(labelled("Filter:", 110.0, filters, cx))
            .child(labelled("Outline level:", 110.0, outline, cx))
            .child(labelled(
                "Sort by:",
                110.0,
                div().flex().items_center().gap(px(10.0)).child(sort).child(descending),
                cx,
            ));
        if chart {
            let on = this.clone();
            let kinds = Select::new(
                "rd-chart",
                index_of(&ChartType::ALL, element.chart),
                ChartType::ALL.iter().enumerate().map(|(i, k)| Choice::new(i.to_string(), k.label())).collect(),
            )
            .width(200.0)
            .on_change(move |value, _, cx| {
                if let Some(&kind) = value.parse::<usize>().ok().and_then(|i| ChartType::ALL.get(i)) {
                    let _ = on.update(cx, |this, cx| this.change_element(cx, |e| e.chart = kind));
                }
            });
            list = list.child(labelled("Chart type:", 110.0, kinds, cx));
        }

        // The fields, in Project's Field List order. A chart plots the
        // measured ones against the row names; a table shows any of them, in
        // the order they were ticked.
        let fields = ReportField::ALL
            .iter()
            .enumerate()
            .filter(|(_, f)| f.applies_to(source) && (!chart || f.is_numeric()))
            .map(|(i, &field)| {
                let on = this.clone();
                Checkbox::new(("rd-field", i), element.fields.contains(&field))
                    .label(field.label())
                    .on_toggle(move |checked, _, cx| {
                        let _ = on.update(cx, |this, cx| {
                            this.change_element(cx, |e| {
                                e.fields.retain(|f| *f != field);
                                if checked {
                                    e.fields.push(field);
                                }
                            });
                        });
                    })
            })
            .map(|checkbox| div().w(px(170.0)).child(checkbox));
        let heading = if chart {
            "Fields to chart (by the row names):"
        } else {
            "Fields, in the order they were ticked:"
        };
        list.child(div().mt(px(8.0)).text_color(c.ink_soft).child(heading))
            .child(div().flex().flex_wrap().gap(px(2.0)).children(fields))
            .when(chart && element.chart == ChartType::Pie, |d| {
                d.child(note("A pie chart draws the first field only.", false, cx))
            })
    }
}

/// The place of `item` in `all`, as a menu value.
fn index_of<T: PartialEq>(all: &[T], item: T) -> String {
    all.iter().position(|x| *x == item).unwrap_or(0).to_string()
}

fn element_label(element: &ReportElement) -> String {
    let kind = match element.kind {
        ElementKind::Chart => "Chart",
        ElementKind::Table => "Table",
        ElementKind::Text => "Text box",
    };
    if element.title.is_empty() {
        kind.to_string()
    } else {
        format!("{kind}: {}", element.title)
    }
}

impl Render for NewReportDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let state = self.shared.state.clone();
        let designs = self.designs(cx);
        // Undo can take a report or a box away under the dialog.
        if self.design.is_some_and(|d| d >= designs.len()) {
            self.design = None;
            self.element = None;
        }
        let design = self.design.and_then(|d| designs.get(d));
        if let Some(design) = design
            && self.element.is_some_and(|e| e >= design.elements.len())
        {
            self.element = None;
        }

        // ---- left: a new report, and the plan's reports
        let starts = NewReport::ALL.iter().map(|&start| {
            Button::new(("rd-new", start as usize), start.label())
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.create(start, cx)))
                .into_any_element()
        });
        let reports = designs.iter().enumerate().map(|(i, d)| {
            Button::new(("rd-design", i), d.name.clone())
                .ghost()
                .selected(self.design == Some(i))
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.pick_design(i, cx)))
                .into_any_element()
        });
        let left = div()
            .w(px(230.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(div().text_color(c.ink_soft).child("Name:"))
            .child(self.name.clone())
            .child(div().text_color(c.ink_soft).child("New report from:"))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(starts))
            .child(div().mt(px(10.0)).text_color(c.ink_soft).child("Reports in this plan:"))
            .when(designs.is_empty(), |d| d.child(note("None yet. Name one and pick how it starts.", false, cx)))
            .child(div().flex().flex_col().gap(px(2.0)).children(reports));

        // ---- right: the picked report
        let right = match design {
            None => div().flex_1().child(note(
                "Project's New Report: a Blank report holds a title; Chart starts with a chart of work by top-level task; Table with a table of the top-level tasks; Comparison with two charts side by side. Pick a report on the left to design it.",
                false,
                cx,
            )),
            Some(design) => {
                let actions = div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(Button::new("rd-view", "View Report").primary().on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.view_report(cx))))
                    .child(Button::new("rd-rename", "Rename").on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.rename(cx))))
                    .child(Button::new("rd-copy", "Copy").on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.copy(cx))))
                    .child(Button::new("rd-delete", "Delete").danger().on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.delete(cx))));
                let boxes = design.elements.iter().enumerate().map(|(i, e)| {
                    Button::new(("rd-element", i), element_label(e))
                        .ghost()
                        .selected(self.element == Some(i))
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.pick_element(i, cx)))
                        .into_any_element()
                });
                let picked = self.element.is_some();
                let tools = div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(Button::new("rd-add-chart", "Add Chart").on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.add_element(ElementKind::Chart, cx))))
                    .child(Button::new("rd-add-table", "Add Table").on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.add_element(ElementKind::Table, cx))))
                    .child(Button::new("rd-add-text", "Add Text Box").on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.add_element(ElementKind::Text, cx))))
                    .child(Button::new("rd-up", "Move Up").disabled(!picked).on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.move_element(-1, cx))))
                    .child(Button::new("rd-down", "Move Down").disabled(!picked).on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.move_element(1, cx))))
                    .child(Button::new("rd-remove", "Remove").disabled(!picked).on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.remove_element(cx))));

                let mut right = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(actions)
                    .child(div().text_color(c.ink_soft).child(format!("On the page of {} ({}):", design.name, design.kind)))
                    .child(div().flex().flex_col().gap(px(2.0)).children(boxes))
                    .child(tools);
                if let Some(element) = self.element.and_then(|e| design.elements.get(e)).cloned() {
                    let mut editor = div()
                        .mt(px(6.0))
                        .pt(px(8.0))
                        .border_t_1()
                        .border_color(c.line)
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(labelled("Title:", 110.0, self.title.clone(), cx));
                    editor = match element.kind {
                        ElementKind::Text => editor
                            .child(labelled("Text:", 110.0, div().h(px(90.0)).child(self.text.clone()), cx))
                            .child(note("Apply keeps the title and text; Enter in the title keeps the title.", false, cx)),
                        _ => editor.child(self.field_list(&element, cx)),
                    };
                    right = right.child(editor);
                }
                right
            }
        };

        let body = div()
            .id("rd-body")
            .max_h(px(560.0))
            .overflow_y_scroll()
            .flex()
            .gap(px(16.0))
            .child(left)
            .child(right);
        let closing = state.clone();
        let foot = vec![
            Button::new("rd-apply", "Apply")
                .on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.commit(cx)))
                .into_any_element(),
            Button::new("dlg-close", "Close")
                .primary()
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    this.commit(cx);
                    closing.edit(cx, |s| s.dialog = None);
                }))
                .into_any_element(),
        ];
        frame("New Report", 880.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn designs_are_added_named_edited_copied_and_deleted_as_plan_edits() {
        // A change that changes nothing is not an undo step.
        let mut state = AppState::new();
        state.project.report_designs.designs.push(ReportDesign::new("Report", NewReport::Chart));
        assert!(!state.can_undo());
        state.edit_report_design(0, |_| {});
        assert!(!state.can_undo());
        state.edit_report_design(0, |d| d.elements[1].chart = ChartType::Pie);
        assert!(state.can_undo());
        assert_eq!(state.project.report_designs.designs[0].elements[1].chart, ChartType::Pie);

        let first = state.add_report_design("", NewReport::Chart);
        let second = state.add_report_design("Report", NewReport::Table);
        let designs = &state.project.report_designs.designs;
        assert_eq!((first, second), (1, 2));
        assert_eq!(designs[1].name, "Report 2");
        assert_eq!(designs[2].name, "Report 3");
        state.delete_report_design(2);
        state.delete_report_design(1);

        let copy = state.copy_report_design(0).unwrap();
        assert_eq!(state.project.report_designs.designs[copy].name, "Copy of Report");

        // Deleting the first keeps the view on the report it was showing.
        state.show_report(ReportKind::Designed(1));
        state.delete_report_design(0);
        assert_eq!(state.report_page, ReportKind::Designed(0));
        assert_eq!(state.project.report_designs.designs[0].name, "Copy of Report");
        state.delete_report_design(0);
        assert_eq!(state.report_page, ReportKind::ProjectOverview);
        assert!(state.project.report_designs.designs.is_empty());
    }

    #[test]
    fn menu_values_read_back_to_their_item() {
        assert_eq!(index_of(&ChartType::ALL, ChartType::Pie), "3");
        assert_eq!(index_of(&ReportFilter::ALL, ReportFilter::All), "0");
        assert_eq!(element_label(&ReportElement::table("People")), "Table: People");
        assert_eq!(element_label(&ReportElement::text("", "")), "Text box");
    }
}

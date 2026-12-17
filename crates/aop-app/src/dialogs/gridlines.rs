//! The Gridlines and Progress Lines dialogs.
//!
//! Owned by the Gantt formatting work (Package 3 in `docs/MSP-PARITY.md`).
//! Both edit a copy and write it to the plan on OK, as Project's do, so a
//! dialog cancelled leaves nothing behind and one confirmed is one undo step.

use chrono::NaiveDate;
use gpui::{Context, Entity, FocusHandle, Window, div, prelude::*, px};

use aop_core::barstyle::{COLOURS, GridLine, Gridlines, LineSpec, LineType, ProgressLines, ProgressRecurrence, ProgressRelation};

use crate::controls::{Button, Checkbox, Choice, Select, TextInput};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::state::Edit;
use crate::workspace::Shared;

fn colour_choices() -> Vec<Choice> {
    COLOURS.iter().map(|(name, value)| Choice::new(*value, *name)).collect()
}

fn type_choices() -> Vec<Choice> {
    LineType::ALL.iter().map(|t| Choice::plain(t.label())).collect()
}

fn line_type(label: &str) -> LineType {
    LineType::ALL.iter().copied().find(|t| t.label() == label).unwrap_or_default()
}

/// Gridlines.
pub struct GridlinesDialog {
    shared: Shared,
    focus: FocusHandle,
    draft: Gridlines,
    /// The three lines the Format tab also switches, kept here so the
    /// dialog and the menu agree: a type of None is the switch off.
    rows: bool,
    columns: bool,
    status: bool,
    picked: GridLine,
}

impl GridlinesDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let s = shared.state.read(cx);
        let draft = s.project.bar_style_rows.gridlines.clone();
        let (rows, columns, status) = (s.grid_rows, s.grid_columns, s.grid_status_date);
        Self { shared: shared.clone(), focus, draft, rows, columns, status, picked: GridLine::GanttRows }
    }

    /// The line as the dialog shows it, the Format tab's switch folded in.
    fn shown(&self, line: GridLine) -> LineSpec {
        let mut spec = self.draft.spec(line);
        let off = match line {
            GridLine::GanttRows => !self.rows,
            GridLine::BottomTierColumns => !self.columns,
            GridLine::StatusDate => !self.status,
            _ => false,
        };
        if off {
            spec.kind = LineType::None;
        }
        spec
    }

    /// Change the picked line.
    fn set(&mut self, change: impl FnOnce(&mut LineSpec)) {
        let line = self.picked;
        let mut spec = self.shown(line);
        change(&mut spec);
        let on = spec.kind != LineType::None;
        match line {
            GridLine::GanttRows => self.rows = on,
            GridLine::BottomTierColumns => self.columns = on,
            GridLine::StatusDate => self.status = on,
            _ => {}
        }
        // A switched line keeps its type when it is switched off, so turning
        // it back on from the menu brings back what was set here.
        if !on && matches!(line, GridLine::GanttRows | GridLine::BottomTierColumns | GridLine::StatusDate) {
            spec.kind = self.draft.spec(line).kind;
        }
        if spec == line.default_spec() {
            self.draft.lines.remove(&line);
        } else {
            self.draft.lines.insert(line, spec);
        }
    }

    fn pick(&self, id: &'static str, value: String, choices: Vec<Choice>, change: impl Fn(&mut LineSpec, &str) + 'static, cx: &mut Context<Self>) -> Select {
        let this = cx.entity().downgrade();
        Select::new(id, value, choices).on_change(move |picked, _, cx| {
            let _ = this.update(cx, |d, cx| {
                d.set(|spec| change(spec, picked));
                cx.notify();
            });
        })
    }
}

impl Render for GridlinesDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *crate::theme::ActiveTheme::colours(&**cx);
        let list = div().w(px(170.0)).flex_none().border_1().border_color(c.line).rounded(px(3.0)).children(GridLine::ALL.iter().enumerate().map(|(n, line)| {
            let line = *line;
            div()
                .id(("gl-line", n))
                .px(px(6.0))
                .py(px(3.0))
                .text_size(px(12.0))
                .when(self.picked == line, |row| row.bg(c.accent_dim))
                .hover(move |row| row.bg(c.hover))
                .on_click(cx.listener(move |d, _, _, cx| {
                    d.picked = line;
                    cx.notify();
                }))
                .child(line.label())
        }));
        let spec = self.shown(self.picked);
        let intervals = ["None", "2", "3", "4"].iter().map(|n| Choice::plain(*n)).collect();
        let interval = if spec.interval >= 2 { spec.interval.to_string() } else { "None".into() };
        let mut fields = div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(div().text_size(px(12.0)).text_color(c.ink_soft).child("Normal"))
            .child(labelled("Type:", 70.0, self.pick("gl-type", spec.kind.label().into(), type_choices(), |s, v| s.kind = line_type(v), cx), cx))
            .child(labelled("Colour:", 70.0, self.pick("gl-colour", spec.colour.clone(), colour_choices(), |s, v| s.colour = v.to_string(), cx), cx));
        if self.picked.has_interval() {
            fields = fields
                .child(div().mt(px(8.0)).text_size(px(12.0)).text_color(c.ink_soft).child("At interval"))
                .child(labelled("Every:", 70.0, self.pick("gl-every", interval, intervals, |s, v| s.interval = v.parse().unwrap_or(0), cx), cx))
                .child(labelled("Type:", 70.0, self.pick("gl-itype", spec.interval_kind.label().into(), type_choices(), |s, v| s.interval_kind = line_type(v), cx), cx))
                .child(labelled("Colour:", 70.0, self.pick("gl-icolour", spec.interval_colour.clone(), colour_choices(), |s, v| s.interval_colour = v.to_string(), cx), cx));
        }
        let body = div()
            .flex()
            .flex_col()
            .child(div().flex().gap(px(14.0)).child(list).child(fields))
            .child(note(
                "Sheet rows and columns belong to the table and are set from its own options. Bar Rows separate the bar rows of a view whose bar styles use more than one.",
                false,
                cx,
            ));
        let state = self.shared.state.clone();
        let foot = vec![
            Button::new("gl-ok", "OK")
                .primary()
                .on_click(cx.listener(|d, _, _, cx| {
                    let (draft, rows, columns, status) = (d.draft.clone(), d.rows, d.columns, d.status);
                    d.shared.state.edit(cx, |s| {
                        s.format_chart(|f| f.gridlines = draft);
                        s.grid_rows = rows;
                        s.grid_columns = columns;
                        s.grid_status_date = status;
                        s.dialog = None;
                    });
                }))
                .into_any_element(),
            Button::new("gl-cancel", "Cancel")
                .on_click(cx.listener(|d, _, _, cx| d.shared.state.edit(cx, |s| s.dialog = None)))
                .into_any_element(),
        ];
        frame("Gridlines", 500.0, &self.focus, body, foot, &state, cx)
    }
}

/// Progress Lines.
pub struct ProgressLinesDialog {
    shared: Shared,
    focus: FocusHandle,
    draft: ProgressLines,
    /// A date being typed for the list of chosen dates.
    date: Entity<TextInput>,
    problem: Option<String>,
}

/// Read a typed date in the forms people type them.
fn parse_date(text: &str) -> Option<NaiveDate> {
    let text = text.trim();
    ["%Y-%m-%d", "%d/%m/%Y", "%d/%m/%y", "%d %b %Y", "%d %B %Y"].iter().find_map(|f| NaiveDate::parse_from_str(text, f).ok())
}

impl ProgressLinesDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let draft = shared.state.read(cx).project.bar_style_rows.progress.clone();
        let date = cx.new(|cx| TextInput::new("2026-03-31", cx));
        Self { shared: shared.clone(), focus, draft, date, problem: None }
    }

    fn pick(&self, id: &'static str, value: String, choices: Vec<Choice>, set: impl Fn(&mut ProgressLines, &str) + 'static, cx: &mut Context<Self>) -> Select {
        let this = cx.entity().downgrade();
        Select::new(id, value, choices).on_change(move |picked, _, cx| {
            let _ = this.update(cx, |d, cx| {
                set(&mut d.draft, picked);
                cx.notify();
            });
        })
    }

    fn check(&self, id: &'static str, label: &'static str, on: bool, set: fn(&mut ProgressLines, bool), cx: &mut Context<Self>) -> Checkbox {
        let this = cx.entity().downgrade();
        Checkbox::new(id, on).label(label).on_toggle(move |on, _, cx| {
            let _ = this.update(cx, |d, cx| {
                set(&mut d.draft, on);
                cx.notify();
            });
        })
    }

    fn add_date(&mut self, cx: &mut Context<Self>) {
        match parse_date(self.date.read(cx).text()) {
            Some(date) => {
                if !self.draft.dates.contains(&date) {
                    self.draft.dates.push(date);
                    self.draft.dates.sort();
                }
                self.date.update(cx, |input, cx| input.set_text("", cx));
                self.problem = None;
            }
            None => self.problem = Some("Type a date such as 2026-03-31 or 31/03/2026.".into()),
        }
        cx.notify();
    }
}

/// The recurrence as the list names it.
fn recurrence_label(recurring: Option<ProgressRecurrence>) -> &'static str {
    match recurring {
        None => "None",
        Some(ProgressRecurrence::Daily(_)) => "Daily",
        Some(ProgressRecurrence::Weekly(..)) => "Weekly",
        Some(ProgressRecurrence::Monthly(..)) => "Monthly",
    }
}

const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

impl Render for ProgressLinesDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *crate::theme::ActiveTheme::colours(&**cx);
        let d = self.draft.clone();
        let at = if d.at_current_date { "Current date" } else { "Project status date" };
        let at_list = ["Project status date", "Current date"].iter().map(|v| Choice::plain(*v)).collect();
        let recur = ["None", "Daily", "Weekly", "Monthly"].iter().map(|v| Choice::plain(*v)).collect();
        let every = (1..=12u16).map(|n| Choice::plain(n.to_string())).collect::<Vec<_>>();
        let (every_value, on_value) = match d.recurring {
            Some(ProgressRecurrence::Daily(n)) => (n, String::new()),
            Some(ProgressRecurrence::Weekly(n, day)) => (n, WEEKDAYS[day as usize % 7].to_string()),
            Some(ProgressRecurrence::Monthly(n, day)) => (n, day.to_string()),
            None => (1, String::new()),
        };
        let mut repeat = div().flex().flex_col().gap(px(4.0)).child(labelled(
            "Recurring:",
            110.0,
            self.pick("pl-recur", recurrence_label(d.recurring).into(), recur, |p, v| {
                p.recurring = match v {
                    "Daily" => Some(ProgressRecurrence::Daily(1)),
                    "Weekly" => Some(ProgressRecurrence::Weekly(1, 4)),
                    "Monthly" => Some(ProgressRecurrence::Monthly(1, 1)),
                    _ => None,
                }
            }, cx),
            cx,
        ));
        if d.recurring.is_some() {
            repeat = repeat.child(labelled(
                "Every:",
                110.0,
                self.pick("pl-every", every_value.to_string(), every, |p, v| {
                    let n = v.parse().unwrap_or(1);
                    p.recurring = p.recurring.map(|r| match r {
                        ProgressRecurrence::Daily(_) => ProgressRecurrence::Daily(n),
                        ProgressRecurrence::Weekly(_, day) => ProgressRecurrence::Weekly(n, day),
                        ProgressRecurrence::Monthly(_, day) => ProgressRecurrence::Monthly(n, day),
                    });
                }, cx),
                cx,
            ));
        }
        match d.recurring {
            Some(ProgressRecurrence::Weekly(..)) => {
                repeat = repeat.child(labelled(
                    "On:",
                    110.0,
                    self.pick("pl-on", on_value, WEEKDAYS.iter().map(|w| Choice::plain(*w)).collect(), |p, v| {
                        let day = WEEKDAYS.iter().position(|w| *w == v).unwrap_or(4) as u8;
                        if let Some(ProgressRecurrence::Weekly(n, _)) = p.recurring {
                            p.recurring = Some(ProgressRecurrence::Weekly(n, day));
                        }
                    }, cx),
                    cx,
                ));
            }
            Some(ProgressRecurrence::Monthly(..)) => {
                repeat = repeat.child(labelled(
                    "On day:",
                    110.0,
                    self.pick("pl-day", on_value, (1..=28).map(|n: u8| Choice::plain(n.to_string())).collect(), |p, v| {
                        let day = v.parse().unwrap_or(1);
                        if let Some(ProgressRecurrence::Monthly(n, _)) = p.recurring {
                            p.recurring = Some(ProgressRecurrence::Monthly(n, day));
                        }
                    }, cx),
                    cx,
                ));
            }
            _ => {}
        }
        let dates = div().flex().flex_wrap().gap(px(4.0)).children(d.dates.iter().enumerate().map(|(n, date)| {
            let date = *date;
            Button::new(("pl-date", n), date.format("%d %b %Y").to_string())
                .tooltip("Remove this date")
                .on_click(cx.listener(move |dlg, _, _, cx| {
                    dlg.draft.dates.retain(|d| *d != date);
                    cx.notify();
                }))
        }));
        let relation = if d.relation == ProgressRelation::BaselinePlan { "Baseline plan" } else { "Actual plan" };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(self.check("pl-current", "Always display current progress line", d.current, |p, on| p.current = on, cx))
            .child(labelled("At:", 110.0, self.pick("pl-at", at.into(), at_list, |p, v| p.at_current_date = v == "Current date", cx), cx))
            .child(div().h(px(6.0)))
            .child(repeat)
            .child(div().h(px(6.0)))
            .child(labelled(
                "Selected dates:",
                110.0,
                div().flex().gap(px(6.0)).child(div().flex_1().child(self.date.clone())).child(Button::new("pl-add", "Add").on_click(cx.listener(|d, _, _, cx| d.add_date(cx)))),
                cx,
            ))
            .child(dates)
            .children(self.problem.clone().map(|p| note(p, true, cx)))
            .child(div().h(px(6.0)))
            .child(labelled(
                "In relation to:",
                110.0,
                self.pick("pl-relation", relation.into(), ["Actual plan", "Baseline plan"].iter().map(|v| Choice::plain(*v)).collect(), |p, v| {
                    p.relation = if v == "Baseline plan" { ProgressRelation::BaselinePlan } else { ProgressRelation::ActualPlan }
                }, cx),
                cx,
            ))
            .child(div().mt(px(8.0)).text_size(px(12.0)).text_color(c.ink_soft).child("Line styles"))
            .child(labelled("Current line:", 110.0, self.pick("pl-ctype", d.current_kind.label().into(), type_choices(), |p, v| p.current_kind = line_type(v), cx), cx))
            .child(labelled("Its colour:", 110.0, self.pick("pl-ccolour", d.current_colour.clone(), colour_choices(), |p, v| p.current_colour = v.to_string(), cx), cx))
            .child(labelled("Other lines:", 110.0, self.pick("pl-otype", d.other_kind.label().into(), type_choices(), |p, v| p.other_kind = line_type(v), cx), cx))
            .child(labelled("Their colour:", 110.0, self.pick("pl-ocolour", d.other_colour.clone(), colour_choices(), |p, v| p.other_colour = v.to_string(), cx), cx))
            .child(self.check("pl-show-date", "Show date for each progress line", d.show_date, |p, on| p.show_date = on, cx))
            .child(note("A task behind the line's date bends it to the left, a task ahead of it to the right.", false, cx));
        let state = self.shared.state.clone();
        let foot = vec![
            Button::new("pl-ok", "OK")
                .primary()
                .on_click(cx.listener(|d, _, _, cx| {
                    let draft = d.draft.clone();
                    d.shared.state.edit(cx, |s| {
                        s.format_chart(|f| f.progress = draft);
                        s.dialog = None;
                    });
                }))
                .into_any_element(),
            Button::new("pl-cancel", "Cancel")
                .on_click(cx.listener(|d, _, _, cx| d.shared.state.edit(cx, |s| s.dialog = None)))
                .into_any_element(),
        ];
        frame("Progress Lines", 520.0, &self.focus, body, foot, &state, cx)
    }
}

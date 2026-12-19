//! Two of Project's dialogs that the task table and chart need: Recurring
//! Task Information and Field Settings.
//!
//! Each is a view of its own, shown inside the shared dialog frame
//! (`dialogs::DialogHost`): the host draws the title bar and scrim and asks
//! `hosted` for the body. The host keeps one form per open dialog; these keep
//! theirs here, made when their `Dialog` opens and dropped when it closes, so
//! closing one and opening it again starts from the plan.

use std::cell::RefCell;

use aop_core::{
    Align, RecurrenceEnd, RecurrencePattern, WeekOfMonth,
};
use chrono::{Datelike, NaiveDate};
use gpui::{
    AnyElement, AnyView, App, ClickEvent, Context, Div, Entity, Focusable as _, FontWeight, KeyDownEvent,
    Subscription, Window, div, prelude::*, px,
};

use crate::controls::{Button, Checkbox, Choice, Select, TextInput, TextInputEvent};
use crate::state::{AppState, ColumnKey, Dialog, Edit, parse_date};
use crate::taskfields::ColumnExtra;
use crate::theme::{ActiveTheme, Colours, text};
use crate::workspace::Shared;

thread_local! {
    /// The view of whichever of these dialogs is open, and the dialog it was
    /// made for.
    static OPEN: RefCell<Option<(Dialog, AnyView)>> = const { RefCell::new(None) };
}

/// The title, width and body of one of these dialogs, for the host to frame.
pub fn hosted(dialog: &Dialog, shared: &Shared, window: &mut Window, cx: &mut App) -> (String, f32, AnyElement) {
    let held = OPEN.with(|open| {
        open.borrow().as_ref().filter(|(made_for, _)| made_for == dialog).map(|(_, view)| view.clone())
    });
    let view = held.unwrap_or_else(|| {
        let view: AnyView = match dialog {
            Dialog::FieldSettings(column) => {
                cx.new(|cx| FieldSettings::new(shared, *column, window, cx)).into()
            }
            _ => {
                let row = match dialog {
                    Dialog::RecurringTask(row) => *row,
                    _ => None,
                };
                cx.new(|cx| RecurringTask::new(shared, row, window, cx)).into()
            }
        };
        OPEN.with(|open| *open.borrow_mut() = Some((dialog.clone(), view.clone())));
        view
    });
    let (title, width) = match dialog {
        Dialog::FieldSettings(_) => ("Field Settings", 470.0),
        _ => ("Recurring Task Information", 560.0),
    };
    (title.to_string(), width, view.into_any_element())
}

/// Forget the open view once its dialog has gone, from the view itself.
fn forget_when_closed(made_for: Dialog, shared: &Shared, cx: &mut App) -> Subscription {
    cx.observe(&shared.state, move |state, cx| {
        if state.read(cx).dialog.as_ref() != Some(&made_for) {
            let dropped = OPEN.with(|open| {
                let mut open = open.borrow_mut();
                if open.as_ref().is_some_and(|(held, _)| *held == made_for) { open.take() } else { None }
            });
            // Let go of the view after this update rather than inside it.
            cx.defer(move |_| drop(dropped));
        }
    })
}

/// A text box that is part of one of these forms.
fn input(placeholder: &str, value: impl Into<String>, cx: &mut App) -> Entity<TextInput> {
    let value = value.into();
    let placeholder = placeholder.to_string();
    cx.new(|cx| {
        let mut input = TextInput::new(placeholder, cx);
        input.set_text(value, cx);
        input
    })
}

/// A label and its control on one line, the shape every dialog of the app uses.
fn row(label: &'static str, c: Colours) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .mb(px(10.0))
        .child(div().w(px(120.0)).flex_none().text_color(c.ink_soft).child(label))
}

fn section(label: &'static str, c: Colours) -> Div {
    div()
        .mt(px(6.0))
        .mb(px(8.0))
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c.ink)
        .child(label)
}

fn hint(value: impl Into<gpui::SharedString>, c: Colours) -> Div {
    div().mt(px(6.0)).text_size(px(11.0)).line_height(px(16.5)).text_color(c.ink_soft).child(value.into())
}

/// The buttons along the bottom, edge to edge as the host draws its own.
fn foot(buttons: Vec<AnyElement>, c: Colours) -> Div {
    div()
        .mt(px(16.0))
        .mx(px(-16.0))
        .mb(px(-16.0))
        .px(px(16.0))
        .py(px(10.0))
        .flex()
        .gap(px(8.0))
        .justify_end()
        .border_t_1()
        .border_color(c.line)
        .bg(c.surface_2)
        .children(buttons)
}

/// Enter answers OK and stops there, so the frame around the dialog does not
/// take it for a Cancel.
fn on_enter<T: 'static>(cx: &mut Context<T>, ok: fn(&mut T, &mut Context<T>)) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this, event: &KeyDownEvent, _, cx| {
        let keys = &event.keystroke;
        if keys.key == "enter" && !(keys.modifiers.control || keys.modifiers.alt || keys.modifiers.platform) {
            ok(this, cx);
            cx.stop_propagation();
        }
    })
}

/// Enter in any of the form's boxes is OK, and Escape is Cancel.
fn answer_boxes<T: 'static>(inputs: &[Entity<TextInput>], ok: fn(&mut T, &mut Context<T>), shared: &Shared, cx: &mut Context<T>) -> Vec<Subscription> {
    inputs
        .iter()
        .map(|input| {
            let state = shared.state.clone();
            cx.subscribe(input, move |this, _, event: &TextInputEvent, cx| match event {
                TextInputEvent::Submit => ok(this, cx),
                TextInputEvent::Cancel => state.edit(cx, |s| s.dialog = None),
                _ => {}
            })
        })
        .collect()
}

/// Put the keyboard in the first box once the frame has taken it.
fn focus_first(input: &Entity<TextInput>, window: &mut Window, cx: &mut App) {
    let handle = input.read(cx).focus_handle(cx);
    window.defer(cx, move |window, cx| window.focus(&handle, cx));
}

// ---------------------------------------------------------- recurring task

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Every {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
    "December",
];
const WEEKS: [(WeekOfMonth, &str); 5] = [
    (WeekOfMonth::First, "First"),
    (WeekOfMonth::Second, "Second"),
    (WeekOfMonth::Third, "Third"),
    (WeekOfMonth::Fourth, "Fourth"),
    (WeekOfMonth::Last, "Last"),
];

/// Recurring Task Information: what the series is called, how long each
/// occurrence lasts, how often it comes round and until when.
pub struct RecurringTask {
    shared: Shared,
    /// The series being redefined, or `None` for a new one.
    row: Option<usize>,
    name: Entity<TextInput>,
    duration: Entity<TextInput>,
    every_n: Entity<TextInput>,
    day: Entity<TextInput>,
    start: Entity<TextInput>,
    count: Entity<TextInput>,
    until: Entity<TextInput>,
    every: Every,
    workdays_only: bool,
    weekdays: u8,
    /// Monthly and yearly: "The second Tuesday" rather than "Day 12".
    by_weekday: bool,
    week: WeekOfMonth,
    weekday: u8,
    month: u8,
    by_count: bool,
    calendar: String,
    trouble: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl RecurringTask {
    fn new(shared: &Shared, row: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (name, minutes, recurrence, calendar, default_start, units) = {
            let s = shared.state.read(cx);
            let task = row.and_then(|row| s.project.tasks.get(row));
            let start = s
                .primary()
                .and_then(|row| s.project.tasks.get(row))
                .map_or(s.project.start_date.date(), |task| task.scheduled.start.date());
            (
                task.map(|t| t.name.clone()).unwrap_or_default(),
                task.and_then(|t| t.recurrence).map_or(aop_core::MINUTES_PER_DAY, |r| r.occurrence_duration_minutes),
                task.and_then(|t| t.recurrence),
                task.map(|t| t.calendar.clone()).unwrap_or_default(),
                start,
                s.project.duration_units(),
            )
        };
        let start = recurrence.map_or(default_start, |r| r.start);
        let mut form = Self {
            shared: shared.clone(),
            row,
            name: input("Name of the series", name, cx),
            duration: input("1d", aop_core::format_duration_with(minutes, false, units), cx),
            every_n: input("1", "1", cx),
            day: input("1", start.day().to_string(), cx),
            start: input("YYYY-MM-DD", start.format("%Y-%m-%d").to_string(), cx),
            count: input("10", "10", cx),
            until: input("YYYY-MM-DD", (start + chrono::Duration::days(91)).format("%Y-%m-%d").to_string(), cx),
            every: Every::Weekly,
            workdays_only: false,
            weekdays: 1 << start.weekday().num_days_from_monday(),
            by_weekday: false,
            week: WeekOfMonth::First,
            weekday: start.weekday().num_days_from_monday() as u8,
            month: start.month() as u8,
            by_count: true,
            calendar,
            trouble: None,
            _subscriptions: Vec::new(),
        };
        if let Some(recurrence) = recurrence {
            form.read_back(recurrence, cx);
        }
        let boxes = [
            form.name.clone(),
            form.duration.clone(),
            form.every_n.clone(),
            form.day.clone(),
            form.start.clone(),
            form.count.clone(),
            form.until.clone(),
        ];
        let mut subscriptions = answer_boxes(&boxes, Self::ok, shared, cx);
        subscriptions.push(forget_when_closed(Dialog::RecurringTask(row), shared, cx));
        form._subscriptions = subscriptions;
        focus_first(&form.name, window, cx);
        form
    }

    /// Fill the form from a series being redefined.
    fn read_back(&mut self, recurrence: aop_core::Recurrence, cx: &mut Context<Self>) {
        let set = |input: &Entity<TextInput>, value: String, cx: &mut Context<Self>| {
            input.update(cx, |input, cx| input.set_text(value, cx));
        };
        let every_n = match recurrence.pattern {
            RecurrencePattern::Daily { every, working_days_only } => {
                self.every = Every::Daily;
                self.workdays_only = working_days_only;
                every
            }
            RecurrencePattern::Weekly { every, weekdays } => {
                self.every = Every::Weekly;
                self.weekdays = weekdays;
                every
            }
            RecurrencePattern::MonthlyOnDay { every, day } => {
                self.every = Every::Monthly;
                set(&self.day, day.to_string(), cx);
                every
            }
            RecurrencePattern::MonthlyOnWeekday { every, week, weekday } => {
                self.every = Every::Monthly;
                (self.by_weekday, self.week, self.weekday) = (true, week, weekday);
                every
            }
            RecurrencePattern::YearlyOnDate { month, day } => {
                self.every = Every::Yearly;
                self.month = month;
                set(&self.day, day.to_string(), cx);
                1
            }
            RecurrencePattern::YearlyOnWeekday { month, week, weekday } => {
                self.every = Every::Yearly;
                (self.by_weekday, self.week, self.weekday, self.month) = (true, week, weekday, month);
                1
            }
        };
        set(&self.every_n, every_n.to_string(), cx);
        match recurrence.end {
            RecurrenceEnd::After(count) => {
                self.by_count = true;
                set(&self.count, count.to_string(), cx);
            }
            RecurrenceEnd::Until(date) => {
                self.by_count = false;
                set(&self.until, date.format("%Y-%m-%d").to_string(), cx);
            }
        }
    }

    /// The series the form describes, or what is wrong with it.
    fn recurrence(&self, cx: &App) -> Result<(String, aop_core::Recurrence), String> {
        let text = |input: &Entity<TextInput>| input.read(cx).text().trim().to_string();
        let name = text(&self.name);
        if name.is_empty() {
            return Err("Give the series a name".into());
        }
        let (minutes, _) = aop_core::parse_duration_with(&text(&self.duration), self.shared.state.read(cx).project.options.duration_entry_unit, self.shared.state.read(cx).project.duration_units())
            .filter(|(minutes, _)| *minutes > 0)
            .ok_or("Duration is how long each occurrence lasts, such as 1h or 2d")?;
        let every = text(&self.every_n).parse::<u16>().ok().filter(|n| (1..=999).contains(n)).ok_or("Every is a whole number from 1")?;
        let day = || text(&self.day).parse::<u8>().ok().filter(|d| (1..=31).contains(d)).ok_or("Day is from 1 to 31");
        let pattern = match (self.every, self.by_weekday) {
            (Every::Daily, _) => RecurrencePattern::Daily { every, working_days_only: self.workdays_only },
            (Every::Weekly, _) => {
                if self.weekdays == 0 {
                    return Err("Pick at least one day of the week".into());
                }
                RecurrencePattern::Weekly { every, weekdays: self.weekdays }
            }
            (Every::Monthly, false) => RecurrencePattern::MonthlyOnDay { every, day: day()? },
            (Every::Monthly, true) => RecurrencePattern::MonthlyOnWeekday { every, week: self.week, weekday: self.weekday },
            (Every::Yearly, false) => RecurrencePattern::YearlyOnDate { month: self.month, day: day()? },
            (Every::Yearly, true) => {
                RecurrencePattern::YearlyOnWeekday { month: self.month, week: self.week, weekday: self.weekday }
            }
        };
        let start = parse_date(&text(&self.start)).ok_or("Start is a date, such as 2026-03-02")?.date();
        let end = if self.by_count {
            let count = text(&self.count)
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=aop_core::recurrence::MAX_OCCURRENCES as u32).contains(n))
                .ok_or("End after is from 1 to 999 occurrences")?;
            RecurrenceEnd::After(count)
        } else {
            let until: NaiveDate = parse_date(&text(&self.until)).ok_or("End by is a date, such as 2026-06-30")?.date();
            if until < start {
                return Err("The range ends before it starts".into());
            }
            RecurrenceEnd::Until(until)
        };
        Ok((name, aop_core::Recurrence { pattern, start, end, occurrence_duration_minutes: minutes }))
    }

    fn ok(&mut self, cx: &mut Context<Self>) {
        let made_for = Dialog::RecurringTask(self.row);
        if self.shared.state.read(cx).dialog.as_ref() != Some(&made_for) {
            return;
        }
        match self.recurrence(cx) {
            Ok((name, recurrence)) => {
                let (row, calendar) = (self.row, self.calendar.clone());
                self.shared.state.edit(cx, |s| {
                    s.apply_recurrence(row, &name, recurrence, &calendar);
                });
            }
            Err(trouble) => {
                self.trouble = Some(trouble);
                cx.notify();
            }
        }
    }

    /// A choice drawn as a button that stays pressed, Project's radio button.
    fn option(&self, id: &'static str, label: &'static str, on: bool, pick: fn(&mut Self), cx: &mut Context<Self>) -> Button {
        Button::new(id, label).selected(on).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            pick(this);
            this.trouble = None;
            cx.notify();
        }))
    }

    /// A dropdown whose pick is written into the form.
    fn pick(
        &self,
        id: &'static str,
        value: String,
        choices: Vec<Choice>,
        width: f32,
        write: fn(&mut Self, &str),
        cx: &mut Context<Self>,
    ) -> Select {
        let form = cx.entity().downgrade();
        Select::new(id, value, choices).width(width).on_change(move |picked, _, cx| {
            let _ = form.update(cx, |this, cx| {
                write(this, picked);
                cx.notify();
            });
        })
    }

    fn week_and_day(&self, cx: &mut Context<Self>) -> Div {
        let weeks = WEEKS.iter().map(|(week, label)| Choice::new(format!("{week:?}"), *label)).collect();
        let days = WEEKDAYS.iter().enumerate().map(|(n, label)| Choice::new(n.to_string(), *label)).collect();
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(self.pick("rt-week", format!("{:?}", self.week), weeks, 90.0, |this, picked| {
                if let Some((week, _)) = WEEKS.iter().find(|(week, _)| format!("{week:?}") == picked) {
                    this.week = *week;
                }
            }, cx))
            .child(self.pick("rt-weekday", self.weekday.to_string(), days, 110.0, |this, picked| {
                this.weekday = picked.parse().unwrap_or(0);
            }, cx))
    }

    fn month_pick(&self, cx: &mut Context<Self>) -> Select {
        let months = MONTHS.iter().enumerate().map(|(n, label)| Choice::new((n + 1).to_string(), *label)).collect();
        self.pick("rt-month", self.month.to_string(), months, 120.0, |this, picked| {
            this.month = picked.parse().unwrap_or(1);
        }, cx)
    }

    fn small(input: &Entity<TextInput>, width: f32) -> Div {
        div().w(px(width)).flex_none().child(input.clone())
    }

    fn pattern(&self, c: Colours, cx: &mut Context<Self>) -> Div {
        let every = self.every;
        let kinds = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w(px(96.0))
            .flex_none()
            .child(self.option("rt-daily", "Daily", every == Every::Daily, |f| f.every = Every::Daily, cx))
            .child(self.option("rt-weekly", "Weekly", every == Every::Weekly, |f| f.every = Every::Weekly, cx))
            .child(self.option("rt-monthly", "Monthly", every == Every::Monthly, |f| f.every = Every::Monthly, cx))
            .child(self.option("rt-yearly", "Yearly", every == Every::Yearly, |f| f.every = Every::Yearly, cx));
        let unit = |label: &'static str| div().flex_none().text_color(c.ink_soft).child(label);
        let detail = match every {
            Every::Daily => div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(unit("Every"))
                .child(Self::small(&self.every_n, 48.0))
                .child(self.pick(
                    "rt-day-kind",
                    if self.workdays_only { "workdays" } else { "days" }.to_string(),
                    vec![Choice::new("days", "days"), Choice::new("workdays", "workdays")],
                    100.0,
                    |this, picked| this.workdays_only = picked == "workdays",
                    cx,
                )),
            Every::Weekly => {
                let boxes = WEEKDAYS.iter().enumerate().map(|(n, label)| {
                    let bit = 1u8 << n;
                    let form = cx.entity().downgrade();
                    Checkbox::new(("rt-weekday-box", n), self.weekdays & bit != 0)
                        .label(label[..3].to_string())
                        .on_toggle(move |on, _, cx| {
                            let _ = form.update(cx, |this, cx| {
                                this.weekdays = if on { this.weekdays | bit } else { this.weekdays & !bit };
                                cx.notify();
                            });
                        })
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(unit("Recur every"))
                            .child(Self::small(&self.every_n, 48.0))
                            .child(unit("week(s) on:")),
                    )
                    .child(div().flex().flex_wrap().gap(px(12.0)).children(boxes))
            }
            Every::Monthly => div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(unit("Every"))
                        .child(Self::small(&self.every_n, 44.0))
                        .child(unit("month(s), on")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(self.option("rt-m-day", "Day", !self.by_weekday, |f| f.by_weekday = false, cx))
                        .child(Self::small(&self.day, 44.0)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(self.option("rt-m-the", "The", self.by_weekday, |f| f.by_weekday = true, cx))
                        .child(self.week_and_day(cx)),
                ),
            Every::Yearly => div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(self.option("rt-y-on", "On", !self.by_weekday, |f| f.by_weekday = false, cx))
                        .child(Self::small(&self.day, 44.0))
                        .child(self.month_pick(cx)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(self.option("rt-y-the", "The", self.by_weekday, |f| f.by_weekday = true, cx))
                        .child(self.week_and_day(cx))
                        .child(unit("of"))
                        .child(self.month_pick(cx)),
                ),
        };
        div()
            .flex()
            .gap(px(14.0))
            .child(kinds)
            .child(div().flex_1().min_w_0().pl(px(14.0)).border_l_1().border_color(c.line).child(detail))
    }
}

impl Render for RecurringTask {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let (calendars, summary) = {
            let s = self.shared.state.read(cx);
            let mut calendars = vec![Choice::new("", "None (the task's own)")];
            calendars.extend(s.project.calendars.iter().map(|cal| Choice::new(cal.name.clone(), cal.name.clone())));
            let summary = match self.recurrence(cx) {
                Ok((_, recurrence)) => crate::taskfields::occurrence_summary(&s.project, &recurrence, &self.calendar),
                Err(_) => String::new(),
            };
            (calendars, summary)
        };
        let calendar = self.pick("rt-calendar", self.calendar.clone(), calendars, 220.0, |this, picked| {
            this.calendar = picked.to_string();
        }, cx);
        let range = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(50.0)).flex_none().text_color(c.ink_soft).child("Start"))
                    .child(Self::small(&self.start, 130.0)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(self.option("rt-after", "End after", self.by_count, |f| f.by_count = true, cx))
                    .child(Self::small(&self.count, 60.0))
                    .child(div().text_color(c.ink_soft).child("occurrences")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(self.option("rt-by", "End by", !self.by_count, |f| f.by_count = false, cx))
                    .child(Self::small(&self.until, 130.0)),
            );
        let ok = cx.listener(|this, _: &ClickEvent, _, cx| this.ok(cx));
        let state = self.shared.state.clone();
        div()
            .id("recurring-task")
            .on_key_down(on_enter(cx, Self::ok))
            .text_size(px(text::BODY))
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(div().flex_1().min_w_0().child(row("Task Name", c).child(div().flex_1().min_w_0().child(self.name.clone()))))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .mb(px(10.0))
                            .child(div().text_color(c.ink_soft).child("Duration"))
                            .child(Self::small(&self.duration, 80.0)),
                    ),
            )
            .child(section("Recurrence pattern", c))
            .child(self.pattern(c, cx))
            .child(section("Range of recurrence", c).mt(px(16.0)))
            .child(range)
            .child(section("Calendar for scheduling this task", c).mt(px(16.0)))
            .child(row("Calendar", c).child(calendar))
            .when(!summary.is_empty(), |d| d.child(hint(summary, c)))
            .when_some(self.trouble.clone(), |d, trouble| d.child(hint(trouble, c).text_color(c.danger)))
            .child(foot(
                vec![
                    Button::new("rt-cancel", "Cancel")
                        .on_click(move |_, _, cx| state.edit(cx, |s| s.dialog = None))
                        .into_any_element(),
                    Button::new("rt-ok", "OK").primary().on_click(ok).into_any_element(),
                ],
                c,
            ))
    }
}

// ---------------------------------------------------------- field settings

/// Field Settings: what a column is titled, how its title and data sit, how
/// wide it is, and whether its title wraps.
pub struct FieldSettings {
    shared: Shared,
    column: usize,
    title: Entity<TextInput>,
    width: Entity<TextInput>,
    title_align: Align,
    data_align: Align,
    header_wrap: bool,
    _subscriptions: Vec<Subscription>,
}

const ALIGNS: [(Align, &str); 3] = [(Align::Left, "Left"), (Align::Centre, "Center"), (Align::Right, "Right")];

fn align_value(align: Align) -> String {
    format!("{align:?}")
}

fn align_from(value: &str) -> Align {
    ALIGNS.iter().find(|(align, _)| align_value(*align) == value).map_or(Align::Left, |(align, _)| *align)
}

impl FieldSettings {
    fn new(shared: &Shared, column: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (title, width, look) = {
            let s = shared.state.read(cx);
            match s.columns.get(column) {
                Some(spec) => (spec.extra.title.clone().unwrap_or_default(), spec.width, Some(spec.look(&s.project))),
                None => (String::new(), 92.0, None),
            }
        };
        let title = input("The field's own name", title, cx);
        let width = input("92", format!("{width:.0}"), cx);
        let mut subscriptions = answer_boxes(&[title.clone(), width.clone()], Self::ok, shared, cx);
        subscriptions.push(forget_when_closed(Dialog::FieldSettings(column), shared, cx));
        focus_first(&title, window, cx);
        Self {
            shared: shared.clone(),
            column,
            title,
            width,
            title_align: look.as_ref().map_or(Align::Left, |l| l.title_align),
            data_align: look.as_ref().map_or(Align::Left, |l| l.data_align),
            header_wrap: look.is_some_and(|l| l.wrap),
            _subscriptions: subscriptions,
        }
    }

    fn ok(&mut self, cx: &mut Context<Self>) {
        let column = self.column;
        if self.shared.state.read(cx).dialog != Some(Dialog::FieldSettings(column)) {
            return;
        }
        let title = self.title.read(cx).text().trim().to_string();
        let width = self.width.read(cx).text().trim().parse::<f64>().ok();
        let settings = ColumnExtra {
            title: (!title.is_empty()).then_some(title),
            title_align: Some(self.title_align),
            data_align: Some(self.data_align),
            header_wrap: self.header_wrap,
        };
        self.shared.state.edit(cx, |s| {
            let width = width.or_else(|| s.columns.get(column).map(|c| c.width)).unwrap_or(92.0);
            s.apply_field_settings(column, settings, width);
        });
    }

    /// Best Fit: as wide as the widest title or value, as Project measures it.
    fn best_fit(&mut self, cx: &mut Context<Self>) {
        let width = {
            let s = self.shared.state.read(cx);
            let Some(spec) = s.columns.get(self.column) else {
                return;
            };
            let title = self.title.read(cx).text().trim().to_string();
            let title = if title.is_empty() { spec.look(&s.project).title } else { title };
            let pattern = s.date_pattern();
            let widest = (0..s.project.tasks.len().min(2000))
                .map(|row| match spec.key {
                    ColumnKey::Task(field) => field.value(&s.project, row, pattern).chars().count(),
                    ColumnKey::Core(field) => field.value(&s.project, row, pattern).chars().count(),
                })
                .max()
                .unwrap_or(0)
                .max(title.chars().count());
            (widest as f64 * 7.0 + 18.0).clamp(24.0, 640.0)
        };
        self.width.update(cx, |input, cx| input.set_text(format!("{width:.0}"), cx));
    }

    fn align_pick(&self, id: &'static str, value: Align, write: fn(&mut Self, Align), cx: &mut Context<Self>) -> Select {
        let form = cx.entity().downgrade();
        let choices = ALIGNS.iter().map(|(align, label)| Choice::new(align_value(*align), *label)).collect();
        Select::new(id, align_value(value), choices).width(140.0).on_change(move |picked, _, cx| {
            let _ = form.update(cx, |this, cx| {
                write(this, align_from(picked));
                cx.notify();
            });
        })
    }
}

impl Render for FieldSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let field_name = {
            let s = self.shared.state.read(cx);
            s.columns.get(self.column).map(|spec| spec.field_name(&s.project)).unwrap_or_default()
        };
        let form = cx.entity().downgrade();
        let ok = cx.listener(|this, _: &ClickEvent, _, cx| this.ok(cx));
        let fit = cx.listener(|this, _: &ClickEvent, _, cx| this.best_fit(cx));
        let state = self.shared.state.clone();
        div()
            .id("field-settings")
            .on_key_down(on_enter(cx, Self::ok))
            .text_size(px(text::BODY))
            .child(row("Field name", c).child(div().flex_1().text_color(c.ink).child(field_name)))
            .child(row("Title", c).child(div().flex_1().child(self.title.clone())))
            .child(row("Align title", c).child(self.align_pick("fs-title-align", self.title_align, |f, a| f.title_align = a, cx)))
            .child(row("Align data", c).child(self.align_pick("fs-data-align", self.data_align, |f, a| f.data_align = a, cx)))
            .child(row("Width", c).child(div().w(px(80.0)).child(self.width.clone())))
            .child(
                Checkbox::new("fs-header-wrap", self.header_wrap)
                    .label("Header Text Wrapping")
                    .on_toggle(move |on, _, cx| {
                        let _ = form.update(cx, |this, cx| {
                            this.header_wrap = on;
                            cx.notify();
                        });
                    }),
            )
            .child(hint(
                "Leave the title empty to show the field's own name. Rows keep one height, so long values are cut \
                 short rather than wrapped.",
                c,
            ))
            .child(foot(
                vec![
                    Button::new("fs-fit", "Best Fit").on_click(fit).into_any_element(),
                    div().flex_1().into_any_element(),
                    Button::new("fs-cancel", "Cancel")
                        .on_click(move |_, _, cx| state.edit(cx, |s| s.dialog = None))
                        .into_any_element(),
                    Button::new("fs-ok", "OK").primary().on_click(ok).into_any_element(),
                ],
                c,
            ))
    }
}

// ---------------------------------------------------------- insert column

/// The fields `Field` does not list, added to Insert Column's list under
/// their own headings, in the same shape as the rows above them.
pub fn insert_column_rows(
    mut list: gpui::Stateful<Div>,
    at: usize,
    needle: &str,
    state: &Entity<AppState>,
    cx: &App,
) -> gpui::Stateful<Div> {
    let c = *cx.colours();
    let s = state.read(cx);
    let mut heading = "";
    for field in crate::taskfields::TaskField::every() {
        let label = field.label(&s.project);
        if !needle.is_empty()
            && !label.to_lowercase().contains(needle)
            && !field.description().to_lowercase().contains(needle)
        {
            continue;
        }
        if field.group() != heading {
            heading = field.group();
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
                    .child(heading.to_uppercase()),
            );
        }
        let already = s.columns.iter().any(|column| column.key == ColumnKey::Task(field));
        let state = state.clone();
        list = list.child(
            div()
                .id(gpui::SharedString::from(format!("task-field-{field:?}")))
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
                            s.insert_column(at, ColumnKey::Task(field));
                            s.dialog = None;
                        })
                    })
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(12.5)).child(label))
                        .child(div().text_size(px(11.0)).text_color(c.ink_faint).mt(px(2.0)).child(field.description())),
                ),
        );
    }
    list
}

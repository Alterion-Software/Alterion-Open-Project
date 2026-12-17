//! Change Working Time: the project calendar, the base calendars in the
//! library and each person's own time off, and importing a holiday file.
//!
//! Kept apart from the rest of the dialogs so the calendar work (recurring
//! exceptions, dated work weeks, a person's own working week) can grow here
//! without touching the host every other dialog shares.

use super::*;
use aop_core::parity::ExceptionRecurrence;
use aop_core::{RecurrenceEnd, RecurrencePattern, WeekOfMonth};
use chrono::NaiveDate;

/// What Change Working Time keeps while it is open.
pub(super) struct CalendarForm {
    /// Which calendar the dialog is editing, in the encoding
    /// `calendar_target_of` reads.
    pub(super) target: String,
    pub(super) holiday_name: Entity<TextInput>,
    pub(super) holiday_from: Entity<TextInput>,
    pub(super) holiday_to: Entity<TextInput>,
    /// How the exception being added comes round again, as `RECURRENCES`
    /// names it, and its "every" and "ends" boxes.
    pub(super) repeat: String,
    pub(super) repeat_every: Entity<TextInput>,
    pub(super) repeat_end: Entity<TextInput>,
    /// Which working week the day rows edit: "default", or "work:N" for the
    /// Nth dated work week of the calendar.
    pub(super) week_slot: String,
    pub(super) week_name: Entity<TextInput>,
    pub(super) week_from: Entity<TextInput>,
    pub(super) week_to: Entity<TextInput>,
    // ---- the import step ----
    //
    // Its destination is its own rather than a read of the picker above. It
    // starts on whatever calendar is being edited, which is nearly always the
    // one meant, but dropping a national holiday file onto one person is a
    // real mistake to make and a silent one afterwards: the plan simply
    // schedules everybody else through Christmas. So the destination is named
    // and changeable at the moment of import, and the confirm step says where
    // the days are going before anything is added.
    pub(super) importing: bool,
    pub(super) import_into: String,
    pub(super) source: Option<PathBuf>,
    pub(super) found: Option<holidays::Found>,
    pub(super) trouble: Option<String>,
    pub(super) first_year: i32,
    pub(super) last_year: i32,
    pub(super) first_input: Entity<TextInput>,
    pub(super) last_input: Entity<TextInput>,
    pub(super) browser: Entity<FileBrowser>,
}

impl DialogHost {
    /// Build the form when the dialog opens.
    pub(super) fn calendar_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Form {
        let shared = self.shared.clone();
        // A plan spans a year or two and a downloaded calendar spans
        // ten, so the range starts on the plan rather than on the file.
        let (first, last) = {
            let s = shared.state.read(cx);
            let start = s.project.start_date.year();
            let finish = s.report.as_ref().map(|report| report.finish.year()).unwrap_or(start);
            (start, finish.max(start))
        };
        let browser = cx.new(|cx| FileBrowser::new(&shared, Browse::Pick, None, window, cx));
        browser.update(cx, |browser, cx| browser.accept(Some(vec!["ics".to_string()]), cx));
        let picked = cx.subscribe(&browser, |this, _, event: &BrowserEvent, cx| {
            let BrowserEvent::Picked(path) = event;
            this.choose_holidays(path.clone(), cx);
        });
        self.subscriptions.push(picked);
        Form::Calendar(Box::new(CalendarForm {
            target: "project".to_string(),
            holiday_name: self.input("Name", "Holiday", cx),
            holiday_from: self.input("From YYYY-MM-DD", "", cx),
            holiday_to: self.input("To (optional)", "", cx),
            repeat: "once".to_string(),
            repeat_every: self.input("Every", "1", cx),
            repeat_end: self.input("Times, or end date", "", cx),
            week_slot: "default".to_string(),
            week_name: self.input("Name", "Work week", cx),
            week_from: self.input("From YYYY-MM-DD", "", cx),
            week_to: self.input("To YYYY-MM-DD", "", cx),
            importing: false,
            import_into: "project".to_string(),
            source: None,
            found: None,
            trouble: None,
            first_year: first,
            last_year: last,
            first_input: self.input("", first.to_string(), cx),
            last_input: self.input("", last.to_string(), cx),
            browser,
        }))
    }

    pub(super) fn add_exception(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::Calendar(f))) = &self.open else { return };
        let Some(from) = parse_date(f.holiday_from.read(cx).text()) else { return };
        // A single day is the common case, so an empty "to" means the same
        // day rather than an error.
        let to = parse_date(f.holiday_to.read(cx).text()).unwrap_or(from);
        let name = f.holiday_name.read(cx).text().to_string();
        let every = f.repeat_every.read(cx).text().trim().parse::<u16>().unwrap_or(1).max(1);
        let end = recurrence_end(f.repeat_end.read(cx).text());
        let entry = aop_core::CalendarException {
            name: if name.trim().is_empty() { "Holiday".into() } else { name },
            from: from.date(),
            to: to.date().max(from.date()),
            shifts: DayShifts::nonworking(),
            recurrence: recurrence_for(&f.repeat, from.date(), every, end),
        };
        let target = calendar_target_of(&f.target);
        let (from_input, to_input) = (f.holiday_from.clone(), f.holiday_to.clone());
        self.shared.state.edit(cx, |writer| {
            writer.checkpoint_unscripted();
            if let Some(list) = writer.project.exceptions_for_mut(&target) {
                list.push(entry);
            }
            writer.reschedule();
        });
        from_input.update(cx, |input, cx| input.set_text("", cx));
        to_input.update(cx, |input, cx| input.set_text("", cx));
    }

    /// Give the calendar being edited a dated work week, starting as a copy
    /// of its default week, and point the day rows at it so it can be shaped
    /// straight away. Project refuses work weeks that overlap, and so does
    /// this.
    pub(super) fn add_work_week(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::Calendar(f))) = &self.open else { return };
        let (Some(from), Some(to)) = (parse_date(f.week_from.read(cx).text()), parse_date(f.week_to.read(cx).text()))
        else {
            return;
        };
        let (from, to) = (from.date(), to.date().max(from.date()));
        let name = f.week_name.read(cx).text().trim().to_string();
        let name = if name.is_empty() { "Work week".to_string() } else { name };
        let target = calendar_target_of(&f.target);
        let inputs = [f.week_from.clone(), f.week_to.clone()];
        let added = self.shared.state.edit(cx, |writer| {
            let overlaps = calendar_of(&writer.project, &target)?
                .work_weeks
                .iter()
                .any(|week| week.from <= to && from <= week.to);
            if overlaps {
                writer.status = "Work weeks cannot overlap: change the dates of the one already there instead".into();
                return None;
            }
            writer.checkpoint_unscripted();
            let calendar = calendar_of_mut(&mut writer.project, &target)?;
            let week = calendar.week.clone();
            calendar.work_weeks.push(aop_core::WorkWeek { name, from, to, week });
            let index = calendar.work_weeks.len() - 1;
            writer.reschedule();
            Some(index)
        });
        let Some(index) = added else {
            cx.notify();
            return;
        };
        if let Some((_, Form::Calendar(f))) = &mut self.open {
            f.week_slot = format!("work:{index}");
        }
        for input in inputs {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        cx.notify();
    }

    pub(super) fn remove_work_week(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((_, Form::Calendar(f))) = &mut self.open else { return };
        let target = calendar_target_of(&f.target);
        // The day rows go back to the default week rather than sliding onto
        // whichever work week takes the removed one's place.
        f.week_slot = "default".to_string();
        self.shared.state.edit(cx, |writer| {
            writer.checkpoint_unscripted();
            if let Some(calendar) = calendar_of_mut(&mut writer.project, &target)
                && index < calendar.work_weeks.len()
            {
                calendar.work_weeks.remove(index);
            }
            writer.reschedule();
        });
        cx.notify();
    }

    /// Read a holiday calendar the browser handed over.
    pub(super) fn choose_holidays(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some((_, Form::Calendar(f))) = &mut self.open else { return };
        f.trouble = None;
        match holidays::read(&path) {
            Ok(read) => {
                f.found = Some(read);
                f.source = Some(path);
            }
            Err(error) => {
                f.found = None;
                f.source = None;
                f.trouble = Some(error.to_string());
            }
        }
        cx.notify();
    }

    // ---------------------------------------------- change working time

    pub(super) fn change_working_time(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Calendar(f) = form else { return self.message_box("Change Working Time", "", cx) };
        let c = *cx.colours();
        let target = calendar_target_of(&f.target);
        let into = calendar_target_of(&f.import_into);

        let (view, targets, bases, into_name, into_base) = {
            let s = self.shared.state.read(cx);
            let view = read_calendar(s, &target);
            let targets = calendar_targets(&s.project);
            let bases: Vec<Choice> =
                s.project.calendar_library().map(|calendar| Choice::plain(calendar.name.clone())).collect();
            let into_name = s.project.calendar_target_name(&into);
            // Only wanted for a person, to say plainly that their shared week
            // is not what an import touches.
            let into_base = match &into {
                CalendarTarget::Resource(id) => s
                    .project
                    .resource(*id)
                    .map(|r| s.project.calendar_or_project(&r.base_calendar).name.clone()),
                _ => None,
            };
            (view, targets, bases, into_name, into_base)
        };
        let state = self.state();

        let mut body = div().child(
            form_row("For calendar", c)
                .child(div().flex_1().child(Select::new("cal-target", f.target.clone(), targets.clone()).on_change(
                    Self::on_pick(cx, |form, picked, _| {
                        if let Form::Calendar(f) = form {
                            f.target = picked.to_string();
                        }
                    }),
                )))
                .child(Button::new("cal-new", "New calendar").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    let name = this.shared.state.edit(cx, |writer| {
                        writer.checkpoint_unscripted();
                        writer.project.add_base_calendar(aop_core::WorkCalendar::standard())
                    });
                    if let Some((_, Form::Calendar(f))) = &mut this.open {
                        f.target = format!("base:{name}");
                    }
                    cx.notify();
                }))),
        );

        if let Some(base) = view.base_of_resource.clone() {
            let for_base = f.target.clone();
            let base_state = state.clone();
            body = body
                .child(form_row("Follows", c).child(Select::new("cal-base", base, bases).on_change(
                    move |picked, _, cx| {
                        let CalendarTarget::Resource(id) = calendar_target_of(&for_base) else { return };
                        let picked = picked.to_string();
                        base_state.edit(cx, |writer| {
                            writer.checkpoint_unscripted();
                            if let Some(resource) = writer.project.resources.iter_mut().find(|r| r.id == id) {
                                resource.base_calendar = picked;
                            }
                            writer.reschedule();
                        });
                    },
                )))
                .child(hint(
                    "The working week below is this calendar's and is shared. Time off for this person alone goes \
                     in Exceptions.",
                    c,
                ));
        }

        // ---- the working week, and the dated work weeks beside it ----
        let slot = work_week_slot(&f.week_slot).filter(|&index| index < view.work_weeks.len());
        body = body.child(heading("Working week", c).mt(px(14.0)));
        if !target.is_person() && !view.work_weeks.is_empty() {
            let mut weeks = vec![Choice::new("default", "Default week")];
            weeks.extend(
                view.work_weeks
                    .iter()
                    .enumerate()
                    .map(|(index, week)| Choice::new(format!("work:{index}"), format!("{} ({} to {})", week.name, week.from, week.to))),
            );
            let picked = slot.map_or_else(|| "default".to_string(), |index| format!("work:{index}"));
            body = body.child(form_row("Editing", c).child(div().flex_1().child(
                Select::new("cal-week-slot", picked, weeks).on_change(Self::on_pick(cx, |form, picked, _| {
                    if let Form::Calendar(f) = form {
                        f.week_slot = picked.to_string();
                    }
                })),
            )));
        }
        if view.own_week {
            let for_reset = f.target.clone();
            let reset_state = state.clone();
            body = body.child(
                form_row("", c).child(hint("This person works a week of their own.", c)).child(
                    Button::new("cal-own-week-reset", "Use the base calendar's week").on_click(move |_, _, cx| {
                        let CalendarTarget::Resource(id) = calendar_target_of(&for_reset) else { return };
                        reset_state.edit(cx, |writer| {
                            writer.checkpoint_unscripted();
                            if let Some(resource) = writer.project.resources.iter_mut().find(|r| r.id == id) {
                                resource.week = None;
                            }
                            writer.reschedule();
                        });
                    }),
                ),
            );
        }
        let week = slot.map_or(&view.week, |index| &view.work_weeks[index].days);
        for (index, day) in WEEKDAYS.iter().enumerate() {
            let (working, hours) = week.get(index).cloned().unwrap_or((false, "Nonworking".to_string()));
            let for_day = f.target.clone();
            let day_state = state.clone();
            body = body.child(
                div()
                    .id(("cal-day", index))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .h(px(24.0))
                    .px(px(5.0))
                    .rounded(px(3.0))
                    .text_size(px(11.0))
                    .hover(move |s| s.bg(c.hover))
                    .on_click(move |_, _, cx| {
                        let target = calendar_target_of(&for_day);
                        day_state.edit(cx, |writer| {
                            writer.checkpoint_unscripted();
                            toggle_day(&mut writer.project, &target, slot, index, working);
                            writer.reschedule();
                        });
                    })
                    .child(tick(working, c, cx))
                    .child(div().w(px(100.0)).child(*day))
                    .child(div().text_color(c.ink_soft).child(hours)),
            );
        }
        if target.is_person() {
            body = body.child(hint(
                "Clicking a day gives this person a working week of their own. Holidays on the calendar they \
                 follow still apply to them.",
                c,
            ));
        }

        body = body.child(heading("Exceptions", c));
        if view.exceptions.is_empty() {
            body = body.child(hint(
                if view.base_of_resource.is_some() {
                    "No leave or other time off has been recorded for this person."
                } else {
                    "No holidays or shutdowns have been added."
                },
                c,
            ));
        } else {
            let columns: [(&str, Option<f32>); 5] =
                [("Name", None), ("From", Some(90.0)), ("To", Some(90.0)), ("Repeats", None), ("", Some(80.0))];
            let rows = view
                .exceptions
                .iter()
                .enumerate()
                .map(|(index, (name, from, to, repeats))| {
                    let for_row = f.target.clone();
                    let row_state = state.clone();
                    div()
                        .flex()
                        .child(cell(columns[0].1, c).child(name.clone()))
                        .child(cell(columns[1].1, c).child(from.to_string()))
                        .child(cell(columns[2].1, c).child(to.to_string()))
                        .child(cell(columns[3].1, c).child(repeats.clone()))
                        .child(cell(columns[4].1, c).child(Button::new(("cal-remove", index), "Remove").on_click(
                            move |_, _, cx| {
                                let target = calendar_target_of(&for_row);
                                row_state.edit(cx, |writer| {
                                    writer.checkpoint_unscripted();
                                    if let Some(list) = writer.project.exceptions_for_mut(&target)
                                        && index < list.len()
                                    {
                                        list.remove(index);
                                    }
                                    writer.reschedule();
                                });
                            },
                        )))
                        .into_any_element()
                })
                .collect();
            body = body.child(table(&columns, rows, c));
        }

        body = body.child(
            form_row("Add exception", c)
                .mt(px(12.0))
                .child(grow(f.holiday_name.clone()))
                .child(div().w(px(120.0)).child(f.holiday_from.clone()))
                .child(div().w(px(120.0)).child(f.holiday_to.clone()))
                .child(
                    Button::new("cal-add", "Add")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_exception(cx))),
                ),
        );
        let repeating = f.repeat != "once";
        body = body.child(
            form_row("Repeats", c)
                .child(div().flex_1().child(
                    Select::new(
                        "cal-repeat",
                        f.repeat.clone(),
                        RECURRENCES.iter().map(|(value, label)| Choice::new(*value, *label)).collect(),
                    )
                    .on_change(Self::on_pick(cx, |form, picked, _| {
                        if let Form::Calendar(f) = form {
                            f.repeat = picked.to_string();
                        }
                    })),
                ))
                .when(repeating, |row| {
                    row.child(div().w(px(60.0)).child(f.repeat_every.clone()))
                        .child(div().w(px(150.0)).child(f.repeat_end.clone()))
                }),
        );
        if repeating {
            body = body.child(hint(
                "Counted from the From date, which is the first occurrence. Every says how many days, weeks, \
                 months or years apart; Ends takes a number of occurrences or the date the series ends by.",
                c,
            ));
        }

        if !target.is_person() {
            body = body.child(heading("Work weeks", c));
            if view.work_weeks.is_empty() {
                body = body.child(hint(
                    "A work week gives a stretch of dates a working week of its own, for summer hours or a \
                     four day week, without touching the default week.",
                    c,
                ));
            } else {
                let columns: [(&str, Option<f32>); 5] =
                    [("Name", None), ("From", Some(90.0)), ("To", Some(90.0)), ("Days", None), ("", Some(80.0))];
                let rows = view
                    .work_weeks
                    .iter()
                    .enumerate()
                    .map(|(index, week)| {
                        div()
                            .flex()
                            .child(cell(columns[0].1, c).child(week.name.clone()))
                            .child(cell(columns[1].1, c).child(week.from.to_string()))
                            .child(cell(columns[2].1, c).child(week.to.to_string()))
                            .child(cell(columns[3].1, c).child(working_days(&week.days)))
                            .child(cell(columns[4].1, c).child(
                                Button::new(("cal-week-remove", index), "Remove").on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| this.remove_work_week(index, cx),
                                )),
                            ))
                            .into_any_element()
                    })
                    .collect();
                body = body.child(table(&columns, rows, c));
            }
            body = body.child(
                form_row("Add work week", c)
                    .mt(px(12.0))
                    .child(grow(f.week_name.clone()))
                    .child(div().w(px(120.0)).child(f.week_from.clone()))
                    .child(div().w(px(120.0)).child(f.week_to.clone()))
                    .child(
                        Button::new("cal-week-add", "Add")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_work_week(cx))),
                    ),
            );
        }

        // ---- import from a calendar file ----
        if !f.importing {
            body = body.child(
                form_row("", c)
                    .mt(px(10.0))
                    .child(
                        Button::new(
                            "cal-import",
                            if target.is_person() { "Import time off from a file" } else { "Import holidays from a file" },
                        )
                        .icon("open")
                        .on_click(Self::on_form(cx, |form, _| {
                            if let Form::Calendar(f) = form {
                                // Default the destination to whatever is
                                // being edited, which is the reason this
                                // control is here rather than on a page of
                                // its own.
                                f.import_into = f.target.clone();
                                f.importing = true;
                            }
                        })),
                    )
                    .child(div().text_size(px(11.0)).text_color(c.ink_soft).child(if target.is_person() {
                        "An .ics export from their calendar application."
                    } else {
                        "An .ics holiday calendar."
                    })),
            );
        } else {
            body = body
                .child(heading(if into.is_person() { "Import time off" } else { "Import public holidays" }, c))
                .child(form_row("Add days off to", c).child(
                    Select::new("cal-import-into", f.import_into.clone(), targets).on_change(Self::on_pick(
                        cx,
                        |form, picked, _| {
                            if let Form::Calendar(f) = form {
                                f.import_into = picked.to_string();
                            }
                        },
                    )),
                ))
                .child(hint(
                    match &into_base {
                        Some(base) => format!(
                            "Days land on {into_name} alone. The {base} calendar they follow is not changed, so \
                             nobody else is given the time off."
                        ),
                        None => format!(
                            "Days land on the {into_name} calendar, so they are non-working for everybody who follows it."
                        ),
                    },
                    c,
                ));
            if let Some(message) = f.trouble.clone() {
                body = body.child(alert(message, c, cx));
            }
            match f.found.clone() {
                None => {
                    body = body
                        .child(hint(
                            if into.is_person() {
                                "An iCalendar (.ics) file, the export every calendar application can produce. \
                                 Somebody can send you theirs and their absences come across as their own time off, \
                                 without any of it being typed in."
                            } else {
                                "An iCalendar (.ics) file, which is what governments, Google and Outlook publish \
                                 holiday calendars as. Whole days in it become non-working days, so nothing is \
                                 scheduled on them."
                            },
                            c,
                        ))
                        .child(div().mt(px(8.0)).child(f.browser.clone()))
                        .child(form_row("", c).mt(px(8.0)).child(Button::new("cal-import-cancel", "Cancel").on_click(
                            Self::on_form(cx, |form, _| {
                                if let Form::Calendar(f) = form {
                                    close_import(f);
                                }
                            }),
                        )));
                }
                Some(file) => {
                    let list = file.between(f.first_year, f.last_year);
                    let unhandled = file.unhandled();
                    let known: Vec<bool> = {
                        let s = self.shared.state.read(cx);
                        // Checked against the destination chosen here, not
                        // against the calendar being edited, so the count
                        // below is a count of what will really be added.
                        let carrier = crate::state::target_calendar(&s.project, &into);
                        list.iter().map(|holiday| holidays::already_held(&carrier, holiday)).collect()
                    };
                    let fresh = known.iter().filter(|held| !**held).count();
                    let name = file.name.clone().unwrap_or_else(|| "Holidays".to_string());
                    let path = f.source.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                    // The sentence that has to be read before anything is
                    // added, in the same words the picker above uses.
                    let going = if into.is_person() {
                        format!("{fresh} day(s) off will be added to {into_name}, moving only the tasks they are assigned to.")
                    } else {
                        format!(
                            "{fresh} day(s) off will be added to the {into_name} calendar, and will apply to everybody \
                             who follows it."
                        )
                    };
                    body = body
                        .child(form_row("File", c).child(shown(path, c)).child(
                            Button::new("cal-another", "Choose another").on_click(Self::on_form(cx, |form, _| {
                                if let Form::Calendar(f) = form {
                                    f.found = None;
                                    f.source = None;
                                }
                            })),
                        ))
                        .child(form_row("Contains", c).child(
                            div().text_color(c.ink_soft).child(format!("{name} \u{00b7} {} event(s)", file.occasions.len())),
                        ))
                        .child(
                            form_row("Years", c)
                                .child(div().w(px(80.0)).child(f.first_input.clone()))
                                .child(div().text_color(c.ink_soft).child("to"))
                                .child(div().w(px(80.0)).child(f.last_input.clone()))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(c.ink_soft)
                                        .child("A downloaded file often covers ten years and a plan covers one."),
                                ),
                        );
                    if file.timed > 0 {
                        body = body.child(hint(
                            format!(
                                "{} event(s) in this file have a time of day rather than being whole days. Those are \
                                 left alone: a day off is a whole day, and the rest are meetings somebody saved.",
                                file.timed
                            ),
                            c,
                        ));
                    }
                    if !unhandled.is_empty() {
                        body = body.child(alert(
                            format!(
                                "These repeat in a way this does not work out, so only the dates written in the file \
                                 come across: {}. Yearly repeats are handled, including ones like the fourth Thursday \
                                 in November.",
                                unhandled.join(", ")
                            ),
                            c,
                            cx,
                        ));
                    }
                    if list.is_empty() {
                        body = body.child(hint("Nothing in this file falls between those years.", c));
                    } else {
                        body = body.child(list_box(
                            list.iter()
                                .enumerate()
                                .map(|(index, holiday)| {
                                    let when = if holiday.from == holiday.to {
                                        holiday.from.to_string()
                                    } else {
                                        format!("{} to {}", holiday.from, holiday.to)
                                    };
                                    let note = if known.get(index).copied().unwrap_or(false) {
                                        "already there"
                                    } else if holiday.repeating {
                                        "from a yearly rule"
                                    } else {
                                        ""
                                    };
                                    div()
                                        .child(div().w(px(170.0)).flex_none().text_color(c.ink_soft).child(when))
                                        .child(div().flex_1().child(holiday.name.clone()))
                                        .child(div().text_color(c.ink_faint).child(note))
                                })
                                .collect(),
                            c,
                        ));
                    }
                    body = body.child(div().mt(px(12.0)).child(alert(format!("{going} Undo puts it back."), c, cx))).child(
                        form_row("", c)
                            .child(
                                Button::new(
                                    "cal-import-go",
                                    if into.is_person() {
                                        format!("Add {fresh} day(s) off for {into_name}")
                                    } else {
                                        format!("Add {fresh} day(s) off")
                                    },
                                )
                                .primary()
                                .disabled(fresh == 0)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    let Some((_, Form::Calendar(f))) = &mut this.open else { return };
                                    // Worked out again on the click rather than
                                    // reused from the list above, so what is
                                    // added cannot drift from what was read.
                                    let into = calendar_target_of(&f.import_into);
                                    let days = f
                                        .found
                                        .as_ref()
                                        .map(|file| file.between(f.first_year, f.last_year))
                                        .unwrap_or_default();
                                    close_import(f);
                                    this.shared.state.edit(cx, |s| {
                                        s.import_holidays(&into, &days);
                                    });
                                })),
                            )
                            .child(Button::new("cal-import-cancel", "Cancel").on_click(Self::on_form(cx, |form, _| {
                                if let Form::Calendar(f) = form {
                                    close_import(f);
                                }
                            }))),
                    );
                }
            }
        }

        Shape::new("Change Working Time", 640.0, body).foot(self.close_button("OK", cx))
    }

}

const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/// Decode the value the target picker carries.
///
/// Encoded as a string so it can ride through the same `Select` every other
/// picker in this file uses. The three cases are deliberately different
/// things, which is why `CalendarTarget` names them in the core rather than
/// here: a day the organisation is closed belongs on a shared calendar, and
/// one person being away belongs on that person.
fn calendar_target_of(value: &str) -> CalendarTarget {
    if let Some(name) = value.strip_prefix("base:") {
        return CalendarTarget::Base(name.to_string());
    }
    if let Some(id) = value.strip_prefix("resource:")
        && let Ok(id) = id.parse::<u32>()
    {
        return CalendarTarget::Resource(id);
    }
    CalendarTarget::Project
}

/// Everything a calendar can be pointed at, in the order a picker offers it.
///
/// Built once and used by both the picker at the top of the dialog and the
/// destination picker in the import step, so the two cannot come to describe
/// the same calendar differently.
fn calendar_targets(project: &aop_core::Project) -> Vec<Choice> {
    let mut targets = vec![Choice::new("project", format!("Project calendar ({})", project.calendar.name))];
    for calendar in project.calendars.iter() {
        targets.push(Choice::new(format!("base:{}", calendar.name), calendar.name.clone()));
    }
    for resource in project.resources.iter().filter(|r| r.kind == ResourceKind::Work) {
        targets.push(Choice::new(format!("resource:{}", resource.id), format!("{} (person)", resource.name)));
    }
    targets
}

/// What the dialog is showing, pulled out of the plan in one read.
struct CalendarView {
    /// Whether each weekday is worked, and the hours: the target's default
    /// week, or for a person their own week when they have one and their
    /// base's otherwise.
    week: Vec<(bool, String)>,
    /// Name, dates and how it repeats.
    exceptions: Vec<(String, NaiveDate, NaiveDate, String)>,
    work_weeks: Vec<WorkWeekView>,
    /// Set for a person: the name of the calendar they follow.
    base_of_resource: Option<String>,
    /// A person with a working week of their own.
    own_week: bool,
}

struct WorkWeekView {
    name: String,
    from: NaiveDate,
    to: NaiveDate,
    days: Vec<(bool, String)>,
}

/// Whether a day is worked, and its hours as the day rows show them.
fn day_hours(day: &DayShifts) -> (bool, String) {
    let hours = day
        .shifts
        .iter()
        .map(|shift| format!("{} - {}", shift.start.format("%H:%M"), shift.end.format("%H:%M")))
        .collect::<Vec<_>>()
        .join(", ");
    (day.is_working(), if hours.is_empty() { "Nonworking".to_string() } else { hours })
}

fn read_calendar(state: &AppState, target: &CalendarTarget) -> CalendarView {
    let project = &state.project;
    let (calendar, base_of_resource, own) = match target {
        CalendarTarget::Project => (&project.calendar, None, None),
        CalendarTarget::Base(name) => (project.calendar_or_project(name), None, None),
        CalendarTarget::Resource(id) => {
            let resource = project.resource(*id);
            let base = resource.map(|r| r.base_calendar.clone()).unwrap_or_default();
            let calendar = project.calendar_or_project(&base);
            (calendar, Some(calendar.name.clone()), resource.and_then(|r| r.week.clone()))
        }
    };
    let week = own.as_ref().unwrap_or(&calendar.week).iter().map(day_hours).collect();
    // A person's exceptions are counted out on their base's weekly pattern,
    // which is what a series of working days needs.
    let mut carrier = calendar.clone();
    carrier.exceptions.clear();
    let exceptions = project
        .exceptions_for(target)
        .iter()
        .map(|ex| (ex.name.clone(), ex.from, ex.to, describe_recurrence(&carrier, ex)))
        .collect();
    let work_weeks = if target.is_person() {
        Vec::new()
    } else {
        calendar
            .work_weeks
            .iter()
            .map(|week| WorkWeekView {
                name: week.name.clone(),
                from: week.from,
                to: week.to,
                days: week.week.iter().map(day_hours).collect(),
            })
            .collect()
    };
    CalendarView { week, exceptions, work_weeks, base_of_resource, own_week: own.is_some() }
}

/// The shared calendar a target names; a person has none of their own.
fn calendar_of<'a>(project: &'a aop_core::Project, target: &CalendarTarget) -> Option<&'a aop_core::WorkCalendar> {
    match target {
        CalendarTarget::Project => Some(&project.calendar),
        CalendarTarget::Base(name) => project.calendars.iter().find(|c| &c.name == name),
        CalendarTarget::Resource(_) => None,
    }
}

fn calendar_of_mut<'a>(
    project: &'a mut aop_core::Project,
    target: &CalendarTarget,
) -> Option<&'a mut aop_core::WorkCalendar> {
    match target {
        CalendarTarget::Project => Some(&mut project.calendar),
        CalendarTarget::Base(name) => project.calendar_named_mut(name),
        CalendarTarget::Resource(_) => None,
    }
}

/// Decode `CalendarForm::week_slot`: `None` for the default week.
fn work_week_slot(value: &str) -> Option<usize> {
    value.strip_prefix("work:").and_then(|index| index.parse().ok())
}

/// Flip one weekday between nonworking and the standard day: in the default
/// week or one dated work week of a shared calendar, or in a person's own
/// week, which starts as a copy of their base's the first time one of their
/// days is changed and goes back to following it if it comes to match it.
fn toggle_day(project: &mut aop_core::Project, target: &CalendarTarget, slot: Option<usize>, index: usize, working: bool) {
    let day = if working { DayShifts::nonworking() } else { DayShifts::standard() };
    if let CalendarTarget::Resource(id) = target {
        let Some(base) = project.resource(*id).map(|r| r.base_calendar.clone()) else { return };
        let base_week = project.calendar_or_project(&base).week.clone();
        let Some(resource) = project.resources.iter_mut().find(|r| r.id == *id) else { return };
        let own = resource.week.get_or_insert_with(|| base_week.clone());
        if let Some(entry) = own.get_mut(index) {
            *entry = day;
        }
        if resource.week.as_ref() == Some(&base_week) {
            resource.week = None;
        }
        return;
    }
    let Some(calendar) = calendar_of_mut(project, target) else { return };
    let week = match slot {
        Some(slot) => calendar.work_weeks.get_mut(slot).map(|w| &mut w.week),
        None => Some(&mut calendar.week),
    };
    if let Some(entry) = week.and_then(|week| week.get_mut(index)) {
        *entry = day;
    }
}

/// The days a week works, for the work weeks table.
fn working_days(days: &[(bool, String)]) -> String {
    let worked: Vec<&str> = days
        .iter()
        .zip(WEEKDAYS)
        .filter(|((working, _), _)| *working)
        .map(|(_, name)| &name[..3])
        .collect();
    if worked.is_empty() { "None".to_string() } else { worked.join(", ") }
}

/// The repeat patterns the Add exception row offers, each anchored on the
/// From date: the same weekday, day of the month or date, as Project's
/// exception Details dialog fills them in from the start date.
const RECURRENCES: [(&str, &str); 7] = [
    ("once", "Does not repeat"),
    ("daily", "Daily"),
    ("weekly", "Weekly, on the same weekday"),
    ("monthly-day", "Monthly, on the same day"),
    ("monthly-weekday", "Monthly, on the same weekday of the month"),
    ("yearly-date", "Yearly, on the same date"),
    ("yearly-weekday", "Yearly, on the same weekday of the month"),
];

const ORDINALS: [&str; 5] = ["first", "second", "third", "fourth", "last"];
const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
    "November", "December",
];

/// Which week of its month a date falls in, the way Project words it: days
/// 29 to 31 are the last week.
fn week_of_month(date: NaiveDate) -> WeekOfMonth {
    match (date.day() - 1) / 7 {
        0 => WeekOfMonth::First,
        1 => WeekOfMonth::Second,
        2 => WeekOfMonth::Third,
        3 => WeekOfMonth::Fourth,
        _ => WeekOfMonth::Last,
    }
}

fn ordinal(week: WeekOfMonth) -> &'static str {
    match week {
        WeekOfMonth::First => ORDINALS[0],
        WeekOfMonth::Second => ORDINALS[1],
        WeekOfMonth::Third => ORDINALS[2],
        WeekOfMonth::Fourth => ORDINALS[3],
        WeekOfMonth::Last => ORDINALS[4],
    }
}

/// The recurrence a `RECURRENCES` value makes from `from`, or `None` for a
/// one-off.
fn recurrence_for(kind: &str, from: NaiveDate, every: u16, end: RecurrenceEnd) -> Option<ExceptionRecurrence> {
    let weekday = from.weekday().num_days_from_monday() as u8;
    let (month, day, week) = (from.month() as u8, from.day() as u8, week_of_month(from));
    let pattern = match kind {
        "daily" => RecurrencePattern::Daily { every, working_days_only: false },
        "weekly" => RecurrencePattern::Weekly { every, weekdays: 1 << weekday },
        "monthly-day" => RecurrencePattern::MonthlyOnDay { every, day },
        "monthly-weekday" => RecurrencePattern::MonthlyOnWeekday { every, week, weekday },
        "yearly-date" => RecurrencePattern::YearlyOnDate { month, day },
        "yearly-weekday" => RecurrencePattern::YearlyOnWeekday { month, week, weekday },
        _ => return None,
    };
    Some(ExceptionRecurrence { pattern, end })
}

/// Read the Ends box: a count of occurrences or the date the series ends
/// by. Left empty it means one occurrence, Project's own default.
fn recurrence_end(text: &str) -> RecurrenceEnd {
    let text = text.trim();
    if let Ok(count) = text.parse::<u32>() {
        return RecurrenceEnd::After(count.max(1));
    }
    match parse_date(text) {
        Some(date) => RecurrenceEnd::Until(date.date()),
        None => RecurrenceEnd::After(1),
    }
}

fn every(count: u16, unit: &str) -> String {
    if count <= 1 { format!("Every {unit}") } else { format!("Every {count} {unit}s") }
}

/// How an exception repeats, in words, with how many times it comes round.
fn describe_recurrence(calendar: &aop_core::WorkCalendar, ex: &aop_core::CalendarException) -> String {
    let Some(recurrence) = ex.recurrence else {
        return "Once".to_string();
    };
    let weekday = |day: u8| WEEKDAYS[usize::from(day.min(6))];
    let month = |m: u8| MONTHS[usize::from(m.clamp(1, 12) - 1)];
    let how = match recurrence.pattern {
        RecurrencePattern::Daily { every: n, .. } => every(n, "day"),
        RecurrencePattern::Weekly { every: n, weekdays } => {
            let days: Vec<&str> = (0..7u8).filter(|d| weekdays & (1 << d) != 0).map(weekday).collect();
            format!("{} on {}", every(n, "week"), days.join(", "))
        }
        RecurrencePattern::MonthlyOnDay { every: n, day } => format!("{} on day {day}", every(n, "month")),
        RecurrencePattern::MonthlyOnWeekday { every: n, week, weekday: d } => {
            format!("{} on the {} {}", every(n, "month"), ordinal(week), weekday(d))
        }
        RecurrencePattern::YearlyOnDate { month: m, day } => format!("Every year on {day} {}", month(m)),
        RecurrencePattern::YearlyOnWeekday { month: m, week, weekday: d } => {
            format!("Every year on the {} {} of {}", ordinal(week), weekday(d), month(m))
        }
    };
    let times = calendar.exception_spans(ex).len();
    match recurrence.end {
        RecurrenceEnd::After(_) => format!("{how}, {times} times"),
        RecurrenceEnd::Until(date) => format!("{how}, until {date} ({times} times)"),
    }
}

/// Closing the import panel throws the file away too, so reopening it starts
/// from the picker rather than from somebody else's half-finished import.
fn close_import(form: &mut CalendarForm) {
    form.importing = false;
    form.found = None;
    form.source = None;
    form.trouble = None;
}

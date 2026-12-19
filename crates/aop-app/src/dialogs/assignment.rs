//! Assignment Information: one resource's booking on one task.
//!
//! Project's three tabs. General: work, units, the work contour, the
//! assignment delay, the cost rate table, and the overtime part of the work.
//! Tracking: the actual work and cost, with the remaining work and percent
//! work complete that follow from them. Notes. Every edit to work and units
//! goes through the engine's rule of three in `aop_core::assignment`, so the
//! task type decides what moves, exactly as typing the same numbers into
//! Task Usage would.

use aop_core::assignment;
use aop_core::parity::{RateTable, WorkContour};
use aop_core::ResourceId;

use super::*;

pub(super) struct AssignmentForm {
    pub row: usize,
    pub resource: ResourceId,
    pub tab: usize,
    pub work: Entity<TextInput>,
    pub units: Entity<TextInput>,
    pub overtime: Entity<TextInput>,
    pub delay: Entity<TextInput>,
    pub actual_work: Entity<TextInput>,
    pub percent_work: Entity<TextInput>,
    pub actual_cost: Entity<TextInput>,
    pub notes: Entity<TextInput>,
    pub contour: WorkContour,
    pub rate_table: RateTable,
    /// What the Tracking boxes held when the dialog opened, so a box left
    /// alone is not read as a new figure.
    pub tracking_was: [String; 3],
}

/// What the dialog changes, read out of the form in one go.
#[derive(Debug, Clone, PartialEq)]
pub struct AssignmentEdit {
    pub work_minutes: Option<i64>,
    pub units: Option<f64>,
    pub overtime_minutes: Option<i64>,
    pub contour: WorkContour,
    pub rate_table: RateTable,
    /// Project's Assignment Delay, in working minutes.
    pub delay_minutes: Option<i64>,
    pub actual_work_minutes: Option<i64>,
    /// % Work Complete as typed; read as that share of the assignment's work.
    pub percent_work_complete: Option<f64>,
    pub actual_cost: Option<f64>,
    pub notes: Option<String>,
}

#[cfg(test)]
impl AssignmentEdit {
    /// An edit that changes nothing but what it names, so a test sets the
    /// one figure it is about.
    pub fn keeping(contour: WorkContour, rate_table: RateTable) -> Self {
        Self {
            work_minutes: None,
            units: None,
            overtime_minutes: None,
            contour,
            rate_table,
            delay_minutes: None,
            actual_work_minutes: None,
            percent_work_complete: None,
            actual_cost: None,
            notes: None,
        }
    }
}

/// An assignment's percent work complete: actual over total work, whole.
fn percent_work(actual: i64, work: i64) -> String {
    if work <= 0 {
        return if actual > 0 { "100%".into() } else { "0%".into() };
    }
    format!("{}%", (actual * 100 / work).clamp(0, 100))
}

impl DialogHost {
    pub(super) fn assignment_form(&mut self, row: usize, resource: ResourceId, cx: &mut Context<Self>) -> Form {
        let found = {
            let s = self.shared.state.read(cx);
            s.project.tasks.get(row).and_then(|task| {
                task.assignments.iter().find(|a| a.resource == resource).map(|a| {
                    (*a, a.work_over(task.duration_minutes), task.assignment_notes.get(&resource).cloned().unwrap_or_default())
                })
            })
        };
        let Some((current, work, notes)) = found else {
            return Form::Gone { title: "Assignment Information", body: "That assignment no longer exists." };
        };
        let units = self.shared.state.read(cx).project.duration_units();
        let tracking_was = [
            format_work(current.actual_work_minutes),
            percent_work(current.actual_work_minutes, work),
            format!("{:.2}", current.actual_cost),
        ];
        Form::Assignment(Box::new(AssignmentForm {
            row,
            resource,
            tab: 0,
            work: self.input("", format_work(work), cx),
            units: self.input("", self.shared.state.read(cx).project.options.units_text(current.units), cx),
            overtime: self.input("", format_work(current.overtime_work_minutes), cx),
            delay: self.input("", aop_core::format_duration_with(current.delay_minutes, false, units), cx),
            actual_work: self.input("", tracking_was[0].clone(), cx),
            percent_work: self.input("", tracking_was[1].clone(), cx),
            actual_cost: self.input("", tracking_was[2].clone(), cx),
            notes: self.make_input("", notes, true, cx),
            contour: current.contour,
            rate_table: current.rate_table,
            tracking_was,
        }))
    }

    pub(super) fn assignment_information(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Assignment(f) = form else { return self.message_box("Assignment Information", "", cx) };
        let c = *cx.colours();
        let (task, resource, start, finish, actual_start, actual_finish, work, actual, currency) = {
            let s = self.shared.state.read(cx);
            let task = s.project.tasks.get(f.row);
            let booked = task.and_then(|t| t.assignments.iter().find(|a| a.resource == f.resource).map(|a| (t, *a)));
            let date = |d: Option<chrono::NaiveDateTime>| d.map(format_date).unwrap_or_else(|| "NA".into());
            (
                task.map(|t| t.name.clone()).unwrap_or_default(),
                s.project.resource(f.resource).map(|r| r.name.clone()).unwrap_or_default(),
                task.map(|t| format_date(t.scheduled.start)).unwrap_or_default(),
                task.map(|t| format_date(t.scheduled.finish)).unwrap_or_default(),
                date(task.and_then(|t| t.actual_start)),
                date(task.and_then(|t| t.actual_finish)),
                booked.map_or(0, |(t, a)| a.work_over(t.duration_minutes)),
                booked.map_or(0, |(_, a)| a.actual_work_minutes),
                s.project.currency_symbol.clone(),
            )
        };
        let tabs = tab_strip(
            "assignment-tab",
            &["General", "Tracking", "Notes"],
            f.tab,
            |index| {
                Self::on_form(cx, move |form, _| {
                    if let Form::Assignment(f) = form {
                        f.tab = index;
                    }
                })
            },
            c,
        );
        let head = div()
            .child(form_row("Task", c).child(shown(task, c)))
            .child(form_row("Resource", c).child(shown(resource, c)));
        let body: AnyElement = match f.tab {
            0 => head
                .child(
                    form_row("Work", c)
                        .child(div().w(px(120.0)).child(f.work.clone()))
                        .child(inline_label("Units", c))
                        .child(div().w(px(90.0)).child(f.units.clone())),
                )
                .child(
                    form_row("Work contour", c)
                        .child(
                            div().w(px(180.0)).child(
                                Select::new(
                                    "assignment-contour",
                                    f.contour.label(),
                                    WorkContour::ALL.iter().map(|k| Choice::plain(k.label())).collect(),
                                )
                                .on_change(Self::on_pick(cx, |form, picked, _| {
                                    if let Form::Assignment(f) = form
                                        && let Some(found) = WorkContour::ALL.iter().find(|k| k.label() == picked)
                                    {
                                        f.contour = *found;
                                    }
                                })),
                            ),
                        )
                        .child(inline_label("Delay", c))
                        .child(div().w(px(90.0)).child(f.delay.clone())),
                )
                .child(
                    form_row("Start", c)
                        .child(shown(start, c))
                        .child(inline_label("Finish", c))
                        .child(shown(finish, c)),
                )
                .child(
                    form_row("Cost rate table", c).child(
                        div().w(px(90.0)).child(
                            Select::new(
                                "assignment-rate-table",
                                f.rate_table.label(),
                                RateTable::ALL.iter().map(|t| Choice::plain(t.label())).collect(),
                            )
                            .on_change(Self::on_pick(cx, |form, picked, _| {
                                if let Form::Assignment(f) = form
                                    && let Some(found) = RateTable::ALL.iter().find(|t| t.label() == picked)
                                {
                                    f.rate_table = *found;
                                }
                            })),
                        ),
                    ),
                )
                .child(form_row("Overtime work", c).child(div().w(px(120.0)).child(f.overtime.clone())))
                .child(hint(
                    "The task type decides what a change to work or units moves: a fixed duration task keeps its \
                     dates and the other figure follows, the others keep the work and the duration moves. Delay is \
                     the working time after the task starts before this resource begins.",
                    c,
                ))
                .into_any_element(),
            1 => head
                .child(
                    form_row("Work", c)
                        .child(shown(format_work(work), c))
                        .child(inline_label("Remaining work", c))
                        .child(shown(format_work((work - actual).max(0)), c)),
                )
                .child(
                    form_row("Actual work", c)
                        .child(div().w(px(120.0)).child(f.actual_work.clone()))
                        .child(inline_label("% Work complete", c))
                        .child(div().w(px(80.0)).child(f.percent_work.clone())),
                )
                .child(
                    form_row("Actual start", c)
                        .child(shown(actual_start, c))
                        .child(inline_label("Actual finish", c))
                        .child(shown(actual_finish, c)),
                )
                .child(
                    form_row("Actual cost", c)
                        .child(div().w(px(120.0)).child(f.actual_cost.clone()))
                        .child(unit(currency, c)),
                )
                .child(hint(
                    "Typing % work complete sets the actual work to that share of the work. The actual start and \
                     finish are the task's: an assignment here begins and ends with its task.",
                    c,
                ))
                .into_any_element(),
            _ => head.child(div().min_h(px(200.0)).child(f.notes.clone())).into_any_element(),
        };
        Shape::new("Assignment Information", 560.0, div().min_h(px(280.0)).child(body))
            .tabs(tabs)
            .foot(self.cancel_button(cx))
            .foot(
                Button::new("assignment-ok", "OK")
                    .primary()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_assignment(cx))),
            )
    }

    pub(super) fn apply_assignment(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::Assignment(f))) = &self.open else { return };
        let (row, resource) = (f.row, f.resource);
        let read = |input: &Entity<TextInput>| input.read(cx).text().trim().to_string();
        let typed = |at: usize, input: &Entity<TextInput>| Some(read(input)).filter(|text| *text != f.tracking_was[at]);
        // Typed amounts in the plan's own day and week lengths.
        let (units, options) = {
            let project = &self.shared.state.read(cx).project;
            (project.duration_units(), project.options.clone())
        };
        // Work in the unit Options > Schedule says work is entered in.
        let parse_duration = |text: &str| aop_core::parse_duration_with(text, options.work_entry_unit, units);
        let edit = AssignmentEdit {
            work_minutes: parse_duration(&read(&f.work)).map(|(minutes, _)| minutes),
            units: options.parse_units(&read(&f.units)),
            overtime_minutes: parse_duration(&read(&f.overtime)).map(|(minutes, _)| minutes),
            contour: f.contour,
            rate_table: f.rate_table,
            delay_minutes: aop_core::parse_duration_with(&read(&f.delay), options.duration_entry_unit, units).map(|(minutes, _)| minutes),
            actual_work_minutes: typed(0, &f.actual_work)
                .and_then(|text| parse_duration(&text))
                .map(|(minutes, _)| minutes),
            percent_work_complete: typed(1, &f.percent_work)
                .and_then(|text| text.trim_end_matches('%').trim().parse::<f64>().ok()),
            actual_cost: typed(2, &f.actual_cost).and_then(|text| money(&text).ok()),
            notes: Some(f.notes.read(cx).text().to_string()),
        };
        self.shared.state.edit(cx, |s| {
            s.dialog = None;
            s.edit_assignment(row, resource, edit);
        });
    }
}

impl AppState {
    /// Apply Assignment Information. Only the figures that changed are
    /// written, so pressing OK on an untouched dialog does not turn derived
    /// work into fixed work.
    pub fn edit_assignment(&mut self, row: usize, resource: ResourceId, edit: AssignmentEdit) {
        let Some(task) = self.project.tasks.get(row) else { return };
        let Some(slot) = task.assignments.iter().position(|a| a.resource == resource) else { return };
        let before = task.assignments[slot];
        let work_before = before.work_over(task.duration_minutes);
        self.checkpoint_unscripted();
        if let Some(units) = edit.units
            && (units - before.units).abs() > 1e-9
        {
            assignment::set_units(&mut self.project, row, slot, units);
        }
        if let Some(minutes) = edit.work_minutes
            && minutes != work_before
        {
            assignment::set_work(&mut self.project, row, slot, minutes);
        }
        if edit.contour != before.contour {
            assignment::set_contour(&mut self.project, row, slot, edit.contour);
        }
        let duration = self.project.tasks[row].duration_minutes;
        if let Some(booked) = self.project.tasks[row].assignments.get_mut(slot) {
            booked.rate_table = edit.rate_table;
            if let Some(minutes) = edit.overtime_minutes {
                booked.overtime_work_minutes = minutes.max(0);
            }
            if let Some(minutes) = edit.delay_minutes {
                booked.delay_minutes = minutes.max(0);
            }
            // Actual work typed wins over a percentage typed beside it, as
            // the percentage is only a way of saying the same figure.
            if let Some(minutes) = edit.actual_work_minutes {
                booked.actual_work_minutes = minutes.max(0);
            } else if let Some(percent) = edit.percent_work_complete {
                let work = booked.work_over(duration);
                booked.actual_work_minutes = (work as f64 * percent.clamp(0.0, 100.0) / 100.0).round() as i64;
            }
            if let Some(cost) = edit.actual_cost {
                booked.actual_cost = cost.max(0.0);
            }
        }
        if let Some(notes) = edit.notes {
            // Notes are kept by resource beside the assignment, and an empty
            // note is not kept at all.
            let kept = &mut self.project.tasks[row].assignment_notes;
            if notes.trim().is_empty() {
                kept.remove(&resource);
            } else {
                kept.insert(resource, notes);
            }
        }
        self.reschedule();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn booked() -> (AppState, ResourceId) {
        let mut state = AppState::new();
        state.project.tasks.clear();
        state.project.push_task("Pour", aop_core::MINUTES_PER_DAY);
        state.add_resource("Crew");
        let id = state.project.resources.last().map(|r| r.id).expect("a resource");
        state.project.tasks[0].assignments.push(aop_core::Assignment::new(id, 1.0));
        state.reschedule();
        (state, id)
    }

    #[test]
    fn rate_table_and_overtime_are_written_and_undone() {
        let (mut state, id) = booked();
        let edit = AssignmentEdit {
            overtime_minutes: Some(120),
            ..AssignmentEdit::keeping(WorkContour::Bell, RateTable::C)
        };
        state.edit_assignment(0, id, edit);
        let booked = state.project.tasks[0].assignments[0];
        assert_eq!((booked.rate_table, booked.overtime_work_minutes, booked.contour), (RateTable::C, 120, WorkContour::Bell));
        state.undo();
        assert_eq!(state.project.tasks[0].assignments[0].rate_table, RateTable::A);
    }

    #[test]
    fn delay_tracking_and_notes_are_kept_on_the_assignment() {
        let (mut state, id) = booked();
        let edit = AssignmentEdit {
            delay_minutes: Some(120),
            percent_work_complete: Some(50.0),
            actual_cost: Some(40.0),
            notes: Some("Bring the long ladder".into()),
            ..AssignmentEdit::keeping(WorkContour::Flat, RateTable::A)
        };
        state.edit_assignment(0, id, edit);
        let booked = state.project.tasks[0].assignments[0];
        assert_eq!(booked.delay_minutes, 120);
        assert_eq!(booked.actual_work_minutes, aop_core::MINUTES_PER_DAY / 2, "half of a day's work");
        assert_eq!(booked.actual_cost, 40.0);
        assert_eq!(state.project.tasks[0].assignment_notes.get(&id).map(String::as_str), Some("Bring the long ladder"));

        let cleared = AssignmentEdit { notes: Some("  ".into()), ..AssignmentEdit::keeping(WorkContour::Flat, RateTable::A) };
        state.edit_assignment(0, id, cleared);
        assert!(state.project.tasks[0].assignment_notes.is_empty(), "an empty note is not kept");
    }

    #[test]
    fn percent_work_complete_reads_as_a_whole_share() {
        assert_eq!(percent_work(240, 480), "50%");
        assert_eq!(percent_work(0, 0), "0%");
        assert_eq!(percent_work(600, 480), "100%");
    }
}

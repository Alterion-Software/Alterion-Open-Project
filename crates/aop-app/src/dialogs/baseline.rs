//! Set Baseline and Clear Baseline, as Project lays them out.
//!
//! Both dialogs pick between a full baseline (Baseline, Baseline 1 to 10) and
//! an interim plan (Start1/Finish1 to Start10/Finish10), then between the
//! whole plan and the selected tasks. Set Baseline also offers the two roll
//! up options, which only mean anything for selected tasks, so they are
//! greyed out for the entire project exactly as Project greys them.

use aop_core::baselines::{self, InterimSource, RollUp, Scope};
use aop_core::parity::{BASELINE_COUNT, INTERIM_COUNT};

use super::*;

/// What either dialog has chosen so far.
pub(super) struct BaselineForm {
    /// Set interim plan (or clear one) rather than a full baseline.
    pub interim: bool,
    /// Which baseline, 0 for plain Baseline up to 10.
    pub slot: usize,
    /// Where an interim plan is copied from, in the encoding `source_of` reads.
    pub copy: String,
    /// Which interim plan, 0 for Start1/Finish1 up to 9.
    pub into: usize,
    pub selected: bool,
    pub roll_to_all: bool,
    pub roll_from_subtasks: bool,
}

impl BaselineForm {
    /// Selected tasks is Project's starting choice whenever more than one
    /// row is selected; otherwise the dialog starts on the entire project.
    pub(super) fn new(selected: bool) -> Self {
        Self {
            interim: false,
            slot: 0,
            copy: "current".into(),
            into: 0,
            selected,
            roll_to_all: false,
            roll_from_subtasks: false,
        }
    }
}

/// Project's names for the eleven baselines.
fn baseline_label(slot: usize) -> String {
    if slot == 0 { "Baseline".to_string() } else { format!("Baseline {slot}") }
}

/// Project's names for the ten interim plans.
fn interim_label(slot: usize) -> String {
    format!("Start{n}/Finish{n}", n = slot + 1)
}

/// Read the "Copy" picker's value.
fn source_of(value: &str) -> InterimSource {
    if let Some(slot) = value.strip_prefix("baseline:").and_then(|n| n.parse().ok()) {
        return InterimSource::Baseline(slot);
    }
    if let Some(slot) = value.strip_prefix("interim:").and_then(|n| n.parse().ok()) {
        return InterimSource::Interim(slot);
    }
    InterimSource::Current
}

/// How many tasks hold each baseline and each interim plan, so the pickers
/// can say which are in use, as Project's "(last saved on ...)" does.
fn usage(project: &aop_core::Project) -> ([usize; BASELINE_COUNT], [usize; INTERIM_COUNT]) {
    let mut baselines = [0; BASELINE_COUNT];
    let mut interims = [0; INTERIM_COUNT];
    for task in &project.tasks {
        for (slot, held) in task.baselines.iter().enumerate() {
            baselines[slot] += usize::from(held.is_some());
        }
        for (slot, held) in task.interims.iter().enumerate() {
            interims[slot] += usize::from(held.is_some());
        }
    }
    (baselines, interims)
}

fn in_use(label: String, count: usize) -> String {
    if count == 0 { label } else { format!("{label} (in use)") }
}

impl DialogHost {
    pub(super) fn set_baseline_dialog(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        self.baseline_dialog(form, false, cx)
    }

    pub(super) fn clear_baseline_dialog(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        self.baseline_dialog(form, true, cx)
    }

    /// The two dialogs share a layout, as they do in Project; clearing just
    /// has no copy source and no roll up.
    fn baseline_dialog(&mut self, form: &mut Form, clearing: bool, cx: &mut Context<Self>) -> Shape {
        let title = if clearing { "Clear Baseline" } else { "Set Baseline" };
        let Form::Baseline(f) = form else { return self.message_box(title, "", cx) };
        let c = *cx.colours();
        let (has_selection, (baselines, interims)) = {
            let s = self.shared.state.read(cx);
            (!s.selection.is_empty(), usage(&s.project))
        };

        let baseline_choices: Vec<Choice> = (0..BASELINE_COUNT)
            .map(|slot| Choice::new(slot.to_string(), in_use(baseline_label(slot), baselines[slot])))
            .collect();
        let interim_choices: Vec<Choice> = (0..INTERIM_COUNT)
            .map(|slot| Choice::new(slot.to_string(), in_use(interim_label(slot), interims[slot])))
            .collect();

        let pick_slot = Select::new("baseline-slot", f.slot.to_string(), baseline_choices)
            .disabled(f.interim)
            .on_change(Self::on_pick(cx, |form, picked, _| {
                if let Form::Baseline(f) = form
                    && let Ok(slot) = picked.parse()
                {
                    f.slot = slot;
                }
            }));
        let pick_into = Select::new("baseline-into", f.into.to_string(), interim_choices)
            .disabled(!f.interim)
            .on_change(Self::on_pick(cx, |form, picked, _| {
                if let Form::Baseline(f) = form
                    && let Ok(slot) = picked.parse()
                {
                    f.into = slot;
                }
            }));

        let mut body = div()
            .min_h(px(250.0))
            .child(radio(
                "baseline-mode-full",
                if clearing { "Clear baseline plan" } else { "Set baseline" },
                !f.interim,
                Self::on_toggle(cx, |form| {
                    if let Form::Baseline(f) = form {
                        f.interim = false;
                    }
                }),
                cx,
            ))
            .child(div().ml(px(22.0)).mb(px(10.0)).w(px(260.0)).child(pick_slot));

        if clearing {
            body = body
                .child(radio(
                    "baseline-mode-interim",
                    "Clear interim plan",
                    f.interim,
                    Self::on_toggle(cx, |form| {
                        if let Form::Baseline(f) = form {
                            f.interim = true;
                        }
                    }),
                    cx,
                ))
                .child(div().ml(px(22.0)).mb(px(10.0)).w(px(260.0)).child(pick_into));
        } else {
            let mut copy_choices = vec![Choice::new("current", "Start/Finish")];
            copy_choices.extend((0..BASELINE_COUNT).map(|slot| Choice::new(format!("baseline:{slot}"), baseline_label(slot))));
            copy_choices.extend((0..INTERIM_COUNT).map(|slot| Choice::new(format!("interim:{slot}"), interim_label(slot))));
            body = body
                .child(radio(
                    "baseline-mode-interim",
                    "Set interim plan",
                    f.interim,
                    Self::on_toggle(cx, |form| {
                        if let Form::Baseline(f) = form {
                            f.interim = true;
                        }
                    }),
                    cx,
                ))
                .child(
                    div()
                        .ml(px(22.0))
                        .child(
                            form_row("Copy", c).child(
                                div().w(px(220.0)).child(
                                    Select::new("baseline-copy", f.copy.clone(), copy_choices)
                                        .disabled(!f.interim)
                                        .on_change(Self::on_pick(cx, |form, picked, _| {
                                            if let Form::Baseline(f) = form {
                                                f.copy = picked.to_string();
                                            }
                                        })),
                                ),
                            ),
                        )
                        .child(form_row("Into", c).child(div().w(px(220.0)).child(pick_into))),
                );
        }

        let held = if f.interim { interims[f.into] } else { baselines[f.slot] };
        if !clearing && held > 0 {
            let name = if f.interim { interim_label(f.into) } else { baseline_label(f.slot) };
            body = body.child(hint(
                format!(
                    "{name} already holds values for {held} task{}. Saving replaces them for the tasks chosen below.",
                    if held == 1 { "" } else { "s" }
                ),
                c,
            ));
        }

        body = body
            .child(sep(c))
            .child(sub("For:", c))
            .child(radio(
                "baseline-entire",
                "Entire project",
                !f.selected,
                Self::on_toggle(cx, |form| {
                    if let Form::Baseline(f) = form {
                        f.selected = false;
                    }
                }),
                cx,
            ))
            .child(radio(
                "baseline-selected",
                "Selected tasks",
                f.selected,
                Self::on_toggle(cx, |form| {
                    if let Form::Baseline(f) = form {
                        f.selected = true;
                    }
                }),
                cx,
            ))
            .when(f.selected && !has_selection, |d| d.child(hint("Nothing is selected, so this would change nothing.", c)));

        // Roll up only applies to a full baseline of selected tasks; Project
        // shows the options greyed out otherwise rather than hiding them.
        if !clearing {
            let live = f.selected && !f.interim;
            body = body.child(div().ml(px(22.0)).mt(px(6.0)).when(!live, |d| d.opacity(0.5)).child(sub("Roll up baselines:", c)).child(
                opt_check(
                    "baseline-roll-all",
                    "To all summary tasks",
                    f.roll_to_all,
                    Self::on_toggle(cx, move |form| {
                        if let Form::Baseline(f) = form
                            && live
                        {
                            f.roll_to_all = !f.roll_to_all;
                        }
                    }),
                    cx,
                ),
            ).child(opt_check(
                "baseline-roll-from",
                "From subtasks into selected summary task(s)",
                f.roll_from_subtasks,
                Self::on_toggle(cx, move |form| {
                    if let Form::Baseline(f) = form
                        && live
                    {
                        f.roll_from_subtasks = !f.roll_from_subtasks;
                    }
                }),
                cx,
            )));
        }

        Shape::new(title, 460.0, body).foot(self.cancel_button(cx)).foot(
            Button::new("baseline-ok", "OK")
                .primary()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.apply_baseline(clearing, cx))),
        )
    }

    pub(super) fn apply_baseline(&mut self, clearing: bool, cx: &mut Context<Self>) {
        let Some((_, Form::Baseline(f))) = &self.open else { return };
        let (interim, slot, into, selected) = (f.interim, f.slot, f.into, f.selected);
        let source = source_of(&f.copy);
        let roll_up = RollUp {
            to_all_summary_tasks: f.roll_to_all,
            from_subtasks_into_selected_summaries: f.roll_from_subtasks,
        };
        self.shared.state.edit(cx, |s| {
            s.dialog = None;
            match (clearing, interim) {
                (false, false) => s.save_baseline(slot, selected, roll_up),
                (false, true) => s.save_interim_plan(source, into, selected),
                (true, false) => s.clear_baseline_plan(slot, selected),
                (true, true) => s.clear_interim_plan(into, selected),
            }
        });
    }
}

// ------------------------------------------------------------ the plan side

impl AppState {
    /// The rows a "Selected tasks" choice means, or `None` (with a word in
    /// the status line) when nothing is selected and there is nothing to do.
    fn baseline_rows(&mut self, selected: bool) -> Option<Option<Vec<usize>>> {
        if !selected {
            return Some(None);
        }
        if self.selection.is_empty() {
            self.note("Select the tasks first.");
            return None;
        }
        Some(Some(self.selection.clone()))
    }

    /// Set Baseline with a slot and a scope. Plain Baseline for the whole
    /// plan is the command the ribbon has always run, so it goes through the
    /// same recorded method and replays the same way.
    pub fn save_baseline(&mut self, slot: usize, selected: bool, roll_up: RollUp) {
        if slot == 0 && !selected {
            self.set_baseline();
            return;
        }
        let Some(rows) = self.baseline_rows(selected) else { return };
        self.checkpoint_unscripted();
        let scope = rows.as_deref().map_or(Scope::EntireProject, Scope::Selected);
        baselines::set_baseline(&mut self.project, slot, scope, roll_up);
        if slot == 0 {
            self.show_baseline = true;
        }
        self.note(format!("{} saved", baseline_label(slot)));
    }

    /// Set Interim Plan: copy a start and finish pair into Start1/Finish1 to
    /// Start10/Finish10.
    pub fn save_interim_plan(&mut self, source: InterimSource, into: usize, selected: bool) {
        let Some(rows) = self.baseline_rows(selected) else { return };
        self.checkpoint_unscripted();
        let scope = rows.as_deref().map_or(Scope::EntireProject, Scope::Selected);
        baselines::set_interim(&mut self.project, source, into, scope);
        self.note(format!("{} saved", interim_label(into)));
    }

    pub fn clear_baseline_plan(&mut self, slot: usize, selected: bool) {
        if slot == 0 && !selected {
            self.clear_baseline();
            return;
        }
        let Some(rows) = self.baseline_rows(selected) else { return };
        self.checkpoint_unscripted();
        let scope = rows.as_deref().map_or(Scope::EntireProject, Scope::Selected);
        baselines::clear_baseline(&mut self.project, slot, scope);
        if slot == 0 && !self.project.has_baseline() {
            self.show_baseline = false;
        }
        self.note(format!("{} cleared", baseline_label(slot)));
    }

    pub fn clear_interim_plan(&mut self, slot: usize, selected: bool) {
        let Some(rows) = self.baseline_rows(selected) else { return };
        self.checkpoint_unscripted();
        let scope = rows.as_deref().map_or(Scope::EntireProject, Scope::Selected);
        baselines::clear_interim(&mut self.project, slot, scope);
        self.note(format!("{} cleared", interim_label(slot)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> AppState {
        let mut state = AppState::new();
        state.project.tasks.clear();
        state.project.links.clear();
        for name in ["One", "Two", "Three"] {
            state.project.push_task(name, aop_core::MINUTES_PER_DAY);
        }
        state.reschedule();
        state
    }

    #[test]
    fn a_numbered_baseline_of_selected_tasks_is_one_undoable_step() {
        let mut state = plan();
        state.selection = vec![1];
        state.save_baseline(3, true, RollUp::default());
        assert!(state.project.tasks[1].baselines[3].is_some());
        assert!(state.project.tasks[0].baselines[3].is_none(), "only the selection");
        state.undo();
        assert!(state.project.tasks[1].baselines[3].is_none());
    }

    #[test]
    fn selected_tasks_with_nothing_selected_changes_nothing() {
        let mut state = plan();
        state.selection.clear();
        assert!(!state.can_undo());
        state.save_baseline(2, true, RollUp::default());
        assert!(!state.can_undo(), "no empty undo step");
        assert!(state.project.tasks.iter().all(|t| t.baselines[2].is_none()));
    }

    #[test]
    fn an_interim_plan_is_copied_and_cleared() {
        let mut state = plan();
        state.save_interim_plan(InterimSource::Current, 4, false);
        assert!(state.project.tasks.iter().all(|t| t.interims[4].is_some()));
        state.clear_interim_plan(4, false);
        assert!(state.project.tasks.iter().all(|t| t.interims[4].is_none()));
    }

    #[test]
    fn the_copy_picker_reads_back_what_it_offers() {
        assert_eq!(source_of("current"), InterimSource::Current);
        assert_eq!(source_of("baseline:7"), InterimSource::Baseline(7));
        assert_eq!(source_of("interim:2"), InterimSource::Interim(2));
    }
}

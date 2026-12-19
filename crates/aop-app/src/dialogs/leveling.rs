//! Resource Leveling and Clear Leveling, as Project lays them out.
//!
//! The options are kept on `AppState.leveling` rather than in the plan, as
//! they were before: they say how the next run behaves, and the ribbon's
//! Level buttons read them too.

use aop_core::availability::LevelBasis;
use aop_core::leveling::{LevelOrder, LevelScope};

use super::*;

/// The Resource Leveling dialog's choices, applied on OK or Level All.
pub(super) struct LevelForm {
    pub basis: LevelBasis,
    pub clear_first: bool,
    /// "Level From ... To" rather than "Level entire project".
    pub ranged: bool,
    pub from: Entity<TextInput>,
    pub to: Entity<TextInput>,
    pub order: LevelOrder,
    pub only_within_slack: bool,
    pub adjust_assignments: bool,
    pub split_remaining: bool,
    pub level_manual: bool,
    pub level_proposed: bool,
}

/// Project's names for the overallocation basis, finest first.
const BASES: [(LevelBasis, &str, &str); 5] = [
    (LevelBasis::Minute, "minute", "Minute by Minute"),
    (LevelBasis::Hour, "hour", "Hour by Hour"),
    (LevelBasis::Day, "day", "Day by Day"),
    (LevelBasis::Week, "week", "Week by Week"),
    (LevelBasis::Month, "month", "Month by Month"),
];

impl DialogHost {
    pub(super) fn level_form(&mut self, cx: &mut Context<Self>) -> Form {
        let (current, start, finish) = {
            let s = self.shared.state.read(cx);
            let finish = s.report.as_ref().map(|r| r.finish).unwrap_or(s.project.start_date);
            (s.leveling.clone(), s.project.start_date, finish)
        };
        let day = |d: chrono::NaiveDateTime| d.format("%Y-%m-%d").to_string();
        Form::Level(Box::new(LevelForm {
            basis: current.basis,
            clear_first: current.clear_first,
            ranged: current.from.is_some() || current.to.is_some(),
            from: self.input("YYYY-MM-DD", day(current.from.unwrap_or(start)), cx),
            // Stored as the instant after the last day, shown as that day.
            to: self.input(
                "YYYY-MM-DD",
                day(current.to.map(|t| t - chrono::Duration::days(1)).unwrap_or(finish)),
                cx,
            ),
            order: current.order,
            only_within_slack: current.only_within_slack,
            adjust_assignments: current.adjust_assignments,
            split_remaining: current.split_remaining,
            level_manual: current.level_manual,
            level_proposed: current.level_proposed,
        }))
    }

    pub(super) fn leveling_options(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Level(f) = form else { return self.message_box("Resource Leveling", "", cx) };
        let c = *cx.colours();
        let basis = BASES.iter().find(|(b, ..)| *b == f.basis).map_or("day", |(_, value, _)| value);

        let toggle = |id: &'static str, label: &'static str, on: bool, flip: fn(&mut LevelForm), cx: &mut Context<Self>| {
            opt_check(
                id,
                label,
                on,
                Self::on_toggle(cx, move |form| {
                    if let Form::Level(f) = form {
                        flip(f);
                    }
                }),
                cx,
            )
        };

        let body = div()
            .min_h(px(300.0))
            .child(sub("Leveling calculations", c))
            .child(
                form_row("Look for overallocations on a", c)
                    .child(
                        div().w(px(170.0)).child(
                            Select::new(
                                "level-basis",
                                basis,
                                BASES.iter().map(|(_, value, label)| Choice::new(*value, *label)).collect(),
                            )
                            .on_change(Self::on_pick(cx, |form, picked, _| {
                                if let Form::Level(f) = form
                                    && let Some((b, ..)) = BASES.iter().find(|(_, value, _)| *value == picked)
                                {
                                    f.basis = *b;
                                }
                            })),
                        ),
                    )
                    .child(unit("basis".into(), c)),
            )
            .child(toggle("level-clear-first", "Clear leveling values before leveling", f.clear_first, |f| {
                f.clear_first = !f.clear_first
            }, cx))
            .child(sep(c))
            .child(sub("Leveling range", c))
            .child(radio(
                "level-entire",
                "Level entire project",
                !f.ranged,
                Self::on_toggle(cx, |form| {
                    if let Form::Level(f) = form {
                        f.ranged = false;
                    }
                }),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(radio(
                        "level-ranged",
                        "Level",
                        f.ranged,
                        Self::on_toggle(cx, |form| {
                            if let Form::Level(f) = form {
                                f.ranged = true;
                            }
                        }),
                        cx,
                    ))
                    .child(inline_label("From", c))
                    .child(div().w(px(110.0)).when(!f.ranged, |d| d.opacity(0.5)).child(f.from.clone()))
                    .child(inline_label("To", c))
                    .child(div().w(px(110.0)).when(!f.ranged, |d| d.opacity(0.5)).child(f.to.clone())),
            )
            .child(sep(c))
            .child(sub("Resolving overallocations", c))
            .child(
                form_row("Leveling order", c).child(
                    div().w(px(200.0)).child(
                        Select::new(
                            "level-order",
                            match f.order {
                                LevelOrder::IdOnly => "id",
                                LevelOrder::PriorityFirst => "priority",
                                LevelOrder::Standard => "standard",
                            },
                            vec![
                                Choice::new("id", "ID Only"),
                                Choice::new("standard", "Standard"),
                                Choice::new("priority", "Priority, Standard"),
                            ],
                        )
                        .on_change(Self::on_pick(cx, |form, picked, _| {
                            if let Form::Level(f) = form {
                                f.order = match picked {
                                    "id" => LevelOrder::IdOnly,
                                    "priority" => LevelOrder::PriorityFirst,
                                    _ => LevelOrder::Standard,
                                };
                            }
                        })),
                    ),
                ),
            )
            .child(toggle("level-slack", "Level only within available slack", f.only_within_slack, |f| {
                f.only_within_slack = !f.only_within_slack
            }, cx))
            .child(toggle(
                "level-assignments",
                "Leveling can adjust individual assignments on a task",
                f.adjust_assignments,
                |f| f.adjust_assignments = !f.adjust_assignments,
                cx,
            ))
            .child(toggle(
                "level-splits",
                "Leveling can create splits in remaining work",
                f.split_remaining,
                |f| f.split_remaining = !f.split_remaining,
                cx,
            ))
            .child(toggle("level-manual", "Level manually scheduled tasks", f.level_manual, |f| {
                f.level_manual = !f.level_manual
            }, cx))
            .child(toggle(
                "level-proposed",
                "Level resources with the proposed booking type",
                f.level_proposed,
                |f| f.level_proposed = !f.level_proposed,
                cx,
            ))
            .child(hint(
                "Standard moves the task with the most slack first, so the tasks holding up the finish stay put. \
                 ID Only moves whichever comes later in the plan. Priority, Standard lets the higher Priority keep \
                 its dates; a task at priority 1000 is never moved.",
                c,
            ));

        let state = self.state();
        Shape::new("Resource Leveling", 560.0, body)
            .foot(Button::new("level-clear", "Clear Leveling...").on_click(move |_, _, cx| {
                state.edit(cx, |s| s.dialog = Some(Dialog::ClearLeveling))
            }))
            .spacer()
            .foot(
                Button::new("level-all", "Level All")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_leveling(true, cx))),
            )
            .foot(
                Button::new("level-ok", "OK")
                    .primary()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_leveling(false, cx))),
            )
            .foot(self.cancel_button(cx))
    }

    pub(super) fn apply_leveling(&mut self, level_now: bool, cx: &mut Context<Self>) {
        let Some((_, Form::Level(f))) = &self.open else { return };
        let (from, to) = if f.ranged {
            let from = parse_date(f.from.read(cx).text());
            let to = parse_date(f.to.read(cx).text());
            if from.is_none() || to.is_none() {
                self.shared.state.edit(cx, |s| s.note("Those dates could not be read. Use YYYY-MM-DD."));
                return;
            }
            // "To" names a day, and the whole of that day is in range.
            (from, to.map(|d| d + chrono::Duration::days(1)))
        } else {
            (None, None)
        };
        let chosen = (
            f.basis,
            f.clear_first,
            f.order,
            f.only_within_slack,
            f.adjust_assignments,
            f.split_remaining,
            f.level_manual,
            f.level_proposed,
        );
        self.shared.state.edit(cx, |writer| {
            let options = &mut writer.leveling;
            (
                options.basis,
                options.clear_first,
                options.order,
                options.only_within_slack,
                options.adjust_assignments,
                options.split_remaining,
                options.level_manual,
                options.level_proposed,
            ) = chosen;
            options.from = from;
            options.to = to;
            writer.dialog = None;
            if level_now {
                writer.level(LevelScope::EntireProject);
            } else {
                writer.note("Leveling options saved.");
            }
        });
    }

    // ------------------------------------------------------ clear leveling

    pub(super) fn clear_leveling_dialog(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::ClearLevel { selected } = form else { return self.message_box("Clear Leveling", "", cx) };
        let c = *cx.colours();
        let has_selection = !self.shared.state.read(cx).selection.is_empty();
        let body = div()
            .child(sub("Clear leveling for:", c))
            .child(radio(
                "clear-level-entire",
                "Entire project",
                !*selected,
                Self::on_toggle(cx, |form| {
                    if let Form::ClearLevel { selected } = form {
                        *selected = false;
                    }
                }),
                cx,
            ))
            .child(radio(
                "clear-level-selected",
                "Selected tasks",
                *selected,
                Self::on_toggle(cx, |form| {
                    if let Form::ClearLevel { selected } = form {
                        *selected = true;
                    }
                }),
                cx,
            ))
            .when(*selected && !has_selection, |d| d.child(hint("Nothing is selected, so this would clear nothing.", c)));
        Shape::new("Clear Leveling", 360.0, body).foot(self.cancel_button(cx)).foot(
            Button::new("clear-level-ok", "OK")
                .primary()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_clear_leveling(cx))),
        )
    }

    pub(super) fn apply_clear_leveling(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::ClearLevel { selected })) = &self.open else { return };
        let selected = *selected;
        self.shared.state.edit(cx, |s| {
            s.dialog = None;
            if selected {
                let rows = s.selection.clone();
                s.clear_leveling_rows(&rows);
            } else {
                s.clear_leveling();
            }
        });
    }
}

impl AppState {
    /// Clear Leveling for the selected tasks only: each one goes back to
    /// what it was before levelling touched it, and the rest keep their
    /// delays.
    pub fn clear_leveling_rows(&mut self, rows: &[usize]) {
        if rows.is_empty() {
            self.note("Select the tasks to clear first.");
            return;
        }
        self.checkpoint_unscripted();
        let cleared = aop_core::leveling::clear_leveling_rows(&mut self.project, rows);
        self.reschedule();
        self.note(if cleared == 0 {
            "No leveling delays to clear on those tasks.".to_string()
        } else {
            format!("Cleared leveling on {cleared} task{}.", if cleared == 1 { "" } else { "s" })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_nothing_selected_takes_no_undo_step() {
        let mut state = AppState::new();
        state.clear_leveling_rows(&[]);
        assert!(!state.can_undo());
    }

    #[test]
    fn clearing_selected_rows_is_undoable() {
        let mut state = AppState::new();
        state.project.tasks.clear();
        state.project.push_task("Only", aop_core::MINUTES_PER_DAY);
        state.reschedule();
        state.clear_leveling_rows(&[0]);
        assert!(state.can_undo());
        assert!(state.status.starts_with("No leveling delays"));
    }

    #[test]
    fn every_basis_has_a_picker_entry() {
        for basis in [LevelBasis::Minute, LevelBasis::Hour, LevelBasis::Day, LevelBasis::Week, LevelBasis::Month] {
            assert!(BASES.iter().any(|(b, ..)| *b == basis));
        }
    }
}

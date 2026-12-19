//! Best Practice Analyzer: the plan checked against the rules of good
//! scheduling practice (`aop_core::best_practice`), each finding a row the
//! planner can go to.

use gpui::{Context, Entity, FocusHandle, SharedString, Window, div, prelude::*, px};

use aop_core::best_practice::{Finding, Rule, Target, analyze};

use crate::controls::Button;
use crate::extra_dialogs::{frame, note, take_focus};
use crate::state::{AppState, ViewKind};
use crate::theme::{ActiveTheme, text};
use crate::workspace::Shared;

impl AppState {
    /// Show what a finding is about: its task selected on a Gantt view, or
    /// its resource on the Resource Sheet.
    pub fn go_to_finding(&mut self, target: Target) {
        match target {
            Target::Task(row) if row < self.project.tasks.len() => {
                if !self.view.has_chart() {
                    self.view = ViewKind::GanttChart;
                }
                self.select(row);
            }
            Target::Resource(position) if position < self.project.resources.len() => {
                self.view = ViewKind::ResourceSheet;
                self.selected_resource = Some(position);
            }
            _ => {}
        }
    }
}

pub struct BestPracticeDialog {
    shared: Shared,
    focus: FocusHandle,
    findings: Vec<Finding>,
}

impl BestPracticeDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let findings = analyze(&shared.state.read(cx).project);
        Self { shared: shared.clone(), focus, findings }
    }
}

impl Render for BestPracticeDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let state: Entity<AppState> = self.shared.state.clone();
        let mut list = div().id("bpa-list").flex().flex_col().max_h(px(420.0)).overflow_y_scroll();
        let mut count = 0usize;
        for rule in Rule::ALL {
            let hits: Vec<&Finding> = self.findings.iter().filter(|f| f.rule == rule).collect();
            if hits.is_empty() {
                continue;
            }
            list = list.child(
                div()
                    .mt(px(if count == 0 { 0.0 } else { 10.0 }))
                    .flex()
                    .gap(px(6.0))
                    .child(div().text_size(px(text::BODY)).font_weight(gpui::FontWeight::SEMIBOLD).child(rule.title()))
                    .child(div().text_size(px(text::SMALL)).text_color(c.ink_faint).child(format!(
                        "{} · {}",
                        rule.severity().label(),
                        hits.len()
                    ))),
            );
            list = list.child(div().text_size(px(text::SMALL)).text_color(c.ink_faint).mb(px(3.0)).child(rule.why()));
            for finding in hits {
                count += 1;
                let target = finding.target;
                let go = state.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("bpa-{count}")))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(3.0))
                        .cursor_pointer()
                        .text_size(px(text::BODY))
                        .hover(|d| d.bg(c.accent_dim))
                        .on_click(move |_, _, cx| go.update(cx, |s, cx| {
                            s.go_to_finding(target);
                            cx.notify();
                        }))
                        .child(finding.detail.clone()),
                );
            }
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(note(
                if count == 0 {
                    "No findings: the plan follows every rule this checks.".to_string()
                } else {
                    format!("{count} finding{}. Click one to go to it.", if count == 1 { "" } else { "s" })
                },
                false,
                cx,
            ))
            .child(list);
        let foot = vec![
            Button::new("bpa-again", "Analyze Again")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.findings = analyze(&this.shared.state.read(cx).project);
                    cx.notify();
                }))
                .into_any_element(),
            Button::new("bpa-close", "Close")
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.shared.state.update(cx, |s, cx| {
                    s.dialog = None;
                    cx.notify();
                })))
                .into_any_element(),
        ];
        frame("Best Practice Analyzer", 620.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finding_takes_the_window_to_its_row() {
        let mut state = AppState::new();
        state.append_task("One");
        state.append_task("Two");
        state.view = ViewKind::ResourceSheet;
        state.go_to_finding(Target::Task(1));
        assert!(state.view.has_chart(), "a task finding shows on a Gantt view");
        assert_eq!(state.primary(), Some(1));
        state.go_to_finding(Target::Task(99));
        assert_eq!(state.primary(), Some(1), "a row that is gone changes nothing");
    }
}

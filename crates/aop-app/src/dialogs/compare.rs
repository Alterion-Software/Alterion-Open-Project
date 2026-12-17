//! Compare Projects: two versions of a plan and what changed between them,
//! over `aop_core::compare`.
//!
//! Owned by the reports work (Package 7 in `docs/MSP-PARITY.md`).
//!
//! Project's Compare Projects asks for the previous version of a plan and
//! compares the current one with it, matching tasks and resources by their
//! unique IDs, and writes a comparison report: every row with its current
//! and previous value and the difference, and a legend saying which rows are
//! only in one version and which differ. `aop_core::reports::compare_projects`
//! works that report out; this dialog picks the two files and draws it.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{Context, Entity, FocusHandle, Focusable, Hsla, Window, div, prelude::*, px};

use aop_core::reports::{ProjectComparison, Standing, TaskComparison, TaskFigures, compare_projects};
use aop_core::{Project, format_duration};

use crate::controls::{Button, Checkbox, Choice, Select, TextInput};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::reporting::{money, work};
use crate::state::{Edit, format_date};
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::Shared;

/// Which rows the report lists: Project's Show and Filter choices on the
/// Compare Projects tab, in one list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Show {
    AllItems,
    Differences,
    OnlyCurrent,
    OnlyPrevious,
    Changed,
}

impl Show {
    const ALL: [Show; 5] = [Show::AllItems, Show::Differences, Show::OnlyCurrent, Show::OnlyPrevious, Show::Changed];

    fn label(self) -> &'static str {
        match self {
            Show::AllItems => "All items",
            Show::Differences => "All differences",
            Show::OnlyCurrent => "Items only in the current version",
            Show::OnlyPrevious => "Items only in the previous version",
            Show::Changed => "Items in both that differ",
        }
    }

    fn keeps(self, standing: Standing) -> bool {
        match self {
            Show::AllItems => true,
            Show::Differences => standing != Standing::Same,
            Show::OnlyCurrent => standing == Standing::Added,
            Show::OnlyPrevious => standing == Standing::Removed,
            Show::Changed => standing == Standing::Changed,
        }
    }
}

/// The field whose Current, Previous and Diff columns the task table shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Measure {
    Start,
    Finish,
    Duration,
    Work,
    Cost,
}

impl Measure {
    const ALL: [Measure; 5] = [Measure::Start, Measure::Finish, Measure::Duration, Measure::Work, Measure::Cost];

    fn label(self) -> &'static str {
        match self {
            Measure::Start => "Start",
            Measure::Finish => "Finish",
            Measure::Duration => "Duration",
            Measure::Work => "Work",
            Measure::Cost => "Cost",
        }
    }

    fn read(self, figures: &TaskFigures, currency: &str) -> String {
        match self {
            Measure::Start => format_date(figures.start),
            Measure::Finish => format_date(figures.finish),
            Measure::Duration => format_duration(figures.duration_minutes),
            Measure::Work => work(figures.work_minutes),
            Measure::Cost => money(currency, figures.cost),
        }
    }

    /// The Diff column: current less previous. Start and Finish differ by
    /// working time, as Project's Start and Finish Diff fields do.
    fn diff(self, row: &TaskComparison, currency: &str) -> String {
        let text = match self {
            Measure::Start => row.start_diff_minutes.map(format_duration),
            Measure::Finish => row.finish_diff_minutes.map(format_duration),
            Measure::Duration => row.duration_diff_minutes.map(format_duration),
            Measure::Work => row.work_diff_minutes.map(work),
            Measure::Cost => row.cost_diff.map(|d| money(currency, d)),
        };
        text.unwrap_or_default()
    }
}

/// A comparison shows at most this many task rows: the dialog draws every
/// row it lists, and Show narrows a long one down.
const MAX_ROWS: usize = 500;

/// Compare Projects.
pub struct CompareProjectsDialog {
    shared: Shared,
    focus: FocusHandle,
    previous: Entity<TextInput>,
    /// Empty compares against the plan that is open.
    current: Entity<TextInput>,
    show: Show,
    measure: Measure,
    resources: bool,
    working: bool,
    outcome: Option<Result<Rc<ProjectComparison>, String>>,
}

impl CompareProjectsDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let previous = cx.new(|cx| TextInput::new("Path to the previous version", cx));
        let current = cx.new(|cx| TextInput::new("Empty: the plan that is open", cx));
        let focus = previous.read(cx).focus_handle(cx);
        take_focus(&focus, window, cx);
        Self {
            shared: shared.clone(),
            focus,
            previous,
            current,
            show: Show::Differences,
            measure: Measure::Finish,
            resources: true,
            working: false,
            outcome: None,
        }
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        let previous = self.previous.read(cx).text().trim().to_string();
        let current = self.current.read(cx).text().trim().to_string();
        if previous.is_empty() {
            self.outcome = Some(Err("Name the previous version of the plan to compare with.".into()));
            cx.notify();
            return;
        }
        // The open plan is copied now, on this thread, so what is compared is
        // what is on screen when Compare was pressed.
        let open: Option<Project> = current.is_empty().then(|| self.shared.state.read(cx).project.clone());
        self.working = true;
        self.outcome = None;
        cx.notify();
        let dialog = cx.entity().downgrade();
        crate::cloud::off_thread(
            cx,
            move || compare_files(&PathBuf::from(previous), open.ok_or(current)),
            move |outcome, cx| {
                let _ = dialog.update(cx, |this, cx| {
                    this.working = false;
                    this.outcome = Some(match outcome {
                        Some(Ok(report)) => Ok(Rc::new(report)),
                        Some(Err(problem)) => Err(problem),
                        None => Err("The comparison stopped unexpectedly.".into()),
                    });
                    cx.notify();
                });
            },
        );
    }

    fn report(&self, report: &ProjectComparison, cx: &mut Context<Self>) -> gpui::Div {
        let c = *cx.colours();
        let currency = self.shared.state.read(cx).project.currency_symbol.clone();
        let rows: Vec<&TaskComparison> = report.tasks.iter().filter(|t| self.show.keeps(t.standing)).collect();
        let heading = |text: String| div().mt(px(10.0)).mb(px(4.0)).font_weight(gpui::FontWeight::SEMIBOLD).child(text);

        let versions = div()
            .flex()
            .gap(px(18.0))
            .text_size(px(11.0))
            .text_color(c.ink_soft)
            .child(div().flex_1().min_w_0().child(format!(
                "Previous: {}, finishing {}, costing {}.",
                report.previous_name,
                format_date(report.previous_finish),
                money(&currency, report.previous_cost)
            )))
            .child(div().flex_1().min_w_0().child(format!(
                "Current: {}, finishing {}, costing {}.",
                report.current_name,
                format_date(report.current_finish),
                money(&currency, report.current_cost)
            )));
        let key = div().flex().flex_wrap().gap(px(14.0)).text_size(px(11.0)).text_color(c.ink_soft).children(
            [Standing::Added, Standing::Removed, Standing::Changed, Standing::Same].into_iter().map(|standing| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(10.0)).h(px(10.0)).rounded(px(2.0)).bg(colour(standing, c)))
                    .child(standing.label())
            }),
        );

        let measure = self.measure;
        let head = table_row(
            [
                "ID".to_string(),
                "Name".to_string(),
                format!("{}: Current", measure.label()),
                format!("{}: Previous", measure.label()),
                format!("{}: Diff", measure.label()),
                "Changes".to_string(),
            ],
            None,
            true,
            c,
        );
        let body = rows.iter().take(MAX_ROWS).map(|row| {
            let indent = row.current.or(row.previous).map_or(0, |f| f.outline_level);
            let name = match &row.previous_name {
                Some(old) if *old != row.name => format!("{} (was {old})", row.name),
                _ => row.name.clone(),
            };
            table_row(
                [
                    row.id.to_string(),
                    format!("{}{name}", "  ".repeat(usize::from(indent))),
                    row.current.map(|f| measure.read(&f, &currency)).unwrap_or_default(),
                    row.previous.map(|f| measure.read(&f, &currency)).unwrap_or_default(),
                    measure.diff(row, &currency),
                    if row.authored_changes > 0 { row.authored_changes.to_string() } else { String::new() },
                ],
                Some(colour(row.standing, c)),
                false,
                c,
            )
        });
        let mut out = div()
            .flex()
            .flex_col()
            .child(versions)
            .child(note(report.summary.clone(), false, cx))
            .child(div().mt(px(6.0)).child(key))
            .child(heading(format!("Tasks ({} of {})", rows.len(), report.tasks.len())))
            .child(head)
            .children(body);
        if rows.len() > MAX_ROWS {
            out = out.child(note(
                format!("Showing the first {MAX_ROWS} of {} rows. Pick fewer under Show.", rows.len()),
                false,
                cx,
            ));
        }
        if self.resources {
            let resources: Vec<_> = report.resources.iter().filter(|r| self.show.keeps(r.standing)).collect();
            out = out
                .child(heading(format!("Resources ({} of {})", resources.len(), report.resources.len())))
                .child(table_row(
                    [
                        "ID".to_string(),
                        "Name".to_string(),
                        "Work: Current".to_string(),
                        "Work: Previous".to_string(),
                        "Cost: Current".to_string(),
                        "Cost: Previous".to_string(),
                    ],
                    None,
                    true,
                    c,
                ))
                .children(resources.into_iter().take(MAX_ROWS).map(|r| {
                    table_row(
                        [
                            r.id.to_string(),
                            r.name.clone(),
                            r.current.map(|f| work(f.work)).unwrap_or_default(),
                            r.previous.map(|f| work(f.work)).unwrap_or_default(),
                            r.current.map(|f| money(&currency, f.cost)).unwrap_or_default(),
                            r.previous.map(|f| money(&currency, f.cost)).unwrap_or_default(),
                        ],
                        Some(colour(r.standing, c)),
                        false,
                        c,
                    )
                }));
        }
        out
    }
}

/// Open both versions and compare them. Runs on a worker. `current` is the
/// open plan, or the path of a file to open in its place.
fn compare_files(previous: &std::path::Path, current: Result<Project, String>) -> Result<ProjectComparison, String> {
    let open = |path: &std::path::Path| {
        aop_core::persist::open_any(path).map_err(|e| format!("Could not open {}: {e}", path.display()))
    };
    let previous = open(previous)?;
    let current = match current {
        Ok(project) => project,
        Err(path) => open(std::path::Path::new(&path))?,
    };
    Ok(compare_projects(&previous, &current))
}

/// The legend colour of a row.
fn colour(standing: Standing, c: Colours) -> Hsla {
    match standing {
        Standing::Added => c.bar_progress,
        Standing::Removed => c.danger,
        Standing::Changed => c.warn,
        Standing::Same => c.ink_faint,
    }
}

/// One line of a comparison table: the legend swatch, then six cells.
fn table_row(cells: [String; 6], swatch: Option<Hsla>, head: bool, c: Colours) -> gpui::Div {
    const WIDTHS: [f32; 6] = [50.0, 0.0, 130.0, 130.0, 110.0, 70.0];
    div()
        .flex()
        .items_center()
        .min_h(px(24.0))
        .border_b_1()
        .border_color(if head { c.line } else { c.line_soft })
        .text_size(px(if head { 10.0 } else { 11.5 }))
        .text_color(if head { c.ink_faint } else { c.ink })
        .child(div().w(px(6.0)).h(px(16.0)).mr(px(6.0)).flex_none().when_some(swatch, |d, colour| d.bg(colour)))
        .children(cells.into_iter().zip(WIDTHS).map(|(text, width)| {
            let cell = div().px(px(6.0)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(text);
            if width == 0.0 { cell.flex_1().min_w_0() } else { cell.w(px(width)).flex_none() }
        }))
}

impl Render for CompareProjectsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();

        // The recent files fill the previous version in, since that is the
        // version a planner most often means: the copy saved last week.
        let recent: Vec<Choice> = std::iter::once(Choice::new("", "Recent plans..."))
            .chain(state.read(cx).recent.iter().map(|r| Choice::new(r.path.display().to_string(), r.name.clone())))
            .collect();
        let previous = self.previous.clone();
        let picker = Select::new("cmp-recent", "", recent).width(200.0).on_change(move |value, _, cx| {
            if !value.is_empty() {
                let value = value.to_string();
                previous.update(cx, |input, cx| input.set_text(value, cx));
            }
        });
        let open_name = state
            .read(cx)
            .file_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| state.read(cx).project.name.clone());

        let on = this.clone();
        let show = Select::new(
            "cmp-show",
            Show::ALL.iter().position(|s| *s == self.show).unwrap_or(0).to_string(),
            Show::ALL.iter().enumerate().map(|(i, s)| Choice::new(i.to_string(), s.label())).collect(),
        )
        .width(260.0)
        .on_change(move |value, _, cx| {
            if let Some(&show) = value.parse::<usize>().ok().and_then(|i| Show::ALL.get(i)) {
                let _ = on.update(cx, |this, cx| {
                    this.show = show;
                    cx.notify();
                });
            }
        });
        let on = this.clone();
        let measure = Select::new(
            "cmp-measure",
            Measure::ALL.iter().position(|m| *m == self.measure).unwrap_or(0).to_string(),
            Measure::ALL.iter().enumerate().map(|(i, m)| Choice::new(i.to_string(), m.label())).collect(),
        )
        .width(140.0)
        .on_change(move |value, _, cx| {
            if let Some(&measure) = value.parse::<usize>().ok().and_then(|i| Measure::ALL.get(i)) {
                let _ = on.update(cx, |this, cx| {
                    this.measure = measure;
                    cx.notify();
                });
            }
        });
        let on = this.clone();
        let resources = Checkbox::new("cmp-resources", self.resources).label("Compare resources").on_toggle(move |checked, _, cx| {
            let _ = on.update(cx, |this, cx| {
                this.resources = checked;
                cx.notify();
            });
        });

        let mut body = div()
            .id("cmp-body")
            .flex()
            .flex_col()
            .gap(px(2.0))
            .max_h(px(600.0))
            .overflow_y_scroll()
            .child(labelled(
                "Previous version:",
                130.0,
                div().flex().items_center().gap(px(8.0)).child(div().flex_1().child(self.previous.clone())).child(picker),
                cx,
            ))
            .child(labelled("Current version:", 130.0, self.current.clone(), cx))
            .child(note(format!("Leave the current version empty to compare the plan that is open: {open_name}."), false, cx))
            .child(labelled(
                "Show:",
                130.0,
                div().flex().items_center().gap(px(10.0)).child(show).child(measure).child(resources),
                cx,
            ));
        body = match &self.outcome {
            _ if self.working => body.child(note("Comparing...", false, cx)),
            None => body.child(note(
                "Tasks and resources are matched by their unique IDs, so a renamed or moved task is still the same task.",
                false,
                cx,
            )),
            Some(Err(problem)) => body.child(note(problem.clone(), true, cx)),
            Some(Ok(report)) => {
                let report = report.clone();
                body.child(self.report(&report, cx))
            }
        };

        let closing = state.clone();
        let foot = vec![
            Button::new("cmp-run", "Compare")
                .primary()
                .disabled(self.working)
                .on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.compare(cx)))
                .into_any_element(),
            Button::new("dlg-close", "Close")
                .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
                .into_any_element(),
        ];
        frame("Compare Projects", 980.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_keeps_the_rows_project_s_filters_keep() {
        assert!(Show::AllItems.keeps(Standing::Same));
        assert!(!Show::Differences.keeps(Standing::Same));
        assert!(Show::Differences.keeps(Standing::Removed));
        assert!(Show::OnlyCurrent.keeps(Standing::Added));
        assert!(!Show::OnlyCurrent.keeps(Standing::Removed));
        assert!(Show::Changed.keeps(Standing::Changed));
    }

    #[test]
    fn a_missing_previous_version_is_reported_not_compared() {
        let problem = compare_files(std::path::Path::new("/nowhere/at/all.aprj"), Ok(crate::state::AppState::new().project))
            .unwrap_err();
        assert!(problem.starts_with("Could not open"), "{problem}");
    }
}

//! Three-point estimates and what is worked out from them: the PERT Entry
//! Sheet, the PERT Weights dialog and Calculate PERT, as Project 2003's PERT
//! Analysis toolbar had them, and a Schedule Risk dialog that runs a Monte
//! Carlo simulation over the same estimates.
//!
//! The estimates are kept where Project kept them, in Duration1 (optimistic),
//! Duration2 (expected) and Duration3 (pessimistic), so they are saved with
//! the plan, survive an export to Project's XML, and are read back from a
//! plan that came from Project 2003's toolbar.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use web_time::Instant;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, SharedString,
    Subscription, UniformListScrollHandle, Window, div, prelude::*, px,
};

use aop_core::custom::{CustomKind, Slot};
use aop_core::pert::{PertAnalysis, PertEstimates, PertWeights, ThreePoint, pert_analysis};
use aop_core::risk::{Distribution, RiskError, RiskMethod, RiskResult, RiskSettings, Watch, simulate};
use aop_core::{format_duration, parse_duration};

use crate::controls::{Button, Choice, Select, TextInput};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::state::{AppState, Dialog, Edit, format_date};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

// ------------------------------------------------------------ state glue

/// Duration1, Duration2 and Duration3: optimistic, expected, pessimistic.
fn slots() -> [Slot; 3] {
    [1, 2, 3].map(|n| Slot::new(CustomKind::Duration, n))
}

impl AppState {
    /// Every task's three-point estimate, read from Duration1 to Duration3.
    pub fn pert_estimates(&self) -> PertEstimates {
        PertEstimates::from_custom_fields(&self.project)
    }

    /// Set or clear one task's estimate, as one undoable step.
    pub fn set_pert_estimate(&mut self, index: usize, estimate: Option<ThreePoint>) {
        let Some(task) = self.project.tasks.get(index) else {
            return;
        };
        let (id, name) = (task.id, task.name.clone());
        self.checkpoint_unscripted();
        match estimate {
            Some(estimate) => {
                let mut one = PertEstimates::new();
                one.set(id, estimate);
                one.write_custom_fields(&mut self.project);
                self.status = format!("PERT estimate set for \"{name}\"");
            }
            None => {
                for slot in slots() {
                    self.project.set_custom_value(index, slot, "");
                }
                self.status = format!("PERT estimate cleared for \"{name}\"");
            }
        }
        self.reschedule();
    }

    pub fn set_pert_weights(&mut self, weights: PertWeights) {
        self.pert_weights = weights;
        self.status = format!(
            "PERT weights {}-{}-{}",
            weights.optimistic, weights.most_likely, weights.pessimistic
        );
    }

    /// Calculate PERT: every estimated task's duration becomes its weighted
    /// mean, then the plan is scheduled again.
    pub fn calculate_pert(&mut self) {
        let estimates = self.pert_estimates();
        if estimates.is_empty() {
            self.status = "No task has three-point estimates yet. Enter them on the PERT Entry Sheet.".into();
            return;
        }
        self.checkpoint_unscripted();
        let changed = estimates.apply_expected(&mut self.project, &self.pert_weights);
        self.reschedule();
        self.status = format!(
            "Calculate PERT: {changed} duration{} set from {} estimate{}",
            if changed == 1 { "" } else { "s" },
            estimates.len(),
            if estimates.len() == 1 { "" } else { "s" }
        );
    }
}

/// Read three typed durations into an estimate, or say what is wrong.
pub fn read_estimate(optimistic: &str, expected: &str, pessimistic: &str) -> Result<ThreePoint, String> {
    let read = |label: &str, text: &str| {
        parse_duration(text).map(|(minutes, _)| minutes).ok_or_else(|| format!("{label} is not a duration."))
    };
    let (o, m, p) = (read("Optimistic", optimistic)?, read("Expected", expected)?, read("Pessimistic", pessimistic)?);
    ThreePoint::new(o, m, p).ok_or_else(|| "The durations must run optimistic, expected, pessimistic, shortest first.".to_string())
}

fn input(text: impl Into<String>, cx: &mut App) -> Entity<TextInput> {
    let text = text.into();
    cx.new(|cx| {
        let mut input = TextInput::new("", cx);
        input.set_text(text, cx);
        input
    })
}

fn close_button(state: &Entity<AppState>) -> AnyElement {
    let state = state.clone();
    Button::new("dlg-close", "Close").on_click(move |_, _, cx| state.edit(cx, |s| s.dialog = None)).into_any_element()
}

// ------------------------------------------------------------ PERT Entry

const ENTRY_ROW_H: f32 = 24.0;
const ENTRY_WIDTHS: [f32; 6] = [44.0, 250.0, 90.0, 110.0, 110.0, 110.0];
const ENTRY_TITLES: [&str; 6] = ["ID", "Task Name", "Duration", "Optimistic Dur.", "Expected Dur.", "Pessimistic Dur."];

/// Project's PERT Entry Sheet, as a dialog: the estimated tasks in a sheet,
/// the selected one's three estimates below it.
pub struct PertEntryDialog {
    shared: Shared,
    focus: FocusHandle,
    list: UniformListScrollHandle,
    rows: Rc<Vec<usize>>,
    selected: Option<usize>,
    optimistic: Entity<TextInput>,
    expected: Entity<TextInput>,
    pessimistic: Entity<TextInput>,
    problem: Option<String>,
    analysis: Option<Result<PertAnalysis, String>>,
    analysing: bool,
    _subscriptions: Vec<Subscription>,
}

impl PertEntryDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let rows = {
            let project = &shared.state.read(cx).project;
            Rc::new((0..project.tasks.len()).filter(|&i| !project.is_summary(i)).collect())
        };
        let subscriptions = vec![cx.observe(&shared.state, |this, state, cx| {
            let project = &state.read(cx).project;
            this.rows = Rc::new((0..project.tasks.len()).filter(|&i| !project.is_summary(i)).collect());
            cx.notify();
        })];
        Self {
            shared: shared.clone(),
            focus,
            list: UniformListScrollHandle::new(),
            rows,
            selected: None,
            optimistic: input("", cx),
            expected: input("", cx),
            pessimistic: input("", cx),
            problem: None,
            analysis: None,
            analysing: false,
            _subscriptions: subscriptions,
        }
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = Some(index);
        self.problem = None;
        let (o, m, p) = {
            let s = self.shared.state.read(cx);
            let duration = s.project.tasks.get(index).map_or(0, |t| t.duration_minutes);
            match s.project.tasks.get(index).and_then(|t| s.pert_estimates().get(t.id).copied()) {
                Some(e) => (e.optimistic_minutes, e.most_likely_minutes, e.pessimistic_minutes),
                None => (duration, duration, duration),
            }
        };
        for (input, minutes) in [(&self.optimistic, o), (&self.expected, m), (&self.pessimistic, p)] {
            input.update(cx, |i, cx| i.set_text(format_duration(minutes), cx));
        }
        cx.notify();
    }

    fn set(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            self.problem = Some("Pick a task first.".into());
            cx.notify();
            return;
        };
        let typed = [&self.optimistic, &self.expected, &self.pessimistic].map(|i| i.read(cx).text().to_string());
        match read_estimate(&typed[0], &typed[1], &typed[2]) {
            Ok(estimate) => {
                self.problem = None;
                self.shared.state.edit(cx, |s| s.set_pert_estimate(index, Some(estimate)));
            }
            Err(problem) => self.problem = Some(problem),
        }
        cx.notify();
    }

    /// Schedule the plan on each set of estimates, off the interface thread.
    fn analyse(&mut self, cx: &mut Context<Self>) {
        let (project, estimates, weights) = {
            let s = self.shared.state.read(cx);
            (s.project.clone(), s.pert_estimates(), s.pert_weights)
        };
        self.analysing = true;
        let dialog = cx.entity().downgrade();
        crate::cloud::off_thread(
            cx,
            move || pert_analysis(&project, &estimates, &weights).map_err(|e| e.to_string()),
            move |outcome, cx| {
                let _ = dialog.update(cx, |this, cx| {
                    this.analysing = false;
                    this.analysis = Some(outcome.unwrap_or_else(|| Err("The analysis stopped unexpectedly.".into())));
                    cx.notify();
                });
            },
        );
        cx.notify();
    }
}

impl Focusable for PertEntryDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PertEntryDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let state = self.shared.state.clone();
        let rows = self.rows.clone();
        let selected = self.selected;
        let this = cx.entity().downgrade();
        let estimates = Rc::new(state.read(cx).pert_estimates());
        let total: f32 = ENTRY_WIDTHS.iter().sum();

        let head = div().flex().children(ENTRY_WIDTHS.iter().zip(ENTRY_TITLES).map(|(w, t)| {
            div().w(px(*w)).flex_none().px(px(6.0)).h(px(26.0)).flex().items_center().bg(c.grid_header)
                .border_r_1().border_b_1().border_color(c.grid_line).text_size(px(11.0)).text_color(c.ink_soft).child(t)
        }));
        let sheet_state = state.clone();
        let list = crate::viewport::virtual_rows("pert-entry-rows", rows.len(), move |at, _, cx| {
            let index = rows[at];
            let project = &sheet_state.read(cx).project;
            let task = &project.tasks[index];
            let estimate = estimates.get(task.id);
            let cell = |w: f32, text: String| {
                div().w(px(w)).flex_none().px(px(6.0)).h_full().flex().items_center().border_r_1().border_b_1()
                    .border_color(c.grid_line).overflow_hidden().whitespace_nowrap().text_ellipsis().child(text)
            };
            let shown = |m: Option<i64>| m.map(format_duration).unwrap_or_default();
            let this = this.clone();
            div()
                .id(("pert-row", at))
                .flex()
                .h(px(ENTRY_ROW_H))
                .when(selected == Some(index), |r| r.bg(c.selection))
                .hover(move |s| s.bg(c.hover))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |d, cx| d.select(index, cx));
                })
                .child(cell(ENTRY_WIDTHS[0], (index + 1).to_string()))
                .child(cell(ENTRY_WIDTHS[1], task.name.clone()))
                .child(cell(ENTRY_WIDTHS[2], format_duration(task.duration_minutes)))
                .child(cell(ENTRY_WIDTHS[3], shown(estimate.map(|e| e.optimistic_minutes))))
                .child(cell(ENTRY_WIDTHS[4], shown(estimate.map(|e| e.most_likely_minutes))))
                .child(cell(ENTRY_WIDTHS[5], shown(estimate.map(|e| e.pessimistic_minutes))))
        })
        .track_scroll(&self.list)
        .h(px(300.0));

        let sheet = div()
            .id("pert-sheet")
            .overflow_x_scroll()
            .border_1()
            .border_color(c.line)
            .child(div().w(px(total)).flex().flex_col().child(head).child(list));

        let weights = state.read(cx).pert_weights;
        let set = cx.listener(|this, _, _, cx| this.set(cx));
        let clear_state = state.clone();
        let clear = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            if let Some(index) = selected {
                clear_state.edit(cx, |s| s.set_pert_estimate(index, None));
            }
        };
        let editor = div()
            .mt(px(10.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(labelled("Optimistic", 110.0, self.optimistic.clone(), cx))
            .child(labelled("Expected", 110.0, self.expected.clone(), cx))
            .child(labelled("Pessimistic", 110.0, self.pessimistic.clone(), cx))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(Button::new("pert-set", "Set Estimate").primary().disabled(selected.is_none()).on_click(set))
                    .child(Button::new("pert-clear", "Clear Estimate").disabled(selected.is_none()).on_click(clear)),
            )
            .children(self.problem.clone().map(|p| note(p, true, cx)))
            .child(note(
                format!(
                    "Weights {}-{}-{}. Estimates are kept in Duration1 to Duration3. Calculate PERT sets each estimated task's duration to the weighted mean.",
                    weights.optimistic, weights.most_likely, weights.pessimistic
                ),
                false,
                cx,
            ));

        let analysis = match &self.analysis {
            None if self.analysing => Some(note("Scheduling the three cases...", false, cx).into_any_element()),
            None => None,
            Some(Err(e)) => Some(note(e.clone(), true, cx).into_any_element()),
            Some(Ok(a)) => {
                let line = |label: &str, s: &aop_core::pert::PertSchedule| {
                    labelled(SharedString::from(label.to_string()), 110.0, format!("finishes {} ({})", format_date(s.finish), format_duration(s.duration_minutes)), cx)
                };
                Some(
                    div()
                        .mt(px(10.0))
                        .child(line("Optimistic", &a.optimistic))
                        .child(line("Expected", &a.expected))
                        .child(line("Pessimistic", &a.pessimistic))
                        .child(note(
                            format!("Standard deviation along the expected critical path: {}", format_duration(a.expected_std_dev_minutes.round() as i64)),
                            false,
                            cx,
                        ))
                        .into_any_element(),
                )
            }
        };

        let weights_state = state.clone();
        let calc_state = state.clone();
        let foot = vec![
            Button::new("pert-weights", "PERT Weights...")
                .on_click(move |_, _, cx| weights_state.edit(cx, |s| s.dialog = Some(Dialog::PertWeights)))
                .into_any_element(),
            Button::new("pert-analyse", "Optimistic, Expected, Pessimistic")
                .disabled(self.analysing || estimates_empty(&state, cx))
                .on_click(cx.listener(|this, _, _, cx| this.analyse(cx)))
                .into_any_element(),
            Button::new("pert-calc", "Calculate PERT")
                .primary()
                .on_click(move |_, _, cx| calc_state.edit(cx, |s| s.calculate_pert()))
                .into_any_element(),
            close_button(&state),
        ];
        let body = div()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    this.set(cx);
                    cx.stop_propagation();
                }
            }))
            .child(sheet)
            .child(editor)
            .children(analysis);
        frame("PERT Entry Sheet", 760.0, &self.focus, body, foot, &state, cx)
    }
}

fn estimates_empty(state: &Entity<AppState>, cx: &App) -> bool {
    state.read(cx).pert_estimates().is_empty()
}

// ------------------------------------------------------------ PERT Weights

pub struct PertWeightsDialog {
    shared: Shared,
    focus: FocusHandle,
    optimistic: Entity<TextInput>,
    expected: Entity<TextInput>,
    pessimistic: Entity<TextInput>,
    problem: Option<String>,
}

impl PertWeightsDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let w = shared.state.read(cx).pert_weights;
        Self {
            shared: shared.clone(),
            focus,
            optimistic: input(w.optimistic.to_string(), cx),
            expected: input(w.most_likely.to_string(), cx),
            pessimistic: input(w.pessimistic.to_string(), cx),
            problem: None,
        }
    }

    fn ok(&mut self, cx: &mut Context<Self>) {
        let read = |i: &Entity<TextInput>| i.read(cx).text().trim().parse::<f64>().ok();
        let weights = match (read(&self.optimistic), read(&self.expected), read(&self.pessimistic)) {
            (Some(o), Some(m), Some(p)) => PertWeights::new(o, m, p),
            _ => None,
        };
        match weights {
            // Project insisted the three add up to six, and so does this.
            Some(w) if ((w.optimistic + w.most_likely + w.pessimistic) - 6.0).abs() < 1e-9 => {
                self.shared.state.edit(cx, |s| {
                    s.set_pert_weights(w);
                    s.dialog = Some(Dialog::PertEntry);
                });
            }
            Some(_) => self.problem = Some("The weights must add up to 6.".into()),
            None => self.problem = Some("Each weight must be a number of 0 or more.".into()),
        }
        cx.notify();
    }
}

impl Focusable for PertWeightsDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PertWeightsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let body = div()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    this.ok(cx);
                    cx.stop_propagation();
                }
            }))
            .child(note("Set the weights for the three durations. They must add up to 6.", false, cx).mt(px(0.0)).mb(px(8.0)))
            .child(labelled("Optimistic", 110.0, self.optimistic.clone(), cx))
            .child(labelled("Expected", 110.0, self.expected.clone(), cx))
            .child(labelled("Pessimistic", 110.0, self.pessimistic.clone(), cx))
            .children(self.problem.clone().map(|p| note(p, true, cx)));
        let back = state.clone();
        let foot = vec![
            Button::new("weights-ok", "OK").primary().on_click(cx.listener(|this, _, _, cx| this.ok(cx))).into_any_element(),
            Button::new("weights-cancel", "Cancel")
                .on_click(move |_, _, cx| back.edit(cx, |s| s.dialog = Some(Dialog::PertEntry)))
                .into_any_element(),
        ];
        frame("PERT Weights", 360.0, &self.focus, body, foot, &state, cx)
    }
}

// ------------------------------------------------------------ Schedule Risk

/// The most iterations the dialog will run. Far past where the percentiles
/// stop moving, and a bound on how long a mistyped extra zero can take.
const MAX_ITERATIONS: u32 = 100_000;

pub struct RiskDialog {
    shared: Shared,
    focus: FocusHandle,
    iterations: Entity<TextInput>,
    seed: Entity<TextInput>,
    distribution: Distribution,
    method: RiskMethod,
    /// Bumped for every run started or cancelled; an answer carrying an
    /// older number is dropped.
    run: u64,
    started: Option<Instant>,
    /// The run under way, while there is one: what it was asked for, how
    /// many iterations the worker has finished, and the flag that stops it.
    running: Option<Running>,
    result: Option<Rc<RiskResult>>,
    problem: Option<String>,
}

/// What the dialog shares with the worker thread. Atomics rather than a
/// channel, because the worker only ever writes the latest count and the
/// dialog only ever wants the latest count, on its own redraw timer.
struct Running {
    total: u32,
    done: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
}

impl RiskDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let defaults = RiskSettings::default();
        Self {
            shared: shared.clone(),
            focus,
            iterations: input(defaults.iterations.to_string(), cx),
            seed: input(defaults.seed.to_string(), cx),
            distribution: defaults.distribution,
            method: defaults.method,
            run: 0,
            started: None,
            running: None,
            result: None,
            problem: None,
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.started.is_some() {
            return;
        }
        let iterations = self.iterations.read(cx).text().trim().parse::<u32>().ok().filter(|n| *n > 0);
        let seed = self.seed.read(cx).text().trim().parse::<u64>().ok();
        let (Some(iterations), Some(seed)) = (iterations, seed) else {
            self.problem = Some("Iterations and seed must be whole numbers, iterations at least 1.".into());
            cx.notify();
            return;
        };
        let (project, estimates, weights) = {
            let s = self.shared.state.read(cx);
            (s.project.clone(), s.pert_estimates(), s.pert_weights)
        };
        if estimates.is_empty() {
            self.problem = Some("No task has three-point estimates yet. Enter them on the PERT Entry Sheet first.".into());
            cx.notify();
            return;
        }
        let settings = RiskSettings {
            iterations: iterations.min(MAX_ITERATIONS),
            seed,
            distribution: self.distribution,
            weights,
            method: self.method,
            ..RiskSettings::default()
        };
        self.problem = None;
        self.run += 1;
        let run = self.run;
        self.started = Some(Instant::now());
        let done = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        self.running = Some(Running { total: settings.iterations, done: done.clone(), cancel: cancel.clone() });
        let dialog = cx.entity().downgrade();
        crate::cloud::off_thread(
            cx,
            move || {
                let mut progress = |n| done.store(n, Ordering::Relaxed);
                simulate(&project, &estimates, &settings, &mut Watch { cancel: &cancel, progress: &mut progress })
            },
            move |outcome, cx| {
                let _ = dialog.update(cx, |this, cx| {
                    if this.run != run {
                        return;
                    }
                    this.started = None;
                    this.running = None;
                    match outcome {
                        Some(Ok(result)) => this.result = Some(Rc::new(result)),
                        // Only a run this dialog stopped is cancelled, and
                        // stopping one already says so.
                        Some(Err(RiskError::Cancelled)) => {}
                        Some(Err(e)) => this.problem = Some(e.to_string()),
                        None => this.problem = Some("The simulation stopped unexpectedly.".into()),
                    }
                    cx.notify();
                });
            },
        );
        // Redraw while it runs, so the progress bar and elapsed time move.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let running = this.update(cx, |this, cx| {
                    cx.notify();
                    this.run == run && this.started.is_some()
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Stop the run under way. The worker sees the flag after the iteration
    /// it is on and returns; its answer is dropped by the bumped run number.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = self.running.take() {
            running.cancel.store(true, Ordering::Relaxed);
        }
        if self.started.take().is_some() {
            self.run += 1;
            self.problem = Some("Cancelled.".into());
            cx.notify();
        }
    }
}

impl Drop for RiskDialog {
    /// Closing the dialog mid-run stops the worker too: nobody is left to
    /// read its answer, and an exact run on a large plan holds a core for
    /// minutes.
    fn drop(&mut self) {
        if let Some(running) = &self.running {
            running.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Focusable for RiskDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn distribution_label(d: Distribution) -> &'static str {
    match d {
        Distribution::BetaPert => "Beta-PERT",
        Distribution::Triangular => "Triangular",
    }
}

fn method_label(m: RiskMethod) -> &'static str {
    match m {
        RiskMethod::Network => "Network (fast)",
        RiskMethod::Reschedule => "Reschedule every iteration (exact)",
    }
}

impl Render for RiskDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();
        let pick_distribution = this.clone();
        let pick_method = this.clone();
        let running = self.started.is_some();

        let settings = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(labelled("Iterations", 120.0, div().w(px(120.0)).child(self.iterations.clone()), cx))
            .child(labelled("Seed", 120.0, div().w(px(120.0)).child(self.seed.clone()), cx))
            .child(labelled(
                "Distribution",
                120.0,
                Select::new(
                    "risk-distribution",
                    distribution_label(self.distribution),
                    vec![Choice::plain("Beta-PERT"), Choice::plain("Triangular")],
                )
                .width(220.0)
                .on_change(move |v, _, cx| {
                    let d = if v == "Triangular" { Distribution::Triangular } else { Distribution::BetaPert };
                    let _ = pick_distribution.update(cx, |t, cx| {
                        t.distribution = d;
                        cx.notify();
                    });
                }),
                cx,
            ))
            .child(labelled(
                "Mode",
                120.0,
                Select::new(
                    "risk-method",
                    method_label(self.method),
                    vec![Choice::plain(method_label(RiskMethod::Network)), Choice::plain(method_label(RiskMethod::Reschedule))],
                )
                .width(280.0)
                .on_change(move |v, _, cx| {
                    let m = if v == method_label(RiskMethod::Reschedule) { RiskMethod::Reschedule } else { RiskMethod::Network };
                    let _ = pick_method.update(cx, |t, cx| {
                        t.method = m;
                        cx.notify();
                    });
                }),
                cx,
            ));

        let mut body = div().flex().flex_col().child(settings);
        if let (Some(started), Some(running)) = (self.started, &self.running) {
            let done = running.done.load(Ordering::Relaxed).min(running.total);
            let share = done as f32 / running.total.max(1) as f32;
            body = body
                .child(
                    div()
                        .mt(px(10.0))
                        .h(px(8.0))
                        .w_full()
                        .rounded(px(4.0))
                        .bg(c.surface_3)
                        .border_1()
                        .border_color(c.line)
                        .overflow_hidden()
                        .child(div().h_full().w(gpui::relative(share)).bg(c.accent)),
                )
                .child(note(
                    format!(
                        "Simulating: {done} of {} iterations, {:.1} s",
                        running.total,
                        started.elapsed().as_secs_f32()
                    ),
                    false,
                    cx,
                ));
        }
        if let Some(problem) = &self.problem {
            body = body.child(note(problem.clone(), true, cx));
        }
        if let Some(result) = self.result.clone() {
            body = body.child(results(&result, &state, c, cx));
        }

        let foot = vec![
            Button::new("risk-run", "Run").primary().disabled(running).on_click(cx.listener(|t, _, _, cx| t.start(cx))).into_any_element(),
            Button::new("risk-cancel", "Cancel Run").disabled(!running).on_click(cx.listener(|t, _, _, cx| t.cancel(cx))).into_any_element(),
            close_button(&state),
        ];
        let body = body.on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "enter" {
                this.start(cx);
                cx.stop_propagation();
            }
        }));
        frame("Schedule Risk", 760.0, &self.focus, body, foot, &state, cx)
    }
}

/// How many tasks the criticality and sensitivity tables list.
const TOP_TASKS: usize = 15;

fn results(result: &RiskResult, state: &Entity<AppState>, c: crate::theme::Colours, cx: &App) -> AnyElement {
    let project = &state.read(cx).project;
    let name = |id| project.index_of(id).and_then(|i| project.tasks.get(i)).map(|t| t.name.clone()).unwrap_or_default();
    let on_time = result.probability_by(result.deterministic_finish) * 100.0;

    let figure = |label: &'static str, value: String| {
        div()
            .flex_1()
            .min_w(px(110.0))
            .bg(c.surface_2)
            .border_1()
            .border_color(c.line)
            .rounded(px(6.0))
            .px(px(10.0))
            .py(px(8.0))
            .child(div().text_size(px(14.0)).font_weight(gpui::FontWeight::SEMIBOLD).child(value))
            .child(div().text_size(px(9.5)).text_color(c.ink_faint).child(label))
    };
    let figures = div()
        .mt(px(12.0))
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .child(figure("P10", format_date(result.p10)))
        .child(figure("P50", format_date(result.p50)))
        .child(figure("P80", format_date(result.p80)))
        .child(figure("P90", format_date(result.p90)))
        .child(figure("MEAN", format_date(result.mean_finish)))
        .child(figure("PLANNED FINISH", format_date(result.deterministic_finish)))
        .child(figure("CHANCE OF PLANNED FINISH", format!("{on_time:.0}%")));

    let labels = result.histogram.iter().map(|b| b.from.format("%d %b").to_string()).collect();
    let counts = result.histogram.iter().map(|b| b.count).collect();
    let cumulative = result.histogram.iter().map(|b| b.cumulative_probability).collect();
    let chart = div()
        .mt(px(12.0))
        .border_1()
        .border_color(c.line)
        .rounded(px(6.0))
        .bg(c.surface_3)
        .p(px(10.0))
        .child(div().text_size(px(11.0)).text_color(c.ink_soft).child("Finish dates: iterations per bar, cumulative probability as the line"))
        .child(crate::charts::histogram(labels, counts, cumulative, 220.0, c));

    let mut critical: Vec<_> = result.tasks.iter().filter(|t| t.criticality_index > 0.0).collect();
    critical.sort_by(|a, b| b.criticality_index.total_cmp(&a.criticality_index));
    let mut sensitive: Vec<_> = result.tasks.iter().filter_map(|t| t.duration_correlation.map(|r| (t.task, r))).collect();
    sensitive.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));

    let table = |title: &'static str, head: &'static str, rows: Vec<(String, String)>| {
        div()
            .flex_1()
            .min_w(px(300.0))
            .child(div().mt(px(12.0)).mb(px(4.0)).font_weight(gpui::FontWeight::SEMIBOLD).child(title))
            .child(
                div().flex().text_size(px(10.0)).text_color(c.ink_faint).border_b_1().border_color(c.line)
                    .child(div().flex_1().child("TASK")).child(div().w(px(90.0)).flex().justify_end().child(head)),
            )
            .children(rows.into_iter().map(|(task, value)| {
                div().flex().h(px(22.0)).items_center().border_b_1().border_color(c.line_soft)
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(task))
                    .child(div().w(px(90.0)).flex().justify_end().child(value))
            }))
    };
    let criticality = table(
        "Criticality index",
        "CRITICAL",
        critical.iter().take(TOP_TASKS).map(|t| (name(t.task), format!("{:.0}%", t.criticality_index * 100.0))).collect(),
    );
    let sensitivity = table(
        "Sensitivity (duration against finish)",
        "CORRELATION",
        sensitive.iter().take(TOP_TASKS).map(|(id, r)| (name(*id), format!("{r:+.2}"))).collect(),
    );

    let mut about = format!(
        "{} iterations in {:.2} s.",
        result.iterations,
        result.timings.simulate.as_secs_f32() + result.timings.prepare.as_secs_f32()
    );
    if result.approximated_tasks > 0 {
        about.push_str(&format!(
            " {} task{} could not be recomputed exactly by the fast network and were held at their planned dates; run in the exact mode to include them.",
            result.approximated_tasks,
            if result.approximated_tasks == 1 { "" } else { "s" }
        ));
    }

    div()
        .child(figures)
        .child(chart)
        .child(div().flex().flex_wrap().gap(px(16.0)).child(criticality).child(sensitivity))
        .child(note(about, false, cx))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_estimate_reads_in_order_or_says_why_not() {
        let e = read_estimate("2d", "3d", "5d").unwrap();
        assert!(e.optimistic_minutes < e.most_likely_minutes && e.most_likely_minutes < e.pessimistic_minutes);
        assert!(read_estimate("5d", "3d", "2d").is_err());
        assert!(read_estimate("soon", "3d", "4d").is_err());
    }

    #[test]
    fn estimates_round_trip_through_the_duration_fields_and_undo() {
        let mut state = AppState::new();
        let row = state.append_task("Pour");
        state.set_pert_estimate(row, Some(read_estimate("2d", "4d", "9d").unwrap()));
        let id = state.project.tasks[row].id;
        assert_eq!(state.pert_estimates().get(id), Some(&read_estimate("2d", "4d", "9d").unwrap()));
        state.set_pert_estimate(row, None);
        assert!(state.pert_estimates().is_empty());
        state.undo();
        assert_eq!(state.pert_estimates().len(), 1);
    }

    #[test]
    fn calculate_pert_sets_the_weighted_mean_as_one_step() {
        let mut state = AppState::new();
        let row = state.append_task("Pour");
        state.set_pert_estimate(row, Some(read_estimate("1d", "4d", "7d").unwrap()));
        state.calculate_pert();
        assert_eq!(state.project.tasks[row].duration_minutes, parse_duration("4d").unwrap().0);
        state.undo();
        assert_ne!(state.project.tasks[row].duration_minutes, 0);
    }
}

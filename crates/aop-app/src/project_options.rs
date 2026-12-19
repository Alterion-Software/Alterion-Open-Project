//! The project-level scheduling settings on the Options page that change how
//! the plan is calculated, rather than how it is drawn.
//!
//! They live on the plan itself (`Project` and `Project::options`), so each
//! change is a step that can be undone and is followed by a recalculation,
//! the same as any other edit.
//!
//! The pages and the parts of pages added for the parity work are drawn here
//! too (`schedule_page`, `calculation_page`, `advanced_page`, `proofing_page`),
//! so the scheduling options work (Package 5 in `docs/MSP-PARITY.md`) never
//! touches `backstage`.

use aop_core::earned_value::EarnedValueMethod;
use aop_core::{AccrueAt, DurationUnit, ProjectOptions, TaskType, MINUTES_PER_DAY};
use chrono::NaiveTime;
use gpui::{AnyElement, App, Entity, div, prelude::*, px};

use alterion_shell::backstage::{opt_check, opt_head, setting};
use crate::controls::{Button, Choice, Select};
use crate::settings::AdvancedPrefs;
use crate::state::{AppState, Dialog, Edit};

/// The near-critical thresholds the Options page offers, in working days.
pub const NEAR_CRITICAL_DAYS: [i64; 8] = [0, 1, 2, 3, 5, 10, 15, 20];

impl AppState {
    /// Project's "Move start of remaining parts before status date forward to
    /// status date".
    pub fn set_move_remaining_to_status_date(&mut self, on: bool) {
        if self.project.move_remaining_to_status_date == on {
            return;
        }
        self.checkpoint_unscripted();
        self.project.move_remaining_to_status_date = on;
        self.recalculate_unless_manual();
        self.status = if on {
            "Remaining work before the status date now moves forward to it".into()
        } else {
            "Remaining work is no longer moved to the status date".into()
        };
    }

    /// How far above the critical threshold a task's slack may be and still
    /// count as near critical.
    pub fn set_near_critical_slack_days(&mut self, days: i64) {
        let minutes = days.max(0) * MINUTES_PER_DAY;
        if self.project.near_critical_slack_minutes == minutes {
            return;
        }
        self.checkpoint_unscripted();
        self.project.near_critical_slack_minutes = minutes;
        self.recalculate_unless_manual();
        self.status = format!("Near critical: slack within {} day{} of critical", days.max(0), if days == 1 { "" } else { "s" });
    }

    /// Change the plan's options as one undoable step, then recalculate as
    /// the options now say: at once when calculation is automatic, and when
    /// the change itself switches manual calculation off, since Project
    /// catches the plan up the moment it is told to calculate after each
    /// edit again. Changing nothing takes no step.
    pub fn set_project_options(&mut self, said: &str, change: impl FnOnce(&mut ProjectOptions)) {
        let mut options = self.project.options.clone();
        change(&mut options);
        if options == self.project.options {
            return;
        }
        self.checkpoint_unscripted();
        self.project.options = options;
        self.recalculate_unless_manual();
        self.status = said.to_string();
    }

/// Change the application's own preferences (Options > Advanced and
    /// Language). Remembered between sessions, not kept in the plan, so
    /// no undo step.
    pub fn set_advanced(&mut self, change: impl FnOnce(&mut AdvancedPrefs)) {
        change(&mut self.advanced);
        self.advanced.recent_count = self.advanced.recent_count.min(AdvancedPrefs::MOST_RECENT);
        self.recent.truncate(self.advanced.recent_count);
    }

    /// Options > Language: spelling reads this language's dictionaries.
    pub fn set_editing_language(&mut self, code: &str) {
        self.set_advanced(|p| p.editing_language = code.to_string());
        crate::dictionary::set_editing_language(code);
        self.status = "Editing language changed; the next spelling check uses it".into();
    }

        /// Project's Calculate Project (F9): schedule now, whatever the
    /// calculation mode, leveling as well when the plan levels automatically.
    pub fn calculate_project(&mut self) {
        self.report = aop_core::schedule::calculate(&mut self.project, &self.leveling).map_err(|e| e.to_string());
        if let Err(message) = &self.report {
            self.status = message.clone();
        }
    }

    /// What an options change does to the dates: nothing yet in manual
    /// calculation, where the planner asks for it with Calculate Project.
    fn recalculate_unless_manual(&mut self) {
        if !self.project.options.manual_calculation {
            self.calculate_project();
        }
    }
}

/// One option and its value, shown rather than offered.
fn shown(label: &'static str, hint: &'static str, value: String, cx: &App) -> AnyElement {
    setting(label, hint, div().pt(px(6.0)).text_size(px(12.0)).child(value), cx).into_any_element()
}

/// A tick box that flips one of the plan's options.
fn option_check(
    state: &Entity<AppState>,
    id: &'static str,
    label: &'static str,
    on: bool,
    flip: fn(&mut ProjectOptions, bool),
    cx: &App,
) -> AnyElement {
    let state = state.clone();
    opt_check(
        id,
        label,
        on,
        move |_, cx| state.edit(cx, |s| s.set_project_options(label, |o| flip(o, !on))),
        cx,
    )
    .into_any_element()
}

/// A labelled dropdown that sets one of the plan's options from the chosen
/// value.
/// `what` is the control's id, its label and its hint.
fn option_select(
    state: &Entity<AppState>,
    (id, label, hint): (&'static str, &'static str, &'static str),
    value: String,
    choices: Vec<Choice>,
    pick: fn(&mut ProjectOptions, &str),
    cx: &App,
) -> AnyElement {
    let state = state.clone();
    setting(
        label,
        hint,
        Select::new(id, value, choices)
            .width(220.0)
            .on_change(move |value, _, cx| {
                let value = value.to_string();
                state.edit(cx, |s| s.set_project_options(label, |o| pick(o, &value)));
            }),
        cx,
    )
    .into_any_element()
}

const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
    "November", "December",
];

/// Indexed choices, the value being the position in `labels`.
fn numbered(labels: &[&str]) -> Vec<Choice> {
    labels.iter().enumerate().map(|(n, label)| Choice::new(n.to_string(), *label)).collect()
}

/// The half hours of the day, for the default start and end times.
fn half_hours() -> Vec<Choice> {
    (0..48)
        .filter_map(|n| NaiveTime::from_hms_opt(n / 2, (n % 2) * 30, 0))
        .map(|t| Choice::plain(t.format("%H:%M").to_string()))
        .collect()
}

/// Hours, in half hours from one to `most`, valued in minutes, with
/// `current` kept whatever it is so a plan read from elsewhere still shows
/// its own figure.
fn hour_choices(most: i64, current: i64) -> Vec<Choice> {
    let mut minutes: Vec<i64> = (2..=most * 2).map(|n| n * 30).collect();
    if current > 0 && !minutes.contains(&current) {
        minutes.push(current);
        minutes.sort_unstable();
    }
    minutes.into_iter().map(|m| Choice::new(m.to_string(), format!("{}", m as f64 / 60.0))).collect()
}

fn task_type_from(label: &str) -> Option<TaskType> {
    TaskType::ALL.into_iter().find(|t| t.label() == label)
}

fn accrual_from(label: &str) -> Option<AccrueAt> {
    AccrueAt::ALL.into_iter().find(|a| a.label() == label)
}

fn method_from(label: &str) -> Option<EarnedValueMethod> {
    EarnedValueMethod::ALL.into_iter().find(|m| m.label() == label)
}

/// Project's names for the eleven baselines.
fn baseline_label(slot: u8) -> String {
    if slot == 0 { "Baseline".to_string() } else { format!("Baseline {slot}") }
}

/// The Schedule page's options beyond the ones it has always had.
pub fn schedule_page(state: &Entity<AppState>, cx: &App) -> AnyElement {
    let o = state.read(cx).project.options.clone();
    div()
        .child(opt_head("Calendar options for this project", false, cx))
        .child(option_select(
            state,
            ("opt-week-start", "Week starts on", "The first column of a week in the calendars"),
            o.week_starts_on.min(6).to_string(),
            numbered(&WEEKDAYS),
            |o, v| {
                if let Ok(day) = v.parse::<u8>() {
                    o.week_starts_on = day.min(6);
                }
            },
            cx,
        ))
        .child(option_select(
            state,
            ("opt-fiscal-start", "Fiscal year starts in", ""),
            (o.fiscal_year_starts.clamp(1, 12) - 1).to_string(),
            numbered(&MONTHS),
            |o, v| {
                if let Ok(month) = v.parse::<u8>() {
                    o.fiscal_year_starts = month.min(11) + 1;
                }
            },
            cx,
        ))
        .child(option_check(
            state,
            "opt-fiscal-starting-year",
            "Use starting year for FY numbering",
            o.fiscal_year_uses_starting_year,
            |o, on| o.fiscal_year_uses_starting_year = on,
            cx,
        ))
        .child(option_select(
            state,
            ("opt-default-start", "Default start time", "When a task given only a date starts"),
            o.default_start_time.format("%H:%M").to_string(),
            half_hours(),
            |o, v| {
                if let Ok(time) = NaiveTime::parse_from_str(v, "%H:%M") {
                    o.default_start_time = time;
                }
            },
            cx,
        ))
        .child(option_select(
            state,
            ("opt-default-end", "Default end time", "When a task given only a finish date finishes"),
            o.default_end_time.format("%H:%M").to_string(),
            half_hours(),
            |o, v| {
                if let Ok(time) = NaiveTime::parse_from_str(v, "%H:%M") {
                    o.default_end_time = time;
                }
            },
            cx,
        ))
        // Project's unit lengths: what "1d", "1w" and "1mo" mean when a
        // duration is typed or shown. They convert units only; when work
        // happens is still the calendars' business.
        .child(option_select(
            state,
            ("opt-hours-day", "Hours per day", "How long a day is when a duration is typed or shown"),
            o.minutes_per_day.to_string(),
            hour_choices(24, o.minutes_per_day),
            |o, v| {
                if let Ok(minutes) = v.parse::<i64>() {
                    o.minutes_per_day = minutes.clamp(30, 24 * 60);
                }
            },
            cx,
        ))
        .child(option_select(
            state,
            ("opt-hours-week", "Hours per week", "How long a week is when a duration is typed or shown"),
            o.minutes_per_week.to_string(),
            hour_choices(168, o.minutes_per_week),
            |o, v| {
                if let Ok(minutes) = v.parse::<i64>() {
                    o.minutes_per_week = minutes.clamp(30, 168 * 60);
                }
            },
            cx,
        ))
        .child(option_select(
            state,
            ("opt-days-month", "Days per month", "How long a month is when a duration is typed or shown"),
            o.days_per_month.to_string(),
            (1..=31u8).map(|d| Choice::plain(d.to_string())).collect(),
            |o, v| {
                if let Ok(days) = v.parse::<u8>() {
                    o.days_per_month = days.clamp(1, 31);
                }
            },
            cx,
        ))
        .child(opt_head("Scheduling options for new tasks", false, cx))
        .child(option_select(
            state,
            ("opt-task-type", "Default task type", "Which of duration, work and units stays put when another changes"),
            o.default_task_type.label().to_string(),
            TaskType::ALL.iter().map(|t| Choice::plain(t.label())).collect(),
            |o, v| {
                if let Some(kind) = task_type_from(v) {
                    o.default_task_type = kind;
                }
            },
            cx,
        ))
        .child(option_check(
            state,
            "opt-effort-driven",
            "New tasks are effort driven",
            o.new_tasks_effort_driven,
            |o, on| o.new_tasks_effort_driven = on,
            cx,
        ))
        .child(option_check(
            state,
            "opt-autolink",
            "Autolink inserted or moved tasks",
            o.autolink,
            |o, on| o.autolink = on,
            cx,
        ))
        .child(option_check(
            state,
            "opt-split-in-progress",
            "Split in-progress tasks",
            o.split_in_progress,
            |o, on| o.split_in_progress = on,
            cx,
        ))
        .child(option_check(
            state,
            "opt-honor-constraints",
            "Tasks will always honor their constraint dates",
            o.honor_constraints,
            |o, on| o.honor_constraints = on,
            cx,
        ))
        .child(opt_head("Messages and units", false, cx))
        .child(option_check(
            state,
            "opt-sched-messages",
            "Show scheduling messages",
            o.show_scheduling_messages,
            |o, on| o.show_scheduling_messages = on,
            cx,
        ))
        .child(option_select(
            state,
            ("opt-units-as", "Show assignment units as a", "How units are shown, and what a bare number typed means"),
            if o.units_as_decimal { "Decimal" } else { "Percentage" }.to_string(),
            vec![Choice::plain("Percentage"), Choice::plain("Decimal")],
            |o, v| o.units_as_decimal = v == "Decimal",
            cx,
        ))
        .child(option_select(
            state,
            ("opt-auto-on", "Auto scheduled tasks scheduled on", "Current Date holds a new task to start no earlier than the current date"),
            if o.new_tasks_on_current_date { "Current Date" } else { "Project Start Date" }.to_string(),
            vec![Choice::plain("Project Start Date"), Choice::plain("Current Date")],
            |o, v| o.new_tasks_on_current_date = v == "Current Date",
            cx,
        ))
        .child(option_select(
            state,
            ("opt-duration-in", "Duration is entered in", "What a bare number typed as a duration means"),
            o.duration_entry_unit.plural().to_string(),
            DurationUnit::ALL.iter().map(|u| Choice::plain(u.plural())).collect(),
            |o, v| {
                if let Some(unit) = DurationUnit::from_plural(v) {
                    o.duration_entry_unit = unit;
                }
            },
            cx,
        ))
        .child(option_select(
            state,
            ("opt-work-in", "Work is entered in", "What a bare number typed as work means"),
            o.work_entry_unit.plural().to_string(),
            DurationUnit::ALL.iter().map(|u| Choice::plain(u.plural())).collect(),
            |o, v| {
                if let Some(unit) = DurationUnit::from_plural(v) {
                    o.work_entry_unit = unit;
                }
            },
            cx,
        ))
        .child(option_check(
            state,
            "opt-keep-working-day",
            "Keep task on nearest working day when changing to Manually Scheduled",
            o.keep_manual_on_working_day,
            |o, on| o.keep_manual_on_working_day = on,
            cx,
        ))
        .into_any_element()
}

/// The Calculation page.
pub fn calculation_page(state: &Entity<AppState>, cx: &App) -> AnyElement {
    let (o, move_remaining) = {
        let project = &state.read(cx).project;
        (project.options.clone(), project.move_remaining_to_status_date)
    };
    let calculating = state.clone();
    let remaining_state = state.clone();
    div()
        .child(opt_head("Calculation options for this project", true, cx))
        .child(option_select(
            state,
            ("opt-calculation", "Calculate project after each edit", "Off waits for Calculate Project before dates change"),
            if o.manual_calculation { "Off" } else { "On" }.to_string(),
            vec![Choice::plain("On"), Choice::plain("Off")],
            |o, v| o.manual_calculation = v == "Off",
            cx,
        ))
        .child(setting(
            "Calculate now",
            "Project, Calculate Project",
            Button::new("opt-calculate-now", "Calculate Project")
                .on_click(move |_, _, cx| calculating.edit(cx, |s| {
                    s.calculate_project();
                    s.note("Project recalculated");
                })),
            cx,
        ))
        .child(option_check(
            state,
            "opt-auto-level",
            "Level resources automatically",
            o.automatic_leveling,
            |o, on| o.automatic_leveling = on,
            cx,
        ))
        .child(option_check(
            state,
            "opt-multiple-critical",
            "Calculate multiple critical paths",
            o.multiple_critical_paths,
            |o, on| o.multiple_critical_paths = on,
            cx,
        ))
        .child(shown(
            "Actual costs are always calculated",
            "Typed actual costs are kept as they are",
            if o.actual_costs_calculated { "Yes" } else { "No" }.to_string(),
            cx,
        ))
        .child(option_select(
            state,
            ("opt-fixed-accrual", "Default fixed cost accrual", "When a new task's fixed cost counts as spent"),
            o.default_fixed_cost_accrual.label().to_string(),
            AccrueAt::ALL.iter().map(|a| Choice::plain(a.label())).collect(),
            |o, v| {
                if let Some(accrual) = accrual_from(v) {
                    o.default_fixed_cost_accrual = accrual;
                }
            },
            cx,
        ))
        .child(opt_head("Earned value", false, cx))
        .child(option_select(
            state,
            ("opt-ev-method", "Default task earned value method", ""),
            o.default_earned_value_method.label().to_string(),
            EarnedValueMethod::ALL.iter().map(|m| Choice::plain(m.label())).collect(),
            |o, v| {
                if let Some(method) = method_from(v) {
                    o.default_earned_value_method = method;
                }
            },
            cx,
        ))
        .child(option_select(
            state,
            ("opt-ev-baseline", "Baseline for earned value calculations", ""),
            o.earned_value_baseline.min(10).to_string(),
            (0..=10u8).map(|slot| Choice::new(slot.to_string(), baseline_label(slot))).collect(),
            |o, v| {
                if let Ok(slot) = v.parse::<u8>() {
                    o.earned_value_baseline = slot.min(10);
                }
            },
            cx,
        ))
        .child(opt_head("Around the status date", false, cx))
        .child(option_check(
            state,
            "opt-move-completed-back",
            "Move end of completed parts after status date back to status date",
            o.move_completed_back,
            |o, on| o.move_completed_back = on,
            cx,
        ))
        .when(o.move_completed_back, |d| {
            d.child(div().pl(px(22.0)).child(option_check(
                state,
                "opt-move-remaining-back",
                "And move start of remaining parts back to status date",
                o.and_move_remaining_back,
                |o, on| o.and_move_remaining_back = on,
                cx,
            )))
        })
        .child(opt_check(
            "opt-move-remaining-forward",
            "Move start of remaining parts before status date forward to status date",
            move_remaining,
            move |_, cx| remaining_state.edit(cx, |s| s.set_move_remaining_to_status_date(!move_remaining)),
            cx,
        ))
        .when(move_remaining, |d| {
            d.child(div().pl(px(22.0)).child(option_check(
                state,
                "opt-move-completed-forward",
                "And move end of completed parts forward to status date",
                o.and_move_completed_forward,
                |o, on| o.and_move_completed_forward = on,
                cx,
            )))
        })
        .child(option_check(
            state,
            "opt-status-resources",
            "Updating task status updates resource status",
            o.task_status_updates_resources,
            |o, on| o.task_status_updates_resources = on,
            cx,
        ))
        .child(option_check(
            state,
            "opt-inserted-summary",
            "Inserted projects are calculated like summary tasks",
            o.inserted_projects_like_summary,
            |o, on| o.inserted_projects_like_summary = on,
            cx,
        ))
        .into_any_element()
}

/// The Advanced page's options beyond the ones it has always had.
pub fn advanced_page(state: &Entity<AppState>, cx: &App) -> AnyElement {
    let (o, currency, prefs) = {
        let s = state.read(cx);
        (s.project.options.clone(), s.project.currency_symbol.clone(), s.advanced.clone())
    };
    div()
        .child(opt_head("New resources", false, cx))
        .child(shown("Default standard rate", "", format!("{currency}{:.2}/h", o.default_standard_rate), cx))
        .child(shown("Default overtime rate", "", format!("{currency}{:.2}/h", o.default_overtime_rate), cx))
        .child(opt_head("Display", false, cx))
        .child(setting(
            "Show this number of Recent Projects",
            "On the Open page",
            Select::new(
                "opt-recent-count",
                prefs.recent_count.to_string(),
                [0usize, 4, 8, 12, 17, 25, 50].iter().map(|n| Choice::plain(n.to_string())).collect(),
            )
            .width(120.0)
            .on_change({
                let state = state.clone();
                move |value, _, cx| {
                    if let Ok(count) = value.parse::<usize>() {
                        state.edit(cx, |s| s.set_advanced(|p| p.recent_count = count.min(AdvancedPrefs::MOST_RECENT)));
                    }
                }
            }),
            cx,
        ))
        .child(pref_check(state, "opt-status-bar", "Show status bar", prefs.show_status_bar, |p, on| p.show_status_bar = on, cx))
        .child(pref_check(state, "opt-indicators", "Show indicators", prefs.show_indicators, |p, on| p.show_indicators = on, cx))
        .child(opt_head("Edit options", false, cx))
        .child(pref_check(state, "opt-drag-drop", "Allow cell drag and drop", prefs.drag_and_drop, |p, on| p.drag_and_drop = on, cx))
        .child(pref_check(state, "opt-move-enter", "Move selection after enter", prefs.move_after_enter, |p, on| p.move_after_enter = on, cx))
        .child(pref_check(
            state,
            "opt-ask-links",
            "Ask to update automatic links",
            prefs.ask_update_links,
            |p, on| p.ask_update_links = on,
            cx,
        ))
        .child(pref_check(state, "opt-edit-in-cell", "Edit directly in cell", prefs.edit_in_cell, |p, on| p.edit_in_cell = on, cx))
        .into_any_element()
}

/// A tick box that flips one of the application's own preferences.
fn pref_check(
    state: &Entity<AppState>,
    id: &'static str,
    label: &'static str,
    on: bool,
    flip: fn(&mut AdvancedPrefs, bool),
    cx: &App,
) -> AnyElement {
    let state = state.clone();
    opt_check(id, label, on, move |_, cx| state.edit(cx, |s| s.set_advanced(|p| flip(p, !on))), cx).into_any_element()
}

/// The Language page: which dictionaries spelling reads.
pub fn language_page(state: &Entity<AppState>, cx: &App) -> AnyElement {
    let current = state.read(cx).advanced.editing_language.clone();
    let shown = crate::dictionary::LANGUAGES
        .iter()
        .find(|(code, _)| *code == current)
        .map_or(current.clone(), |(_, name)| name.to_string());
    let choosing = state.clone();
    div()
        .child(opt_head("Office authoring languages and proofing", true, cx))
        .child(setting(
            "Editing language",
            "The dictionaries Spelling reads; the next check rebuilds the word list for it",
            Select::new(
                "opt-editing-language",
                shown,
                crate::dictionary::LANGUAGES.iter().map(|(_, name)| Choice::plain(*name)).collect(),
            )
            .width(220.0)
            .on_change(move |value, _, cx| {
                if let Some((code, _)) = crate::dictionary::LANGUAGES.iter().find(|(_, name)| *name == value) {
                    let code = code.to_string();
                    choosing.edit(cx, |s| s.set_editing_language(&code));
                }
            }),
            cx,
        ))
        .into_any_element()
}

/// The Proofing page: spelling is the Project tab's Spelling pane, and
/// AutoCorrect has a dialog of its own.
pub fn proofing_page(state: &Entity<AppState>, cx: &App) -> AnyElement {
    let opening = state.clone();
    div()
        .child(opt_head("AutoCorrect", true, cx))
        .child(setting(
            "AutoCorrect options",
            "How names are corrected as they are typed",
            Button::new("opt-autocorrect", "AutoCorrect Options...")
                .on_click(move |_, _, cx| opening.edit(cx, |s| s.dialog = Some(Dialog::AutoCorrect))),
            cx,
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_near_critical_band_is_one_undoable_step() {
        let mut state = AppState::new();
        let before = state.project.near_critical_slack_minutes;
        // Not the default, which is a working week.
        state.set_near_critical_slack_days(2);
        assert_eq!(state.project.near_critical_slack_minutes, 2 * MINUTES_PER_DAY);
        assert!(state.can_undo());
        state.undo();
        assert_eq!(state.project.near_critical_slack_minutes, before);
    }

    #[test]
    fn setting_the_same_value_again_takes_no_undo_step() {
        let mut state = AppState::new();
        state.set_move_remaining_to_status_date(true);
        state.set_move_remaining_to_status_date(true);
        assert!(state.project.move_remaining_to_status_date);
        state.undo();
        assert!(!state.project.move_remaining_to_status_date);
        assert!(!state.can_undo());
    }

    #[test]
    fn an_option_change_is_one_undoable_step() {
        let mut state = AppState::new();
        state.set_project_options("Multiple critical paths", |o| o.multiple_critical_paths = true);
        assert!(state.project.options.multiple_critical_paths);
        state.set_project_options("Multiple critical paths", |o| o.multiple_critical_paths = true);
        state.undo();
        assert!(!state.project.options.multiple_critical_paths);
        assert!(!state.can_undo());
    }

    #[test]
    fn manual_calculation_waits_for_calculate_project() {
        let mut state = AppState::new();
        state.project.push_task("Dig", MINUTES_PER_DAY);
        let row = state.project.tasks.len() - 1;
        state.calculate_project();
        let finish = state.project.tasks[row].scheduled.finish;

        state.set_project_options("Manual calculation", |o| o.manual_calculation = true);
        state.set_project_options("Multiple critical paths", |o| o.multiple_critical_paths = true);
        state.project.tasks[row].duration_minutes = 3 * MINUTES_PER_DAY;
        state.set_project_options("Autolink", |o| o.autolink = true);
        assert_eq!(state.project.tasks[row].scheduled.finish, finish, "not yet");

        state.calculate_project();
        assert!(state.project.tasks[row].scheduled.finish > finish);
    }

    #[test]
    fn the_new_schedule_options_change_what_edits_do() {
        let mut state = AppState::new();
        state.append_task("Dig");
        // Duration entered in weeks: a bare 2 is two weeks.
        state.set_project_options("Duration is entered in", |o| o.duration_entry_unit = aop_core::DurationUnit::Weeks);
        state.commit_duration(0, "2");
        assert_eq!(state.project.tasks[0].duration_minutes, 2 * state.project.options.minutes_per_week);

        // Scheduling messages: a deadline the task can no longer meet.
        state.set_project_options("Show scheduling messages", |o| o.show_scheduling_messages = true);
        let deadline = state.project.tasks[0].scheduled.start + chrono::Duration::days(3);
        state.project.tasks[0].deadline = Some(deadline);
        state.reschedule();
        match &state.dialog {
            Some(Dialog::Message { title, body }) => {
                assert_eq!(title, "Scheduling conflict");
                assert!(body.contains("Dig"), "{body}");
            }
            other => panic!("expected a scheduling message, got {other:?}"),
        }
        state.dialog = None;
        state.reschedule();
        assert!(state.dialog.is_none(), "said once, not after every edit");

        // Assignment units as decimals.
        state.set_project_options("Units", |o| o.units_as_decimal = true);
        assert_eq!(state.project.options.units_text(0.5), "0.5");
    }

    #[test]
    fn a_task_made_manual_on_a_weekend_moves_to_a_working_day() {
        let mut state = AppState::new();
        state.append_task("Pour");
        state.select(0);
        // Saturday, as Project leaves a start typed on a day off.
        let saturday = chrono::NaiveDate::from_ymd_opt(2026, 3, 7).unwrap().and_hms_opt(9, 0, 0).unwrap();
        state.project.tasks[0].scheduled.start = saturday;
        state.set_project_options("Keep task on nearest working day", |o| o.keep_manual_on_working_day = true);
        state.project.tasks[0].scheduled.start = saturday;
        state.set_task_mode(aop_core::TaskMode::Manual);
        let pinned = state.project.tasks[0].manual_start.expect("pinned");
        assert!(pinned > saturday && chrono::Datelike::weekday(&pinned) == chrono::Weekday::Mon, "{pinned}");
    }

    #[test]
    fn the_advanced_preferences_trim_the_recent_list() {
        let mut state = AppState::new();
        for n in 0..6 {
            state.recent.push(crate::state::RecentEntry { name: format!("p{n}"), path: format!("/p{n}.aprj").into() });
        }
        state.set_advanced(|p| p.recent_count = 2);
        assert_eq!(state.recent.len(), 2);
        assert_eq!(state.settings().advanced.recent_count, 2);
    }

    #[test]
    fn every_choice_the_pages_offer_reads_back() {
        for kind in TaskType::ALL {
            assert_eq!(task_type_from(kind.label()), Some(kind));
        }
        for accrual in AccrueAt::ALL {
            assert_eq!(accrual_from(accrual.label()), Some(accrual));
        }
        for method in EarnedValueMethod::ALL {
            assert_eq!(method_from(method.label()), Some(method));
        }
        assert_eq!(half_hours().len(), 48);
        assert_eq!(baseline_label(0), "Baseline");
        assert_eq!(baseline_label(4), "Baseline 4");
    }
}

//! The Format tab's Gantt commands that are menus, and Add to Timeline.
//!
//! Owned by the Gantt formatting work (Package 3 in `docs/MSP-PARITY.md`),
//! which also owns `gantt`, where the Gantt variants (`ViewKind::DetailGantt`
//! and the rest, see `ViewKind::is_gantt_variant`) are drawn. The ribbon takes
//! the Gridlines and Format menus' rows from here, so Late Tasks, Slippage,
//! a Baseline picker and Task Path can be added without the ribbon changing.

use gpui::{App, Entity};

use aop_core::barstyle::{BarStyleLibrary, GanttLayout, LinkStyle, TaskPath};

use crate::controls::MenuOption;
use crate::keymap::Action;
use crate::state::{AppState, Dialog, Edit};
use crate::workspace::run_action;

/// The rows of the Format tab's Gridlines menu.
pub fn gridlines_menu(s: &AppState) -> Vec<MenuOption> {
    vec![
        MenuOption::new("gridlines", "Row lines", "rows").checked(s.grid_rows),
        MenuOption::new("gridlines", "Column lines", "columns").checked(s.grid_columns),
        MenuOption::new("status-date", "Status date line", "status").checked(s.grid_status_date),
        MenuOption::separator(),
        MenuOption::new("gridlines", "Gridlines...", "dialog"),
        MenuOption::new("status-date", "Progress Lines...", "progress"),
    ]
}

/// Act on a row of the Gridlines menu.
pub fn pick_gridlines(state: &Entity<AppState>, value: &str, cx: &mut App) {
    match value {
        "dialog" => state.edit(cx, |s| s.dialog = Some(Dialog::Gridlines)),
        "progress" => state.edit(cx, |s| s.dialog = Some(Dialog::ProgressLines)),
        line => state.edit(cx, |s| s.toggle_gridline(line)),
    }
}

/// The rows of the Format tab's Bar Styles Format menu: the check boxes
/// and pickers of Project's Bar Styles group, Task Path, and the Layout
/// options kept with the plan.
pub fn bar_format_menu(s: &AppState) -> Vec<MenuOption> {
    let f = &s.project.bar_style_rows;
    let mut rows = vec![
        MenuOption::new("critical-tasks", "Critical Tasks", "critical").checked(s.show_critical),
        MenuOption::new("slack", "Slack", "slack").checked(s.show_slack),
        MenuOption::new("warning", "Late Tasks", "late").checked(f.show.late_tasks),
        MenuOption::new("move", "Slippage", "slippage").checked(f.show.slippage),
        MenuOption::new("baseline", "Baseline", "baseline").checked(s.show_baseline),
        MenuOption::separator(),
    ];
    rows.extend((0..aop_core::BASELINE_COUNT).map(|n| {
        let name = if n == 0 { "Baseline".to_string() } else { format!("Baseline{n}") };
        MenuOption::new("baseline", &format!("Show {name}"), &format!("base:{n}"))
            .checked(s.show_baseline && usize::from(f.show.baseline) == n)
    }));
    let path = &f.show.task_path;
    let link = f.layout.link_style;
    rows.extend([
        MenuOption::separator(),
        MenuOption::new("critical-path", "Task Path: Predecessors", "path:predecessors").checked(path.predecessors),
        MenuOption::new("critical-path", "Task Path: Driving Predecessors", "path:driving")
            .checked(path.driving_predecessors),
        MenuOption::new("critical-path", "Task Path: Successors", "path:successors").checked(path.successors),
        MenuOption::new("critical-path", "Task Path: Driven Successors", "path:driven")
            .checked(path.driven_successors),
        MenuOption::new("clear", "Remove Task Path Highlighting", "path:none"),
        MenuOption::separator(),
        MenuOption::new("link", "Links: elbow", "links:elbow").checked(link == LinkStyle::Elbow),
        MenuOption::new("link", "Links: straight", "links:straight").checked(link == LinkStyle::Straight),
        MenuOption::new("unlink", "Links: hidden", "links:hidden").checked(link == LinkStyle::Hidden),
        MenuOption::new("layout", "Taller bars", "height:up"),
        MenuOption::new("layout", "Shorter bars", "height:down"),
        MenuOption::new("summary", "Always roll up Gantt bars", "rollup").checked(f.layout.always_roll_up),
        MenuOption::new("details", "Show bar splits", "splits").checked(!f.layout.hide_splits),
        MenuOption::separator(),
        MenuOption::new("gantt", "Bar Styles...", "dialog"),
    ]);
    rows
}

/// Act on a row of the Bar Styles Format menu.
pub fn pick_bar_format(state: &Entity<AppState>, value: &str, cx: &mut App) {
    match value {
        "critical" => run_action(state, Action::ToggleCriticalPath, cx),
        "slack" => state.edit(cx, |s| s.show_slack = !s.show_slack),
        "baseline" => state.edit(cx, |s| s.show_baseline = !s.show_baseline),
        "dialog" => state.edit(cx, |s| s.dialog = Some(Dialog::BarStyles)),
        "late" => state.edit(cx, |s| s.format_chart(|f| f.show.late_tasks = !f.show.late_tasks)),
        "slippage" => state.edit(cx, |s| s.format_chart(|f| f.show.slippage = !f.show.slippage)),
        "rollup" => state.edit(cx, |s| s.format_chart(|f| f.layout.always_roll_up = !f.layout.always_roll_up)),
        "splits" => state.edit(cx, |s| s.format_chart(|f| f.layout.hide_splits = !f.layout.hide_splits)),
        other => {
            let Some((kind, what)) = other.split_once(':') else { return };
            let what = what.to_string();
            match kind {
                "base" => {
                    let n = what.parse::<u8>().unwrap_or(0).min(aop_core::BASELINE_COUNT as u8 - 1);
                    state.edit(cx, |s| {
                        s.format_chart(|f| f.show.baseline = n);
                        // Picking a baseline is asking to see it.
                        s.show_baseline = true;
                    });
                }
                "path" => state.edit(cx, |s| {
                    s.format_chart(|f| {
                        let path = &mut f.show.task_path;
                        match what.as_str() {
                            "predecessors" => path.predecessors = !path.predecessors,
                            "driving" => path.driving_predecessors = !path.driving_predecessors,
                            "successors" => path.successors = !path.successors,
                            "driven" => path.driven_successors = !path.driven_successors,
                            _ => *path = TaskPath::default(),
                        }
                    })
                }),
                "links" => state.edit(cx, |s| {
                    s.format_chart(|f| {
                        f.layout.link_style = match what.as_str() {
                            "straight" => LinkStyle::Straight,
                            "hidden" => LinkStyle::Hidden,
                            _ => LinkStyle::Elbow,
                        }
                    })
                }),
                "height" => state.edit(cx, |s| {
                    s.format_chart(|f| f.layout.bar_height = step_height(f.layout.bar_height, what == "up"))
                }),
                _ => {}
            }
        }
    }
}

/// The next of Project's bar heights up or down from `now`; 0 is the
/// chart's own, which sits between 10 and 12 points.
fn step_height(now: u8, up: bool) -> u8 {
    let heights = GanttLayout::HEIGHTS;
    let now = if now == 0 { 11 } else { now };
    let next = if up { heights.iter().copied().find(|h| *h > now) } else { heights.iter().rev().copied().find(|h| *h < now) };
    next.unwrap_or(now)
}

impl AppState {
    /// Change how the chart is formatted. The formatting is kept on the plan,
    /// as Project keeps it in the file, so it is an edit like any other: one
    /// undo step, and a patch in the change log for the other copies.
    pub fn format_chart(&mut self, change: impl FnOnce(&mut BarStyleLibrary)) {
        let mut next = self.project.bar_style_rows.clone();
        change(&mut next);
        if next == self.project.bar_style_rows {
            return;
        }
        self.checkpoint_unscripted();
        self.project.bar_style_rows = next;
        self.dirty = true;
    }

    /// Project's Add to Timeline: put the selected tasks on the timeline, or
    /// take them off when every one of them is already there.
    ///
    /// The flag is the plan's (`Task::on_timeline`), so it travels with the
    /// file. The band is shown, so the command is seen to do something.
    pub fn add_to_timeline(&mut self) {
        let rows = self.selection.clone();
        if rows.is_empty() {
            self.note("Select the tasks to add to the timeline first.");
            return;
        }
        let on = !self.selection_on_timeline();
        self.set_on_timeline(&rows, on);
    }

    /// Whether every selected task is on the timeline already, which is
    /// when Add to Timeline becomes Remove from Timeline.
    pub fn selection_on_timeline(&self) -> bool {
        !self.selection.is_empty()
            && self.selection.iter().all(|&row| self.project.tasks.get(row).is_some_and(|t| t.on_timeline))
    }

    /// Put `rows` on the timeline, or take them off it.
    pub fn set_on_timeline(&mut self, rows: &[usize], on: bool) {
        let rows: Vec<usize> = rows
            .iter()
            .copied()
            .filter(|&row| self.project.tasks.get(row).is_some_and(|t| t.on_timeline != on))
            .collect();
        if rows.is_empty() {
            return;
        }
        self.checkpoint_unscripted();
        for &row in &rows {
            if let Some(task) = self.project.tasks.get_mut(row) {
                task.on_timeline = on;
            }
        }
        self.dirty = true;
        self.show_timeline = true;
        let count = rows.len();
        let plural = if count == 1 { "" } else { "s" };
        self.note(if on {
            format!("Added {count} task{plural} to the timeline.")
        } else {
            format!("Took {count} task{plural} off the timeline.")
        });
    }
}

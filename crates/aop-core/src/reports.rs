//! The data behind Microsoft Project's built-in reports.
//!
//! Project 2013 replaced its old printed reports with a Report tab of
//! dashboards: Project Overview, Cost Overview, Resource Overview, Work
//! Overview, and the In Progress set (Late Tasks, Milestone Report, Critical
//! Tasks, Upcoming Tasks), with Resource Cost Overview and Task Cost Overview
//! under Costs. Each one is a few charts and tables over the same fields the
//! sheet shows. This module produces those numbers as plain structs, so the
//! user interface only has to draw them.
//!
//! Every figure reads one `CostSheet` (see `cost`), so cost and work come from
//! the same assignment-by-assignment, rate-table-aware layout the rest of the
//! product uses, and the totals of every report reconcile with each other and
//! with the project by construction. Actuals come from the task's reported
//! actuals (`Task::reported_actual_cost` and `reported_actual_work_minutes`),
//! which fall back to percent complete when nothing was typed, as Project does.
//!
//! "Now" is the status date, or the plan's current date when no status date is
//! set. Project does the same; earned value reads the wall clock instead, but a
//! report that changes overnight by itself is not one a planner can print.
//!
//! Each report rebuilds nothing it can share: `ReportBasis` lays the plan out
//! once and every report reads from it, and nothing here walks the plan more
//! than a constant number of times, so a 150,000-task plan is linear work.

use std::collections::HashMap;

use chrono::{Duration, NaiveDate, NaiveDateTime};

use crate::cost::CostSheet;
use crate::earned_value::{
    combine, project_actual_cost_curve, project_baseline_cost_curve, spread, Period, Timephased,
};
use crate::model::{Project, ResourceId, ResourceKind, Task, TaskId};

/// One row of a report table: a task and the fields the reports show for it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TaskLine {
    pub task: TaskId,
    pub name: String,
    pub start: NaiveDateTime,
    pub finish: NaiveDateTime,
    pub duration_minutes: i64,
    pub percent_complete: u8,
    pub resource_names: String,
    pub baseline_finish: Option<NaiveDateTime>,
    pub total_slack_minutes: i64,
}

/// Cost and work figures for one task, summary rows rolled up.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize)]
pub struct Figures {
    pub cost: f64,
    pub actual_cost: f64,
    pub remaining_cost: f64,
    pub baseline_cost: f64,
    pub work_minutes: f64,
    pub actual_work_minutes: f64,
    pub remaining_work_minutes: f64,
    pub baseline_work_minutes: f64,
}

impl Figures {
    /// Cost Variance, the way Project's field reads: cost less baseline cost,
    /// so overspending is positive.
    pub fn cost_variance(&self) -> f64 {
        self.cost - self.baseline_cost
    }

    pub fn work_variance_minutes(&self) -> f64 {
        self.work_minutes - self.baseline_work_minutes
    }

    fn add(&mut self, other: &Figures) {
        self.cost += other.cost;
        self.actual_cost += other.actual_cost;
        self.remaining_cost += other.remaining_cost;
        self.baseline_cost += other.baseline_cost;
        self.work_minutes += other.work_minutes;
        self.actual_work_minutes += other.actual_work_minutes;
        self.remaining_work_minutes += other.remaining_work_minutes;
        self.baseline_work_minutes += other.baseline_work_minutes;
    }
}

/// A top-level task with its rolled-up figures: the bars of every "status by
/// top-level task" chart.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TopLevelLine {
    pub task: TaskId,
    pub name: String,
    pub percent_complete: u8,
    pub figures: Figures,
}

/// Several cumulative series on one shared axis, so a chart can draw them
/// against each other without lining them up itself.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CumulativeChart {
    pub period: Period,
    /// The first day of each period on the axis.
    pub periods: Vec<NaiveDate>,
    pub series: Vec<Series>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Series {
    pub name: &'static str,
    /// The running total at the end of each period on the axis.
    pub values: Vec<f64>,
}

impl CumulativeChart {
    pub fn series(&self, name: &str) -> Option<&Series> {
        self.series.iter().find(|s| s.name == name)
    }
}

/// Bounded so a plan with a stray date in the year 9999 cannot allocate an
/// axis a million periods long.
const MAX_AXIS: usize = 20_000;

/// Put curves of the same period on one contiguous axis, cumulatively. A curve
/// that has ended holds its total; one not yet begun reads zero.
fn align(period: Period, curves: Vec<(&'static str, Timephased)>) -> CumulativeChart {
    let first = curves.iter().filter_map(|(_, c)| c.entries.first()).map(|e| e.start).min();
    let last = curves.iter().filter_map(|(_, c)| c.entries.last()).map(|e| e.start).max();
    let mut periods = Vec::new();
    if let (Some(first), Some(last)) = (first, last) {
        let mut at = period.start_of(first);
        while at <= last && periods.len() < MAX_AXIS {
            periods.push(at);
            let next = period.next(at);
            if next <= at {
                break;
            }
            at = next;
        }
    }
    let series = curves
        .into_iter()
        .map(|(name, curve)| {
            let mut values = Vec::with_capacity(periods.len());
            let mut entries = curve.entries.iter().peekable();
            let mut running = 0.0;
            for &at in &periods {
                while let Some(entry) = entries.peek() {
                    if period.start_of(entry.start) > at {
                        break;
                    }
                    running = entry.cumulative;
                    entries.next();
                }
                values.push(running);
            }
            Series { name, values }
        })
        .collect();
    CumulativeChart {
        period,
        periods,
        series,
    }
}

// ---- the reports ----------------------------------------------------------

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ProjectOverview {
    pub name: String,
    pub start: NaiveDateTime,
    pub finish: NaiveDateTime,
    pub percent_complete: u8,
    pub as_of: NaiveDateTime,
    /// "% Complete" chart: one bar per top-level task.
    pub top_level: Vec<TopLevelLine>,
    /// "Milestones Due": milestones not yet complete, earliest first.
    pub milestones_due: Vec<TaskLine>,
    /// "Late Tasks": the same list the Late Tasks report shows.
    pub late_tasks: Vec<TaskLine>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CostOverview {
    pub totals: Figures,
    pub percent_complete: u8,
    /// "Cost Overview" chart: cumulative cost, actual cost and baseline cost.
    pub cumulative: CumulativeChart,
    /// "Cost Status" table: one row per top-level task.
    pub top_level: Vec<TopLevelLine>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ResourceLine {
    pub resource: ResourceId,
    pub name: String,
    pub kind: ResourceKind,
    pub max_units: f64,
    /// Minutes for a work resource, units for a material one, nothing for a
    /// cost resource.
    pub work: f64,
    pub actual_work: f64,
    pub remaining_work: f64,
    pub cost: f64,
    pub actual_cost: f64,
    pub remaining_cost: f64,
    pub start: Option<NaiveDateTime>,
    pub finish: Option<NaiveDateTime>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ResourceOverview {
    /// Work resources only: "Resource Stats" and "Resource Status".
    pub resources: Vec<ResourceLine>,
    pub work_minutes: f64,
    pub remaining_work_minutes: f64,
    pub actual_work_minutes: f64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct WorkOverview {
    pub totals: Figures,
    /// "Work Burndown": cumulative work, actual work, baseline work and
    /// remaining cumulative work, in minutes.
    pub burndown: CumulativeChart,
    /// "Work Stats": one row per top-level task.
    pub top_level: Vec<TopLevelLine>,
    /// "Resource Stats": every work resource.
    pub resources: Vec<ResourceLine>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct MilestoneReport {
    /// Past their baseline finish or deadline and not done.
    pub late: Vec<TaskLine>,
    /// Not yet done, earliest first.
    pub upcoming: Vec<TaskLine>,
    pub completed: Vec<TaskLine>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct UpcomingTasks {
    /// "Work completed this week": tasks with work finished in the window
    /// before the status date.
    pub completed_recently: Vec<TaskLine>,
    /// "Task Starting Soon": tasks not started whose start falls in the window
    /// after the status date.
    pub starting_soon: Vec<TaskLine>,
    /// "Remaining Tasks": in progress or not started, finishing after now.
    pub remaining: Vec<TaskLine>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ResourceCostOverview {
    pub totals: Figures,
    /// "Cost Distribution": cost by resource type, work, material and cost.
    pub by_kind: Vec<(ResourceKind, f64)>,
    /// "Cost Status" and the table: every resource that costs anything.
    pub resources: Vec<ResourceLine>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TaskCostOverview {
    pub totals: Figures,
    /// "Cost Status" chart and the "Top Level Tasks" table.
    pub top_level: Vec<TopLevelLine>,
    /// Fixed cost on its own, the slice Project's distribution shows apart
    /// from resource cost.
    pub fixed_cost: f64,
}

/// One plan laid out once, for any number of reports.
pub struct ReportBasis<'a> {
    project: &'a Project,
    sheet: CostSheet,
    /// Per row: own figures for a leaf, rolled-up for a summary.
    figures: Vec<Figures>,
    resources: Vec<ResourceLine>,
    as_of: NaiveDateTime,
    period: Period,
}

impl<'a> ReportBasis<'a> {
    /// Lay the plan out. It should have been scheduled: the reports read
    /// scheduled dates, as Project's do.
    pub fn new(project: &'a Project, period: Period) -> Self {
        let sheet = CostSheet::build(project);
        let figures = row_figures(project, &sheet);
        let resources = resource_lines(project, &sheet);
        Self {
            project,
            sheet,
            figures,
            resources,
            as_of: project.status_date.unwrap_or(project.current_date),
            period,
        }
    }

    pub fn as_of(&self) -> NaiveDateTime {
        self.as_of
    }

    /// The project summary's figures: every leaf, once.
    pub fn totals(&self) -> Figures {
        let mut total = Figures::default();
        for (index, figures) in self.figures.iter().enumerate() {
            if !self.project.is_summary(index) {
                total.add(figures);
            }
        }
        total
    }

    pub fn figures(&self, index: usize) -> Option<&Figures> {
        self.figures.get(index)
    }

    fn line(&self, index: usize) -> TaskLine {
        let task = &self.project.tasks[index];
        TaskLine {
            task: task.id,
            name: task.name.clone(),
            start: task.scheduled.start,
            finish: task.scheduled.finish,
            duration_minutes: task.scheduled.duration_minutes,
            percent_complete: task.percent_complete,
            resource_names: self.project.resource_text(task),
            baseline_finish: task.baselines[0].map(|b| b.finish),
            total_slack_minutes: task.scheduled.total_slack_minutes,
        }
    }

    fn rows(&self) -> impl Iterator<Item = (usize, &Task)> {
        self.project.tasks.iter().enumerate().filter(|(_, t)| t.active)
    }

    fn leaves(&self) -> impl Iterator<Item = (usize, &Task)> {
        self.rows().filter(|(i, _)| !self.project.is_summary(*i))
    }

    fn top_level(&self) -> Vec<TopLevelLine> {
        let top = self.project.tasks.iter().map(|t| t.outline_level).min().unwrap_or(0);
        self.rows()
            .filter(|(_, t)| t.outline_level == top)
            .map(|(index, task)| TopLevelLine {
                task: task.id,
                name: task.name.clone(),
                percent_complete: self.rolled_percent(index),
                figures: self.figures[index],
            })
            .collect()
    }

    /// A summary's % Complete is its leaves' completed duration over their
    /// duration, which is how Project rolls it up.
    fn rolled_percent(&self, index: usize) -> u8 {
        if !self.project.is_summary(index) {
            return self.project.tasks[index].percent_complete;
        }
        let (mut planned, mut done) = (0i64, 0i64);
        for leaf in self.project.descendants(index) {
            if self.project.is_summary(leaf) {
                continue;
            }
            let task = &self.project.tasks[leaf];
            planned += task.duration_minutes;
            done += task.duration_minutes * task.percent_complete as i64 / 100;
        }
        if planned == 0 {
            0
        } else {
            (done * 100 / planned).clamp(0, 100) as u8
        }
    }

    /// Project's Status field reads Late when a task that has not finished
    /// should be further along by the status date than it is: the point its
    /// progress reaches (Stop, or the start when nothing is done) is before
    /// the status date. A task due to start after the status date is not late
    /// however little is done.
    fn is_late(&self, task: &Task) -> bool {
        if task.is_complete() {
            return false;
        }
        let reached = if task.percent_complete == 0 {
            task.scheduled.start
        } else {
            task.stop.unwrap_or_else(|| {
                self.project
                    .calendar
                    .add_minutes(task.scheduled.start, task.completed_minutes())
            })
        };
        task.scheduled.start < self.as_of && reached < self.as_of
    }

    fn sorted(&self, mut indices: Vec<usize>) -> Vec<TaskLine> {
        indices.sort_by_key(|&i| (self.project.tasks[i].scheduled.finish, i));
        indices.into_iter().map(|i| self.line(i)).collect()
    }

    pub fn late_tasks(&self) -> Vec<TaskLine> {
        self.sorted(
            self.leaves()
                .filter(|(_, task)| self.is_late(task))
                .map(|(i, _)| i)
                .collect(),
        )
    }

    pub fn critical_tasks(&self) -> Vec<TaskLine> {
        // Project's Critical Tasks report filters on Critical and leaves out
        // what is finished, since a done task can no longer delay anything.
        self.sorted(
            self.leaves()
                .filter(|(_, task)| task.scheduled.critical && !task.is_complete())
                .map(|(i, _)| i)
                .collect(),
        )
    }

    fn milestones(&self) -> impl Iterator<Item = (usize, &Task)> {
        self.rows().filter(|(i, _)| self.project.is_marker(*i))
    }

    pub fn milestone_report(&self) -> MilestoneReport {
        let late = |task: &Task| {
            let due = match (task.baselines[0].map(|b| b.finish), task.deadline) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            !task.is_complete()
                && (task.scheduled.finish < self.as_of || due.is_some_and(|d| task.scheduled.finish > d))
        };
        MilestoneReport {
            late: self.sorted(self.milestones().filter(|(_, t)| late(t)).map(|(i, _)| i).collect()),
            upcoming: self.sorted(
                self.milestones()
                    .filter(|(_, t)| !t.is_complete())
                    .map(|(i, _)| i)
                    .collect(),
            ),
            completed: self.sorted(
                self.milestones()
                    .filter(|(_, t)| t.is_complete())
                    .map(|(i, _)| i)
                    .collect(),
            ),
        }
    }

    pub fn project_overview(&self) -> ProjectOverview {
        let project = self.project;
        let start = self.leaves().map(|(_, t)| t.scheduled.start).min();
        let finish = self.leaves().map(|(_, t)| t.scheduled.finish).max();
        let (start, finish) = (
            start.unwrap_or(project.start_date),
            finish.unwrap_or(project.start_date),
        );
        ProjectOverview {
            name: project.name.clone(),
            start,
            finish,
            percent_complete: project.percent_complete(),
            as_of: self.as_of,
            top_level: self.top_level(),
            milestones_due: self.milestone_report().upcoming,
            late_tasks: self.late_tasks(),
        }
    }

    pub fn cost_overview(&self) -> CostOverview {
        let period = self.period;
        CostOverview {
            totals: self.totals(),
            percent_complete: self.project.percent_complete(),
            cumulative: align(
                period,
                vec![
                    ("Cumulative Cost", self.sheet.project_cost_curve(period)),
                    ("Actual Cost", project_actual_cost_curve(self.project, period)),
                    ("Baseline Cost", project_baseline_cost_curve(self.project, period)),
                ],
            ),
            top_level: self.top_level(),
        }
    }

    fn work_resources(&self) -> Vec<ResourceLine> {
        self.resources
            .iter()
            .filter(|r| r.kind == ResourceKind::Work)
            .cloned()
            .collect()
    }

    pub fn resource_overview(&self) -> ResourceOverview {
        let resources = self.work_resources();
        ResourceOverview {
            work_minutes: resources.iter().map(|r| r.work).sum(),
            remaining_work_minutes: resources.iter().map(|r| r.remaining_work).sum(),
            actual_work_minutes: resources.iter().map(|r| r.actual_work).sum(),
            resources,
        }
    }

    pub fn work_overview(&self) -> WorkOverview {
        let period = self.period;
        let calendar = &self.project.calendar;
        let mut work = Vec::new();
        let mut actual = Vec::new();
        let mut baseline = Vec::new();
        for (index, task) in self.leaves() {
            if let Some(phasing) = self.sheet.task(index) {
                work.push(phasing.work_curve(period));
            }
            if let Some(b) = task.baselines[0] {
                baseline.push(spread(calendar, b.start, b.finish, b.work_minutes as f64, period));
            }
            if task.has_started() {
                let from = task.actual_start.unwrap_or(task.scheduled.start);
                let to = task
                    .actual_finish
                    .unwrap_or_else(|| calendar.add_minutes(from, task.completed_minutes()))
                    .max(from);
                actual.push(spread(
                    calendar,
                    from,
                    to,
                    self.figures[index].actual_work_minutes,
                    period,
                ));
            }
        }
        let mut burndown = align(
            period,
            vec![
                ("Cumulative Work", combine(period, &work)),
                ("Cumulative Actual Work", combine(period, &actual)),
                ("Cumulative Baseline Work", combine(period, &baseline)),
            ],
        );
        // Remaining cumulative work is what is left to do of the scheduled
        // total once each period's scheduled work is done: the burndown line.
        let total = burndown.series[0].values.last().copied().unwrap_or(0.0);
        let remaining = burndown.series[0].values.iter().map(|v| total - v).collect();
        burndown.series.push(Series {
            name: "Remaining Cumulative Work",
            values: remaining,
        });
        WorkOverview {
            totals: self.totals(),
            burndown,
            top_level: self.top_level(),
            resources: self.work_resources(),
        }
    }

    /// Tasks around the status date, `window_days` either side of it. Project
    /// reports the current week; seven is its default.
    pub fn upcoming_tasks(&self, window_days: i64) -> UpcomingTasks {
        let now = self.as_of;
        let back = now - Duration::days(window_days);
        let ahead = now + Duration::days(window_days);
        let pick = |test: &dyn Fn(&Task) -> bool| {
            self.sorted(self.leaves().filter(|(_, t)| test(t)).map(|(i, _)| i).collect())
        };
        UpcomingTasks {
            completed_recently: pick(&|t| {
                t.is_complete() && {
                    let done = t.actual_finish.unwrap_or(t.scheduled.finish);
                    back <= done && done <= now
                }
            }),
            starting_soon: pick(&|t| {
                !t.has_started() && now <= t.scheduled.start && t.scheduled.start < ahead
            }),
            remaining: pick(&|t| !t.is_complete() && t.scheduled.finish > now),
        }
    }

    pub fn resource_cost_overview(&self) -> ResourceCostOverview {
        let mut by_kind = vec![
            (ResourceKind::Work, 0.0),
            (ResourceKind::Material, 0.0),
            (ResourceKind::Cost, 0.0),
        ];
        for line in &self.resources {
            if let Some(slot) = by_kind.iter_mut().find(|(k, _)| *k == line.kind) {
                slot.1 += line.cost;
            }
        }
        ResourceCostOverview {
            totals: self.totals(),
            by_kind,
            resources: self
                .resources
                .iter()
                .filter(|r| r.cost != 0.0)
                .cloned()
                .collect(),
        }
    }

    pub fn task_cost_overview(&self) -> TaskCostOverview {
        let fixed_cost = self
            .leaves()
            .filter_map(|(i, _)| self.sheet.task(i))
            .map(|phasing| phasing.fixed_cost.total())
            .sum();
        TaskCostOverview {
            totals: self.totals(),
            top_level: self.top_level(),
            fixed_cost,
        }
    }
}

/// Every row's figures in two passes: leaves from the cost sheet and their
/// actuals, then summaries summed over their leaves, deepest first so each
/// summary is a straight sum of the leaves under it.
fn row_figures(project: &Project, sheet: &CostSheet) -> Vec<Figures> {
    let count = project.tasks.len();
    let mut figures = vec![Figures::default(); count];
    for (index, task) in project.tasks.iter().enumerate() {
        if project.is_summary(index) || !task.active {
            continue;
        }
        let cost = sheet.task_cost(index);
        let work = sheet.task_work_minutes(index);
        let actual_cost = actual_or_share(task.actual_cost, cost, task.percent_complete);
        let actual_work =
            actual_or_share(task.actual_work_minutes as f64, work, task.percent_complete);
        let baseline = task.baselines[0];
        figures[index] = Figures {
            cost,
            actual_cost,
            remaining_cost: (cost - actual_cost).max(0.0),
            baseline_cost: baseline.map_or(0.0, |b| b.cost),
            work_minutes: work,
            actual_work_minutes: actual_work,
            remaining_work_minutes: (work - actual_work).max(0.0),
            baseline_work_minutes: baseline.map_or(0.0, |b| b.work_minutes as f64),
        };
    }
    // A running sum by outline level: each leaf adds into every open summary
    // above it, which is linear in the plan rather than a walk per summary.
    let mut open: Vec<usize> = Vec::new();
    for index in 0..count {
        let level = project.tasks[index].outline_level;
        while open
            .last()
            .is_some_and(|&s| project.tasks[s].outline_level >= level)
        {
            open.pop();
        }
        if project.is_summary(index) {
            open.push(index);
        } else {
            let own = figures[index];
            for &summary in &open {
                figures[summary].add(&own);
            }
        }
    }
    figures
}

/// What was typed in, or the share of the planned figure progress implies,
/// the same fallback `Task::reported_actual_cost` uses.
fn actual_or_share(typed: f64, planned: f64, percent: u8) -> f64 {
    if typed != 0.0 {
        typed
    } else {
        planned * percent as f64 / 100.0
    }
}

/// One line per resource, summed in a single pass over the cost sheet.
fn resource_lines(project: &Project, sheet: &CostSheet) -> Vec<ResourceLine> {
    let mut lines: Vec<ResourceLine> = project
        .resources
        .iter()
        .filter(|r| !r.budget)
        .map(|r| ResourceLine {
            resource: r.id,
            name: r.name.clone(),
            kind: r.kind,
            max_units: r.max_units,
            work: 0.0,
            actual_work: 0.0,
            remaining_work: 0.0,
            cost: 0.0,
            actual_cost: 0.0,
            remaining_cost: 0.0,
            start: None,
            finish: None,
        })
        .collect();
    let slot: HashMap<ResourceId, usize> =
        lines.iter().enumerate().map(|(k, l)| (l.resource, k)).collect();

    for (index, task) in project.tasks.iter().enumerate() {
        if !task.active {
            continue;
        }
        let Some(phasing) = sheet.task(index) else {
            continue;
        };
        for placed in &phasing.assignments {
            let Some(&k) = slot.get(&placed.resource) else {
                continue;
            };
            let typed = task.assignments.get(placed.assignment);
            let work = placed.work.total();
            let cost = placed.cost.total();
            let actual_work = actual_or_share(
                typed.map_or(0.0, |a| a.actual_work_minutes as f64),
                work,
                task.percent_complete,
            );
            let actual_cost =
                actual_or_share(typed.map_or(0.0, |a| a.actual_cost), cost, task.percent_complete);
            let line = &mut lines[k];
            line.work += work;
            line.actual_work += actual_work;
            line.remaining_work += (work - actual_work).max(0.0);
            line.cost += cost;
            line.actual_cost += actual_cost;
            line.remaining_cost += (cost - actual_cost).max(0.0);
            let (s, f) = (task.scheduled.start, task.scheduled.finish);
            line.start = Some(line.start.map_or(s, |x| x.min(s)));
            line.finish = Some(line.finish.map_or(f, |x| x.max(f)));
        }
    }
    lines
}

// ------------------------------------------------- the cost and risk reports

/// Project's Cash Flow report: what the plan spends in each period and the
/// running total, against the baseline's running total.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CashFlow {
    pub totals: Figures,
    /// "Cumulative Cost" and "Baseline Cost", running totals on one axis.
    pub cumulative: CumulativeChart,
    /// The scheduled cost falling in each period of `cumulative.periods`
    /// alone: the columns of Project's chart.
    pub per_period: Vec<f64>,
    /// The table under the chart: one row per top-level task.
    pub top_level: Vec<TopLevelLine>,
}

/// A task whose cost has gone past its baseline cost.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct OverrunLine {
    pub task: TaskId,
    pub name: String,
    pub figures: Figures,
}

/// Project's Cost Overruns report. Its filter is Cost Overbudget: Cost
/// greater than Baseline Cost, on a task that has a baseline.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CostOverruns {
    pub totals: Figures,
    /// "Task Cost Variance" chart: every top-level task with its variance,
    /// over or under, so the chart shows where the money went.
    pub top_level: Vec<TopLevelLine>,
    /// The table: every leaf task over its baseline cost, worst first.
    pub tasks: Vec<OverrunLine>,
}

/// A task behind its baseline finish and not yet done.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SlippingLine {
    pub line: TaskLine,
    pub baseline_start: Option<NaiveDateTime>,
    /// Finish less baseline finish in working minutes, as Project's Finish
    /// Variance field reads.
    pub finish_variance_minutes: i64,
}

/// Project's Earned Value Report: PV, EV and AC over time, the variances
/// and the indices drawn from them, and the figures at the status date.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct EarnedValueReport {
    /// The figures at the report's "as of" date. `None` when the plan has no
    /// baseline, because then nothing here is defined.
    pub figures: Option<crate::earned_value::EarnedValue>,
    /// "Planned Value - PV (BCWS)" across the whole baseline, and "Earned
    /// Value - EV (BCWP)" and "Actual Cost - AC (ACWP)" up to the status
    /// period: Project stops those two lines at the status date because
    /// nothing after it has happened yet.
    pub over_time: CumulativeChart,
    /// "Schedule Variance - SV" (EV less PV) and "Cost Variance - CV" (EV
    /// less AC), up to the status period.
    pub variance: CumulativeChart,
    /// "SPI" (EV over PV) and "CPI" (EV over AC), up to the status period.
    pub indices: CumulativeChart,
}

/// One resource booked past what it can give.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct OverallocatedLine {
    pub line: ResourceLine,
    /// Work booked past what the resource offers, in minutes, summed over
    /// every overallocated day: the "Overallocation" bar of Project's chart.
    pub overallocation_minutes: f64,
    /// The first and last instants of the overallocated days.
    pub first: NaiveDateTime,
    pub last: NaiveDateTime,
    /// How many days it is overallocated on.
    pub periods: usize,
}

/// Project's Overallocated Resources report, judged day by day as the
/// Resource Usage view and the leveller judge it by default.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct OverallocatedResources {
    pub resources: Vec<OverallocatedLine>,
}

/// Series names, shared by the engine, the tests and the page that draws
/// them, so a rename cannot leave a chart without its line.
pub const PLANNED_VALUE: &str = "Planned Value - PV (BCWS)";
pub const EARNED_VALUE: &str = "Earned Value - EV (BCWP)";
pub const ACTUAL_COST: &str = "Actual Cost - AC (ACWP)";
pub const SCHEDULE_VARIANCE: &str = "Schedule Variance - SV";
pub const COST_VARIANCE: &str = "Cost Variance - CV";
pub const SPI: &str = "SPI";
pub const CPI: &str = "CPI";

impl ReportBasis<'_> {
    pub fn cash_flow(&self) -> CashFlow {
        let period = self.period;
        let cumulative = align(
            period,
            vec![
                ("Cumulative Cost", self.sheet.project_cost_curve(period)),
                ("Baseline Cost", project_baseline_cost_curve(self.project, period)),
            ],
        );
        let mut before = 0.0;
        let per_period = cumulative.series[0]
            .values
            .iter()
            .map(|&running| {
                let own = running - before;
                before = running;
                own
            })
            .collect();
        CashFlow {
            totals: self.totals(),
            cumulative,
            per_period,
            top_level: self.top_level(),
        }
    }

    /// Cost greater than baseline cost on a task with a baseline: Project's
    /// Cost Overbudget filter, which its Cost Overruns report reads.
    fn over_budget(&self, index: usize) -> bool {
        self.project.tasks[index].baselines[0].is_some()
            && self.figures[index].cost_variance() > COST_TOLERANCE
    }

    pub fn cost_overruns(&self) -> CostOverruns {
        let mut tasks: Vec<OverrunLine> = self
            .leaves()
            .filter(|(index, _)| self.over_budget(*index))
            .map(|(index, task)| OverrunLine {
                task: task.id,
                name: task.name.clone(),
                figures: self.figures[index],
            })
            .collect();
        tasks.sort_by(|a, b| {
            b.figures
                .cost_variance()
                .total_cmp(&a.figures.cost_variance())
                .then(a.task.cmp(&b.task))
        });
        CostOverruns {
            totals: self.totals(),
            top_level: self.top_level(),
            tasks,
        }
    }

    /// Project's Slipping Tasks filter: no actual finish yet, and a finish
    /// later than the baseline finish.
    fn is_slipping(task: &Task) -> bool {
        task.actual_finish.is_none()
            && !task.is_complete()
            && task.baselines[0].is_some_and(|b| task.scheduled.finish > b.finish)
    }

    pub fn slipping_tasks(&self) -> Vec<SlippingLine> {
        let calendar = &self.project.calendar;
        let indices = self
            .leaves()
            .filter(|(_, task)| Self::is_slipping(task))
            .map(|(index, _)| index)
            .collect();
        self.sorted(indices)
            .into_iter()
            .map(|line| {
                let task = self.project.task(line.task);
                let baseline = task.and_then(|t| t.baselines[0]);
                SlippingLine {
                    baseline_start: baseline.map(|b| b.start),
                    finish_variance_minutes: task
                        .and_then(|t| t.finish_variance_minutes(calendar))
                        .unwrap_or(0),
                    line,
                }
            })
            .collect()
    }

    pub fn earned_value(&self) -> EarnedValueReport {
        use crate::earned_value::{project_earned_value, task_earned_value};

        // Earned value is measured at the status date and falls back to the
        // wall clock without one. The reports fall back to the plan's current
        // date instead, so the measure is taken on a copy carrying that date:
        // the figures then agree with the "as of" line above them.
        let measured: std::borrow::Cow<'_, Project> = if self.project.status_date == Some(self.as_of) {
            std::borrow::Cow::Borrowed(self.project)
        } else {
            let mut copy = self.project.clone();
            copy.status_date = Some(self.as_of);
            std::borrow::Cow::Owned(copy)
        };
        let project = measured.as_ref();
        let period = self.period;
        let calendar = &project.calendar;

        // Earned value accrues as the work that earned it was done: each
        // task's BCWP at the status date laid over the time its progress
        // covers, from its actual start to the point its progress reaches.
        let mut earned = Vec::new();
        for (index, task) in self.leaves() {
            if !task.has_started() || task.baselines[0].is_none() {
                continue;
            }
            let Some(value) = task_earned_value(project, index) else {
                continue;
            };
            let from = task.actual_start.unwrap_or(task.scheduled.start);
            let reached = task
                .actual_finish
                .or(task.stop)
                .unwrap_or_else(|| calendar.add_minutes(from, task.completed_minutes()))
                .clamp(from, from.max(self.as_of));
            earned.push(spread(calendar, from, reached, value.earned_value, period));
        }

        let mut over_time = align(
            period,
            vec![
                (PLANNED_VALUE, project_baseline_cost_curve(project, period)),
                (EARNED_VALUE, combine(period, &earned)),
                (ACTUAL_COST, project_actual_cost_curve(project, period)),
            ],
        );
        let status_period = period.start_of(self.as_of.date());
        let reach = over_time.periods.iter().take_while(|d| **d <= status_period).count();
        for series in over_time.series.iter_mut().skip(1) {
            series.values.truncate(reach);
        }

        let pv = &over_time.series[0].values;
        let ev = &over_time.series[1].values;
        let ac = &over_time.series[2].values;
        let pair = |f: &dyn Fn(f64, f64, f64) -> f64| -> Vec<f64> {
            (0..ev.len().min(ac.len())).map(|i| f(pv[i], ev[i], ac[i])).collect()
        };
        let ratio = |n: f64, d: f64| if d.abs() < f64::EPSILON { 0.0 } else { n / d };
        let periods = over_time.periods.clone();
        let variance = CumulativeChart {
            period,
            periods: periods.clone(),
            series: vec![
                Series { name: SCHEDULE_VARIANCE, values: pair(&|pv, ev, _| ev - pv) },
                Series { name: COST_VARIANCE, values: pair(&|_, ev, ac| ev - ac) },
            ],
        };
        let indices = CumulativeChart {
            period,
            periods,
            series: vec![
                Series { name: SPI, values: pair(&|pv, ev, _| ratio(ev, pv)) },
                Series { name: CPI, values: pair(&|_, ev, ac| ratio(ev, ac)) },
            ],
        };
        EarnedValueReport {
            figures: project_earned_value(project),
            over_time,
            variance,
            indices,
        }
    }

    pub fn overallocated_resources(&self) -> OverallocatedResources {
        use crate::availability::{overallocations, LevelBasis};

        let mut by_resource: HashMap<ResourceId, OverallocatedLine> = HashMap::new();
        for overload in overallocations(self.project, LevelBasis::Day) {
            let Some(line) = self.resources.iter().find(|r| r.resource == overload.resource) else {
                continue;
            };
            let over = (overload.booked - overload.available).max(0.0);
            let entry = by_resource.entry(overload.resource).or_insert_with(|| OverallocatedLine {
                line: line.clone(),
                overallocation_minutes: 0.0,
                first: overload.start,
                last: overload.end,
                periods: 0,
            });
            entry.overallocation_minutes += over;
            entry.first = entry.first.min(overload.start);
            entry.last = entry.last.max(overload.end);
            entry.periods += 1;
        }
        // In the order of the resource sheet, as Project lists them.
        let resources = self
            .resources
            .iter()
            .filter_map(|r| by_resource.remove(&r.resource))
            .collect();
        OverallocatedResources { resources }
    }
}

/// Costs are sums of products of rates, so "over budget" allows for the
/// rounding a float sum carries.
const COST_TOLERANCE: f64 = 1e-6;

// ---------------------------------------------------------- designed reports

/// A field a designed report can show, for tasks or for resources. Its own
/// list rather than the sheet's `Field`, so a saved report keeps reading the
/// same when the sheet's columns change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ReportField {
    Name,
    Start,
    Finish,
    Duration,
    PercentComplete,
    Cost,
    ActualCost,
    RemainingCost,
    BaselineCost,
    CostVariance,
    Work,
    ActualWork,
    RemainingWork,
    BaselineWork,
    WorkVariance,
    BaselineStart,
    BaselineFinish,
    FinishVariance,
    TotalSlack,
    ResourceNames,
    /// Resource fields from here on.
    Type,
    MaxUnits,
}

/// What kind of value a field holds, which decides how it is written and
/// whether it can be charted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum Unit {
    Text,
    Date,
    /// Working minutes, shown as a duration.
    Duration,
    /// Minutes of work.
    Work,
    Money,
    Percent,
    /// A plain number: Max Units as a share, 1.0 being 100%.
    Units,
}

impl ReportField {
    pub const ALL: [ReportField; 22] = [
        ReportField::Name,
        ReportField::Start,
        ReportField::Finish,
        ReportField::Duration,
        ReportField::PercentComplete,
        ReportField::Cost,
        ReportField::ActualCost,
        ReportField::RemainingCost,
        ReportField::BaselineCost,
        ReportField::CostVariance,
        ReportField::Work,
        ReportField::ActualWork,
        ReportField::RemainingWork,
        ReportField::BaselineWork,
        ReportField::WorkVariance,
        ReportField::BaselineStart,
        ReportField::BaselineFinish,
        ReportField::FinishVariance,
        ReportField::TotalSlack,
        ReportField::ResourceNames,
        ReportField::Type,
        ReportField::MaxUnits,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ReportField::Name => "Name",
            ReportField::Start => "Start",
            ReportField::Finish => "Finish",
            ReportField::Duration => "Duration",
            ReportField::PercentComplete => "% Complete",
            ReportField::Cost => "Cost",
            ReportField::ActualCost => "Actual Cost",
            ReportField::RemainingCost => "Remaining Cost",
            ReportField::BaselineCost => "Baseline Cost",
            ReportField::CostVariance => "Cost Variance",
            ReportField::Work => "Work",
            ReportField::ActualWork => "Actual Work",
            ReportField::RemainingWork => "Remaining Work",
            ReportField::BaselineWork => "Baseline Work",
            ReportField::WorkVariance => "Work Variance",
            ReportField::BaselineStart => "Baseline Start",
            ReportField::BaselineFinish => "Baseline Finish",
            ReportField::FinishVariance => "Finish Variance",
            ReportField::TotalSlack => "Total Slack",
            ReportField::ResourceNames => "Resource Names",
            ReportField::Type => "Type",
            ReportField::MaxUnits => "Max Units",
        }
    }

    pub fn unit(self) -> Unit {
        match self {
            ReportField::Name | ReportField::ResourceNames | ReportField::Type => Unit::Text,
            ReportField::Start
            | ReportField::Finish
            | ReportField::BaselineStart
            | ReportField::BaselineFinish => Unit::Date,
            ReportField::Duration | ReportField::FinishVariance | ReportField::TotalSlack => Unit::Duration,
            ReportField::PercentComplete => Unit::Percent,
            ReportField::Cost
            | ReportField::ActualCost
            | ReportField::RemainingCost
            | ReportField::BaselineCost
            | ReportField::CostVariance => Unit::Money,
            ReportField::Work
            | ReportField::ActualWork
            | ReportField::RemainingWork
            | ReportField::BaselineWork
            | ReportField::WorkVariance => Unit::Work,
            ReportField::MaxUnits => Unit::Units,
        }
    }

    /// Whether a chart can plot it: anything measured, nothing written.
    pub fn is_numeric(self) -> bool {
        !matches!(self.unit(), Unit::Text | Unit::Date)
    }

    /// Whether a report over `source` has this field.
    pub fn applies_to(self, source: ReportSource) -> bool {
        match source {
            ReportSource::Tasks => !matches!(self, ReportField::Type | ReportField::MaxUnits),
            ReportSource::Resources => matches!(
                self,
                ReportField::Name
                    | ReportField::Type
                    | ReportField::MaxUnits
                    | ReportField::Start
                    | ReportField::Finish
                    | ReportField::Cost
                    | ReportField::ActualCost
                    | ReportField::RemainingCost
                    | ReportField::Work
                    | ReportField::ActualWork
                    | ReportField::RemainingWork
            ),
        }
    }
}

/// Whether a chart or table lists tasks or resources, as Project's Field
/// List chooses between the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ReportSource {
    #[default]
    Tasks,
    Resources,
}

/// The filters Project's Field List offers for a report, the task ones and
/// the resource ones in one list. A filter for the other kind of row shows
/// everything, which is what Project does with a filter that does not apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ReportFilter {
    #[default]
    All,
    ActiveTasks,
    CompletedTasks,
    IncompleteTasks,
    NotStarted,
    CriticalTasks,
    LateTasks,
    SlippingTasks,
    Milestones,
    SummaryTasks,
    CostOverbudget,
    WorkResources,
    MaterialResources,
    CostResources,
    Overallocated,
}

impl ReportFilter {
    pub const ALL: [ReportFilter; 15] = [
        ReportFilter::All,
        ReportFilter::ActiveTasks,
        ReportFilter::CompletedTasks,
        ReportFilter::IncompleteTasks,
        ReportFilter::NotStarted,
        ReportFilter::CriticalTasks,
        ReportFilter::LateTasks,
        ReportFilter::SlippingTasks,
        ReportFilter::Milestones,
        ReportFilter::SummaryTasks,
        ReportFilter::CostOverbudget,
        ReportFilter::WorkResources,
        ReportFilter::MaterialResources,
        ReportFilter::CostResources,
        ReportFilter::Overallocated,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ReportFilter::All => "All",
            ReportFilter::ActiveTasks => "In Progress Tasks",
            ReportFilter::CompletedTasks => "Completed Tasks",
            ReportFilter::IncompleteTasks => "Incomplete Tasks",
            ReportFilter::NotStarted => "Tasks Not Started",
            ReportFilter::CriticalTasks => "Critical",
            ReportFilter::LateTasks => "Late Tasks",
            ReportFilter::SlippingTasks => "Slipping Tasks",
            ReportFilter::Milestones => "Milestones",
            ReportFilter::SummaryTasks => "Summary Tasks",
            ReportFilter::CostOverbudget => "Cost Overbudget",
            ReportFilter::WorkResources => "Resources - Work",
            ReportFilter::MaterialResources => "Resources - Material",
            ReportFilter::CostResources => "Resources - Cost",
            ReportFilter::Overallocated => "Overallocated Resources",
        }
    }

    pub fn applies_to(self, source: ReportSource) -> bool {
        let resource = matches!(
            self,
            ReportFilter::WorkResources
                | ReportFilter::MaterialResources
                | ReportFilter::CostResources
                | ReportFilter::Overallocated
        );
        self == ReportFilter::All || resource == (source == ReportSource::Resources)
    }
}

/// How a chart draws its numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ChartType {
    /// Horizontal bars side by side, Project's default "Clustered Bar".
    #[default]
    Bar,
    StackedBar,
    /// Vertical columns side by side.
    Column,
    /// One slice per row, of the first field only.
    Pie,
}

impl ChartType {
    pub const ALL: [ChartType; 4] = [ChartType::Bar, ChartType::StackedBar, ChartType::Column, ChartType::Pie];

    pub fn label(self) -> &'static str {
        match self {
            ChartType::Bar => "Clustered Bar",
            ChartType::StackedBar => "Stacked Bar",
            ChartType::Column => "Clustered Column",
            ChartType::Pie => "Pie",
        }
    }
}

/// What one box on a designed report is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ElementKind {
    Chart,
    Table,
    #[default]
    Text,
}

/// One chart, table or text box on a designed report, with the settings
/// Project's Field List pane gives it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReportElement {
    #[serde(default)]
    pub kind: ElementKind,
    #[serde(default)]
    pub title: String,
    /// A text box's text.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default)]
    pub source: ReportSource,
    /// The table's columns in order, or the chart's series. A chart takes
    /// its categories from the row names and plots the measured fields.
    #[serde(default)]
    pub fields: Vec<ReportField>,
    #[serde(default)]
    pub filter: ReportFilter,
    /// Project's Outline Level choice: 0 shows every level, 1 the top-level
    /// tasks only, 2 those and their children, and so on.
    #[serde(default)]
    pub outline_level: u8,
    /// Sort by this field, if any, descending when `sort_descending`.
    #[serde(default)]
    pub sort: Option<ReportField>,
    #[serde(default)]
    pub sort_descending: bool,
    #[serde(default)]
    pub chart: ChartType,
}

impl ReportElement {
    /// A text box, as Project's Report Design > Text Box inserts.
    pub fn text(title: &str, text: &str) -> Self {
        Self {
            kind: ElementKind::Text,
            title: title.to_string(),
            text: text.to_string(),
            source: ReportSource::Tasks,
            fields: Vec::new(),
            filter: ReportFilter::All,
            outline_level: 0,
            sort: None,
            sort_descending: false,
            chart: ChartType::Bar,
        }
    }

    /// A chart as Project's New Report > Chart starts one: Actual Work,
    /// Remaining Work and Work for the top-level tasks.
    pub fn chart(title: &str) -> Self {
        Self {
            kind: ElementKind::Chart,
            fields: vec![ReportField::ActualWork, ReportField::RemainingWork, ReportField::Work],
            outline_level: 1,
            ..Self::text(title, "")
        }
    }

    /// A table as Project's New Report > Table starts one: Name, Start,
    /// Finish and % Complete for the top-level tasks.
    pub fn table(title: &str) -> Self {
        Self {
            kind: ElementKind::Table,
            fields: vec![
                ReportField::Name,
                ReportField::Start,
                ReportField::Finish,
                ReportField::PercentComplete,
            ],
            outline_level: 1,
            ..Self::text(title, "")
        }
    }
}

/// Project's New Report starting points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewReport {
    Blank,
    Chart,
    Table,
    Comparison,
}

impl NewReport {
    pub const ALL: [NewReport; 4] = [NewReport::Blank, NewReport::Chart, NewReport::Table, NewReport::Comparison];

    pub fn label(self) -> &'static str {
        match self {
            NewReport::Blank => "Blank",
            NewReport::Chart => "Chart",
            NewReport::Table => "Table",
            NewReport::Comparison => "Comparison",
        }
    }
}

/// A report the planner designed under New Report, as opposed to the
/// built-in ones above, which are worked out and never stored.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReportDesign {
    pub name: String,
    /// Which of Project's starting points it began from: "Blank", "Chart",
    /// "Table" or "Comparison". A Comparison sets its first two charts side
    /// by side.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<ReportElement>,
}

impl ReportDesign {
    /// A new report the way Project lays each starting point out: every one
    /// has the report's name as a title text box, then a chart, a table, two
    /// charts side by side, or nothing more.
    pub fn new(name: &str, start: NewReport) -> Self {
        let mut elements = vec![ReportElement::text(name, "")];
        match start {
            NewReport::Blank => {}
            NewReport::Chart => elements.push(ReportElement::chart("Chart")),
            NewReport::Table => elements.push(ReportElement::table("Table")),
            NewReport::Comparison => {
                elements.push(ReportElement::chart("Chart 1"));
                elements.push(ReportElement::chart("Chart 2"));
            }
        }
        Self {
            name: name.to_string(),
            kind: start.label().to_string(),
            elements,
        }
    }

    pub fn is_comparison(&self) -> bool {
        self.kind == NewReport::Comparison.label()
    }
}

/// The reports the planner designed, kept with the plan as Project keeps
/// them.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct ReportLibrary {
    #[serde(default)]
    pub designs: Vec<ReportDesign>,
}

impl ReportLibrary {
    /// Whether nothing has been designed, so a saved plan need not carry it.
    pub fn is_empty(&self) -> bool {
        self.designs.is_empty()
    }

    /// A name no report in the library has yet: `base`, then `base 2` and
    /// on, as Project numbers "Report1", "Report2".
    pub fn unused_name(&self, base: &str) -> String {
        let taken = |name: &str| self.designs.iter().any(|d| d.name.eq_ignore_ascii_case(name));
        if !taken(base) {
            return base.to_string();
        }
        (2..)
            .map(|n| format!("{base} {n}"))
            .find(|name| !taken(name))
            .unwrap_or_else(|| base.to_string())
    }
}

/// One value of a designed report's cell.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum ReportValue {
    Text(String),
    Date(NaiveDateTime),
    /// Working minutes.
    Duration(i64),
    /// Minutes of work, or units for a material resource.
    Work(f64),
    Money(f64),
    Percent(f64),
    Units(f64),
    /// A count with no unit of its own: a material resource's work, which
    /// is in its own units (tons, yards) rather than in time.
    Quantity(f64),
    /// A field the row has no value for: a baseline field on a task with no
    /// baseline. Project writes "NA".
    Missing,
}

impl ReportValue {
    /// The number a chart plots, for the measured kinds.
    pub fn number(&self) -> Option<f64> {
        match self {
            ReportValue::Duration(minutes) => Some(*minutes as f64),
            ReportValue::Work(v)
            | ReportValue::Money(v)
            | ReportValue::Percent(v)
            | ReportValue::Units(v)
            | ReportValue::Quantity(v) => Some(*v),
            ReportValue::Text(_) | ReportValue::Date(_) | ReportValue::Missing => None,
        }
    }

    /// The order a sort puts values in: missing last, numbers and dates by
    /// size, text by its letters ignoring case.
    fn order(&self, other: &ReportValue) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self, other) {
            (ReportValue::Missing, ReportValue::Missing) => Ordering::Equal,
            (ReportValue::Missing, _) => Ordering::Greater,
            (_, ReportValue::Missing) => Ordering::Less,
            (ReportValue::Date(a), ReportValue::Date(b)) => a.cmp(b),
            (ReportValue::Text(a), ReportValue::Text(b)) => a.to_lowercase().cmp(&b.to_lowercase()),
            (a, b) => a
                .number()
                .unwrap_or(0.0)
                .total_cmp(&b.number().unwrap_or(0.0)),
        }
    }
}

/// One box of a designed report, worked out.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum BuiltElement {
    Text {
        title: String,
        text: String,
    },
    Table {
        title: String,
        columns: Vec<ReportField>,
        rows: Vec<Vec<ReportValue>>,
    },
    Chart {
        title: String,
        chart: ChartType,
        /// The measured fields, one series each.
        series: Vec<ReportField>,
        /// One per row: its name and a value per series.
        categories: Vec<(String, Vec<f64>)>,
    },
}

impl ReportBasis<'_> {
    /// Work out every box of a designed report.
    pub fn designed(&self, design: &ReportDesign) -> Vec<BuiltElement> {
        // The overallocation pass is the one expensive extra, so it is only
        // paid for when a box filters on it.
        let overallocated: Option<Vec<ResourceId>> = design
            .elements
            .iter()
            .any(|e| e.source == ReportSource::Resources && e.filter == ReportFilter::Overallocated)
            .then(|| {
                self.overallocated_resources()
                    .resources
                    .iter()
                    .map(|r| r.line.resource)
                    .collect()
            });
        design
            .elements
            .iter()
            .map(|element| self.element(element, overallocated.as_deref()))
            .collect()
    }

    fn element(&self, element: &ReportElement, overallocated: Option<&[ResourceId]>) -> BuiltElement {
        let title = element.title.clone();
        match element.kind {
            ElementKind::Text => BuiltElement::Text {
                title,
                text: element.text.clone(),
            },
            ElementKind::Table => {
                let columns: Vec<ReportField> = element
                    .fields
                    .iter()
                    .copied()
                    .filter(|f| f.applies_to(element.source))
                    .collect();
                let rows = self
                    .element_rows(element, overallocated)
                    .into_iter()
                    .map(|row| columns.iter().map(|&f| self.value(row, f)).collect())
                    .collect();
                BuiltElement::Table { title, columns, rows }
            }
            ElementKind::Chart => {
                let mut series: Vec<ReportField> = element
                    .fields
                    .iter()
                    .copied()
                    .filter(|f| f.is_numeric() && f.applies_to(element.source))
                    .collect();
                if element.chart == ChartType::Pie {
                    series.truncate(1);
                }
                let categories = self
                    .element_rows(element, overallocated)
                    .into_iter()
                    .map(|row| {
                        let name = match self.value(row, ReportField::Name) {
                            ReportValue::Text(name) => name,
                            _ => String::new(),
                        };
                        let values = series
                            .iter()
                            .map(|&f| self.value(row, f).number().unwrap_or(0.0))
                            .collect();
                        (name, values)
                    })
                    .collect();
                BuiltElement::Chart {
                    title,
                    chart: element.chart,
                    series,
                    categories,
                }
            }
        }
    }

    /// The rows a box lists, filtered, cut to its outline level and sorted.
    fn element_rows(&self, element: &ReportElement, overallocated: Option<&[ResourceId]>) -> Vec<Row> {
        let filter = if element.filter.applies_to(element.source) {
            element.filter
        } else {
            ReportFilter::All
        };
        let mut rows: Vec<Row> = match element.source {
            ReportSource::Tasks => {
                let top = self.project.tasks.iter().map(|t| t.outline_level).min().unwrap_or(0);
                self.rows()
                    .filter(|(_, t)| {
                        element.outline_level == 0
                            || t.outline_level.saturating_sub(top) < u16::from(element.outline_level)
                    })
                    .filter(|(index, task)| self.task_passes(*index, task, filter))
                    .map(|(index, _)| Row::Task(index))
                    .collect()
            }
            ReportSource::Resources => self
                .resources
                .iter()
                .enumerate()
                .filter(|(_, line)| match filter {
                    ReportFilter::WorkResources => line.kind == ResourceKind::Work,
                    ReportFilter::MaterialResources => line.kind == ResourceKind::Material,
                    ReportFilter::CostResources => line.kind == ResourceKind::Cost,
                    ReportFilter::Overallocated => overallocated.is_some_and(|ids| ids.contains(&line.resource)),
                    _ => true,
                })
                .map(|(k, _)| Row::Resource(k))
                .collect(),
        };
        if let Some(field) = element.sort.filter(|f| f.applies_to(element.source)) {
            // A stable sort, so rows that tie keep the plan's own order.
            rows.sort_by(|a, b| {
                let order = self.value(*a, field).order(&self.value(*b, field));
                if element.sort_descending {
                    order.reverse()
                } else {
                    order
                }
            });
        }
        rows
    }

    fn task_passes(&self, index: usize, task: &Task, filter: ReportFilter) -> bool {
        let summary = self.project.is_summary(index);
        match filter {
            ReportFilter::ActiveTasks => task.has_started() && !task.is_complete(),
            ReportFilter::CompletedTasks => task.is_complete(),
            ReportFilter::IncompleteTasks => !task.is_complete(),
            ReportFilter::NotStarted => !task.has_started(),
            ReportFilter::CriticalTasks => task.scheduled.critical,
            ReportFilter::LateTasks => !summary && self.is_late(task),
            ReportFilter::SlippingTasks => Self::is_slipping(task),
            ReportFilter::Milestones => self.project.is_marker(index),
            ReportFilter::SummaryTasks => summary,
            ReportFilter::CostOverbudget => self.over_budget(index),
            _ => true,
        }
    }

    fn value(&self, row: Row, field: ReportField) -> ReportValue {
        match row {
            Row::Task(index) => self.task_value(index, field),
            Row::Resource(k) => self.resource_value(&self.resources[k], field),
        }
    }

    fn task_value(&self, index: usize, field: ReportField) -> ReportValue {
        let task = &self.project.tasks[index];
        let f = &self.figures[index];
        let baseline = task.baselines[0];
        let percent = if self.project.is_summary(index) {
            self.rolled_percent(index)
        } else {
            task.percent_complete
        };
        let with_baseline = |value: f64, make: fn(f64) -> ReportValue| {
            if baseline.is_some() {
                make(value)
            } else {
                ReportValue::Missing
            }
        };
        match field {
            ReportField::Name => ReportValue::Text(task.name.clone()),
            ReportField::Start => ReportValue::Date(task.scheduled.start),
            ReportField::Finish => ReportValue::Date(task.scheduled.finish),
            ReportField::Duration => ReportValue::Duration(task.scheduled.duration_minutes),
            ReportField::PercentComplete => ReportValue::Percent(f64::from(percent)),
            ReportField::Cost => ReportValue::Money(f.cost),
            ReportField::ActualCost => ReportValue::Money(f.actual_cost),
            ReportField::RemainingCost => ReportValue::Money(f.remaining_cost),
            ReportField::BaselineCost => with_baseline(f.baseline_cost, ReportValue::Money),
            ReportField::CostVariance => ReportValue::Money(f.cost_variance()),
            ReportField::Work => ReportValue::Work(f.work_minutes),
            ReportField::ActualWork => ReportValue::Work(f.actual_work_minutes),
            ReportField::RemainingWork => ReportValue::Work(f.remaining_work_minutes),
            ReportField::BaselineWork => with_baseline(f.baseline_work_minutes, ReportValue::Work),
            ReportField::WorkVariance => ReportValue::Work(f.work_variance_minutes()),
            ReportField::BaselineStart => baseline.map_or(ReportValue::Missing, |b| ReportValue::Date(b.start)),
            ReportField::BaselineFinish => baseline.map_or(ReportValue::Missing, |b| ReportValue::Date(b.finish)),
            ReportField::FinishVariance => task
                .finish_variance_minutes(&self.project.calendar)
                .map_or(ReportValue::Missing, ReportValue::Duration),
            ReportField::TotalSlack => ReportValue::Duration(task.scheduled.total_slack_minutes),
            ReportField::ResourceNames => ReportValue::Text(self.project.resource_text(task)),
            ReportField::Type | ReportField::MaxUnits => ReportValue::Missing,
        }
    }

    fn resource_value(&self, line: &ResourceLine, field: ReportField) -> ReportValue {
        let date = |at: Option<NaiveDateTime>| at.map_or(ReportValue::Missing, ReportValue::Date);
        // Work is minutes for a person or a machine, the resource's own units
        // for a material, and nothing at all for a cost resource.
        let work = |value: f64| match line.kind {
            ResourceKind::Work => ReportValue::Work(value),
            ResourceKind::Material => ReportValue::Quantity(value),
            ResourceKind::Cost => ReportValue::Missing,
        };
        match field {
            ReportField::Name => ReportValue::Text(line.name.clone()),
            ReportField::Type => ReportValue::Text(line.kind.label().to_string()),
            ReportField::MaxUnits => ReportValue::Units(line.max_units),
            ReportField::Start => date(line.start),
            ReportField::Finish => date(line.finish),
            ReportField::Cost => ReportValue::Money(line.cost),
            ReportField::ActualCost => ReportValue::Money(line.actual_cost),
            ReportField::RemainingCost => ReportValue::Money(line.remaining_cost),
            ReportField::Work => work(line.work),
            ReportField::ActualWork => work(line.actual_work),
            ReportField::RemainingWork => work(line.remaining_work),
            _ => ReportValue::Missing,
        }
    }
}

/// A row of a designed report: a task by its index in the plan, or a
/// resource by its index in the basis's resource lines.
#[derive(Debug, Clone, Copy)]
enum Row {
    Task(usize),
    Resource(usize),
}

// ---------------------------------------------------------- Compare Projects

/// How a row of a comparison report stands, the legend Project's Compare
/// Projects report draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum Standing {
    /// In the current version only.
    Added,
    /// In the previous version only.
    Removed,
    /// In both, with something different.
    Changed,
    /// In both and the same.
    Same,
}

impl Standing {
    pub fn label(self) -> &'static str {
        match self {
            Standing::Added => "Only in the current version",
            Standing::Removed => "Only in the previous version",
            Standing::Changed => "Different in the two versions",
            Standing::Same => "The same in both",
        }
    }
}

/// The figures a comparison shows for a task in one version.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct TaskFigures {
    pub start: NaiveDateTime,
    pub finish: NaiveDateTime,
    pub duration_minutes: i64,
    pub work_minutes: f64,
    pub cost: f64,
    pub percent_complete: u8,
    pub outline_level: u16,
}

/// One task of a comparison: both versions and Project's "Diff" columns,
/// current less previous.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TaskComparison {
    /// Tasks are matched by their unique ID, as Project matches them.
    pub id: TaskId,
    pub name: String,
    pub previous_name: Option<String>,
    pub standing: Standing,
    pub current: Option<TaskFigures>,
    pub previous: Option<TaskFigures>,
    /// In working minutes of the current version's calendar.
    pub start_diff_minutes: Option<i64>,
    pub finish_diff_minutes: Option<i64>,
    pub duration_diff_minutes: Option<i64>,
    pub work_diff_minutes: Option<f64>,
    pub cost_diff: Option<f64>,
    /// How many authored changes `compare::compare` found on the task:
    /// fields, links and assignments a planner typed.
    pub authored_changes: usize,
}

/// The figures a comparison shows for a resource in one version.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct ResourceFigures {
    pub work: f64,
    pub cost: f64,
    pub max_units: f64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ResourceComparison {
    pub id: ResourceId,
    pub name: String,
    pub kind: ResourceKind,
    pub standing: Standing,
    pub current: Option<ResourceFigures>,
    pub previous: Option<ResourceFigures>,
}

/// Project's Compare Projects report: every task and resource of both
/// versions with how it stands, the project's own finish and cost against
/// each other, and the authored differences in words.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ProjectComparison {
    pub current_name: String,
    pub previous_name: String,
    pub current_finish: NaiveDateTime,
    pub previous_finish: NaiveDateTime,
    pub current_cost: f64,
    pub previous_cost: f64,
    pub tasks: Vec<TaskComparison>,
    pub resources: Vec<ResourceComparison>,
    /// What `compare::summarise` says about the authored differences.
    pub summary: String,
    pub differences: Vec<crate::compare::Difference>,
}

/// Compare two versions of a plan, as Project's Compare Projects does: the
/// previous version is the one the current one is measured against. Both
/// should have been scheduled.
pub fn compare_projects(previous: &Project, current: &Project) -> ProjectComparison {
    use crate::compare::{compare, summarise};

    let differences = compare(previous, current);
    let mut authored: HashMap<TaskId, usize> = HashMap::new();
    for difference in &differences {
        if let Some(task) = difference.task() {
            *authored.entry(task).or_default() += 1;
        }
    }

    let before = ReportBasis::new(previous, Period::Month);
    let after = ReportBasis::new(current, Period::Month);
    let figures = |basis: &ReportBasis, index: usize| {
        let task = &basis.project.tasks[index];
        let f = basis.figures[index];
        TaskFigures {
            start: task.scheduled.start,
            finish: task.scheduled.finish,
            duration_minutes: task.scheduled.duration_minutes,
            work_minutes: f.work_minutes,
            cost: f.cost,
            percent_complete: if basis.project.is_summary(index) {
                basis.rolled_percent(index)
            } else {
                task.percent_complete
            },
            outline_level: task.outline_level,
        }
    };
    let old_row: HashMap<TaskId, usize> = previous.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
    let new_ids: std::collections::HashSet<TaskId> = current.tasks.iter().map(|t| t.id).collect();
    let calendar = &current.calendar;

    let removed = |index: usize| -> TaskComparison {
        let task = &previous.tasks[index];
        TaskComparison {
            id: task.id,
            name: task.name.clone(),
            previous_name: Some(task.name.clone()),
            standing: Standing::Removed,
            current: None,
            previous: Some(figures(&before, index)),
            start_diff_minutes: None,
            finish_diff_minutes: None,
            duration_diff_minutes: None,
            work_diff_minutes: None,
            cost_diff: None,
            authored_changes: 0,
        }
    };
    // Tasks the current version dropped go back where they were: after the
    // task that came before them in the previous version.
    let trailing_removed = |from: usize| -> Vec<TaskComparison> {
        (from..previous.tasks.len())
            .take_while(|&i| !new_ids.contains(&previous.tasks[i].id))
            .map(removed)
            .collect()
    };

    let mut tasks = trailing_removed(0);
    for (index, task) in current.tasks.iter().enumerate() {
        let now = figures(&after, index);
        let Some(&old_index) = old_row.get(&task.id) else {
            tasks.push(TaskComparison {
                id: task.id,
                name: task.name.clone(),
                previous_name: None,
                standing: Standing::Added,
                current: Some(now),
                previous: None,
                start_diff_minutes: None,
                finish_diff_minutes: None,
                duration_diff_minutes: None,
                work_diff_minutes: None,
                cost_diff: None,
                authored_changes: authored.get(&task.id).copied().unwrap_or(0),
            });
            continue;
        };
        let then = figures(&before, old_index);
        let old = &previous.tasks[old_index];
        let start = calendar.work_minutes_between(then.start, now.start);
        let finish = calendar.work_minutes_between(then.finish, now.finish);
        let duration = now.duration_minutes - then.duration_minutes;
        let work = now.work_minutes - then.work_minutes;
        let cost = now.cost - then.cost;
        let changes = authored.get(&task.id).copied().unwrap_or(0);
        let same = changes == 0
            && old.name == task.name
            && start == 0
            && finish == 0
            && duration == 0
            && work.abs() < COST_TOLERANCE
            && cost.abs() < COST_TOLERANCE
            && now.percent_complete == then.percent_complete;
        tasks.push(TaskComparison {
            id: task.id,
            name: task.name.clone(),
            previous_name: Some(old.name.clone()),
            standing: if same { Standing::Same } else { Standing::Changed },
            current: Some(now),
            previous: Some(then),
            start_diff_minutes: Some(start),
            finish_diff_minutes: Some(finish),
            duration_diff_minutes: Some(duration),
            work_diff_minutes: Some(work),
            cost_diff: Some(cost),
            authored_changes: changes,
        });
        tasks.extend(trailing_removed(old_index + 1));
    }

    let resource_figures = |line: &ResourceLine| ResourceFigures {
        work: line.work,
        cost: line.cost,
        max_units: line.max_units,
    };
    let old_resources: HashMap<ResourceId, &ResourceLine> =
        before.resources.iter().map(|r| (r.resource, r)).collect();
    let mut resources: Vec<ResourceComparison> = after
        .resources
        .iter()
        .map(|line| {
            let now = resource_figures(line);
            let then = old_resources.get(&line.resource).map(|old| resource_figures(old));
            let renamed = old_resources.get(&line.resource).is_some_and(|old| old.name != line.name);
            let standing = match then {
                None => Standing::Added,
                Some(then)
                    if !renamed
                        && (then.work - now.work).abs() < COST_TOLERANCE
                        && (then.cost - now.cost).abs() < COST_TOLERANCE
                        && (then.max_units - now.max_units).abs() < COST_TOLERANCE =>
                {
                    Standing::Same
                }
                Some(_) => Standing::Changed,
            };
            ResourceComparison {
                id: line.resource,
                name: line.name.clone(),
                kind: line.kind,
                standing,
                current: Some(now),
                previous: then,
            }
        })
        .collect();
    let new_resources: std::collections::HashSet<ResourceId> = after.resources.iter().map(|r| r.resource).collect();
    resources.extend(
        before
            .resources
            .iter()
            .filter(|line| !new_resources.contains(&line.resource))
            .map(|line| ResourceComparison {
                id: line.resource,
                name: line.name.clone(),
                kind: line.kind,
                standing: Standing::Removed,
                current: None,
                previous: Some(resource_figures(line)),
            }),
    );

    let finish = |basis: &ReportBasis, project: &Project| {
        basis.leaves().map(|(_, t)| t.scheduled.finish).max().unwrap_or(project.start_date)
    };
    ProjectComparison {
        current_name: current.name.clone(),
        previous_name: previous.name.clone(),
        current_finish: finish(&after, current),
        previous_finish: finish(&before, previous),
        current_cost: after.totals().cost,
        previous_cost: before.totals().cost,
        tasks,
        resources,
        summary: summarise(&differences).sentence(),
        differences,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Assignment, Link};
    use crate::schedule::schedule;
    use crate::MINUTES_PER_DAY;

    const DAY: i64 = MINUTES_PER_DAY;

    fn at(d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 1, d)
            .unwrap()
            .and_hms_opt(h, 0, 0)
            .unwrap()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    /// Two phases, two resources, a material, a fixed cost and a milestone,
    /// baselined and then half done.
    fn plan() -> (Project, Vec<TaskId>) {
        let mut project = Project::blank(at(5, 8));
        let ada = project.add_resource("Ada");
        let bob = project.add_resource("Bob");
        let concrete = project.add_resource("Concrete");
        for r in &mut project.resources {
            r.standard_rate = match r.name.as_str() {
                "Ada" => 50.0,
                "Bob" => 30.0,
                _ => 10.0,
            };
            if r.name == "Concrete" {
                r.kind = ResourceKind::Material;
            }
        }
        let design = project.push_task("Design", 0);
        let a = project.push_task("Spec", 2 * DAY);
        let b = project.push_task("Review", DAY);
        let build = project.push_task("Build", 0);
        let c = project.push_task("Pour", 3 * DAY);
        let m = project.push_task("Handover", 0);
        for id in [a, b, c, m] {
            project.task_mut(id).unwrap().outline_level = 1;
        }
        project.task_mut(a).unwrap().assignments.push(Assignment::new(ada, 1.0));
        project.task_mut(b).unwrap().assignments.push(Assignment::new(bob, 0.5));
        let pour = project.task_mut(c).unwrap();
        pour.assignments.push(Assignment::new(bob, 1.0));
        pour.assignments.push(Assignment::new(concrete, 20.0));
        pour.fixed_cost = 500.0;
        project.add_link(Link::finish_to_start(a, b));
        project.add_link(Link::finish_to_start(b, c));
        project.add_link(Link::finish_to_start(c, m));
        schedule(&mut project).unwrap();
        project.set_baseline();
        project.task_mut(a).unwrap().percent_complete = 100;
        project.task_mut(c).unwrap().percent_complete = 50;
        project.status_date = Some(at(8, 8));
        schedule(&mut project).unwrap();
        (project, vec![design, a, b, build, c, m])
    }

    #[test]
    fn report_totals_match_the_project_s() {
        let (project, ids) = plan();
        let basis = ReportBasis::new(&project, Period::Day);
        let totals = basis.totals();

        // Hand-worked: Spec 16h x 50 = 800, Review 4h x 30 = 120, Pour
        // 24h x 30 + 20 x 10 + 500 fixed = 1420. 2340 in all, 44 hours.
        assert!(close(totals.cost, 2340.0), "{totals:?}");
        assert!(close(totals.cost, project.total_cost()));
        assert!(close(totals.work_minutes, project.total_work_minutes() as f64));
        assert!(close(totals.work_minutes, 44.0 * 60.0));
        assert!(close(totals.baseline_cost, 2340.0));
        // Spec all done, Pour half: 800 + 710 actual.
        assert!(close(totals.actual_cost, 1510.0));
        assert!(close(totals.actual_cost + totals.remaining_cost, totals.cost));
        assert_eq!(totals.cost_variance(), 0.0);
        assert_eq!(totals.work_variance_minutes(), 0.0);

        // The top-level rows add up to the project.
        let cost = basis.cost_overview();
        let by_top: f64 = cost.top_level.iter().map(|l| l.figures.cost).sum();
        assert!(close(by_top, totals.cost));
        assert_eq!(cost.top_level.len(), 2);
        assert_eq!(cost.top_level[0].task, ids[0]);
        assert_eq!(cost.top_level[0].percent_complete, 66, "2 of 3 days done");
        assert!(close(basis.figures(0).unwrap().cost, 920.0));

        // The cumulative curves finish on the totals.
        let curve = &cost.cumulative;
        let last = |name| *curve.series(name).unwrap().values.last().unwrap();
        assert!(close(last("Cumulative Cost"), totals.cost));
        assert!(close(last("Baseline Cost"), totals.baseline_cost));
        assert!(close(last("Actual Cost"), totals.actual_cost));
        assert!(curve.series.iter().all(|s| s.values.len() == curve.periods.len()));

        // Resource cost plus fixed cost is the project cost.
        let resources = basis.resource_cost_overview();
        let by_resource: f64 = resources.resources.iter().map(|r| r.cost).sum();
        let tasks = basis.task_cost_overview();
        assert!(close(tasks.fixed_cost, 500.0));
        assert!(close(by_resource + tasks.fixed_cost, totals.cost));
        let kinds: f64 = resources.by_kind.iter().map(|(_, c)| c).sum();
        assert!(close(kinds, by_resource));
        assert!(close(tasks.totals.cost, resources.totals.cost));

        // Resource work is task work.
        let overview = basis.resource_overview();
        assert!(close(overview.work_minutes, totals.work_minutes));
        assert!(close(
            overview.actual_work_minutes + overview.remaining_work_minutes,
            overview.work_minutes
        ));
        assert_eq!(overview.resources.len(), 2, "the material is not staffed");
        let bob = &overview.resources[1];
        assert_eq!((bob.start, bob.finish), (Some(at(7, 8)), Some(at(12, 17))));
    }

    #[test]
    fn the_work_burndown_runs_down_to_nothing() {
        let (project, _) = plan();
        let basis = ReportBasis::new(&project, Period::Week);
        let work = basis.work_overview();
        let series = |name| &work.burndown.series(name).unwrap().values;
        let total = work.totals.work_minutes;
        assert!(close(*series("Cumulative Work").last().unwrap(), total));
        assert!(close(*series("Cumulative Baseline Work").last().unwrap(), total));
        assert!(close(
            *series("Cumulative Actual Work").last().unwrap(),
            work.totals.actual_work_minutes
        ));
        let remaining = series("Remaining Cumulative Work");
        assert!(close(*remaining.last().unwrap(), 0.0));
        assert!(remaining.windows(2).all(|w| w[0] >= w[1]));
        assert_eq!(work.top_level.len(), 2);
        assert_eq!(work.resources.len(), 2);
    }

    #[test]
    fn the_in_progress_reports_pick_the_right_tasks() {
        let (mut project, ids) = plan();
        let (review, pour, handover) = (ids[2], ids[4], ids[5]);
        // Thursday morning. Review ran Wednesday and nobody marked it, so it
        // is late; Pour has not begun and is not.
        project.status_date = Some(at(8, 8));
        let basis = ReportBasis::new(&project, Period::Day);
        assert_eq!(basis.as_of(), at(8, 8));

        let late: Vec<TaskId> = basis.late_tasks().iter().map(|l| l.task).collect();
        assert_eq!(late, vec![review]);

        let critical: Vec<TaskId> = basis.critical_tasks().iter().map(|l| l.task).collect();
        assert!(!critical.contains(&ids[1]), "Spec is done");
        assert!(critical.contains(&pour));

        let milestones = basis.milestone_report();
        assert_eq!(milestones.upcoming[0].task, handover);
        assert!(milestones.completed.is_empty());
        assert!(milestones.late.is_empty());

        let overview = basis.project_overview();
        assert_eq!(overview.milestones_due.len(), 1);
        assert_eq!(overview.late_tasks[0].task, review);
        assert_eq!(overview.late_tasks[0].resource_names, "Bob[50%]");
        assert_eq!(overview.percent_complete, project.percent_complete());
        assert_eq!(overview.finish, project.tasks[5].scheduled.finish);

        let upcoming = basis.upcoming_tasks(7);
        assert_eq!(upcoming.completed_recently.iter().map(|l| l.task).collect::<Vec<_>>(), vec![ids[1]]);
        assert!(upcoming.starting_soon.iter().all(|l| l.task != review));
        assert!(upcoming.remaining.iter().any(|l| l.task == pour));

        // A milestone past its deadline is late.
        project.task_mut(handover).unwrap().deadline = Some(at(6, 17));
        let basis = ReportBasis::new(&project, Period::Day);
        assert_eq!(basis.milestone_report().late[0].task, handover);
    }

    #[test]
    fn cash_flow_columns_add_up_to_the_running_total() {
        let (project, _) = plan();
        let basis = ReportBasis::new(&project, Period::Day);
        let flow = basis.cash_flow();
        assert_eq!(flow.per_period.len(), flow.cumulative.periods.len());
        let spent: f64 = flow.per_period.iter().sum();
        assert!(close(spent, flow.totals.cost), "{spent} against {}", flow.totals.cost);
        let running = &flow.cumulative.series("Cumulative Cost").unwrap().values;
        let mut sum = 0.0;
        for (own, total) in flow.per_period.iter().zip(running) {
            sum += own;
            assert!(close(sum, *total));
        }
        let baseline = flow.cumulative.series("Baseline Cost").unwrap();
        assert!(close(*baseline.values.last().unwrap(), flow.totals.baseline_cost));
        assert_eq!(flow.top_level.len(), 2);
    }

    #[test]
    fn cost_overruns_list_the_tasks_over_their_baseline_cost() {
        let (mut project, ids) = plan();
        // Ada's rate goes up after the baseline was saved, so Spec costs more
        // than it was budgeted at; nothing else moves.
        project.resources.iter_mut().find(|r| r.name == "Ada").unwrap().standard_rate = 60.0;
        schedule(&mut project).unwrap();
        let basis = ReportBasis::new(&project, Period::Day);
        let overruns = basis.cost_overruns();
        let tasks: Vec<TaskId> = overruns.tasks.iter().map(|l| l.task).collect();
        assert_eq!(tasks, vec![ids[1]]);
        // 16 hours at 10 more an hour.
        assert!(close(overruns.tasks[0].figures.cost_variance(), 160.0));
        assert!(close(overruns.top_level[0].figures.cost_variance(), 160.0));
        assert!(close(overruns.top_level[1].figures.cost_variance(), 0.0));
    }

    #[test]
    fn slipping_tasks_finish_after_their_baseline_finish() {
        let (mut project, ids) = plan();
        // Review takes a day longer than baselined, pushing Pour and the
        // handover a day; Spec is done and cannot slip.
        project.task_mut(ids[2]).unwrap().duration_minutes = 2 * DAY;
        schedule(&mut project).unwrap();
        let basis = ReportBasis::new(&project, Period::Day);
        let slipping = basis.slipping_tasks();
        let tasks: Vec<TaskId> = slipping.iter().map(|l| l.line.task).collect();
        assert_eq!(tasks, vec![ids[2], ids[4], ids[5]]);
        assert!(slipping.iter().all(|l| l.finish_variance_minutes == DAY));
        assert!(slipping.iter().all(|l| l.baseline_start.is_some()));
    }

    #[test]
    fn earned_value_over_time_ends_on_the_status_date_figures() {
        let (project, _) = plan();
        let basis = ReportBasis::new(&project, Period::Day);
        let report = basis.earned_value();
        let figures = report.figures.expect("the plan is baselined");
        let expected = crate::earned_value::project_earned_value(&project).unwrap();
        assert!(close(figures.earned_value, expected.earned_value));

        let chart = &report.over_time;
        let series = |name| &chart.series(name).unwrap().values;
        // PV runs the whole baseline; EV and AC stop at the status date.
        assert_eq!(series(PLANNED_VALUE).len(), chart.periods.len());
        assert!(close(*series(PLANNED_VALUE).last().unwrap(), figures.bac));
        let status = project.status_date.unwrap().date();
        let reach = chart.periods.iter().filter(|d| **d <= status).count();
        assert_eq!(series(EARNED_VALUE).len(), reach);
        assert_eq!(series(ACTUAL_COST).len(), reach);
        assert!(close(*series(EARNED_VALUE).last().unwrap(), figures.earned_value));
        assert!(series(EARNED_VALUE).windows(2).all(|w| w[0] <= w[1] + 1e-9));

        // The variance and index lines are read off the same three.
        let at = reach - 1;
        let sv = report.variance.series(SCHEDULE_VARIANCE).unwrap().values[at];
        assert!(close(sv, series(EARNED_VALUE)[at] - series(PLANNED_VALUE)[at]));
        let cpi = report.indices.series(CPI).unwrap().values[at];
        assert!(close(cpi, series(EARNED_VALUE)[at] / series(ACTUAL_COST)[at]));
    }

    #[test]
    fn earned_value_needs_a_baseline() {
        let mut project = Project::blank(at(5, 8));
        project.push_task("Alone", DAY);
        schedule(&mut project).unwrap();
        let report = ReportBasis::new(&project, Period::Day).earned_value();
        assert!(report.figures.is_none());
    }

    #[test]
    fn overallocated_resources_are_measured_day_by_day() {
        let (mut project, _) = plan();
        // Bob at half time reviews on Wednesday; painting him in full time
        // from Monday to Wednesday books him for twelve hours that day.
        let bob = project.resources.iter().find(|r| r.name == "Bob").unwrap().id;
        let paint = project.push_task("Paint", 3 * DAY);
        project.task_mut(paint).unwrap().assignments.push(Assignment::new(bob, 1.0));
        schedule(&mut project).unwrap();
        let basis = ReportBasis::new(&project, Period::Day);
        let report = basis.overallocated_resources();
        assert_eq!(report.resources.len(), 1);
        let line = &report.resources[0];
        assert_eq!(line.line.name, "Bob");
        assert_eq!(line.periods, 1);
        assert!(close(line.overallocation_minutes, 4.0 * 60.0), "{line:?}");
        assert_eq!(line.first.date(), at(7, 8).date());
    }

    #[test]
    fn designed_reports_filter_sort_and_chart_the_plan() {
        let (project, ids) = plan();
        let basis = ReportBasis::new(&project, Period::Day);
        let mut design = ReportDesign::new("Mine", NewReport::Table);
        assert_eq!(design.elements.len(), 2);
        assert_eq!(design.elements[0].kind, ElementKind::Text);

        // The default table: the top-level tasks with Name, Start, Finish and
        // % Complete.
        let built = basis.designed(&design);
        let BuiltElement::Table { columns, rows, .. } = &built[1] else {
            panic!("a table");
        };
        assert_eq!(columns.len(), 4);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], ReportValue::Text("Design".into()));
        assert_eq!(rows[0][3], ReportValue::Percent(66.0));

        // Every level, milestones only.
        let table = &mut design.elements[1];
        table.outline_level = 0;
        table.filter = ReportFilter::Milestones;
        table.fields = vec![ReportField::Name, ReportField::BaselineFinish];
        let built = basis.designed(&design);
        let BuiltElement::Table { rows, .. } = &built[1] else {
            panic!("a table");
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], ReportValue::Text("Handover".into()));
        assert_eq!(rows[0][1], ReportValue::Date(project.task(ids[5]).unwrap().baselines[0].unwrap().finish));

        // A chart of cost for the leaves, dearest first; Name is never a
        // series because it cannot be measured.
        design.elements.push(ReportElement {
            kind: ElementKind::Chart,
            fields: vec![ReportField::Name, ReportField::Cost],
            outline_level: 0,
            filter: ReportFilter::IncompleteTasks,
            sort: Some(ReportField::Cost),
            sort_descending: true,
            ..ReportElement::chart("Cost")
        });
        let built = basis.designed(&design);
        let BuiltElement::Chart { series, categories, .. } = &built[2] else {
            panic!("a chart");
        };
        assert_eq!(series, &vec![ReportField::Cost]);
        assert_eq!(categories[0].0, "Build");
        assert!(close(categories[0].1[0], 1420.0));
        assert!(categories.windows(2).all(|w| w[0].1[0] >= w[1].1[0]));
        assert!(categories.iter().all(|(name, _)| name != "Spec"), "Spec is complete");

        // Resources, work only.
        design.elements.push(ReportElement {
            kind: ElementKind::Table,
            source: ReportSource::Resources,
            fields: vec![ReportField::Name, ReportField::Type, ReportField::Duration, ReportField::Work],
            filter: ReportFilter::WorkResources,
            ..ReportElement::table("People")
        });
        let built = basis.designed(&design);
        let BuiltElement::Table { columns, rows, .. } = &built[3] else {
            panic!("a table");
        };
        assert_eq!(columns.len(), 3, "Duration is not a resource field");
        assert_eq!(rows.len(), 2);
        let ReportValue::Work(minutes) = rows[1][2] else {
            panic!("Bob's work");
        };
        assert!(close(minutes, 28.0 * 60.0));
    }

    #[test]
    fn a_saved_report_design_reads_back_and_an_old_one_still_opens() {
        let design = ReportDesign::new("Costs", NewReport::Comparison);
        assert!(design.is_comparison());
        let text = serde_json::to_string(&design).unwrap();
        let back: ReportDesign = serde_json::from_str(&text).unwrap();
        assert_eq!(back, design);
        // What P0 saved before elements existed.
        let old: ReportDesign = serde_json::from_str(r#"{"name":"Old","kind":"Blank"}"#).unwrap();
        assert!(old.elements.is_empty());

        let mut library = ReportLibrary::default();
        assert_eq!(library.unused_name("Report"), "Report");
        library.designs.push(ReportDesign::new("Report", NewReport::Blank));
        library.designs.push(ReportDesign::new("Report 2", NewReport::Blank));
        assert_eq!(library.unused_name("Report"), "Report 3");

        // Through the plan file and back, with every setting changed.
        let (mut project, _) = plan();
        let mut design = ReportDesign::new("Saved", NewReport::Chart);
        design.elements[1] = ReportElement {
            source: ReportSource::Resources,
            filter: ReportFilter::Overallocated,
            sort: Some(ReportField::Cost),
            sort_descending: true,
            chart: ChartType::Pie,
            ..design.elements[1].clone()
        };
        project.report_designs.designs.push(design);
        let bytes = crate::persist::to_bytes(&project).unwrap();
        let back = crate::persist::from_bytes(&bytes).unwrap();
        assert_eq!(back.report_designs, project.report_designs);
    }

    #[test]
    fn compare_projects_matches_tasks_by_unique_id() {
        let (base, ids) = plan();
        let mut previous = base.clone();
        let extra = previous.push_task("Extra", DAY);
        schedule(&mut previous).unwrap();

        let mut current = base.clone();
        let added = current.push_task("New", DAY);
        current.task_mut(added).unwrap().id = 99;
        current.task_mut(ids[4]).unwrap().duration_minutes = 4 * DAY;
        schedule(&mut current).unwrap();

        let report = compare_projects(&previous, &current);
        let standing = |id: TaskId| report.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(standing(ids[1]).standing, Standing::Same);
        assert_eq!(standing(extra).standing, Standing::Removed);
        assert_eq!(standing(99).standing, Standing::Added);
        let pour = standing(ids[4]);
        assert_eq!(pour.standing, Standing::Changed);
        assert_eq!(pour.duration_diff_minutes, Some(DAY));
        assert_eq!(pour.finish_diff_minutes, Some(DAY));
        assert!(pour.authored_changes > 0);
        // The handover moved because Pour did: a change, though nobody typed
        // anything on it.
        let handover = standing(ids[5]);
        assert_eq!(handover.standing, Standing::Changed);
        assert_eq!(handover.authored_changes, 0);

        // Every task of both versions, once, in the current version's order
        // with the dropped task where it was.
        assert_eq!(report.tasks.len(), base.tasks.len() + 2);
        let order: Vec<TaskId> = report.tasks.iter().map(|t| t.id).collect();
        assert_eq!(&order[..6], &ids[..]);
        assert_eq!(order[6], extra);
        assert_eq!(order[7], 99);
        assert!(close(report.current_cost - report.previous_cost, 30.0 * 8.0 + 0.0));
        assert!(report.resources.iter().all(|r| r.standing != Standing::Removed));
        assert!(!report.summary.is_empty());
    }
}

//! The time-phased half of Task Usage and Resource Usage: Work, Cost, Actual
//! Work and Baseline Work per task, assignment and resource, bucketed by the
//! chart's own timescale.
//!
//! Everything is read from one `cost::CostSheet`, the same layout the reports
//! and the cost columns use, so a usage cell and a report agree to the cent.
//! The sheet is laid out once per change to the plan. The curves of a row are
//! worked out the first time the row is drawn and kept, because a summary's
//! curve is the sum of everything under it and a usage view redraws for every
//! movement of the pointer.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use chrono::{NaiveDate, NaiveDateTime};

use crate::availability::{LevelBasis, max_units_at, overallocations};
use crate::cost::{CostSheet, row_calendar};
use crate::earned_value::{Period, Timephased, combine, spread};
use super::filter::{ResourceFilterApplied, ResourceView};
use crate::{Assignment, Project, Resource, ResourceId, ResourceKind};


/// One of the detail rows a usage view can show under each line: the
/// choices of Project's Format tab Details group and its Add Details dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Detail {
    Work,
    ActualWork,
    CumulativeWork,
    OvertimeWork,
    BaselineWork,
    Cost,
    ActualCost,
    BaselineCost,
    /// Work booked past what the resource offers in the period. Project
    /// keeps it on resources only, so other lines leave it blank.
    Overallocation,
    /// Working time the resource offers in the period that nothing books.
    /// A resource field too.
    RemainingAvailability,
}

impl Detail {
    pub const ALL: [Detail; 10] = [
        Detail::Work,
        Detail::ActualWork,
        Detail::CumulativeWork,
        Detail::OvertimeWork,
        Detail::BaselineWork,
        Detail::Cost,
        Detail::ActualCost,
        Detail::BaselineCost,
        Detail::Overallocation,
        Detail::RemainingAvailability,
    ];

    /// Project's names for the details, as the Details column shows them.
    pub fn label(self) -> &'static str {
        match self {
            Detail::Work => "Work",
            Detail::ActualWork => "Act. Work",
            Detail::CumulativeWork => "Cum. Work",
            Detail::OvertimeWork => "Ovt. Work",
            Detail::BaselineWork => "Baseline Work",
            Detail::Cost => "Cost",
            Detail::ActualCost => "Act. Cost",
            Detail::BaselineCost => "Baseline Cost",
            Detail::Overallocation => "Overalloc.",
            Detail::RemainingAvailability => "Rem. Avail.",
        }
    }

    /// Whether the detail is money rather than time.
    pub fn is_money(self) -> bool {
        matches!(self, Detail::Cost | Detail::ActualCost | Detail::BaselineCost)
    }

    /// Whether a cell of this detail can be typed into. Project takes typed
    /// work on task and assignment lines and spreads nothing else by hand
    /// here, so only Work is offered.
    pub fn is_editable(self) -> bool {
        self == Detail::Work
    }
}

/// A line of a usage view, by what its curves are read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    /// A task, or a summary and everything under it.
    Task(usize),
    /// One assignment of a task, by its position in the task's list.
    Assignment { task: usize, assignment: usize },
    /// A resource across the plan.
    Resource(ResourceId),
    /// One resource's booking on one task.
    Booking { resource: ResourceId, task: usize },
}

/// The most columns a usage view draws: years of days is past what anyone
/// scrolls through, and a stray date in 2099 must not allocate a century.
pub const MAX_COLUMNS: usize = 1500;

pub struct Phasing {
    pub period: Period,
    /// The first day of each column.
    pub periods: Vec<NaiveDate>,
    sheet: CostSheet,
    /// Each resource's assignments, as (task row, position in the task's
    /// phasing), gathered in one pass so a resource's curve does not walk
    /// the whole plan.
    bookings: HashMap<ResourceId, Vec<(usize, usize)>>,
    /// The stretches each resource is booked past what it offers, judged on
    /// the leveling basis.
    overloads: HashMap<ResourceId, Vec<(NaiveDateTime, NaiveDateTime)>>,
    cache: RefCell<Curves>,
}

/// Curves already worked out, by what they are of and which detail.
type Curves = HashMap<(Key, Detail), Rc<Vec<f64>>>;

impl Phasing {
    pub fn build(project: &Project, period: Period, basis: LevelBasis) -> Self {
        let (first, last) = super::scale::chart_range(project);
        let mut periods = Vec::new();
        let mut at = period.start_of(first);
        while at <= last && periods.len() < MAX_COLUMNS {
            periods.push(at);
            let next = period.next(at);
            if next <= at {
                break;
            }
            at = next;
        }
        let sheet = CostSheet::build(project);
        let mut bookings: HashMap<ResourceId, Vec<(usize, usize)>> = HashMap::new();
        for index in 0..project.tasks.len() {
            if let Some(phasing) = sheet.task(index) {
                for (position, a) in phasing.assignments.iter().enumerate() {
                    bookings.entry(a.resource).or_default().push((index, position));
                }
            }
        }
        let mut overloads: HashMap<ResourceId, Vec<(NaiveDateTime, NaiveDateTime)>> = HashMap::new();
        for o in overallocations(project, basis) {
            overloads.entry(o.resource).or_default().push((o.start, o.end));
        }
        Self { period, periods, sheet, bookings, overloads, cache: RefCell::new(HashMap::new()) }
    }

    /// The project summary's Budget Cost.
    pub fn budget_cost(&self) -> f64 {
        self.sheet.budget_cost()
    }

    /// The project summary's Budget Work, in minutes.
    pub fn budget_work_minutes(&self) -> f64 {
        self.sheet.budget_work_minutes()
    }

    pub fn is_overallocated(&self, resource: ResourceId) -> bool {
        self.overloads.contains_key(&resource)
    }

    /// How many resources are overallocated, and in how many stretches.
    pub fn overload_counts(&self) -> (usize, usize) {
        (self.overloads.len(), self.overloads.values().map(Vec::len).sum())
    }

    /// Whether the resource is overbooked at any time inside column `column`.
    pub fn overloaded_in(&self, resource: ResourceId, column: usize) -> bool {
        let (Some(start), Some(stretches)) = (self.periods.get(column), self.overloads.get(&resource)) else {
            return false;
        };
        let from = start.and_hms_opt(0, 0, 0).unwrap_or_default();
        let to = self.period.next(*start).and_hms_opt(0, 0, 0).unwrap_or_default();
        stretches.iter().any(|(s, e)| *s < to && *e > from)
    }

    /// A line's values for one detail, one per column.
    pub fn values(&self, project: &Project, key: Key, detail: Detail) -> Rc<Vec<f64>> {
        if let Some(hit) = self.cache.borrow().get(&(key, detail)) {
            return hit.clone();
        }
        let values = Rc::new(match detail {
            // Derived from other rows column by column, so the derived row and
            // the rows it comes from can never disagree.
            Detail::CumulativeWork => cumulative(&self.values(project, key, Detail::Work)),
            Detail::Overallocation | Detail::RemainingAvailability => match key {
                Key::Resource(id) => {
                    let work = self.values(project, key, Detail::Work);
                    let capacity = self.capacity(project, id);
                    let (over, left) = over_and_left(&work, &capacity);
                    if detail == Detail::Overallocation { over } else { left }
                }
                _ => vec![0.0; self.periods.len()],
            },
            _ => self.align(&self.curve(project, key, detail)),
        });
        self.cache.borrow_mut().insert((key, detail), values.clone());
        values
    }

    /// The working minutes a resource offers in each column: its own
    /// calendar's working time each day, times the units it is available at
    /// that day. Material and cost resources offer no time at all.
    pub fn capacity(&self, project: &Project, id: ResourceId) -> Vec<f64> {
        let Some(resource) = project.resource(id).filter(|r| r.kind == ResourceKind::Work) else {
            return vec![0.0; self.periods.len()];
        };
        let calendar = crate::effective::resource_calendar(project, id);
        self.periods
            .iter()
            .map(|&start| capacity_minutes(&calendar, resource, start, self.period.next(start)))
            .collect()
    }

    /// The first day of each column and the first day after it.
    pub fn column_span(&self, column: usize) -> Option<(NaiveDate, NaiveDate)> {
        let start = *self.periods.get(column)?;
        Some((start, self.period.next(start)))
    }

    fn align(&self, curve: &Timephased) -> Vec<f64> {
        let mut out = vec![0.0; self.periods.len()];
        for entry in &curve.entries {
            let start = self.period.start_of(entry.start);
            if let Ok(column) = self.periods.binary_search(&start) {
                out[column] += entry.value;
            }
        }
        out
    }

    /// The leaves a task row stands for.
    fn leaves(project: &Project, index: usize) -> Vec<usize> {
        if project.is_summary(index) {
            project.descendants(index).filter(|&i| !project.is_summary(i)).collect()
        } else {
            vec![index]
        }
    }

    /// Where a leaf's actual work stops: its actual finish, or as far into
    /// it as its percent complete reaches.
    fn actual_until(project: &Project, index: usize) -> Option<NaiveDateTime> {
        let task = project.tasks.get(index)?;
        if !task.has_started() {
            return None;
        }
        Some(task.actual_finish.unwrap_or_else(|| {
            let from = task.actual_start.unwrap_or(task.scheduled.start);
            row_calendar(project, index).add_minutes(from, task.completed_minutes())
        }))
    }

    /// One assignment's work or cost curve, by day.
    fn assignment(&self, task: usize, position: usize) -> Option<&crate::cost::AssignmentPhasing> {
        self.sheet.task(task)?.assignments.get(position)
    }

    fn curve(&self, project: &Project, key: Key, detail: Detail) -> Timephased {
        let period = self.period;
        // Every (task row, assignment position) pair the line adds up.
        let pairs: Vec<(usize, usize)> = match key {
            Key::Task(index) => Self::leaves(project, index)
                .into_iter()
                .flat_map(|leaf| {
                    let n = self.sheet.task(leaf).map_or(0, |p| p.assignments.len());
                    (0..n).map(move |position| (leaf, position))
                })
                .collect(),
            Key::Assignment { task, assignment } => self
                .sheet
                .task(task)
                .and_then(|p| p.assignments.iter().position(|a| a.assignment == assignment))
                .map(|position| vec![(task, position)])
                .unwrap_or_default(),
            Key::Resource(id) => self.bookings.get(&id).cloned().unwrap_or_default(),
            Key::Booking { resource, task } => self
                .bookings
                .get(&resource)
                .map(|all| all.iter().copied().filter(|(t, _)| *t == task).collect())
                .unwrap_or_default(),
        };
        let work_of = |&(task, position): &(usize, usize)| {
            self.assignment(task, position).filter(|a| a.kind == ResourceKind::Work).map(|a| a.work.clone())
        };
        match detail {
            Detail::Work => {
                let curves: Vec<Timephased> = pairs.iter().filter_map(work_of).collect();
                combine(period, &curves)
            }
            Detail::Cost => {
                let mut curves: Vec<Timephased> =
                    pairs.iter().filter_map(|&(t, p)| self.assignment(t, p).map(|a| a.cost.clone())).collect();
                // A task's own fixed cost belongs on its line, not on any one
                // resource's.
                if let Key::Task(index) = key {
                    for leaf in Self::leaves(project, index) {
                        if let Some(phasing) = self.sheet.task(leaf) {
                            curves.push(phasing.fixed_cost.clone());
                        }
                    }
                }
                combine(period, &curves)
            }
            Detail::ActualWork => {
                let curves: Vec<Timephased> = pairs
                    .iter()
                    .filter_map(|pair| {
                        let until = Self::actual_until(project, pair.0)?;
                        let calendar = row_calendar(project, pair.0);
                        work_of(pair).map(|curve| curve.until(&calendar, until))
                    })
                    .collect();
                combine(period, &curves)
            }
            Detail::ActualCost => {
                // Cost incurred so far is the cost curve up to where the
                // actual work stops, as Project's Actual Cost is when costs
                // are calculated from actuals.
                let mut curves: Vec<Timephased> = pairs
                    .iter()
                    .filter_map(|&(task, position)| {
                        let until = Self::actual_until(project, task)?;
                        let calendar = row_calendar(project, task);
                        self.assignment(task, position).map(|a| a.cost.until(&calendar, until))
                    })
                    .collect();
                if let Key::Task(index) = key {
                    for leaf in Self::leaves(project, index) {
                        if let (Some(phasing), Some(until)) = (self.sheet.task(leaf), Self::actual_until(project, leaf)) {
                            curves.push(phasing.fixed_cost.until(&row_calendar(project, leaf), until));
                        }
                    }
                }
                combine(period, &curves)
            }
            Detail::OvertimeWork => {
                // Overtime is a part of the assignment's work, not extra time
                // on top: it falls where the work falls, in proportion.
                let curves: Vec<Timephased> = pairs
                    .iter()
                    .filter_map(|&(task, position)| {
                        let phased = self.assignment(task, position).filter(|a| a.kind == ResourceKind::Work)?;
                        let overtime = project.tasks.get(task)?.assignments.get(phased.assignment)?.overtime_work_minutes;
                        let total = phased.work.total();
                        (overtime > 0 && total > 0.0)
                            .then(|| scaled(&phased.work, (overtime as f64).min(total) / total))
                    })
                    .collect();
                combine(period, &curves)
            }
            Detail::BaselineWork | Detail::BaselineCost => {
                // A baseline is kept per task, so a line below a task gets the
                // task's baseline in proportion to its share of the work.
                let mut curves = Vec::new();
                let mut by_task: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
                for pair in &pairs {
                    by_task.entry(pair.0).or_default().push(*pair);
                }
                let whole_task = matches!(key, Key::Task(_));
                for (task, mine) in by_task {
                    let Some(base) = project.tasks.get(task).and_then(|t| t.baselines[0].as_ref()) else {
                        continue;
                    };
                    let share = if whole_task {
                        1.0
                    } else {
                        let total = self.sheet.task_work_minutes(task);
                        let own: f64 = mine.iter().filter_map(work_of).map(|c| c.total()).sum();
                        if total > 0.0 { own / total } else { 0.0 }
                    };
                    let calendar = row_calendar(project, task);
                    let quantity = if detail == Detail::BaselineCost { base.cost } else { base.work_minutes as f64 };
                    curves.push(spread(&calendar, base.start, base.finish, quantity * share, period));
                }
                combine(period, &curves)
            }
            // Worked out from the other rows in `values`, never from a curve.
            Detail::CumulativeWork | Detail::Overallocation | Detail::RemainingAvailability => Timephased::empty(period),
        }
    }
}

/// A curve with every value multiplied by `factor`.
fn scaled(curve: &Timephased, factor: f64) -> Timephased {
    let mut out = curve.clone();
    for entry in &mut out.entries {
        entry.value *= factor;
        entry.cumulative *= factor;
    }
    out
}

/// The running total of a row, as Project's Cumulative Work shows it.
pub fn cumulative(values: &[f64]) -> Vec<f64> {
    values
        .iter()
        .scan(0.0, |sum, value| {
            *sum += value;
            Some(*sum)
        })
        .collect()
}

/// Overallocation and Remaining Availability, column by column: work past
/// what the resource offers, and what it offers that nothing books. One of
/// the two is always zero.
pub fn over_and_left(work: &[f64], capacity: &[f64]) -> (Vec<f64>, Vec<f64>) {
    work.iter()
        .zip(capacity)
        .map(|(work, capacity)| ((work - capacity).max(0.0), (capacity - work).max(0.0)))
        .unzip()
}

/// The working minutes a work resource offers in `[from, to)`: each day's
/// working time on its calendar times its units available that day.
///
/// Availability is read at midday, because Project's availability periods
/// run from the start of their first day to the end of their last, and a
/// day's working time all falls inside whichever period holds its middle.
pub fn capacity_minutes(
    calendar: &crate::WorkCalendar,
    resource: &crate::Resource,
    from: NaiveDate,
    to: NaiveDate,
) -> f64 {
    let mut total = 0.0;
    let mut day = from;
    while day < to {
        let minutes = calendar.minutes_in_day(day);
        if minutes > 0 {
            let midday = day.and_hms_opt(12, 0, 0).unwrap_or_default();
            total += minutes as f64 * max_units_at(resource, midday);
        }
        day = day.succ_opt().unwrap_or(to);
    }
    total
}

/// A column's heading at the timescale the columns are cut by.
pub fn column_label(period: Period, start: NaiveDate) -> String {
    use chrono::Datelike;
    match period {
        Period::Day => start.format("%a %d %b").to_string(),
        Period::Week => format!("W/c {}", start.format("%d %b %y")),
        Period::Month => start.format("%b %Y").to_string(),
        Period::Quarter => format!("Q{} {}", (start.month() - 1) / 3 + 1, start.year()),
    }
}

/// How wide a column is at each timescale.
pub fn column_width(period: Period) -> f32 {
    match period {
        Period::Day => 70.0,
        Period::Week => 84.0,
        Period::Month => 84.0,
        Period::Quarter => 90.0,
    }
}

/// A cell's text: hours for work, money for cost, blank for nothing.
pub fn cell_text(detail: Detail, value: f64, units: bool, currency: &str) -> String {
    if value.abs() < 0.005 {
        return String::new();
    }
    match detail {
        _ if detail.is_money() => format!("{currency}{value:.2}"),
        // A material resource's "work" is units consumed, not time.
        _ if units => format!("{value:.2}"),
        _ => {
            let hours = value / 60.0;
            if (hours - hours.round()).abs() < 0.01 { format!("{hours:.0}h") } else { format!("{hours:.1}h") }
        }
    }
}

/// Add Details > Show: the detail goes to the end of the shown list.
pub fn show_detail(shown: &mut Vec<Detail>, detail: Detail) {
    if !shown.contains(&detail) {
        shown.push(detail);
    }
}

/// Add Details > Hide. The last one stays: a line with no detail under it
/// would be a row of nothing.
pub fn hide_detail(shown: &mut Vec<Detail>, detail: Detail) {
    if shown.len() > 1 {
        shown.retain(|d| *d != detail);
    }
}

/// Add Details > Move up or down, one place.
pub fn move_detail(shown: &mut [Detail], detail: Detail, up: bool) {
    let Some(at) = shown.iter().position(|d| *d == detail) else { return };
    let to = if up { at.checked_sub(1) } else { Some(at + 1).filter(|to| *to < shown.len()) };
    if let Some(to) = to {
        shown.swap(at, to);
    }
}

/// The name Project's Resource Leveling dialog gives each basis.
pub fn basis_label(basis: LevelBasis) -> &'static str {
    match basis {
        LevelBasis::Minute => "Minute by Minute",
        LevelBasis::Hour => "Hour by Hour",
        LevelBasis::Day => "Day by Day",
        LevelBasis::Week => "Week by Week",
        LevelBasis::Month => "Month by Month",
    }
}


// ---------------------------------------------------------------- lines

/// What a booking costs: a work resource's rate per hour of work plus its
/// cost per use, a material's rate per unit plus its cost per use, a cost
/// resource's lump sum. Every kind through one sum would put a number in
/// the Cost column the plan's own totals disagree with.
pub fn booking_cost(resource: &Resource, assignment: &Assignment, duration_minutes: i64) -> f64 {
    match resource.kind {
        ResourceKind::Work => assignment.work_over(duration_minutes) as f64 / 60.0 * resource.standard_rate + resource.cost_per_use,
        ResourceKind::Material => assignment.units * resource.standard_rate + resource.cost_per_use,
        ResourceKind::Cost => assignment.units * resource.standard_rate,
    }
}

/// Work a booking books, which only a work resource does at all.
pub fn booking_work(resource: &Resource, assignment: &Assignment, duration_minutes: i64) -> i64 {
    match resource.kind {
        ResourceKind::Work => assignment.work_over(duration_minutes),
        _ => 0,
    }
}

/// One row of Task Usage: a task, or one of its bookings under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskLine {
    Task { index: usize },
    Booking { task: usize, assignment: usize },
}

/// Task Usage's rows: every task with its bookings indented under it.
pub fn task_lines(project: &Project) -> Vec<TaskLine> {
    let mut lines = Vec::with_capacity(project.tasks.len());
    for (index, task) in project.tasks.iter().enumerate() {
        lines.push(TaskLine::Task { index });
        lines.extend((0..task.assignments.len()).map(|assignment| TaskLine::Booking { task: index, assignment }));
    }
    lines
}

/// One row of Resource Usage.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResourceLine {
    /// A resource, with the totals of everything booked on it.
    Head { index: usize, work: i64, cost: f64, span: Option<(NaiveDateTime, NaiveDateTime)> },
    /// Said under a resource with nothing booked, so an idle resource is
    /// visible rather than a heading with nothing under it.
    Idle,
    Booking { resource: usize, task: usize, assignment: Assignment },
    UnassignedHead,
    Unassigned { task: usize },
}

/// Resource Usage's rows: every resource the filter passes with the tasks
/// booked against it, then the work with nobody on it, which Project shows
/// the same way and is the half of the report that gets acted on.
pub fn resource_lines(project: &Project, filter: Option<&ResourceFilterApplied>) -> Vec<ResourceLine> {
    let mut bookings: HashMap<ResourceId, Vec<(usize, Assignment)>> = HashMap::new();
    let mut unassigned: Vec<usize> = Vec::new();
    for index in 0..project.tasks.len() {
        if project.is_summary(index) {
            continue;
        }
        let task = &project.tasks[index];
        if task.assignments.is_empty() {
            unassigned.push(index);
            continue;
        }
        for assignment in &task.assignments {
            bookings.entry(assignment.resource).or_default().push((index, *assignment));
        }
    }

    // The resource filter in force applies here as on the Resource Sheet. A
    // group's bands are the sheet's alone: this view's own lines are already
    // grouped by resource.
    let shape = ResourceView { filter: filter.cloned(), ..Default::default() };
    let shown = super::filter::resource_lines(project, &shape).into_iter().filter_map(|line| match line {
        super::filter::ResourceLine::Resource(index) => Some(index),
        super::filter::ResourceLine::Heading(..) => None,
    });
    let mut lines = Vec::new();
    for index in shown {
        let resource = &project.resources[index];
        let rows = bookings.remove(&resource.id).unwrap_or_default();
        let work = rows.iter().map(|(task, assignment)| booking_work(resource, assignment, project.tasks[*task].duration_minutes)).sum();
        let cost = rows.iter().map(|(task, assignment)| booking_cost(resource, assignment, project.tasks[*task].duration_minutes)).sum();
        let span = rows.iter().map(|(task, _)| project.tasks[*task].scheduled).fold(
            None,
            |acc: Option<(NaiveDateTime, NaiveDateTime)>, s| {
                Some(match acc {
                    Some((start, finish)) => (start.min(s.start), finish.max(s.finish)),
                    None => (s.start, s.finish),
                })
            },
        );
        lines.push(ResourceLine::Head { index, work, cost, span });
        if rows.is_empty() {
            lines.push(ResourceLine::Idle);
        }
        lines.extend(rows.into_iter().map(|(task, assignment)| ResourceLine::Booking { resource: index, task, assignment }));
    }
    if !unassigned.is_empty() {
        lines.push(ResourceLine::UnassignedHead);
        lines.extend(unassigned.into_iter().map(|task| ResourceLine::Unassigned { task }));
    }
    lines
}

/// What a task line's curves are read from, and whether its work is a
/// material's units rather than time.
pub fn task_line_key(project: &Project, line: TaskLine) -> Option<(Key, bool)> {
    Some(match line {
        TaskLine::Task { index } => (Key::Task(index), false),
        TaskLine::Booking { task, assignment } => {
            let units = project
                .tasks
                .get(task)
                .and_then(|t| t.assignments.get(assignment))
                .and_then(|a| project.resource(a.resource))
                .is_some_and(|r| r.kind == ResourceKind::Material);
            (Key::Assignment { task, assignment }, units)
        }
    })
}

/// What a resource line's curves are read from, whether its work is units,
/// and the resource whose overallocation it shows.
pub fn resource_line_key(project: &Project, line: &ResourceLine) -> Option<(Key, bool, Option<ResourceId>)> {
    match line {
        ResourceLine::Head { index, .. } => {
            project.resources.get(*index).map(|r| (Key::Resource(r.id), r.kind == ResourceKind::Material, Some(r.id)))
        }
        ResourceLine::Booking { resource, task, .. } => project
            .resources
            .get(*resource)
            .map(|r| (Key::Booking { resource: r.id, task: *task }, r.kind == ResourceKind::Material, None)),
        ResourceLine::Unassigned { task } => Some((Key::Task(*task), false, None)),
        ResourceLine::Idle | ResourceLine::UnassignedHead => None,
    }
}

// ---------------------------------------------------------------- the scene

/// One column of the timephased grid.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct UsageColumn {
    pub start: NaiveDate,
    pub label: String,
    /// Some resource is booked past what it offers in this column.
    pub over: bool,
}

/// One detail row of one line: a value and its text per column.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct UsageDetail {
    pub detail: Detail,
    pub label: &'static str,
    pub values: Vec<f64>,
    pub text: Vec<String>,
    /// Per column, whether the cell shows an overallocation (`danger` ink):
    /// a resource's work row in a column it is booked past capacity.
    pub over: Vec<bool>,
}

/// A line of a usage view with its detail rows.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "side", rename_all = "snake_case")]
pub enum UsageLine {
    Task { line: TaskLine, name: String, outline_level: u32, details: Vec<UsageDetail> },
    Resource { line: ResourceLine, name: String, details: Vec<UsageDetail> },
}

/// Task Usage or Resource Usage, laid out: the lines on the left and, for
/// each, a row per detail across the timescale's columns.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct UsageScene {
    pub period: Period,
    pub column_w: f32,
    pub columns: Vec<UsageColumn>,
    pub lines: Vec<UsageLine>,
}

/// Lay a usage view out. `resources` picks Resource Usage over Task Usage.
pub fn usage_scene(
    project: &Project,
    period: Period,
    basis: LevelBasis,
    details: &[Detail],
    resources: bool,
    filter: Option<&ResourceFilterApplied>,
) -> UsageScene {
    let phasing = Phasing::build(project, period, basis);
    let currency = project.currency_symbol.as_str();
    let columns: Vec<UsageColumn> = phasing
        .periods
        .iter()
        .enumerate()
        .map(|(n, start)| UsageColumn {
            start: *start,
            label: column_label(period, *start),
            over: project.resources.iter().any(|r| phasing.overloaded_in(r.id, n)),
        })
        .collect();
    let rows = |key: Key, units: bool, over_of: Option<ResourceId>| -> Vec<UsageDetail> {
        details
            .iter()
            .map(|&detail| {
                let values = phasing.values(project, key, detail).as_ref().clone();
                let text = values.iter().map(|v| cell_text(detail, *v, units, currency)).collect();
                let over = (0..values.len())
                    .map(|n| detail == Detail::Work && over_of.is_some_and(|id| phasing.overloaded_in(id, n)))
                    .collect();
                UsageDetail { detail, label: detail.label(), values, text, over }
            })
            .collect()
    };
    let lines = if resources {
        resource_lines(project, filter)
            .into_iter()
            .map(|line| {
                let name = match &line {
                    ResourceLine::Head { index, .. } => project.resources[*index].name.clone(),
                    ResourceLine::Booking { task, .. } | ResourceLine::Unassigned { task } => project.tasks[*task].name.clone(),
                    ResourceLine::Idle => "(nothing booked)".to_string(),
                    ResourceLine::UnassignedHead => "Unassigned".to_string(),
                };
                let details = resource_line_key(project, &line).map(|(key, units, over)| rows(key, units, over)).unwrap_or_default();
                UsageLine::Resource { line, name, details }
            })
            .collect()
    } else {
        task_lines(project)
            .into_iter()
            .map(|line| {
                let (name, outline_level) = match line {
                    TaskLine::Task { index } => (project.tasks[index].name.clone(), project.tasks[index].outline_level as u32),
                    TaskLine::Booking { task, assignment } => {
                        let name = project.tasks[task]
                            .assignments
                            .get(assignment)
                            .and_then(|a| project.resource(a.resource))
                            .map(|r| r.name.clone())
                            .unwrap_or_default();
                        (name, project.tasks[task].outline_level as u32 + 1)
                    }
                };
                let details = task_line_key(project, line).map(|(key, units)| rows(key, units, None)).unwrap_or_default();
                UsageLine::Task { line, name, outline_level, details }
            })
            .collect()
    };
    UsageScene { period, column_w: column_width(period), columns, lines }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::Task;

    fn booked() -> Project {
        let mut project = Project::blank(NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap());
        project.resources.push(Resource::new(1, "Ana"));
        let mut task = Task::new(1, "Design", 2 * 480);
        task.assignments.push(Assignment::new(1, 1.0));
        project.tasks.push(task);
        project.tasks.push(Task::new(2, "Review", 480));
        crate::schedule(&mut project).unwrap();
        project
    }

    #[test]
    fn task_usage_lists_each_booking_under_its_task() {
        let project = booked();
        assert_eq!(
            task_lines(&project),
            vec![TaskLine::Task { index: 0 }, TaskLine::Booking { task: 0, assignment: 0 }, TaskLine::Task { index: 1 }]
        );
        let scene = usage_scene(&project, Period::Day, LevelBasis::Day, &[Detail::Work], false, None);
        assert_eq!(scene.columns[0].label, "Mon 02 Mar");
        let UsageLine::Task { details, .. } = &scene.lines[1] else { panic!("a booking line") };
        assert_eq!(details[0].text[0], "8h");
        assert_eq!(details[0].text[1], "8h");
    }

    #[test]
    fn resource_usage_ends_with_the_work_nobody_is_on() {
        let project = booked();
        let lines = resource_lines(&project, None);
        assert!(matches!(lines[0], ResourceLine::Head { index: 0, work: 960, .. }));
        assert!(matches!(lines[1], ResourceLine::Booking { resource: 0, task: 0, .. }));
        assert_eq!(lines[2], ResourceLine::UnassignedHead);
        assert_eq!(lines[3], ResourceLine::Unassigned { task: 1 });
    }

    #[test]
    fn add_details_shows_hides_and_orders_the_rows() {
        let mut shown = vec![Detail::Work];
        show_detail(&mut shown, Detail::Cost);
        show_detail(&mut shown, Detail::ActualWork);
        show_detail(&mut shown, Detail::Cost);
        assert_eq!(shown, [Detail::Work, Detail::Cost, Detail::ActualWork], "in the order shown, once each");
        move_detail(&mut shown, Detail::ActualWork, true);
        assert_eq!(shown, [Detail::Work, Detail::ActualWork, Detail::Cost]);
        move_detail(&mut shown, Detail::Work, true);
        move_detail(&mut shown, Detail::Cost, false);
        assert_eq!(shown, [Detail::Work, Detail::ActualWork, Detail::Cost], "the ends stay put");
        hide_detail(&mut shown, Detail::Work);
        hide_detail(&mut shown, Detail::Cost);
        hide_detail(&mut shown, Detail::ActualWork);
        assert_eq!(shown, [Detail::ActualWork], "the last one stays");
    }
}

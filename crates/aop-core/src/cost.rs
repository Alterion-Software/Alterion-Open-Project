//! What a plan costs, and when the work and the money fall, the way Microsoft
//! Project works them out.
//!
//! Project does not cost a task as one number spread over its bar. It costs
//! every assignment separately, day by day, at whatever rate is in force on
//! that day, and only then decides when the money counts as spent. This module
//! does the same, in three steps:
//!
//! 1. An assignment's work is laid across the working time of the row's
//!    effective calendar (task calendar and resource calendars intersected,
//!    see `effective`), one piece per day, cut again wherever a rate changes.
//! 2. Each piece is priced at the rate in force when it starts, from the
//!    assignment's rate table: regular work at the standard rate, overtime
//!    work at the overtime rate, material at its rate per unit.
//! 3. The priced total is placed by the resource's accrual: spread as the
//!    work is (prorated), all on the first day (start) or all on the last
//!    (end). Cost per use always lands on the first day, whatever the
//!    accrual, because that is what Project does.
//!
//! Task cost is the sum of its assignments plus its fixed cost, which accrues
//! by the task's own setting. Resource cost is the sum of that resource's
//! assignments. Project cost is the sum of the leaf tasks, and so it equals
//! both of the others added up. Budget resources never enter any of those:
//! Project only lets them onto the project summary task, and reports what
//! they carry as Budget Cost and Budget Work instead.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};

use crate::assignment::contour_share;
use crate::calendar::WorkCalendar;
use crate::earned_value::{combine, from_buckets, Period, Timephased};
use crate::effective::{effective_calendar, EffectiveCalendars};
use crate::model::{Project, Resource, ResourceId, ResourceKind, Task};
use crate::parity::{AccrueAt, RateEntry, RateTable, WorkContour};

/// Ceiling on the days one window is walked across, so a plan with runaway
/// dates cannot hang the caller. A hundred years of days.
const MAX_DAYS: usize = 36_600;

/// Amounts by day. Only days something lands on are present.
type Days = BTreeMap<NaiveDate, f64>;

// ---- rates -------------------------------------------------------------

/// The rates a resource charges from one of its tables at one instant.
///
/// Project's rule: the row in force is the latest one whose effective date
/// is not after the instant. An empty table is the resource's flat standard,
/// overtime and per-use rates, which is how every resource was costed before
/// tables existed. A table whose every row starts later than the instant
/// falls back to its earliest row, the way Project treats its first row as
/// running from the beginning of time.
pub fn rate_at(resource: &Resource, table: RateTable, at: NaiveDateTime) -> RateEntry {
    let entries = &resource.rate_tables[table.index()];
    let in_force = entries
        .iter()
        .filter(|entry| entry.effective_from.is_none_or(|from| from <= at))
        .max_by_key(|entry| entry.effective_from);
    in_force
        .or_else(|| entries.iter().min_by_key(|entry| entry.effective_from))
        .copied()
        .unwrap_or(RateEntry {
            effective_from: None,
            standard_rate: resource.standard_rate,
            overtime_rate: resource.overtime_rate,
            cost_per_use: resource.cost_per_use,
        })
}

/// Instants strictly inside `(from, to)` where a table's rates change.
fn rate_changes(
    resource: &Resource,
    table: RateTable,
    from: NaiveDateTime,
    to: NaiveDateTime,
) -> Vec<NaiveDateTime> {
    let mut cuts: Vec<NaiveDateTime> = resource.rate_tables[table.index()]
        .iter()
        .filter_map(|entry| entry.effective_from)
        .filter(|&at| at > from && at < to)
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    cuts
}

// ---- laying work across the calendar -----------------------------------

/// One stretch of a window that lies inside a single day and a single rate.
struct Piece {
    date: NaiveDate,
    start: NaiveDateTime,
    minutes: i64,
}

fn midnight(date: NaiveDate) -> NaiveDateTime {
    date.and_time(NaiveTime::MIN)
}

/// The working time in `[from, to)`, cut at every day boundary and at every
/// instant in `cuts` (sorted). Stretches with no working time are left out.
fn pieces(
    calendar: &WorkCalendar,
    from: NaiveDateTime,
    to: NaiveDateTime,
    cuts: &[NaiveDateTime],
) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut cuts = cuts.iter().copied().peekable();
    let mut date = from.date();
    for _ in 0..MAX_DAYS {
        if date > to.date() {
            break;
        }
        let day_end = midnight(date + Duration::days(1)).min(to);
        let mut lo = midnight(date).max(from);
        while lo < day_end {
            let hi = match cuts.peek() {
                Some(&cut) if cut <= lo => {
                    cuts.next();
                    continue;
                }
                Some(&cut) if cut < day_end => cut,
                _ => day_end,
            };
            let minutes = calendar.work_minutes_between(lo, hi);
            if minutes > 0 {
                out.push(Piece { date, start: lo, minutes });
            }
            lo = hi;
        }
        date += Duration::days(1);
    }
    out
}

/// What share of an assignment's quantity falls in each piece, as
/// `(day, instant the share is priced at, fraction)`, fractions summing to
/// one.
///
/// The shape is the assignment's work contour, read through WP1's
/// `assignment::contour_share`: the span is cut into ten equal tenths of
/// working time, each worked at Project's percentage for that contour, and a
/// piece takes the tenths it covers. Flat reduces to the piece's share of
/// working time.
///
/// A window with no working time in it, a milestone, puts the whole quantity
/// at its start, so a milestone's cost per use or material is not lost.
fn shares(
    pieces: &[Piece],
    from: NaiveDateTime,
    contour: WorkContour,
) -> Vec<(NaiveDate, NaiveDateTime, f64)> {
    let span: i64 = pieces.iter().map(|piece| piece.minutes).sum();
    if span <= 0 {
        return vec![(from.date(), from, 1.0)];
    }
    let mut offset = 0;
    pieces
        .iter()
        .map(|piece| {
            let share = contour_share(contour, span, offset, offset + piece.minutes);
            offset += piece.minutes;
            (piece.date, piece.start, share)
        })
        .collect()
}

/// The shares of a Contoured assignment whose work was typed day by day:
/// each piece takes its day's typed minutes, split across that day's pieces
/// by their working time, out of everything typed inside the window.
///
/// `None` when nothing typed falls inside the window (the task has moved off
/// the days that were typed, or nothing was typed), and the caller lays the
/// work out by the contour instead. Typed days outside the window drop out
/// and the rest are scaled up, so the assignment's Work is always spread in
/// full.
fn typed_shares(pieces: &[Piece], typed: &[(NaiveDate, i64)]) -> Option<Vec<(NaiveDate, NaiveDateTime, f64)>> {
    let typed: BTreeMap<NaiveDate, i64> = typed.iter().copied().collect();
    let mut per_day: BTreeMap<NaiveDate, i64> = BTreeMap::new();
    for piece in pieces {
        *per_day.entry(piece.date).or_default() += piece.minutes;
    }
    let inside: i64 = per_day.keys().filter_map(|date| typed.get(date)).map(|m| (*m).max(0)).sum();
    if inside <= 0 {
        return None;
    }
    Some(
        pieces
            .iter()
            .map(|piece| {
                let day = typed.get(&piece.date).copied().unwrap_or(0).max(0) as f64;
                let of_day = per_day.get(&piece.date).copied().unwrap_or(1).max(1) as f64;
                (piece.date, piece.start, day * piece.minutes as f64 / of_day / inside as f64)
            })
            .collect(),
    )
}

/// Place a priced total by an accrual setting.
///
/// Prorated keeps the money where the work is. Start puts it all on the day
/// the window opens and End on the last day holding working time, which is
/// Project's reading of "when the task starts" and "when it finishes".
fn accrue(accrual: AccrueAt, prorated: Days, start: NaiveDate, end: NaiveDate) -> Days {
    let total: f64 = prorated.values().sum();
    match accrual {
        AccrueAt::Prorated => prorated,
        AccrueAt::Start => Days::from([(start, total)]),
        AccrueAt::End => Days::from([(end, total)]),
    }
}

// ---- assignments -------------------------------------------------------

/// One assignment laid out day by day.
#[derive(Debug, Clone, PartialEq)]
pub struct AssignmentPhasing {
    /// Position in the task's `assignments`.
    pub assignment: usize,
    pub resource: ResourceId,
    pub kind: ResourceKind,
    /// Work by day: minutes for a work resource, units consumed for a
    /// material one, and nothing for a cost resource, which does no work.
    pub work: Timephased,
    /// Cost by day, after accrual and cost per use.
    pub cost: Timephased,
}

fn phase_assignment(
    task: &Task,
    position: usize,
    resource: &Resource,
    calendar: &WorkCalendar,
    from: NaiveDateTime,
    to: NaiveDateTime,
) -> AssignmentPhasing {
    let assignment = &task.assignments[position];
    let table = assignment.rate_table;
    let cut_at = rate_changes(resource, table, from, to);
    let laid = pieces(calendar, from, to, &cut_at);
    let start_day = from.date();
    let end_day = laid.last().map_or(start_day, |piece| piece.date);

    // A cost resource's amount is its units times its rate, the convention
    // the scheduler has always costed it by. Its rate is read once, at the
    // start, because the amount is a sum of money and not a rate of spend.
    let quantity = match resource.kind {
        // The same work the scheduler gives it: over the duration it settled
        // on, contour included.
        ResourceKind::Work => assignment.work_over(task.scheduled.duration_minutes) as f64,
        ResourceKind::Material => assignment.units,
        ResourceKind::Cost => assignment.units * rate_at(resource, table, from).standard_rate,
    };
    // Project's Work includes overtime work, and it timephases the overtime in
    // proportion to the work, so a share of every piece is overtime.
    let overtime_share = if resource.kind == ResourceKind::Work && quantity > 0.0 {
        (assignment.overtime_work_minutes as f64).clamp(0.0, quantity) / quantity
    } else {
        0.0
    };

    let mut work = Days::new();
    let mut priced = Days::new();
    // A cost resource is a sum of money, which has no contour.
    let contour = match resource.kind {
        ResourceKind::Cost => WorkContour::Flat,
        _ => assignment.contour,
    };
    // Work typed into the usage view's cells is the shape of a Contoured
    // assignment, as Project keeps it.
    let typed = (resource.kind == ResourceKind::Work && contour == WorkContour::Contoured)
        .then(|| task.contoured_work.get(&resource.id))
        .flatten()
        .and_then(|days| typed_shares(&laid, days));
    for (date, at, share) in typed.unwrap_or_else(|| shares(&laid, from, contour)) {
        let amount = quantity * share;
        let rate = rate_at(resource, table, at);
        let cost = match resource.kind {
            ResourceKind::Work => {
                let overtime = amount * overtime_share;
                ((amount - overtime) * rate.standard_rate + overtime * rate.overtime_rate) / 60.0
            }
            ResourceKind::Material => amount * rate.standard_rate,
            ResourceKind::Cost => amount,
        };
        if resource.kind != ResourceKind::Cost {
            *work.entry(date).or_default() += amount;
        }
        *priced.entry(date).or_default() += cost;
    }

    let mut cost = accrue(resource.accrue_at, priced, start_day, end_day);
    // "Regardless of the setting in the Accrue At field, any per-use costs for
    // a resource are always accrued at the start of a task." (Project's own
    // help for Accrue At.) A cost resource has no per-use cost.
    let per_use = rate_at(resource, table, from).cost_per_use;
    if resource.kind != ResourceKind::Cost && per_use != 0.0 {
        *cost.entry(start_day).or_default() += per_use;
    }

    AssignmentPhasing {
        assignment: position,
        resource: resource.id,
        kind: resource.kind,
        work: from_buckets(Period::Day, &work),
        cost: from_buckets(Period::Day, &cost),
    }
}

// ---- tasks -------------------------------------------------------------

/// One task laid out day by day: every costed assignment, and the fixed cost.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskPhasing {
    /// Budget resources are not here: their figures are budget, not cost.
    pub assignments: Vec<AssignmentPhasing>,
    /// The task's fixed cost by day, placed by its accrual.
    pub fixed_cost: Timephased,
}

impl TaskPhasing {
    /// Total cost: assignments plus fixed cost.
    pub fn cost(&self) -> f64 {
        self.fixed_cost.total() + self.assignments.iter().map(|a| a.cost.total()).sum::<f64>()
    }

    /// Total work in minutes. Work resources only, because Project's task
    /// Work leaves material out: tonnes and hours do not add up.
    pub fn work_minutes(&self) -> f64 {
        self.work_assignments().map(|a| a.work.total()).sum()
    }

    pub fn cost_curve(&self, period: Period) -> Timephased {
        let mut curves: Vec<Timephased> =
            self.assignments.iter().map(|a| a.cost.clone()).collect();
        curves.push(self.fixed_cost.clone());
        combine(period, &curves)
    }

    pub fn work_curve(&self, period: Period) -> Timephased {
        let curves: Vec<Timephased> = self.work_assignments().map(|a| a.work.clone()).collect();
        combine(period, &curves)
    }

    fn work_assignments(&self) -> impl Iterator<Item = &AssignmentPhasing> {
        self.assignments.iter().filter(|a| a.kind == ResourceKind::Work)
    }
}

fn phase_with<'r>(
    task: &Task,
    calendar: &WorkCalendar,
    from: NaiveDateTime,
    to: NaiveDateTime,
    resource_of: impl Fn(ResourceId) -> Option<&'r Resource>,
) -> TaskPhasing {
    let assignments = task
        .assignments
        .iter()
        .enumerate()
        .filter_map(|(position, assignment)| {
            let resource = resource_of(assignment.resource).filter(|r| !r.budget)?;
            let (from, to) = assignment_window(task, position, calendar, from, to);
            Some(phase_assignment(task, position, resource, calendar, from, to))
        })
        .collect();

    // Fixed cost follows the task's own accrual over the task's working time.
    let mut fixed = Days::new();
    if task.fixed_cost != 0.0 {
        let laid = pieces(calendar, from, to, &[]);
        let end_day = laid.last().map_or(from.date(), |piece| piece.date);
        for (date, _, share) in shares(&laid, from, WorkContour::Flat) {
            *fixed.entry(date).or_default() += task.fixed_cost * share;
        }
        fixed = accrue(task.fixed_cost_accrual, fixed, from.date(), end_day);
    }

    TaskPhasing {
        assignments,
        fixed_cost: from_buckets(Period::Day, &fixed),
    }
}

/// The stretch one assignment works in, out of its task's `[from, to)`.
///
/// Project's assignment Delay: on a task where any assignment is delayed,
/// each assignment does the task's duration of work time starting its own
/// delay after the task starts, so a delayed assignment's hours move later
/// and the others keep to the front. The scheduler stretches the task's
/// finish to the latest of them (`schedule::delayed_finish`); without this,
/// every assignment would be spread across that stretched span. A task with
/// no delays, a split task and an elapsed one keep the window as given.
pub(crate) fn assignment_window(
    task: &Task,
    position: usize,
    calendar: &WorkCalendar,
    from: NaiveDateTime,
    to: NaiveDateTime,
) -> (NaiveDateTime, NaiveDateTime) {
    let delayed = task.assignments.iter().any(|a| a.delay_minutes > 0);
    if !delayed || !task.segments.is_empty() || task.elapsed_duration || task.actual_finish.is_some() {
        return (from, to);
    }
    let delay = task.assignments.get(position).map_or(0, |a| a.delay_minutes.max(0));
    let begins = calendar.next_working_instant(calendar.add_minutes(from, delay));
    let ends = calendar.add_minutes(begins, task.scheduled.duration_minutes.max(0));
    (begins, ends.max(begins))
}

/// Lay one task out across `[from, to)` on `calendar`.
///
/// The window is a parameter rather than read from the task so the same
/// assignments can be laid across a baseline's dates or an actual start as
/// well as across the schedule. Summary rows have nothing of their own to lay
/// out; roll their leaves up instead.
pub fn phase_task(
    project: &Project,
    calendar: &WorkCalendar,
    index: usize,
    from: NaiveDateTime,
    to: NaiveDateTime,
) -> TaskPhasing {
    let Some(task) = project.tasks.get(index) else {
        return TaskPhasing {
            assignments: Vec::new(),
            fixed_cost: Timephased::empty(Period::Day),
        };
    };
    phase_with(task, calendar, from, to, |id| project.resource(id))
}

/// The calendar a row's work is laid across.
///
/// A row whose calendars leave no working time at all is laid across the
/// project calendar instead, the same stand-in the scheduler gives its dates.
pub fn row_calendar(project: &Project, index: usize) -> Cow<'_, WorkCalendar> {
    let calendar = effective_calendar(project, index);
    if calendar.has_working_time() {
        calendar
    } else {
        Cow::Borrowed(&project.calendar)
    }
}

// ---- the whole plan ----------------------------------------------------

/// Every leaf task in a plan laid out once, with the totals Project shows
/// for tasks, resources and the project read off the same figures, so they
/// reconcile by construction.
#[derive(Debug, Clone)]
pub struct CostSheet {
    /// One entry per row; `None` for summaries, which own nothing.
    rows: Vec<Option<TaskPhasing>>,
    /// One past the last row nested under each row.
    ends: Vec<usize>,
    budget_cost: f64,
    budget_work_minutes: f64,
}

impl CostSheet {
    /// Lay out every leaf across its scheduled dates. Linear in the plan:
    /// calendars are composed once for the whole plan and resources are
    /// looked up through a map.
    pub fn build(project: &Project) -> Self {
        let calendars = EffectiveCalendars::build(project);
        let resources: HashMap<ResourceId, &Resource> =
            project.resources.iter().map(|r| (r.id, r)).collect();
        let resource_of = |id: ResourceId| resources.get(&id).copied();

        let rows = (0..project.tasks.len())
            .map(|index| {
                if project.is_summary(index) {
                    return None;
                }
                let task = &project.tasks[index];
                Some(phase_with(
                    task,
                    calendars.for_row(index),
                    task.scheduled.start,
                    task.scheduled.finish,
                    resource_of,
                ))
            })
            .collect();
        let ends = (0..project.tasks.len())
            .map(|index| project.descendants(index).end)
            .collect();

        // Budget figures are typed, not scheduled: a budget cost resource
        // carries an amount and a budget work resource a number of hours, so
        // nothing here is spread or priced. Budget material is not summed:
        // its units do not add to hours or money.
        let mut budget_cost = 0.0;
        let mut budget_work_minutes = 0.0;
        for assignment in &project.budget_assignments {
            let Some(resource) = resource_of(assignment.resource).filter(|r| r.budget) else {
                continue;
            };
            match resource.kind {
                ResourceKind::Cost => budget_cost += assignment.units * resource.standard_rate,
                ResourceKind::Work => {
                    budget_work_minutes += assignment.work_minutes.unwrap_or(0) as f64
                }
                ResourceKind::Material => {}
            }
        }

        Self {
            rows,
            ends,
            budget_cost,
            budget_work_minutes,
        }
    }

    /// The leaf's own layout. `None` for a summary.
    pub fn task(&self, index: usize) -> Option<&TaskPhasing> {
        self.rows.get(index)?.as_ref()
    }

    /// The leaves a row stands for: itself, or everything under it.
    fn leaves_of(&self, index: usize) -> impl Iterator<Item = &TaskPhasing> {
        let range = match self.rows.get(index) {
            Some(Some(_)) => index..index + 1,
            Some(None) => index + 1..self.ends[index],
            None => 0..0,
        };
        self.rows[range].iter().flatten()
    }

    /// A task's cost. A summary's is the sum of its leaves.
    pub fn task_cost(&self, index: usize) -> f64 {
        self.leaves_of(index).map(TaskPhasing::cost).sum()
    }

    pub fn task_work_minutes(&self, index: usize) -> f64 {
        self.leaves_of(index).map(TaskPhasing::work_minutes).sum()
    }

    pub fn task_cost_curve(&self, index: usize, period: Period) -> Timephased {
        let curves: Vec<Timephased> = self.leaves_of(index).map(|t| t.cost_curve(period)).collect();
        combine(period, &curves)
    }

    pub fn task_work_curve(&self, index: usize, period: Period) -> Timephased {
        let curves: Vec<Timephased> = self.leaves_of(index).map(|t| t.work_curve(period)).collect();
        combine(period, &curves)
    }

    fn of_resource(&self, resource: ResourceId) -> impl Iterator<Item = &AssignmentPhasing> {
        self.rows
            .iter()
            .flatten()
            .flat_map(|row| row.assignments.iter())
            .filter(move |a| a.resource == resource)
    }

    /// Everything one resource costs across the plan.
    pub fn resource_cost(&self, resource: ResourceId) -> f64 {
        self.of_resource(resource).map(|a| a.cost.total()).sum()
    }

    /// Everything one resource is booked for: minutes for a work resource,
    /// units for a material one.
    pub fn resource_work(&self, resource: ResourceId) -> f64 {
        self.of_resource(resource).map(|a| a.work.total()).sum()
    }

    pub fn resource_cost_curve(&self, resource: ResourceId, period: Period) -> Timephased {
        let curves: Vec<Timephased> = self.of_resource(resource).map(|a| a.cost.clone()).collect();
        combine(period, &curves)
    }

    pub fn resource_work_curve(&self, resource: ResourceId, period: Period) -> Timephased {
        let curves: Vec<Timephased> = self.of_resource(resource).map(|a| a.work.clone()).collect();
        combine(period, &curves)
    }

    /// The plan's cost: every leaf, once. Budget resources are not in it.
    pub fn project_cost(&self) -> f64 {
        self.rows.iter().flatten().map(TaskPhasing::cost).sum()
    }

    pub fn project_work_minutes(&self) -> f64 {
        self.rows.iter().flatten().map(TaskPhasing::work_minutes).sum()
    }

    pub fn project_cost_curve(&self, period: Period) -> Timephased {
        let curves: Vec<Timephased> =
            self.rows.iter().flatten().map(|t| t.cost_curve(period)).collect();
        combine(period, &curves)
    }

    /// The project summary's Budget Cost.
    pub fn budget_cost(&self) -> f64 {
        self.budget_cost
    }

    /// The project summary's Budget Work, in minutes.
    pub fn budget_work_minutes(&self) -> f64 {
        self.budget_work_minutes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::{CalendarException, DayShifts};
    use crate::model::Assignment;
    use crate::schedule::schedule;
    use crate::MINUTES_PER_DAY;

    fn at(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .and_then(|date| date.and_hms_opt(h, 0, 0))
            .expect("a real date")
    }

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 1, d).expect("a real date")
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    /// One task of `days` working days from Monday 5 January 2026, with one
    /// full-time resource at `rate` an hour on it, scheduled.
    fn one_task(days: i64, rate: f64) -> (Project, ResourceId) {
        let mut project = Project::blank(at(2026, 1, 5, 8));
        project.push_task("Build", days * MINUTES_PER_DAY);
        let id = project.add_resource("Ada");
        let resource = project.resources.iter_mut().find(|r| r.id == id).unwrap();
        resource.standard_rate = rate;
        project.tasks[0].assignments.push(Assignment::new(id, 1.0));
        schedule(&mut project).expect("it schedules");
        (project, id)
    }

    fn resource_mut(project: &mut Project, id: ResourceId) -> &mut Resource {
        project.resources.iter_mut().find(|r| r.id == id).unwrap()
    }

    /// A curve's days, rounded to a millionth so float noise does not fail
    /// an equality.
    fn by_day(curve: &Timephased) -> Vec<(NaiveDate, f64)> {
        curve
            .entries
            .iter()
            .map(|e| (e.start, (e.value * 1e6).round() / 1e6))
            .collect()
    }

    #[test]
    fn a_rate_change_mid_task_splits_the_cost_at_the_date_it_takes_effect() {
        // Monday to Friday, 40 hours. Ten an hour until Wednesday morning,
        // twenty after: 16 hours at 10 and 24 at 20 is 160 + 480.
        let (mut project, ada) = one_task(5, 0.0);
        resource_mut(&mut project, ada).rate_tables[0] = vec![
            RateEntry { effective_from: None, standard_rate: 10.0, overtime_rate: 0.0, cost_per_use: 0.0 },
            RateEntry {
                effective_from: Some(at(2026, 1, 7, 8)),
                standard_rate: 20.0,
                overtime_rate: 0.0,
                cost_per_use: 0.0,
            },
        ];
        let sheet = CostSheet::build(&project);
        assert!(close(sheet.task_cost(0), 640.0), "{}", sheet.task_cost(0));
        let days = by_day(&sheet.task_cost_curve(0, Period::Day));
        assert_eq!(days[1], (day(6), 80.0), "Tuesday is still at the old rate");
        assert_eq!(days[2], (day(7), 160.0), "Wednesday is at the new one");

        // A change at lunchtime splits the day itself.
        resource_mut(&mut project, ada).rate_tables[0][1].effective_from = Some(at(2026, 1, 7, 13));
        let sheet = CostSheet::build(&project);
        let days = by_day(&sheet.task_cost_curve(0, Period::Day));
        assert_eq!(days[2], (day(7), 4.0 * 10.0 + 4.0 * 20.0));
    }

    #[test]
    fn an_assignment_is_costed_from_the_table_it_names() {
        let (mut project, ada) = one_task(1, 10.0);
        resource_mut(&mut project, ada).rate_tables[RateTable::B.index()] = vec![RateEntry {
            effective_from: None,
            standard_rate: 30.0,
            overtime_rate: 0.0,
            cost_per_use: 0.0,
        }];
        assert!(close(CostSheet::build(&project).task_cost(0), 80.0), "table A is the flat rate");
        project.tasks[0].assignments[0].rate_table = RateTable::B;
        assert!(close(CostSheet::build(&project).task_cost(0), 240.0));
    }

    #[test]
    fn each_accrual_places_the_same_total_on_different_days() {
        // Five days at 10 an hour is 400 whichever way it accrues.
        for (accrual, expected) in [
            (AccrueAt::Prorated, (5..10).map(|d| (day(d), 80.0)).collect::<Vec<_>>()),
            (AccrueAt::Start, vec![(day(5), 400.0)]),
            (AccrueAt::End, vec![(day(9), 400.0)]),
        ] {
            let (mut project, ada) = one_task(5, 10.0);
            resource_mut(&mut project, ada).accrue_at = accrual;
            let sheet = CostSheet::build(&project);
            let days = by_day(&sheet.task_cost_curve(0, Period::Day));
            assert_eq!(days, expected, "{accrual:?}");
            assert!(close(sheet.task_cost(0), 400.0));
            // Work does not care how the money accrues.
            let work = sheet.task_work_curve(0, Period::Day);
            assert!(work.entries.iter().all(|e| close(e.value, MINUTES_PER_DAY as f64)));
        }
    }

    #[test]
    fn fixed_cost_follows_the_tasks_own_accrual() {
        for (accrual, first, last) in [
            (AccrueAt::Prorated, 20.0, 20.0),
            (AccrueAt::Start, 100.0, 0.0),
            (AccrueAt::End, 0.0, 100.0),
        ] {
            let (mut project, _) = one_task(5, 0.0);
            project.tasks[0].fixed_cost = 100.0;
            project.tasks[0].fixed_cost_accrual = accrual;
            let sheet = CostSheet::build(&project);
            let days = by_day(&sheet.task_cost_curve(0, Period::Day));
            assert_eq!(days.first().map(|d| d.1), Some(first), "{accrual:?}");
            assert_eq!(days.last().map(|d| d.1), Some(last), "{accrual:?}");
            assert!(close(sheet.task_cost(0), 100.0));
        }
    }

    #[test]
    fn overtime_work_is_part_of_the_work_and_costs_the_overtime_rate() {
        // Two days, 16 hours, two of them overtime: 14 at 10 and 2 at 15.
        let (mut project, ada) = one_task(2, 10.0);
        resource_mut(&mut project, ada).overtime_rate = 15.0;
        project.tasks[0].assignments[0].overtime_work_minutes = 120;
        let sheet = CostSheet::build(&project);
        assert!(close(sheet.task_cost(0), 170.0), "{}", sheet.task_cost(0));
        assert!(close(sheet.task_work_minutes(0), 960.0), "overtime is not extra work");
        let days = by_day(&sheet.task_cost_curve(0, Period::Day));
        assert_eq!(days, vec![(day(5), 85.0), (day(6), 85.0)], "spread with the work");
    }

    #[test]
    fn cost_per_use_lands_on_the_first_day_whatever_the_accrual() {
        let (mut project, ada) = one_task(2, 10.0);
        resource_mut(&mut project, ada).cost_per_use = 50.0;
        let sheet = CostSheet::build(&project);
        assert!(close(sheet.task_cost(0), 210.0));
        let days = by_day(&sheet.task_cost_curve(0, Period::Day));
        assert_eq!(days, vec![(day(5), 130.0), (day(6), 80.0)]);

        // Accruing at the end moves the rate-based cost, not the per-use cost.
        resource_mut(&mut project, ada).accrue_at = AccrueAt::End;
        let days = by_day(&CostSheet::build(&project).task_cost_curve(0, Period::Day));
        assert_eq!(days, vec![(day(5), 50.0), (day(6), 160.0)]);
    }

    #[test]
    fn a_material_resource_costs_units_times_its_rate() {
        // Ten tonnes at 3 each, 5 per delivery, over two days.
        let mut project = Project::blank(at(2026, 1, 5, 8));
        project.push_task("Pour", 2 * MINUTES_PER_DAY);
        let gravel = project.add_resource("Gravel");
        let resource = resource_mut(&mut project, gravel);
        resource.kind = ResourceKind::Material;
        resource.standard_rate = 3.0;
        resource.cost_per_use = 5.0;
        project.tasks[0].assignments.push(Assignment::new(gravel, 10.0));
        schedule(&mut project).expect("it schedules");

        let sheet = CostSheet::build(&project);
        assert!(close(sheet.task_cost(0), 35.0));
        assert!(close(sheet.task_work_minutes(0), 0.0), "tonnes are not hours");
        assert!(close(sheet.resource_work(gravel), 10.0));
        let units = by_day(&sheet.resource_work_curve(gravel, Period::Day));
        assert_eq!(units, vec![(day(5), 5.0), (day(6), 5.0)]);
        assert!(close(project.tasks[0].scheduled.cost, sheet.task_cost(0)), "agrees with the scheduler");
    }

    #[test]
    fn a_cost_resource_carries_its_amount_and_no_work() {
        let (mut project, _) = one_task(2, 0.0);
        let travel = project.add_resource("Travel");
        let resource = resource_mut(&mut project, travel);
        resource.kind = ResourceKind::Cost;
        resource.standard_rate = 1.0;
        resource.accrue_at = AccrueAt::End;
        project.tasks[0].assignments.push(Assignment::new(travel, 300.0));
        let sheet = CostSheet::build(&project);
        assert!(close(sheet.resource_cost(travel), 300.0));
        assert!(sheet.resource_work_curve(travel, Period::Day).is_empty());
        let days = by_day(&sheet.resource_cost_curve(travel, Period::Day));
        assert_eq!(days.last(), Some(&(day(6), 300.0)));
    }

    #[test]
    fn budget_resources_sit_on_the_project_summary_and_outside_the_totals() {
        let (mut project, ada) = one_task(2, 10.0);
        let money = project.add_resource("Capital budget");
        let hours = project.add_resource("Labour budget");
        for (id, kind) in [(money, ResourceKind::Cost), (hours, ResourceKind::Work)] {
            let resource = resource_mut(&mut project, id);
            resource.kind = kind;
            resource.budget = true;
            resource.standard_rate = 1.0;
        }
        project.budget_assignments = vec![
            Assignment::new(money, 5000.0),
            Assignment { work_minutes: Some(100 * 60), ..Assignment::new(hours, 1.0) },
            // An ordinary resource is not budget, wherever it is put.
            Assignment::new(ada, 1.0),
        ];
        // A budget resource that has strayed onto a task costs nothing there.
        project.tasks[0].assignments.push(Assignment::new(hours, 1.0));

        let sheet = CostSheet::build(&project);
        assert!(close(sheet.budget_cost(), 5000.0));
        assert!(close(sheet.budget_work_minutes(), 6000.0));
        assert!(close(sheet.project_cost(), 160.0), "budget is not cost");
        assert!(close(sheet.project_work_minutes(), 960.0), "nor is it work");
        assert!(close(sheet.resource_cost(hours), 0.0));
        assert_eq!(sheet.task(0).map(|t| t.assignments.len()), Some(1));
    }

    #[test]
    fn work_is_laid_across_the_effective_calendar() {
        // Ada is away on the Tuesday, so the two-day task runs Monday,
        // Wednesday, and Tuesday holds none of her hours.
        let mut project = Project::blank(at(2026, 1, 5, 8));
        project.push_task("Build", 2 * MINUTES_PER_DAY);
        let ada = project.add_resource("Ada");
        resource_mut(&mut project, ada).calendar_exceptions.push(CalendarException {
            name: "Leave".into(),
            from: day(6),
            to: day(6),
            shifts: DayShifts::nonworking(),
            recurrence: None,
        });
        project.tasks[0].assignments.push(Assignment::new(ada, 1.0));
        schedule(&mut project).expect("it schedules");

        let sheet = CostSheet::build(&project);
        let minutes = by_day(&sheet.resource_work_curve(ada, Period::Day));
        assert_eq!(minutes, vec![(day(5), 480.0), (day(6), 0.0), (day(7), 480.0)]);
    }

    #[test]
    fn task_resource_and_project_totals_reconcile() {
        // A phase of two tasks, two people, a fixed cost and a per-use charge,
        // across a month boundary.
        let mut project = Project::blank(at(2026, 1, 26, 8));
        project.push_task("Phase", 0);
        project.push_task("Design", 4 * MINUTES_PER_DAY);
        project.push_task("Build", 6 * MINUTES_PER_DAY);
        project.tasks[1].outline_level = 1;
        project.tasks[2].outline_level = 1;
        let first = project.tasks[1].id;
        let second = project.tasks[2].id;
        project.add_link(crate::model::Link::finish_to_start(first, second));
        let ada = project.add_resource("Ada");
        let bo = project.add_resource("Bo");
        resource_mut(&mut project, ada).standard_rate = 50.0;
        resource_mut(&mut project, bo).standard_rate = 30.0;
        resource_mut(&mut project, bo).cost_per_use = 25.0;
        resource_mut(&mut project, bo).accrue_at = AccrueAt::End;
        project.tasks[1].assignments = vec![Assignment::new(ada, 1.0), Assignment::new(bo, 0.5)];
        project.tasks[2].assignments = vec![Assignment::new(bo, 1.0)];
        project.tasks[2].fixed_cost = 1000.0;
        project.tasks[2].fixed_cost_accrual = AccrueAt::Start;
        schedule(&mut project).expect("it schedules");

        let sheet = CostSheet::build(&project);
        let leaves = sheet.task_cost(1) + sheet.task_cost(2);
        assert!(close(sheet.task_cost(0), leaves), "the summary is its leaves");
        assert!(close(sheet.project_cost(), leaves));
        let by_resource = sheet.resource_cost(ada) + sheet.resource_cost(bo) + 1000.0;
        assert!(close(sheet.project_cost(), by_resource), "resources plus fixed cost");
        assert!(close(
            sheet.project_work_minutes(),
            sheet.resource_work(ada) + sheet.resource_work(bo)
        ));
        for period in Period::ALL {
            let curve = sheet.project_cost_curve(period);
            assert!(close(curve.total(), sheet.project_cost()), "{period:?}");
            assert!(close(sheet.task_cost_curve(0, period).total(), sheet.project_cost()));
            assert!(close(sheet.task_work_curve(0, period).total(), sheet.project_work_minutes()));
        }
        let months = sheet.project_cost_curve(Period::Month);
        assert_eq!(months.entries.len(), 2, "January and February");

        // With flat rates the scheduler's figures are the same figures.
        for (index, task) in project.tasks.iter().enumerate().take(3).skip(1) {
            assert!(close(task.scheduled.cost, sheet.task_cost(index)));
            assert!(close(
                task.scheduled.work_minutes as f64,
                sheet.task_work_minutes(index)
            ));
        }
        let phased = phase_task(&project, &row_calendar(&project, 1), 1, at(2026, 1, 26, 8), at(2026, 1, 29, 17));
        assert_eq!(phased.assignments[1].assignment, 1);
        assert!(close(phased.cost(), sheet.task_cost(1)));
    }

    #[test]
    fn a_contour_shapes_the_work_and_the_cost_follows_it() {
        // Ten days back loaded at one an hour. Project's first tenth runs at
        // 10% of peak and the whole does 60% of a flat assignment's work:
        // 2880 minutes, of which the first day holds a sixtieth.
        let (mut project, _) = one_task(10, 60.0);
        project.tasks[0].assignments[0].contour = WorkContour::BackLoaded;
        let sheet = CostSheet::build(&project);
        assert!(close(sheet.task_work_minutes(0), 2880.0));
        let work = by_day(&sheet.task_work_curve(0, Period::Day));
        assert_eq!(work.first(), Some(&(day(5), 48.0)));
        assert_eq!(work.last(), Some(&(day(16), 480.0)));
        let cost = by_day(&sheet.task_cost_curve(0, Period::Day));
        assert_eq!(cost.first(), Some(&(day(5), 48.0)), "a minute is one");
    }

    #[test]
    fn a_milestone_keeps_its_per_use_cost() {
        let (mut project, ada) = one_task(0, 10.0);
        resource_mut(&mut project, ada).cost_per_use = 40.0;
        let sheet = CostSheet::build(&project);
        assert!(close(sheet.task_cost(0), 40.0));
        assert_eq!(sheet.task_cost_curve(0, Period::Day).entries.len(), 1);
    }
}

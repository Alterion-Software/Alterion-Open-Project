//! Resource levelling.
//!
//! A plan can be sound as a network of dependencies and still be impossible:
//! two tasks on the same Tuesday, each wanting all of one person. Levelling is
//! the answer to that, and by default it is deliberately the dullest answer
//! available. It never shortens work and never reassigns it. It pushes tasks
//! later until nobody is booked past their capacity, and lets the critical
//! path engine recalculate around the delays. The two subtler moves Microsoft
//! Project offers, splitting the remaining work of a task and holding back one
//! assignment while the others carry on, are there when asked for.
//!
//! Overallocation is judged on the basis the options name, a day at a time
//! unless told otherwise, against each resource's availability over time; see
//! `availability`.
//!
//! Every change levelling makes is written down in `Task::leveling_delay`,
//! which plays the part of Project's Leveling Delay field: it carries the
//! delay for display, and what the task looked like before, so that Clear
//! Levelling puts back exactly what levelling took away and nothing a planner
//! wrote. The delay itself is applied as a Start No Earlier Than constraint,
//! because that is what the scheduler knows how to honour.

use std::collections::HashSet;

use chrono::{Duration, NaiveDateTime};
use serde::{Deserialize, Serialize};

use crate::availability::{self, LevelBasis, Load, OverloadPeriod};
use crate::calendar::WorkCalendar;
use crate::effective::EffectiveCalendars;
use crate::model::{ConstraintType, Project, ResourceId, ResourceKind, Task, TaskId, TaskMode};
use crate::parity::{TaskSegment, MAX_PRIORITY};

/// How many changes one run will make before giving up.
///
/// Every accepted change moves work strictly later, so the loop cannot cycle,
/// and a plan of any sane size settles in a handful of moves. The cap is for
/// the pathological plan where each move opens a fresh conflict further out,
/// which would otherwise walk the dates forwards indefinitely.
const MAX_MOVES: usize = 500;

/// Work is compared in unit-minutes, which are sums of fractions.
const WORK_TOLERANCE: f64 = 1e-6;

/// Which part of the plan a run of levelling is allowed to touch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LevelScope {
    EntireProject,
    /// Only these rows may be delayed. Everything else still counts towards the
    /// load, because a resource being double booked is a fact about the plan
    /// and not about what happens to be selected.
    Selected(Vec<usize>),
    /// Only this resource's conflicts are worked on; anyone else stays as they
    /// are, overallocated or not.
    Resource(ResourceId),
}

/// Which task yields when two of them want the same person at the same time.
///
/// Whatever the order, a task at `MAX_PRIORITY` keeps its dates: Project
/// treats a priority of 1000 as "do not level", so the others yield to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelOrder {
    /// Project's Standard order: least slack first, then the earlier start,
    /// then the higher priority, then row order. The tasks holding up the
    /// finish keep their dates and the ones with room to spare move.
    Standard,
    /// Project's ID Only: ascending task id and nothing else, so the outcome
    /// is predictable even where it is not the cheapest.
    IdOnly,
    /// Project's Priority, Standard: the higher Priority field keeps its
    /// dates, and ties fall back to the Standard criteria.
    PriorityFirst,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelingOptions {
    pub scope: LevelScope,
    /// Project's "Level only within available slack": never push the project
    /// finish date, whatever it costs in unresolved conflicts.
    pub only_within_slack: bool,
    /// Whether manually scheduled tasks may be delayed. Off by default, since
    /// the point of scheduling a task by hand is that it stays where it is put.
    pub level_manual: bool,
    pub order: LevelOrder,
    /// Project's "Look for overallocations on a ... basis".
    pub basis: LevelBasis,
    /// Project's "Clear leveling values before leveling". Project ticks it by
    /// default; it is off here so that levelling a levelled plan again does
    /// what it always did here, which is to build on the earlier run.
    pub clear_first: bool,
    /// Project's "Leveling can adjust individual assignments on a task": hold
    /// back only the overbooked person's share of a task while the rest of the
    /// team starts on time.
    pub adjust_assignments: bool,
    /// Project's "Leveling can create splits in remaining work": a task that
    /// runs into a conflict part way through stops there and resumes when the
    /// resource is free, rather than the whole task waiting.
    pub split_remaining: bool,
    /// Project's "Level from" and "To": conflicts wholly outside the range are
    /// left alone, and a task that starts before the range is not moved.
    pub from: Option<NaiveDateTime>,
    pub to: Option<NaiveDateTime>,
    /// Project's "Level resources with the proposed booking type". Off by
    /// default, as in Project: a proposed booking is a pencilled-in one, and
    /// its overallocation is left for the planner to firm up or drop rather
    /// than moving committed work around it.
    pub level_proposed: bool,
}

impl Default for LevelingOptions {
    fn default() -> Self {
        Self {
            scope: LevelScope::EntireProject,
            only_within_slack: false,
            level_manual: false,
            order: LevelOrder::Standard,
            basis: LevelBasis::Day,
            clear_first: false,
            adjust_assignments: false,
            split_remaining: false,
            from: None,
            to: None,
            level_proposed: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LevelingResult {
    /// Row index and the working minutes its work was pushed back by, so a
    /// caller can undo exactly this run rather than guessing at it later.
    pub delayed: Vec<(usize, i64)>,
    /// Rows levelling split, a subset of `delayed`.
    pub split: Vec<usize>,
    /// Assignments levelling held back without moving their task, as row and
    /// resource.
    pub held_back: Vec<(usize, ResourceId)>,
    /// Resources that were overallocated before the run and are not after it.
    pub resolved: usize,
    /// Resources still overallocated when the run finished.
    pub remaining: usize,
}

/// What levelling did to one task, kept on the task so it can be shown and
/// taken back. Project's Leveling Delay, plus what it needs to undo itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelingDelay {
    /// Project's Leveling Delay: how far the task's start was pushed, in
    /// elapsed minutes, which is the elapsed days Project shows it in.
    pub elapsed_minutes: i64,
    /// The constraint the task had before levelling replaced it with a Start
    /// No Earlier Than, so clearing does not throw away the planner's own.
    pub prior_constraint: ConstraintType,
    pub prior_constraint_date: Option<NaiveDateTime>,
    /// The segments the task had before levelling split it.
    #[serde(default)]
    pub prior_segments: Vec<TaskSegment>,
    /// Project's assignment Leveling Delay: elapsed minutes after the task's
    /// start at which one resource's share of the work begins.
    #[serde(default)]
    pub assignment_delays: Vec<(ResourceId, i64)>,
}

/// The Leveling Delay column for a task, in elapsed minutes. Zero for a task
/// levelling has not moved.
pub fn leveling_delay_minutes(task: &Task) -> i64 {
    task.leveling_delay.as_ref().map_or(0, |record| record.elapsed_minutes)
}

/// Elapsed minutes after the task's start at which `resource`'s share begins.
pub fn assignment_delay(task: &Task, resource: ResourceId) -> i64 {
    task.leveling_delay
        .as_ref()
        .and_then(|record| record.assignment_delays.iter().find(|(id, _)| *id == resource))
        .map_or(0, |(_, minutes)| *minutes)
}

/// Level the plan, reschedule it, and report what moved.
pub fn level(project: &mut Project, options: &LevelingOptions) -> LevelingResult {
    let candidates = candidate_rows(project, options);
    if options.clear_first {
        let mut rows: Vec<usize> = candidates.iter().copied().collect();
        rows.sort_unstable();
        clear_leveling_rows(project, &rows);
    }
    let Ok(before) = crate::schedule(project) else {
        // Nothing can be levelled against dates that do not exist, and the
        // circular link that stopped the scheduler is the better thing to put
        // in front of the planner anyway.
        return LevelingResult::default();
    };

    let run = Run {
        options,
        candidates: &candidates,
        baseline_finish: before.finish,
        calendars: EffectiveCalendars::build(project),
    };
    // Resources on a proposed booking are left out unless asked for: their
    // conflicts are neither resolved nor counted.
    let proposed: HashSet<ResourceId> = project
        .resources
        .iter()
        .filter(|r| !options.level_proposed && r.booking == crate::parity::BookingType::Proposed)
        .map(|r| r.id)
        .collect();
    let in_play = |mut conflicts: Vec<OverloadPeriod>| {
        conflicts.retain(|o| !proposed.contains(&o.resource));
        conflicts
    };
    let mut load = Load::build(project, &run.calendars);
    let mut conflicts = in_play(load.overloads(project, options.basis));
    let was_over: HashSet<ResourceId> = conflicts.iter().map(|o| o.resource).collect();

    let mut outcome = LevelingResult::default();
    // Conflicts nothing can be done about, so the search moves past them
    // instead of offering them again.
    let mut stuck: HashSet<(ResourceId, NaiveDateTime)> = HashSet::new();
    let mut moves = 0usize;

    while moves < MAX_MOVES {
        let Some(conflict) = next_conflict(&conflicts, options, &stuck).cloned() else {
            break;
        };
        if resolve_one(project, &load, &conflict, &run, &mut outcome) {
            moves += 1;
            // A move changes every date after it, so a conflict written off
            // earlier may now involve different tasks and deserves another
            // look. The move counter still bounds the whole run.
            stuck.clear();
            load = Load::build(project, &run.calendars);
            conflicts = in_play(load.overloads(project, options.basis));
        } else {
            stuck.insert((conflict.resource, conflict.start));
        }
    }

    outcome.delayed.sort_by_key(|(index, _)| *index);
    outcome.split.sort_unstable();
    let still_over: HashSet<ResourceId> = conflicts.iter().map(|o| o.resource).collect();
    outcome.resolved = was_over.difference(&still_over).count();
    outcome.remaining = still_over.len();
    outcome
}

/// Take every levelling change back out and reschedule, returning how many
/// rows were changed. Project's Clear Leveling for the entire project.
pub fn clear_leveling(project: &mut Project) -> usize {
    let rows: Vec<usize> = (0..project.tasks.len()).collect();
    clear_leveling_rows(project, &rows)
}

/// Clear Leveling for the selected tasks only.
///
/// Only what levelling wrote is touched: the constraint, the segments and the
/// assignment delays go back to what the record says they were, so a Start No
/// Earlier Than the planner typed in survives.
pub fn clear_leveling_rows(project: &mut Project, rows: &[usize]) -> usize {
    let mut cleared = 0;
    for &row in rows {
        let Some(task) = project.tasks.get_mut(row) else {
            continue;
        };
        let Some(record) = task.leveling_delay.take() else {
            continue;
        };
        task.constraint = record.prior_constraint;
        task.constraint_date = record.prior_constraint_date;
        task.segments = record.prior_segments;
        cleared += 1;
    }
    if cleared > 0 {
        let _ = crate::schedule(project);
    }
    cleared
}

// ---- picking the conflict -----------------------------------------------

/// Rows levelling is allowed to delay, before any per-task objection.
fn candidate_rows(project: &Project, options: &LevelingOptions) -> HashSet<usize> {
    let all = (0..project.tasks.len()).filter(|&index| is_levellable_row(project, index));
    match &options.scope {
        LevelScope::EntireProject | LevelScope::Resource(_) => all.collect(),
        LevelScope::Selected(rows) => {
            // A summary in the selection means its children: a summary has no
            // dates of its own to delay.
            let mut wanted: HashSet<usize> = HashSet::new();
            for &row in rows {
                if row < project.tasks.len() {
                    wanted.extend(project.leaf_indices(row));
                }
            }
            all.filter(|index| wanted.contains(index)).collect()
        }
    }
}

/// Whether a row has dates of its own that a delay could act on.
fn is_levellable_row(project: &Project, index: usize) -> bool {
    !project.is_summary(index) && project.tasks.get(index).is_some_and(|task| task.active)
}

/// The earliest overloaded period in scope and in range, skipping the ones
/// already written off. The list is sorted by start then resource id, so two
/// runs over the same plan always pick the same conflict.
fn next_conflict<'a>(
    conflicts: &'a [OverloadPeriod],
    options: &LevelingOptions,
    stuck: &HashSet<(ResourceId, NaiveDateTime)>,
) -> Option<&'a OverloadPeriod> {
    conflicts.iter().find(|conflict| {
        let in_scope = match &options.scope {
            LevelScope::Resource(only) => conflict.resource == *only,
            _ => true,
        };
        let in_range = options.from.is_none_or(|from| conflict.end > from)
            && options.to.is_none_or(|to| conflict.start < to);
        in_scope && in_range && !stuck.contains(&(conflict.resource, conflict.start))
    })
}

/// Where a row sits in the queue for keeping its dates. Lowest keeps.
fn order_key(
    project: &Project,
    index: usize,
    order: LevelOrder,
) -> (u16, i64, NaiveDateTime, u16, TaskId) {
    let Some(task) = project.tasks.get(index) else {
        // A row that is not there sorts last rather than panicking the run.
        return (u16::MAX, i64::MAX, project.start_date, u16::MAX, TaskId::MAX);
    };
    let priority = task.priority.min(MAX_PRIORITY);
    // A task that may never move has to be the one the others wait behind,
    // or the conflict would be offered to it and written off as stuck.
    let pinned = u16::from(priority < MAX_PRIORITY);
    let slack = task.scheduled.total_slack_minutes;
    match order {
        LevelOrder::IdOnly => (pinned, 0, project.start_date, 0, task.id),
        LevelOrder::Standard => (pinned, slack, task.scheduled.start, MAX_PRIORITY - priority, task.id),
        LevelOrder::PriorityFirst => (MAX_PRIORITY - priority, slack, task.scheduled.start, 0, task.id),
    }
}

// ---- making the move ----------------------------------------------------

/// What one levelling run knows before it starts and does not change.
///
/// Gathered into one place because every step needs all of it and passing the
/// four separately made the signatures longer than the work they described.
struct Run<'a> {
    options: &'a LevelingOptions,
    /// Rows this run is allowed to touch at all.
    candidates: &'a HashSet<usize>,
    /// The finish the plan had before anything moved, which is what
    /// `only_within_slack` measures a proposed change against.
    baseline_finish: NaiveDateTime,
    /// What each row is worked to. Levelling changes assignments and calendars
    /// not at all, so this is composed once for the whole run.
    calendars: EffectiveCalendars,
}

/// Unit-minutes `row` books on the conflict's resource inside its period.
fn work_in(load: &Load, row: usize, conflict: &OverloadPeriod) -> f64 {
    load.of(conflict.resource)
        .iter()
        .filter(|booking| booking.row == row)
        .map(|booking| booking.work_within(conflict.start, conflict.end))
        .sum()
}

/// Try to clear one overloaded period. Reports whether anything actually
/// changed, so the caller can write the conflict off when not.
fn resolve_one(
    project: &mut Project,
    load: &Load,
    conflict: &OverloadPeriod,
    run: &Run<'_>,
    outcome: &mut LevelingResult,
) -> bool {
    let bookings = load.of(conflict.resource);
    let mut running: Vec<usize> = bookings
        .iter()
        .filter(|booking| booking.work_within(conflict.start, conflict.end) > 0.0)
        .map(|booking| booking.row)
        .collect();
    running.sort_unstable();
    running.dedup();
    if running.len() < 2 {
        // One task on its own can book more of somebody than they have. Moving
        // it takes the problem with it, so it stays put and gets reported.
        return false;
    }
    running.sort_by_key(|&index| order_key(project, index, run.options.order));

    let mut booked = 0.0f64;
    let mut kept_finish: Option<NaiveDateTime> = None;
    let mut overflow: Vec<usize> = Vec::new();
    for &index in &running {
        let work = work_in(load, index, conflict);
        // When this row's call on the resource ends, which for an ordinary
        // task is its finish.
        let finish = bookings
            .iter()
            .filter(|booking| booking.row == index)
            .map(|booking| booking.end)
            .max()
            .unwrap_or(conflict.end);
        // The first task always keeps its dates, even where it alone is over
        // capacity, so that there is something for the rest to wait behind.
        if kept_finish.is_none() || booked + work <= conflict.available + WORK_TOLERANCE {
            booked += work;
            kept_finish = Some(kept_finish.map_or(finish, |kept| kept.max(finish)));
        } else {
            overflow.push(index);
        }
    }
    let Some(kept_finish) = kept_finish else {
        return false;
    };

    // Capacity frees up once the work that kept its place is done, rounded on
    // to the end of a period on the levelling basis, and never before the end
    // of the conflict itself: a day basis cannot see that the afternoon is
    // free, only that the day is. Which instant that lands on is a question
    // for each delayed task's own calendar, below.
    let free_at = match run.options.basis {
        LevelBasis::Minute => kept_finish.max(conflict.end),
        basis => basis.period_end((kept_finish - Duration::minutes(1)).max(conflict.start)),
    };

    // Least important first: the queue is in keeping order, so the tail is what
    // the chosen ordering says should yield.
    for &index in overflow.iter().rev() {
        if !can_be_delayed(project, index, run) {
            continue;
        }
        let calendar = run.calendars.for_row(index).clone();
        let target = calendar.next_working_instant(free_at);
        if run.options.split_remaining
            && split_remaining(project, load, index, conflict, target, run, outcome)
        {
            return true;
        }
        if run.options.adjust_assignments
            && hold_back(project, load, index, conflict, target, run, outcome)
        {
            return true;
        }
        if delay_task(project, index, target, &calendar, run, outcome) {
            return true;
        }
    }

    false
}

/// Whether this particular row will accept a change.
fn can_be_delayed(project: &Project, index: usize, run: &Run<'_>) -> bool {
    if !run.candidates.contains(&index) {
        return false;
    }
    let Some(task) = project.tasks.get(index) else {
        return false;
    };
    if task.mode == TaskMode::Manual && !run.options.level_manual {
        return false;
    }
    // Project never levels a task at priority 1000.
    if task.priority >= MAX_PRIORITY {
        return false;
    }
    // Project levels forward from Level From and leaves what starts before it.
    if run.options.from.is_some_and(|from| task.scheduled.start < from) {
        return false;
    }
    // Work already under way has a start that actually happened, and no amount
    // of levelling makes it happen later.
    if task.percent_complete > 0 {
        return false;
    }
    // Anything but these two is the planner pinning the task deliberately, and
    // overwriting it would throw away what they said.
    matches!(
        task.constraint,
        ConstraintType::AsSoonAsPossible | ConstraintType::StartNoEarlierThan
    )
}

/// The levelling record for a task, opened with what the task looks like now
/// if levelling has not touched it before.
fn record_of(task: &mut Task) -> &mut LevelingDelay {
    let fresh = LevelingDelay {
        elapsed_minutes: 0,
        prior_constraint: task.constraint,
        prior_constraint_date: task.constraint_date,
        prior_segments: task.segments.clone(),
        assignment_delays: Vec::new(),
    };
    task.leveling_delay.get_or_insert(fresh)
}

/// What a change may overwrite, so a refused change can be put back exactly.
struct Snapshot {
    constraint: ConstraintType,
    constraint_date: Option<NaiveDateTime>,
    segments: Vec<TaskSegment>,
    record: Option<LevelingDelay>,
}

impl Snapshot {
    fn take(task: &Task) -> Self {
        Self {
            constraint: task.constraint,
            constraint_date: task.constraint_date,
            segments: task.segments.clone(),
            record: task.leveling_delay.clone(),
        }
    }

    fn restore(self, project: &mut Project, index: usize) {
        if let Some(task) = project.tasks.get_mut(index) {
            task.constraint = self.constraint;
            task.constraint_date = self.constraint_date;
            task.segments = self.segments;
            task.leveling_delay = self.record;
        }
        let _ = crate::schedule(project);
    }
}

/// Push the whole task to `target` with a Start No Earlier Than.
fn delay_task(
    project: &mut Project,
    index: usize,
    target: NaiveDateTime,
    calendar: &WorkCalendar,
    run: &Run<'_>,
    outcome: &mut LevelingResult,
) -> bool {
    let Some(task) = project.tasks.get_mut(index) else {
        return false;
    };
    let was_start = task.scheduled.start;
    if target <= was_start {
        return false;
    }
    let snapshot = Snapshot::take(task);
    record_of(task);
    task.constraint = ConstraintType::StartNoEarlierThan;
    task.constraint_date = Some(target);

    let Ok(report) = crate::schedule(project) else {
        // Dating a task cannot create a dependency loop, so a plan that
        // stops scheduling here was already broken. Put it back untouched.
        snapshot.restore(project, index);
        return false;
    };

    let new_start = project.tasks.get(index).map_or(was_start, |task| task.scheduled.start);
    let moved = calendar.work_minutes_between(was_start, new_start);
    let pushed_the_finish = run.options.only_within_slack && report.finish > run.baseline_finish;
    if pushed_the_finish || moved <= 0 {
        // Either the delay would cost the project its finish date, or the
        // constraint bought nothing and would only clutter the plan.
        snapshot.restore(project, index);
        return false;
    }

    if let Some(record) = project.tasks.get_mut(index).and_then(|task| task.leveling_delay.as_mut()) {
        record.elapsed_minutes += (new_start - was_start).num_minutes();
    }
    record_delay(&mut outcome.delayed, index, moved);
    true
}

/// Split the task where the conflict begins and resume the rest at `target`.
///
/// Project only splits remaining work, so a conflict at or before the task's
/// start is not a split; the whole task is delayed instead.
fn split_remaining(
    project: &mut Project,
    load: &Load,
    index: usize,
    conflict: &OverloadPeriod,
    target: NaiveDateTime,
    run: &Run<'_>,
    outcome: &mut LevelingResult,
) -> bool {
    let calendar = run.calendars.for_row(index);
    let Some(task) = project.tasks.get(index) else {
        return false;
    };
    // Held-back assignments already run on their own clock; splitting the
    // task under them as well is more than one run should untangle.
    if task.leveling_delay.as_ref().is_some_and(|record| !record.assignment_delays.is_empty()) {
        return false;
    }
    let done: i64 = availability::worked_spans(task, calendar, 0)
        .iter()
        .map(|(start, end)| ((*end).min(conflict.start) - *start).num_minutes().max(0))
        .sum();
    let pieces = availability::pieces(task, calendar);
    let total: i64 = pieces.iter().map(|piece| piece.duration_minutes).sum();
    if done <= 0 || done >= total {
        return false;
    }
    let gap = calendar.work_minutes_between(resume_point(calendar, task.scheduled.start, &pieces, done), target);
    if gap <= 0 {
        return false;
    }
    let reshaped = cut(&pieces, done, gap);

    let before = work_in(load, index, conflict);
    let Some(task) = project.tasks.get_mut(index) else {
        return false;
    };
    let snapshot = Snapshot::take(task);
    record_of(task);
    task.segments = reshaped;
    if !accept_reshape(project, index, conflict, before, run) {
        snapshot.restore(project, index);
        return false;
    }
    record_delay(&mut outcome.delayed, index, gap);
    if !outcome.split.contains(&index) {
        outcome.split.push(index);
    }
    true
}

/// Where the remaining work picks up after `done` minutes have been worked.
fn resume_point(
    calendar: &WorkCalendar,
    start: NaiveDateTime,
    pieces: &[TaskSegment],
    done: i64,
) -> NaiveDateTime {
    let mut at = start;
    let mut worked = 0;
    for piece in pieces {
        if piece.gap_before_minutes > 0 {
            at = calendar.add_minutes(at, piece.gap_before_minutes);
        }
        let from = calendar.next_working_instant(at);
        if done < worked + piece.duration_minutes {
            return calendar.add_minutes(from, done - worked);
        }
        at = calendar.add_minutes(from, piece.duration_minutes);
        worked += piece.duration_minutes;
    }
    at
}

/// The segments with `gap` minutes of idle time inserted after `done` minutes
/// of work. Inside a segment that cuts it in two; on a boundary it widens the
/// gap already there.
fn cut(pieces: &[TaskSegment], done: i64, gap: i64) -> Vec<TaskSegment> {
    let mut out = Vec::with_capacity(pieces.len() + 1);
    let mut worked = 0;
    let mut placed = false;
    for piece in pieces {
        if !placed && done < worked + piece.duration_minutes {
            let before = done - worked;
            if before > 0 {
                out.push(TaskSegment { gap_before_minutes: piece.gap_before_minutes, duration_minutes: before });
                out.push(TaskSegment { gap_before_minutes: gap, duration_minutes: piece.duration_minutes - before });
            } else {
                out.push(TaskSegment {
                    gap_before_minutes: piece.gap_before_minutes + gap,
                    duration_minutes: piece.duration_minutes,
                });
            }
            placed = true;
        } else {
            out.push(*piece);
        }
        worked += piece.duration_minutes;
    }
    out
}

/// Hold back only the overbooked resource's share of a task, so the rest of
/// the team starts on time. Only meaningful when somebody else is on it.
fn hold_back(
    project: &mut Project,
    load: &Load,
    index: usize,
    conflict: &OverloadPeriod,
    target: NaiveDateTime,
    run: &Run<'_>,
    outcome: &mut LevelingResult,
) -> bool {
    let Some(task) = project.tasks.get(index) else {
        return false;
    };
    let mut team: Vec<ResourceId> = task
        .assignments
        .iter()
        .filter(|assignment| {
            assignment.units > 0.0
                && project
                    .resource(assignment.resource)
                    .is_some_and(|resource| resource.kind == ResourceKind::Work)
        })
        .map(|assignment| assignment.resource)
        .collect();
    team.sort_unstable();
    team.dedup();
    if team.len() < 2 {
        return false;
    }
    let Some(current) = load
        .of(conflict.resource)
        .iter()
        .filter(|booking| booking.row == index)
        .map(|booking| booking.start)
        .min()
    else {
        return false;
    };
    if target <= current {
        return false;
    }
    let delay = (target - task.scheduled.start).num_minutes();
    let calendar = run.calendars.for_row(index);
    let moved = calendar.work_minutes_between(current, target);

    let before = work_in(load, index, conflict);
    let Some(task) = project.tasks.get_mut(index) else {
        return false;
    };
    let snapshot = Snapshot::take(task);
    let record = record_of(task);
    record.assignment_delays.retain(|(id, _)| *id != conflict.resource);
    record.assignment_delays.push((conflict.resource, delay));
    if !accept_reshape(project, index, conflict, before, run) {
        snapshot.restore(project, index);
        return false;
    }
    record_delay(&mut outcome.delayed, index, moved);
    outcome.held_back.push((index, conflict.resource));
    true
}

/// Whether a split or a held-back assignment did any good, and stayed inside
/// the slack when it had to.
///
/// The reshaped task can end later than its scheduled finish, so slack is
/// judged on where its work really ends: no further past the scheduled finish
/// than the task's own total slack, and never past the plan's finish.
fn accept_reshape(
    project: &mut Project,
    index: usize,
    conflict: &OverloadPeriod,
    before: f64,
    run: &Run<'_>,
) -> bool {
    let Ok(report) = crate::schedule(project) else {
        return false;
    };
    let load = Load::build(project, &run.calendars);
    if work_in(&load, index, conflict) >= before - WORK_TOLERANCE {
        return false;
    }
    if !run.options.only_within_slack {
        return true;
    }
    let Some(task) = project.tasks.get(index) else {
        return false;
    };
    let ends = task
        .assignments
        .iter()
        .flat_map(|assignment| load.of(assignment.resource))
        .filter(|booking| booking.row == index)
        .map(|booking| booking.end)
        .max()
        .unwrap_or(task.scheduled.finish);
    let overrun = run.calendars.for_row(index).work_minutes_between(task.scheduled.finish, ends);
    report.finish <= run.baseline_finish
        && ends <= run.baseline_finish
        && overrun <= task.scheduled.total_slack_minutes.max(0)
}

/// Add to a row's running total, so a task changed twice reports one figure.
fn record_delay(delayed: &mut Vec<(usize, i64)>, index: usize, minutes: i64) {
    if let Some(entry) = delayed.iter_mut().find(|(row, _)| *row == index) {
        entry.1 += minutes;
    } else {
        delayed.push((index, minutes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Assignment, Link};
    use crate::parity::AvailabilityPeriod;
    use crate::MINUTES_PER_DAY;
    use chrono::NaiveDate;

    fn at(y: i32, m: u32, d: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap()
    }

    fn assign(project: &mut Project, index: usize, resource: ResourceId, units: f64) {
        if let Some(task) = project.tasks.get_mut(index) {
            task.assignments.push(Assignment { resource, units, ..Default::default() });
        }
    }

    /// Two two-day tasks that both want all of Ana from Monday 17 August 2026.
    fn clash() -> (Project, ResourceId) {
        let mut project = Project::blank(at(2026, 8, 17));
        let ana = project.add_resource("Ana");
        project.push_task("One", 2 * MINUTES_PER_DAY);
        project.push_task("Two", 2 * MINUTES_PER_DAY);
        assign(&mut project, 0, ana, 1.0);
        assign(&mut project, 1, ana, 1.0);
        let _ = crate::schedule(&mut project);
        (project, ana)
    }

    #[test]
    fn a_proposed_booking_is_levelled_only_when_asked() {
        let (mut project, ana) = clash();
        if let Some(resource) = project.resources.iter_mut().find(|r| r.id == ana) {
            resource.booking = crate::parity::BookingType::Proposed;
        }
        let left = level(&mut project, &LevelingOptions::default());
        assert!(left.delayed.is_empty(), "a proposed booking is left for the planner");
        assert_eq!(left.remaining, 0, "and not counted as unresolved");
        let asked = level(&mut project, &LevelingOptions { level_proposed: true, ..LevelingOptions::default() });
        assert_eq!(asked.delayed.len(), 1, "with the box ticked it levels as any other");
    }

    #[test]
    fn two_tasks_sharing_one_resource_are_pushed_apart() {
        let (mut project, _) = clash();
        assert_eq!(project.tasks[0].scheduled.start, project.tasks[1].scheduled.start);

        let result = level(&mut project, &LevelingOptions::default());
        assert_eq!(result.delayed.len(), 1, "only one of the pair needs to move");
        assert_eq!(result.resolved, 1);
        assert_eq!(result.remaining, 0);
        assert!(
            project.tasks[1].scheduled.start > project.tasks[0].scheduled.finish,
            "the delayed task waits for the other to finish"
        );
    }

    #[test]
    fn levelling_does_not_move_work_onto_a_day_nobody_is_there() {
        // Ana is booked twice over on the Monday and is then away all week.
        // The delayed task has to land the following Monday: pushing it to a
        // day she is not there would clear the report and not the problem.
        let (mut project, ana) = clash();
        if let Some(resource) = project.resources.iter_mut().find(|r| r.id == ana) {
            resource.calendar_exceptions.push(crate::CalendarException {
                name: "Leave".into(),
                from: NaiveDate::from_ymd_opt(2026, 8, 19).unwrap(),
                to: NaiveDate::from_ymd_opt(2026, 8, 28).unwrap(),
                shifts: crate::DayShifts::nonworking(),
                recurrence: None,
            });
        }
        let _ = crate::schedule(&mut project);

        let result = level(&mut project, &LevelingOptions::default());
        assert_eq!(result.delayed.len(), 1);

        let moved = project.tasks[1].scheduled.start;
        assert!(
            moved.date() >= NaiveDate::from_ymd_opt(2026, 8, 31).unwrap(),
            "it waits until she is back, landing on {moved} instead"
        );
        assert!(
            project
                .resource(ana)
                .is_some_and(|r| r.calendar_exceptions.iter().all(|ex| moved.date() > ex.to)),
            "and not in the middle of her leave"
        );
    }

    #[test]
    fn levelling_within_slack_never_moves_the_project_finish() {
        // The whole promise of the option: an unresolved conflict is preferred
        // to a plan that quietly finishes later than it said it would. That
        // holds whatever else levelling is allowed to do.
        let (mut project, _) = clash();
        let finish_before = project.finish_date;

        let options = LevelingOptions {
            only_within_slack: true,
            ..LevelingOptions::default()
        };
        let result = level(&mut project, &options);

        assert_eq!(project.finish_date, finish_before, "the date is untouched");
        assert!(result.delayed.is_empty(), "there was no slack to spend");
        assert_eq!(result.remaining, 1, "and it says so rather than pretending");

        let (mut project, _) = clash();
        let everything = LevelingOptions {
            only_within_slack: true,
            split_remaining: true,
            adjust_assignments: true,
            basis: LevelBasis::Minute,
            ..LevelingOptions::default()
        };
        let result = level(&mut project, &everything);
        assert_eq!(project.finish_date, finish_before);
        assert!(result.delayed.is_empty());
    }

    #[test]
    fn levelling_within_slack_still_spends_the_slack_a_task_has() {
        // The option limits levelling, it does not switch it off, so a conflict
        // that fits inside the float must still be cleared.
        let (mut project, _) = clash();
        project.push_task("Long haul", 10 * MINUTES_PER_DAY);
        let _ = crate::schedule(&mut project);
        let finish_before = project.finish_date;

        let options = LevelingOptions {
            only_within_slack: true,
            ..LevelingOptions::default()
        };
        let result = level(&mut project, &options);

        assert_eq!(result.resolved, 1);
        assert_eq!(result.remaining, 0);
        assert_eq!(project.finish_date, finish_before);
    }

    #[test]
    fn a_summary_row_is_never_delayed_itself() {
        // Its span is rolled up from its children, so a constraint on it would
        // be overwritten by the next reschedule anyway.
        let mut project = Project::blank(at(2026, 8, 17));
        let ana = project.add_resource("Ana");
        project.push_task("Phase", MINUTES_PER_DAY);
        project.push_task("One", 2 * MINUTES_PER_DAY);
        project.push_task("Two", 2 * MINUTES_PER_DAY);
        project.tasks[1].outline_level = 1;
        project.tasks[2].outline_level = 1;
        assign(&mut project, 1, ana, 1.0);
        assign(&mut project, 2, ana, 1.0);
        let _ = crate::schedule(&mut project);
        assert!(project.is_summary(0));

        let result = level(&mut project, &LevelingOptions::default());
        assert_eq!(result.remaining, 0);
        assert_eq!(project.tasks[0].constraint, ConstraintType::AsSoonAsPossible);
        assert!(
            result.delayed.iter().all(|(row, _)| *row != 0),
            "the child moved, not the heading"
        );
    }

    #[test]
    fn an_inactive_task_is_left_out_of_the_reckoning() {
        // The scheduler leaves it out of the plan, so it cannot be booking
        // anybody and there is nothing to level.
        let (mut project, _) = clash();
        project.tasks[1].active = false;
        let _ = crate::schedule(&mut project);

        let result = level(&mut project, &LevelingOptions::default());
        assert!(result.delayed.is_empty());
        assert_eq!(result.remaining, 0);
        assert_eq!(project.tasks[1].constraint, ConstraintType::AsSoonAsPossible);
    }

    #[test]
    fn a_manually_scheduled_task_is_only_moved_when_asked_for() {
        // The point of scheduling a task by hand is that it stays where it was
        // put, so levelling has to be told before it overrides that.
        let (mut project, _) = clash();
        project.tasks[1].mode = TaskMode::Manual;
        project.tasks[1].manual_start = Some(at(2026, 8, 17));
        let _ = crate::schedule(&mut project);

        let left_alone = level(&mut project, &LevelingOptions::default());
        assert!(left_alone.delayed.is_empty());
        assert_eq!(left_alone.remaining, 1);

        let options = LevelingOptions {
            level_manual: true,
            ..LevelingOptions::default()
        };
        let asked_for = level(&mut project, &options);
        assert_eq!(asked_for.delayed.len(), 1);
        assert_eq!(asked_for.remaining, 0);
    }

    /// One and Two clash on Ana; Two feeds a long task, so only One has slack.
    fn clash_with_uneven_slack() -> Project {
        let mut project = Project::blank(at(2026, 8, 17));
        let ana = project.add_resource("Ana");
        project.push_task("One", 2 * MINUTES_PER_DAY);
        let two = project.push_task("Two", 2 * MINUTES_PER_DAY);
        let tail = project.push_task("Tail", 10 * MINUTES_PER_DAY);
        assign(&mut project, 0, ana, 1.0);
        assign(&mut project, 1, ana, 1.0);
        project.links.push(Link::finish_to_start(two, tail));
        let _ = crate::schedule(&mut project);
        project
    }

    #[test]
    fn the_levelling_order_decides_which_task_yields() {
        // All three in one place because the whole point of the setting is the
        // contrast: the same clash resolves differently on each.
        let mut standard = clash_with_uneven_slack();
        let result = level(&mut standard, &LevelingOptions::default());
        assert!(standard.tasks[0].scheduled.total_slack_minutes >= 0);
        assert_eq!(result.delayed.len(), 1);
        assert_eq!(result.delayed[0].0, 0, "Standard moves the task with float");

        let mut by_id = clash_with_uneven_slack();
        let result = level(
            &mut by_id,
            &LevelingOptions {
                order: LevelOrder::IdOnly,
                ..LevelingOptions::default()
            },
        );
        assert_eq!(result.delayed[0].0, 1, "IdOnly moves the higher id");

        // Priority, Standard: the task with the higher Priority keeps its
        // dates even though it has the float to spare.
        let mut by_priority = clash_with_uneven_slack();
        by_priority.tasks[0].priority = 700;
        let result = level(
            &mut by_priority,
            &LevelingOptions {
                order: LevelOrder::PriorityFirst,
                ..LevelingOptions::default()
            },
        );
        assert_eq!(result.delayed[0].0, 1, "PriorityFirst spares the higher priority");
    }

    #[test]
    fn a_task_at_priority_1000_never_moves() {
        // Project's "do not level". Under every order it is the others that
        // wait, even where the order on its own would have moved it.
        for order in [LevelOrder::Standard, LevelOrder::IdOnly, LevelOrder::PriorityFirst] {
            let (mut project, _) = clash();
            project.tasks[0].priority = MAX_PRIORITY - 1;
            project.tasks[1].priority = MAX_PRIORITY;
            let start = project.tasks[1].scheduled.start;

            let result = level(&mut project, &LevelingOptions { order, ..LevelingOptions::default() });
            assert_eq!(project.tasks[1].scheduled.start, start, "{order:?} left it alone");
            assert_eq!(result.delayed.iter().map(|(row, _)| *row).collect::<Vec<_>>(), vec![0]);
            assert_eq!(result.remaining, 0);
        }

        // With nobody else to move, the conflict stands.
        let (mut project, _) = clash();
        project.tasks[0].priority = MAX_PRIORITY;
        project.tasks[1].priority = MAX_PRIORITY;
        let result = level(&mut project, &LevelingOptions::default());
        assert!(result.delayed.is_empty());
        assert_eq!(result.remaining, 1);
    }

    #[test]
    fn a_task_pinned_by_an_inflexible_constraint_is_not_moved() {
        // Overwriting a Must Start On would throw away something the planner
        // said outright, which is worse than leaving the conflict standing.
        let (mut project, _) = clash();
        project.tasks[1].constraint = ConstraintType::MustStartOn;
        project.tasks[1].constraint_date = Some(at(2026, 8, 17));
        let _ = crate::schedule(&mut project);

        let options = LevelingOptions {
            order: LevelOrder::IdOnly,
            ..LevelingOptions::default()
        };
        let result = level(&mut project, &options);

        assert!(result.delayed.is_empty());
        assert_eq!(result.remaining, 1);
        assert_eq!(project.tasks[1].constraint, ConstraintType::MustStartOn);
    }

    #[test]
    fn levelling_one_resource_leaves_the_others_alone() {
        let mut project = Project::blank(at(2026, 8, 17));
        let ana = project.add_resource("Ana");
        let bob = project.add_resource("Bob");
        for name in ["A1", "A2", "B1", "B2"] {
            project.push_task(name, 2 * MINUTES_PER_DAY);
        }
        assign(&mut project, 0, ana, 1.0);
        assign(&mut project, 1, ana, 1.0);
        assign(&mut project, 2, bob, 1.0);
        assign(&mut project, 3, bob, 1.0);
        let _ = crate::schedule(&mut project);

        let options = LevelingOptions {
            scope: LevelScope::Resource(ana),
            ..LevelingOptions::default()
        };
        let result = level(&mut project, &options);

        assert_eq!(result.resolved, 1, "Ana is sorted out");
        assert_eq!(result.remaining, 1, "Bob is honestly still double booked");
        assert_eq!(project.tasks[3].constraint, ConstraintType::AsSoonAsPossible);
    }

    #[test]
    fn one_task_that_alone_exceeds_its_resource_is_reported_rather_than_chased() {
        // Delaying it would take the overallocation with it for ever, so the
        // run has to recognise the case and stop instead of walking the dates.
        let mut project = Project::blank(at(2026, 8, 17));
        let ana = project.add_resource("Ana");
        project.push_task("Too much", 2 * MINUTES_PER_DAY);
        assign(&mut project, 0, ana, 2.0);
        let _ = crate::schedule(&mut project);

        let start_before = project.tasks[0].scheduled.start;
        let result = level(&mut project, &LevelingOptions::default());

        assert!(result.delayed.is_empty());
        assert_eq!(result.remaining, 1);
        assert_eq!(project.tasks[0].scheduled.start, start_before);
    }

    #[test]
    fn clearing_levelling_puts_the_delayed_task_back() {
        let (mut project, _) = clash();
        let starts_before: Vec<NaiveDateTime> =
            project.tasks.iter().map(|t| t.scheduled.start).collect();

        let result = level(&mut project, &LevelingOptions::default());
        assert_eq!(result.delayed.len(), 1);

        let cleared = clear_leveling(&mut project);
        assert_eq!(cleared, 1);
        let starts_after: Vec<NaiveDateTime> =
            project.tasks.iter().map(|t| t.scheduled.start).collect();
        assert_eq!(starts_after, starts_before);
        assert!(
            project
                .tasks
                .iter()
                .all(|t| t.constraint == ConstraintType::AsSoonAsPossible)
        );
    }

    #[test]
    fn the_leveling_delay_is_shown_and_cleared_like_projects() {
        // Two is pushed from Monday 08:00 to Wednesday 08:00: two elapsed days,
        // which is how Project's Leveling Delay column reads it.
        let (mut project, _) = clash();
        level(&mut project, &LevelingOptions::default());
        assert_eq!(leveling_delay_minutes(&project.tasks[1]), 2 * 24 * 60);
        assert_eq!(leveling_delay_minutes(&project.tasks[0]), 0);

        assert_eq!(clear_leveling_rows(&mut project, &[0]), 0, "nothing to clear on One");
        assert_eq!(clear_leveling_rows(&mut project, &[1]), 1);
        assert_eq!(leveling_delay_minutes(&project.tasks[1]), 0);
    }

    #[test]
    fn clearing_levelling_keeps_a_constraint_the_planner_wrote() {
        // The planner's own Start No Earlier Than is not levelling's to clear:
        // levelling replaced it, so clearing puts it back.
        let (mut project, _) = clash();
        project.tasks[1].constraint = ConstraintType::StartNoEarlierThan;
        project.tasks[1].constraint_date = Some(at(2026, 8, 17));
        let _ = crate::schedule(&mut project);

        level(&mut project, &LevelingOptions::default());
        assert!(project.tasks[1].constraint_date > Some(at(2026, 8, 17)));
        clear_leveling(&mut project);
        assert_eq!(project.tasks[1].constraint, ConstraintType::StartNoEarlierThan);
        assert_eq!(project.tasks[1].constraint_date, Some(at(2026, 8, 17)));
    }

    #[test]
    fn clearing_first_relevels_from_scratch() {
        // Levelling twice with clearing builds nothing on the first run: the
        // second gives the same dates and the same single delay.
        let (mut project, _) = clash();
        let options = LevelingOptions { clear_first: true, ..LevelingOptions::default() };
        level(&mut project, &options);
        let first = project.tasks[1].scheduled.start;
        let again = level(&mut project, &options);
        assert_eq!(project.tasks[1].scheduled.start, first);
        assert_eq!(again.delayed.len(), 1);
        assert_eq!(leveling_delay_minutes(&project.tasks[1]), 2 * 24 * 60);
    }

    #[test]
    fn a_conflict_outside_the_levelling_range_is_left_alone() {
        let (mut project, _) = clash();
        let options = LevelingOptions { from: Some(at(2026, 8, 24)), ..LevelingOptions::default() };
        let result = level(&mut project, &options);
        assert!(result.delayed.is_empty());
        assert_eq!(result.remaining, 1);

        let options = LevelingOptions { to: Some(at(2026, 8, 31)), ..LevelingOptions::default() };
        assert_eq!(level(&mut project, &options).remaining, 0);
    }

    #[test]
    fn availability_dropping_mid_task_is_levelled() {
        // Half of Ana each on two parallel tasks is fine until her
        // availability halves, and then one of them has to wait.
        let mut project = Project::blank(at(2026, 8, 17));
        let ana = project.add_resource("Ana");
        project.push_task("One", 2 * MINUTES_PER_DAY);
        project.push_task("Two", 2 * MINUTES_PER_DAY);
        assign(&mut project, 0, ana, 0.5);
        assign(&mut project, 1, ana, 0.5);
        let _ = crate::schedule(&mut project);
        assert_eq!(level(&mut project, &LevelingOptions::default()).remaining, 0);

        if let Some(resource) = project.resources.iter_mut().find(|r| r.id == ana) {
            resource.availability.push(AvailabilityPeriod { from: None, to: None, units: 0.5 });
        }
        let result = level(&mut project, &LevelingOptions::default());
        assert_eq!(result.delayed.len(), 1);
        assert_eq!(result.remaining, 0);
    }

    #[test]
    fn the_levelling_basis_decides_what_counts_as_a_conflict() {
        // Half of Ana all Monday, all of her for its first two hours: six
        // hours in an eight hour day. Day by Day leaves it; Minute by Minute
        // moves the spike.
        let build = || {
            let mut project = Project::blank(at(2026, 8, 17));
            let ana = project.add_resource("Ana");
            project.push_task("Steady", MINUTES_PER_DAY);
            project.push_task("Spike", 120);
            assign(&mut project, 0, ana, 0.5);
            assign(&mut project, 1, ana, 1.0);
            let _ = crate::schedule(&mut project);
            project
        };
        let mut by_day = build();
        assert!(level(&mut by_day, &LevelingOptions::default()).delayed.is_empty());

        let mut by_minute = build();
        let options = LevelingOptions { basis: LevelBasis::Minute, ..LevelingOptions::default() };
        let result = level(&mut by_minute, &options);
        assert_eq!(result.delayed.iter().map(|(row, _)| *row).collect::<Vec<_>>(), vec![1]);
        assert_eq!(result.remaining, 0);
    }

    #[test]
    fn levelling_can_split_the_remaining_work() {
        // Long runs all week; Fixed needs all of Ana on Wednesday and may not
        // move. Long works Monday and Tuesday, waits out Wednesday, and picks
        // up on Thursday: the split Project draws as a dotted gap.
        let mut project = Project::blank(at(2026, 8, 17));
        let ana = project.add_resource("Ana");
        project.push_task("Long", 5 * MINUTES_PER_DAY);
        project.push_task("Fixed", MINUTES_PER_DAY);
        assign(&mut project, 0, ana, 1.0);
        assign(&mut project, 1, ana, 1.0);
        project.tasks[1].constraint = ConstraintType::StartNoEarlierThan;
        project.tasks[1].constraint_date = Some(at(2026, 8, 19));
        project.tasks[1].priority = MAX_PRIORITY;
        let _ = crate::schedule(&mut project);
        let start = project.tasks[0].scheduled.start;

        let options = LevelingOptions { split_remaining: true, ..LevelingOptions::default() };
        let result = level(&mut project, &options);

        assert_eq!(result.split, vec![0]);
        assert_eq!(result.remaining, 0);
        assert_eq!(project.tasks[0].scheduled.start, start, "the work before the clash stays put");
        assert_eq!(
            project.tasks[0].segments,
            vec![
                TaskSegment { gap_before_minutes: 0, duration_minutes: 2 * MINUTES_PER_DAY },
                TaskSegment { gap_before_minutes: MINUTES_PER_DAY, duration_minutes: 3 * MINUTES_PER_DAY },
            ]
        );

        clear_leveling(&mut project);
        assert!(project.tasks[0].segments.is_empty(), "clearing joins it back up");
    }

    #[test]
    fn levelling_can_hold_back_one_assignment() {
        // Ana and Bob share Pair; Bob is also wanted on Solo, which may not
        // move. Only Bob's share of Pair waits, and Ana starts on time.
        let mut project = Project::blank(at(2026, 8, 17));
        let ana = project.add_resource("Ana");
        let bob = project.add_resource("Bob");
        project.push_task("Pair", 2 * MINUTES_PER_DAY);
        project.push_task("Solo", 2 * MINUTES_PER_DAY);
        assign(&mut project, 0, ana, 1.0);
        assign(&mut project, 0, bob, 1.0);
        assign(&mut project, 1, bob, 1.0);
        project.tasks[1].priority = MAX_PRIORITY;
        let _ = crate::schedule(&mut project);
        let start = project.tasks[0].scheduled.start;

        let options = LevelingOptions { adjust_assignments: true, ..LevelingOptions::default() };
        let result = level(&mut project, &options);

        assert_eq!(result.held_back, vec![(0, bob)]);
        assert_eq!(result.remaining, 0);
        assert_eq!(project.tasks[0].scheduled.start, start);
        assert_eq!(assignment_delay(&project.tasks[0], bob), 2 * 24 * 60);
        assert_eq!(assignment_delay(&project.tasks[0], ana), 0);

        clear_leveling(&mut project);
        assert_eq!(assignment_delay(&project.tasks[0], bob), 0);
    }

    #[test]
    fn cutting_on_a_boundary_widens_the_gap_already_there() {
        let pieces = [
            TaskSegment { gap_before_minutes: 0, duration_minutes: 60 },
            TaskSegment { gap_before_minutes: 30, duration_minutes: 60 },
        ];
        assert_eq!(
            cut(&pieces, 60, 15),
            vec![pieces[0], TaskSegment { gap_before_minutes: 45, duration_minutes: 60 }]
        );
    }
}

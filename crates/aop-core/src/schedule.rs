//! Critical path scheduling.
//!
//! The engine schedules leaf tasks only; summary rows are derived afterwards by
//! rolling their children up. Links are allowed to name a summary at either end,
//! and are expanded onto that summary's leaves for ordering purposes. Because
//! the topological order therefore places every leaf of a predecessor before its
//! successor, a summary's rolled-up dates are always known by the time a
//! successor reads them, and a single forward pass is enough.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use chrono::{Duration, NaiveDate, NaiveDateTime};

use crate::calendar::WorkCalendar;
use crate::effective::{effective_calendar, EffectiveCalendars};
use crate::model::{
    ConstraintType, Link, LinkType, Project, ResourceId, ResourceKind, ScheduleFrom, Task, TaskId,
    TaskMode,
};
use crate::parity::LagFormat;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleError {
    /// The names of the tasks forming a dependency loop, in order.
    CircularDependency(Vec<String>),
}

impl std::fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScheduleError::CircularDependency(path) => {
                // A loop of three is readable in full; one of thirty is a wall
                // of text that hides the two tasks the planner has to change.
                const SHOWN: usize = 6;
                let arrow = " \u{2192} ";
                if path.len() <= SHOWN {
                    write!(
                        f,
                        "These tasks depend on each other in a loop:\n\n{}\n\n\
                         A task cannot be linked so that it ends up waiting for itself. \
                         Remove one of the links above to break it.",
                        path.join(arrow)
                    )
                } else {
                    let head = path[..SHOWN - 1].join(arrow);
                    let last = path.last().map(String::as_str).unwrap_or_default();
                    write!(
                        f,
                        "These tasks depend on each other in a loop of {}:\n\n{}{}\u{2026}{}{}\n\n\
                         A task cannot be linked so that it ends up waiting for itself. \
                         Remove one of the links in this loop to break it.",
                        path.len() - 1,
                        head,
                        arrow,
                        arrow,
                        last
                    )
                }
            }
        }
    }
}

impl std::error::Error for ScheduleError {}

#[derive(Debug, Clone, PartialEq)]
pub struct Overallocation {
    pub resource: ResourceId,
    pub resource_name: String,
    pub first_date: NaiveDate,
    pub days: u32,
    pub peak_units: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleReport {
    pub start: NaiveDateTime,
    pub finish: NaiveDateTime,
    pub duration_minutes: i64,
    pub critical_task_count: usize,
    pub total_cost: f64,
    pub total_work_minutes: i64,
    pub overallocations: Vec<Overallocation>,
}

/// The time a task's own span is measured in.
///
/// Working time on its calendar for nearly every task. An elapsed duration,
/// Project's `3ed`, runs on the wall clock instead: nights and weekends count,
/// and the task neither waits for a working morning to begin nor stops at
/// five. Links still measure working lags on the calendar, so only the task's
/// own placement goes through here.
#[derive(Clone, Copy)]
enum Clock<'a> {
    Working(&'a WorkCalendar),
    Elapsed,
}

impl<'a> Clock<'a> {
    fn of(calendar: &'a WorkCalendar, task: &Task) -> Self {
        if task.elapsed_duration {
            Clock::Elapsed
        } else {
            Clock::Working(calendar)
        }
    }

    /// The first moment work can begin at or after `at`.
    fn begin(self, at: NaiveDateTime) -> NaiveDateTime {
        match self {
            Clock::Working(calendar) => calendar.next_working_instant(at),
            Clock::Elapsed => at,
        }
    }

    /// The last moment work can end at or before `at`.
    fn end(self, at: NaiveDateTime) -> NaiveDateTime {
        match self {
            Clock::Working(calendar) => calendar.prev_working_instant(at),
            Clock::Elapsed => at,
        }
    }

    fn add(self, at: NaiveDateTime, minutes: i64) -> NaiveDateTime {
        match self {
            Clock::Working(calendar) => calendar.add_minutes(at, minutes),
            Clock::Elapsed => at + Duration::minutes(minutes.max(0)),
        }
    }

    fn sub(self, at: NaiveDateTime, minutes: i64) -> NaiveDateTime {
        match self {
            Clock::Working(calendar) => calendar.sub_minutes(at, minutes),
            Clock::Elapsed => at - Duration::minutes(minutes.max(0)),
        }
    }

    fn between(self, a: NaiveDateTime, b: NaiveDateTime) -> i64 {
        match self {
            Clock::Working(calendar) => calendar.work_minutes_between(a, b),
            Clock::Elapsed => (b - a).num_minutes(),
        }
    }

    fn marker(self, at: NaiveDateTime) -> NaiveDateTime {
        match self {
            Clock::Working(calendar) => calendar.snap_marker(at),
            Clock::Elapsed => at,
        }
    }
}

/// A link's lag, resolved to minutes of one kind of time.
#[derive(Clone, Copy)]
enum Lag {
    /// Working minutes on the successor's calendar.
    Working(i64),
    /// Wall-clock minutes: Project's `2ed` lag, the concrete curing over a
    /// weekend whether or not anybody is at work.
    Elapsed(i64),
}

impl Lag {
    /// Resolve `link`'s lag. `predecessor` gives the predecessor's duration
    /// and whether it is elapsed, and is only asked for by a percentage lag:
    /// Project reads `FS+50%` as half the predecessor's duration, measured in
    /// the same kind of time that duration is.
    fn of(link: &Link, predecessor: impl FnOnce() -> (i64, bool)) -> Lag {
        match link.lag_format {
            LagFormat::Working => Lag::Working(link.lag_minutes),
            LagFormat::Elapsed => Lag::Elapsed(link.lag_minutes),
            LagFormat::PercentOfPredecessor => {
                let (duration, elapsed) = predecessor();
                let minutes = (duration as f64 * link.lag_minutes as f64 / 100.0).round() as i64;
                if elapsed {
                    Lag::Elapsed(minutes)
                } else {
                    Lag::Working(minutes)
                }
            }
        }
    }

    /// Move `at` by the lag, or back by it when `forwards` is false.
    fn apply(self, calendar: &WorkCalendar, at: NaiveDateTime, forwards: bool) -> NaiveDateTime {
        let sign = if forwards { 1 } else { -1 };
        match self {
            Lag::Working(minutes) => apply_lag(calendar, at, sign * minutes),
            Lag::Elapsed(minutes) => at + Duration::minutes(sign * minutes),
        }
    }
}

/// A predecessor's duration and whether it is elapsed, for a percentage lag.
///
/// A leaf answers with its own scheduled duration. A summary has none of its
/// own, so it answers with the working time its rolled-up span covers, which
/// is the duration Project shows on the summary row.
fn predecessor_duration(project: &Project, leaves: &[usize], id: TaskId) -> (i64, bool) {
    if let [only] = leaves
        && project.tasks[*only].id == id
    {
        let task = &project.tasks[*only];
        return (task.scheduled.duration_minutes, task.elapsed_duration);
    }
    let start = leaves.iter().map(|&i| project.tasks[i].scheduled.start).min();
    let finish = leaves.iter().map(|&i| project.tasks[i].scheduled.finish).max();
    match (start, finish) {
        (Some(start), Some(finish)) => (project.calendar.work_minutes_between(start, finish), false),
        _ => (0, false),
    }
}

/// Where a link places its successor, given the predecessor's dates.
///
/// `span` is the successor's length from start to finish on its own clock,
/// which is its duration unless it is split.
fn driven_start(
    calendar: &WorkCalendar,
    clock: Clock,
    link: &Link,
    lag: Lag,
    pred_start: NaiveDateTime,
    pred_finish: NaiveDateTime,
    span: i64,
) -> NaiveDateTime {
    let anchor = match link.kind {
        LinkType::FS | LinkType::FF => pred_finish,
        LinkType::SS | LinkType::SF => pred_start,
    };
    let lagged = lag.apply(calendar, anchor, true);
    match link.kind {
        // Start-driven links place the start directly.
        LinkType::FS | LinkType::SS => clock.begin(lagged),
        // Finish-driven links place the finish, so back off by the span.
        LinkType::FF | LinkType::SF => clock.sub(lagged, span),
    }
}

/// Where a link places its predecessor's late finish, given the successor's.
fn driven_late_finish(
    calendar: &WorkCalendar,
    clock: Clock,
    link: &Link,
    lag: Lag,
    succ_late_start: NaiveDateTime,
    succ_late_finish: NaiveDateTime,
    span: i64,
) -> NaiveDateTime {
    // The successor end the link reads: its start for FS and SS, its finish
    // for FF and SF. Pairing SS with the finish instead walks the
    // predecessor back from the wrong end and hands an SS chain slack it has
    // not got.
    let anchor = match link.kind {
        LinkType::FS | LinkType::SS => succ_late_start,
        LinkType::FF | LinkType::SF => succ_late_finish,
    };
    let lagged = lag.apply(calendar, anchor, false);
    match link.kind {
        // The predecessor's finish is what the link constrains.
        LinkType::FS | LinkType::FF => clock.end(lagged),
        // The link constrains the predecessor's start, so add the span back.
        LinkType::SS | LinkType::SF => clock.add(lagged, span),
    }
}

fn apply_lag(calendar: &WorkCalendar, at: NaiveDateTime, lag_minutes: i64) -> NaiveDateTime {
    match lag_minutes.cmp(&0) {
        std::cmp::Ordering::Greater => calendar.add_minutes(at, lag_minutes),
        std::cmp::Ordering::Less => calendar.sub_minutes(at, -lag_minutes),
        std::cmp::Ordering::Equal => at,
    }
}

/// How long a task that has not started runs from start to finish on its own
/// clock: its duration, plus the idle gaps between the pieces if it is split.
fn planned_span(task: &Task) -> i64 {
    let gaps: i64 = task
        .segments
        .iter()
        .skip(1)
        .map(|segment| segment.gap_before_minutes.max(0))
        .sum();
    task.duration_minutes + gaps
}

/// Where a task's work falls once its start is known.
struct Placement {
    /// The working stretches, in order. One for an unsplit task.
    pieces: Vec<(NaiveDateTime, NaiveDateTime)>,
    /// What the Duration column shows: actual plus remaining for a task under
    /// way, the typed duration otherwise. Never includes the gaps.
    duration: i64,
    /// Start to finish on the task's clock, gaps included. The backward pass
    /// walks this far back from a late finish.
    span: i64,
}

/// Lay a task out from `start`.
///
/// Actuals win over everything, as they do in Project: a task with an actual
/// finish is exactly where it happened, and one with only an actual start
/// keeps the part done where it was done. Its remaining work follows straight
/// on unless something says it resumed later: the Resume date, or with
/// `Project::move_remaining_to_status_date` on, the status date (`floor`).
/// A split task that has not started is laid out piece by piece.
fn place(task: &Task, clock: Clock, start: NaiveDateTime, moves: &StatusMoves) -> Placement {
    let duration = task.duration_minutes.max(0);

    if let Some(finish) = task.actual_finish {
        let start = start.min(finish);
        let span = clock.between(start, finish);
        return Placement {
            pieces: vec![(start, finish)],
            duration: task.actual_duration_minutes.unwrap_or(span),
            span,
        };
    }

    if task.actual_start.is_some() {
        // Project's own derivation: actual duration is the share percent
        // complete says has gone, remaining is the rest, and either can be
        // typed over to re-estimate.
        let actual = task
            .actual_duration_minutes
            .unwrap_or(duration * i64::from(task.percent_complete.min(100)) / 100)
            .max(0);
        let remaining = task
            .remaining_duration_minutes
            .unwrap_or(duration - actual)
            .max(0);
        let mut start = start;
        let mut done = match task.stop {
            Some(stop) if stop >= start => stop,
            _ if actual > 0 => clock.add(start, actual),
            _ => start,
        };

        // "Move end of completed parts after status date back to status
        // date": work reported as done cannot have happened after the date it
        // was reported on, so the completed part is slid back to end there.
        // The remaining part goes with it, or stays where it was and leaves
        // the task split.
        if let Some(status) = moves.status
            && moves.completed_back
            && actual > 0
            && done > status
        {
            let left_off = done;
            done = clock.end(status);
            start = clock.sub(done, actual);
            if remaining > 0 && !moves.remaining_back && clock.begin(left_off) > clock.begin(done) {
                let picks_up = clock.begin(left_off);
                let pieces = vec![(start, done), (picks_up, clock.add(picks_up, remaining))];
                return Placement {
                    span: clock.between(start, pieces[1].1),
                    pieces,
                    duration: actual + remaining,
                };
            }
        }

        let own_resume = task.resume.map_or(done, |resume| resume.max(done));
        let floor = moves.floor();
        let resume = floor.map_or(own_resume, |floor| floor.max(own_resume));
        let pieces = if remaining == 0 {
            vec![(start, done)]
        } else if actual > 0 && clock.begin(resume) > clock.begin(done) {
            let picks_up = clock.begin(resume);
            if moves.completed_forward && resume > own_resume {
                // "And move end of completed parts forward to status date":
                // the completed part follows the remaining part up to the
                // status date, so the task moves whole rather than splitting.
                start = clock.sub(picks_up, actual);
                vec![(start, clock.add(picks_up, remaining))]
            } else {
                vec![(start, done), (picks_up, clock.add(picks_up, remaining))]
            }
        } else {
            vec![(start, clock.add(done, remaining))]
        };
        let finish = pieces.last().map_or(start, |piece| piece.1);
        return Placement {
            pieces,
            duration: actual + remaining,
            span: clock.between(start, finish),
        };
    }

    if duration == 0 {
        // A milestone is an instant, not a span. Snapping it the way a task
        // start is snapped would push a marker sitting at the end of a working
        // day into the following morning, landing it on the wrong date.
        let at = clock.marker(start);
        return Placement { pieces: vec![(at, at)], duration, span: 0 };
    }

    if task.segments.len() > 1 {
        // Project keeps a split as "work this much, stop this long, work
        // again", so the pieces move with the task. The last piece takes
        // whatever of the duration the earlier ones left, so a duration
        // edited after the split still adds up.
        let mut pieces = Vec::with_capacity(task.segments.len());
        let mut cursor = start;
        let mut left = duration;
        let last = task.segments.len() - 1;
        for (n, segment) in task.segments.iter().enumerate() {
            if left <= 0 {
                break;
            }
            if n > 0 {
                cursor = clock.add(cursor, segment.gap_before_minutes.max(0));
            }
            let begins = clock.begin(cursor);
            let length = if n == last { left } else { segment.duration_minutes.clamp(0, left) };
            cursor = clock.add(begins, length);
            pieces.push((begins, cursor));
            left -= length;
        }
        let first = pieces.first().map_or(start, |piece| piece.0);
        return Placement {
            span: clock.between(first, cursor),
            pieces,
            duration,
        };
    }

    let start = clock.begin(start);
    Placement {
        pieces: vec![(start, clock.add(start, duration))],
        duration,
        span: duration,
    }
}

/// The calendar one assignment is worked to: its resource's, unless the task
/// names a calendar of its own and ignores resource calendars, as
/// `effective::parts_for` decides for the task as a whole.
fn assignment_calendar(project: &Project, index: usize, resource: ResourceId) -> WorkCalendar {
    let task = &project.tasks[index];
    if !task.calendar.trim().is_empty() && task.ignore_resource_calendars {
        return project.calendar_or_project(&task.calendar).flattened();
    }
    crate::effective::resource_calendar(project, resource).flattened()
}

/// Where the latest delayed assignment of a task finishes, if it has any.
///
/// Project's assignment Delay: the assignment starts that much working time
/// after its task starts, on its own resource's calendar, and does its share
/// of the task's duration from there, so the task finishes when its last
/// assignment does. Its work does not change, which is why the task's
/// Duration here stays the working duration it was given. A finished task is
/// history and is left where it happened, and with no delays nothing is
/// asked, so every plan without one schedules as it did.
fn delayed_finish(project: &Project, index: usize, start: NaiveDateTime, duration: i64) -> Option<NaiveDateTime> {
    let task = &project.tasks[index];
    if task.actual_finish.is_some() || duration <= 0 {
        return None;
    }
    task.assignments
        .iter()
        .filter(|a| a.delay_minutes > 0)
        .filter(|a| project.resource(a.resource).is_some_and(|r| r.kind == ResourceKind::Work))
        .map(|a| {
            let calendar = assignment_calendar(project, index, a.resource);
            let begins = calendar.add_minutes(start, a.delay_minutes);
            calendar.add_minutes(begins, duration)
        })
        .max()
}

/// Project's four "around the status date" calculation options, read once
/// per reschedule. They only ever move a task that is under way.
struct StatusMoves {
    status: Option<NaiveDateTime>,
    /// Move start of remaining parts before the status date forward to it.
    remaining_forward: bool,
    /// And move end of completed parts forward to the status date.
    completed_forward: bool,
    /// Move end of completed parts after the status date back to it.
    completed_back: bool,
    /// And move start of remaining parts back to the status date.
    remaining_back: bool,
}

impl StatusMoves {
    fn of(project: &Project) -> Self {
        let options = &project.options;
        // Moving remaining work forward on its own is what splits a task, so
        // with "Split in-progress tasks" off it does not happen; and moving
        // completed work back has to take the remaining work with it.
        let split = options.split_in_progress;
        let forward = split && project.move_remaining_to_status_date;
        Self {
            status: project.status_date,
            remaining_forward: forward,
            completed_forward: forward && options.and_move_completed_forward,
            completed_back: options.move_completed_back,
            remaining_back: options.and_move_remaining_back || !split,
        }
    }

    /// Where a remaining part may not start before.
    fn floor(&self) -> Option<NaiveDateTime> {
        self.status.filter(|_| self.remaining_forward)
    }
}

/// The working stretches of a scheduled task, for drawing a split bar.
///
/// One piece for an unsplit task. A split task gives one per segment, and a
/// task under way that resumed after a pause gives the part done and the
/// part remaining. Summary rows give their rolled-up span.
pub fn task_pieces(project: &Project, index: usize) -> Vec<(NaiveDateTime, NaiveDateTime)> {
    let Some(task) = project.tasks.get(index) else {
        return Vec::new();
    };
    if project.is_summary(index) {
        return vec![(task.scheduled.start, task.scheduled.finish)];
    }
    let calendar = effective_calendar(project, index);
    let clock = Clock::of(calendar.as_ref(), task);
    // A task whose completed part was moved has its scheduled start where
    // the move put it, so the pieces are laid out again from the actual start
    // to arrive at the same place.
    let start = task.actual_start.unwrap_or(task.scheduled.start);
    let mut pieces = place(task, clock, start, &StatusMoves::of(project)).pieces;
    // A delayed assignment carries the task past where its own pieces end,
    // and the bar runs on to the finish the scheduler gave it.
    if let Some(last) = pieces.last_mut()
        && task.scheduled.finish > last.1
    {
        last.1 = task.scheduled.finish;
    }
    pieces
}

struct Graph {
    /// Leaf row indices in dependency order.
    order: Vec<usize>,
    /// Leaf row index -> links whose successor resolves onto it.
    incoming: HashMap<usize, Vec<Link>>,
    /// Leaf row index -> links whose predecessor resolves onto it.
    outgoing: HashMap<usize, Vec<Link>>,
    /// Task id -> the leaf rows it covers.
    leaves_of: HashMap<TaskId, Vec<usize>>,
    /// Every link flattened onto the pairs of leaf rows it really joins, with
    /// summary ends expanded and switched off tasks bridged over, in a fixed
    /// order. `incoming` keeps the link but loses which leaf of a summary it
    /// arrived from, and the critical path trace needs that pair.
    edges: Vec<(usize, usize, Link)>,
}

fn build_graph(project: &Project) -> Result<Graph, ScheduleError> {
    let count = project.tasks.len();
    let summary: Vec<bool> = (0..count).map(|i| project.is_summary(i)).collect();
    let leaves: Vec<usize> = (0..count).filter(|&i| !summary[i]).collect();
    let leaf_set: HashSet<usize> = leaves.iter().copied().collect();

    let mut leaves_of: HashMap<TaskId, Vec<usize>> = HashMap::new();
    for (index, &is_summary) in summary.iter().enumerate().take(count) {
        let id = project.tasks[index].id;
        let covered = if is_summary {
            project
                .descendants(index)
                .filter(|i| leaf_set.contains(i))
                .collect()
        } else {
            vec![index]
        };
        leaves_of.insert(id, covered);
    }

    let mut incoming: HashMap<usize, Vec<Link>> = HashMap::new();
    let mut outgoing: HashMap<usize, Vec<Link>> = HashMap::new();
    let mut adjacency: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut indegree: HashMap<usize, usize> = leaves.iter().map(|&i| (i, 0)).collect();

    // A link onto a summary applies to each of its leaves, so every link is
    // first flattened to the pairs of real tasks it actually joins.
    let mut edges: Vec<(usize, usize, Link)> = Vec::new();
    for link in &project.links {
        let (Some(pred_leaves), Some(succ_leaves)) = (
            leaves_of.get(&link.predecessor),
            leaves_of.get(&link.successor),
        ) else {
            continue;
        };
        for &pred in pred_leaves {
            for &succ in succ_leaves {
                if pred != succ {
                    edges.push((pred, succ, *link));
                }
            }
        }
    }

    // A task that has been switched off takes no part in the schedule: it does
    // not push its successors and it does not wait on its predecessors. What it
    // must not do is break the chain it sits in, so the logic either side of it
    // is joined up, which is what Project has done since 2013.
    //
    // The lag of the link into the inactive task is dropped and the link type
    // of the one leaving it is kept, because that second link is the one that
    // still describes how the surviving pair meet.
    let inactive: HashSet<usize> = leaves
        .iter()
        .copied()
        .filter(|&i| !project.tasks[i].active)
        .collect();

    if !inactive.is_empty() {
        // A run of switched off tasks in a row has to be stepped over in one
        // go, so short cuts are added until no new one appears. Nothing is
        // removed until then: dropping an edge as soon as it touches a
        // switched off task severs the chain before the far side has been
        // reached, which leaves the successor with no predecessor at all.
        //
        // Each pass can only add a pair that is not already there, and there
        // are finitely many pairs, so this settles. The bound is belt and
        // braces against a plan whose links form a cycle, which is caught
        // later rather than here.
        for _ in 0..=inactive.len() {
            let mut bridged: Vec<(usize, usize, Link)> = Vec::new();
            for (pred, gap, _) in edges.iter().filter(|(_, succ, _)| inactive.contains(succ)) {
                for (_, succ, onward) in edges.iter().filter(|(from, _, _)| from == gap) {
                    let already = edges
                        .iter()
                        .any(|(a, b, _)| a == pred && b == succ)
                        || bridged.iter().any(|(a, b, _)| a == pred && b == succ);
                    if pred != succ && !already {
                        // The short cut has to name the pair it really joins.
                        // Both passes read a predecessor's dates through the
                        // id on the link, so one still pointing at the
                        // switched off task hands the successor a span
                        // nothing is waiting for, and the chain reads as a
                        // gap at exactly the row that was meant to vanish.
                        let mut joined = *onward;
                        joined.predecessor = project.tasks[*pred].id;
                        joined.successor = project.tasks[*succ].id;
                        bridged.push((*pred, *succ, joined));
                    }
                }
            }
            if bridged.is_empty() {
                break;
            }
            edges.extend(bridged);
        }

        // Now that every surviving pair has been joined up, the switched off
        // tasks themselves drop out of the network.
        edges.retain(|(pred, succ, _)| !inactive.contains(pred) && !inactive.contains(succ));
    }

    // Nothing downstream may depend on the order links happened to be typed
    // in, so the pairs are put in a fixed one here and read in it everywhere.
    edges.sort_by_key(|(pred, succ, link)| (*succ, *pred, link.kind as u8, link.lag_minutes));

    for &(pred, succ, link) in &edges {
        incoming.entry(succ).or_default().push(link);
        outgoing.entry(pred).or_default().push(link);
        adjacency.entry(pred).or_default().push(succ);
        *indegree.entry(succ).or_insert(0) += 1;
    }

    // Kahn's algorithm, seeded in row order so an unlinked plan keeps its
    // natural top-to-bottom reading order.
    let mut queue: VecDeque<usize> = leaves
        .iter()
        .copied()
        .filter(|i| indegree.get(i).copied().unwrap_or(0) == 0)
        .collect();
    let mut order = Vec::with_capacity(leaves.len());

    while let Some(node) = queue.pop_front() {
        order.push(node);
        if let Some(next) = adjacency.get(&node) {
            for &succ in next {
                let entry = indegree.entry(succ).or_insert(0);
                *entry = entry.saturating_sub(1);
                if *entry == 0 {
                    queue.push_back(succ);
                }
            }
        }
    }

    if order.len() != leaves.len() {
        let stuck: Vec<usize> = leaves
            .iter()
            .copied()
            .filter(|i| indegree.get(i).copied().unwrap_or(0) > 0)
            .collect();
        let names = trace_cycle(project, &adjacency, &stuck);
        return Err(ScheduleError::CircularDependency(names));
    }

    Ok(Graph {
        order,
        incoming,
        outgoing,
        leaves_of,
        edges,
    })
}

/// Walk the leftover nodes to recover a readable loop for the error message.
fn trace_cycle(
    project: &Project,
    adjacency: &HashMap<usize, Vec<usize>>,
    stuck: &[usize],
) -> Vec<String> {
    let Some(&start) = stuck.first() else {
        return vec!["unknown".into()];
    };
    let stuck_set: HashSet<usize> = stuck.iter().copied().collect();
    let mut path = Vec::new();
    let mut seen = HashSet::new();
    let mut node = start;

    while seen.insert(node) {
        path.push(node);
        let Some(next) = adjacency
            .get(&node)
            .and_then(|list| list.iter().copied().find(|n| stuck_set.contains(n)))
        else {
            break;
        };
        node = next;
    }
    path.push(node);

    // Walking from an arbitrary stuck task usually arrives at the loop through
    // a long run of tasks that are merely upstream of it. Those are not part of
    // the loop and naming them buries the handful of tasks that are, so the
    // run-in is trimmed: the loop is what sits between the repeated task and
    // its second appearance.
    if let Some(at) = path.iter().position(|&n| n == node) {
        path.drain(..at);
    }

    path.iter()
        .filter_map(|&i| project.tasks.get(i).map(|t| t.name.clone()))
        .collect()
}

/// `spans` receives each leaf's start-to-finish length on its own clock, for
/// the backward pass to walk back by.
fn forward_pass(
    project: &mut Project,
    graph: &Graph,
    pinned: &HashMap<usize, NaiveDateTime>,
    calendars: &EffectiveCalendars,
    spans: &mut [i64],
) {
    let start_date = project.start_date;
    let moves = StatusMoves::of(project);
    let honor = project.options.honor_constraints;

    for &index in &graph.order {
        // Every walk below is done in the time this particular task can
        // actually be worked in: its own calendar, or the project's, narrowed
        // by everyone assigned to it. A link's lag is measured on the
        // successor's calendar because the lag is time the successor waits.
        let calendar = calendars.for_row(index);
        let clock = Clock::of(calendar, &project.tasks[index]);
        let project_start = clock.begin(start_date);
        let span = planned_span(&project.tasks[index]);
        let mut start = project_start;

        // Manually scheduled tasks sit where the user put them.
        if project.tasks[index].mode == TaskMode::Manual
            && let Some(manual) = project.tasks[index].manual_start {
                start = manual;
            }

        for link in graph.incoming.get(&index).into_iter().flatten() {
            let Some(pred_leaves) = graph.leaves_of.get(&link.predecessor) else {
                continue;
            };
            // A summary predecessor contributes its rolled-up span.
            let Some(pred_start) = pred_leaves
                .iter()
                .map(|&i| project.tasks[i].scheduled.start)
                .min()
            else {
                continue;
            };
            let pred_finish = pred_leaves
                .iter()
                .map(|&i| project.tasks[i].scheduled.finish)
                .max()
                .unwrap_or(pred_start);

            if project.tasks[index].mode == TaskMode::Manual {
                continue;
            }
            let lag = Lag::of(link, || predecessor_duration(project, pred_leaves, link.predecessor));
            let candidate = driven_start(calendar, clock, link, lag, pred_start, pred_finish, span);
            if candidate > start {
                start = candidate;
            }
        }

        // Something outside the plan cannot be moved by rescheduling, so it is
        // a floor on the start rather than something to negotiate with. A
        // manually placed task is left where the planner put it, as with links.
        if project.tasks[index].mode != TaskMode::Manual
            && let Some(ready) = project.external_ready(index)
            && ready > start
        {
            start = ready;
        }

        // Date constraints can only push a task later during the forward pass.
        // A Must constraint pins the task to its date over its links unless
        // the plan says links win ("Tasks will always honor their constraint
        // dates" off). Then a link that drives the task past the date keeps
        // it there, and the backward pass, which still reads the date, shows
        // the conflict as negative slack, as Project does.
        let task = &project.tasks[index];
        if let Some(date) = task.constraint_date {
            match task.constraint {
                ConstraintType::StartNoEarlierThan => start = start.max(date),
                ConstraintType::MustStartOn if honor => start = date,
                ConstraintType::MustStartOn => start = start.max(date),
                ConstraintType::FinishNoEarlierThan => {
                    start = start.max(clock.sub(date, span));
                }
                ConstraintType::MustFinishOn if honor => start = clock.sub(date, span),
                ConstraintType::MustFinishOn => start = start.max(clock.sub(date, span)),
                // The "no later than" pair holds a task back from its links
                // only while constraints are honored. Otherwise the links win
                // and the backward pass shows the miss as negative slack.
                ConstraintType::StartNoLaterThan if honor => start = start.min(date),
                ConstraintType::FinishNoLaterThan if honor => {
                    start = start.min(clock.sub(date, span));
                }
                _ => {}
            }
        }

        if let Some(&pin) = pinned.get(&index) {
            start = pin;
        }

        // What happened is not up for rescheduling. Project pins a task with
        // an actual start to it whatever its links and constraints say, and
        // one with only an actual finish to the start that finish implies.
        if let Some(actual) = task.actual_start {
            start = actual;
        } else if let Some(finish) = task.actual_finish {
            start = clock.sub(finish, task.duration_minutes);
        }

        let placement = place(&project.tasks[index], clock, start, &moves);
        let start = placement.pieces.first().map_or(start, |piece| piece.0);
        let finish = placement.pieces.last().map_or(start, |piece| piece.1);
        let finish = delayed_finish(project, index, start, placement.duration).map_or(finish, |late| late.max(finish));
        spans[index] = placement.span.max(clock.between(start, finish));
        let no_working_time = calendars.has_no_working_time(index);
        let slot = &mut project.tasks[index].scheduled;
        slot.start = start;
        slot.finish = finish;
        slot.duration_minutes = placement.duration;
        slot.no_working_time = no_working_time;
    }
}

fn backward_pass(
    project: &mut Project,
    graph: &Graph,
    project_finish: NaiveDateTime,
    calendars: &EffectiveCalendars,
    spans: &[i64],
) {
    let multiple = project.options.multiple_critical_paths;
    let own_finish = inserted_project_finishes(project);
    for &index in graph.order.iter().rev() {
        let calendar = calendars.for_row(index);
        let clock = Clock::of(calendar, &project.tasks[index]);
        let span = spans[index];
        // "Calculate multiple critical paths": a task nothing follows finishes
        // late on its own early finish rather than the plan's, so every
        // chain that ends in one has a critical path of its own. A link out
        // of the task still overrides this below.
        let mut late_finish = if multiple {
            project.tasks[index].scheduled.finish
        } else if let Some(own) = own_finish.get(index).copied().flatten() {
            own
        } else {
            project_finish
        };
        let mut constrained = false;

        for link in graph.outgoing.get(&index).into_iter().flatten() {
            let Some(succ_leaves) = graph.leaves_of.get(&link.successor) else {
                continue;
            };
            let Some(succ_late_start) = succ_leaves
                .iter()
                .map(|&i| project.tasks[i].scheduled.late_start)
                .min()
            else {
                continue;
            };
            let succ_late_finish = succ_leaves
                .iter()
                .map(|&i| project.tasks[i].scheduled.late_finish)
                .max()
                .unwrap_or(succ_late_start);

            let lag = Lag::of(link, || {
                let leaves = graph.leaves_of.get(&link.predecessor).map_or(&[][..], Vec::as_slice);
                predecessor_duration(project, leaves, link.predecessor)
            });
            let candidate = driven_late_finish(
                calendar,
                clock,
                link,
                lag,
                succ_late_start,
                succ_late_finish,
                span,
            );
            if !constrained || candidate < late_finish {
                late_finish = candidate;
                constrained = true;
            }
        }

        // Late constraints and deadlines pull the late dates in, which is what
        // produces negative slack when a plan cannot meet its dates.
        let task = &project.tasks[index];
        if let Some(date) = task.constraint_date {
            match task.constraint {
                ConstraintType::StartNoLaterThan => {
                    late_finish = late_finish.min(clock.add(date, span));
                }
                ConstraintType::FinishNoLaterThan => late_finish = late_finish.min(date),
                ConstraintType::MustStartOn => {
                    late_finish = clock.add(date, span);
                }
                ConstraintType::MustFinishOn => late_finish = date,
                _ => {}
            }
        }
        if let Some(deadline) = task.deadline {
            late_finish = late_finish.min(deadline);
        }

        let (late_finish, late_start) = if span == 0 {
            let at = clock.marker(late_finish);
            (at, at)
        } else {
            let late_finish = clock.end(late_finish);
            (late_finish, clock.sub(late_finish, span))
        };
        let slot = &mut project.tasks[index].scheduled;
        slot.late_finish = late_finish;
        slot.late_start = late_start;
    }
}

/// "Inserted projects are calculated like summary tasks", switched off: each
/// task inside an inserted project, against the latest finish of that
/// project's own tasks, so it has a critical path of its own. Empty when the
/// option is on or nothing is inserted.
fn inserted_project_finishes(project: &Project) -> Vec<Option<NaiveDateTime>> {
    if project.options.inserted_projects_like_summary || project.tasks.iter().all(|t| t.subproject.is_none()) {
        return Vec::new();
    }
    let mut own = vec![None; project.tasks.len()];
    for (row, task) in project.tasks.iter().enumerate() {
        if task.subproject.is_none() {
            continue;
        }
        let inside = project.descendants(row);
        let finish = inside
            .clone()
            .filter(|&i| !project.is_summary(i) && project.tasks[i].active)
            .map(|i| project.tasks[i].scheduled.finish)
            .max();
        for i in inside {
            own[i] = finish;
        }
    }
    own
}

/// How much total slack a task is allowed and still counts as critical.
///
/// Project makes this a per-plan setting, "tasks are critical if slack is less
/// than or equal to N days", zero by default, so a team that treats anything
/// inside half a week as at risk can say so once. There is nowhere on
/// `Project` to keep it yet: the field belongs beside `show_project_summary`
/// in `model::Project` as a serde-defaulted `critical_slack_minutes: i64`, and
/// only this function has to change when it lands.
pub const DEFAULT_CRITICAL_SLACK_MINUTES: i64 = 0;

fn critical_slack_threshold(project: &Project) -> i64 {
    // Negative would mean a task needs slack to be critical, which is backwards,
    // so a hand edited file cannot turn the critical path off this way.
    project
        .critical_slack_minutes
        .max(DEFAULT_CRITICAL_SLACK_MINUTES)
}

/// The latest finish among the tasks that count.
///
/// A switched off task is not part of the plan, so it must not set the date
/// the plan finishes, and it must not stretch the backward pass and hand every
/// other task slack it has not got. Bridging the logic around it was only half
/// the job: its own dates are still worked out, and they were still being
/// counted here.
///
/// Summary rows are left out too. Between runs a summary still holds the
/// span it rolled up last time, so a plan whose durations have just shrunk
/// would otherwise take its finish from a stale summary, stretch the backward
/// pass and lose its critical path until it was scheduled a second time.
/// A summary's finish is its leaves' latest anyway, so nothing is lost.
fn scheduled_finish(project: &Project) -> NaiveDateTime {
    (0..project.tasks.len())
        .filter(|&index| project.tasks[index].active && !project.is_summary(index))
        .map(|index| project.tasks[index].scheduled.finish)
        .max()
        .unwrap_or(project.start_date)
}

fn compute_slack(project: &mut Project, graph: &Graph, calendars: &EffectiveCalendars) {
    let project_finish = scheduled_finish(project);

    let threshold = critical_slack_threshold(project);
    let near_band = project.near_critical_slack_minutes.max(0);

    for &index in &graph.order {
        // Slack is time this task could give away, so it is counted in the time
        // this task can be worked in. A chain running across two calendars picks
        // up slack on every link because of it, which is exactly what
        // `critical_slack_minutes` exists to let a planner absorb.
        let calendar = calendars.for_row(index);
        let scheduled = project.tasks[index].scheduled;
        // Microsoft's total slack is the smaller of the two slips, not the
        // finish one on its own. They agree whenever a task's late dates sit
        // exactly one duration apart, but a late start pulled in harder than
        // the late finish leaves the task only the smaller of them to give
        // away, and reading the finish alone then calls it non-critical.
        let by_finish = calendar.work_minutes_between(scheduled.finish, scheduled.late_finish);
        let by_start = calendar.work_minutes_between(scheduled.start, scheduled.late_start);
        let total = by_finish.min(by_start);

        // Free slack is how far this task can slip before it moves anything.
        let mut free = None;
        for link in graph.outgoing.get(&index).into_iter().flatten() {
            let Some(succ_leaves) = graph.leaves_of.get(&link.successor) else {
                continue;
            };
            for &succ in succ_leaves {
                let succ_start = project.tasks[succ].scheduled.start;
                let gap = calendar.work_minutes_between(scheduled.finish, succ_start);
                free = Some(free.map_or(gap, |current: i64| current.min(gap)));
            }
        }
        let free = free
            .unwrap_or_else(|| calendar.work_minutes_between(scheduled.finish, project_finish))
            .min(total)
            .max(0);

        // A finished task is history, and Project stops calling it critical
        // the moment it has an actual finish: nothing about it can slip.
        let counts = project.tasks[index].active && project.tasks[index].actual_finish.is_none();
        let critical = total <= threshold && counts;
        let slot = &mut project.tasks[index].scheduled;
        slot.total_slack_minutes = total;
        slot.free_slack_minutes = free;
        slot.critical = critical;
        slot.near_critical = counts && !critical && total <= threshold + near_band;
    }
}

/// Work and cost for every leaf.
///
/// Work is each work assignment's work over the duration the scheduler
/// settled on, contour included. Cost is priced two ways that agree whenever
/// they both apply. A task whose people all charge one flat rate is priced
/// directly, hours times rate plus per use, which is what every plan was
/// priced by before rate tables existed and gives the same figure to the
/// last bit. A task that touches a dated rate table or overtime is priced by
/// `cost::phase_task`, the same day-by-day costing the cost sheet and the
/// usage views read, so a rate rise in March reaches `scheduled.cost` exactly
/// as Project's Cost column shows it. Only those tasks pay for the walk.
fn compute_cost_and_work(project: &mut Project, calendars: &EffectiveCalendars) {
    let rates: HashMap<ResourceId, &crate::model::Resource> =
        project.resources.iter().map(|r| (r.id, r)).collect();

    let mut figures = Vec::new();
    for index in 0..project.tasks.len() {
        if project.is_summary(index) {
            continue;
        }
        let task = &project.tasks[index];
        // The duration the scheduler settled on, which for a task under way
        // is actual plus remaining rather than what was first typed.
        let duration = task.scheduled.duration_minutes;
        let mut work = 0i64;
        let mut cost = task.fixed_cost;
        let mut phased = false;

        for assignment in &task.assignments {
            let Some(resource) = rates.get(&assignment.resource) else {
                continue;
            };
            phased |= !resource.rate_tables[assignment.rate_table.index()].is_empty()
                || assignment.overtime_work_minutes != 0;
            match resource.kind {
                ResourceKind::Work => {
                    let minutes = assignment.work_over(duration);
                    work += minutes;
                    cost += (minutes as f64 / 60.0) * resource.standard_rate
                        + resource.cost_per_use;
                }
                ResourceKind::Material => {
                    cost += assignment.units * resource.standard_rate + resource.cost_per_use;
                }
                ResourceKind::Cost => {
                    cost += assignment.units * resource.standard_rate;
                }
            }
        }

        if phased {
            cost = crate::cost::phase_task(
                project,
                calendars.for_row(index),
                index,
                task.scheduled.start,
                task.scheduled.finish,
            )
            .cost();
        }
        figures.push((index, work, cost));
    }

    for (index, work, cost) in figures {
        let slot = &mut project.tasks[index].scheduled;
        slot.work_minutes = work;
        slot.cost = cost;
    }
}

/// Summary rows span their children and sum their work and cost.
fn roll_up_summaries(project: &mut Project) {
    let count = project.tasks.len();
    // Deepest first, so a nested summary is finished before its parent reads it.
    let mut order: Vec<usize> = (0..count).filter(|&i| project.is_summary(i)).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(project.tasks[i].outline_level));

    for index in order {
        let children: Vec<usize> = project.descendants(index).collect();
        if children.is_empty() {
            continue;
        }
        let direct: Vec<usize> = {
            let level = project.tasks[index].outline_level;
            children
                .iter()
                .copied()
                .filter(|&i| project.tasks[i].outline_level == level + 1)
                .collect()
        };
        let leaves: Vec<usize> = children
            .iter()
            .copied()
            .filter(|&i| !project.is_summary(i))
            .collect();
        if leaves.is_empty() {
            continue;
        }

        let start = leaves
            .iter()
            .map(|&i| project.tasks[i].scheduled.start)
            .min()
            .unwrap();
        let finish = leaves
            .iter()
            .map(|&i| project.tasks[i].scheduled.finish)
            .max()
            .unwrap();
        let late_start = leaves
            .iter()
            .map(|&i| project.tasks[i].scheduled.late_start)
            .min()
            .unwrap();
        let late_finish = leaves
            .iter()
            .map(|&i| project.tasks[i].scheduled.late_finish)
            .max()
            .unwrap();

        let work: i64 = leaves.iter().map(|&i| project.tasks[i].scheduled.work_minutes).sum();
        let cost: f64 = leaves.iter().map(|&i| project.tasks[i].scheduled.cost).sum();
        let critical = leaves.iter().any(|&i| project.tasks[i].scheduled.critical);
        let near_critical =
            !critical && leaves.iter().any(|&i| project.tasks[i].scheduled.near_critical);

        // Completion rolls up weighted by each child's duration.
        let mut planned = 0i64;
        let mut done = 0i64;
        for &leaf in &leaves {
            let minutes = project.tasks[leaf].duration_minutes.max(1);
            planned += minutes;
            done += minutes * project.tasks[leaf].percent_complete as i64 / 100;
        }
        let percent = if planned == 0 {
            0
        } else {
            ((done * 100) / planned).clamp(0, 100) as u8
        };

        let span = project.calendar.work_minutes_between(start, finish);
        let total_slack = project
            .calendar
            .work_minutes_between(finish, late_finish);

        let _ = direct;
        let task = &mut project.tasks[index];
        task.percent_complete = percent;
        task.scheduled.start = start;
        task.scheduled.finish = finish;
        task.scheduled.late_start = late_start;
        task.scheduled.late_finish = late_finish;
        task.scheduled.duration_minutes = span;
        task.scheduled.work_minutes = work;
        task.scheduled.cost = cost;
        task.scheduled.critical = critical;
        task.scheduled.near_critical = near_critical;
        task.scheduled.total_slack_minutes = total_slack;
        task.scheduled.free_slack_minutes = 0;
    }
}

fn find_overallocations(project: &Project, calendars: &EffectiveCalendars) -> Vec<Overallocation> {
    let Some(start) = project.tasks.iter().map(|t| t.scheduled.start).min() else {
        return Vec::new();
    };
    let Some(finish) = project.tasks.iter().map(|t| t.scheduled.finish).max() else {
        return Vec::new();
    };

    let mut per_resource: HashMap<ResourceId, HashMap<NaiveDate, f64>> = HashMap::new();
    for index in 0..project.tasks.len() {
        if project.is_summary(index) {
            continue;
        }
        let task = &project.tasks[index];
        if !task.active || task.assignments.is_empty() {
            continue;
        }
        // Load is counted on the days this task can actually be worked, which
        // is the intersection its dates already came from. Counting against the
        // project calendar instead would book somebody on a day they are away
        // and report them overloaded on it.
        let worked = calendars.for_row(index);
        let mut date = task.scheduled.start.date();
        let last = task.scheduled.finish.date();
        let mut guard = 0;
        while date <= last && guard < 4000 {
            if worked.is_working_day(date) {
                for assignment in &task.assignments {
                    let is_work = project
                        .resource(assignment.resource)
                        .is_some_and(|r| r.kind == ResourceKind::Work);
                    if is_work {
                        *per_resource
                            .entry(assignment.resource)
                            .or_default()
                            .entry(date)
                            .or_insert(0.0) += assignment.units;
                    }
                }
            }
            date += Duration::days(1);
            guard += 1;
        }
    }

    let _ = (start, finish);
    let mut result = Vec::new();
    for resource in &project.resources {
        let Some(days) = per_resource.get(&resource.id) else {
            continue;
        };
        // Both halves are Copy, so the days worth reporting are taken by value
        // rather than carried around as a pair of references and dereferenced
        // twice at every use.
        let over: Vec<(NaiveDate, f64)> = days
            .iter()
            .filter(|(_, units)| **units > resource.max_units + 1e-9)
            .map(|(date, units)| (*date, *units))
            .collect();
        if over.is_empty() {
            continue;
        }
        let first_date = over.iter().map(|(date, _)| *date).min().unwrap();
        let peak = over.iter().map(|(_, units)| *units).fold(0.0f64, f64::max);
        result.push(Overallocation {
            resource: resource.id,
            resource_name: resource.name.clone(),
            first_date,
            days: over.len() as u32,
            peak_units: peak,
        });
    }
    result.sort_by_key(|a| a.first_date);
    result
}

/// A proposed repair for a plan that will not schedule.
///
/// Nothing is applied until the caller asks for it, so the user can be shown
/// exactly what would change first.
#[derive(Debug, Clone, PartialEq)]
pub struct Remedy {
    /// What is wrong, in one sentence.
    pub problem: String,
    /// What the fix will do, in one sentence.
    pub action: String,
    /// The individual changes, one line each.
    pub changes: Vec<String>,
    /// The links that would be removed.
    pub links_to_remove: Vec<Link>,
}

/// Work out how to make a broken plan schedule again.
///
/// A dependency loop is broken by dropping one link. Links are tried newest
/// first, because the newest is nearly always the one just added by mistake,
/// and the older links are the ones the plan was already built around.
pub fn diagnose(project: &Project) -> Option<Remedy> {
    let mut probe = project.clone();
    let error = schedule(&mut probe).err()?;

    match error {
        ScheduleError::CircularDependency(path) => {
            let loop_text = if path.is_empty() {
                String::from("a loop")
            } else {
                path.join(" \u{2192} ")
            };

            // Try removing each link, newest first, and keep the first one that
            // lets the whole plan schedule.
            for index in (0..project.links.len()).rev() {
                let mut candidate = project.clone();
                let removed = candidate.links.remove(index);
                if schedule(&mut candidate).is_ok() {
                    let from = project
                        .task(removed.predecessor)
                        .map(|t| task_label(project, t))
                        .unwrap_or_else(|| "a task".into());
                    let to = project
                        .task(removed.successor)
                        .map(|t| task_label(project, t))
                        .unwrap_or_else(|| "a task".into());

                    return Some(Remedy {
                        problem: format!(
                            "These tasks depend on each other in a loop: {loop_text}. A plan cannot be scheduled while a task has to wait for itself."
                        ),
                        action: format!(
                            "Remove the {} link from {from} to {to}.",
                            removed.kind.code()
                        ),
                        changes: vec![format!(
                            "Delete link: {from} \u{2192} {to} ({})",
                            removed.kind.label()
                        )],
                        links_to_remove: vec![removed],
                    });
                }
            }

            // More than one loop, so one removal is not enough. Fall back to
            // clearing every link that touches the reported cycle.
            let involved: Vec<Link> = project
                .links
                .iter()
                .copied()
                .filter(|link| {
                    let named = |id| {
                        project
                            .task(id)
                            .map(|t| path.contains(&t.name))
                            .unwrap_or(false)
                    };
                    named(link.predecessor) && named(link.successor)
                })
                .collect();

            let changes = involved
                .iter()
                .map(|link| {
                    let from = project
                        .task(link.predecessor)
                        .map(|t| task_label(project, t))
                        .unwrap_or_else(|| "a task".into());
                    let to = project
                        .task(link.successor)
                        .map(|t| task_label(project, t))
                        .unwrap_or_else(|| "a task".into());
                    format!("Delete link: {from} \u{2192} {to} ({})", link.kind.label())
                })
                .collect();

            Some(Remedy {
                problem: format!(
                    "These tasks depend on each other in a loop: {loop_text}. There is more than one loop, so a single link will not clear it."
                ),
                action: format!(
                    "Remove the {} links between the tasks in the loop.",
                    involved.len()
                ),
                changes,
                links_to_remove: involved,
            })
        }
    }
}

/// "3 Strip deck", the way a task is referred to in the interface.
fn task_label(project: &Project, task: &crate::model::Task) -> String {
    let number = project
        .index_of(task.id)
        .map(|i| (i + 1).to_string())
        .unwrap_or_default();
    if task.name.trim().is_empty() {
        format!("{number} (unnamed task)")
    } else {
        format!("{number} {}", task.name)
    }
}

/// Apply a remedy. Returns how many links were removed.
pub fn apply_remedy(project: &mut Project, remedy: &Remedy) -> usize {
    let before = project.links.len();
    project
        .links
        .retain(|link| !remedy.links_to_remove.contains(link));
    before - project.links.len()
}

/// Explain, in one sentence, why a task sits on the critical path. Returns
/// `None` for tasks that are not critical.
///
/// This is the text behind the warning marker in the table, so it has to say
/// something a planner can act on rather than just "slack is zero".
pub fn critical_reason(project: &Project, index: usize) -> Option<String> {
    let task = project.tasks.get(index)?;
    if !task.scheduled.critical || project.is_summary(index) {
        return None;
    }

    let finish = project
        .tasks
        .iter()
        .map(|t| t.scheduled.finish)
        .max()
        .unwrap_or(task.scheduled.finish);
    let finish_text = finish.format("%d/%m/%y");
    let slack = task.scheduled.total_slack_minutes;

    // Negative slack means something is already unachievable, and the deadline
    // or constraint responsible is the useful thing to name.
    if slack < 0 {
        let late_by = crate::duration::format_duration_with(-slack, false, project.duration_units());
        if let Some(deadline) = task.deadline {
            return Some(format!(
                "Behind by {late_by}. It cannot meet its deadline of {}.",
                deadline.format("%d/%m/%y")
            ));
        }
        if task.constraint.needs_date()
            && let Some(date) = task.constraint_date {
                return Some(format!(
                    "Behind by {late_by}. It cannot meet \"{}\" on {}.",
                    task.constraint.label(),
                    date.format("%d/%m/%y")
                ));
            }
        return Some(format!(
            "Behind by {late_by}. The plan cannot finish by the date it is held to."
        ));
    }

    // Otherwise name what this task is holding up.
    let successors: Vec<String> = project
        .successors_of(task.id)
        .into_iter()
        .filter_map(|link| project.task(link.successor))
        .map(|t| {
            if t.name.trim().is_empty() {
                "an unnamed task".to_string()
            } else {
                t.name.clone()
            }
        })
        .collect();

    Some(match successors.len() {
        0 => format!(
            "Zero slack: nothing follows it, so its finish sets the project finish of {finish_text}. Any delay moves that date."
        ),
        1 => format!(
            "Zero slack: it holds up \"{}\", and through it the project finish of {finish_text}. Any delay moves that date.",
            successors[0]
        ),
        _ => format!(
            "Zero slack: it holds up {} tasks, starting with \"{}\", and through them the project finish of {finish_text}. Any delay moves that date.",
            successors.len(),
            successors[0]
        ),
    })
}

/// Recalculate the whole plan. This is the only function that writes to
/// `Task::scheduled`, so calling it is always safe and always idempotent.
pub fn schedule(project: &mut Project) -> Result<ScheduleReport, ScheduleError> {
    if project.tasks.is_empty() {
        project.finish_date = project.start_date;
        return Ok(ScheduleReport {
            start: project.start_date,
            finish: project.start_date,
            duration_minutes: 0,
            critical_task_count: 0,
            total_cost: 0.0,
            total_work_minutes: 0,
            overallocations: Vec::new(),
        });
    }

    let graph = build_graph(project)?;
    let no_pins = HashMap::new();

    // Composed once. What a task is worked to depends on its calendar and who
    // is on it, never on the dates being worked out, so re-composing between
    // the passes would buy nothing and the passes run up to twice each.
    let calendars = EffectiveCalendars::build(project);

    let mut spans = vec![0i64; project.tasks.len()];
    forward_pass(project, &graph, &no_pins, &calendars, &mut spans);

    let mut project_finish = scheduled_finish(project);
    // Scheduling backwards from a required finish date targets that date even
    // when the plan is shorter than the window available.
    if project.schedule_from == ScheduleFrom::ProjectFinishDate {
        project_finish = project_finish.max(project.finish_date);
    }
    backward_pass(project, &graph, project_finish, &calendars, &spans);

    // As Late As Possible tasks, and every task when the whole plan runs
    // backwards, are re-pinned onto their late dates and the passes repeated so
    // successors still see consistent predecessor dates.
    let mut pinned: HashMap<usize, NaiveDateTime> = HashMap::new();
    for &index in &graph.order {
        let alap = project.tasks[index].constraint == ConstraintType::AsLateAsPossible
            || project.schedule_from == ScheduleFrom::ProjectFinishDate;
        if alap {
            pinned.insert(index, project.tasks[index].scheduled.late_start);
        }
    }
    if !pinned.is_empty() {
        forward_pass(project, &graph, &pinned, &calendars, &mut spans);
        // Read through `scheduled_finish` for the same reason as the first
        // pass: stale summary rows and switched off tasks must not set it.
        let refreshed = scheduled_finish(project).max(project_finish);
        backward_pass(project, &graph, refreshed, &calendars, &spans);
    }

    compute_slack(project, &graph, &calendars);
    compute_cost_and_work(project, &calendars);
    roll_up_summaries(project);

    // Switched off rows are left out of both ends: they are not part of the
    // plan, so they must not stretch the dates it reports.
    let start = project
        .tasks
        .iter()
        .filter(|task| task.active)
        .map(|t| t.scheduled.start)
        .min()
        .unwrap_or(project.start_date);
    let finish = scheduled_finish(project);
    project.finish_date = finish;

    let critical_task_count = (0..project.tasks.len())
        .filter(|&i| !project.is_summary(i) && project.tasks[i].scheduled.critical)
        .count();

    Ok(ScheduleReport {
        start,
        finish,
        duration_minutes: project.calendar.work_minutes_between(start, finish),
        critical_task_count,
        total_cost: project.total_cost(),
        total_work_minutes: project.total_work_minutes(),
        overallocations: find_overallocations(project, &calendars),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Task, TaskMode};
    use crate::MINUTES_PER_DAY;
    use chrono::NaiveDate;

    fn day(y: i32, m: u32, d: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap()
    }

    /// Monday 2026-08-17 is the reference start for every test below.
    fn project_with(durations: &[i64]) -> Project {
        let mut project = Project::blank(day(2026, 8, 17));
        for (n, &duration) in durations.iter().enumerate() {
            project.push_task(format!("Task {}", n + 1), duration);
        }
        project
    }

    // ---- calendars -----------------------------------------------------

    /// The end of a working day, which is where a whole number of days of work
    /// always lands on the Standard calendar.
    fn at_five(y: i32, m: u32, d: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(17, 0, 0)
            .unwrap()
    }

    fn nonworking(name: &str, from: (i32, u32, u32), to: (i32, u32, u32)) -> crate::CalendarException {
        crate::CalendarException {
            name: name.into(),
            from: NaiveDate::from_ymd_opt(from.0, from.1, from.2).unwrap(),
            to: NaiveDate::from_ymd_opt(to.0, to.1, to.2).unwrap(),
            shifts: crate::DayShifts::nonworking(),
            recurrence: None,
        }
    }

    /// One two-day task starting Monday 2026-08-17, with `people` on it.
    fn one_task_with(people: &[&str]) -> Project {
        let mut project = project_with(&[960]);
        for name in people {
            let id = project.allocate_resource_id();
            project.resources.push(crate::model::Resource::new(id, *name));
            project.tasks[0].assignments.push(crate::model::Assignment {
                resource: id,
                units: 1.0,
                ..Default::default()
            });
        }
        project
    }

    fn resource_named<'a>(project: &'a mut Project, name: &str) -> &'a mut crate::model::Resource {
        project
            .resources
            .iter_mut()
            .find(|r| r.name == name)
            .expect("the test put this person in the plan")
    }

    #[test]
    fn a_person_with_no_calendar_schedules_exactly_as_before() {
        // The whole compatibility promise: a plan that has never named a
        // calendar must come out of the scheduler byte for byte as it did.
        let mut without = project_with(&[960]);
        crate::schedule(&mut without).expect("schedules");

        let mut with_person = one_task_with(&["Ada"]);
        crate::schedule(&mut with_person).expect("schedules");

        assert_eq!(
            with_person.tasks[0].scheduled.start,
            without.tasks[0].scheduled.start
        );
        assert_eq!(
            with_person.tasks[0].scheduled.finish,
            without.tasks[0].scheduled.finish
        );
        assert!(!with_person.tasks[0].scheduled.no_working_time);
    }

    #[test]
    fn a_task_waits_for_the_person_it_is_assigned_to() {
        // Ada is away Tuesday and Wednesday, so two days of work starting
        // Monday runs Monday and then Thursday.
        let mut project = one_task_with(&["Ada"]);
        resource_named(&mut project, "Ada")
            .calendar_exceptions
            .push(nonworking("Leave", (2026, 8, 18), (2026, 8, 19)));

        crate::schedule(&mut project).expect("schedules");
        assert_eq!(project.tasks[0].scheduled.start, day(2026, 8, 17));
        assert_eq!(
            project.tasks[0].scheduled.finish,
            at_five(2026, 8, 20),
            "the second day of work lands after her leave, not during it"
        );
    }

    #[test]
    fn a_task_with_two_people_waits_for_both() {
        // Ada is away Tuesday, Ben is away Wednesday. Two days of work starting
        // Monday therefore runs Monday and Thursday: neither gap is worked.
        let mut project = one_task_with(&["Ada", "Ben"]);
        resource_named(&mut project, "Ada")
            .calendar_exceptions
            .push(nonworking("Leave", (2026, 8, 18), (2026, 8, 18)));
        resource_named(&mut project, "Ben")
            .calendar_exceptions
            .push(nonworking("Leave", (2026, 8, 19), (2026, 8, 19)));

        crate::schedule(&mut project).expect("schedules");
        assert_eq!(project.tasks[0].scheduled.start, day(2026, 8, 17));
        assert_eq!(
            project.tasks[0].scheduled.finish,
            at_five(2026, 8, 20)
        );
    }

    #[test]
    fn a_task_starting_on_somebodys_leave_waits_for_them() {
        // Not just a gap in the middle: the start itself has to move.
        let mut project = one_task_with(&["Ada"]);
        resource_named(&mut project, "Ada")
            .calendar_exceptions
            .push(nonworking("Leave", (2026, 8, 17), (2026, 8, 18)));

        crate::schedule(&mut project).expect("schedules");
        assert_eq!(project.tasks[0].scheduled.start, day(2026, 8, 19));
    }

    #[test]
    fn the_ignore_flag_takes_the_people_out_of_the_reckoning() {
        let mut project = one_task_with(&["Ada"]);
        resource_named(&mut project, "Ada")
            .calendar_exceptions
            .push(nonworking("Leave", (2026, 8, 18), (2026, 8, 19)));

        // A task calendar is the precondition: without one there is nothing
        // left to schedule against, so the flag alone changes nothing.
        let mut round = crate::WorkCalendar::standard();
        round.name = "Site".into();
        project.calendars.push(round);
        project.tasks[0].calendar = "Site".into();
        project.tasks[0].ignore_resource_calendars = true;

        crate::schedule(&mut project).expect("schedules");
        assert_eq!(
            project.tasks[0].scheduled.finish,
            at_five(2026, 8, 18),
            "her leave is not consulted, so the two days run back to back"
        );
    }

    #[test]
    fn a_holiday_on_the_project_calendar_still_moves_everybody() {
        // A public holiday is not one person's business, and putting resource
        // calendars in must not have quietly stopped it applying.
        let mut project = one_task_with(&["Ada", "Ben"]);
        resource_named(&mut project, "Ada")
            .calendar_exceptions
            .push(nonworking("Leave", (2026, 8, 21), (2026, 8, 21)));
        project
            .calendar
            .exceptions
            .push(nonworking("Bank holiday", (2026, 8, 18), (2026, 8, 18)));

        crate::schedule(&mut project).expect("schedules");
        assert_eq!(
            project.tasks[0].scheduled.finish,
            at_five(2026, 8, 19),
            "everyone steps over the Tuesday"
        );
    }

    #[test]
    fn a_task_calendar_replaces_the_projects_rather_than_narrowing_it() {
        // Project's rule: a task calendar is what the task is worked to, so a
        // seven day one gets the weekend back even though the project's is five.
        let mut project = project_with(&[2400]);
        project.calendars.push({
            let mut round = crate::WorkCalendar::twenty_four_hour();
            round.name = "Round the clock".into();
            round.week = vec![crate::DayShifts::standard(); 7];
            round
        });
        project.tasks[0].calendar = "Round the clock".into();

        crate::schedule(&mut project).expect("schedules");
        assert_eq!(
            project.tasks[0].scheduled.finish,
            at_five(2026, 8, 21),
            "five days of work run Monday to Friday with no weekend to skip"
        );
    }

    #[test]
    fn people_who_are_never_both_there_are_reported_not_hung_on() {
        // Ada works Monday to Wednesday, Ben Thursday and Friday. There is no
        // day they can both do the work, and the answer has to be a report
        // rather than a spin or a date arrived at by giving up.
        let mut project = one_task_with(&["Ada", "Ben"]);

        let mut first_half = crate::WorkCalendar::standard();
        first_half.name = "Monday to Wednesday".into();
        first_half.week[3] = crate::DayShifts::nonworking();
        first_half.week[4] = crate::DayShifts::nonworking();
        project.calendars.push(first_half);

        let mut second_half = crate::WorkCalendar::standard();
        second_half.name = "Thursday and Friday".into();
        for day in second_half.week.iter_mut().take(3) {
            *day = crate::DayShifts::nonworking();
        }
        project.calendars.push(second_half);

        resource_named(&mut project, "Ada").base_calendar = "Monday to Wednesday".into();
        resource_named(&mut project, "Ben").base_calendar = "Thursday and Friday".into();

        crate::schedule(&mut project).expect("it still schedules rather than hanging");
        assert!(project.tasks[0].scheduled.no_working_time);

        let issues = crate::issues::task_issues(&project, 0);
        let flagged = issues
            .iter()
            .find(|issue| issue.kind == crate::model::IssueKind::NoWorkingTime)
            .expect("the planner is told");
        assert!(flagged.fix.is_none(), "which calendar is wrong is not ours to decide");

        // And the stand-in dates are the ones the project calendar gives, so
        // the row still draws and the rest of the plan still reads.
        assert_eq!(project.tasks[0].scheduled.start, day(2026, 8, 17));
        assert_eq!(
            project.tasks[0].scheduled.finish,
            at_five(2026, 8, 18)
        );
    }

    #[test]
    fn a_successor_waits_for_its_own_peoples_calendars() {
        // The link hands over on Tuesday morning, but the person on the
        // successor is away until Thursday, so that is when it starts.
        let mut project = project_with(&[480, 480]);
        let (first, second) = (project.tasks[0].id, project.tasks[1].id);
        project.add_link(Link {
            predecessor: first,
            successor: second,
            kind: LinkType::FS,
            lag_minutes: 0,
            ..Default::default()
        });

        let id = project.allocate_resource_id();
        let mut ada = crate::model::Resource::new(id, "Ada");
        ada.calendar_exceptions
            .push(nonworking("Leave", (2026, 8, 18), (2026, 8, 19)));
        project.resources.push(ada);
        project.tasks[1].assignments.push(crate::model::Assignment {
            resource: id,
            units: 1.0,
            ..Default::default()
        });

        crate::schedule(&mut project).expect("schedules");
        assert_eq!(project.tasks[0].scheduled.finish, at_five(2026, 8, 17));
        assert_eq!(project.tasks[1].scheduled.start, day(2026, 8, 20));
    }

    #[test]
    fn material_resources_have_no_say_in_when_work_happens() {
        // A pallet of bricks is not away in March, so a material resource must
        // not narrow anything even if somebody put exceptions on it.
        let mut project = project_with(&[960]);
        let id = project.allocate_resource_id();
        let mut bricks = crate::model::Resource::new(id, "Bricks");
        bricks.kind = ResourceKind::Material;
        bricks
            .calendar_exceptions
            .push(nonworking("Nonsense", (2026, 8, 18), (2026, 8, 19)));
        project.resources.push(bricks);
        project.tasks[0].assignments.push(crate::model::Assignment {
            resource: id,
            units: 100.0,
            ..Default::default()
        });

        crate::schedule(&mut project).expect("schedules");
        assert_eq!(
            project.tasks[0].scheduled.finish,
            at_five(2026, 8, 18)
        );
    }

    #[test]
    fn the_slack_threshold_widens_what_counts_as_critical() {
        // A chain across two calendars picks up a day of slack on every link
        // and can end up with no critical path at all at zero. Raising the
        // threshold is how a planner gets the chain back, which is why Project
        // makes it a per plan setting.
        let mut project = Project::blank(
            chrono::NaiveDate::from_ymd_opt(2026, 1, 5)
                .unwrap()
                .and_hms_opt(8, 0, 0)
                .unwrap(),
        );
        let mut ids = Vec::new();
        for name in ["Drives", "Slack one day"] {
            let id = project.allocate_task_id();
            project.tasks.push(crate::model::Task::new(id, name, 480));
            ids.push(id);
        }
        project.links.push(Link {
            predecessor: ids[0],
            successor: ids[1],
            kind: LinkType::FS,
            lag_minutes: 0,
            ..Default::default()
        });
        // A deadline a day past the finish gives the chain exactly one day.
        schedule(&mut project).expect("schedules");
        let finish = project.tasks[1].scheduled.finish;
        project.tasks[1].deadline = Some(project.calendar.add_minutes(finish, 480));

        schedule(&mut project).expect("still schedules");
        let at_zero = project.tasks.iter().filter(|t| t.scheduled.critical).count();

        project.critical_slack_minutes = 480;
        schedule(&mut project).expect("still schedules");
        let at_one_day = project.tasks.iter().filter(|t| t.scheduled.critical).count();

        assert!(
            at_one_day >= at_zero,
            "raising the threshold can only widen the set, {at_zero} to {at_one_day}"
        );
        assert!(at_one_day > 0, "at a day of slack the chain has to be critical");
    }

    #[test]
    fn a_negative_threshold_cannot_turn_the_critical_path_off() {
        let mut project = Project::blank(
            chrono::NaiveDate::from_ymd_opt(2026, 1, 5)
                .unwrap()
                .and_hms_opt(8, 0, 0)
                .unwrap(),
        );
        let id = project.allocate_task_id();
        project.tasks.push(crate::model::Task::new(id, "Only", 480));
        project.critical_slack_minutes = -10_000;

        schedule(&mut project).expect("schedules");
        assert!(
            project.tasks[0].scheduled.critical,
            "a lone task drives the finish whatever a hand edited file says"
        );
    }

    #[test]
    fn a_switched_off_task_does_not_set_the_project_finish() {
        // Bridging the logic around it was only half the job. Its own dates
        // are still worked out, and a long switched off row was still setting
        // the finish date and handing every other task slack it had not got.
        let mut project = Project::blank(
            chrono::NaiveDate::from_ymd_opt(2026, 1, 5)
                .unwrap()
                .and_hms_opt(8, 0, 0)
                .unwrap(),
        );
        let mut ids = Vec::new();
        for (name, minutes) in [("P", 960), ("Q", 2400), ("R", 960)] {
            let id = project.allocate_task_id();
            project.tasks.push(crate::model::Task::new(id, name, minutes));
            ids.push(id);
        }
        for pair in ids.windows(2) {
            project.links.push(Link {
                predecessor: pair[0],
                successor: pair[1],
                kind: LinkType::FS,
                lag_minutes: 0,
                ..Default::default()
            });
        }
        project.tasks[1].active = false;

        schedule(&mut project).expect("schedules");

        let last_real = project
            .tasks
            .iter()
            .filter(|task| task.active)
            .map(|task| task.scheduled.finish)
            .max()
            .expect("two active tasks");
        assert_eq!(
            project.finish_date, last_real,
            "the plan finishes when its real work does, not when the switched off row would have"
        );
    }

    #[test]
    fn a_switched_off_task_neither_delays_nor_breaks_the_chain() {
        // Microsoft's rule is that an inactive task "does not affect resource
        // availability, the project schedule, or how other tasks are
        // scheduled", and from 2013 the logic either side of it is joined so
        // the chain stays whole. Ours used to leave it holding its successor
        // back while contributing nothing.
        let mut project = Project::blank(
            chrono::NaiveDate::from_ymd_opt(2026, 1, 5)
                .unwrap()
                .and_hms_opt(8, 0, 0)
                .unwrap(),
        );
        let mut ids = Vec::new();
        for name in ["P", "Q", "R"] {
            let id = project.allocate_task_id();
            project.tasks.push(crate::model::Task::new(id, name, 960));
            ids.push(id);
        }
        for pair in ids.windows(2) {
            project.links.push(Link {
                predecessor: pair[0],
                successor: pair[1],
                kind: LinkType::FS,
                lag_minutes: 0,
                ..Default::default()
            });
        }

        schedule(&mut project).expect("schedules");
        let with_all = project.tasks[2].scheduled.start;

        project.tasks[1].active = false;
        schedule(&mut project).expect("still schedules");

        assert!(
            project.tasks[2].scheduled.start < with_all,
            "R must move earlier once Q is switched off, but it stayed at {}",
            project.tasks[2].scheduled.start
        );
        assert_eq!(
            project.tasks[2].scheduled.start,
            project.calendar.next_working_instant(project.tasks[0].scheduled.finish),
            "R has to follow P directly, since the logic is bridged over Q"
        );
    }

    #[test]
    fn a_run_of_switched_off_tasks_is_stepped_over_in_one_go() {
        let mut project = Project::blank(
            chrono::NaiveDate::from_ymd_opt(2026, 1, 5)
                .unwrap()
                .and_hms_opt(8, 0, 0)
                .unwrap(),
        );
        let mut ids = Vec::new();
        for name in ["A", "B", "C", "D"] {
            let id = project.allocate_task_id();
            project.tasks.push(crate::model::Task::new(id, name, 480));
            ids.push(id);
        }
        for pair in ids.windows(2) {
            project.links.push(Link {
                predecessor: pair[0],
                successor: pair[1],
                kind: LinkType::FS,
                lag_minutes: 0,
                ..Default::default()
            });
        }
        // Two in a row, so one pass of bridging is not enough.
        project.tasks[1].active = false;
        project.tasks[2].active = false;

        schedule(&mut project).expect("schedules");
        assert_eq!(
            project.tasks[3].scheduled.start,
            project.calendar.next_working_instant(project.tasks[0].scheduled.finish),
            "D has to follow A across both switched off tasks"
        );
    }

    #[test]
    fn ignoring_a_warning_does_not_take_a_task_off_the_critical_path() {
        // The path was selected with `shows_as_critical`, which is a
        // presentation rule: it hides tasks whose critical warning the planner
        // has dismissed. Dismissing a warning is a statement about the warning
        // list, not about the schedule, and letting it reach the algorithm
        // broke the chain in half wherever it was used.
        let mut project = Project::blank(
            chrono::NaiveDate::from_ymd_opt(2026, 3, 2)
                .unwrap()
                .and_hms_opt(8, 0, 0)
                .unwrap(),
        );
        let mut ids = Vec::new();
        for name in ["First", "Second", "Third"] {
            let id = project.allocate_task_id();
            project.tasks.push(crate::model::Task::new(id, name, 480));
            ids.push(id);
        }
        for pair in ids.windows(2) {
            project.links.push(Link {
                predecessor: pair[0],
                successor: pair[1],
                kind: LinkType::FS,
                lag_minutes: 0,
                ..Default::default()
            });
        }
        schedule(&mut project).expect("a straight chain schedules");

        let whole = critical_path(&project);
        assert_eq!(whole.len(), 3, "a straight chain of three is the path");

        // The planner dismisses the middle task's critical warning.
        project.tasks[1]
            .ignored_issues
            .push(crate::model::IssueKind::Critical);

        let after = critical_path(&project);
        assert_eq!(
            after.len(),
            3,
            "dismissing a warning must not remove the task from the chain, got {:?}",
            after.iter().map(|s| project.tasks[s.index].name.clone()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_loop_is_reported_as_the_loop_and_not_everything_leading_into_it() {
        // Walking to a cycle from an arbitrary task passes through everything
        // upstream of it. Naming all of that buries the two or three tasks the
        // planner actually has to change: a real plan produced a message
        // hundreds of tasks long for a loop of two.
        let mut project = Project::blank(
            chrono::NaiveDate::from_ymd_opt(2026, 3, 2)
                .unwrap()
                .and_hms_opt(8, 0, 0)
                .unwrap(),
        );
        let mut ids = Vec::new();
        for name in ["A", "B", "C", "D", "E", "F"] {
            let id = project.allocate_task_id();
            project.tasks.push(crate::model::Task::new(id, name, 480));
            ids.push(id);
        }
        // A long tail, then a loop between the last two.
        let link = |from: TaskId, to: TaskId| Link {
            predecessor: from,
            successor: to,
            kind: LinkType::FS,
            lag_minutes: 0,
            ..Default::default()
        };
        for pair in ids.windows(2) {
            project.links.push(link(pair[0], pair[1]));
        }
        project.links.push(link(ids[5], ids[4]));

        let error = schedule(&mut project).expect_err("this plan cannot schedule");
        let ScheduleError::CircularDependency(path) = error;

        assert!(
            path.len() <= 3,
            "only the loop should be named, got {} entries: {path:?}",
            path.len()
        );
        assert_eq!(
            path.first(),
            path.last(),
            "a loop has to come back to where it started: {path:?}"
        );
        for name in ["A", "B", "C"] {
            assert!(
                !path.iter().any(|n| n == name),
                "{name} only leads into the loop, it is not in it: {path:?}"
            );
        }
    }

    #[test]
    fn a_chain_of_finish_to_start_links_runs_end_to_end() {
        let mut project = project_with(&[MINUTES_PER_DAY * 2, MINUTES_PER_DAY * 3]);
        let (a, b) = (project.tasks[0].id, project.tasks[1].id);
        project.add_link(Link::finish_to_start(a, b));

        let report = schedule(&mut project).unwrap();

        // Task 1: Mon 08:00 -> Tue 17:00. Task 2: Wed 08:00 -> Fri 17:00.
        assert_eq!(project.tasks[0].scheduled.start, day(2026, 8, 17));
        assert_eq!(
            project.tasks[0].scheduled.finish,
            day(2026, 8, 18).with_hour_17()
        );
        assert_eq!(project.tasks[1].scheduled.start, day(2026, 8, 19));
        assert_eq!(report.finish, day(2026, 8, 21).with_hour_17());
    }

    #[test]
    fn everything_on_a_single_chain_is_critical() {
        let mut project = project_with(&[MINUTES_PER_DAY, MINUTES_PER_DAY]);
        let (a, b) = (project.tasks[0].id, project.tasks[1].id);
        project.add_link(Link::finish_to_start(a, b));

        let report = schedule(&mut project).unwrap();

        assert_eq!(report.critical_task_count, 2);
        assert!(project.tasks.iter().all(|t| t.scheduled.critical));
    }

    #[test]
    fn the_shorter_parallel_branch_gets_slack_and_is_not_critical() {
        // Start -> (long 5d | short 2d) -> End
        let mut project = project_with(&[
            MINUTES_PER_DAY,
            MINUTES_PER_DAY * 5,
            MINUTES_PER_DAY * 2,
            MINUTES_PER_DAY,
        ]);
        let ids: Vec<TaskId> = project.tasks.iter().map(|t| t.id).collect();
        project.add_link(Link::finish_to_start(ids[0], ids[1]));
        project.add_link(Link::finish_to_start(ids[0], ids[2]));
        project.add_link(Link::finish_to_start(ids[1], ids[3]));
        project.add_link(Link::finish_to_start(ids[2], ids[3]));

        schedule(&mut project).unwrap();

        assert!(project.tasks[1].scheduled.critical, "5d branch drives the finish");
        assert!(!project.tasks[2].scheduled.critical, "2d branch has float");
        // The short branch can slip three days before it delays the finish.
        assert_eq!(
            project.tasks[2].scheduled.total_slack_minutes,
            MINUTES_PER_DAY * 3
        );
    }

    #[test]
    fn lag_pushes_the_successor_out() {
        let mut project = project_with(&[MINUTES_PER_DAY, MINUTES_PER_DAY]);
        let (a, b) = (project.tasks[0].id, project.tasks[1].id);
        project.add_link(Link {
            predecessor: a,
            successor: b,
            kind: LinkType::FS,
            lag_minutes: MINUTES_PER_DAY * 2,
            ..Default::default()
        });

        schedule(&mut project).unwrap();

        // Task 1 ends Mon 17:00, +2 days of lag, so task 2 starts Thursday.
        assert_eq!(project.tasks[1].scheduled.start, day(2026, 8, 20));
    }

    #[test]
    fn negative_lag_overlaps_the_two_tasks() {
        let mut project = project_with(&[MINUTES_PER_DAY * 5, MINUTES_PER_DAY * 5]);
        let (a, b) = (project.tasks[0].id, project.tasks[1].id);
        project.add_link(Link {
            predecessor: a,
            successor: b,
            kind: LinkType::FS,
            lag_minutes: -MINUTES_PER_DAY * 2,
            ..Default::default()
        });

        schedule(&mut project).unwrap();

        // Task 1 ends Fri 17:00; two days of lead pulls task 2 back to Thursday.
        assert_eq!(project.tasks[1].scheduled.start, day(2026, 8, 20));
    }

    #[test]
    fn start_to_start_aligns_the_two_starts() {
        let mut project = project_with(&[MINUTES_PER_DAY * 4, MINUTES_PER_DAY * 2]);
        let (a, b) = (project.tasks[0].id, project.tasks[1].id);
        project.add_link(Link {
            predecessor: a,
            successor: b,
            kind: LinkType::SS,
            lag_minutes: 0,
            ..Default::default()
        });

        schedule(&mut project).unwrap();

        assert_eq!(
            project.tasks[1].scheduled.start,
            project.tasks[0].scheduled.start
        );
    }

    #[test]
    fn finish_to_finish_aligns_the_two_finishes() {
        let mut project = project_with(&[MINUTES_PER_DAY * 4, MINUTES_PER_DAY * 2]);
        let (a, b) = (project.tasks[0].id, project.tasks[1].id);
        project.add_link(Link {
            predecessor: a,
            successor: b,
            kind: LinkType::FF,
            lag_minutes: 0,
            ..Default::default()
        });

        schedule(&mut project).unwrap();

        assert_eq!(
            project.tasks[1].scheduled.finish,
            project.tasks[0].scheduled.finish
        );
    }

    #[test]
    fn a_summary_spans_its_children() {
        let mut project = Project::blank(day(2026, 8, 17));
        project.push_task("Phase", MINUTES_PER_DAY);
        project.push_task("Child A", MINUTES_PER_DAY * 2);
        project.push_task("Child B", MINUTES_PER_DAY * 3);
        project.tasks[1].outline_level = 1;
        project.tasks[2].outline_level = 1;
        let (a, b) = (project.tasks[1].id, project.tasks[2].id);
        project.add_link(Link::finish_to_start(a, b));

        schedule(&mut project).unwrap();

        assert!(project.is_summary(0));
        assert_eq!(project.tasks[0].scheduled.start, project.tasks[1].scheduled.start);
        assert_eq!(project.tasks[0].scheduled.finish, project.tasks[2].scheduled.finish);
        // Two days then three days of work, rolled up.
        assert_eq!(project.tasks[0].scheduled.duration_minutes, MINUTES_PER_DAY * 5);
    }

    #[test]
    fn a_milestone_has_no_span() {
        let mut project = Project::blank(day(2026, 8, 17));
        project.push_task("Work", MINUTES_PER_DAY * 2);
        let gate = project.allocate_task_id();
        project.tasks.push(Task::milestone(gate, "Gate"));
        let work = project.tasks[0].id;
        project.add_link(Link::finish_to_start(work, gate));

        schedule(&mut project).unwrap();

        let milestone = &project.tasks[1];
        assert!(milestone.is_milestone());
        assert_eq!(milestone.scheduled.start, milestone.scheduled.finish);
        // Work ends Tuesday 17:00, so the gate lands Wednesday 08:00.
        assert_eq!(milestone.scheduled.start, day(2026, 8, 19));
    }

    #[test]
    fn a_milestone_costs_the_chain_nothing() {
        // A -> B, then the same chain with a milestone wedged between them.
        // Both must finish on exactly the same day: a marker takes no time.
        let mut plain = project_with(&[MINUTES_PER_DAY * 2, MINUTES_PER_DAY * 2]);
        let (a, b) = (plain.tasks[0].id, plain.tasks[1].id);
        plain.add_link(Link::finish_to_start(a, b));
        let plain_report = schedule(&mut plain).unwrap();

        let mut gated = project_with(&[MINUTES_PER_DAY * 2]);
        let gate = gated.allocate_task_id();
        gated.tasks.push(Task::milestone(gate, "Gate"));
        let last = gated.push_task("B", MINUTES_PER_DAY * 2);
        let first = gated.tasks[0].id;
        gated.add_link(Link::finish_to_start(first, gate));
        gated.add_link(Link::finish_to_start(gate, last));
        let gated_report = schedule(&mut gated).unwrap();

        assert_eq!(
            plain_report.finish, gated_report.finish,
            "putting a milestone in the chain must not add a day"
        );
        // And the task after the marker starts the same morning the marker is on.
        assert_eq!(
            gated.tasks[1].scheduled.start.date(),
            gated.tasks[2].scheduled.start.date(),
            "work should start on the milestone's own day"
        );
    }

    #[test]
    fn a_milestone_pinned_to_the_end_of_a_day_stays_on_that_day() {
        let mut project = project_with(&[MINUTES_PER_DAY]);
        let gate = project.allocate_task_id();
        let mut marker = Task::milestone(gate, "Gate");
        // This is what typing a date into the Finish column produces.
        marker.constraint = ConstraintType::FinishNoEarlierThan;
        marker.constraint_date = Some(day(2026, 9, 2).with_hour_17());
        project.tasks.push(marker);

        schedule(&mut project).unwrap();

        let marker = &project.tasks[1];
        assert_eq!(
            marker.scheduled.start, marker.scheduled.finish,
            "a milestone occupies a single instant"
        );
        assert_eq!(
            marker.scheduled.start.date(),
            NaiveDate::from_ymd_opt(2026, 9, 2).unwrap(),
            "it must stay on the day it was pinned to, not roll to the next morning"
        );
    }

    #[test]
    fn work_after_an_end_of_day_milestone_starts_the_next_morning() {
        let mut project = project_with(&[MINUTES_PER_DAY]);
        let gate = project.allocate_task_id();
        let mut marker = Task::milestone(gate, "Gate");
        marker.constraint = ConstraintType::FinishNoEarlierThan;
        marker.constraint_date = Some(day(2026, 9, 2).with_hour_17());
        project.tasks.push(marker);
        let after = project.push_task("After", MINUTES_PER_DAY * 2);
        project.add_link(Link::finish_to_start(gate, after));

        schedule(&mut project).unwrap();

        assert_eq!(project.tasks[2].scheduled.start, day(2026, 9, 3));
    }

    #[test]
    fn a_milestone_always_starts_and_finishes_together() {
        // Whichever way it is pinned, the two dates must agree.
        for (constraint, at) in [
            (ConstraintType::StartNoEarlierThan, day(2026, 9, 2)),
            (ConstraintType::FinishNoEarlierThan, day(2026, 9, 2).with_hour_17()),
            (ConstraintType::MustStartOn, day(2026, 9, 2)),
            (ConstraintType::MustFinishOn, day(2026, 9, 2).with_hour_17()),
        ] {
            let mut project = project_with(&[MINUTES_PER_DAY]);
            let gate = project.allocate_task_id();
            let mut marker = Task::milestone(gate, "Gate");
            marker.constraint = constraint;
            marker.constraint_date = Some(at);
            project.tasks.push(marker);

            schedule(&mut project).unwrap();
            let marker = &project.tasks[1];
            assert_eq!(
                marker.scheduled.start, marker.scheduled.finish,
                "{constraint:?} left a milestone with two different dates"
            );
        }
    }

    #[test]
    fn a_start_no_earlier_than_constraint_delays_the_task() {
        let mut project = project_with(&[MINUTES_PER_DAY]);
        project.tasks[0].constraint = ConstraintType::StartNoEarlierThan;
        project.tasks[0].constraint_date = Some(day(2026, 8, 20));

        schedule(&mut project).unwrap();

        assert_eq!(project.tasks[0].scheduled.start, day(2026, 8, 20));
    }

    #[test]
    fn a_missed_deadline_produces_negative_slack() {
        let mut project = project_with(&[MINUTES_PER_DAY * 5]);
        // Five days of work cannot finish by Wednesday.
        project.tasks[0].deadline = Some(day(2026, 8, 19).with_hour_17());

        schedule(&mut project).unwrap();

        assert!(
            project.tasks[0].scheduled.total_slack_minutes < 0,
            "expected negative slack, got {}",
            project.tasks[0].scheduled.total_slack_minutes
        );
    }

    #[test]
    fn a_critical_task_explains_what_it_is_holding_up() {
        let mut project = project_with(&[MINUTES_PER_DAY, MINUTES_PER_DAY]);
        let (a, b) = (project.tasks[0].id, project.tasks[1].id);
        project.tasks[1].name = "Handover".into();
        project.add_link(Link::finish_to_start(a, b));
        schedule(&mut project).unwrap();

        let reason = critical_reason(&project, 0).expect("task 1 is critical");
        assert!(reason.contains("Handover"), "should name the successor: {reason}");
        assert!(reason.contains("project finish"), "should mention the finish: {reason}");

        // The last task has nothing after it, so it is described differently.
        let last = critical_reason(&project, 1).expect("task 2 is critical");
        assert!(last.contains("nothing follows"), "{last}");
    }

    #[test]
    fn a_task_with_slack_has_no_reason_to_give() {
        let mut project = project_with(&[
            MINUTES_PER_DAY,
            MINUTES_PER_DAY * 5,
            MINUTES_PER_DAY * 2,
            MINUTES_PER_DAY,
        ]);
        let ids: Vec<TaskId> = project.tasks.iter().map(|t| t.id).collect();
        project.add_link(Link::finish_to_start(ids[0], ids[1]));
        project.add_link(Link::finish_to_start(ids[0], ids[2]));
        project.add_link(Link::finish_to_start(ids[1], ids[3]));
        project.add_link(Link::finish_to_start(ids[2], ids[3]));
        schedule(&mut project).unwrap();

        assert!(critical_reason(&project, 2).is_none(), "the slack branch is not critical");
    }

    #[test]
    fn a_missed_deadline_is_named_as_the_cause() {
        let mut project = project_with(&[MINUTES_PER_DAY * 5]);
        project.tasks[0].deadline = Some(day(2026, 8, 19).with_hour_17());
        schedule(&mut project).unwrap();

        let reason = critical_reason(&project, 0).expect("a missed deadline is critical");
        assert!(reason.contains("Behind by"), "{reason}");
        assert!(reason.contains("deadline"), "{reason}");
    }

    #[test]
    fn a_dependency_loop_is_reported_rather_than_hanging() {
        let mut project = project_with(&[MINUTES_PER_DAY, MINUTES_PER_DAY, MINUTES_PER_DAY]);
        let ids: Vec<TaskId> = project.tasks.iter().map(|t| t.id).collect();
        project.add_link(Link::finish_to_start(ids[0], ids[1]));
        project.add_link(Link::finish_to_start(ids[1], ids[2]));
        project.add_link(Link::finish_to_start(ids[2], ids[0]));

        let error = schedule(&mut project).unwrap_err();

        assert!(matches!(error, ScheduleError::CircularDependency(_)));
    }

    #[test]
    fn a_loop_is_diagnosed_with_a_fix_that_works() {
        let mut project = project_with(&[MINUTES_PER_DAY, MINUTES_PER_DAY, MINUTES_PER_DAY]);
        let ids: Vec<TaskId> = project.tasks.iter().map(|t| t.id).collect();
        project.add_link(Link::finish_to_start(ids[0], ids[1]));
        project.add_link(Link::finish_to_start(ids[1], ids[2]));
        project.add_link(Link::finish_to_start(ids[2], ids[0]));

        let remedy = diagnose(&project).expect("a loop should be diagnosed");
        assert_eq!(remedy.links_to_remove.len(), 1, "one link should clear it");
        assert!(remedy.problem.contains("loop"), "{}", remedy.problem);
        assert!(!remedy.changes.is_empty());

        // The newest link is the one just added, so that is the one to drop.
        assert_eq!(remedy.links_to_remove[0].predecessor, ids[2]);
        assert_eq!(remedy.links_to_remove[0].successor, ids[0]);

        let removed = apply_remedy(&mut project, &remedy);
        assert_eq!(removed, 1);
        assert!(schedule(&mut project).is_ok(), "the fix must actually work");
    }

    #[test]
    fn a_healthy_plan_has_nothing_to_diagnose() {
        let mut project = project_with(&[MINUTES_PER_DAY, MINUTES_PER_DAY]);
        let (a, b) = (project.tasks[0].id, project.tasks[1].id);
        project.add_link(Link::finish_to_start(a, b));
        schedule(&mut project).unwrap();

        assert!(diagnose(&project).is_none());
    }

    #[test]
    fn the_fix_keeps_the_links_that_were_not_at_fault() {
        let mut project = project_with(&[MINUTES_PER_DAY; 4]);
        let ids: Vec<TaskId> = project.tasks.iter().map(|t| t.id).collect();
        // A healthy chain, plus one link that closes a loop.
        project.add_link(Link::finish_to_start(ids[0], ids[1]));
        project.add_link(Link::finish_to_start(ids[1], ids[2]));
        project.add_link(Link::finish_to_start(ids[2], ids[3]));
        project.add_link(Link::finish_to_start(ids[3], ids[1]));

        let remedy = diagnose(&project).unwrap();
        apply_remedy(&mut project, &remedy);

        assert!(schedule(&mut project).is_ok());
        assert_eq!(project.links.len(), 3, "the good chain must survive");
        assert!(project.link_exists(ids[0], ids[1]));
        assert!(project.link_exists(ids[1], ids[2]));
        assert!(project.link_exists(ids[2], ids[3]));
    }

    #[test]
    fn a_manually_scheduled_task_ignores_its_link() {
        let mut project = project_with(&[MINUTES_PER_DAY, MINUTES_PER_DAY]);
        let (a, b) = (project.tasks[0].id, project.tasks[1].id);
        project.add_link(Link::finish_to_start(a, b));
        project.tasks[1].mode = TaskMode::Manual;
        project.tasks[1].manual_start = Some(day(2026, 8, 17));

        schedule(&mut project).unwrap();

        assert_eq!(project.tasks[1].scheduled.start, day(2026, 8, 17));
    }

    #[test]
    fn work_and_cost_follow_the_assignment_units() {
        let mut project = project_with(&[MINUTES_PER_DAY * 2]);
        let resource = project.allocate_resource_id();
        project
            .resources
            .push(crate::model::Resource::new(resource, "Ana Reyes").with_rate(100.0));
        project.tasks[0].assignments.push(crate::model::Assignment {
            resource,
            units: 0.5,
            ..Default::default()
        });

        let report = schedule(&mut project).unwrap();

        // Half of two 8-hour days is 8 hours of work at $100/hr.
        assert_eq!(report.total_work_minutes, 480);
        assert!((report.total_cost - 800.0).abs() < 1e-6);
    }

    #[test]
    fn booking_one_person_twice_over_is_flagged() {
        let mut project = project_with(&[MINUTES_PER_DAY * 3, MINUTES_PER_DAY * 3]);
        let resource = project.allocate_resource_id();
        project
            .resources
            .push(crate::model::Resource::new(resource, "Ana Reyes"));
        for task in &mut project.tasks {
            task.assignments.push(crate::model::Assignment {
                resource,
                units: 1.0,
                ..Default::default()
            });
        }

        let report = schedule(&mut project).unwrap();

        assert_eq!(report.overallocations.len(), 1);
        assert!((report.overallocations[0].peak_units - 2.0).abs() < 1e-9);
    }

    /// Small readability helper: the 17:00 end of a working day.
    trait AtFive {
        fn with_hour_17(self) -> NaiveDateTime;
    }
    impl AtFive for NaiveDateTime {
        fn with_hour_17(self) -> NaiveDateTime {
            self.date().and_hms_opt(17, 0, 0).unwrap()
        }
    }
}

#[cfg(test)]
mod external_tests {
    use crate::model::{ExternalDependency, Project, Task, TaskMode};
    use chrono::NaiveDate;

    fn at(y: i32, m: u32, d: u32, h: u32) -> chrono::NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, 0, 0)
            .unwrap()
    }

    fn plan() -> Project {
        let mut project = Project::blank(at(2026, 9, 7, 8));
        project.tasks.clear();
        let id = project.allocate_task_id();
        project.tasks.push(Task::new(id, "Fit the frame", 480));
        project
    }

    fn waiting_on(project: &mut Project, available: chrono::NaiveDateTime) {
        let id = project.allocate_external_id();
        project.external.push(ExternalDependency {
            id,
            reference: "PO-4471".into(),
            label: "Steel delivery".into(),
            source: "ERP".into(),
            available,
            notes: String::new(),
        });
        project.tasks[0].external_predecessors.push(id);
    }

    #[test]
    fn work_cannot_start_before_what_it_waits_on_arrives() {
        let mut project = plan();
        waiting_on(&mut project, at(2026, 9, 21, 8));
        crate::schedule(&mut project).unwrap();
        assert!(project.tasks[0].scheduled.start >= at(2026, 9, 21, 8));
    }

    #[test]
    fn an_arrival_already_past_holds_nothing_up() {
        // A delivery that landed last month is not a reason to move work.
        let mut project = plan();
        waiting_on(&mut project, at(2026, 8, 1, 8));
        crate::schedule(&mut project).unwrap();
        assert_eq!(project.tasks[0].scheduled.start, at(2026, 9, 7, 8));
    }

    #[test]
    fn the_latest_of_several_arrivals_is_what_counts() {
        let mut project = plan();
        waiting_on(&mut project, at(2026, 9, 14, 8));
        waiting_on(&mut project, at(2026, 10, 5, 8));
        crate::schedule(&mut project).unwrap();
        assert!(project.tasks[0].scheduled.start >= at(2026, 10, 5, 8));
    }

    #[test]
    fn a_manually_placed_task_is_left_where_the_planner_put_it() {
        // Consistent with how links behave: manual means manual.
        let mut project = plan();
        project.tasks[0].mode = TaskMode::Manual;
        project.tasks[0].manual_start = Some(at(2026, 9, 7, 8));
        waiting_on(&mut project, at(2026, 12, 1, 8));
        crate::schedule(&mut project).unwrap();
        assert_eq!(project.tasks[0].scheduled.start, at(2026, 9, 7, 8));
    }

    #[test]
    fn a_reference_no_longer_in_the_plan_is_ignored_rather_than_fatal() {
        // Deleting the dependency must not stop the plan from scheduling.
        let mut project = plan();
        waiting_on(&mut project, at(2026, 12, 1, 8));
        project.external.clear();
        assert!(crate::schedule(&mut project).is_ok());
        assert_eq!(project.tasks[0].scheduled.start, at(2026, 9, 7, 8));
    }

    #[test]
    fn identifiers_are_never_reused_after_a_deletion() {
        let mut project = plan();
        waiting_on(&mut project, at(2026, 9, 21, 8));
        let first = project.external[0].id;
        let second = project.allocate_external_id();
        assert_ne!(first, second, "a reused id would rewire a task silently");
    }
}

/// One step along a critical chain.
#[derive(Debug, Clone, PartialEq)]
pub struct CriticalStep {
    /// Row index in the plan.
    pub index: usize,
    /// How this task is tied to the one before it, if there is one.
    pub link_from_previous: Option<LinkType>,
    pub lag_minutes: i64,
}

/// One run of driving relationships: a task nothing drives, through to a task
/// that drives nothing further.
#[derive(Debug, Clone, PartialEq)]
pub struct CriticalChain {
    /// The tasks in order, first to last.
    pub steps: Vec<CriticalStep>,
    /// Whether the run ends on the plan's own finish date. Only those are
    /// critical paths in the strict sense. The rest are runs held by a
    /// deadline or a constraint further back, which a planner still has to
    /// see, since they have no slack to give either.
    pub ends_at_project_finish: bool,
}

/// A plan whose network fans out can hold an enormous number of distinct
/// routes back through it, and nobody reads the ten thousandth. The chains are
/// produced end by end, and the ends are taken in row order, so what a cap
/// drops is always the tail of the report rather than something arbitrary.
const MAX_CHAINS: usize = 64;

/// Whether `link`, arriving from leaf row `pred`, is what actually places
/// `succ`, rather than a relationship the successor meets anyway.
///
/// This is the driving test, and it is the whole of the critical path
/// definition: hand the successor the date this link demands, put it through
/// the same calendar snapping the forward pass applies, and see whether that
/// is where the successor really starts. Earlier means the successor could
/// have started then regardless and the link is merely satisfied.
pub fn is_driving(project: &Project, link: &Link, pred: usize, succ: usize) -> bool {
    let (Some(from), Some(to)) = (project.tasks.get(pred), project.tasks.get(succ)) else {
        return false;
    };
    // A manually scheduled task sits where the planner put it; the forward
    // pass skips its links outright, so nothing drives it.
    if to.mode == TaskMode::Manual {
        return false;
    }
    // Nor is a task pinned to its actuals: what happened placed it.
    if to.actual_start.is_some() || to.actual_finish.is_some() {
        return false;
    }
    // The successor's own calendar, for the same reason the forward pass uses
    // it: the date a link hands over is only driving if it is where the
    // successor, in the time it can be worked, really starts.
    let calendar = effective_calendar(project, succ);
    let calendar = calendar.as_ref();
    let clock = Clock::of(calendar, to);
    let duration = to.duration_minutes;
    let lag = Lag::of(link, || {
        if from.id == link.predecessor {
            (from.scheduled.duration_minutes, from.elapsed_duration)
        } else {
            // Hung on a summary: the summary's rolled-up duration, as the
            // forward pass read it.
            let summary = project.index_of(link.predecessor);
            (summary.map_or(0, |i| project.tasks[i].scheduled.duration_minutes), false)
        }
    });
    let handed = driven_start(
        calendar,
        clock,
        link,
        lag,
        from.scheduled.start,
        from.scheduled.finish,
        planned_span(to),
    );
    // A milestone is snapped as a marker and a task as a start, exactly as in
    // the forward pass. Comparing the raw instant instead would miss every
    // handover that lands in an evening or a weekend.
    let placed = if duration == 0 {
        clock.marker(handed)
    } else {
        clock.begin(handed)
    };
    placed == to.scheduled.start
}

/// Walk back from `node` along every driving relationship into it, emitting
/// one chain per distinct route.
fn trace_driving(
    node: usize,
    driven_by: &BTreeMap<usize, Vec<(usize, Link)>>,
    seen: &mut HashSet<usize>,
    suffix: &mut Vec<CriticalStep>,
    out: &mut Vec<Vec<CriticalStep>>,
) {
    if out.len() >= MAX_CHAINS {
        return;
    }
    seen.insert(node);

    // The network is acyclic by the time anything is scheduled, so the guard
    // is belt and braces against a plan assembled by hand in a test or by an
    // importer that has not been through `schedule` yet.
    let onward: Vec<(usize, Link)> = driven_by
        .get(&node)
        .map(|drivers| {
            drivers
                .iter()
                .copied()
                .filter(|(from, _)| !seen.contains(from))
                .collect()
        })
        .unwrap_or_default();

    if onward.is_empty() {
        // Nothing drives this one, so the chain begins here.
        suffix.push(CriticalStep {
            index: node,
            link_from_previous: None,
            lag_minutes: 0,
        });
        out.push(suffix.iter().rev().cloned().collect());
        suffix.pop();
    } else {
        for (from, link) in onward {
            suffix.push(CriticalStep {
                index: node,
                link_from_previous: Some(link.kind),
                lag_minutes: link.lag_minutes,
            });
            trace_driving(from, driven_by, seen, suffix, out);
            suffix.pop();
        }
    }

    seen.remove(&node);
}

/// Every critical chain in the plan, the one that sets the finish date first.
///
/// The critical path is not "the tasks with zero slack", and it is not the
/// longest run of durations either. AACE RP 49R-06, Oracle and the GAO all
/// put it the same way: begin at the activities whose early finish is the
/// plan's own finish, and follow driving relationships back to the start. A
/// relationship drives when the date it hands its successor is the date the
/// successor starts, so the chain that comes back is the run of handovers a
/// delay would really travel along.
///
/// Several such runs can exist at once, and a plan of any size usually has
/// several: two branches finishing on the same day are both critical and
/// Project paints both. All of them are returned, ranked, rather than one
/// picked arbitrarily. Runs that end short of the plan's finish, which is
/// what a deadline or a late constraint produces, come after the ones that
/// reach it.
///
/// Summary rows are left out: their span is their children's, so including
/// them would put the same time on the path twice. So are switched off tasks,
/// which take no part in the schedule at all; the network is bridged across
/// them when it is built, so their chain still reads as one run.
pub fn critical_paths(project: &Project) -> Vec<CriticalChain> {
    let Ok(graph) = build_graph(project) else {
        // A plan with a dependency loop has no path to report, and `schedule`
        // already names the loop, which is the message worth showing.
        return Vec::new();
    };

    // What the scheduler worked out, not what the warning list chooses to
    // show. `shows_as_critical` also hides tasks whose critical warning the
    // planner has dismissed, and dismissing a warning says nothing about the
    // schedule: letting it reach the algorithm broke the chain wherever one
    // had been dismissed, and the report then drew a fragment of the path.
    let on_chain = |index: usize| {
        project
            .tasks
            .get(index)
            .is_some_and(|task| task.active && task.scheduled.critical)
            && !project.is_summary(index)
    };

    // Leaf row -> the predecessors that actually place it. Ordered maps
    // throughout: a hash order reaching the output would change the path a
    // planner is shown between two runs of a plan nobody edited.
    let mut driven_by: BTreeMap<usize, Vec<(usize, Link)>> = BTreeMap::new();
    let mut drives: BTreeSet<usize> = BTreeSet::new();
    for &(pred, succ, link) in &graph.edges {
        if !on_chain(pred) || !on_chain(succ) || !is_driving(project, &link, pred, succ) {
            continue;
        }
        let into = driven_by.entry(succ).or_default();
        // Two links between one pair, an SS and an FF say, describe a single
        // handover between them. Following both would report the same chain
        // twice over.
        if into.iter().any(|&(already, _)| already == pred) {
            continue;
        }
        into.push((pred, link));
        drives.insert(pred);
    }

    // Where the chains end: a critical task that drives nothing critical.
    // Anything with a driving successor is in the middle of a chain, not at
    // the end of one.
    let ends: Vec<usize> = (0..project.tasks.len())
        .filter(|&index| on_chain(index) && !drives.contains(&index))
        .collect();

    let mut routes: Vec<Vec<CriticalStep>> = Vec::new();
    for end in ends {
        let mut seen = HashSet::new();
        let mut suffix = Vec::new();
        trace_driving(end, &driven_by, &mut seen, &mut suffix, &mut routes);
    }

    // The plan's own finish: the latest early finish of the work that counts,
    // which is what the chains are anchored to.
    let finish_line = project
        .tasks
        .iter()
        .enumerate()
        .filter(|&(index, task)| task.active && !project.is_summary(index))
        .map(|(_, task)| task.scheduled.finish)
        .max();

    let mut chains: Vec<CriticalChain> = routes
        .into_iter()
        .map(|steps| {
            let ends_at_project_finish = match (steps.last(), finish_line) {
                (Some(last), Some(line)) => project
                    .tasks
                    .get(last.index)
                    .is_some_and(|task| task.scheduled.finish == line),
                _ => false,
            };
            CriticalChain {
                steps,
                ends_at_project_finish,
            }
        })
        .collect();

    // Ranked so the chain that sets the finish date reads first, then the
    // longest, and finally by row so two chains of the same shape always come
    // back in the same order.
    chains.sort_by_cached_key(|chain| {
        (
            !chain.ends_at_project_finish,
            std::cmp::Reverse(critical_path_span_minutes(project, &chain.steps)),
            std::cmp::Reverse(chain.steps.len()),
            chain.steps.iter().map(|step| step.index).collect::<Vec<_>>(),
        )
    });
    chains
}

/// The critical path: the chain that sets the project finish date.
///
/// The primary chain out of [`critical_paths`], for callers that want the one
/// answer. A plan with parallel critical chains has more than one, and they
/// are all equally red on a Gantt chart, so anything reporting on criticality
/// rather than summarising it wants [`critical_paths`] instead.
pub fn critical_path(project: &Project) -> Vec<CriticalStep> {
    critical_paths(project)
        .into_iter()
        .next()
        .map(|chain| chain.steps)
        .unwrap_or_default()
}

/// The elapsed working time a chain runs for, from its first start to its last
/// finish.
///
/// This is what "how long is the critical path" means to a planner, and it is
/// not the durations added up: adding those misses the lag between two steps,
/// the calendar's non-working time and any gap the chain has, so a fortnight
/// of waiting reads as the two days of work either side of it.
pub fn critical_path_span_minutes(project: &Project, path: &[CriticalStep]) -> i64 {
    let dates = || path.iter().filter_map(|step| project.tasks.get(step.index));
    let (Some(start), Some(finish)) = (
        dates().map(|task| task.scheduled.start).min(),
        dates().map(|task| task.scheduled.finish).max(),
    ) else {
        return 0;
    };
    project.calendar.work_minutes_between(start, finish)
}

/// The work on a chain, in working minutes: its durations added up.
///
/// Shorter than the span whenever the chain waits on anything, which is why it
/// answers "how much work is on the path" and not "how long does it run".
pub fn critical_path_duration_minutes(project: &Project, path: &[CriticalStep]) -> i64 {
    path.iter()
        .filter_map(|step| project.tasks.get(step.index))
        .map(|task| task.scheduled.duration_minutes.max(0))
        .sum()
}


#[cfg(test)]
mod critical_path_tests {
    use super::*;
    use crate::model::{LinkType, Task};
    use chrono::NaiveDate;

    fn at(y: i32, m: u32, d: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap()
    }

    /// A chain of `durations`, each linked to the one before it, plus any
    /// extra standalone tasks.
    fn chain(durations: &[i64]) -> Project {
        let mut project = Project::blank(at(2026, 1, 5));
        project.tasks.clear();
        let mut previous: Option<crate::model::TaskId> = None;
        for (index, minutes) in durations.iter().enumerate() {
            let id = project.allocate_task_id();
            project
                .tasks
                .push(Task::new(id, format!("Task {}", index + 1), *minutes));
            if let Some(from) = previous {
                project.links.push(Link {
                    predecessor: from,
                    successor: id,
                    kind: LinkType::FS,
                    lag_minutes: 0,
                    ..Default::default()
                });
            }
            previous = Some(id);
        }
        project
    }

    /// A plan of named tasks with their durations in working minutes, and the
    /// ids in the same order, for linking them up.
    fn plan(tasks: &[(&str, i64)]) -> (Project, Vec<crate::model::TaskId>) {
        let mut project = Project::blank(at(2026, 1, 5));
        project.tasks.clear();
        let ids = tasks
            .iter()
            .map(|(name, minutes)| project.push_task(*name, *minutes))
            .collect();
        (project, ids)
    }

    fn join(
        project: &mut Project,
        predecessor: crate::model::TaskId,
        successor: crate::model::TaskId,
        kind: LinkType,
        lag_minutes: i64,
    ) {
        project.links.push(Link {
            predecessor,
            successor,
            kind,
            lag_minutes,
            ..Default::default()
        });
    }

    fn names(project: &Project, steps: &[CriticalStep]) -> Vec<String> {
        steps
            .iter()
            .map(|step| project.tasks[step.index].name.clone())
            .collect()
    }

    #[test]
    fn the_path_is_the_chain_in_order_not_a_bag_of_tasks() {
        let mut project = chain(&[480, 480, 480]);
        crate::schedule(&mut project).unwrap();

        let path = critical_path(&project);
        assert_eq!(path.len(), 3);
        assert_eq!(
            path.iter().map(|s| s.index).collect::<Vec<_>>(),
            vec![0, 1, 2],
            "it has to read start to finish"
        );
        assert!(path[0].link_from_previous.is_none(), "the first has nothing before it");
        assert_eq!(path[1].link_from_previous, Some(LinkType::FS));
    }

    #[test]
    fn the_longest_chain_wins_when_two_run_in_parallel() {
        // Both are zero slack in their own right; only one sets the finish.
        let mut project = Project::blank(at(2026, 1, 5));
        project.tasks.clear();
        let mut ids = Vec::new();
        for (name, minutes) in [("A1", 480), ("A2", 4800), ("B1", 480)] {
            let id = project.allocate_task_id();
            project.tasks.push(Task::new(id, name, minutes));
            ids.push(id);
        }
        project.links.push(Link {
            predecessor: ids[0],
            successor: ids[1],
            kind: LinkType::FS,
            lag_minutes: 0,
            ..Default::default()
        });
        crate::schedule(&mut project).unwrap();

        let path = critical_path(&project);
        let names: Vec<&str> = path
            .iter()
            .map(|s| project.tasks[s.index].name.as_str())
            .collect();
        assert!(names.contains(&"A2"), "the long chain is the path");
        assert!(!names.contains(&"B1"), "the short standalone one is not");
    }

    #[test]
    fn a_plan_with_no_critical_tasks_has_no_path() {
        let mut project = chain(&[480]);
        crate::schedule(&mut project).unwrap();
        project.tasks[0].scheduled.critical = false;
        assert!(critical_path(&project).is_empty());
    }

    #[test]
    fn an_acknowledged_task_stays_on_the_path() {
        // Dismissing a critical warning is about the warning list and the
        // colour a bar is drawn in. It is not a statement about the schedule,
        // so the path itself must not change: a chain with a piece missing is
        // not a shorter critical path, it is a wrong one.
        let mut project = chain(&[480, 480]);
        crate::schedule(&mut project).unwrap();
        assert_eq!(critical_path(&project).len(), 2);

        crate::issues::ignore(&mut project, 1, crate::model::IssueKind::Critical);
        let path = critical_path(&project);
        assert_eq!(path.len(), 2, "the chain is unchanged");
        assert!(
            path.iter().any(|s| s.index == 1),
            "the dismissed task is still on the path it is on"
        );

        // The colouring is where it does take effect, and still does.
        assert!(
            !crate::issues::shows_as_critical(&project, 1),
            "the bar stops being drawn as critical, which is the whole effect"
        );
    }

    #[test]
    fn the_path_length_is_the_time_it_runs_for() {
        // Nothing waits on anything here, so the span and the work on the
        // chain come to the same three days.
        let mut project = chain(&[480, 960]);
        crate::schedule(&mut project).unwrap();
        let path = critical_path(&project);
        // With no lag and no gaps the two agree, which is the only case where
        // the old duration sum was ever right.
        assert_eq!(critical_path_span_minutes(&project, &path), 1440);
        assert_eq!(critical_path_duration_minutes(&project, &path), 1440);
    }

    #[test]
    fn a_summary_row_is_never_a_step_on_the_path() {
        // Its span is its children's, so it would put the same time on twice.
        let mut project = chain(&[480, 480]);
        project.tasks[0].outline_level = 0;
        project.tasks[1].outline_level = 1;
        crate::schedule(&mut project).unwrap();

        let path = critical_path(&project);
        assert!(path.iter().all(|step| !project.is_summary(step.index)));
    }

    // ---- the eight readings the old walk got wrong ----------------------

    #[test]
    fn two_milestones_in_a_row_are_both_on_the_path() {
        // Half a real plan is milestones, and a chain of them carries no
        // duration at all, so a walk that measures its steps in duration
        // never joins one milestone to the next and reports the first alone.
        let (mut project, ids) = plan(&[("M1", 0), ("M2", 0)]);
        join(&mut project, ids[0], ids[1], LinkType::FS, 0);
        crate::schedule(&mut project).expect("two markers schedule");

        assert!(
            project.tasks.iter().all(|t| t.scheduled.critical),
            "both markers are critical to begin with"
        );
        assert_eq!(names(&project, &critical_path(&project)), ["M1", "M2"]);
    }

    #[test]
    fn a_zero_length_predecessor_sharing_a_start_still_comes_first() {
        // The marker hands over the moment it is reached, so it starts on the
        // same instant as the task it releases. Ordering the walk by start
        // date then leaves the two in whichever order the rows happen to sit
        // in, and the chain is built backwards from the wrong end.
        let (mut project, ids) = plan(&[("A", 480), ("C", 480), ("M", 0)]);
        join(&mut project, ids[0], ids[2], LinkType::FS, 0);
        join(&mut project, ids[2], ids[1], LinkType::FS, 0);
        crate::schedule(&mut project).expect("a marker between two tasks schedules");

        assert_eq!(
            project.tasks[2].scheduled.start, project.tasks[1].scheduled.start,
            "the marker and the task it releases share a start, which is the trap"
        );
        assert_eq!(names(&project, &critical_path(&project)), ["A", "M", "C"]);
    }

    #[test]
    fn a_link_hung_on_a_summary_puts_its_children_on_the_path() {
        // Planners link phases, not only tasks. The scheduler already expands
        // such a link onto the phase's leaves; a report reading the raw links
        // sees a summary at one end, cannot place it, and drops the handover.
        let (mut project, ids) = plan(&[("Phase", 0), ("X", 480), ("Y", 480)]);
        project.tasks[1].outline_level = 1;
        join(&mut project, ids[0], ids[2], LinkType::FS, 0);
        crate::schedule(&mut project).expect("a link on a phase schedules");

        assert!(project.is_summary(0), "Phase has to be a summary for this to mean anything");
        assert_eq!(names(&project, &critical_path(&project)), ["X", "Y"]);
    }

    #[test]
    fn every_chain_that_reaches_the_finish_is_a_critical_path() {
        // Two branches finishing on the same day are both critical and
        // Project paints all four bars red. Returning one chain silently
        // loses half the tasks a delay would travel along.
        let (mut project, ids) = plan(&[("A1", 960), ("A2", 1440), ("B1", 480), ("B2", 1920)]);
        join(&mut project, ids[0], ids[1], LinkType::FS, 0);
        join(&mut project, ids[2], ids[3], LinkType::FS, 0);
        crate::schedule(&mut project).expect("two branches schedule");

        assert!(
            project.tasks.iter().all(|t| t.scheduled.critical),
            "all four have zero float, which is what makes this the case it is"
        );
        assert_eq!(
            project.tasks[1].scheduled.finish, project.tasks[3].scheduled.finish,
            "both branches finish together"
        );

        let chains = critical_paths(&project);
        assert_eq!(chains.len(), 2, "one chain per branch");
        assert!(chains.iter().all(|chain| chain.ends_at_project_finish));
        assert_eq!(names(&project, &chains[0].steps), ["A1", "A2"]);
        assert_eq!(names(&project, &chains[1].steps), ["B1", "B2"]);
    }

    #[test]
    fn the_same_plan_reports_the_same_path_every_run() {
        // The tail used to be whichever row a HashMap handed back first, so an
        // exact tie between two branches showed a different chain from one run
        // to the next with nothing about the plan having changed.
        let (mut project, ids) = plan(&[("A1", 960), ("A2", 1440), ("B1", 480), ("B2", 1920)]);
        join(&mut project, ids[0], ids[1], LinkType::FS, 0);
        join(&mut project, ids[2], ids[3], LinkType::FS, 0);
        crate::schedule(&mut project).expect("two tied branches schedule");

        let first = critical_paths(&project);
        for _ in 0..25 {
            assert_eq!(critical_paths(&project), first, "the answer has to be the plan's, not the hasher's");
            assert_eq!(critical_path(&project), first[0].steps);
        }
    }

    #[test]
    fn the_path_ends_where_the_project_does() {
        // A deadline gives a run of tasks zero slack without it going anywhere
        // near the finish date. Picking the chain with the most duration on it
        // then reports that run, and the planner reads a critical path that
        // stops a fortnight before the plan does.
        let (mut project, ids) = plan(&[("S", 480), ("T", 480), ("U", 2400), ("V", 2400)]);
        join(&mut project, ids[0], ids[1], LinkType::FS, 20 * crate::MINUTES_PER_DAY);
        join(&mut project, ids[2], ids[3], LinkType::FS, 0);
        crate::schedule(&mut project).expect("schedules once for the dates");

        // Hold the second run to the date it already meets, which is what
        // takes its slack away without moving anything.
        project.tasks[3].deadline = Some(project.tasks[3].scheduled.finish);
        crate::schedule(&mut project).expect("schedules again with the deadline");

        assert!(
            project.tasks.iter().all(|t| t.scheduled.critical),
            "both runs are critical, one by the finish date and one by the deadline"
        );
        assert!(
            project.tasks[3].scheduled.finish < project.tasks[1].scheduled.finish,
            "the deadline run carries more work but ends first, which is the trap"
        );

        let chains = critical_paths(&project);
        assert_eq!(names(&project, &chains[0].steps), ["S", "T"], "the finish comes first");
        assert!(chains[0].ends_at_project_finish);
        assert_eq!(names(&project, &chains[1].steps), ["U", "V"], "the deadline run is still reported");
        assert!(!chains[1].ends_at_project_finish);
        assert_eq!(names(&project, &critical_path(&project)), ["S", "T"]);
    }

    #[test]
    fn waiting_time_counts_towards_how_long_the_path_runs() {
        // A day of work, a fortnight of waiting, another day of work. Adding
        // the durations up calls that two days; the plan runs from the fifth
        // of January to the twentieth.
        let (mut project, ids) = plan(&[("A", 480), ("B", 480)]);
        join(&mut project, ids[0], ids[1], LinkType::FS, 10 * crate::MINUTES_PER_DAY);
        crate::schedule(&mut project).expect("a lagged pair schedules");

        let path = critical_path(&project);
        assert_eq!(names(&project, &path), ["A", "B"]);
        assert_eq!(path[1].lag_minutes, 10 * crate::MINUTES_PER_DAY, "the lag is on the step");
        assert_eq!(
            critical_path_duration_minutes(&project, &path),
            2 * crate::MINUTES_PER_DAY,
            "two days of work, which is all the durations know about"
        );
        assert_eq!(
            critical_path_span_minutes(&project, &path),
            12 * crate::MINUTES_PER_DAY,
            "twelve working days from the fifth to the twentieth of January"
        );
        assert_ne!(
            critical_path_duration_minutes(&project, &path),
            critical_path_span_minutes(&project, &path),
            "the length a report shows is the time it runs for, not the work in it"
        );
    }

    #[test]
    fn a_chain_bridged_over_a_switched_off_task_reads_as_one_run() {
        // A switched off task takes no part in the schedule, and the network
        // is joined across it so the work either side still lines up. The
        // path has to read the same way: a gap where the row used to be is
        // the chain broken in half, not a shorter chain.
        // Q is kept short so its own phantom span cannot outlast the work
        // either side of it: a switched off row is still given dates, and a
        // long one takes the rest of the plan off the critical path.
        let (mut project, ids) = plan(&[("P", 960), ("Q", 480), ("R", 480)]);
        join(&mut project, ids[0], ids[1], LinkType::FS, 0);
        join(&mut project, ids[1], ids[2], LinkType::FS, 0);
        project.tasks[1].active = false;
        crate::schedule(&mut project).expect("schedules with one row switched off");

        assert_eq!(
            project.tasks[2].scheduled.start,
            project.calendar.next_working_instant(project.tasks[0].scheduled.finish),
            "R follows P directly, since the switched off row contributes nothing"
        );
        assert_eq!(names(&project, &critical_path(&project)), ["P", "R"]);
    }

    #[test]
    fn total_slack_is_the_smaller_of_the_start_and_finish_slips() {
        // Microsoft's total slack is the lesser of (late finish - finish) and
        // (late start - start). The two agree for as long as a task's late
        // dates sit exactly one duration apart, which they do on a single
        // calendar, so what separates the formulas is a late start pulled in
        // on its own: a second calendar or a start driven link does that, and
        // reading the finish alone then hands the task slack it has not got.
        let (mut project, _) = plan(&[("Short", 480), ("Long", 960)]);
        crate::schedule(&mut project).expect("two parallel tasks schedule");
        assert_eq!(
            project.tasks[0].scheduled.total_slack_minutes, 480,
            "the shorter one has a day of slack to begin with"
        );

        let graph = build_graph(&project).expect("no loop to report");
        let calendars = EffectiveCalendars::build(&project);
        project.tasks[0].scheduled.late_start = project.tasks[0].scheduled.start;
        compute_slack(&mut project, &graph, &calendars);

        assert_eq!(
            project.tasks[0].scheduled.total_slack_minutes, 0,
            "it cannot start any later, so it has no slack whatever its finish says"
        );
        assert!(project.tasks[0].scheduled.critical, "and Project calls that critical");
    }
}

// ------------------------------------------------------------ updating

/// What an update run should do to the plan.
///
/// The two halves of Project's Update Project dialog. They answer different
/// questions: the first says "assume everything went to plan up to here", the
/// second says "nothing more happened before here, move it".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Update {
    /// Mark work complete as though the plan had been followed exactly up to
    /// this date. A task finished before it becomes fully complete; one
    /// straddling it becomes part complete in proportion to the working time
    /// that has passed.
    CompleteThrough(NaiveDateTime),
    /// Move work that has not started to begin after this date, for when a
    /// plan has been left alone and its early tasks are now in the past.
    RescheduleAfter(NaiveDateTime),
}

/// Which tasks an update applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateScope {
    EntireProject,
    /// Only these rows, for updating one branch at a time.
    Selected,
}

/// Apply an update, returning how many tasks it changed.
///
/// Summary rows are skipped throughout: their progress is their children's, so
/// setting it directly would be overwritten by the next reschedule anyway.
pub fn update_project(
    project: &mut Project,
    update: Update,
    scope: UpdateScope,
    selected: &[usize],
) -> usize {
    // Progress is a share of working time, so it has to be measured in the time
    // each task is actually worked in rather than the project's.
    let calendars = EffectiveCalendars::build(project);
    let mut changed = 0;

    let rows: Vec<usize> = (0..project.tasks.len())
        .filter(|index| !project.is_summary(*index) && project.tasks[*index].active)
        .filter(|index| match scope {
            UpdateScope::EntireProject => true,
            UpdateScope::Selected => selected.contains(index),
        })
        .collect();

    for index in rows {
        match update {
            Update::CompleteThrough(through) => {
                let task = &project.tasks[index];
                let percent = if task.scheduled.finish <= through {
                    100
                } else if task.scheduled.start >= through {
                    // Not started by this date, so nothing to report.
                    continue;
                } else {
                    // Part done, in proportion to the working time elapsed
                    // rather than the wall clock, so a weekend does not count
                    // as progress.
                    let calendar = calendars.for_row(index);
                    let done = calendar.work_minutes_between(task.scheduled.start, through);
                    let total = calendar
                        .work_minutes_between(task.scheduled.start, task.scheduled.finish)
                        .max(1);
                    ((done * 100 / total).clamp(0, 100)) as u8
                };

                if project.tasks[index].percent_complete != percent {
                    project.tasks[index].percent_complete = percent;
                    changed += 1;
                }
            }
            Update::RescheduleAfter(after) => {
                let task = &project.tasks[index];
                // Only work that has not started. Something already under way
                // is not moved, because its start actually happened.
                if task.percent_complete > 0 || task.scheduled.start >= after {
                    continue;
                }
                let task = &mut project.tasks[index];
                task.constraint = ConstraintType::StartNoEarlierThan;
                task.constraint_date = Some(after);
                changed += 1;
            }
        }
    }

    changed
}

#[cfg(test)]
mod update_tests {
    use super::*;
    use crate::model::Task;
    use chrono::NaiveDate;

    fn at(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, 0, 0)
            .unwrap()
    }

    /// Three one-day tasks in a row from Monday.
    fn plan() -> Project {
        let mut project = Project::blank(at(2026, 1, 5, 8));
        project.tasks.clear();
        let mut previous = None;
        for name in ["One", "Two", "Three"] {
            let id = project.allocate_task_id();
            project.tasks.push(Task::new(id, name, 480));
            if let Some(from) = previous {
                project.links.push(Link {
                    predecessor: from,
                    successor: id,
                    kind: crate::model::LinkType::FS,
                    lag_minutes: 0,
                    ..Default::default()
                });
            }
            previous = Some(id);
        }
        crate::schedule(&mut project).unwrap();
        project
    }

    #[test]
    fn work_finished_before_the_date_is_marked_complete() {
        let mut project = plan();
        let changed = update_project(
            &mut project,
            Update::CompleteThrough(at(2026, 1, 6, 17)),
            UpdateScope::EntireProject,
            &[],
        );
        assert!(changed >= 2);
        assert_eq!(project.tasks[0].percent_complete, 100);
        assert_eq!(project.tasks[1].percent_complete, 100);
    }

    #[test]
    fn work_not_yet_started_is_left_alone() {
        let mut project = plan();
        update_project(
            &mut project,
            Update::CompleteThrough(at(2026, 1, 5, 17)),
            UpdateScope::EntireProject,
            &[],
        );
        assert_eq!(project.tasks[2].percent_complete, 0, "it has not begun");
    }

    #[test]
    fn a_task_straddling_the_date_is_part_complete() {
        let mut project = plan();
        project.tasks[0].duration_minutes = 960;
        crate::schedule(&mut project).unwrap();

        // Half a two day task.
        update_project(
            &mut project,
            Update::CompleteThrough(at(2026, 1, 5, 17)),
            UpdateScope::EntireProject,
            &[],
        );
        let percent = project.tasks[0].percent_complete;
        assert!((40..=60).contains(&percent), "got {percent}");
    }

    #[test]
    fn progress_counts_working_time_not_the_wall_clock() {
        // A weekend passing is not work getting done.
        let mut project = Project::blank(at(2026, 1, 9, 8));
        project.tasks.clear();
        let id = project.allocate_task_id();
        project.tasks.push(Task::new(id, "Over the weekend", 960));
        crate::schedule(&mut project).unwrap();

        // Friday start, measured to Monday morning: one working day has passed.
        update_project(
            &mut project,
            Update::CompleteThrough(at(2026, 1, 12, 8)),
            UpdateScope::EntireProject,
            &[],
        );
        let percent = project.tasks[0].percent_complete;
        assert!((40..=60).contains(&percent), "two days of weekend counted, got {percent}");
    }

    #[test]
    fn rescheduling_moves_only_work_that_never_started() {
        let mut project = plan();
        project.tasks[0].percent_complete = 50;

        let after = at(2026, 2, 2, 8);
        update_project(
            &mut project,
            Update::RescheduleAfter(after),
            UpdateScope::EntireProject,
            &[],
        );
        crate::schedule(&mut project).unwrap();

        assert!(
            project.tasks[0].scheduled.start < after,
            "work already under way is not moved"
        );
        assert!(project.tasks[1].scheduled.start >= after);
    }

    #[test]
    fn an_update_can_be_limited_to_the_rows_chosen() {
        let mut project = plan();
        update_project(
            &mut project,
            Update::CompleteThrough(at(2026, 1, 8, 17)),
            UpdateScope::Selected,
            &[1],
        );
        assert_eq!(project.tasks[0].percent_complete, 0, "not selected");
        assert_eq!(project.tasks[1].percent_complete, 100);
    }

    #[test]
    fn summary_rows_are_left_to_their_children() {
        let mut project = plan();
        project.tasks[0].outline_level = 0;
        project.tasks[1].outline_level = 1;
        crate::schedule(&mut project).unwrap();

        update_project(
            &mut project,
            Update::CompleteThrough(at(2026, 2, 1, 17)),
            UpdateScope::EntireProject,
            &[],
        );
        assert!(project.is_summary(0));
        assert_eq!(
            project.tasks[0].percent_complete, 0,
            "setting it directly would be overwritten by the next reschedule"
        );
    }
}


#[cfg(test)]
mod parity_tests {
    //! Reference cases worked by hand in Microsoft Project on its Standard
    //! calendar (Monday to Friday, 08:00 to 12:00 and 13:00 to 17:00).

    use super::*;
    use crate::model::Task;
    use crate::parity::TaskSegment;
    use crate::MINUTES_PER_DAY;
    use chrono::NaiveDate;

    fn at(d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 1, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    /// Tasks of the given lengths in days, starting Monday 5 January, joined
    /// finish to start in a chain when `chained`.
    fn plan(start: NaiveDateTime, days: &[i64], chained: bool) -> Project {
        let mut project = Project::blank(start);
        let mut previous = None;
        for (n, &length) in days.iter().enumerate() {
            let id = project.allocate_task_id();
            project.tasks.push(Task::new(id, format!("T{}", n + 1), length * MINUTES_PER_DAY));
            if chained && let Some(from) = previous {
                project.links.push(Link::finish_to_start(from, id));
            }
            previous = Some(id);
        }
        project
    }

    #[test]
    fn a_started_task_holds_its_actual_start_against_its_links() {
        let mut project = plan(at(5, 8), &[2, 2], true);
        // Started Friday though its predecessor finishes Tuesday, and started
        // whatever the link says: Project pins it to what happened.
        project.tasks[1].actual_start = Some(at(9, 8));
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(9, 8));
        assert_eq!(project.tasks[1].scheduled.finish, at(12, 17));

        project.tasks[1].actual_start = Some(at(5, 8));
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(5, 8), "even before its predecessor");
        assert_eq!(project.tasks[1].scheduled.finish, at(6, 17));
    }

    #[test]
    fn remaining_work_follows_on_unless_told_to_wait_for_the_status_date() {
        let mut project = plan(at(5, 8), &[2], false);
        project.tasks[0].actual_start = Some(at(5, 8));
        project.tasks[0].percent_complete = 50;
        project.status_date = Some(at(7, 17));
        schedule(&mut project).unwrap();
        // Project's default: one day done Monday, the other straight after.
        assert_eq!(project.tasks[0].scheduled.finish, at(6, 17));
        assert_eq!(task_pieces(&project, 0).len(), 1);

        // "Move start of remaining parts before status date forward": the
        // remainder resumes Thursday morning and the bar splits.
        project.move_remaining_to_status_date = true;
        schedule(&mut project).unwrap();
        assert_eq!(task_pieces(&project, 0), vec![(at(5, 8), at(5, 17)), (at(8, 8), at(8, 17))]);
        assert_eq!(project.tasks[0].scheduled.duration_minutes, 2 * MINUTES_PER_DAY);

        // Remaining duration typed over re-estimates the rest.
        project.move_remaining_to_status_date = false;
        project.tasks[0].remaining_duration_minutes = Some(3 * MINUTES_PER_DAY);
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[0].scheduled.finish, at(8, 17));
        assert_eq!(project.tasks[0].scheduled.duration_minutes, 4 * MINUTES_PER_DAY);
    }

    #[test]
    fn a_finished_task_is_pinned_to_its_actual_dates() {
        let mut project = plan(at(5, 8), &[2, 1], true);
        project.tasks[0].actual_start = Some(at(5, 8));
        project.tasks[0].actual_finish = Some(at(7, 17));
        project.tasks[0].percent_complete = 100;
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[0].scheduled.finish, at(7, 17));
        assert_eq!(project.tasks[0].scheduled.duration_minutes, 3 * MINUTES_PER_DAY);
        assert!(!project.tasks[0].scheduled.critical, "history cannot slip");
        assert_eq!(project.tasks[1].scheduled.start, at(8, 8));
    }

    #[test]
    fn a_percentage_lag_is_a_share_of_the_predecessor() {
        // A runs Monday to Thursday. FS+50% waits two of its four days.
        let mut project = plan(at(5, 8), &[4, 2], true);
        project.links[0].lag_format = LagFormat::PercentOfPredecessor;
        project.links[0].lag_minutes = 50;
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(13, 8));

        project.links[0].kind = LinkType::SS;
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(7, 8), "SS+50%: Wednesday");
        assert!(project.tasks[0].scheduled.critical && project.tasks[1].scheduled.critical);
    }

    #[test]
    fn an_elapsed_lag_runs_through_the_weekend() {
        // A is Friday 9 January. FS+2ed ends Sunday 17:00, so B starts Monday;
        // FS+2d would have waited until Wednesday.
        let mut project = plan(at(9, 8), &[1, 1], true);
        project.links[0].lag_minutes = 2 * 24 * 60;
        project.links[0].lag_format = LagFormat::Elapsed;
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(12, 8));
        assert!(project.tasks[0].scheduled.critical, "the backward pass reads the lag the same way");

        project.links[0].lag_minutes = 2 * MINUTES_PER_DAY;
        project.links[0].lag_format = LagFormat::Working;
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(14, 8));
    }

    #[test]
    fn an_elapsed_duration_runs_on_the_wall_clock() {
        // 3ed from Friday 08:00 ends Monday 08:00.
        let mut project = plan(at(9, 8), &[0], false);
        project.tasks[0].duration_minutes = 3 * 24 * 60;
        project.tasks[0].elapsed_duration = true;
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[0].scheduled.start, at(9, 8));
        assert_eq!(project.tasks[0].scheduled.finish, at(12, 8));
    }

    #[test]
    fn a_split_task_stops_and_resumes_and_moves_as_one() {
        // Four days of work, split after two with a one-day gap: Monday and
        // Tuesday, idle Wednesday, Thursday and Friday.
        let mut project = plan(at(5, 8), &[4, 1], true);
        project.tasks[0].segments = vec![
            TaskSegment { gap_before_minutes: 0, duration_minutes: 2 * MINUTES_PER_DAY },
            TaskSegment { gap_before_minutes: MINUTES_PER_DAY, duration_minutes: 2 * MINUTES_PER_DAY },
        ];
        schedule(&mut project).unwrap();
        assert_eq!(task_pieces(&project, 0), vec![(at(5, 8), at(6, 17)), (at(8, 8), at(9, 17))]);
        assert_eq!(project.tasks[0].scheduled.duration_minutes, 4 * MINUTES_PER_DAY);
        assert_eq!(project.tasks[1].scheduled.start, at(12, 8));
        assert!(project.tasks[0].scheduled.critical, "the gap is not slack");

        // A start constraint moves both pieces together.
        project.tasks[0].constraint = ConstraintType::StartNoEarlierThan;
        project.tasks[0].constraint_date = Some(at(6, 8));
        schedule(&mut project).unwrap();
        assert_eq!(task_pieces(&project, 0), vec![(at(6, 8), at(7, 17)), (at(9, 8), at(12, 17))]);
    }

    #[test]
    fn a_rate_rise_mid_task_reaches_the_scheduled_cost() {
        // MSP reference: 4 days from Monday at 100%, $10/h on rate table A
        // until Wednesday and $20/h from then. Monday and Tuesday cost $160,
        // Wednesday and Thursday $320.
        use crate::model::{Assignment, Resource};
        use crate::parity::RateEntry;
        let mut project = plan(at(5, 8), &[4], false);
        let mut ann = Resource::new(1, "Ann").with_rate(10.0);
        let row = |from, rate| RateEntry {
            effective_from: from,
            standard_rate: rate,
            overtime_rate: 0.0,
            cost_per_use: 0.0,
        };
        project.resources.push(ann.clone());
        project.tasks[0].assignments.push(Assignment::new(1, 1.0));
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[0].scheduled.cost, 320.0, "a flat rate is priced as ever");

        ann.rate_tables[0] = vec![row(None, 10.0), row(Some(at(7, 0)), 20.0)];
        project.resources[0] = ann;
        schedule(&mut project).unwrap();
        assert!((project.tasks[0].scheduled.cost - 480.0).abs() < 1e-6);
        assert_eq!(project.tasks[0].scheduled.work_minutes, 4 * MINUTES_PER_DAY);
    }

    #[test]
    fn rescheduling_after_a_change_matches_a_fresh_schedule() {
        // A phase of two chained tasks beside a three-day task. Shrinking the
        // phase must leave the plan exactly as scheduling it from cold does,
        // not stretched by the summary's finish from the run before.
        let build = |first: i64| {
            let mut project = plan(at(5, 8), &[0, first, 2, 3], false);
            project.tasks[1].outline_level = 1;
            project.tasks[2].outline_level = 1;
            let (a, b) = (project.tasks[1].id, project.tasks[2].id);
            project.links.push(Link::finish_to_start(a, b));
            project
        };
        let mut rescheduled = build(8);
        schedule(&mut rescheduled).unwrap();
        rescheduled.tasks[1].duration_minutes = MINUTES_PER_DAY;
        schedule(&mut rescheduled).unwrap();

        let mut fresh = build(1);
        schedule(&mut fresh).unwrap();
        let view = |project: &Project| -> Vec<_> {
            project.tasks.iter().map(|t| t.scheduled).collect()
        };
        assert_eq!(view(&rescheduled), view(&fresh));
        assert!(fresh.tasks[3].scheduled.critical, "the three-day task now drives the finish");
        assert_eq!(rescheduled.finish_date, fresh.finish_date);

        // And a run with nothing changed changes nothing.
        let before = view(&rescheduled);
        schedule(&mut rescheduled).unwrap();
        assert_eq!(view(&rescheduled), before);
    }

    #[test]
    fn near_critical_is_a_band_above_the_critical_threshold() {
        // Three unlinked tasks of 10, 7 and 2 days: slack 0, 3 and 8 days
        // against the default five-day band.
        let mut project = plan(at(5, 8), &[10, 7, 2], false);
        schedule(&mut project).unwrap();
        let flags: Vec<_> = project
            .tasks
            .iter()
            .map(|t| (t.scheduled.critical, t.scheduled.near_critical))
            .collect();
        assert_eq!(flags, [(true, false), (false, true), (false, false)]);

        project.near_critical_slack_minutes = 10 * MINUTES_PER_DAY;
        schedule(&mut project).unwrap();
        assert!(project.tasks[2].scheduled.near_critical);
    }
}

// ---- project options outside the passes -----------------------------------

/// Reschedule the way the plan's Calculation options say: the passes, then
/// with "Level resources automatically" on, a leveling run whenever the
/// result leaves somebody overallocated, as Project's Automatic leveling does
/// after each change. Manual calculation is the caller's to honour, since it
/// is about when this is called rather than what it does.
pub fn calculate(
    project: &mut Project,
    leveling: &crate::leveling::LevelingOptions,
) -> Result<ScheduleReport, ScheduleError> {
    let report = schedule(project)?;
    if !project.options.automatic_leveling || report.overallocations.is_empty() {
        return Ok(report);
    }
    crate::leveling::level(project, leveling);
    schedule(project)
}

/// Give a task just created what the plan's options say a new task starts
/// with: task type, effort driven, fixed cost accrual and earned value
/// method. Every default is what `Task::new` already does, so a plan that
/// never set them creates the same tasks as before.
///
/// Takes the options rather than the plan so it can be called on a task the
/// plan already holds.
pub fn apply_new_task_defaults(options: &crate::parity::ProjectOptions, task: &mut Task) {
    task.task_type = options.default_task_type;
    task.effort_driven = options.new_tasks_effort_driven;
    task.fixed_cost_accrual = options.default_fixed_cost_accrual;
    task.earned_value_method = options.default_earned_value_method;
}

/// Options > Schedule, "Auto scheduled tasks scheduled on: Current Date": a
/// new automatically scheduled task is held to start no earlier than
/// `current`, unless it already carries a constraint of its own.
pub fn apply_new_task_start(options: &crate::parity::ProjectOptions, current: NaiveDateTime, task: &mut Task) {
    if !options.new_tasks_on_current_date || task.mode != crate::model::TaskMode::Auto {
        return;
    }
    if task.constraint == ConstraintType::AsSoonAsPossible {
        task.constraint = ConstraintType::StartNoEarlierThan;
        task.constraint_date = Some(current);
    }
}

/// The first working moment at or after `at` on the calendar task `row`
/// works to.
pub fn next_working_moment(project: &Project, row: usize, at: NaiveDateTime) -> NaiveDateTime {
    crate::effective::effective_calendar(project, row).next_working_instant(at)
}

/// Options > Calculation, "Updating task status updates resource status":
/// the task's % Complete spread over its assignments as actual work, each
/// its share of the task's work.
pub fn spread_status_to_assignments(task: &mut Task) {
    let total = task.scheduled.work_minutes.max(0);
    let units: f64 = task.assignments.iter().map(|a| a.units.max(0.0)).sum();
    let percent = i64::from(task.percent_complete.min(100));
    for assignment in &mut task.assignments {
        let work = assignment.work_minutes.unwrap_or_else(|| {
            if units > 0.0 { (total as f64 * assignment.units.max(0.0) / units).round() as i64 } else { 0 }
        });
        assignment.actual_work_minutes = work * percent / 100;
    }
}

/// Project Information's Finish date, for a plan scheduled from its finish:
/// the plan is set to end on `finish` and its start becomes whatever that
/// requires, as Project computes Start date in that mode.
///
/// The forward pass still runs from `start_date`, so the start is first
/// moved far enough back that the whole plan fits before `finish` (every
/// task is then pinned to its late dates), and afterwards set to the
/// earliest scheduled start so the next calculation lands on the same dates.
pub fn set_project_finish(project: &mut Project, finish: NaiveDateTime) -> Result<ScheduleReport, ScheduleError> {
    project.schedule_from = ScheduleFrom::ProjectFinishDate;
    let work: i64 = project.tasks.iter().map(|t| t.duration_minutes.max(0)).sum();
    let lags: i64 = project.links.iter().map(|l| l.lag_minutes.max(0)).sum();
    let mut days = (work + lags) / crate::MINUTES_PER_DAY * 2 + 60;
    let mut report = None;
    for _ in 0..6 {
        project.finish_date = finish;
        project.start_date = finish - chrono::Duration::days(days);
        let done = schedule(project)?;
        let fits = done.finish <= finish;
        report = Some(done);
        if fits {
            break;
        }
        days *= 2;
    }
    let start = report.as_ref().map_or(project.start_date, |r| r.start);
    project.start_date = start;
    project.finish_date = finish;
    schedule(project)
}

/// Task > Respect Links: move each manually scheduled task in `rows` to the
/// start its links allow, as Project does. The task stays manually
/// scheduled and its constraint is left alone; an auto scheduled task
/// already follows its links, so it is not touched. Returns how many tasks
/// moved.
pub fn respect_links(project: &mut Project, rows: &[usize]) -> usize {
    let manual: Vec<usize> = rows
        .iter()
        .copied()
        .filter(|&row| project.tasks.get(row).is_some_and(|t| t.mode == TaskMode::Manual))
        .collect();
    if manual.is_empty() {
        return 0;
    }
    // Where the links would put each task, found by scheduling a copy in
    // which those tasks are auto scheduled with nothing else holding them.
    let mut trial = project.clone();
    for &row in &manual {
        let task = &mut trial.tasks[row];
        task.mode = TaskMode::Auto;
        task.constraint = ConstraintType::AsSoonAsPossible;
        task.constraint_date = None;
        task.manual_start = None;
    }
    if schedule(&mut trial).is_err() {
        return 0;
    }
    let mut moved = 0;
    for &row in &manual {
        let wanted = trial.tasks[row].scheduled.start;
        let task = &mut project.tasks[row];
        if task.manual_start != Some(wanted) {
            task.manual_start = Some(wanted);
            moved += 1;
        }
    }
    moved
}

/// Give a resource just created the plan's default standard and overtime
/// rates, Project's Advanced options for new resources.
pub fn apply_new_resource_defaults(options: &crate::parity::ProjectOptions, resource: &mut crate::model::Resource) {
    resource.standard_rate = options.default_standard_rate;
    resource.overtime_rate = options.default_overtime_rate;
}

/// The plain finish-to-start link from `predecessor` to `successor`, if
/// there is one. Autolink only ever works on these: Project leaves any other
/// kind of link alone.
fn plain_link(project: &Project, predecessor: TaskId, successor: TaskId) -> Option<usize> {
    project
        .links
        .iter()
        .position(|l| l.predecessor == predecessor && l.successor == successor && l.kind == LinkType::FS)
}

/// The rows either side of `row` that autolink reads: the nearest neighbours
/// at the same outline level, provided neither is a summary.
fn chain_neighbours(project: &Project, row: usize) -> Option<(usize, usize)> {
    let level = project.tasks.get(row)?.outline_level;
    let above = row.checked_sub(1)?;
    let below = row + 1;
    let fits = |i: usize| {
        project.tasks.get(i).is_some_and(|t| t.outline_level == level) && !project.is_summary(i)
    };
    (fits(above) && fits(below)).then_some((above, below))
}

/// Project's "Autolink inserted or moved tasks", for a row just put at
/// `row`: when the rows above and below were joined by a finish-to-start
/// link, the new row is linked in between them, and the link it splits
/// carries on from the new row to the one below, lag included.
///
/// Does nothing with the option off, or when the new row is a summary or
/// already linked, and reports whether it linked anything.
pub fn autolink_into_chain(project: &mut Project, row: usize) -> bool {
    if !project.options.autolink || project.is_summary(row) {
        return false;
    }
    let Some((above, below)) = chain_neighbours(project, row) else {
        return false;
    };
    let (new, before, after) = (project.tasks[row].id, project.tasks[above].id, project.tasks[below].id);
    if project.links.iter().any(|l| l.predecessor == new || l.successor == new) {
        return false;
    }
    let Some(split) = plain_link(project, before, after) else {
        return false;
    };
    project.links[split].predecessor = new;
    project.links.push(Link::finish_to_start(before, new));
    true
}

/// The other half of autolink, for a row about to be deleted or moved out
/// of a chain: when it is the middle of a finish-to-start run, linked from
/// the row above and on to the row below and to nothing else, its two links
/// become one from the row above to the row below, so the chain closes up
/// behind it. The outgoing link's lag is kept.
pub fn autolink_out_of_chain(project: &mut Project, row: usize) -> bool {
    if !project.options.autolink || project.is_summary(row) {
        return false;
    }
    let Some((above, below)) = chain_neighbours(project, row) else {
        return false;
    };
    let (gone, before, after) = (project.tasks[row].id, project.tasks[above].id, project.tasks[below].id);
    let touching = project
        .links
        .iter()
        .filter(|l| l.predecessor == gone || l.successor == gone)
        .count();
    let (Some(inward), Some(onward)) = (plain_link(project, before, gone), plain_link(project, gone, after)) else {
        return false;
    };
    if touching != 2 {
        return false;
    }
    let mut joined = project.links[onward];
    joined.predecessor = before;
    project.links.remove(inward.max(onward));
    project.links.remove(inward.min(onward));
    if !project.link_exists(before, after) {
        project.links.push(joined);
    }
    true
}

#[cfg(test)]
mod option_tests {
    //! Project's Schedule and Calculation options, against cases worked by
    //! hand on the Standard calendar from Monday 5 January 2026.
    use super::*;
    use crate::calendar::{CalendarException, DayShifts};
    use crate::model::{Assignment, Resource, Task};
    use crate::parity::{ExceptionRecurrence, RecurrenceEnd, RecurrencePattern};
    use crate::MINUTES_PER_DAY;
    use chrono::NaiveDate;

    fn at(d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 1, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    fn plan(days: &[i64], chained: bool) -> Project {
        let mut project = Project::blank(at(5, 8));
        let mut previous = None;
        for (n, &length) in days.iter().enumerate() {
            let id = project.allocate_task_id();
            project.tasks.push(Task::new(id, format!("T{}", n + 1), length * MINUTES_PER_DAY));
            if chained && let Some(from) = previous {
                project.links.push(Link::finish_to_start(from, id));
            }
            previous = Some(id);
        }
        project
    }

    #[test]
    fn a_must_start_on_gives_way_to_its_link_when_constraints_are_not_honored() {
        let mut project = plan(&[2, 2], true);
        project.tasks[1].constraint = ConstraintType::MustStartOn;
        project.tasks[1].constraint_date = Some(at(6, 8));
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(6, 8), "honored: the date wins");

        project.options.honor_constraints = false;
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(7, 8), "the link wins");
        assert!(
            project.tasks[1].scheduled.total_slack_minutes < 0,
            "the missed date shows as negative slack"
        );

        // A date later than the link still holds the task to it.
        project.tasks[1].constraint_date = Some(at(9, 8));
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(9, 8));
    }

    #[test]
    fn a_start_no_later_than_holds_the_task_back_only_when_honored() {
        let mut project = plan(&[2, 2], true);
        project.tasks[1].constraint = ConstraintType::StartNoLaterThan;
        project.tasks[1].constraint_date = Some(at(6, 8));
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(6, 8), "honored: the date wins over the link");

        project.options.honor_constraints = false;
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(7, 8), "the link wins");
        assert!(project.tasks[1].scheduled.total_slack_minutes < 0);

        // A date after the link's has nothing to hold back.
        project.options.honor_constraints = true;
        project.tasks[1].constraint_date = Some(at(9, 8));
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(7, 8));
        assert!(project.tasks[1].scheduled.total_slack_minutes >= 0);
    }

    #[test]
    fn a_finish_no_later_than_holds_the_task_back_only_when_honored() {
        let mut project = plan(&[2, 2], true);
        project.tasks[1].constraint = ConstraintType::FinishNoLaterThan;
        project.tasks[1].constraint_date = Some(at(7, 17));
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.finish, at(7, 17));
        assert_eq!(project.tasks[1].scheduled.start, at(6, 8));

        project.options.honor_constraints = false;
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.finish, at(8, 17));
        assert!(project.tasks[1].scheduled.total_slack_minutes < 0);
    }

    #[test]
    fn respect_links_moves_a_manual_task_and_keeps_it_manual() {
        let mut project = plan(&[2, 2], true);
        project.tasks[1].mode = TaskMode::Manual;
        project.tasks[1].manual_start = Some(at(5, 8));
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(5, 8), "sits where it was put");

        assert_eq!(respect_links(&mut project, &[0, 1]), 1, "only the manual task moves");
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].mode, TaskMode::Manual);
        assert_eq!(project.tasks[1].scheduled.start, at(7, 8));
        assert_eq!(respect_links(&mut project, &[1]), 0, "already there");
    }

    #[test]
    fn as_late_as_possible_finishes_with_the_plan() {
        let mut project = plan(&[2, 4], false);
        project.tasks[0].constraint = ConstraintType::AsLateAsPossible;
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[0].scheduled.start, at(7, 8));
        assert_eq!(project.tasks[0].scheduled.finish, at(8, 17));
        assert_eq!(project.tasks[1].scheduled.start, at(5, 8));
    }

    #[test]
    fn a_start_to_finish_link_ends_the_successor_where_the_predecessor_begins() {
        let mut project = plan(&[2, 1], false);
        project.tasks[0].constraint = ConstraintType::StartNoEarlierThan;
        project.tasks[0].constraint_date = Some(at(7, 8));
        let (from, to) = (project.tasks[0].id, project.tasks[1].id);
        project.links.push(Link { kind: LinkType::SF, ..Link::finish_to_start(from, to) });
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(6, 8));
        assert_eq!(project.tasks[1].scheduled.finish, at(6, 17));
    }

    #[test]
    fn a_plan_scheduled_from_its_finish_ends_on_that_date() {
        let mut project = plan(&[2, 2], true);
        project.schedule_from = ScheduleFrom::ProjectFinishDate;
        project.finish_date = at(16, 17);
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.finish, at(16, 17));
        assert_eq!(project.tasks[1].scheduled.start, at(15, 8));
        assert_eq!(project.tasks[0].scheduled.start, at(13, 8));
        assert_eq!(project.finish_date, at(16, 17));
    }

    #[test]
    fn setting_the_finish_date_works_out_the_start_and_holds_on_recalculation() {
        let mut project = plan(&[2, 2], true);
        // Earlier than the plan could end if it kept its Monday start.
        let report = set_project_finish(&mut project, at(6, 17)).unwrap();
        assert_eq!(report.finish, at(6, 17));
        assert_eq!(project.tasks[1].scheduled.finish, at(6, 17));
        assert_eq!(project.tasks[0].scheduled.start, project.start_date);
        assert!(project.start_date < at(5, 8), "the start moved back to make room");

        let again = schedule(&mut project).unwrap();
        assert_eq!(again.finish, at(6, 17));
        assert_eq!(again.start, report.start);
    }

    #[test]
    fn each_chain_has_its_own_critical_path_when_asked() {
        let mut project = plan(&[2, 4], false);
        schedule(&mut project).unwrap();
        assert!(!project.tasks[0].scheduled.critical, "two days of slack to the plan's finish");
        assert!(project.tasks[1].scheduled.critical);

        project.options.multiple_critical_paths = true;
        schedule(&mut project).unwrap();
        assert!(project.tasks[0].scheduled.critical, "the end of its own chain");
        assert_eq!(project.tasks[0].scheduled.total_slack_minutes, 0);
        assert!(project.tasks[1].scheduled.critical);
    }

    fn half_done() -> Project {
        let mut project = plan(&[2], false);
        project.tasks[0].actual_start = Some(at(5, 8));
        project.tasks[0].percent_complete = 50;
        project.status_date = Some(at(7, 17));
        project.move_remaining_to_status_date = true;
        project
    }

    #[test]
    fn an_in_progress_task_is_not_split_when_splitting_is_off() {
        let mut project = half_done();
        schedule(&mut project).unwrap();
        assert_eq!(task_pieces(&project, 0).len(), 2, "split by default");

        project.options.split_in_progress = false;
        schedule(&mut project).unwrap();
        assert_eq!(task_pieces(&project, 0), vec![(at(5, 8), at(6, 17))]);
    }

    #[test]
    fn completed_work_can_follow_remaining_work_forward_to_the_status_date() {
        let mut project = half_done();
        project.options.and_move_completed_forward = true;
        schedule(&mut project).unwrap();
        // The day done moves to Wednesday, the day left runs on Thursday.
        assert_eq!(task_pieces(&project, 0), vec![(at(7, 8), at(8, 17))]);
        assert_eq!(project.tasks[0].scheduled.start, at(7, 8));
        assert_eq!(project.tasks[0].scheduled.duration_minutes, 2 * MINUTES_PER_DAY);
    }

    fn reported_ahead() -> Project {
        // Four days from Monday, three of them reported done, but the status
        // date is only Tuesday evening.
        let mut project = plan(&[4], false);
        project.tasks[0].actual_start = Some(at(5, 8));
        project.tasks[0].percent_complete = 75;
        project.status_date = Some(at(6, 17));
        project.options.move_completed_back = true;
        project
    }

    #[test]
    fn completed_work_after_the_status_date_moves_back_to_it() {
        let mut project = reported_ahead();
        schedule(&mut project).unwrap();
        // The three days done now end on Tuesday, so they began on Friday
        // 2 January; the day left stays where it was, on Thursday.
        assert_eq!(
            task_pieces(&project, 0),
            vec![(at(2, 8), at(6, 17)), (at(8, 8), at(8, 17))]
        );

        project.options.and_move_remaining_back = true;
        schedule(&mut project).unwrap();
        assert_eq!(task_pieces(&project, 0), vec![(at(2, 8), at(7, 17))]);
        assert_eq!(project.tasks[0].scheduled.finish, at(7, 17));
    }

    #[test]
    fn nothing_moves_with_the_options_left_off() {
        let mut project = reported_ahead();
        project.options.move_completed_back = false;
        schedule(&mut project).unwrap();
        assert_eq!(task_pieces(&project, 0), vec![(at(5, 8), at(8, 17))]);
    }

    #[test]
    fn a_recurring_day_off_is_skipped_by_the_scheduler() {
        let mut project = plan(&[3], false);
        project.calendar.exceptions.push(CalendarException {
            name: "Wednesday off".into(),
            from: NaiveDate::from_ymd_opt(2026, 1, 7).unwrap(),
            to: NaiveDate::from_ymd_opt(2026, 1, 7).unwrap(),
            shifts: DayShifts::nonworking(),
            recurrence: Some(ExceptionRecurrence {
                pattern: RecurrencePattern::Weekly { every: 1, weekdays: 1 << 2 },
                end: RecurrenceEnd::After(52),
            }),
        });
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[0].scheduled.finish, at(8, 17), "Monday, Tuesday, Thursday");
        project.tasks[0].duration_minutes = 5 * MINUTES_PER_DAY;
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[0].scheduled.finish, at(12, 17), "and the next Wednesday too");
    }

    #[test]
    fn a_resource_with_a_week_of_its_own_works_only_those_days() {
        let mut project = plan(&[4], false);
        let id = project.allocate_resource_id();
        let mut ada = Resource::new(id, "Ada");
        let mut week = vec![DayShifts::standard(); 3];
        week.extend(vec![DayShifts::nonworking(); 4]);
        ada.week = Some(week);
        project.resources.push(ada);
        project.tasks[0].assignments.push(Assignment::new(id, 1.0));
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[0].scheduled.finish, at(12, 17), "Monday to Wednesday, then Monday");
    }

    #[test]
    fn a_task_inserted_into_a_chain_is_linked_into_it() {
        let mut project = plan(&[1, 1], true);
        project.links[0].lag_minutes = 60;
        project.insert_task(1, "Inserted");
        assert!(!autolink_into_chain(&mut project, 1), "off unless the plan says so");

        project.options.autolink = true;
        assert!(autolink_into_chain(&mut project, 1));
        let (first, inserted, last) = (project.tasks[0].id, project.tasks[1].id, project.tasks[2].id);
        assert!(project.link_exists(first, inserted) && project.link_exists(inserted, last));
        assert!(!project.link_exists(first, last));
        assert_eq!(project.links.iter().find(|l| l.successor == last).unwrap().lag_minutes, 60);
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(6, 8));
        assert!(!autolink_into_chain(&mut project, 1), "already linked");
    }

    #[test]
    fn a_chain_closes_up_behind_a_task_taken_out_of_it() {
        let mut project = plan(&[1, 1, 1], true);
        project.options.autolink = true;
        assert!(autolink_out_of_chain(&mut project, 1));
        project.delete_task(1);
        let (first, last) = (project.tasks[0].id, project.tasks[1].id);
        assert!(project.link_exists(first, last));
        assert_eq!(project.links.len(), 1);
        schedule(&mut project).unwrap();
        assert_eq!(project.tasks[1].scheduled.start, at(6, 8));
    }

    #[test]
    fn a_new_task_takes_the_plans_defaults() {
        let mut project = plan(&[], false);
        let id = project.allocate_task_id();
        let mut task = Task::new(id, "New", MINUTES_PER_DAY);
        let before = task.clone();
        apply_new_task_defaults(&project.options, &mut task);
        assert_eq!(task, before, "the defaults change nothing");

        project.options.default_task_type = crate::parity::TaskType::FixedWork;
        project.options.new_tasks_effort_driven = true;
        project.options.default_fixed_cost_accrual = crate::parity::AccrueAt::Start;
        apply_new_task_defaults(&project.options, &mut task);
        assert_eq!(task.task_type, crate::parity::TaskType::FixedWork);
        assert!(task.effort_driven);
        assert_eq!(task.fixed_cost_accrual, crate::parity::AccrueAt::Start);

        project.options.default_standard_rate = 40.0;
        let mut ada = Resource::new(project.allocate_resource_id(), "Ada");
        apply_new_resource_defaults(&project.options, &mut ada);
        assert_eq!(ada.standard_rate, 40.0);
    }

    #[test]
    fn automatic_leveling_resolves_an_overallocation_as_the_plan_is_calculated() {
        let mut project = plan(&[2, 2], false);
        let id = project.allocate_resource_id();
        project.resources.push(Resource::new(id, "Ada"));
        for task in &mut project.tasks {
            task.assignments.push(Assignment::new(id, 1.0));
        }
        let options = crate::leveling::LevelingOptions::default();
        let report = calculate(&mut project, &options).unwrap();
        assert!(!report.overallocations.is_empty(), "left alone with the option off");
        assert_eq!(project.tasks[1].scheduled.start, at(5, 8));

        project.options.automatic_leveling = true;
        let report = calculate(&mut project, &options).unwrap();
        assert!(report.overallocations.is_empty());
        assert_eq!(project.tasks[1].scheduled.start, at(7, 8), "after the first task");
    }

    fn delayed(delay: i64) -> Project {
        // Two days, Ada and Bob both on it, Bob held back by `delay`, and a
        // one day task after it.
        let mut project = plan(&[2, 1], true);
        for name in ["Ada", "Bob"] {
            let id = project.allocate_resource_id();
            project.resources.push(Resource::new(id, name));
            project.tasks[0].assignments.push(Assignment::new(id, 1.0));
        }
        project.tasks[0].assignments[1].delay_minutes = delay;
        project
    }

    #[test]
    fn a_delayed_assignment_carries_its_task_finish_with_it() {
        let mut project = delayed(MINUTES_PER_DAY);
        schedule(&mut project).unwrap();
        let task = &project.tasks[0].scheduled;
        assert_eq!(task.start, at(5, 8), "the task still starts with Ada");
        assert_eq!(task.finish, at(7, 17), "Bob starts Tuesday and works two days");
        assert_eq!(task.duration_minutes, 2 * MINUTES_PER_DAY, "the work is unchanged");
        assert_eq!(task.work_minutes, 4 * MINUTES_PER_DAY);
        assert_eq!(project.tasks[1].scheduled.start, at(8, 8), "the successor waits for Bob");
        assert!(project.tasks[0].scheduled.critical);
        assert_eq!(task_pieces(&project, 0), vec![(at(5, 8), at(7, 17))]);
    }

    #[test]
    fn a_delay_is_counted_on_the_resources_own_calendar() {
        let mut project = delayed(MINUTES_PER_DAY);
        // Bob does not work Mondays, so his day of delay is Tuesday and he
        // starts Wednesday.
        let mut week = vec![DayShifts::standard(); 5];
        week[0] = DayShifts::nonworking();
        week.extend(vec![DayShifts::nonworking(); 2]);
        project.resources[1].week = Some(week);
        project.tasks[0].assignments.pop();
        let ada_only = {
            let mut p = project.clone();
            schedule(&mut p).unwrap();
            p.tasks[0].scheduled.finish
        };
        let bob = project.resources[1].id;
        project.tasks[0].assignments.push(Assignment { delay_minutes: MINUTES_PER_DAY, ..Assignment::new(bob, 1.0) });
        schedule(&mut project).unwrap();
        assert_eq!(ada_only, at(6, 17));
        assert_eq!(project.tasks[0].scheduled.finish, at(8, 17));
    }

    #[test]
    fn no_delay_schedules_as_before() {
        let mut with = delayed(0);
        let mut without = delayed(0);
        without.tasks[0].assignments.truncate(1);
        schedule(&mut with).unwrap();
        schedule(&mut without).unwrap();
        assert_eq!(with.tasks[0].scheduled.finish, at(6, 17));
        assert_eq!(with.tasks[1].scheduled.start, without.tasks[1].scheduled.start);
    }
}

#[cfg(test)]
mod more_option_tests {
    use super::*;
    use crate::model::{Assignment, Project, Task};

    fn start() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap()
    }

    #[test]
    fn an_inserted_project_can_have_a_critical_path_of_its_own() {
        let mut project = Project::blank(start());
        project.tasks.clear();
        let summary = project.allocate_task_id();
        let mut inserted = Task::new(summary, "Inserted plan", 0);
        inserted.subproject = Some(crate::subproject::SubprojectLink {
            tasks: Vec::new(),
            path: "other.aprj".into(),
            linked: false,
            read_only: false,
        });
        project.tasks.push(inserted);
        let short = project.allocate_task_id();
        let mut task = Task::new(short, "Short", crate::MINUTES_PER_DAY);
        task.outline_level = 1;
        project.tasks.push(task);
        let long = project.allocate_task_id();
        project.tasks.push(Task::new(long, "Long", 10 * crate::MINUTES_PER_DAY));
        schedule(&mut project).unwrap();
        assert!(!project.tasks[1].scheduled.critical, "like a summary: the master's finish leaves it slack");
        project.options.inserted_projects_like_summary = false;
        schedule(&mut project).unwrap();
        assert!(project.tasks[1].scheduled.critical, "on its own: it ends its own plan");
        assert!(project.tasks[2].scheduled.critical);
    }

    #[test]
    fn task_status_spreads_to_assignments_and_new_tasks_can_wait_for_today() {
        let mut project = Project::blank(start());
        project.tasks.clear();
        let id = project.allocate_task_id();
        let mut task = Task::new(id, "Dig", 2 * crate::MINUTES_PER_DAY);
        task.assignments.push(Assignment::new(1, 1.0));
        task.assignments.push(Assignment::new(2, 1.0));
        task.scheduled.work_minutes = 4 * crate::MINUTES_PER_DAY;
        task.percent_complete = 50;
        spread_status_to_assignments(&mut task);
        assert_eq!(task.assignments[0].actual_work_minutes, crate::MINUTES_PER_DAY);
        assert_eq!(task.assignments[1].actual_work_minutes, crate::MINUTES_PER_DAY);

        let mut fresh = Task::new(project.allocate_task_id(), "New", 480);
        let today = start() + chrono::Duration::days(9);
        apply_new_task_start(&project.options, today, &mut fresh);
        assert_eq!(fresh.constraint, ConstraintType::AsSoonAsPossible, "off by default");
        project.options.new_tasks_on_current_date = true;
        apply_new_task_start(&project.options, today, &mut fresh);
        assert_eq!((fresh.constraint, fresh.constraint_date), (ConstraintType::StartNoEarlierThan, Some(today)));
    }

    #[test]
    fn units_show_and_read_as_the_options_say() {
        let mut options = crate::parity::ProjectOptions::default();
        assert_eq!(options.units_text(1.5), "150%");
        assert_eq!(options.parse_units("50"), Some(0.5));
        options.units_as_decimal = true;
        assert_eq!(options.units_text(1.5), "1.5");
        assert_eq!(options.units_text(1.0), "1");
        assert_eq!(options.parse_units("0.5"), Some(0.5));
        assert_eq!(options.parse_units("50%"), Some(0.5), "a percent sign still means percent");
        assert_eq!(options.parse_units("-1"), None);
    }
}

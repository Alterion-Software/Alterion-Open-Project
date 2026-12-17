//! Flow metrics for work items on a board: velocity, sprint burndown and
//! burnup, cumulative flow, cycle time (the control chart) and created
//! against resolved.
//!
//! `agile` reads the plan; this reads the board. A board knows things a plan
//! does not: when each item moved between statuses and when it joined a
//! sprint. So these charts are drawn from that history instead of being
//! reconstructed from today's percentages, and they count whatever the team
//! estimates in (story points, or one per item when nobody estimates).
//!
//! ```text
//!   status moves ──┬─▶ cumulative_flow     items per status, per day
//!                  ├─▶ control_chart       In Progress ─▶ Done, in days
//!                  └─▶ created_vs_resolved per bucket and running totals
//!   sprint items ────▶ sprint_burn         remaining / completed / scope / ideal
//!   closed sprints ──▶ velocity            committed vs completed, mean of the last few
//! ```
//!
//! Everything here is a pure function of its inputs so it is tested on its
//! own; the web layer only gathers the history.

use chrono::{Duration, NaiveDate, NaiveDateTime};
use serde::Serialize;

/// A board can draw a point a day for at most this many days.
const MAX_DAYS: i64 = 3660;

/// The three groups every status belongs to. The board's columns can be
/// anything; the charts only need to know which group a status falls in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    #[default]
    #[serde(rename = "todo")]
    ToDo,
    InProgress,
    Done,
}

impl Category {
    pub fn parse(s: &str) -> Option<Category> {
        match s.trim().to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
            "todo" | "to_do" | "new" | "open" => Some(Category::ToDo),
            "in_progress" | "inprogress" | "doing" | "indeterminate" => Some(Category::InProgress),
            "done" | "complete" | "closed" => Some(Category::Done),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Category::ToDo => "todo",
            Category::InProgress => "in_progress",
            Category::Done => "done",
        }
    }
}

/// One item entering a status. An item's first move is its creation.
#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    pub at: NaiveDateTime,
    pub status: String,
    pub category: Category,
}

/// What the flow charts know about one item: when it was made, its size, and
/// every status it entered, oldest first.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemHistory {
    pub created: NaiveDateTime,
    pub points: f64,
    pub moves: Vec<Move>,
}

impl ItemHistory {
    /// The move in force at `at`, or `None` before the item existed.
    pub fn status_at(&self, at: NaiveDateTime) -> Option<&Move> {
        if at < self.created {
            return None;
        }
        self.moves.iter().take_while(|m| m.at <= at).last().or(self.moves.first())
    }

    /// When the item was last resolved, while it still is.
    pub fn resolved_at(&self) -> Option<NaiveDateTime> {
        let last = self.moves.last()?;
        if last.category != Category::Done {
            return None;
        }
        // The start of the final unbroken run of Done statuses: moving
        // between two Done columns does not resolve it again.
        let mut at = last.at;
        for m in self.moves.iter().rev() {
            if m.category == Category::Done {
                at = m.at;
            } else {
                break;
            }
        }
        Some(at)
    }

    /// From first starting work to resolution, for an item that is resolved
    /// and was ever in progress.
    pub fn cycle(&self) -> Option<(NaiveDateTime, NaiveDateTime)> {
        let done = self.resolved_at()?;
        let start = self
            .moves
            .iter()
            .find(|m| m.category == Category::InProgress && m.at <= done)?
            .at;
        Some((start, done))
    }
}

// ── Velocity ──────────────────────────────────────────────────────────────

/// What one closed sprint promised and delivered.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SprintTotals {
    pub name: String,
    pub committed: f64,
    pub completed: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Velocity {
    pub sprints: Vec<SprintTotals>,
    /// Mean completed over the last `window` sprints (all of them when fewer).
    pub average: f64,
    pub window: usize,
    /// Share of the committed work delivered across the window, 0 to 1.
    pub say_do: f64,
}

/// Velocity over closed sprints, oldest first. The average is over the last
/// `window` because a team's pace a year ago says little about next week.
pub fn velocity(sprints: &[SprintTotals], window: usize) -> Velocity {
    let window = window.max(1);
    let recent = &sprints[sprints.len().saturating_sub(window)..];
    let n = recent.len();
    let completed: f64 = recent.iter().map(|s| s.completed).sum();
    let committed: f64 = recent.iter().map(|s| s.committed).sum();
    Velocity {
        sprints: sprints.to_vec(),
        average: if n == 0 { 0.0 } else { completed / n as f64 },
        window,
        say_do: if committed <= 0.0 { 0.0 } else { (completed / committed).min(1.0) },
    }
}

/// How many sprints `remaining` takes at `average` a sprint, or `None` when
/// the team has no velocity yet.
pub fn sprints_to_finish(remaining: f64, average: f64) -> Option<u32> {
    if remaining <= 0.0 {
        return Some(0);
    }
    if average <= 0.0 {
        return None;
    }
    Some((remaining / average).ceil() as u32)
}

// ── Sprint burndown and burnup ────────────────────────────────────────────

/// One item's life in a sprint.
#[derive(Clone, Debug, PartialEq)]
pub struct SprintItem {
    pub points: f64,
    /// The day it joined the sprint. On or before the start means it was
    /// part of the commitment.
    pub added: NaiveDate,
    pub removed: Option<NaiveDate>,
    pub done: Option<NaiveDate>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BurnDay {
    pub date: NaiveDate,
    /// Everything in the sprint at the end of the day.
    pub scope: f64,
    /// `None` after `today`: nothing has happened there yet.
    pub completed: Option<f64>,
    pub remaining: Option<f64>,
    /// A straight run from the commitment to zero on the last day.
    pub ideal: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SprintBurn {
    pub days: Vec<BurnDay>,
    pub committed: f64,
    /// Added after the start, still in the sprint at its end (or today).
    pub added: f64,
    /// Taken out after the start.
    pub removed: f64,
    pub completed: f64,
}

fn in_sprint_on(item: &SprintItem, day: NaiveDate, start: NaiveDate) -> bool {
    item.added.max(start) <= day && item.removed.is_none_or(|r| r > day)
}

/// Burndown and burnup for one sprint, a point a day from `start` to `end`.
pub fn sprint_burn(start: NaiveDate, end: NaiveDate, today: NaiveDate, items: &[SprintItem]) -> SprintBurn {
    let end = end.max(start).min(start + Duration::days(MAX_DAYS));
    let committed: f64 = items
        .iter()
        .filter(|i| i.added <= start && i.removed.is_none_or(|r| r > start))
        .map(|i| i.points)
        .sum();
    let span = (end - start).num_days().max(1) as f64;
    let mut days = Vec::new();
    let mut d = start;
    while d <= end {
        let scope: f64 = items.iter().filter(|i| in_sprint_on(i, d, start)).map(|i| i.points).sum();
        let done: f64 = items
            .iter()
            .filter(|i| in_sprint_on(i, d, start) && i.done.is_some_and(|x| x <= d))
            .map(|i| i.points)
            .sum();
        let elapsed = (d - start).num_days() as f64;
        let future = d > today;
        days.push(BurnDay {
            date: d,
            scope,
            completed: (!future).then_some(done),
            remaining: (!future).then_some(scope - done),
            ideal: (committed * (1.0 - elapsed / span)).max(0.0),
        });
        d += Duration::days(1);
    }
    let last = end.min(today.max(start));
    let added = items
        .iter()
        .filter(|i| i.added > start && in_sprint_on(i, last, start))
        .map(|i| i.points)
        .sum();
    let removed = items
        .iter()
        .filter(|i| i.removed.is_some_and(|r| r > start && r <= last))
        .map(|i| i.points)
        .sum();
    let completed = items
        .iter()
        .filter(|i| in_sprint_on(i, last, start) && i.done.is_some_and(|x| x <= last))
        .map(|i| i.points)
        .sum();
    SprintBurn { days, committed, added, removed, completed }
}

// ── Cumulative flow ───────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FlowDay {
    pub date: NaiveDate,
    /// Items in each of the board's statuses at the end of the day, in the
    /// order the statuses were given. A status not listed counts nowhere.
    pub counts: Vec<usize>,
}

fn end_of(d: NaiveDate) -> NaiveDateTime {
    d.and_hms_opt(23, 59, 59).unwrap_or_default()
}

/// Items per status at the end of each day from `from` to `to`.
pub fn cumulative_flow(items: &[ItemHistory], statuses: &[String], from: NaiveDate, to: NaiveDate) -> Vec<FlowDay> {
    let to = to.max(from).min(from + Duration::days(MAX_DAYS));
    let mut out = Vec::new();
    let mut d = from;
    while d <= to {
        let mut counts = vec![0; statuses.len()];
        let at = end_of(d);
        for item in items {
            if let Some(i) = item.status_at(at).and_then(|m| statuses.iter().position(|s| s == &m.status)) {
                counts[i] += 1;
            }
        }
        out.push(FlowDay { date: d, counts });
        d += Duration::days(1);
    }
    out
}

// ── Control chart ─────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CyclePoint {
    pub resolved: NaiveDateTime,
    pub days: f64,
    /// Mean of this point and the ones before it in the rolling window.
    pub rolling: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ControlChart {
    pub points: Vec<CyclePoint>,
    pub mean: f64,
    pub median: f64,
    /// 85% of items finished within this many days: the usual forecast.
    pub p85: f64,
    pub std_dev: f64,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = p * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f64)
}

/// Cycle times of resolved items, oldest resolution first, with a rolling
/// mean over `window` items.
pub fn control_chart(items: &[ItemHistory], window: usize) -> ControlChart {
    let window = window.max(1);
    let mut cycles: Vec<(NaiveDateTime, f64)> = items
        .iter()
        .filter_map(|i| i.cycle())
        .map(|(s, d)| (d, (d - s).num_minutes() as f64 / 1440.0))
        .collect();
    cycles.sort_by_key(|c| c.0);
    let mut points = Vec::with_capacity(cycles.len());
    for (i, (resolved, days)) in cycles.iter().enumerate() {
        let lo = (i + 1).saturating_sub(window);
        let slice = &cycles[lo..=i];
        let rolling = slice.iter().map(|c| c.1).sum::<f64>() / slice.len() as f64;
        points.push(CyclePoint { resolved: *resolved, days: *days, rolling });
    }
    let n = cycles.len() as f64;
    let mean = if cycles.is_empty() { 0.0 } else { cycles.iter().map(|c| c.1).sum::<f64>() / n };
    let std_dev = if cycles.is_empty() {
        0.0
    } else {
        (cycles.iter().map(|c| (c.1 - mean).powi(2)).sum::<f64>() / n).sqrt()
    };
    let mut sorted: Vec<f64> = cycles.iter().map(|c| c.1).collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    ControlChart { points, mean, median: percentile(&sorted, 0.5), p85: percentile(&sorted, 0.85), std_dev }
}

// ── Created against resolved ──────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CreatedResolved {
    pub start: NaiveDate,
    pub created: usize,
    pub resolved: usize,
    pub total_created: usize,
    pub total_resolved: usize,
}

/// Items created and resolved per bucket of `bucket_days`, with running
/// totals from `from`. A widening gap between the totals is a growing backlog.
pub fn created_vs_resolved(items: &[ItemHistory], from: NaiveDate, to: NaiveDate, bucket_days: i64) -> Vec<CreatedResolved> {
    let bucket = bucket_days.max(1);
    let to = to.max(from).min(from + Duration::days(MAX_DAYS));
    let mut out = Vec::new();
    let (mut tc, mut tr) = (0, 0);
    let mut start = from;
    while start <= to {
        let next = start + Duration::days(bucket);
        let (lo, hi) = (start.and_hms_opt(0, 0, 0).unwrap_or_default(), next.and_hms_opt(0, 0, 0).unwrap_or_default());
        let created = items.iter().filter(|i| i.created >= lo && i.created < hi).count();
        let resolved = items.iter().filter(|i| i.resolved_at().is_some_and(|r| r >= lo && r < hi)).count();
        tc += created;
        tr += resolved;
        out.push(CreatedResolved { start, created, resolved, total_created: tc, total_resolved: tr });
        start = next;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 3, d).unwrap()
    }
    fn at(d: u32, h: u32) -> NaiveDateTime {
        day(d).and_hms_opt(h, 0, 0).unwrap()
    }
    fn mv(d: u32, h: u32, status: &str, category: Category) -> Move {
        Move { at: at(d, h), status: status.into(), category }
    }
    fn item(moves: Vec<Move>) -> ItemHistory {
        ItemHistory { created: moves[0].at, points: 1.0, moves }
    }

    #[test]
    fn categories_read_the_way_people_write_them() {
        assert_eq!(Category::parse("To Do"), Some(Category::ToDo));
        assert_eq!(Category::parse("in-progress"), Some(Category::InProgress));
        assert_eq!(Category::parse("DONE"), Some(Category::Done));
        assert_eq!(Category::parse("blocked"), None);
        for c in [Category::ToDo, Category::InProgress, Category::Done] {
            let json = serde_json::to_string(&c).unwrap();
            assert_eq!(json, format!("\"{}\"", c.as_str()));
            assert_eq!(serde_json::from_str::<Category>(&json).unwrap(), c);
        }
    }

    #[test]
    fn velocity_averages_the_last_few_sprints() {
        let s = |n: &str, c: f64, d: f64| SprintTotals { name: n.into(), committed: c, completed: d };
        let v = velocity(&[s("1", 10.0, 2.0), s("2", 10.0, 8.0), s("3", 12.0, 10.0), s("4", 10.0, 12.0)], 3);
        assert_eq!(v.average, 10.0);
        assert!((v.say_do - 30.0 / 32.0).abs() < 1e-9);
        assert_eq!(velocity(&[], 3).average, 0.0);
        assert_eq!(sprints_to_finish(25.0, 10.0), Some(3));
        assert_eq!(sprints_to_finish(5.0, 0.0), None);
        assert_eq!(sprints_to_finish(0.0, 0.0), Some(0));
    }

    #[test]
    fn burndown_counts_commitment_scope_change_and_stops_at_today() {
        let items = vec![
            SprintItem { points: 5.0, added: day(1), removed: None, done: Some(day(3)) },
            SprintItem { points: 3.0, added: day(1), removed: None, done: None },
            // Added mid-sprint: scope, not commitment.
            SprintItem { points: 2.0, added: day(4), removed: None, done: None },
            // Taken out on day 3.
            SprintItem { points: 1.0, added: day(1), removed: Some(day(3)), done: None },
        ];
        let b = sprint_burn(day(2), day(6), day(4), &items);
        assert_eq!(b.committed, 9.0);
        assert_eq!(b.added, 2.0);
        assert_eq!(b.removed, 1.0);
        assert_eq!(b.completed, 5.0);
        assert_eq!(b.days.len(), 5);
        assert_eq!(b.days[0].remaining, Some(9.0));
        assert_eq!(b.days[0].ideal, 9.0);
        assert_eq!(b.days[1].remaining, Some(3.0)); // day 3: 5 done, 1 removed
        assert_eq!(b.days[2].scope, 10.0); // day 4: 2 added
        assert_eq!(b.days[2].remaining, Some(5.0));
        assert_eq!(b.days[3].remaining, None); // after today
        assert_eq!(b.days[4].ideal, 0.0);
    }

    #[test]
    fn cumulative_flow_places_each_item_in_its_status_at_day_end() {
        let statuses = vec!["To Do".to_string(), "Doing".to_string(), "Done".to_string()];
        let a = item(vec![
            mv(1, 9, "To Do", Category::ToDo),
            mv(2, 9, "Doing", Category::InProgress),
            mv(3, 9, "Done", Category::Done),
        ]);
        let b = item(vec![mv(2, 15, "To Do", Category::ToDo)]);
        let f = cumulative_flow(&[a, b], &statuses, day(1), day(3));
        assert_eq!(f[0].counts, vec![1, 0, 0]);
        assert_eq!(f[1].counts, vec![1, 1, 0]);
        assert_eq!(f[2].counts, vec![1, 0, 1]);
    }

    #[test]
    fn cycle_time_runs_from_first_start_to_final_resolution() {
        let reopened = item(vec![
            mv(1, 0, "To Do", Category::ToDo),
            mv(2, 0, "Doing", Category::InProgress),
            mv(3, 0, "Done", Category::Done),
            mv(4, 0, "Doing", Category::InProgress),
            mv(6, 0, "Done", Category::Done),
            mv(7, 0, "Closed", Category::Done),
        ]);
        assert_eq!(reopened.resolved_at(), Some(at(6, 0)));
        assert_eq!(reopened.cycle(), Some((at(2, 0), at(6, 0))));
        let never_started = item(vec![mv(1, 0, "To Do", Category::ToDo), mv(2, 0, "Done", Category::Done)]);
        assert_eq!(never_started.cycle(), None);
        let open = item(vec![mv(1, 0, "Doing", Category::InProgress)]);
        assert_eq!(open.resolved_at(), None);
    }

    #[test]
    fn control_chart_reports_mean_median_and_85th_percentile() {
        let quick = |s: u32, d: u32| item(vec![mv(s, 0, "Doing", Category::InProgress), mv(d, 0, "Done", Category::Done)]);
        let c = control_chart(&[quick(1, 3), quick(1, 2), quick(2, 6), quick(1, 9)], 2);
        let days: Vec<f64> = c.points.iter().map(|p| p.days).collect();
        assert_eq!(days, vec![1.0, 2.0, 4.0, 8.0]);
        assert_eq!(c.mean, 3.75);
        assert_eq!(c.median, 3.0);
        assert!((c.p85 - 6.2).abs() < 1e-9);
        assert_eq!(c.points[3].rolling, 6.0);
        assert_eq!(control_chart(&[], 5).mean, 0.0);
    }

    #[test]
    fn created_vs_resolved_buckets_and_keeps_running_totals() {
        let a = item(vec![mv(1, 9, "To Do", Category::ToDo), mv(4, 9, "Done", Category::Done)]);
        let b = item(vec![mv(2, 9, "To Do", Category::ToDo)]);
        let c = item(vec![mv(5, 9, "To Do", Category::ToDo), mv(5, 10, "Done", Category::Done)]);
        let r = created_vs_resolved(&[a, b, c], day(1), day(6), 3);
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].created, r[0].resolved), (2, 0));
        assert_eq!((r[1].created, r[1].resolved, r[1].total_created, r[1].total_resolved), (1, 2, 3, 2));
    }
}

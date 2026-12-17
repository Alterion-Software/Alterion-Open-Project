//! Monte Carlo schedule risk analysis.
//!
//! Microsoft Project itself stops at PERT: three schedules, one per estimate.
//! The question a planner actually asks, "how likely am I to finish by the
//! date I promised?", needs the estimates sampled many times and the plan
//! rescheduled on each sample, which is what add-ins for Project (Risk+,
//! @RISK for Project, Primavera Risk Analysis on an imported plan) do. This
//! module does the same and reports what they report: confidence dates
//! (P10, P50, P80, P90), a histogram of finish dates, how often each task was
//! critical (the criticality index) and how strongly each task's duration
//! moved the finish (the correlation sensitivity, a tornado chart's bars).
//!
//! # Two ways to reschedule
//!
//! `RiskMethod::Reschedule` runs the real scheduler on a clone for every
//! iteration, so every rule it knows applies. It costs a full schedule per
//! iteration, about half a second on a plan of 150,000 tasks.
//!
//! `RiskMethod::Network`, the default, schedules the plan once for real and
//! compiles the result into a flat network in working minutes on the project
//! calendar: the leaf tasks in dependency order, their links with summary
//! ends kept as ranges rather than expanded pair by pair, and every date the
//! scheduler worked out from something other than a link turned into a floor
//! or a fixed point. Each iteration is then a forward and a backward pass over
//! arrays, with nothing allocated, which is what makes thousands of
//! iterations of a very large plan practical.
//!
//! The compiled network is checked against the real schedule as it is built:
//! a task whose link-driven start in the network does not land on the date the
//! scheduler gave it (its own calendar shifting it, a lag format the network
//! reads differently, a link onto a switched off task) is held at its real
//! date, and counted in `RiskResult::approximated_tasks`. So with every
//! estimate exact the simulation reproduces the deterministic schedule to the
//! minute, and the count says how much of the plan the network had to take on
//! trust rather than recompute.
//!
//! What the network does not model, and `Reschedule` does: a task worked to
//! a calendar other than the project's moves by the project calendar's working
//! time when its predecessors slip; As Late As Possible tasks (and every task
//! in a plan scheduled from its finish) can slip later but never earlier than
//! the real schedule placed them; and anything already started or done stays
//! where it is, with only its remaining part sampled. The last is the
//! convention of every risk tool, not a limitation: the past is not uncertain.
//!
//! The random numbers come from a seeded SplitMix64 generator, so the same
//! seed gives the same result on every machine, and samples are drawn in task
//! id order so the two methods see the same durations for the same seed.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use web_time::Instant;

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};

use crate::calendar::WorkCalendar;
use crate::model::{ConstraintType, LagFormat, LinkType, Project, ScheduleFrom, TaskId, TaskMode};
use crate::pert::{PertEstimates, PertWeights, ThreePoint};
use crate::schedule::{schedule, ScheduleError};

/// The shape a duration is drawn from between its optimistic and pessimistic
/// estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Distribution {
    /// Straight lines up to the most likely value and down from it. Gives the
    /// tails more weight than a beta, so it is the cautious choice.
    Triangular,
    /// The beta distribution PERT assumes, peaked on the most likely value as
    /// sharply as the PERT weights say (1-4-1 is the classical shape).
    BetaPert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RiskMethod {
    /// A compiled network in working minutes. Fast enough for 150,000 tasks.
    Network,
    /// The real scheduler on every iteration. Exact, and slow on large plans.
    Reschedule,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RiskSettings {
    pub iterations: u32,
    pub seed: u64,
    pub distribution: Distribution,
    /// Shapes the beta-PERT peak. Ignored by the triangular distribution.
    pub weights: PertWeights,
    pub method: RiskMethod,
    /// How many bars the finish date histogram is cut into.
    pub histogram_bins: usize,
}

impl Default for RiskSettings {
    fn default() -> Self {
        Self {
            iterations: 1000,
            seed: 1,
            distribution: Distribution::BetaPert,
            weights: PertWeights::default(),
            method: RiskMethod::Network,
            histogram_bins: 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RiskError {
    /// The plan cannot be scheduled at all, a dependency loop.
    Schedule(ScheduleError),
    /// The links loop back on themselves through tasks that are switched
    /// off. The scheduler bridges over switched off tasks and drops such a
    /// loop; the compiled network keeps them as pass-through points and
    /// cannot order it. `RiskMethod::Reschedule` still works on such a plan.
    NetworkLoop,
    /// The caller raised the cancel flag before the last iteration.
    Cancelled,
}

impl std::fmt::Display for RiskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RiskError::Schedule(error) => error.fmt(f),
            RiskError::NetworkLoop => write!(
                f,
                "Some links loop back on themselves through tasks that are switched off. \
                 The schedule steps over them, but the fast risk network cannot order them. \
                 Run the analysis with full rescheduling."
            ),
            RiskError::Cancelled => write!(f, "The simulation was cancelled."),
        }
    }
}

impl std::error::Error for RiskError {}

impl From<ScheduleError> for RiskError {
    fn from(error: ScheduleError) -> Self {
        RiskError::Schedule(error)
    }
}

/// One bar of the finish date histogram.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HistogramBin {
    pub from: NaiveDateTime,
    /// Exclusive.
    pub to: NaiveDateTime,
    pub count: u32,
    /// Share of iterations finishing in this bar or an earlier one: the
    /// S-curve drawn over the bars.
    pub cumulative_probability: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TaskRisk {
    pub task: TaskId,
    /// Share of iterations in which the task was critical, 0 to 1.
    pub criticality_index: f64,
    /// Pearson correlation between the task's sampled duration and the
    /// project finish. None for a task that was never varied.
    pub duration_correlation: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RiskTimings {
    /// Scheduling the plan for real and, for the network method, compiling it.
    pub prepare: Duration,
    /// Every iteration together.
    pub simulate: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RiskResult {
    pub iterations: u32,
    pub deterministic_finish: NaiveDateTime,
    /// Every iteration's finish, earliest first.
    pub finishes: Vec<NaiveDateTime>,
    pub mean_finish: NaiveDateTime,
    pub p10: NaiveDateTime,
    pub p50: NaiveDateTime,
    pub p80: NaiveDateTime,
    pub p90: NaiveDateTime,
    pub histogram: Vec<HistogramBin>,
    /// Every active leaf task, in plan order.
    pub tasks: Vec<TaskRisk>,
    /// Tasks the network held at their real dates because it could not
    /// recompute them exactly. Always zero for `RiskMethod::Reschedule`.
    pub approximated_tasks: usize,
    pub timings: RiskTimings,
}

impl RiskResult {
    /// The finish date reached in a share `p` (0 to 1) of iterations, by
    /// nearest rank: P80 is the date four iterations in five finished by.
    pub fn percentile(&self, p: f64) -> NaiveDateTime {
        percentile(&self.finishes, p)
    }

    /// The share of iterations finishing on or before `date`.
    pub fn probability_by(&self, date: NaiveDateTime) -> f64 {
        if self.finishes.is_empty() {
            return 0.0;
        }
        self.finishes.partition_point(|&f| f <= date) as f64 / self.finishes.len() as f64
    }

    pub fn per_iteration(&self) -> Duration {
        self.timings.simulate / self.iterations.max(1)
    }
}

fn percentile(sorted: &[NaiveDateTime], p: f64) -> NaiveDateTime {
    let n = sorted.len();
    let rank = ((p.clamp(0.0, 1.0) * n as f64).ceil() as usize).clamp(1, n);
    sorted[rank - 1]
}

/// How a caller follows a run and stops it. A long run on a large plan can
/// take minutes, so a dialog needs to show how far it has got and to stop the
/// worker rather than merely stop waiting for it.
pub struct Watch<'a> {
    /// Read once per iteration. Raising it ends the run with
    /// `RiskError::Cancelled` after the iteration under way.
    pub cancel: &'a AtomicBool,
    /// Told the number of iterations finished after each one. Called on the
    /// worker's thread, so it should only store the number somewhere the
    /// interface can read it: an atomic store costs nothing beside a pass
    /// over the network, a lock or a redraw would.
    pub progress: &'a mut dyn FnMut(u32),
}

impl Watch<'_> {
    fn after(&mut self, done: u32) -> Result<(), RiskError> {
        (self.progress)(done);
        if self.cancel.load(Ordering::Relaxed) {
            return Err(RiskError::Cancelled);
        }
        Ok(())
    }
}

/// Run the analysis. The plan is never modified.
pub fn simulate(
    project: &Project,
    estimates: &PertEstimates,
    settings: &RiskSettings,
    watch: &mut Watch,
) -> Result<RiskResult, RiskError> {
    let clock_started = Instant::now();
    let iterations = settings.iterations.max(1);

    let mut real = project.clone();
    let report = schedule(&mut real)?;

    let leaves: Vec<usize> = (0..real.tasks.len()).filter(|&i| !real.is_summary(i)).collect();
    let origin = leaves
        .iter()
        .map(|&i| real.tasks[i].scheduled.start)
        .fold(real.start_date, NaiveDateTime::min);
    let horizon = leaves
        .iter()
        .map(|&i| real.tasks[i].scheduled.finish)
        .fold(report.finish, NaiveDateTime::max)
        .date();
    let calendar = real.calendar.clone();
    let clock = Clock::new(&calendar, origin, horizon);
    let real_finish = clock.offset(report.finish);

    // Samples are drawn in task id order whatever the method, so a seed means
    // the same durations to both.
    let row_of: HashMap<TaskId, usize> =
        leaves.iter().map(|&i| (real.tasks[i].id, i)).collect();
    let sampled: Vec<Sampled> = estimates
        .iter()
        .filter_map(|(id, estimate)| {
            let row = *row_of.get(&id)?;
            let task = &real.tasks[row];
            let done = task.actual_finish.is_some() || task.percent_complete >= 100;
            (task.active && !done).then_some(Sampled {
                row,
                estimate: *estimate,
                planned: task.duration_minutes,
                done_fraction: task.percent_complete as f64 / 100.0,
            })
        })
        .collect();

    let sampler = Sampler {
        distribution: settings.distribution,
        shape: settings.weights.shape(),
    };
    let mut rng = Rng(settings.seed);
    let mut stats = Stats::new(sampled.len(), real.tasks.len());
    let threshold = real.critical_slack_minutes.max(0) as f64;

    let (prepare, simulate_time, approximated) = match settings.method {
        RiskMethod::Network => {
            let mut network = Network::compile(&real, &clock)?;
            let approximated = network.calibrate();
            let prepare = clock_started.elapsed();
            let started = Instant::now();
            let mut run = network.workspace();
            let node_of = |row: usize| network.node_of[row] as usize;
            for done in 1..=iterations {
                run.spans.copy_from_slice(&network.spans);
                for (k, s) in sampled.iter().enumerate() {
                    let minutes = s.total_minutes(sampler.draw(&s.estimate, &mut rng));
                    stats.durations[k] = minutes as f64;
                    let node = node_of(s.row);
                    run.spans[node] = network.scaled_span(node, s.planned, minutes);
                }
                network.forward(&mut run);
                let finish = network.finish(&run);
                network.backward(&mut run, finish);
                for (node, n) in network.nodes.iter().enumerate() {
                    if n.active && run.late_finish[node] - run.finish[node] <= threshold + EPSILON {
                        stats.critical[n.row] += 1;
                    }
                }
                stats.record(finish.round() as i64 - real_finish, &sampled);
                watch.after(done)?;
            }
            (prepare, started.elapsed(), approximated)
        }
        RiskMethod::Reschedule => {
            let prepare = clock_started.elapsed();
            let started = Instant::now();
            let mut work = real.clone();
            for done in 1..=iterations {
                for (k, s) in sampled.iter().enumerate() {
                    let minutes = s.total_minutes(sampler.draw(&s.estimate, &mut rng));
                    stats.durations[k] = minutes as f64;
                    work.tasks[s.row].duration_minutes = minutes;
                }
                let finish = schedule(&mut work)?.finish;
                for &row in &leaves {
                    if work.tasks[row].scheduled.critical {
                        stats.critical[row] += 1;
                    }
                }
                stats.record(clock.offset(finish) - real_finish, &sampled);
                watch.after(done)?;
            }
            (prepare, started.elapsed(), 0)
        }
    };

    // Offsets are relative to the real finish while accumulating, which keeps
    // the sums small; dates are only made at the end.
    let to_date = |delta: i64| {
        if delta == 0 {
            // The same working instant the scheduler reported, shown the way
            // it showed it: a milestone at the start of a morning reads as
            // that morning rather than the previous evening.
            report.finish
        } else {
            clock.instant(real_finish + delta)
        }
    };
    let mut deltas = stats.finishes.clone();
    deltas.sort_unstable();
    let finishes: Vec<NaiveDateTime> = deltas.iter().map(|&d| to_date(d)).collect();
    let mean = deltas.iter().map(|&d| d as f64).sum::<f64>() / deltas.len() as f64;

    let histogram = histogram(&deltas, settings.histogram_bins, &to_date);
    let mut sample_of = vec![None; real.tasks.len()];
    for (k, s) in sampled.iter().enumerate() {
        sample_of[s.row] = Some(k);
    }
    let tasks = leaves
        .iter()
        .filter(|&&row| real.tasks[row].active)
        .map(|&row| TaskRisk {
            task: real.tasks[row].id,
            criticality_index: stats.critical[row] as f64 / iterations as f64,
            duration_correlation: sample_of[row].and_then(|k| stats.correlation(k)),
        })
        .collect();

    Ok(RiskResult {
        iterations,
        deterministic_finish: report.finish,
        mean_finish: to_date(mean.round() as i64),
        p10: percentile(&finishes, 0.10),
        p50: percentile(&finishes, 0.50),
        p80: percentile(&finishes, 0.80),
        p90: percentile(&finishes, 0.90),
        finishes,
        histogram,
        tasks,
        approximated_tasks: approximated,
        timings: RiskTimings {
            prepare,
            simulate: simulate_time,
        },
    })
}

const EPSILON: f64 = 1e-6;

fn histogram(
    sorted: &[i64],
    bins: usize,
    to_date: &dyn Fn(i64) -> NaiveDateTime,
) -> Vec<HistogramBin> {
    let (Some(&low), Some(&high)) = (sorted.first(), sorted.last()) else {
        return Vec::new();
    };
    let bins = if low == high { 1 } else { bins.max(1) as i64 };
    // Whole minutes per bar, rounded up so the last finish falls inside.
    let width = (high - low) / bins + 1;
    let mut out = Vec::with_capacity(bins as usize);
    let mut seen = 0usize;
    for k in 0..bins {
        let from = low + k * width;
        let to = from + width;
        let count = sorted[seen..].partition_point(|&f| f < to);
        seen += count;
        out.push(HistogramBin {
            from: to_date(from),
            to: to_date(to),
            count: count as u32,
            cumulative_probability: seen as f64 / sorted.len() as f64,
        });
    }
    out
}

/// A task whose duration is drawn each iteration.
struct Sampled {
    row: usize,
    estimate: ThreePoint,
    planned: i64,
    done_fraction: f64,
}

impl Sampled {
    /// The task's whole duration given a sample for it. Only the part not yet
    /// done is uncertain, so a task half done keeps its first half as planned
    /// and the sample stands for the rest.
    fn total_minutes(&self, sample: i64) -> i64 {
        let done = self.planned as f64 * self.done_fraction;
        (done + sample as f64 * (1.0 - self.done_fraction)).round() as i64
    }
}

/// Running sums for the outputs that need every iteration.
struct Stats {
    finishes: Vec<i64>,
    /// This iteration's sampled durations, one per sampled task.
    durations: Vec<f64>,
    sum_x: Vec<f64>,
    sum_xx: Vec<f64>,
    sum_xy: Vec<f64>,
    sum_y: f64,
    sum_yy: f64,
    /// Per plan row, how many iterations found it critical.
    critical: Vec<u32>,
}

impl Stats {
    fn new(sampled: usize, rows: usize) -> Self {
        Self {
            finishes: Vec::new(),
            durations: vec![0.0; sampled],
            sum_x: vec![0.0; sampled],
            sum_xx: vec![0.0; sampled],
            sum_xy: vec![0.0; sampled],
            sum_y: 0.0,
            sum_yy: 0.0,
            critical: vec![0; rows],
        }
    }

    fn record(&mut self, finish_delta: i64, sampled: &[Sampled]) {
        let y = finish_delta as f64;
        self.finishes.push(finish_delta);
        self.sum_y += y;
        self.sum_yy += y * y;
        for (k, s) in sampled.iter().enumerate() {
            // Centred on the most likely value so the sums stay small and the
            // correlation does not drown in rounding.
            let x = self.durations[k] - s.estimate.most_likely_minutes as f64;
            self.sum_x[k] += x;
            self.sum_xx[k] += x * x;
            self.sum_xy[k] += x * y;
        }
    }

    fn correlation(&self, k: usize) -> Option<f64> {
        let n = self.finishes.len() as f64;
        let var_x = n * self.sum_xx[k] - self.sum_x[k] * self.sum_x[k];
        let var_y = n * self.sum_yy - self.sum_y * self.sum_y;
        if var_x <= EPSILON || var_y <= EPSILON {
            return None;
        }
        let cov = n * self.sum_xy[k] - self.sum_x[k] * self.sum_y;
        Some((cov / (var_x.sqrt() * var_y.sqrt())).clamp(-1.0, 1.0))
    }
}

// ---- sampling -------------------------------------------------------------

/// SplitMix64: tiny, fast, passes BigCrush, and fully determined by its seed,
/// which is all a reproducible simulation needs. No dependency is pulled in
/// for it.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform on the open interval (0, 1), so a logarithm of it is finite.
    fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    /// Box-Muller.
    fn normal(&mut self) -> f64 {
        let (u, v) = (self.uniform(), self.uniform());
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }

    /// Marsaglia and Tsang's method. Beta-PERT shapes are never below one, so
    /// the boost for small shapes is not needed.
    fn gamma(&mut self, shape: f64) -> f64 {
        let d = shape - 1.0 / 3.0;
        let c = 1.0 / (9.0 * d).sqrt();
        loop {
            let x = self.normal();
            let v = (1.0 + c * x).powi(3);
            if v <= 0.0 {
                continue;
            }
            let u = self.uniform();
            if u.ln() < 0.5 * x * x + d - d * v + d * v.ln() {
                return d * v;
            }
        }
    }

    fn beta(&mut self, a: f64, b: f64) -> f64 {
        let x = self.gamma(a);
        let y = self.gamma(b);
        x / (x + y)
    }
}

struct Sampler {
    distribution: Distribution,
    shape: f64,
}

impl Sampler {
    /// A duration in whole minutes. An exact estimate draws nothing, so adding
    /// or removing one leaves every other task's samples where they were.
    fn draw(&self, estimate: &ThreePoint, rng: &mut Rng) -> i64 {
        let a = estimate.optimistic_minutes as f64;
        let m = estimate.most_likely_minutes as f64;
        let b = estimate.pessimistic_minutes as f64;
        if estimate.range_minutes() == 0 {
            return estimate.most_likely_minutes;
        }
        let value = match self.distribution {
            Distribution::Triangular => {
                // Inverse of the triangular CDF.
                let u = rng.uniform();
                let split = (m - a) / (b - a);
                if u < split {
                    a + (u * (b - a) * (m - a)).sqrt()
                } else {
                    b - ((1.0 - u) * (b - a) * (b - m)).sqrt()
                }
            }
            Distribution::BetaPert => {
                let alpha = 1.0 + self.shape * (m - a) / (b - a);
                let beta = 1.0 + self.shape * (b - m) / (b - a);
                a + rng.beta(alpha, beta) * (b - a)
            }
        };
        value.round().clamp(a, b) as i64
    }
}

// ---- working time as numbers ---------------------------------------------

/// Instants as working minutes since an origin on the project calendar, and
/// back.
///
/// `work_minutes_between` walks the calendar a day at a time, which is fine
/// once and far too slow 300,000 times. A table of working minutes at each
/// midnight turns every conversion into one lookup plus a walk through a
/// single day's shifts. Anything past the table falls back to the calendar.
struct Clock<'a> {
    calendar: &'a WorkCalendar,
    origin: NaiveDateTime,
    first: NaiveDate,
    /// Working minutes on the origin's day before the origin itself.
    base: i64,
    /// Working minutes from the first midnight to each later midnight.
    at_midnight: Vec<i64>,
}

/// How far past the real finish the table reaches. Ten years of slip covers
/// any estimate a planner would type; beyond it conversions are still right,
/// only slower.
const CLOCK_SLACK_DAYS: i64 = 3660;

impl<'a> Clock<'a> {
    fn new(calendar: &'a WorkCalendar, origin: NaiveDateTime, until: NaiveDate) -> Self {
        let first = origin.date();
        let days = (until - first).num_days().max(0) + CLOCK_SLACK_DAYS;
        let mut at_midnight = Vec::with_capacity(days as usize + 1);
        at_midnight.push(0);
        let mut total = 0;
        let mut date = first;
        for _ in 0..days {
            total += calendar.minutes_in_day(date);
            at_midnight.push(total);
            date = date.succ_opt().unwrap_or(date);
        }
        let mut clock = Self {
            calendar,
            origin,
            first,
            base: 0,
            at_midnight,
        };
        clock.base = clock.within(first, origin.time());
        clock
    }

    /// Working minutes on `date` before `time`.
    fn within(&self, date: NaiveDate, time: NaiveTime) -> i64 {
        self.calendar
            .shifts_on(date)
            .shifts
            .iter()
            .map(|s| (time.min(s.end) - s.start).num_minutes().max(0))
            .sum()
    }

    fn offset(&self, at: NaiveDateTime) -> i64 {
        let day = (at.date() - self.first).num_days();
        if day >= 0 && (day as usize) + 1 < self.at_midnight.len() {
            self.at_midnight[day as usize] + self.within(at.date(), at.time()) - self.base
        } else {
            self.calendar.work_minutes_between(self.origin, at)
        }
    }

    /// The instant `offset` working minutes after the origin, landing at the
    /// end of a shift rather than the start of the next one when it fills a
    /// shift exactly, as `WorkCalendar::add_minutes` does for a finish.
    fn instant(&self, offset: i64) -> NaiveDateTime {
        if offset <= 0 {
            return self.calendar.add_minutes(self.origin, 0);
        }
        let target = offset + self.base;
        if target > *self.at_midnight.last().unwrap_or(&0) {
            return self.calendar.add_minutes(self.origin, offset);
        }
        let day = self.at_midnight.partition_point(|&m| m < target) - 1;
        let date = self.first + chrono::Duration::days(day as i64);
        let mut remaining = target - self.at_midnight[day];
        for shift in &self.calendar.shifts_on(date).shifts {
            let available = shift.minutes();
            if available >= remaining {
                return date.and_time(shift.start + chrono::Duration::minutes(remaining));
            }
            remaining -= available;
        }
        self.calendar.add_minutes(self.origin, offset)
    }
}

// ---- the compiled network -------------------------------------------------

/// The tasks a link names at one end: one leaf, or a summary's leaves, which
/// sit next to each other in plan order and so are a range of nodes. A
/// summary is kept as a range rather than multiplied out because a link from
/// a phase of a thousand tasks to one of a thousand more is a million pairs.
#[derive(Debug, Clone, Copy)]
enum Group {
    Leaf(u32),
    /// Index into `Network::ranges`.
    Range(u32),
}

#[derive(Debug, Clone, Copy)]
enum Lag {
    Minutes(f64),
    /// A percentage of the predecessor's duration, which moves with it.
    Percent(f64),
}

#[derive(Debug, Clone, Copy)]
struct NetLink {
    pred: Group,
    succ: Group,
    kind: LinkType,
    lag: Lag,
}

/// What, other than its links, decides where a task starts.
#[derive(Debug, Clone, Copy)]
enum Hold {
    /// Floors on the start and on the finish; links can push it later.
    Free { start: f64, finish: f64 },
    /// Starts here whatever its predecessors do.
    Start(f64),
    /// Finishes here whatever its predecessors do.
    Finish(f64),
}

#[derive(Debug, Clone, Copy)]
struct Node {
    row: usize,
    active: bool,
    hold: Hold,
    /// Latest finish and latest start allowed by deadlines and constraints.
    finish_cap: f64,
    start_cap: f64,
}

/// Per-iteration arrays, allocated once.
struct Workspace {
    spans: Vec<f64>,
    start: Vec<f64>,
    finish: Vec<f64>,
    late_start: Vec<f64>,
    late_finish: Vec<f64>,
    /// For a switched off task, the bounds it passes back to its
    /// predecessors: on their finish, and on their start.
    pass_finish: Vec<f64>,
    pass_start: Vec<f64>,
    early_memo: Vec<Option<(f64, f64)>>,
    late_memo: Vec<Option<(f64, f64)>>,
}

/// Lists of link indices per node, packed.
struct Adjacency {
    offsets: Vec<u32>,
    items: Vec<u32>,
}

impl Adjacency {
    fn build(nodes: usize, pairs: &[(u32, u32)]) -> Self {
        let mut offsets = vec![0u32; nodes + 1];
        for &(node, _) in pairs {
            offsets[node as usize + 1] += 1;
        }
        for k in 0..nodes {
            offsets[k + 1] += offsets[k];
        }
        let mut fill = offsets.clone();
        let mut items = vec![0u32; pairs.len()];
        for &(node, item) in pairs {
            items[fill[node as usize] as usize] = item;
            fill[node as usize] += 1;
        }
        Self { offsets, items }
    }

    fn of(&self, node: usize) -> &[u32] {
        &self.items[self.offsets[node] as usize..self.offsets[node + 1] as usize]
    }
}

struct Network {
    nodes: Vec<Node>,
    /// Plan row to node, `u32::MAX` for a summary row.
    node_of: Vec<u32>,
    /// The real schedule's span of each node, in project working minutes.
    spans: Vec<f64>,
    /// The real schedule's start of each node.
    real_start: Vec<f64>,
    ranges: Vec<(u32, u32)>,
    links: Vec<NetLink>,
    incoming: Adjacency,
    outgoing: Adjacency,
    order: Vec<u32>,
}

const NONE: f64 = f64::NEG_INFINITY;

impl Network {
    fn compile(project: &Project, clock: &Clock) -> Result<Self, RiskError> {
        let count = project.tasks.len();
        let mut node_of = vec![u32::MAX; count];
        let mut nodes = Vec::new();
        let mut spans = Vec::new();
        let mut real_start = Vec::new();
        let project_start = clock.offset(project.start_date) as f64;

        for (row, task) in project.tasks.iter().enumerate() {
            if project.is_summary(row) {
                continue;
            }
            node_of[row] = nodes.len() as u32;
            let start = clock.offset(task.scheduled.start) as f64;
            let finish = clock.offset(task.scheduled.finish) as f64;
            let at = |date: Option<NaiveDateTime>| date.map(|d| clock.offset(d) as f64);
            let constraint = at(task.constraint_date);

            // Anything that has begun, or that the planner placed by hand, is
            // fixed: Project does not move either when predecessors slip.
            let hold = if task.has_started()
                || task.mode == TaskMode::Manual
                || (task.constraint == ConstraintType::MustStartOn && constraint.is_some())
            {
                Hold::Start(start)
            } else if task.constraint == ConstraintType::MustFinishOn && constraint.is_some() {
                Hold::Finish(finish)
            } else {
                let mut floor = project_start;
                let mut finish_floor = NONE;
                match (task.constraint, constraint) {
                    (ConstraintType::StartNoEarlierThan, Some(date)) => floor = floor.max(date),
                    (ConstraintType::FinishNoEarlierThan, Some(date)) => finish_floor = date,
                    _ => {}
                }
                if let Some(ready) = at(project.external_ready(row)) {
                    floor = floor.max(ready);
                }
                // As late as possible sits on its late start, which depends on
                // its successors; the network keeps it from coming earlier
                // than the real schedule put it and lets links push it later.
                if task.constraint == ConstraintType::AsLateAsPossible
                    || project.schedule_from == ScheduleFrom::ProjectFinishDate
                {
                    floor = floor.max(start);
                }
                Hold::Free {
                    start: floor,
                    finish: finish_floor,
                }
            };

            let mut finish_cap = f64::INFINITY;
            let mut start_cap = f64::INFINITY;
            match (task.constraint, constraint) {
                (ConstraintType::FinishNoLaterThan | ConstraintType::MustFinishOn, Some(d)) => {
                    finish_cap = d
                }
                (ConstraintType::StartNoLaterThan | ConstraintType::MustStartOn, Some(d)) => {
                    start_cap = d
                }
                _ => {}
            }
            if let Some(deadline) = at(task.deadline) {
                finish_cap = finish_cap.min(deadline);
            }

            nodes.push(Node {
                row,
                active: task.active,
                hold,
                finish_cap,
                start_cap,
            });
            spans.push(if task.active { finish - start } else { 0.0 });
            real_start.push(start);
        }

        // Each task id resolves to one node or to the range of nodes under a
        // summary, which are contiguous because the plan is an outline.
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        let mut group_of: HashMap<TaskId, Group> = HashMap::new();
        let mut row_of: HashMap<TaskId, usize> = HashMap::new();
        for (row, task) in project.tasks.iter().enumerate() {
            row_of.insert(task.id, row);
            let group = if node_of[row] != u32::MAX {
                Group::Leaf(node_of[row])
            } else {
                let under = project.descendants(row);
                let lo = under.clone().map(|r| node_of[r]).find(|&n| n != u32::MAX);
                let hi = under.rev().map(|r| node_of[r]).find(|&n| n != u32::MAX);
                let (Some(lo), Some(hi)) = (lo, hi) else {
                    continue;
                };
                ranges.push((lo, hi + 1));
                Group::Range(ranges.len() as u32 - 1)
            };
            group_of.insert(task.id, group);
        }

        let span_of = |group: Group| -> (u32, u32) {
            match group {
                Group::Leaf(n) => (n, n + 1),
                Group::Range(r) => ranges[r as usize],
            }
        };

        let mut links = Vec::new();
        for link in &project.links {
            let (Some(&pred), Some(&succ)) = (
                group_of.get(&link.predecessor),
                group_of.get(&link.successor),
            ) else {
                continue;
            };
            let lag = match link.lag_format {
                LagFormat::Working => Lag::Minutes(link.lag_minutes as f64),
                LagFormat::PercentOfPredecessor => Lag::Percent(link.lag_minutes as f64),
                LagFormat::Elapsed => {
                    // Wall-clock time is fixed in calendar terms, so it is
                    // turned into working minutes once, measured from where
                    // the real schedule put the predecessor's anchor.
                    let scheduled = project.tasks[row_of[&link.predecessor]].scheduled;
                    let anchor = match link.kind {
                        LinkType::FS | LinkType::FF => scheduled.finish,
                        LinkType::SS | LinkType::SF => scheduled.start,
                    };
                    let moved = anchor + chrono::Duration::minutes(link.lag_minutes);
                    Lag::Minutes((clock.offset(moved) - clock.offset(anchor)) as f64)
                }
            };
            links.push(NetLink {
                pred,
                succ,
                kind: link.kind,
                lag,
            });
        }

        // Ordering graph: the leaves, then one extra node per summary range,
        // standing for "every leaf of this summary is done". A link from a
        // summary waits on that node rather than on each of its leaves.
        let leaves = nodes.len();
        let mut edges: Vec<(u32, u32)> = Vec::new();
        let mut incoming_pairs: Vec<(u32, u32)> = Vec::new();
        let mut outgoing_pairs: Vec<(u32, u32)> = Vec::new();
        let mut range_used = vec![false; ranges.len()];
        for (index, link) in links.iter().enumerate() {
            let (plo, phi) = span_of(link.pred);
            let (slo, shi) = span_of(link.succ);
            let from = match link.pred {
                Group::Leaf(n) => n,
                Group::Range(r) => {
                    range_used[r as usize] = true;
                    (leaves + r as usize) as u32
                }
            };
            for succ in slo..shi {
                // A task never waits on itself, as in the scheduler, which
                // drops the pair where a summary link meets its own leaf.
                if (plo..phi).contains(&succ) {
                    continue;
                }
                edges.push((from, succ));
                incoming_pairs.push((succ, index as u32));
            }
            for pred in plo..phi {
                if !(slo..shi).contains(&pred) {
                    outgoing_pairs.push((pred, index as u32));
                }
            }
        }
        for (r, &(lo, hi)) in ranges.iter().enumerate() {
            if range_used[r] {
                for leaf in lo..hi {
                    edges.push((leaf, (leaves + r) as u32));
                }
            }
        }

        // Kahn's algorithm, seeded in plan order so the result is stable.
        let total = leaves + ranges.len();
        let successors = Adjacency::build(total, &edges);
        let mut indegree = vec![0u32; total];
        for &(_, to) in &edges {
            indegree[to as usize] += 1;
        }
        let mut queue: VecDeque<u32> = (0..total as u32)
            .filter(|&n| indegree[n as usize] == 0)
            .collect();
        let mut order = Vec::with_capacity(leaves);
        let mut visited = 0;
        while let Some(node) = queue.pop_front() {
            visited += 1;
            if (node as usize) < leaves {
                order.push(node);
            }
            for &next in successors.of(node as usize) {
                indegree[next as usize] -= 1;
                if indegree[next as usize] == 0 {
                    queue.push_back(next);
                }
            }
        }
        if visited != total {
            return Err(RiskError::NetworkLoop);
        }

        Ok(Self {
            incoming: Adjacency::build(leaves, &incoming_pairs),
            outgoing: Adjacency::build(leaves, &outgoing_pairs),
            nodes,
            node_of,
            spans,
            real_start,
            ranges,
            links,
            order,
        })
    }

    fn workspace(&self) -> Workspace {
        let n = self.nodes.len();
        Workspace {
            spans: self.spans.clone(),
            start: vec![0.0; n],
            finish: vec![0.0; n],
            late_start: vec![0.0; n],
            late_finish: vec![0.0; n],
            pass_finish: vec![f64::INFINITY; n],
            pass_start: vec![f64::INFINITY; n],
            early_memo: vec![None; self.ranges.len()],
            late_memo: vec![None; self.ranges.len()],
        }
    }

    /// A sampled duration as a span in project working minutes. A task worked
    /// to its own calendar covers a different stretch of the project
    /// calendar than its duration, so its real span is stretched in the same
    /// proportion as its duration.
    fn scaled_span(&self, node: usize, planned: i64, minutes: i64) -> f64 {
        if planned > 0 {
            self.spans[node] * minutes as f64 / planned as f64
        } else {
            minutes as f64
        }
    }

    /// Walk the network once on the real durations and hold every task whose
    /// recomputed start misses its real one at the real date: held as a floor
    /// when the network put it too early (something it does not model, such
    /// as the task's own calendar, kept it back), fixed outright when the
    /// network put it too late. Returns how many were adjusted.
    fn calibrate(&mut self) -> usize {
        let mut run = self.workspace();
        let mut adjusted = 0;
        for k in 0..self.order.len() {
            let node = self.order[k] as usize;
            if !self.nodes[node].active {
                self.pass_through(node, &mut run);
                continue;
            }
            let computed = self.place(node, &mut run);
            let real = self.real_start[node];
            if (computed - real).abs() > EPSILON {
                adjusted += 1;
                self.nodes[node].hold = if computed < real {
                    match self.nodes[node].hold {
                        Hold::Free { finish, .. } => Hold::Free {
                            start: real,
                            finish,
                        },
                        other => other,
                    }
                } else {
                    Hold::Start(real)
                };
            }
            run.start[node] = real;
            run.finish[node] = real + run.spans[node];
        }
        adjusted
    }

    fn forward(&self, run: &mut Workspace) {
        run.early_memo.fill(None);
        for &node in &self.order {
            let node = node as usize;
            if !self.nodes[node].active {
                self.pass_through(node, run);
                continue;
            }
            let start = self.place(node, run);
            run.start[node] = start;
            run.finish[node] = start + run.spans[node];
        }
    }

    /// The latest active finish: the project finish for this iteration.
    fn finish(&self, run: &Workspace) -> f64 {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.active)
            .map(|(k, _)| run.finish[k])
            .fold(0.0, f64::max)
    }

    /// Where a task starts, given everything before it in the order.
    fn place(&self, node: usize, run: &mut Workspace) -> f64 {
        let span = run.spans[node];
        let (floor, finish_floor) = match self.nodes[node].hold {
            Hold::Start(at) => return at,
            Hold::Finish(at) => return at - span,
            Hold::Free { start, finish } => (start, finish),
        };
        let mut start = floor.max(finish_floor - span);
        for &index in self.incoming.of(node) {
            let link = self.links[index as usize];
            let Some((ps, pf)) = self.early_span(link.pred, run) else {
                continue;
            };
            let lag = match link.lag {
                Lag::Minutes(minutes) => minutes,
                Lag::Percent(percent) => (pf - ps) * percent / 100.0,
            };
            // The same four rules as the scheduler's `driven_start`: start
            // driven links place the start, finish driven ones the finish.
            let candidate = match link.kind {
                LinkType::FS => pf + lag,
                LinkType::SS => ps + lag,
                LinkType::FF => pf + lag - span,
                LinkType::SF => ps + lag - span,
            };
            start = start.max(candidate);
        }
        start
    }

    /// A switched off task takes no time and is not part of the plan, but
    /// Project joins the logic either side of it: the link into it loses its
    /// lag and type, the link out of it keeps its own. Carrying the latest of
    /// its predecessors' starts and finishes through does exactly that.
    fn pass_through(&self, node: usize, run: &mut Workspace) {
        let mut start = NONE;
        let mut finish = NONE;
        for &index in self.incoming.of(node) {
            if let Some((ps, pf)) = self.early_span(self.links[index as usize].pred, run) {
                start = start.max(ps);
                finish = finish.max(pf);
            }
        }
        run.start[node] = start;
        run.finish[node] = finish;
    }

    fn early_span(&self, group: Group, run: &mut Workspace) -> Option<(f64, f64)> {
        match group {
            Group::Leaf(n) => {
                let n = n as usize;
                (run.start[n] > NONE).then(|| (run.start[n], run.finish[n]))
            }
            Group::Range(r) => {
                if let Some(span) = run.early_memo[r as usize] {
                    return Some(span);
                }
                let (lo, hi) = self.ranges[r as usize];
                let mut span: Option<(f64, f64)> = None;
                for n in lo as usize..hi as usize {
                    if !self.nodes[n].active {
                        continue;
                    }
                    let (s, f) = (run.start[n], run.finish[n]);
                    span = Some(span.map_or((s, f), |(a, b)| (a.min(s), b.max(f))));
                }
                // Every leaf of the range comes before anything that reads it,
                // so the span is final the first time it is asked for.
                run.early_memo[r as usize] = span;
                span
            }
        }
    }

    fn late_span(&self, group: Group, run: &mut Workspace) -> Option<(f64, f64)> {
        match group {
            Group::Leaf(n) => {
                let n = n as usize;
                self.nodes[n]
                    .active
                    .then(|| (run.late_start[n], run.late_finish[n]))
            }
            Group::Range(r) => {
                if let Some(span) = run.late_memo[r as usize] {
                    return Some(span);
                }
                let (lo, hi) = self.ranges[r as usize];
                let mut span: Option<(f64, f64)> = None;
                for n in lo as usize..hi as usize {
                    if !self.nodes[n].active {
                        continue;
                    }
                    let (s, f) = (run.late_start[n], run.late_finish[n]);
                    span = Some(span.map_or((s, f), |(a, b)| (a.min(s), b.max(f))));
                }
                run.late_memo[r as usize] = span;
                span
            }
        }
    }

    /// Late dates, for slack and so criticality. The scheduler's rules: with
    /// successors a task's late finish is the tightest any of them allows,
    /// without them it is the project finish, and constraints and deadlines
    /// pull it in further.
    fn backward(&self, run: &mut Workspace, project_finish: f64) {
        // The early spans memoised by the forward pass are final and stay.
        run.late_memo.fill(None);
        for &node in self.order.iter().rev() {
            let node = node as usize;
            let mut on_finish = f64::INFINITY;
            let mut on_start = f64::INFINITY;
            for &index in self.outgoing.of(node) {
                let link = self.links[index as usize];
                if let Group::Leaf(s) = link.succ
                    && !self.nodes[s as usize].active
                {
                    // Bridged: the switched off successor hands back what its
                    // own successors asked of it.
                    on_finish = on_finish.min(run.pass_finish[s as usize]);
                    on_start = on_start.min(run.pass_start[s as usize]);
                    continue;
                }
                let Some((ls, lf)) = self.late_span(link.succ, run) else {
                    continue;
                };
                let lag = match link.lag {
                    Lag::Minutes(minutes) => minutes,
                    Lag::Percent(percent) => self
                        .early_span(link.pred, run)
                        .map_or(0.0, |(ps, pf)| (pf - ps) * percent / 100.0),
                };
                match link.kind {
                    LinkType::FS => on_finish = on_finish.min(ls - lag),
                    LinkType::SS => on_start = on_start.min(ls - lag),
                    LinkType::FF => on_finish = on_finish.min(lf - lag),
                    LinkType::SF => on_start = on_start.min(lf - lag),
                }
            }
            let n = &self.nodes[node];
            if !n.active {
                run.pass_finish[node] = on_finish;
                run.pass_start[node] = on_start;
                continue;
            }
            let span = run.spans[node];
            let linked = on_finish.min(on_start + span);
            let late_finish = if linked.is_finite() { linked } else { project_finish }
                .min(n.finish_cap)
                .min(n.start_cap + span);
            run.late_finish[node] = late_finish;
            run.late_start[node] = late_finish - span;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Link;
    use crate::MINUTES_PER_DAY;
    use chrono::NaiveDate;

    const DAY: i64 = MINUTES_PER_DAY;

    fn monday() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 1, 5)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap()
    }

    /// Two branches into a join: A (3d) and B (5d) both precede C (2d), with
    /// an SS lag and an FF link on the side, and a phase summary around A
    /// and B so a summary link is exercised.
    fn network() -> (Project, Vec<TaskId>) {
        let mut project = Project::blank(monday());
        let phase = project.push_task("Phase", 0);
        let a = project.push_task("A", 3 * DAY);
        let b = project.push_task("B", 5 * DAY);
        let c = project.push_task("C", 2 * DAY);
        let d = project.push_task("D", DAY);
        let e = project.push_task("E", 4 * DAY);
        let m = project.push_task("Done", 0);
        for id in [a, b] {
            project.task_mut(id).unwrap().outline_level = 1;
        }
        project.add_link(Link::finish_to_start(phase, c));
        let mut ss = Link::finish_to_start(a, d);
        ss.kind = LinkType::SS;
        ss.lag_minutes = DAY;
        project.add_link(ss);
        let mut ff = Link::finish_to_start(d, e);
        ff.kind = LinkType::FF;
        project.add_link(ff);
        project.add_link(Link::finish_to_start(c, m));
        project.add_link(Link::finish_to_start(e, m));
        (project, vec![a, b, c, d, e])
    }

    fn spread(project: &Project, ids: &[TaskId]) -> PertEstimates {
        let mut estimates = PertEstimates::new();
        for &id in ids {
            let planned = project.task(id).unwrap().duration_minutes;
            estimates.set(
                id,
                ThreePoint::new(planned * 3 / 4, planned, planned * 2).unwrap(),
            );
        }
        estimates
    }

    /// A run nobody follows or stops.
    fn unwatched(
        project: &Project,
        estimates: &PertEstimates,
        settings: &RiskSettings,
    ) -> Result<RiskResult, RiskError> {
        let cancel = AtomicBool::new(false);
        let mut progress = |_| {};
        simulate(project, estimates, settings, &mut Watch { cancel: &cancel, progress: &mut progress })
    }

    #[test]
    fn progress_counts_every_iteration_and_cancelling_stops_the_run() {
        let (project, ids) = network();
        let estimates = spread(&project, &ids);
        for method in [RiskMethod::Network, RiskMethod::Reschedule] {
            let s = RiskSettings { iterations: 50, ..settings(method, Distribution::Triangular) };
            let cancel = AtomicBool::new(false);
            let mut seen = Vec::new();
            let mut progress = |done| seen.push(done);
            let result =
                simulate(&project, &estimates, &s, &mut Watch { cancel: &cancel, progress: &mut progress });
            assert!(result.is_ok());
            assert_eq!(seen, (1..=50).collect::<Vec<u32>>());

            // Raised from the progress callback, the way another thread
            // raising it between two iterations would be seen.
            let cancel = AtomicBool::new(false);
            let mut last = 0;
            let mut progress = |done| {
                last = done;
                if done == 10 {
                    cancel.store(true, Ordering::Relaxed);
                }
            };
            let result =
                simulate(&project, &estimates, &s, &mut Watch { cancel: &cancel, progress: &mut progress });
            assert_eq!(result.unwrap_err(), RiskError::Cancelled);
            assert_eq!(last, 10, "no iteration runs after the flag is seen");
        }
    }

    fn settings(method: RiskMethod, distribution: Distribution) -> RiskSettings {
        RiskSettings {
            iterations: 300,
            seed: 42,
            distribution,
            method,
            ..RiskSettings::default()
        }
    }

    #[test]
    fn the_same_seed_gives_the_same_answer() {
        let (project, ids) = network();
        let estimates = spread(&project, &ids);
        for distribution in [Distribution::Triangular, Distribution::BetaPert] {
            let s = settings(RiskMethod::Network, distribution);
            let one = unwatched(&project, &estimates, &s).unwrap();
            let two = unwatched(&project, &estimates, &s).unwrap();
            assert_eq!(one.finishes, two.finishes);
            assert_eq!(one.tasks, two.tasks);
            assert_eq!(one.histogram, two.histogram);

            let other = unwatched(&project, &estimates, &RiskSettings { seed: 7, ..s }).unwrap();
            assert_ne!(one.finishes, other.finishes, "a different seed is a different run");
        }
    }

    #[test]
    fn with_no_spread_every_iteration_is_the_real_schedule() {
        let (mut project, ids) = network();
        // A constraint, a deadline and a task on its own calendar, so the
        // floors and the calibration are all exercised.
        let c = project.task_mut(ids[2]).unwrap();
        c.constraint = ConstraintType::StartNoEarlierThan;
        c.constraint_date = Some(monday() + chrono::Duration::days(14));
        project.task_mut(ids[4]).unwrap().deadline = Some(monday() + chrono::Duration::days(2));
        let mut estimates = PertEstimates::new();
        for &id in &ids {
            estimates.set(id, ThreePoint::exact(project.task(id).unwrap().duration_minutes));
        }

        let mut real = project.clone();
        let report = schedule(&mut real).unwrap();
        for method in [RiskMethod::Network, RiskMethod::Reschedule] {
            let result = unwatched(&project, &estimates, &settings(method, Distribution::BetaPert))
                .unwrap();
            assert_eq!(result.deterministic_finish, report.finish);
            assert!(result.finishes.iter().all(|&f| f == report.finish), "{method:?}");
            assert_eq!(
                (result.p10, result.p50, result.p90, result.mean_finish),
                (report.finish, report.finish, report.finish, report.finish)
            );
            assert_eq!(result.histogram.len(), 1);
            assert_eq!(result.histogram[0].count, 300);
            assert_eq!(result.approximated_tasks, 0);
            // Critical every time exactly when the real schedule says so.
            for risk in &result.tasks {
                let real_task = real.task(risk.task).unwrap();
                let expected = if real_task.scheduled.critical { 1.0 } else { 0.0 };
                assert_eq!(risk.criticality_index, expected, "{} {method:?}", real_task.name);
                assert_eq!(risk.duration_correlation, None);
            }
        }
    }

    #[test]
    fn the_network_agrees_with_full_rescheduling() {
        // On a plan the network models exactly, it must give the same finish
        // as rescheduling for every single iteration, not just similar
        // statistics: the samples are the same and so must the answers be.
        let (project, ids) = network();
        let estimates = spread(&project, &ids);
        let fast = unwatched(&project, &estimates, &settings(RiskMethod::Network, Distribution::Triangular))
            .unwrap();
        let slow = unwatched(&project, &estimates, &settings(RiskMethod::Reschedule, Distribution::Triangular))
            .unwrap();
        assert_eq!(fast.finishes, slow.finishes);
        assert_eq!(fast.tasks, slow.tasks);
        assert_eq!(slow.approximated_tasks, 0);
    }

    #[test]
    fn the_results_read_the_way_a_risk_report_does() {
        let (project, ids) = network();
        let estimates = spread(&project, &ids);
        let result = unwatched(&project, &estimates, &settings(RiskMethod::Network, Distribution::BetaPert))
            .unwrap();

        assert!(result.p10 <= result.p50 && result.p50 <= result.p80 && result.p80 <= result.p90);
        assert_eq!(result.p80, result.percentile(0.8));
        assert!(result.probability_by(result.p80) >= 0.8);
        assert_eq!(result.probability_by(result.finishes[0] - chrono::Duration::days(1)), 0.0);
        // Pessimistic tails are longer than optimistic ones here, so the
        // plan as scheduled is optimistic.
        assert!(result.p50 > result.deterministic_finish);

        let total: u32 = result.histogram.iter().map(|b| b.count).sum();
        assert_eq!(total, 300);
        assert_eq!(result.histogram.len(), 20);
        assert_eq!(result.histogram.last().unwrap().cumulative_probability, 1.0);
        assert!(result.histogram.windows(2).all(|w| w[0].to == w[1].from));

        // B (5d) drives the join far more often than A (3d), and the long
        // branch through D and E never does.
        let index = |id| result.tasks.iter().find(|t| t.task == id).unwrap();
        let (a, b) = (index(ids[0]), index(ids[1]));
        assert!(b.criticality_index > 0.9, "{b:?}");
        assert!(a.criticality_index < b.criticality_index);
        assert!(b.duration_correlation.unwrap() > a.duration_correlation.unwrap_or(0.0));
        assert!(result.timings.simulate >= result.per_iteration());
    }

    #[test]
    fn work_already_done_is_not_uncertain() {
        let (mut project, ids) = network();
        project.task_mut(ids[1]).unwrap().percent_complete = 100;
        let estimates = spread(&project, &ids[1..2]);
        let result = unwatched(&project, &estimates, &settings(RiskMethod::Network, Distribution::BetaPert))
            .unwrap();
        assert!(result.finishes.iter().all(|&f| f == result.deterministic_finish));
    }

    #[test]
    fn a_loop_through_switched_off_tasks_needs_full_rescheduling() {
        // The scheduler bridges over switched off tasks, so a loop made only
        // of them vanishes. The network keeps them and cannot order it.
        let mut project = Project::blank(monday());
        let a = project.push_task("A", DAY);
        let x = project.push_task("X", DAY);
        let y = project.push_task("Y", DAY);
        for id in [x, y] {
            project.task_mut(id).unwrap().active = false;
        }
        project.add_link(Link::finish_to_start(x, y));
        project.add_link(Link::finish_to_start(y, x));
        let estimates = spread(&project, &[a]);
        let network = settings(RiskMethod::Network, Distribution::BetaPert);
        let error = unwatched(&project, &estimates, &network).unwrap_err();
        assert_eq!(error, RiskError::NetworkLoop);
        assert!(error.to_string().contains("full rescheduling"));
        let full = settings(RiskMethod::Reschedule, Distribution::BetaPert);
        assert!(unwatched(&project, &estimates, &full).is_ok());
    }

    #[test]
    fn a_dependency_loop_is_reported_as_the_scheduler_reports_it() {
        let mut project = Project::blank(monday());
        let a = project.push_task("A", DAY);
        let b = project.push_task("B", DAY);
        project.add_link(Link::finish_to_start(a, b));
        project.add_link(Link::finish_to_start(b, a));
        let error = unwatched(&project, &PertEstimates::new(), &RiskSettings::default()).unwrap_err();
        assert!(matches!(error, RiskError::Schedule(ScheduleError::CircularDependency(_))));
        assert!(!error.to_string().is_empty());
    }

    #[test]
    fn the_clock_round_trips_working_instants() {
        let calendar = WorkCalendar::standard();
        let clock = Clock::new(&calendar, monday(), monday().date());
        let friday_evening = NaiveDate::from_ymd_opt(2026, 1, 9)
            .unwrap()
            .and_hms_opt(17, 0, 0)
            .unwrap();
        assert_eq!(clock.offset(friday_evening), 5 * DAY);
        assert_eq!(clock.instant(5 * DAY), friday_evening);
        assert_eq!(clock.instant(5 * DAY + 60), friday_evening + chrono::Duration::hours(64));
        assert_eq!(clock.instant(0), monday());
        // Past the table, the calendar answers instead.
        let far = clock.instant(4000 * DAY);
        assert_eq!(clock.offset(far), 4000 * DAY);
    }

    /// Run with `cargo test -p aop-core --release -- --ignored risk::tests::at_scale --nocapture`.
    #[test]
    #[ignore = "a release-mode timing run on 150,000 tasks"]
    fn at_scale() {
        let mut project = Project::blank(monday());
        let mut ids = Vec::new();
        let mut previous = None;
        for k in 0..150_000 {
            let at = project.tasks.len();
            project.insert_task(at, format!("Task {k}"));
            let task = project.tasks.last_mut().unwrap();
            task.outline_level = if k % 20 == 0 { 0 } else { 1 };
            task.duration_minutes = DAY;
            task.estimated = false;
            let id = task.id;
            if k % 20 == 0 {
                previous = None;
            } else {
                // Pushed directly: `add_link` checks for a duplicate by
                // scanning every link, which is quadratic at this size.
                if let Some(p) = previous {
                    project.links.push(Link::finish_to_start(p, id));
                }
                previous = Some(id);
                ids.push(id);
            }
        }
        let estimates = spread(&project, &ids);
        let result = unwatched(
            &project,
            &estimates,
            &RiskSettings {
                iterations: 200,
                ..RiskSettings::default()
            },
        )
        .unwrap();
        println!(
            "150,000 tasks: prepare {:?}, {} iterations {:?}, {:?} each, {} held",
            result.timings.prepare,
            result.iterations,
            result.timings.simulate,
            result.per_iteration(),
            result.approximated_tasks
        );
    }
}

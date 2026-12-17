//! Three-point estimates and PERT analysis.
//!
//! Microsoft Project 2003 shipped a PERT Analysis toolbar. A planner typed an
//! optimistic, an expected and a pessimistic duration for each task, chose how
//! heavily to weight each one (the PERT Weights dialog, 1-4-1 by default, the
//! weights always adding up to six), and pressed Calculate PERT. Project then
//! did three things this module reproduces:
//!
//! * the weighted mean, `(o*Wo + m*Wm + p*Wp) / (Wo + Wm + Wp)`, became the
//!   task's Duration;
//! * the three inputs were kept in the spare fields Duration1, Duration2 and
//!   Duration3, which is the only place a 2003 plan carries them, so a plan
//!   coming from that tool is read back from there;
//! * the plan was scheduled three more times, once on each set of durations,
//!   for the Optimistic, Expected and Pessimistic Gantt charts.
//!
//! The estimates themselves live in `PertEstimates`, keyed by task id, rather
//! than on `Task`: where they should be stored for good is a decision for the
//! user interface pass, and the custom field converter below is the bridge to
//! the place Project itself kept them.
//!
//! The standard deviation is the classical PERT one, `(p - o) / 6`. Project
//! never showed one, but it is what turns an expected finish into a range, and
//! the project-level figure adds the variances along the expected schedule's
//! critical path, which is the textbook PERT assumption that the tasks on it
//! are independent.

use std::collections::BTreeMap;

use chrono::NaiveDateTime;

use crate::custom::{CustomKind, Slot};
use crate::duration::{format_duration, parse_duration};
use crate::model::{Project, TaskId};
use crate::schedule::{schedule, ScheduleError};

/// How much each of the three estimates counts towards the expected duration.
///
/// Project's PERT Weights dialog insisted the three add up to six. Only their
/// ratio matters to the mean, so any positive total is accepted here and the
/// arithmetic divides by the sum instead of by six.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PertWeights {
    pub optimistic: f64,
    pub most_likely: f64,
    pub pessimistic: f64,
}

impl Default for PertWeights {
    /// The 1-4-1 split Project starts with, the classical beta approximation.
    fn default() -> Self {
        Self {
            optimistic: 1.0,
            most_likely: 4.0,
            pessimistic: 1.0,
        }
    }
}

impl PertWeights {
    /// Weights that can be used, or nothing when one is negative or they add
    /// up to nothing, either of which would make the mean meaningless.
    pub fn new(optimistic: f64, most_likely: f64, pessimistic: f64) -> Option<Self> {
        let all = [optimistic, most_likely, pessimistic];
        if all.iter().any(|w| !w.is_finite() || *w < 0.0) || all.iter().sum::<f64>() <= 0.0 {
            return None;
        }
        Some(Self {
            optimistic,
            most_likely,
            pessimistic,
        })
    }

    fn total(&self) -> f64 {
        self.optimistic + self.most_likely + self.pessimistic
    }

    /// How sharply a beta-PERT distribution peaks on the most likely value.
    ///
    /// The classical beta-PERT uses 4, which is the 1-4-1 weighting: the most
    /// likely weight measured against the mean of the outer two. Reading it
    /// that way keeps a 1-6-1 plan more peaked and a 1-2-1 plan flatter, the
    /// way a planner choosing those weights means. A lopsided pair of outer
    /// weights has no beta-PERT equivalent, so only their mean is used here.
    pub(crate) fn shape(&self) -> f64 {
        let outer = (self.optimistic + self.pessimistic) / 2.0;
        if outer <= 0.0 {
            // Everything on the most likely value: as peaked as a beta goes
            // before it stops being a distribution worth sampling.
            1.0e6
        } else {
            self.most_likely / outer
        }
    }
}

/// One task's optimistic, most likely and pessimistic durations, in working
/// minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreePoint {
    pub optimistic_minutes: i64,
    pub most_likely_minutes: i64,
    pub pessimistic_minutes: i64,
}

impl ThreePoint {
    /// An estimate, or nothing when it is out of order or negative. Project
    /// accepted anything in its three columns and produced nonsense from a
    /// pessimistic figure below the optimistic one, so this refuses it.
    pub fn new(optimistic: i64, most_likely: i64, pessimistic: i64) -> Option<Self> {
        (0 <= optimistic && optimistic <= most_likely && most_likely <= pessimistic).then_some(
            Self {
                optimistic_minutes: optimistic,
                most_likely_minutes: most_likely,
                pessimistic_minutes: pessimistic,
            },
        )
    }

    /// No uncertainty at all: all three estimates are the same.
    pub fn exact(minutes: i64) -> Self {
        let minutes = minutes.max(0);
        Self {
            optimistic_minutes: minutes,
            most_likely_minutes: minutes,
            pessimistic_minutes: minutes,
        }
    }

    /// The weighted mean Project's Calculate PERT wrote into Duration.
    pub fn expected_minutes(&self, weights: &PertWeights) -> f64 {
        (self.optimistic_minutes as f64 * weights.optimistic
            + self.most_likely_minutes as f64 * weights.most_likely
            + self.pessimistic_minutes as f64 * weights.pessimistic)
            / weights.total()
    }

    /// The classical PERT standard deviation, a sixth of the range.
    pub fn std_dev_minutes(&self) -> f64 {
        (self.pessimistic_minutes - self.optimistic_minutes) as f64 / 6.0
    }

    /// The width of the range, zero when the estimate is exact.
    pub fn range_minutes(&self) -> i64 {
        self.pessimistic_minutes - self.optimistic_minutes
    }
}

/// Which of the three estimates a schedule is built on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PertCase {
    Optimistic,
    Expected,
    Pessimistic,
}

/// The three-point estimates for a plan, keyed by task.
///
/// Ordered by id so that anything iterating over them, the Monte Carlo
/// sampler first of all, does so in the same order on every run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PertEstimates {
    estimates: BTreeMap<TaskId, ThreePoint>,
}

/// The spare duration fields Project 2003's PERT toolbar kept its inputs in:
/// Duration1 optimistic, Duration2 expected, Duration3 pessimistic.
const OPTIMISTIC_FIELD: u8 = 1;
const MOST_LIKELY_FIELD: u8 = 2;
const PESSIMISTIC_FIELD: u8 = 3;

impl PertEstimates {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, task: TaskId, estimate: ThreePoint) {
        self.estimates.insert(task, estimate);
    }

    pub fn get(&self, task: TaskId) -> Option<&ThreePoint> {
        self.estimates.get(&task)
    }

    pub fn remove(&mut self, task: TaskId) -> Option<ThreePoint> {
        self.estimates.remove(&task)
    }

    pub fn len(&self) -> usize {
        self.estimates.len()
    }

    pub fn is_empty(&self) -> bool {
        self.estimates.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (TaskId, &ThreePoint)> {
        self.estimates.iter().map(|(id, estimate)| (*id, estimate))
    }

    /// Read estimates back out of Duration1 to Duration3, where Project's PERT
    /// toolbar left them.
    ///
    /// A task is only taken when all three fields hold a duration and they are
    /// in order. Project would have calculated with a half-filled row by
    /// treating the blanks as zero, which turns a forgotten pessimistic figure
    /// into a task that is certain to take no time at all.
    pub fn from_custom_fields(project: &Project) -> Self {
        let mut out = Self::new();
        for (index, task) in project.tasks.iter().enumerate() {
            let read = |number: u8| {
                parse_duration(&project.custom_value(index, Slot::new(CustomKind::Duration, number)))
                    .map(|(minutes, _)| minutes)
            };
            if let (Some(o), Some(m), Some(p)) = (
                read(OPTIMISTIC_FIELD),
                read(MOST_LIKELY_FIELD),
                read(PESSIMISTIC_FIELD),
            ) && let Some(estimate) = ThreePoint::new(o, m, p)
            {
                out.set(task.id, estimate);
            }
        }
        out
    }

    /// Write the estimates into Duration1 to Duration3, so that a plan saved
    /// to a format that only knows Project's own fields keeps them, and a 2003
    /// plan round-trips. Returns how many tasks were written; an estimate for
    /// a task no longer in the plan, or one a lookup list on the field rejects,
    /// is skipped.
    pub fn write_custom_fields(&self, project: &mut Project) -> usize {
        let mut written = 0;
        for (id, estimate) in self.iter() {
            let Some(index) = project.index_of(id) else {
                continue;
            };
            let fields = [
                (OPTIMISTIC_FIELD, estimate.optimistic_minutes),
                (MOST_LIKELY_FIELD, estimate.most_likely_minutes),
                (PESSIMISTIC_FIELD, estimate.pessimistic_minutes),
            ];
            let mut all = true;
            for (number, minutes) in fields {
                all &= project.set_custom_value(
                    index,
                    Slot::new(CustomKind::Duration, number),
                    &format_duration(minutes),
                );
            }
            if all {
                written += 1;
            }
        }
        written
    }

    /// Do what Calculate PERT did: replace each estimated task's duration with
    /// its weighted mean, to the nearest minute. Summary rows are skipped
    /// because their span comes from their children whatever they hold.
    /// Returns how many tasks changed.
    pub fn apply_expected(&self, project: &mut Project, weights: &PertWeights) -> usize {
        self.apply_case(project, PertCase::Expected, weights)
    }

    /// Set every estimated leaf's duration to one of its three cases.
    fn apply_case(&self, project: &mut Project, case: PertCase, weights: &PertWeights) -> usize {
        let mut changed = 0;
        for index in 0..project.tasks.len() {
            if project.is_summary(index) {
                continue;
            }
            let Some(estimate) = self.get(project.tasks[index].id) else {
                continue;
            };
            let minutes = match case {
                PertCase::Optimistic => estimate.optimistic_minutes,
                PertCase::Expected => estimate.expected_minutes(weights).round() as i64,
                PertCase::Pessimistic => estimate.pessimistic_minutes,
            };
            let task = &mut project.tasks[index];
            if task.duration_minutes != minutes {
                task.duration_minutes = minutes;
                changed += 1;
            }
        }
        changed
    }
}

/// Where one task lands in one of the three PERT schedules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PertDates {
    pub task: TaskId,
    pub start: NaiveDateTime,
    pub finish: NaiveDateTime,
}

/// The plan scheduled on one set of durations: what one of Project's three
/// PERT Gantt charts drew.
#[derive(Debug, Clone, PartialEq)]
pub struct PertSchedule {
    pub case: PertCase,
    pub start: NaiveDateTime,
    pub finish: NaiveDateTime,
    /// Working minutes from start to finish on the project calendar.
    pub duration_minutes: i64,
    /// Every row in plan order, summaries included, as the Gantt shows them.
    pub tasks: Vec<PertDates>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PertAnalysis {
    pub optimistic: PertSchedule,
    pub expected: PertSchedule,
    pub pessimistic: PertSchedule,
    /// The square root of the summed variances of the estimated tasks on the
    /// expected schedule's critical path. Tasks without an estimate are
    /// certain and add nothing.
    pub expected_std_dev_minutes: f64,
}

/// Schedule the plan three times, once on each case, without touching it.
///
/// Each case is a full reschedule of a clone, so every rule the scheduler
/// knows, calendars, constraints, link types and lags, applies exactly as it
/// does to the real plan. That is what Project did too: its three PERT Gantts
/// were ordinary schedules built on the Duration1 to Duration3 values.
pub fn pert_analysis(
    project: &Project,
    estimates: &PertEstimates,
    weights: &PertWeights,
) -> Result<PertAnalysis, ScheduleError> {
    let run = |case: PertCase| -> Result<(PertSchedule, Project), ScheduleError> {
        let mut plan = project.clone();
        estimates.apply_case(&mut plan, case, weights);
        let report = schedule(&mut plan)?;
        let tasks = plan
            .tasks
            .iter()
            .map(|task| PertDates {
                task: task.id,
                start: task.scheduled.start,
                finish: task.scheduled.finish,
            })
            .collect();
        Ok((
            PertSchedule {
                case,
                start: report.start,
                finish: report.finish,
                duration_minutes: report.duration_minutes,
                tasks,
            },
            plan,
        ))
    };

    let (optimistic, _) = run(PertCase::Optimistic)?;
    let (expected, expected_plan) = run(PertCase::Expected)?;
    let (pessimistic, _) = run(PertCase::Pessimistic)?;

    let variance: f64 = (0..expected_plan.tasks.len())
        .filter(|&index| !expected_plan.is_summary(index))
        .map(|index| &expected_plan.tasks[index])
        .filter(|task| task.active && task.scheduled.critical)
        .filter_map(|task| estimates.get(task.id))
        .map(|estimate| estimate.std_dev_minutes().powi(2))
        .sum();

    Ok(PertAnalysis {
        optimistic,
        expected,
        pessimistic,
        expected_std_dev_minutes: variance.sqrt(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Link;
    use crate::MINUTES_PER_DAY;
    use chrono::NaiveDate;

    fn monday() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 1, 5)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap()
    }

    fn at(d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 1, d)
            .unwrap()
            .and_hms_opt(h, 0, 0)
            .unwrap()
    }

    /// A then B, finish to start, two days each.
    fn chain() -> (Project, TaskId, TaskId) {
        let mut project = Project::blank(monday());
        let a = project.push_task("A", 2 * MINUTES_PER_DAY);
        let b = project.push_task("B", 2 * MINUTES_PER_DAY);
        project.add_link(Link::finish_to_start(a, b));
        (project, a, b)
    }

    #[test]
    fn the_default_weights_are_project_s_1_4_1() {
        // Project 2003 hand-worked case: 2, 4 and 12 days weighted 1-4-1 is
        // (2 + 16 + 12) / 6 = 5 days.
        let estimate = ThreePoint::new(2 * 480, 4 * 480, 12 * 480).unwrap();
        assert_eq!(estimate.expected_minutes(&PertWeights::default()), 5.0 * 480.0);
        assert_eq!(estimate.std_dev_minutes(), 10.0 * 480.0 / 6.0);
        assert_eq!(estimate.range_minutes(), 10 * 480);
    }

    #[test]
    fn custom_weights_move_the_mean_towards_the_heavier_case() {
        // 1-3-2 leans pessimistic: (2 + 12 + 24) / 6 = 6.33 days.
        let estimate = ThreePoint::new(2 * 480, 4 * 480, 12 * 480).unwrap();
        let weights = PertWeights::new(1.0, 3.0, 2.0).unwrap();
        let expected = estimate.expected_minutes(&weights);
        assert!((expected - 38.0 * 480.0 / 6.0).abs() < 1e-9);
        assert_eq!(weights.shape(), 2.0);
        assert_eq!(PertWeights::default().shape(), 4.0);
    }

    #[test]
    fn impossible_estimates_and_weights_are_refused() {
        assert!(ThreePoint::new(5, 4, 6).is_none());
        assert!(ThreePoint::new(-1, 0, 1).is_none());
        assert!(PertWeights::new(-1.0, 4.0, 1.0).is_none());
        assert!(PertWeights::new(0.0, 0.0, 0.0).is_none());
        assert_eq!(ThreePoint::exact(-3).range_minutes(), 0);
    }

    #[test]
    fn calculate_pert_writes_the_weighted_mean_into_duration() {
        let (mut project, a, b) = chain();
        let mut estimates = PertEstimates::new();
        estimates.set(a, ThreePoint::new(480, 2 * 480, 9 * 480).unwrap());
        assert_eq!(estimates.apply_expected(&mut project, &PertWeights::default()), 1);
        // (1 + 8 + 9) / 6 = 3 days.
        assert_eq!(project.task(a).unwrap().duration_minutes, 3 * 480);
        assert_eq!(project.task(b).unwrap().duration_minutes, 2 * 480);
        // Already there, so a second press changes nothing.
        assert_eq!(estimates.apply_expected(&mut project, &PertWeights::default()), 0);
    }

    #[test]
    fn estimates_round_trip_through_duration1_to_duration3() {
        let (mut project, a, b) = chain();
        let mut estimates = PertEstimates::new();
        estimates.set(a, ThreePoint::new(480, 960, 2400).unwrap());
        estimates.set(b, ThreePoint::exact(90));
        assert_eq!(estimates.write_custom_fields(&mut project), 2);

        let index = project.index_of(a).unwrap();
        assert_eq!(
            project.custom_value(index, Slot::new(CustomKind::Duration, 3)),
            "1 wk",
            "written the way the Duration column shows it"
        );
        assert_eq!(PertEstimates::from_custom_fields(&project), estimates);

        // A row with a blank pessimistic figure is not an estimate.
        project.set_custom_value(index, Slot::new(CustomKind::Duration, 3), "");
        let read = PertEstimates::from_custom_fields(&project);
        assert_eq!(read.len(), 1);
        assert!(read.get(a).is_none());
        assert!(!read.is_empty());

        let mut dropped = estimates.clone();
        assert!(dropped.remove(a).is_some());
        assert_eq!(dropped, read);
    }

    #[test]
    fn the_three_pert_gantts_are_full_schedules() {
        let (project, a, b) = chain();
        let mut estimates = PertEstimates::new();
        estimates.set(a, ThreePoint::new(480, 2 * 480, 9 * 480).unwrap());
        estimates.set(b, ThreePoint::new(480, 480, 480 * 7).unwrap());

        let analysis = pert_analysis(&project, &estimates, &PertWeights::default()).unwrap();

        // Optimistic: one day each, Monday and Tuesday.
        assert_eq!(analysis.optimistic.case, PertCase::Optimistic);
        assert_eq!(analysis.optimistic.finish, at(6, 17));
        // Expected: A is 3 days, B is (1 + 4 + 7) / 6 = 2 days, so Friday.
        assert_eq!(analysis.expected.finish, at(9, 17));
        assert_eq!(analysis.expected.duration_minutes, 5 * 480);
        let b_dates = analysis.expected.tasks[1];
        assert_eq!((b_dates.task, b_dates.start), (b, at(8, 8)));
        // Pessimistic: 9 days then 7 days, sixteen working days.
        assert_eq!(analysis.pessimistic.duration_minutes, 16 * 480);
        assert_eq!(analysis.pessimistic.start, monday());

        // Both tasks sit on the critical path: sqrt((8/6)^2 + (6/6)^2) days.
        let sigma = ((8.0f64 * 480.0 / 6.0).powi(2) + (6.0f64 * 480.0 / 6.0).powi(2)).sqrt();
        assert!((analysis.expected_std_dev_minutes - sigma).abs() < 1e-6);

        // Nothing was written back to the plan it was given.
        assert_eq!(project.task(a).unwrap().duration_minutes, 2 * 480);
    }
}

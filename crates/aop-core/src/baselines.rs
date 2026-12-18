//! Baselines 0 to 10 and interim plans, the way Project's Set Baseline and
//! Clear Baseline dialogs handle them.
//!
//! A baseline is a full snapshot of a task: start, finish, duration, work and
//! cost. An interim plan keeps only the start and finish, which is all Project
//! copies into Start1/Finish1 to Start10/Finish10. Both are saved per task, so
//! the dialogs' "Entire project" and "Selected tasks" choices are the same
//! operation over a different set of rows.
//!
//! The one subtlety is summary rows when only some tasks are baselined.
//! Project leaves a summary's baseline alone unless told otherwise, because a
//! planner re-baselining one approved change does not want the phase above it
//! silently rewritten. The two roll-up options are how they ask for it, and
//! `RollUp` carries them.

use chrono::NaiveDateTime;

use crate::model::{Baseline, Project, Task};
use crate::parity::{InterimPlan, BASELINE_COUNT, INTERIM_COUNT};

/// Which rows an operation touches: the dialog's "For" choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope<'a> {
    EntireProject,
    /// Row indices into `Project::tasks`. Out of range rows are ignored.
    Selected(&'a [usize]),
}

/// Set Baseline's "Roll up baselines" options. Only meaningful for
/// `Scope::Selected`: Project greys them out for the entire project, where
/// every summary is snapshotted anyway.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RollUp {
    /// "To all summary tasks": every summary above a selected task has its
    /// baseline worked out again from its subtasks' baselines, so the phase
    /// totals include the change just baselined.
    pub to_all_summary_tasks: bool,
    /// "From subtasks into selected summary task(s)": a selected summary takes
    /// its baseline from its subtasks' baselines instead of from its own
    /// current figures.
    pub from_subtasks_into_selected_summaries: bool,
}

/// Where Set Interim Plan's "Copy" reads from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterimSource {
    /// The current scheduled start and finish: Project's "Start/Finish".
    Current,
    /// Baseline start and finish, 0 for plain Baseline up to 10.
    Baseline(usize),
    /// Another interim plan, 0 for Start1/Finish1 up to 9.
    Interim(usize),
}

/// How far a task has moved from one of its baselines.
///
/// Project's variance fields, each "current minus baseline", so a positive
/// figure is later, longer or dearer than planned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Variances {
    /// Working minutes between baseline start and current start, on the
    /// task's own calendar.
    pub start_minutes: i64,
    pub finish_minutes: i64,
    pub duration_minutes: i64,
    pub work_minutes: i64,
    pub cost: f64,
}

/// What a baseline of this task saved now would hold.
pub fn snapshot(task: &Task) -> Baseline {
    Baseline {
        start: task.scheduled.start,
        finish: task.scheduled.finish,
        duration_minutes: task.scheduled.duration_minutes,
        work_minutes: task.scheduled.work_minutes,
        cost: task.scheduled.cost,
    }
}

/// Set Baseline: save baseline `slot` (0 is plain Baseline, 1 to 10 are
/// Baseline1 to Baseline10) for the rows in `scope`.
///
/// Saving over a baseline that already holds values replaces them, as Project
/// does after asking. A slot past 10 is ignored.
pub fn set_baseline(project: &mut Project, slot: usize, scope: Scope, roll_up: RollUp) {
    if slot >= BASELINE_COUNT {
        return;
    }
    let rows = project.tasks.len();
    let selected = match scope {
        Scope::EntireProject => {
            for task in &mut project.tasks {
                task.baselines[slot] = Some(snapshot(task));
            }
            return;
        }
        Scope::Selected(indices) => marks(rows, indices),
    };

    let summary: Vec<bool> = (0..rows).map(|index| project.is_summary(index)).collect();
    let parent = parents(project);

    // Which summaries take their baseline from their subtasks rather than
    // from their own figures.
    let mut roll = vec![false; rows];
    for index in 0..rows {
        if !selected[index] {
            continue;
        }
        if summary[index] && roll_up.from_subtasks_into_selected_summaries {
            roll[index] = true;
        } else {
            let task = &mut project.tasks[index];
            task.baselines[slot] = Some(snapshot(task));
        }
    }
    if roll_up.to_all_summary_tasks {
        // Bottom up, so marking every ancestor costs one pass rather than a
        // walk to the top from every selected row.
        let mut below = vec![false; rows];
        for index in (0..rows).rev() {
            if (selected[index] || below[index])
                && let Some(up) = parent[index]
            {
                below[up] = true;
            }
        }
        for index in 0..rows {
            roll[index] |= below[index] && summary[index];
        }
    }
    roll_up_summaries(project, slot, &roll, &parent);
}

/// Clear Baseline: empty baseline `slot` for the rows in `scope`. Project
/// clears without rolling anything up, so neither does this.
pub fn clear_baseline(project: &mut Project, slot: usize, scope: Scope) {
    if slot >= BASELINE_COUNT {
        return;
    }
    for_each(project, scope, |task| task.baselines[slot] = None);
}

/// Set Interim Plan: copy a start and finish into Start`into + 1` /
/// Finish`into + 1` for the rows in `scope`.
///
/// Where the source is empty for a task, a baseline it never had, the interim
/// ends up empty too. That is Project's NA being copied across, and it keeps
/// an interim from claiming a date nobody saved.
pub fn set_interim(project: &mut Project, source: InterimSource, into: usize, scope: Scope) {
    if into >= INTERIM_COUNT {
        return;
    }
    for_each(project, scope, |task| {
        task.interims[into] = match source {
            InterimSource::Current => Some(InterimPlan {
                start: task.scheduled.start,
                finish: task.scheduled.finish,
            }),
            InterimSource::Baseline(slot) => task
                .baselines
                .get(slot)
                .copied()
                .flatten()
                .map(|b| InterimPlan { start: b.start, finish: b.finish }),
            InterimSource::Interim(slot) => task.interims.get(slot).copied().flatten(),
        };
    });
}

/// Clear Baseline's interim half: empty Start`slot + 1`/Finish`slot + 1`.
pub fn clear_interim(project: &mut Project, slot: usize, scope: Scope) {
    if slot >= INTERIM_COUNT {
        return;
    }
    for_each(project, scope, |task| task.interims[slot] = None);
}

/// How far row `index` has moved from baseline `slot`, or `None` when it has
/// no such baseline. Project shows a variance against a missing baseline as
/// blank rather than zero, and so should anything reading this.
pub fn variances(project: &Project, index: usize, slot: usize) -> Option<Variances> {
    let task = project.tasks.get(index)?;
    let baseline = task.baselines.get(slot).copied().flatten()?;
    // Start and finish variance are spans of working time, so they are
    // measured in the time this task is worked in, as Project measures them.
    let calendar = crate::effective::effective_calendar(project, index);
    Some(Variances {
        start_minutes: calendar.work_minutes_between(baseline.start, task.scheduled.start),
        finish_minutes: calendar.work_minutes_between(baseline.finish, task.scheduled.finish),
        duration_minutes: task.scheduled.duration_minutes - baseline.duration_minutes,
        work_minutes: task.scheduled.work_minutes - baseline.work_minutes,
        cost: task.scheduled.cost - baseline.cost,
    })
}

// ---- internals ---------------------------------------------------------

fn marks(rows: usize, indices: &[usize]) -> Vec<bool> {
    let mut marked = vec![false; rows];
    for &index in indices {
        if let Some(mark) = marked.get_mut(index) {
            *mark = true;
        }
    }
    marked
}

fn for_each(project: &mut Project, scope: Scope, mut apply: impl FnMut(&mut Task)) {
    match scope {
        Scope::EntireProject => project.tasks.iter_mut().for_each(apply),
        Scope::Selected(indices) => {
            for &index in indices {
                if let Some(task) = project.tasks.get_mut(index) {
                    apply(task);
                }
            }
        }
    }
}

/// Each row's summary, in one pass over the outline with a stack of the open
/// summaries. `Project::parent_of` scans back from the row, which is fine once
/// and quadratic when asked for every row of a large plan.
fn parents(project: &Project) -> Vec<Option<usize>> {
    let mut parent = Vec::with_capacity(project.tasks.len());
    let mut open: Vec<usize> = Vec::new();
    for (index, task) in project.tasks.iter().enumerate() {
        while open
            .last()
            .is_some_and(|&top| project.tasks[top].outline_level >= task.outline_level)
        {
            open.pop();
        }
        parent.push(open.last().copied());
        open.push(index);
    }
    parent
}

/// What a summary's subtasks' baselines add up to, so far.
#[derive(Clone, Copy)]
struct Totals {
    start: chrono::NaiveDateTime,
    finish: chrono::NaiveDateTime,
    work_minutes: i64,
    cost: f64,
}

/// Work the marked summaries' baselines out from their direct subtasks.
///
/// Project's roll-up: earliest baseline start, latest baseline finish, work
/// and cost summed, plus the summary's own fixed cost, which is a cost of the
/// summary and not of any subtask. Duration is the working time between that
/// start and finish on the project calendar, the calendar summaries follow.
/// Subtasks with no baseline in this slot contribute nothing, which is also
/// Project's reading of NA.
///
/// Walked from the bottom: every subtask of a row sits below it, so by the
/// time a summary is reached each subtask's own baseline, rolled up or not, is
/// final and has been added in.
fn roll_up_summaries(project: &mut Project, slot: usize, roll: &[bool], parent: &[Option<usize>]) {
    let mut totals: Vec<Option<Totals>> = vec![None; project.tasks.len()];
    for index in (0..project.tasks.len()).rev() {
        if roll[index]
            && let Some(sum) = totals[index]
        {
            let duration_minutes = project.calendar.work_minutes_between(sum.start, sum.finish);
            let task = &mut project.tasks[index];
            task.baselines[slot] = Some(Baseline {
                start: sum.start,
                finish: sum.finish,
                duration_minutes,
                work_minutes: sum.work_minutes,
                cost: sum.cost + task.fixed_cost,
            });
        }
        let (Some(up), Some(own)) = (parent[index], project.tasks[index].baselines[slot]) else {
            continue;
        };
        totals[up] = Some(match totals[up] {
            None => Totals {
                start: own.start,
                finish: own.finish,
                work_minutes: own.work_minutes,
                cost: own.cost,
            },
            Some(sum) => Totals {
                start: sum.start.min(own.start),
                finish: sum.finish.max(own.finish),
                work_minutes: sum.work_minutes + own.work_minutes,
                cost: sum.cost + own.cost,
            },
        });
    }
}

/// Project Information > Statistics: the plan's start and finish, duration,
/// work and cost as scheduled now, as baselined, as done so far and as left,
/// laid out the way Project's Project Statistics dialog lays them out.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectStatistics {
    pub current: (NaiveDateTime, NaiveDateTime),
    pub baseline: Option<(NaiveDateTime, NaiveDateTime)>,
    pub actual: (Option<NaiveDateTime>, Option<NaiveDateTime>),
    /// Start and finish variance in working minutes, when there is a baseline.
    pub variance: Option<(i64, i64)>,
    /// Duration, work (both minutes) and cost, each as current, baseline,
    /// actual and remaining.
    pub duration: [i64; 4],
    pub work: [i64; 4],
    pub cost: [f64; 4],
    pub percent_complete: u8,
    pub work_complete: u8,
}

pub fn statistics(project: &Project) -> ProjectStatistics {
    let leaves: Vec<&Task> =
        (0..project.tasks.len()).filter(|&i| !project.is_summary(i)).map(|i| &project.tasks[i]).collect();
    let calendar = &project.calendar;
    let start = leaves.iter().map(|t| t.scheduled.start).min().unwrap_or(project.start_date);
    let finish = leaves.iter().map(|t| t.scheduled.finish).max().unwrap_or(start).max(start);
    let span = |a: NaiveDateTime, b: NaiveDateTime| calendar.work_minutes_between(a, b);
    let duration = span(start, finish);

    let baselined: Vec<Baseline> = leaves.iter().filter_map(|t| t.baselines[0]).collect();
    let baseline = (!baselined.is_empty()).then(|| {
        let from = baselined.iter().map(|b| b.start).min().unwrap_or(start);
        let to = baselined.iter().map(|b| b.finish).max().unwrap_or(from).max(from);
        (from, to)
    });
    let signed = |a: NaiveDateTime, b: NaiveDateTime| if b >= a { span(a, b) } else { -span(b, a) };
    let variance = baseline.map(|(from, to)| (signed(from, start), signed(to, finish)));

    let actual_start = leaves.iter().filter_map(|t| t.actual_start).min();
    let done = !leaves.is_empty() && leaves.iter().all(|t| t.actual_finish.is_some());
    let actual_finish = if done { leaves.iter().filter_map(|t| t.actual_finish).max() } else { None };

    let percent = project.percent_complete();
    let actual_duration = duration * percent as i64 / 100;
    let base_duration = baseline.map_or(0, |(a, b)| span(a, b));

    let work = project.total_work_minutes();
    let actual_work: i64 = leaves.iter().map(|t| t.reported_actual_work_minutes()).sum();
    let remaining_work: i64 = leaves.iter().map(|t| t.remaining_work()).sum();
    let base_work: i64 = baselined.iter().map(|b| b.work_minutes).sum();

    let cost = project.total_cost();
    let actual_cost: f64 = leaves.iter().map(|t| t.reported_actual_cost()).sum();
    let base_cost: f64 = baselined.iter().map(|b| b.cost).sum();

    ProjectStatistics {
        current: (start, finish),
        baseline,
        actual: (actual_start, actual_finish),
        variance,
        duration: [duration, base_duration, actual_duration, (duration - actual_duration).max(0)],
        work: [work, base_work, actual_work, remaining_work],
        cost: [cost, base_cost, actual_cost, (cost - actual_cost).max(0.0)],
        percent_complete: percent,
        work_complete: if work > 0 { ((actual_work * 100) / work).clamp(0, 100) as u8 } else { 0 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Task;
    use crate::schedule::schedule;
    use chrono::{NaiveDate, NaiveDateTime};

    fn at(d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 8, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    /// A phase of two subtasks, A (2 days) then B (3 days), and a lone C
    /// (1 day) outside the phase, all starting Monday 17 August 2026.
    fn plan() -> Project {
        let mut project = Project::blank(at(17, 8));
        let phase = project.allocate_task_id();
        project.tasks.push(Task::new(phase, "Phase", 0));
        for (name, days) in [("A", 2), ("B", 3)] {
            let id = project.allocate_task_id();
            let mut task = Task::new(id, name, days * 480);
            task.outline_level = 1;
            task.fixed_cost = 100.0 * days as f64;
            project.tasks.push(task);
        }
        let c = project.allocate_task_id();
        project.tasks.push(Task::new(c, "C", 480));
        let (a, b) = (project.tasks[1].id, project.tasks[2].id);
        project.add_link(crate::model::Link::finish_to_start(a, b));
        schedule(&mut project).unwrap();
        project
    }

    #[test]
    fn the_entire_project_snapshots_every_row_into_the_chosen_slot() {
        let mut project = plan();
        set_baseline(&mut project, 3, Scope::EntireProject, RollUp::default());
        for task in &project.tasks {
            assert_eq!(task.baselines[3], Some(snapshot(task)), "{}", task.name);
            assert!(task.baselines[0].is_none(), "other slots are untouched");
        }
        // The phase runs Monday 08:00 to Friday 17:00: five days, A and B.
        assert_eq!(project.tasks[0].baselines[3].unwrap().duration_minutes, 5 * 480);
    }

    #[test]
    fn selected_tasks_leave_their_summary_alone_by_default() {
        let mut project = plan();
        set_baseline(&mut project, 0, Scope::EntireProject, RollUp::default());
        let phase_before = project.tasks[0].baselines[0];

        // B slips a day and only B is re-baselined.
        project.tasks[2].duration_minutes = 4 * 480;
        schedule(&mut project).unwrap();
        set_baseline(&mut project, 0, Scope::Selected(&[2]), RollUp::default());

        assert_eq!(project.tasks[2].baselines[0].unwrap().finish, at(24, 17));
        assert_eq!(project.tasks[0].baselines[0], phase_before);
    }

    #[test]
    fn rolling_up_to_all_summaries_rewrites_the_phase_from_its_subtasks() {
        let mut project = plan();
        set_baseline(&mut project, 0, Scope::EntireProject, RollUp::default());
        project.tasks[2].duration_minutes = 4 * 480;
        schedule(&mut project).unwrap();
        let roll = RollUp { to_all_summary_tasks: true, ..RollUp::default() };
        set_baseline(&mut project, 0, Scope::Selected(&[2]), roll);

        // Hand-worked: A Mon 17 to Tue 18, B now Wed 19 to Mon 24. The phase
        // takes A's start and B's new finish, six working days, and costs
        // what A and B cost: 200 + 300, the phase having no fixed cost.
        let phase = project.tasks[0].baselines[0].unwrap();
        assert_eq!(phase.start, at(17, 8));
        assert_eq!(phase.finish, at(24, 17));
        assert_eq!(phase.duration_minutes, 6 * 480);
        assert_eq!(phase.cost, 500.0);
        // C is outside the phase and was not selected.
        assert_eq!(project.tasks[3].baselines[0].unwrap().finish, at(17, 17));
    }

    #[test]
    fn a_selected_summary_can_take_its_baseline_from_its_subtasks() {
        let mut project = plan();
        // Only the subtasks have a Baseline 2; then the phase alone is
        // selected and told to roll up rather than snapshot itself.
        set_baseline(&mut project, 2, Scope::Selected(&[1, 2]), RollUp::default());
        project.tasks[0].fixed_cost = 50.0;
        let roll = RollUp { from_subtasks_into_selected_summaries: true, ..RollUp::default() };
        set_baseline(&mut project, 2, Scope::Selected(&[0]), roll);
        let phase = project.tasks[0].baselines[2].unwrap();
        assert_eq!(phase.cost, 550.0, "subtasks plus the phase's own fixed cost");
        assert_eq!(phase.finish, at(21, 17));
    }

    #[test]
    fn clearing_empties_only_the_slot_and_rows_asked_for() {
        let mut project = plan();
        set_baseline(&mut project, 1, Scope::EntireProject, RollUp::default());
        set_baseline(&mut project, 10, Scope::EntireProject, RollUp::default());
        clear_baseline(&mut project, 1, Scope::Selected(&[1]));
        assert!(project.tasks[1].baselines[1].is_none());
        assert!(project.tasks[2].baselines[1].is_some());
        assert!(project.tasks[1].baselines[10].is_some());
        clear_baseline(&mut project, 10, Scope::EntireProject);
        assert!(project.tasks.iter().all(|t| t.baselines[10].is_none()));
        // Past Baseline10 there is nothing to set or clear.
        set_baseline(&mut project, 11, Scope::EntireProject, RollUp::default());
        clear_baseline(&mut project, 11, Scope::EntireProject);
    }

    #[test]
    fn interims_copy_from_the_schedule_a_baseline_or_another_interim() {
        let mut project = plan();
        set_interim(&mut project, InterimSource::Current, 0, Scope::EntireProject);
        assert_eq!(project.tasks[1].interims[0].unwrap().finish, at(18, 17));

        // No Baseline 4 anywhere, so copying it leaves Start2/Finish2 empty.
        set_interim(&mut project, InterimSource::Baseline(4), 1, Scope::EntireProject);
        assert!(project.tasks.iter().all(|t| t.interims[1].is_none()));

        set_baseline(&mut project, 4, Scope::Selected(&[2]), RollUp::default());
        set_interim(&mut project, InterimSource::Baseline(4), 1, Scope::Selected(&[2]));
        assert_eq!(project.tasks[2].interims[1].unwrap().start, at(19, 8));

        set_interim(&mut project, InterimSource::Interim(0), 9, Scope::Selected(&[3]));
        assert_eq!(project.tasks[3].interims[9], project.tasks[3].interims[0]);

        clear_interim(&mut project, 0, Scope::EntireProject);
        assert!(project.tasks.iter().all(|t| t.interims[0].is_none()));
        set_interim(&mut project, InterimSource::Current, 10, Scope::EntireProject);
        clear_interim(&mut project, 10, Scope::EntireProject);
    }

    #[test]
    fn variances_are_current_minus_baseline() {
        let mut project = plan();
        set_baseline(&mut project, 5, Scope::EntireProject, RollUp::default());
        assert!(variances(&project, 2, 0).is_none(), "no plain baseline yet");

        // B grows from three days to four and gains 120 of fixed cost.
        project.tasks[2].duration_minutes = 4 * 480;
        project.tasks[2].fixed_cost += 120.0;
        schedule(&mut project).unwrap();

        let b = variances(&project, 2, 5).unwrap();
        assert_eq!(b.start_minutes, 0);
        assert_eq!(b.finish_minutes, 480, "one working day later");
        assert_eq!(b.duration_minutes, 480);
        assert_eq!(b.cost, 120.0);
        assert_eq!(b.work_minutes, 0, "nobody is assigned");
        // C has not moved.
        assert_eq!(variances(&project, 3, 5).unwrap().finish_minutes, 0);
    }

    #[test]
    fn statistics_read_current_baseline_actual_and_remaining() {
        let mut project = plan();
        let before = statistics(&project);
        assert_eq!(before.baseline, None, "no baseline yet");
        assert_eq!(before.current.0, at(17, 8));
        assert_eq!(before.duration[0], 5 * 480, "A then B, with C alongside");
        set_baseline(&mut project, 0, Scope::EntireProject, RollUp::default());
        // Half of C done, and A stretched by a day.
        project.tasks[3].percent_complete = 50;
        project.tasks[1].duration_minutes = 3 * 480;
        schedule(&mut project).unwrap();
        let after = statistics(&project);
        assert_eq!(after.baseline, Some((at(17, 8), at(21, 17))));
        assert_eq!(after.variance, Some((0, 480)), "finishes a working day late");
        assert_eq!(after.duration[1], 5 * 480);
        assert_eq!(after.cost[1], 500.0, "the baselined fixed costs");
        assert!(after.percent_complete > 0 && after.percent_complete < 100);
        assert_eq!(after.actual.1, None, "not finished");
    }

    #[test]
    fn baselines_four_to_nine_each_hold_their_own_snapshot() {
        let mut project = plan();
        // Each slot saved after the plan has slipped one more day, so every
        // slot holds a different finish and every variance differs.
        for slot in 4..=9 {
            set_baseline(&mut project, slot, Scope::EntireProject, RollUp::default());
            project.tasks[3].duration_minutes += 480;
            schedule(&mut project).unwrap();
        }
        for slot in 4..=9 {
            let saved = project.tasks[3].baselines[slot].expect("the slot was set");
            assert_eq!(saved.duration_minutes, (1 + (slot as i64 - 4)) * 480, "slot {slot}");
            let v = variances(&project, 3, slot).expect("a variance against it");
            assert_eq!(v.duration_minutes, (10 - slot as i64) * 480, "slot {slot}");
        }
        for slot in [0, 1, 2, 3, 10] {
            assert!(project.tasks[3].baselines[slot].is_none(), "slot {slot} untouched");
            assert!(variances(&project, 3, slot).is_none(), "no variance without a baseline");
        }
        clear_baseline(&mut project, 6, Scope::EntireProject);
        assert!(project.tasks.iter().all(|t| t.baselines[6].is_none()));
        assert!(project.tasks.iter().all(|t| t.baselines[5].is_some() && t.baselines[7].is_some()));
    }

    #[test]
    fn baselines_four_to_nine_survive_mspdi() {
        let mut project = plan();
        for slot in 4..=9 {
            project.tasks[3].duration_minutes = 480 * (slot as i64 - 3);
            schedule(&mut project).unwrap();
            set_baseline(&mut project, slot, Scope::EntireProject, RollUp::default());
        }
        let xml = crate::mspdi_write::to_xml(&project).expect("writes");
        let back = crate::mspdi::from_xml(&xml).expect("reads");
        let c = back.tasks.iter().find(|t| t.name == "C").expect("C");
        for slot in 4..=9 {
            let saved = c.baselines[slot].expect("kept");
            assert_eq!(saved.duration_minutes, 480 * (slot as i64 - 3), "slot {slot}");
            assert_eq!(saved, project.tasks[3].baselines[slot].unwrap(), "slot {slot}");
        }
    }
}

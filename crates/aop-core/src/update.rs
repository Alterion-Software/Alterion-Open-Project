//! The Update Project command.
//!
//! Microsoft Project puts two quite different operations behind one dialog, and
//! the difference is worth stating plainly because picking the wrong one
//! rewrites a plan's history. "Update work as complete through" asserts that
//! the plan was followed: everything scheduled before the status date is
//! declared done. "Reschedule uncompleted work to start after" asserts the
//! opposite: nothing happened, so work that should have started has to move.
//! They are mutually exclusive for that reason, which is why [`UpdateMode`] is
//! an enum rather than a pair of flags.
//!
//! Neither half moves a date itself. Both write to the fields the planner owns
//! (`percent_complete`, `constraint`, `manual_start`) and then hand the plan
//! back to [`crate::schedule::schedule`]. Links, calendars and summary rollups
//! are the scheduler's business, and a second implementation of them here would
//! drift from the first within a release.
//!
//! ## Working time
//!
//! [`Project`] carries one [`WorkCalendar`], so every proportion below is
//! measured in that calendar's working minutes rather than in calendar days.
//! That is the part that matters: a weekend passing is not progress. There are
//! no per-task or per-resource calendars in the model yet, so a task booked to
//! a night-shift resource is still measured against the plan's calendar.
//!
//! ## Splitting work under way
//!
//! Rescheduling a part-finished task leaves the finished part where it
//! happened and moves only the remainder, drawing the task as two bars with a
//! gap between them, as Microsoft Project does. The task keeps its actual
//! start and gains a Resume date, and the scheduler lays the two pieces out
//! from those. [`Rescheduled`] reports where the remainder picked up.

use chrono::NaiveDateTime;

use crate::calendar::WorkCalendar;
use crate::model::{ConstraintType, Project, Task, TaskId, TaskMode};
use crate::schedule::{ScheduleError, ScheduleReport};

// ------------------------------------------------------------ what to do

/// How much detail "update work as complete" is allowed to invent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionRule {
    /// "Set 0% - 100% complete". A task straddling the date takes the share of
    /// its working duration that has elapsed.
    Proportional,
    /// "Set 0% or 100% complete only". For planners who will not report a
    /// number they did not measure: a task is finished or it is untouched.
    WholeTasksOnly,
}

/// The two halves of the Update Project dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateMode {
    /// Assume the plan was followed up to the date and mark work done.
    Complete(CompletionRule),
    /// Assume nothing happened before the date and move the work that has not
    /// finished so it starts after it.
    RescheduleUncompleted,
}

/// Which rows an update run touches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateScope {
    EntireProject,
    /// Row positions, as the grid numbers them. Naming a summary row means
    /// naming the work under it, since a summary has no progress of its own.
    Rows(Vec<usize>),
}

/// Everything the dialog collects, in one value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOptions {
    pub mode: UpdateMode,
    /// The status date. Read as "through" when completing and as "after" when
    /// rescheduling, exactly as the dialog labels its one date field.
    pub through: NaiveDateTime,
    pub scope: UpdateScope,
    /// Rescheduling only. A manually scheduled task sits where the planner put
    /// it, so moving one is an override rather than a routine update and has
    /// to be asked for. Completion ignores this flag: reporting progress does
    /// not move a date, so there is nothing to override.
    pub move_manually_scheduled: bool,
}

impl UpdateOptions {
    /// "Update work as complete through this date", whole project, in
    /// proportion. The dialog's own defaults.
    pub fn complete_through(through: NaiveDateTime) -> Self {
        Self {
            mode: UpdateMode::Complete(CompletionRule::Proportional),
            through,
            scope: UpdateScope::EntireProject,
            move_manually_scheduled: false,
        }
    }

    /// "Reschedule uncompleted work to start after this date", whole project.
    pub fn reschedule_after(after: NaiveDateTime) -> Self {
        Self {
            mode: UpdateMode::RescheduleUncompleted,
            through: after,
            scope: UpdateScope::EntireProject,
            move_manually_scheduled: false,
        }
    }

    /// Switch a completion run to "0% or 100% only". Does nothing to a
    /// rescheduling run, which has no such choice to make.
    pub fn whole_tasks_only(mut self) -> Self {
        if let UpdateMode::Complete(rule) = &mut self.mode {
            *rule = CompletionRule::WholeTasksOnly;
        }
        self
    }

    pub fn for_rows(mut self, rows: impl IntoIterator<Item = usize>) -> Self {
        self.scope = UpdateScope::Rows(rows.into_iter().collect());
        self
    }

    pub fn moving_manually_scheduled(mut self) -> Self {
        self.move_manually_scheduled = true;
        self
    }
}

// ------------------------------------------------------------ what happened

/// Why a row in scope was left alone.
///
/// The dialog gives no feedback at all, which is how planners end up believing
/// an update did nothing when it did something they did not expect. Every
/// candidate that goes untouched says why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Switched off, so the scheduler ignores it and so does this.
    Inactive,
    /// Manually scheduled, and the run was not told to move those.
    ManuallyScheduled,
    /// Scheduled to begin after the date, so no work is claimed for it.
    NotStarted,
    /// Not finished by the date, and the run was told to report nothing in
    /// between.
    NotFinished,
    /// Already fully complete, so there is no remaining work to move.
    AlreadyComplete,
    /// Already starting after the date.
    AlreadyAfterDate,
    /// The update worked out the value the task already held.
    NoChange,
}

impl SkipReason {
    pub fn label(self) -> &'static str {
        match self {
            SkipReason::Inactive => "Inactive",
            SkipReason::ManuallyScheduled => "Manually scheduled",
            SkipReason::NotStarted => "Not started by that date",
            SkipReason::NotFinished => "Not finished by that date",
            SkipReason::AlreadyComplete => "Already complete",
            SkipReason::AlreadyAfterDate => "Already starts after that date",
            SkipReason::NoChange => "Already up to date",
        }
    }
}

/// Progress written onto one task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completed {
    pub index: usize,
    pub id: TaskId,
    pub from: u8,
    pub to: u8,
}

/// Work moved out from behind the status date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rescheduled {
    pub index: usize,
    pub id: TaskId,
    /// Where the task began before the move. Kept because the finished part of
    /// a part-done task really did happen there, and the moved bar no longer
    /// says so.
    pub was_start: NaiveDateTime,
    /// Where it begins now, read back after the scheduler settled the plan, so
    /// this is the date the task actually got rather than the one asked for.
    /// A task already under way keeps its actual start, so this is unchanged
    /// for it.
    pub new_start: NaiveDateTime,
    /// When the unfinished part picks up: the start of the second piece of the
    /// split. Equal to `new_start` for a task that had not begun.
    pub resumes: NaiveDateTime,
    /// Working minutes already reported done, which is the part left behind
    /// before the split.
    pub completed_minutes: i64,
}

impl Rescheduled {
    /// Whether Microsoft Project would have drawn this as a split bar.
    pub fn is_split(&self) -> bool {
        self.completed_minutes > 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Skipped {
    pub index: usize,
    pub id: TaskId,
    pub reason: SkipReason,
}

/// What an update run did, in enough detail for the status bar to say so.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateSummary {
    pub completed: Vec<Completed>,
    pub rescheduled: Vec<Rescheduled>,
    pub skipped: Vec<Skipped>,
    /// The plan as the scheduler left it. An update always ends in a
    /// reschedule, if only so summary rows roll their children's progress up.
    pub schedule: ScheduleReport,
}

impl UpdateSummary {
    /// Rows the run actually wrote to.
    pub fn changed(&self) -> usize {
        self.completed.len() + self.rescheduled.len()
    }

    /// A one-line report, for the status bar.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if !self.completed.is_empty() {
            parts.push(format!("{} updated", self.completed.len()));
        }
        if !self.rescheduled.is_empty() {
            parts.push(format!("{} rescheduled", self.rescheduled.len()));
        }
        if !self.skipped.is_empty() {
            parts.push(format!("{} left alone", self.skipped.len()));
        }
        if parts.is_empty() {
            return "Nothing to update".into();
        }
        format!("{} tasks", parts.join(", "))
    }
}

// ------------------------------------------------------------ the work

/// Rows an update should consider, summary rows already resolved to their work.
///
/// Summary rows never appear in the result. Their progress and their span are
/// both rolled up from their children, so writing to one would be undone by the
/// reschedule at the end of the run. Naming one in a selection therefore means
/// naming the leaves beneath it, which is what a planner picking a phase
/// heading means anyway.
fn rows_in_scope(project: &Project, scope: &UpdateScope) -> Vec<usize> {
    match scope {
        UpdateScope::EntireProject => (0..project.tasks.len())
            .filter(|&index| !project.is_summary(index))
            .collect(),
        UpdateScope::Rows(rows) => {
            let mut out: Vec<usize> = Vec::with_capacity(rows.len());
            for &row in rows {
                if row >= project.tasks.len() {
                    continue;
                }
                if project.is_summary(row) {
                    out.extend(project.leaf_indices(row));
                } else {
                    out.push(row);
                }
            }
            out.sort_unstable();
            out.dedup();
            out
        }
    }
}

/// The percentage a task should report, or why it should be left alone.
fn completion_for(
    calendar: &WorkCalendar,
    task: &Task,
    through: NaiveDateTime,
    rule: CompletionRule,
) -> Result<u8, SkipReason> {
    // Finished by the date under either rule, and a milestone reached by the
    // date lands here too, which is the only sensible reading of a marker.
    if task.scheduled.finish <= through {
        return Ok(100);
    }

    match rule {
        // Nothing between 0 and 100 exists in this mode. An unfinished task is
        // left exactly as it was rather than forced to zero: dropping progress
        // a planner measured and typed in would be the update destroying data
        // rather than adding it.
        CompletionRule::WholeTasksOnly => Err(SkipReason::NotFinished),
        CompletionRule::Proportional => {
            if task.scheduled.start >= through {
                return Err(SkipReason::NotStarted);
            }
            let span = calendar.work_minutes_between(task.scheduled.start, task.scheduled.finish);
            if span <= 0 {
                // A marker has no span to take a share of, and its finish is
                // after the date, so it has not been reached.
                return Err(SkipReason::NotStarted);
            }
            let elapsed = calendar
                .work_minutes_between(task.scheduled.start, through)
                .max(0);
            // Truncated rather than rounded, and capped below 100, so work
            // still in progress can never read as finished. A planner chasing
            // the last task on a plan should not be told it is done.
            Ok((elapsed * 100 / span).clamp(0, 99) as u8)
        }
    }
}

/// Apply the Update Project command and settle the plan.
///
/// The reschedule at the end is not optional. Completion changes what summary
/// rows must roll up, rescheduling changes what successors are driven by, and
/// both leave the plan half-stated until the scheduler has run. The error is
/// the scheduler's own, which means the plan already had a dependency loop in
/// it before this was called.
pub fn update_project(
    project: &mut Project,
    options: &UpdateOptions,
) -> Result<UpdateSummary, ScheduleError> {
    // Completion is a share of working time, so it has to be measured in the
    // time each task is actually worked in rather than the project's.
    let calendars = crate::effective::EffectiveCalendars::build(project);
    let mut completed = Vec::new();
    let mut rescheduled = Vec::new();
    let mut skipped = Vec::new();

    for index in rows_in_scope(project, &options.scope) {
        let id = project.tasks[index].id;
        if !project.tasks[index].active {
            skipped.push(Skipped {
                index,
                id,
                reason: SkipReason::Inactive,
            });
            continue;
        }

        match options.mode {
            UpdateMode::Complete(rule) => {
                let was = project.tasks[index].percent_complete;
                match completion_for(
                    calendars.for_row(index),
                    &project.tasks[index],
                    options.through,
                    rule,
                ) {
                    Err(reason) => skipped.push(Skipped { index, id, reason }),
                    Ok(percent) if percent == was => skipped.push(Skipped {
                        index,
                        id,
                        reason: SkipReason::NoChange,
                    }),
                    Ok(percent) => {
                        // Project records the dates as it records the
                        // progress: work reported means it began when it was
                        // scheduled to, and finished work ended when it was
                        // scheduled to. The scheduler then holds the task to
                        // them rather than letting a later change upstream
                        // drag finished work into the future.
                        let task = &mut project.tasks[index];
                        task.percent_complete = percent;
                        if percent > 0 && task.actual_start.is_none() {
                            task.actual_start = Some(task.scheduled.start);
                        }
                        if percent >= 100 && task.actual_finish.is_none() {
                            task.actual_finish = Some(task.scheduled.finish);
                        }
                        completed.push(Completed {
                            index,
                            id,
                            from: was,
                            to: percent,
                        });
                    }
                }
            }

            UpdateMode::RescheduleUncompleted => {
                let task = &project.tasks[index];
                let reason = if task.is_complete() {
                    Some(SkipReason::AlreadyComplete)
                } else if task.mode == TaskMode::Manual && !options.move_manually_scheduled {
                    Some(SkipReason::ManuallyScheduled)
                } else if task.scheduled.start >= options.through {
                    Some(SkipReason::AlreadyAfterDate)
                } else {
                    None
                };
                if let Some(reason) = reason {
                    skipped.push(Skipped { index, id, reason });
                    continue;
                }

                let was_start = task.scheduled.start;
                let calendar = calendars.for_row(index);
                // Where the unfinished part has to pick up. Snapping forward
                // matters: a status date of Friday evening means Monday
                // morning, not a slot in the middle of the weekend, and on a
                // task somebody is away for it means the day they are back.
                let resume = calendar.next_working_instant(options.through);
                let span = calendar.work_minutes_between(was_start, task.scheduled.finish);
                let done = span * task.percent_complete.min(100) as i64 / 100;

                let mode = task.mode;
                let task = &mut project.tasks[index];
                if done > 0 {
                    // Project splits a task under way: the part done stays
                    // where it happened, pinned by its actual start, and the
                    // rest resumes after the date. The scheduler draws the
                    // two pieces from the actual start and the Resume field.
                    task.actual_start.get_or_insert(was_start);
                    task.resume = Some(resume);
                } else {
                    if mode == TaskMode::Manual {
                        // A manual task takes its dates from what was typed,
                        // so that is what has to change for it to move at all.
                        task.manual_start = Some(resume);
                    }
                    // Any date constraint already on the task is replaced. The
                    // planner has just said this work did not happen, and a
                    // constraint asserting that it did cannot both be honoured.
                    task.constraint = ConstraintType::StartNoEarlierThan;
                    task.constraint_date = Some(resume);
                }
                let new_start = if done > 0 { was_start } else { resume };

                rescheduled.push(Rescheduled {
                    index,
                    id,
                    was_start,
                    // Filled in properly once the scheduler has spoken.
                    new_start,
                    resumes: resume,
                    completed_minutes: done,
                });
            }
        }
    }

    let report = crate::schedule::schedule(project)?;

    // A constraint is a floor, not an instruction: a predecessor can push a
    // task later still. Reporting the date asked for rather than the date given
    // would have the dialog claim something the plan does not say.
    // The remaining part of a split task picks up where its second piece
    // begins, which a predecessor may have pushed past the date asked for.
    for moved in &mut rescheduled {
        let pieces = crate::schedule::task_pieces(project, moved.index);
        moved.new_start = project.tasks[moved.index].scheduled.start;
        moved.resumes = pieces.get(1).map_or(moved.new_start, |piece| piece.0);
    }

    Ok(UpdateSummary {
        completed,
        rescheduled,
        skipped,
        schedule: report,
    })
}

// ------------------------------------------------------------ Update Tasks
//
// Project's Update Tasks dialog edits one task's progress through five boxes
// that are views of the same two numbers, the duration used and the duration
// left. Whatever is typed into one box, the others are worked out from it the
// way Project works them out, so the dialog can never leave a task saying
// two different things about how far along it is.

/// One task's progress, as the Update Tasks dialog shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskProgress {
    pub percent_complete: u8,
    pub duration_minutes: i64,
    pub actual_duration_minutes: i64,
    pub remaining_duration_minutes: i64,
    pub actual_start: Option<NaiveDateTime>,
    pub actual_finish: Option<NaiveDateTime>,
}

/// What was typed into the Update Tasks dialog. `None` is a box left as the
/// dialog showed it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProgressEdit {
    pub percent_complete: Option<u8>,
    pub actual_duration_minutes: Option<i64>,
    pub remaining_duration_minutes: Option<i64>,
    pub actual_start: Option<NaiveDateTime>,
    pub actual_finish: Option<NaiveDateTime>,
}

/// Why an Update Tasks edit was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressError {
    NoSuchTask,
    /// A summary's progress is its children's, so it has none of its own to
    /// set; Project greys the boxes out for one.
    Summary,
    /// The actual finish was before the actual start.
    FinishBeforeStart,
    /// A duration typed below zero.
    Negative,
}

impl ProgressError {
    pub fn label(self) -> &'static str {
        match self {
            ProgressError::NoSuchTask => "That task no longer exists",
            ProgressError::Summary => "A summary task's progress comes from its subtasks",
            ProgressError::FinishBeforeStart => "The actual finish is before the actual start",
            ProgressError::Negative => "A duration cannot be less than zero",
        }
    }
}

/// The share `actual` is of `duration`, as Project shows it: to the nearest
/// percent, except that work still to do never reads as 100 and work begun
/// never reads as 0.
fn percent_of(actual: i64, duration: i64) -> u8 {
    if duration <= 0 || actual >= duration {
        return 100;
    }
    if actual <= 0 {
        return 0;
    }
    ((actual * 100 + duration / 2) / duration).clamp(1, 99) as u8
}

/// The progress a task holds now, derived the way the scheduler derives it.
pub fn task_progress(project: &Project, index: usize) -> Option<TaskProgress> {
    let task = project.tasks.get(index)?;
    let duration = task.duration_minutes.max(0);
    let actual = task
        .actual_duration_minutes
        .unwrap_or(duration * i64::from(task.percent_complete.min(100)) / 100)
        .max(0);
    let remaining = task.remaining_duration_minutes.unwrap_or(duration - actual).max(0);
    Some(TaskProgress {
        percent_complete: task.percent_complete.min(100),
        duration_minutes: actual + remaining,
        actual_duration_minutes: actual,
        remaining_duration_minutes: remaining,
        actual_start: task.actual_start,
        actual_finish: task.actual_finish,
    })
}

/// Apply an Update Tasks edit to one task. The caller reschedules.
///
/// Project's rules, in the order it applies them:
///
/// * an actual start is taken as typed;
/// * an actual duration sets percent complete to its share of the duration,
///   and one at or past the duration finishes the task and becomes its
///   duration;
/// * a remaining duration keeps the actual duration and makes the duration
///   actual plus remaining, which moves percent complete;
/// * a percent complete on its own sets the actual and remaining durations
///   from the duration;
/// * an actual finish completes the task and makes its duration the working
///   time between its actual start and finish.
///
/// Any progress gives a task an actual start (its scheduled start when none
/// was typed); 100% gives it an actual finish (its scheduled finish); and
/// taking a task back to 0% clears both, as Project resets them to NA.
pub fn update_task(project: &mut Project, index: usize, edit: &ProgressEdit) -> Result<(), ProgressError> {
    let Some(was) = task_progress(project, index) else {
        return Err(ProgressError::NoSuchTask);
    };
    if project.is_summary(index) {
        return Err(ProgressError::Summary);
    }
    if edit.actual_duration_minutes.is_some_and(|m| m < 0) || edit.remaining_duration_minutes.is_some_and(|m| m < 0) {
        return Err(ProgressError::Negative);
    }
    let calendars = crate::effective::EffectiveCalendars::build(project);
    let calendar = calendars.for_row(index).clone();
    let task = &mut project.tasks[index];
    let scheduled = task.scheduled;

    let start = edit.actual_start.or(task.actual_start);
    if let (Some(start), Some(finish)) = (start, edit.actual_finish)
        && finish < start
    {
        return Err(ProgressError::FinishBeforeStart);
    }
    if edit.actual_start.is_some() {
        task.actual_start = edit.actual_start;
    }

    // Work out the new durations and percentage from whichever box was typed.
    let (percent, actual, duration) = match (edit.actual_duration_minutes, edit.remaining_duration_minutes) {
        (Some(actual), Some(remaining)) => (percent_of(actual, actual + remaining), Some(actual), actual + remaining),
        (Some(actual), None) => {
            let duration = was.duration_minutes.max(actual);
            (percent_of(actual, duration), Some(actual), duration)
        }
        (None, Some(remaining)) => {
            let actual = was.actual_duration_minutes;
            (percent_of(actual, actual + remaining), Some(actual), actual + remaining)
        }
        (None, None) => match edit.percent_complete {
            Some(percent) => (percent.min(100), None, was.duration_minutes),
            None => (was.percent_complete, None, was.duration_minutes),
        },
    };
    let durations_typed = edit.actual_duration_minutes.is_some() || edit.remaining_duration_minutes.is_some();
    if durations_typed || edit.percent_complete.is_some() {
        task.duration_minutes = duration;
        task.percent_complete = percent;
        // The actual duration is kept exactly when it was typed or held, so a
        // percentage rounded for display does not drift it; the remaining
        // duration is always duration less actual and so is never stored.
        task.actual_duration_minutes = actual.filter(|minutes| *minutes > 0 && *minutes < duration);
        task.remaining_duration_minutes = None;
    }

    if let Some(finish) = edit.actual_finish {
        let begun = task.actual_start.unwrap_or(scheduled.start).min(finish);
        task.actual_start = Some(begun);
        task.actual_finish = Some(finish);
        task.percent_complete = 100;
        task.duration_minutes = calendar.work_minutes_between(begun, finish).max(0);
        task.actual_duration_minutes = None;
        task.remaining_duration_minutes = None;
        return Ok(());
    }

    match task.percent_complete {
        0 if edit.actual_start.is_none() => {
            task.actual_start = None;
            task.actual_finish = None;
        }
        100 => {
            task.actual_start.get_or_insert(scheduled.start);
            if task.actual_finish.is_none() {
                let begun = task.actual_start.unwrap_or(scheduled.start);
                task.actual_finish = Some(if begun == scheduled.start {
                    scheduled.finish
                } else {
                    calendar.add_minutes(begun, task.duration_minutes)
                });
            }
        }
        _ => {
            task.actual_start.get_or_insert(scheduled.start);
            task.actual_finish = None;
        }
    }
    Ok(())
}

// ------------------------------------------------------------ Move Task
//
// The Task tab's Move menu. Project moves a task that has not started by
// giving it a Start No Earlier Than constraint at the new date (a manually
// scheduled task simply takes the new start), so links still hold: a task
// moved back past its predecessor's finish stays where the link puts it. A
// task under way keeps the part already done where it happened and moves
// only the rest, which splits it. A finished task does not move.

/// One task moved by the Move menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moved {
    pub index: usize,
    pub id: TaskId,
    pub was_start: NaiveDateTime,
    /// Where the moved part begins once the scheduler has settled the plan:
    /// the task's start, or for a task under way where its remainder resumes.
    pub now: NaiveDateTime,
}

/// What a Move Task run did.
#[derive(Debug, Clone, PartialEq)]
pub struct MoveSummary {
    pub moved: Vec<Moved>,
    pub skipped: Vec<Skipped>,
    pub schedule: ScheduleReport,
}

impl MoveSummary {
    pub fn describe(&self) -> String {
        match (self.moved.len(), self.skipped.len()) {
            (0, 0) => "Nothing to move".into(),
            (moved, 0) => format!("{moved} tasks moved"),
            (moved, skipped) => format!("{moved} tasks moved, {skipped} left alone"),
        }
    }
}

/// Where the unfinished part of a task under way picks up now.
fn remainder_start(project: &Project, index: usize) -> NaiveDateTime {
    let pieces = crate::schedule::task_pieces(project, index);
    match pieces.as_slice() {
        [.., last] if pieces.len() > 1 => last.0,
        _ => {
            let task = &project.tasks[index];
            let done = task_progress(project, index).map_or(0, |p| p.actual_duration_minutes);
            let calendars = crate::effective::EffectiveCalendars::build(project);
            calendars
                .for_row(index)
                .add_minutes(task.actual_start.unwrap_or(task.scheduled.start), done)
        }
    }
}

/// Move the rows forward (`by_minutes` above zero) or back (below zero) by
/// that much working time, each on its own calendar, and settle the plan.
pub fn move_tasks(project: &mut Project, rows: &[usize], by_minutes: i64) -> Result<MoveSummary, ScheduleError> {
    let calendars = crate::effective::EffectiveCalendars::build(project);
    let shift = |calendar: &WorkCalendar, at: NaiveDateTime| {
        let moved = if by_minutes >= 0 {
            calendar.add_minutes(at, by_minutes)
        } else {
            calendar.sub_minutes(at, -by_minutes)
        };
        // A start belongs at the beginning of working time, not at the
        // evening a day ended on.
        calendar.next_working_instant(moved)
    };
    let mut moved = Vec::new();
    let mut skipped = Vec::new();
    for index in rows_in_scope(project, &UpdateScope::Rows(rows.to_vec())) {
        let task = &project.tasks[index];
        let id = task.id;
        let reason = if !task.active {
            Some(SkipReason::Inactive)
        } else if task.is_complete() {
            Some(SkipReason::AlreadyComplete)
        } else {
            None
        };
        if let Some(reason) = reason {
            skipped.push(Skipped { index, id, reason });
            continue;
        }
        let calendar = calendars.for_row(index);
        let was_start = task.scheduled.start;
        if task.actual_start.is_some() {
            // Only the part still to do moves. It cannot move back before the
            // work already done ends.
            let picks_up = remainder_start(project, index);
            let done = task_progress(project, index).map_or(0, |p| p.actual_duration_minutes);
            let floor = calendar.add_minutes(project.tasks[index].actual_start.unwrap_or(was_start), done);
            let resume = shift(calendar, picks_up).max(floor);
            let task = &mut project.tasks[index];
            task.resume = (resume > floor).then_some(resume);
            task.stop = None;
            moved.push(Moved { index, id, was_start: picks_up, now: resume });
            continue;
        }
        let new_start = shift(calendar, was_start);
        let task = &mut project.tasks[index];
        if task.mode == TaskMode::Manual {
            task.manual_start = Some(new_start);
        } else {
            task.constraint = ConstraintType::StartNoEarlierThan;
            task.constraint_date = Some(new_start);
        }
        moved.push(Moved { index, id, was_start, now: new_start });
    }
    let schedule = crate::schedule::schedule(project)?;
    for row in &mut moved {
        let pieces = crate::schedule::task_pieces(project, row.index);
        let task = &project.tasks[row.index];
        row.now = if task.actual_start.is_some() {
            pieces.last().map_or(task.scheduled.start, |piece| piece.0)
        } else {
            task.scheduled.start
        };
    }
    Ok(MoveSummary { moved, skipped, schedule })
}

// ------------------------------------------------------------ Move Project
//
// Project > Move Project. Every date a planner typed shifts by the same
// stretch of time as the project start, so the plan keeps its shape: the
// project start, constraint dates, the starts of manually scheduled tasks,
// actual dates, stops and resumes, and the deadlines when asked. Baselines
// and interim plans are not moved: they record what the plan said when they
// were taken, which moving the plan does not change.

/// What Move Project changed.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectMoved {
    /// How far everything moved, forward when positive.
    pub shift: chrono::Duration,
    pub constraints: usize,
    pub deadlines: usize,
    pub schedule: ScheduleReport,
}

/// Move the whole plan so it starts at `new_start`.
pub fn move_project(
    project: &mut Project,
    new_start: NaiveDateTime,
    move_deadlines: bool,
) -> Result<ProjectMoved, ScheduleError> {
    let shift = new_start - project.start_date;
    let by = |at: &mut Option<NaiveDateTime>| {
        if let Some(at) = at {
            *at += shift;
        }
    };
    project.start_date = new_start;
    if project.schedule_from == crate::model::ScheduleFrom::ProjectFinishDate {
        project.finish_date += shift;
    }
    let (mut constraints, mut deadlines) = (0, 0);
    for task in &mut project.tasks {
        if task.constraint_date.is_some() {
            constraints += 1;
        }
        by(&mut task.constraint_date);
        by(&mut task.manual_start);
        by(&mut task.actual_start);
        by(&mut task.actual_finish);
        by(&mut task.stop);
        by(&mut task.resume);
        if move_deadlines && task.deadline.is_some() {
            deadlines += 1;
            by(&mut task.deadline);
        }
    }
    let schedule = crate::schedule::schedule(project)?;
    Ok(ProjectMoved { shift, constraints, deadlines, schedule })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Link, LinkType};
    use chrono::NaiveDate;

    fn at(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, 0, 0)
            .unwrap()
    }

    /// Finish-to-start chain from Monday 5 January 2026, 08:00.
    fn chain(durations: &[i64]) -> Project {
        let mut project = Project::blank(at(2026, 1, 5, 8));
        project.tasks.clear();
        let mut previous = None;
        for (position, minutes) in durations.iter().enumerate() {
            let id = project.allocate_task_id();
            project
                .tasks
                .push(Task::new(id, format!("Task {}", position + 1), *minutes));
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
        crate::schedule::schedule(&mut project).unwrap();
        project
    }

    /// A phase heading with two one day tasks running back to back beneath it.
    ///
    /// Built separately from `chain` because a link naming a summary is
    /// expanded onto that summary's own leaves, which would have the phase
    /// depending on its own children.
    fn phase() -> Project {
        let mut project = Project::blank(at(2026, 1, 5, 8));
        project.tasks.clear();
        for (level, name, minutes) in [(0u16, "Phase", 0i64), (1, "One", 480), (1, "Two", 480)] {
            let id = project.allocate_task_id();
            let mut task = Task::new(id, name, minutes);
            task.outline_level = level;
            project.tasks.push(task);
        }
        project.links.push(Link::finish_to_start(
            project.tasks[1].id,
            project.tasks[2].id,
        ));
        crate::schedule::schedule(&mut project).unwrap();
        project
    }

    fn reason(summary: &UpdateSummary, index: usize) -> Option<SkipReason> {
        summary
            .skipped
            .iter()
            .find(|row| row.index == index)
            .map(|row| row.reason)
    }

    // ---- completing work ------------------------------------------------

    #[test]
    fn a_task_finished_before_the_date_is_fully_complete() {
        // One day each from Monday: task one ends Monday 17:00.
        let mut project = chain(&[480, 480, 480]);
        let summary =
            update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 6, 17)))
                .unwrap();

        assert_eq!(project.tasks[0].percent_complete, 100);
        assert_eq!(project.tasks[1].percent_complete, 100);
        assert_eq!(summary.completed.len(), 2);
    }

    #[test]
    fn a_task_straddling_the_date_takes_the_share_that_has_elapsed() {
        // A two day task from Monday, measured at the end of Monday.
        let mut project = chain(&[960]);
        update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 5, 17))).unwrap();
        assert_eq!(project.tasks[0].percent_complete, 50);
    }

    #[test]
    fn a_straddling_task_never_quite_reads_as_finished() {
        // An hour short of the end of a two day task. Rounding to the nearest
        // percent would report 100 on work still going on, which is the one
        // answer a planner cannot act on.
        let mut project = chain(&[960]);
        update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 6, 16))).unwrap();
        assert_eq!(project.tasks[0].percent_complete, 93);
    }

    #[test]
    fn the_share_counts_working_time_and_not_the_wall_clock() {
        // Two days of work from Friday morning, measured on Monday morning.
        // A weekend passing is not work getting done.
        let mut project = Project::blank(at(2026, 1, 9, 8));
        project.tasks.clear();
        let id = project.allocate_task_id();
        project.tasks.push(Task::new(id, "Over the weekend", 960));
        crate::schedule::schedule(&mut project).unwrap();

        update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 12, 8))).unwrap();
        assert_eq!(project.tasks[0].percent_complete, 50);
    }

    #[test]
    fn a_task_starting_after_the_date_is_left_at_nothing() {
        let mut project = chain(&[480, 480, 480]);
        let summary =
            update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 5, 17)))
                .unwrap();

        assert_eq!(project.tasks[2].percent_complete, 0);
        assert_eq!(reason(&summary, 2), Some(SkipReason::NotStarted));
    }

    #[test]
    fn whole_tasks_only_reports_nothing_in_between() {
        let mut project = chain(&[480, 960]);
        let summary = update_project(
            &mut project,
            &UpdateOptions::complete_through(at(2026, 1, 6, 17)).whole_tasks_only(),
        )
        .unwrap();

        assert_eq!(project.tasks[0].percent_complete, 100, "it finished Monday");
        assert_eq!(
            project.tasks[1].percent_complete, 0,
            "it runs to Wednesday, so nothing is claimed for it"
        );
        assert_eq!(reason(&summary, 1), Some(SkipReason::NotFinished));
    }

    #[test]
    fn whole_tasks_only_does_not_wipe_progress_a_planner_typed_in() {
        // Forcing an unfinished task to zero would have the update destroying
        // a measurement rather than adding one.
        let mut project = chain(&[960]);
        project.tasks[0].percent_complete = 30;
        update_project(
            &mut project,
            &UpdateOptions::complete_through(at(2026, 1, 5, 17)).whole_tasks_only(),
        )
        .unwrap();
        assert_eq!(project.tasks[0].percent_complete, 30);
    }

    #[test]
    fn a_milestone_is_reached_or_it_is_not() {
        // The marker follows a task ending Monday evening, so it sits at
        // Tuesday morning: a finish-to-start successor cannot begin inside a
        // day that has already ended.
        let mut project = chain(&[480, 0]);
        assert!(project.is_marker(1));
        assert_eq!(project.tasks[1].scheduled.finish, at(2026, 1, 6, 8));

        update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 6, 8))).unwrap();
        assert_eq!(
            project.tasks[1].percent_complete, 100,
            "the date reaches the marker, and a marker has no half way"
        );

        let mut project = chain(&[480, 0]);
        let summary =
            update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 5, 12)))
                .unwrap();
        assert_eq!(project.tasks[1].percent_complete, 0);
        assert_eq!(reason(&summary, 1), Some(SkipReason::NotStarted));
    }

    #[test]
    fn an_update_can_be_limited_to_the_rows_picked() {
        let mut project = chain(&[480, 480, 480]);
        update_project(
            &mut project,
            &UpdateOptions::complete_through(at(2026, 1, 9, 17)).for_rows([1]),
        )
        .unwrap();

        assert_eq!(project.tasks[0].percent_complete, 0, "not picked");
        assert_eq!(project.tasks[1].percent_complete, 100);
        assert_eq!(project.tasks[2].percent_complete, 0, "not picked");
    }

    #[test]
    fn picking_a_phase_heading_picks_the_work_under_it() {
        let mut project = phase();
        let summary = update_project(
            &mut project,
            &UpdateOptions::complete_through(at(2026, 1, 9, 17)).for_rows([0]),
        )
        .unwrap();

        assert!(project.is_summary(0));
        assert_eq!(summary.completed.len(), 2, "both children, not the heading");
        assert!(summary.completed.iter().all(|row| row.index != 0));
    }

    #[test]
    fn an_inactive_task_is_left_alone_and_says_so() {
        let mut project = chain(&[480, 480]);
        project.tasks[1].active = false;
        let summary =
            update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 9, 17)))
                .unwrap();
        assert_eq!(reason(&summary, 1), Some(SkipReason::Inactive));
        assert_eq!(project.tasks[1].percent_complete, 0);
    }

    // ---- summary rows ---------------------------------------------------

    #[test]
    fn a_summary_row_keeps_the_rollup_of_its_children() {
        // Its progress is its children's. Writing to it directly would be
        // undone by the reschedule at the end of the run anyway, so the run
        // must not claim to have set it either.
        let mut project = phase();
        // A stale figure sitting on the heading, to prove it is recomputed.
        project.tasks[0].percent_complete = 90;

        // The end of Monday: the first child is done, the second has not begun.
        let summary =
            update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 5, 17)))
                .unwrap();

        assert!(project.is_summary(0));
        assert!(
            summary.completed.iter().all(|row| row.index != 0),
            "the heading is never written to directly"
        );
        assert!(summary.skipped.iter().all(|row| row.index != 0));
        assert_eq!(project.tasks[1].percent_complete, 100);
        assert_eq!(project.tasks[2].percent_complete, 0);
        assert_eq!(
            project.tasks[0].percent_complete, 50,
            "one of two equal children done, rolled up rather than the stale 90"
        );
    }

    // ---- rescheduling ---------------------------------------------------

    #[test]
    fn work_that_never_started_moves_wholesale() {
        let mut project = chain(&[480, 480, 480]);
        let after = at(2026, 2, 2, 8);
        let summary = update_project(&mut project, &UpdateOptions::reschedule_after(after)).unwrap();

        assert!(project.tasks.iter().all(|task| task.scheduled.start >= after));
        assert_eq!(summary.rescheduled.len(), 3);
        assert!(
            summary.rescheduled.iter().all(|moved| !moved.is_split()),
            "nothing had started, so nothing is split"
        );
    }

    #[test]
    fn a_part_finished_task_leaves_only_the_finished_part_behind_the_date() {
        let mut project = chain(&[480, 480, 480]);
        project.tasks[0].percent_complete = 50;
        let after = at(2026, 2, 2, 8);
        let summary = update_project(&mut project, &UpdateOptions::reschedule_after(after)).unwrap();

        let moved = summary
            .rescheduled
            .iter()
            .find(|row| row.index == 0)
            .expect("the part finished task moved");
        assert!(moved.is_split());
        assert_eq!(moved.completed_minutes, 240);
        assert_eq!(moved.was_start, at(2026, 1, 5, 8), "where it really began");

        // MSP reference: the half day done stays on Mon 5 Jan, 08:00 to
        // 12:00, and the other half resumes on the status date, Mon 2 Feb.
        assert_eq!(project.tasks[0].scheduled.start, at(2026, 1, 5, 8), "the start stands");
        assert_eq!(moved.new_start, at(2026, 1, 5, 8));
        assert_eq!(moved.resumes, after);
        assert_eq!(
            crate::schedule::task_pieces(&project, 0),
            vec![(at(2026, 1, 5, 8), at(2026, 1, 5, 12)), (after, at(2026, 2, 2, 12))]
        );
        assert_eq!(project.tasks[0].scheduled.duration_minutes, 480, "gaps are not duration");
        assert_eq!(project.tasks[0].percent_complete, 50, "progress is untouched");
        assert!(project.tasks[1].scheduled.start >= after, "and successors follow");
    }

    #[test]
    fn a_finished_task_is_not_moved() {
        let mut project = chain(&[480, 480]);
        project.tasks[0].percent_complete = 100;
        let was = project.tasks[0].scheduled.start;

        let summary =
            update_project(&mut project, &UpdateOptions::reschedule_after(at(2026, 2, 2, 8)))
                .unwrap();
        assert_eq!(project.tasks[0].scheduled.start, was);
        assert_eq!(reason(&summary, 0), Some(SkipReason::AlreadyComplete));
    }

    #[test]
    fn a_task_already_starting_after_the_date_is_not_touched() {
        let mut project = chain(&[480, 480]);
        let summary =
            update_project(&mut project, &UpdateOptions::reschedule_after(at(2026, 1, 5, 8)))
                .unwrap();
        assert_eq!(reason(&summary, 0), Some(SkipReason::AlreadyAfterDate));
        assert_eq!(reason(&summary, 1), Some(SkipReason::AlreadyAfterDate));
        assert!(summary.rescheduled.is_empty());
    }

    #[test]
    fn rescheduling_snaps_a_date_in_non_working_time_forward() {
        // Friday evening means Monday morning, not a slot in the weekend.
        let mut project = chain(&[480]);
        update_project(&mut project, &UpdateOptions::reschedule_after(at(2026, 1, 9, 18))).unwrap();
        assert_eq!(project.tasks[0].scheduled.start, at(2026, 1, 12, 8));
    }

    // ---- manually scheduled work ----------------------------------------

    #[test]
    fn a_manually_scheduled_task_is_not_moved_unless_asked() {
        let mut project = Project::blank(at(2026, 1, 5, 8));
        project.tasks.clear();
        let id = project.allocate_task_id();
        let mut task = Task::new(id, "Pinned by hand", 480);
        task.mode = TaskMode::Manual;
        task.manual_start = Some(at(2026, 1, 6, 8));
        project.tasks.push(task);
        crate::schedule::schedule(&mut project).unwrap();

        let summary =
            update_project(&mut project, &UpdateOptions::reschedule_after(at(2026, 2, 2, 8)))
                .unwrap();
        assert_eq!(reason(&summary, 0), Some(SkipReason::ManuallyScheduled));
        assert_eq!(project.tasks[0].scheduled.start, at(2026, 1, 6, 8));
        assert_eq!(project.tasks[0].constraint_date, None, "nothing was written");

        let summary = update_project(
            &mut project,
            &UpdateOptions::reschedule_after(at(2026, 2, 2, 8)).moving_manually_scheduled(),
        )
        .unwrap();
        assert_eq!(summary.rescheduled.len(), 1);
        assert_eq!(project.tasks[0].manual_start, Some(at(2026, 2, 2, 8)));
        assert_eq!(project.tasks[0].scheduled.start, at(2026, 2, 2, 8));
    }

    #[test]
    fn a_manually_scheduled_task_still_reports_progress() {
        // Saying how far along something is does not move a date, so there is
        // nothing here for a manual task to be protected from.
        let mut project = Project::blank(at(2026, 1, 5, 8));
        project.tasks.clear();
        let id = project.allocate_task_id();
        let mut task = Task::new(id, "Pinned by hand", 480);
        task.mode = TaskMode::Manual;
        task.manual_start = Some(at(2026, 1, 5, 8));
        project.tasks.push(task);
        crate::schedule::schedule(&mut project).unwrap();

        update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 5, 17))).unwrap();
        assert_eq!(project.tasks[0].percent_complete, 100);
        assert_eq!(project.tasks[0].manual_start, Some(at(2026, 1, 5, 8)));
    }

    // ---- reporting ------------------------------------------------------

    #[test]
    fn a_run_that_changes_nothing_says_so_rather_than_looking_broken() {
        let mut project = chain(&[480]);
        let summary =
            update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 1, 8)))
                .unwrap();
        assert_eq!(summary.changed(), 0);
        assert_eq!(summary.skipped.len(), 1);
        assert!(summary.describe().contains("left alone"));
    }

    // ---- Update Tasks -----------------------------------------------------

    fn settle(project: &mut Project) {
        crate::schedule::schedule(project).unwrap();
    }

    #[test]
    fn a_percentage_alone_derives_both_durations_and_the_actual_start() {
        let mut project = chain(&[960]);
        update_task(&mut project, 0, &ProgressEdit { percent_complete: Some(50), ..Default::default() }).unwrap();
        settle(&mut project);
        let progress = task_progress(&project, 0).unwrap();
        assert_eq!(progress.actual_duration_minutes, 480);
        assert_eq!(progress.remaining_duration_minutes, 480);
        assert_eq!(project.tasks[0].actual_start, Some(at(2026, 1, 5, 8)), "work reported means it began");
        assert_eq!(project.tasks[0].actual_finish, None);
    }

    #[test]
    fn an_actual_duration_sets_the_share_of_the_duration_used() {
        let mut project = chain(&[960]);
        update_task(&mut project, 0, &ProgressEdit { actual_duration_minutes: Some(240), ..Default::default() })
            .unwrap();
        assert_eq!(project.tasks[0].percent_complete, 25);
        assert_eq!(project.tasks[0].duration_minutes, 960, "the duration stands");
        assert_eq!(task_progress(&project, 0).unwrap().remaining_duration_minutes, 720);
    }

    #[test]
    fn an_actual_duration_past_the_duration_finishes_the_task_and_becomes_it() {
        // MSP reference: 2d task, Actual Duration 2.5d gives Duration 2.5d,
        // 100% complete, and an actual finish.
        let mut project = chain(&[960]);
        update_task(&mut project, 0, &ProgressEdit { actual_duration_minutes: Some(1200), ..Default::default() })
            .unwrap();
        let task = &project.tasks[0];
        assert_eq!(task.percent_complete, 100);
        assert_eq!(task.duration_minutes, 1200);
        assert!(task.actual_finish.is_some());
    }

    #[test]
    fn a_remaining_duration_keeps_the_work_done_and_re_estimates_the_rest() {
        // MSP reference: 2d task at 50% (1d done), Remaining Duration typed as
        // 2d gives Duration 3d and 33% complete.
        let mut project = chain(&[960]);
        project.tasks[0].percent_complete = 50;
        update_task(&mut project, 0, &ProgressEdit { remaining_duration_minutes: Some(960), ..Default::default() })
            .unwrap();
        let progress = task_progress(&project, 0).unwrap();
        assert_eq!(progress.duration_minutes, 1440);
        assert_eq!(progress.actual_duration_minutes, 480);
        assert_eq!(progress.remaining_duration_minutes, 960);
        assert_eq!(progress.percent_complete, 33);
    }

    #[test]
    fn an_actual_finish_completes_the_task_and_sets_its_duration_from_the_actuals() {
        let mut project = chain(&[960]);
        let edit = ProgressEdit {
            actual_start: Some(at(2026, 1, 5, 8)),
            actual_finish: Some(at(2026, 1, 6, 12)),
            ..Default::default()
        };
        update_task(&mut project, 0, &edit).unwrap();
        settle(&mut project);
        let task = &project.tasks[0];
        assert_eq!(task.percent_complete, 100);
        assert_eq!(task.duration_minutes, 720, "a day and a half of working time");
        assert_eq!(task.scheduled.finish, at(2026, 1, 6, 12), "the bar ends where the work did");
    }

    #[test]
    fn taking_a_task_back_to_nothing_clears_its_actual_dates() {
        let mut project = chain(&[480]);
        update_task(&mut project, 0, &ProgressEdit { percent_complete: Some(100), ..Default::default() }).unwrap();
        assert!(project.tasks[0].actual_finish.is_some());
        update_task(&mut project, 0, &ProgressEdit { percent_complete: Some(0), ..Default::default() }).unwrap();
        assert_eq!(project.tasks[0].actual_start, None);
        assert_eq!(project.tasks[0].actual_finish, None);
    }

    #[test]
    fn update_tasks_refuses_a_summary_and_a_finish_before_the_start() {
        let mut project = phase();
        assert_eq!(
            update_task(&mut project, 0, &ProgressEdit { percent_complete: Some(10), ..Default::default() }),
            Err(ProgressError::Summary)
        );
        let edit = ProgressEdit {
            actual_start: Some(at(2026, 1, 6, 8)),
            actual_finish: Some(at(2026, 1, 5, 8)),
            ..Default::default()
        };
        assert_eq!(update_task(&mut project, 1, &edit), Err(ProgressError::FinishBeforeStart));
        assert_eq!(project.tasks[1].actual_start, None, "nothing was written");
    }

    // ---- Move Task --------------------------------------------------------

    #[test]
    fn moving_a_task_forward_a_day_holds_it_there_with_a_constraint() {
        let mut project = chain(&[480]);
        let summary = move_tasks(&mut project, &[0], 480).unwrap();
        let task = &project.tasks[0];
        assert_eq!(task.scheduled.start, at(2026, 1, 6, 8));
        assert_eq!(task.constraint, ConstraintType::StartNoEarlierThan);
        assert_eq!(task.constraint_date, Some(at(2026, 1, 6, 8)));
        assert_eq!(summary.moved[0].now, at(2026, 1, 6, 8));
    }

    #[test]
    fn a_day_is_a_working_day_so_friday_moves_to_monday() {
        let mut project = Project::blank(at(2026, 1, 9, 8));
        project.tasks.clear();
        let id = project.allocate_task_id();
        project.tasks.push(Task::new(id, "Friday", 480));
        settle(&mut project);
        move_tasks(&mut project, &[0], 480).unwrap();
        assert_eq!(project.tasks[0].scheduled.start, at(2026, 1, 12, 8));
    }

    #[test]
    fn moving_a_task_back_past_its_predecessor_leaves_the_link_in_charge() {
        let mut project = chain(&[480, 480]);
        move_tasks(&mut project, &[1], -480).unwrap();
        assert_eq!(
            project.tasks[1].scheduled.start,
            at(2026, 1, 6, 8),
            "a Start No Earlier Than date is a floor, and the link is higher"
        );
    }

    #[test]
    fn moving_a_task_under_way_moves_only_what_is_left_and_splits_it() {
        let mut project = chain(&[960]);
        update_task(&mut project, 0, &ProgressEdit { percent_complete: Some(50), ..Default::default() }).unwrap();
        settle(&mut project);
        let summary = move_tasks(&mut project, &[0], 480).unwrap();
        assert_eq!(
            crate::schedule::task_pieces(&project, 0),
            vec![(at(2026, 1, 5, 8), at(2026, 1, 5, 17)), (at(2026, 1, 7, 8), at(2026, 1, 7, 17))]
        );
        assert_eq!(summary.moved[0].now, at(2026, 1, 7, 8));
    }

    #[test]
    fn a_finished_task_and_a_manual_one_move_as_project_moves_them() {
        let mut project = chain(&[480, 480]);
        project.tasks[0].percent_complete = 100;
        project.tasks[1].mode = TaskMode::Manual;
        project.tasks[1].manual_start = Some(at(2026, 1, 6, 8));
        settle(&mut project);
        let summary = move_tasks(&mut project, &[0, 1], 2400).unwrap();
        assert_eq!(reason_of(&summary.skipped, 0), Some(SkipReason::AlreadyComplete));
        assert_eq!(project.tasks[1].manual_start, Some(at(2026, 1, 13, 8)), "a week later, start typed");
        assert_eq!(project.tasks[1].constraint, ConstraintType::AsSoonAsPossible);
    }

    fn reason_of(skipped: &[Skipped], index: usize) -> Option<SkipReason> {
        skipped.iter().find(|row| row.index == index).map(|row| row.reason)
    }

    // ---- Move Project -----------------------------------------------------

    #[test]
    fn move_project_shifts_typed_dates_and_deadlines_only_when_asked() {
        let mut project = chain(&[480, 480]);
        project.tasks[1].constraint = ConstraintType::StartNoEarlierThan;
        project.tasks[1].constraint_date = Some(at(2026, 1, 7, 8));
        project.tasks[1].deadline = Some(at(2026, 1, 9, 17));
        project.tasks[0].baselines[0] = Some(crate::model::Baseline {
            start: at(2026, 1, 5, 8),
            finish: at(2026, 1, 5, 17),
            duration_minutes: 480,
            work_minutes: 0,
            cost: 0.0,
        });
        settle(&mut project);

        let mut kept = project.clone();
        let moved = move_project(&mut kept, at(2026, 1, 12, 8), false).unwrap();
        assert_eq!(moved.shift, chrono::Duration::days(7));
        assert_eq!(kept.tasks[0].scheduled.start, at(2026, 1, 12, 8));
        assert_eq!(kept.tasks[1].constraint_date, Some(at(2026, 1, 14, 8)));
        assert_eq!(kept.tasks[1].scheduled.start, at(2026, 1, 14, 8));
        assert_eq!(kept.tasks[1].deadline, Some(at(2026, 1, 9, 17)), "not asked to move");
        assert_eq!(kept.tasks[0].baselines[0].unwrap().start, at(2026, 1, 5, 8), "a baseline is history");

        let moved = move_project(&mut project, at(2026, 1, 12, 8), true).unwrap();
        assert_eq!(moved.deadlines, 1);
        assert_eq!(project.tasks[1].deadline, Some(at(2026, 1, 16, 17)));
    }

    #[test]
    fn an_empty_plan_updates_to_nothing() {
        let mut project = Project::blank(at(2026, 1, 5, 8));
        project.tasks.clear();
        let summary =
            update_project(&mut project, &UpdateOptions::complete_through(at(2026, 1, 5, 17)))
                .unwrap();
        assert_eq!(summary.changed(), 0);
        assert_eq!(summary.describe(), "Nothing to update");
    }
}

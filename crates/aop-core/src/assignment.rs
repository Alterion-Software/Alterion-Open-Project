//! Assignments: Project's rule of three, effort-driven scheduling and work
//! contours.
//!
//! Work is duration times units. Change one of the three and another has to
//! move, and the task type says which: Project's table, which every function
//! below follows, is
//!
//! ```text
//!                   edit duration   edit units   edit work
//!   Fixed Units     work            duration     duration
//!   Fixed Work      units           duration     duration
//!   Fixed Duration  work            work         units
//! ```
//!
//! Effort-driven decides the fourth edit, changing who is on the task. Off,
//! a newcomer brings work of their own. On, the work already there is shared
//! out again, and the task gets shorter (fixed units and work) or everyone's
//! units drop (fixed duration). Fixed work is always effort driven in Project,
//! whatever the flag says, because holding the work is what it means.
//!
//! Only work resources take part. Material and cost resources have no say in
//! how long anything takes.
//!
//! Units here are the assignment's peak, as in Project, so a contour other
//! than flat averages less than its units and does less work in a given span.

use chrono::NaiveDateTime;

use crate::calendar::WorkCalendar;
use crate::model::{Assignment, Project, ResourceId, ResourceKind};
use crate::parity::{TaskType, WorkContour};

// ------------------------------------------------------------ contours

/// The share of peak units each tenth of an assignment works at.
///
/// Project's own table: the span is cut into ten equal parts of working time
/// and each runs at a fixed percentage of the assigned units. Contoured means
/// hours edited by hand; with no timephased data to read here it spreads
/// evenly, which is where a hand edit starts from.
pub fn contour_shape(contour: WorkContour) -> [f64; 10] {
    match contour {
        WorkContour::Flat | WorkContour::Contoured => [1.0; 10],
        WorkContour::BackLoaded => [0.10, 0.15, 0.25, 0.50, 0.50, 0.75, 0.75, 1.0, 1.0, 1.0],
        WorkContour::FrontLoaded => [1.0, 1.0, 1.0, 0.75, 0.75, 0.50, 0.50, 0.25, 0.15, 0.10],
        WorkContour::DoublePeak => [0.25, 0.50, 1.0, 0.50, 0.25, 0.25, 0.50, 1.0, 0.50, 0.25],
        WorkContour::EarlyPeak => [0.25, 0.50, 1.0, 1.0, 0.75, 0.50, 0.50, 0.25, 0.15, 0.10],
        WorkContour::LatePeak => [0.10, 0.15, 0.25, 0.50, 0.50, 0.75, 1.0, 1.0, 0.50, 0.25],
        WorkContour::Bell => [0.10, 0.20, 0.40, 0.80, 1.0, 1.0, 0.80, 0.40, 0.20, 0.10],
        WorkContour::Turtle => [0.25, 0.50, 0.75, 1.0, 1.0, 1.0, 1.0, 0.75, 0.50, 0.25],
    }
}

/// The average share of peak units a contour works at: 60% for back loaded,
/// 50% for a bell. Work over a span is the span times units times this.
pub fn contour_average(contour: WorkContour) -> f64 {
    contour_shape(contour).iter().sum::<f64>() / 10.0
}

/// The share of an assignment's work done between two points of its span.
///
/// `from` and `to` are working minutes from the assignment's start, and the
/// answer is a fraction of its total work: the tenths they cover, each
/// weighted by the contour, partly covered tenths in proportion. Cost and
/// usage views read their buckets through this.
pub fn contour_share(contour: WorkContour, span_minutes: i64, from: i64, to: i64) -> f64 {
    if to <= from {
        return 0.0;
    }
    if span_minutes <= 0 {
        // A marker does whatever work it has at its one instant.
        return if from <= 0 && to > 0 { 1.0 } else { 0.0 };
    }
    let shape = contour_shape(contour);
    let total: f64 = shape.iter().sum();
    let tenth = span_minutes as f64 / 10.0;
    let (from, to) = (from as f64, to as f64);
    shape
        .iter()
        .enumerate()
        .map(|(k, weight)| {
            let lo = k as f64 * tenth;
            let hi = lo + tenth;
            let covered = (to.min(hi) - from.max(lo)).max(0.0);
            covered / tenth * weight / total
        })
        .sum()
}

/// An assignment's work in each bucket between consecutive `boundaries`.
///
/// The assignment runs from `start` to `finish` on `calendar`. Buckets are
/// placed in working time, so a weekend bucket gets nothing and a bucket
/// half outside the span gets only the half inside. The result has one entry
/// fewer than `boundaries`.
pub fn timephased_work(
    calendar: &WorkCalendar,
    start: NaiveDateTime,
    finish: NaiveDateTime,
    work_minutes: i64,
    contour: WorkContour,
    boundaries: &[NaiveDateTime],
) -> Vec<f64> {
    let span = calendar.work_minutes_between(start, finish);
    let offset = |at: NaiveDateTime| calendar.work_minutes_between(start, at.clamp(start, finish));
    boundaries
        .windows(2)
        .map(|pair| {
            work_minutes as f64 * contour_share(contour, span, offset(pair[0]), offset(pair[1]))
        })
        .collect()
}

// ------------------------------------------------------------ the triangle

/// Whether sharing the work out again is what a change of people does.
///
/// Fixed work is effort driven in Project with no way to turn it off.
pub fn is_effort_driven(project: &Project, index: usize) -> bool {
    let task = &project.tasks[index];
    task.effort_driven || task.task_type == TaskType::FixedWork
}

/// Positions in the task's assignment list that hold work resources.
fn work_slots(project: &Project, index: usize) -> Vec<usize> {
    project.tasks[index]
        .assignments
        .iter()
        .enumerate()
        .filter(|(_, a)| is_work(project, a.resource))
        .map(|(slot, _)| slot)
        .collect()
}

fn is_work(project: &Project, resource: ResourceId) -> bool {
    project
        .resource(resource)
        .is_some_and(|r| r.kind == ResourceKind::Work)
}

/// The assignment's units as an average over its span: its peak times its
/// contour's average.
fn rate(assignment: &Assignment) -> f64 {
    assignment.units * contour_average(assignment.contour)
}

/// Total work on a task's work resources, in minutes.
pub fn task_work_minutes(project: &Project, index: usize) -> i64 {
    let task = &project.tasks[index];
    work_slots(project, index)
        .into_iter()
        .map(|slot| task.assignments[slot].work_over(task.duration_minutes))
        .sum()
}

/// Write every work assignment's current work down, so a change to the
/// duration does not drag work that is meant to hold still along with it.
fn hold_work(project: &mut Project, index: usize, slots: &[usize]) {
    let task = &mut project.tasks[index];
    let duration = task.duration_minutes;
    for &slot in slots {
        let work = task.assignments[slot].work_over(duration);
        task.assignments[slot].work_minutes = Some(work);
    }
}

/// The task lasts as long as its longest assignment, each of which lasts its
/// work over its average units. Nothing changes when no work resource is on
/// the task, since there is then nothing to say how long the work takes.
fn duration_from_work(project: &mut Project, index: usize, slots: &[usize]) {
    let task = &mut project.tasks[index];
    let longest = slots
        .iter()
        .map(|&slot| &task.assignments[slot])
        .filter(|a| rate(a) > 0.0)
        .map(|a| a.work_over(task.duration_minutes) as f64 / rate(a))
        .fold(None, |longest: Option<f64>, d| Some(longest.map_or(d, |l| l.max(d))));
    if let Some(minutes) = longest {
        task.duration_minutes = minutes.round() as i64;
    }
}

/// Units that fit `work` into `duration` at the assignment's contour.
fn units_for(assignment: &Assignment, work: i64, duration: i64) -> f64 {
    let average = contour_average(assignment.contour);
    if duration <= 0 || average <= 0.0 {
        return assignment.units;
    }
    work as f64 / (duration as f64 * average)
}

/// Type a new duration.
///
/// Fixed units and fixed duration keep the units, so the work follows the
/// duration. Fixed work keeps the work, so the units do.
pub fn set_duration(project: &mut Project, index: usize, minutes: i64) {
    let minutes = minutes.max(0);
    let slots = work_slots(project, index);
    let task_type = project.tasks[index].task_type;
    if task_type == TaskType::FixedWork && minutes > 0 {
        hold_work(project, index, &slots);
        let task = &mut project.tasks[index];
        for &slot in &slots {
            let assignment = &mut task.assignments[slot];
            let work = assignment.work_over(minutes);
            assignment.units = units_for(assignment, work, minutes);
        }
    } else {
        // Work is derived from the duration again, which is the column's
        // own reading of "duration times units".
        let task = &mut project.tasks[index];
        for &slot in &slots {
            task.assignments[slot].work_minutes = None;
        }
    }
    project.tasks[index].duration_minutes = minutes;
}

/// Type new units on one assignment.
///
/// Fixed duration keeps the duration, so the work follows the units. Fixed
/// units and fixed work keep the work, so the assignment, and with it the
/// task if it was the longest, gets longer or shorter.
pub fn set_units(project: &mut Project, index: usize, slot: usize, units: f64) {
    let units = units.max(0.0);
    let slots = work_slots(project, index);
    if !slots.contains(&slot) {
        if let Some(assignment) = project.tasks[index].assignments.get_mut(slot) {
            assignment.units = units;
        }
        return;
    }
    if project.tasks[index].task_type == TaskType::FixedDuration {
        let task = &mut project.tasks[index];
        task.assignments[slot].units = units;
        task.assignments[slot].work_minutes = None;
        return;
    }
    hold_work(project, index, &slots);
    project.tasks[index].assignments[slot].units = units;
    duration_from_work(project, index, &slots);
}

/// Type new work on one assignment.
///
/// Fixed duration keeps the duration, so the units follow the work. Fixed
/// units and fixed work move the duration instead.
pub fn set_work(project: &mut Project, index: usize, slot: usize, minutes: i64) {
    let minutes = minutes.max(0);
    let slots = work_slots(project, index);
    if !slots.contains(&slot) {
        return;
    }
    if project.tasks[index].task_type == TaskType::FixedDuration {
        let task = &mut project.tasks[index];
        let duration = task.duration_minutes;
        let assignment = &mut task.assignments[slot];
        assignment.units = units_for(assignment, minutes, duration);
        assignment.work_minutes = Some(minutes);
        return;
    }
    hold_work(project, index, &slots);
    project.tasks[index].assignments[slot].work_minutes = Some(minutes);
    duration_from_work(project, index, &slots);
}

/// Type new work on the task as a whole.
///
/// The change is shared across the assignments in proportion to the work
/// each already has, which is how Project splits a task-level edit, and then
/// follows the same rule as an edit to each of them.
pub fn set_task_work(project: &mut Project, index: usize, minutes: i64) {
    let slots = work_slots(project, index);
    let before = task_work_minutes(project, index);
    if slots.is_empty() || before <= 0 {
        return;
    }
    let factor = minutes.max(0) as f64 / before as f64;
    hold_work(project, index, &slots);
    let fixed_duration = project.tasks[index].task_type == TaskType::FixedDuration;
    let task = &mut project.tasks[index];
    let duration = task.duration_minutes;
    for &slot in &slots {
        let assignment = &mut task.assignments[slot];
        let work = (assignment.work_over(duration) as f64 * factor).round() as i64;
        assignment.work_minutes = Some(work);
        if fixed_duration {
            assignment.units = units_for(assignment, work, duration);
        }
    }
    if !fixed_duration {
        duration_from_work(project, index, &slots);
    }
}

/// Share `total` work across the work assignments in proportion to their
/// average units, then settle duration or units by the task type.
fn share_out(project: &mut Project, index: usize, total: i64) {
    let slots = work_slots(project, index);
    let task = &mut project.tasks[index];
    let combined: f64 = slots.iter().map(|&slot| rate(&task.assignments[slot])).sum();
    if combined <= 0.0 {
        return;
    }
    let fixed_duration = task.task_type == TaskType::FixedDuration;
    let duration = task.duration_minutes;
    for &slot in &slots {
        let assignment = &mut task.assignments[slot];
        let work = (total as f64 * rate(assignment) / combined).round() as i64;
        assignment.work_minutes = Some(work);
        if fixed_duration {
            // The duration is what holds, so everyone's units come down (or
            // up) to fit their share into it.
            assignment.units = units_for(assignment, work, duration);
        }
    }
    if !fixed_duration {
        // Everyone works in parallel at their own units, so the shared work
        // takes the total over the combined rate.
        task.duration_minutes = (total as f64 / combined).round() as i64;
    }
}

/// Put somebody on the task.
///
/// The first work resource on a task never shares anything out, in Project or
/// here: there is no work yet to share, so it takes duration times units.
/// After that, an effort-driven task keeps its total work and shares it out
/// again; one that is not effort driven just gains the newcomer's work.
pub fn assign(project: &mut Project, index: usize, assignment: Assignment) {
    let joins_work = is_work(project, assignment.resource);
    let had_work = !work_slots(project, index).is_empty();
    if !(joins_work && had_work && is_effort_driven(project, index)) {
        project.tasks[index].assignments.push(assignment);
        return;
    }
    let total = task_work_minutes(project, index);
    project.tasks[index].assignments.push(assignment);
    share_out(project, index, total);
}

/// Take somebody off the task, handing back what they were booked as.
///
/// On an effort-driven task the work they leave behind goes to whoever is
/// left, so the task gets longer or their units go up. Otherwise their work
/// simply leaves with them.
pub fn unassign(project: &mut Project, index: usize, resource: ResourceId) -> Option<Assignment> {
    let slot = project.tasks[index]
        .assignments
        .iter()
        .position(|a| a.resource == resource)?;
    let total = task_work_minutes(project, index);
    let leaves_work = is_work(project, resource);
    let removed = project.tasks[index].assignments.remove(slot);
    if leaves_work && is_effort_driven(project, index) && !work_slots(project, index).is_empty() {
        share_out(project, index, total);
    }
    Some(removed)
}

/// Give one assignment a new contour.
///
/// The work holds. On fixed units and fixed work the units are a peak the
/// contour now only reaches in places, so the assignment stretches until the
/// same work fits under the shape, which is why Project lengthens a task the
/// moment it is given a back loaded contour. On fixed duration the span
/// holds instead and the peak rises to fit the work into it.
pub fn set_contour(project: &mut Project, index: usize, slot: usize, contour: WorkContour) {
    let slots = work_slots(project, index);
    if !slots.contains(&slot) {
        return;
    }
    hold_work(project, index, &slots);
    let fixed_duration = project.tasks[index].task_type == TaskType::FixedDuration;
    let task = &mut project.tasks[index];
    let duration = task.duration_minutes;
    let assignment = &mut task.assignments[slot];
    assignment.contour = contour;
    let resource = assignment.resource;
    // Work typed by day is the Contoured shape and nothing else's: picking a
    // named contour replaces it, as it does in Project.
    if contour != WorkContour::Contoured {
        task.contoured_work.remove(&resource);
    }
    let assignment = &mut task.assignments[slot];
    if fixed_duration {
        let work = assignment.work_over(duration);
        assignment.units = units_for(assignment, work, duration);
    } else {
        duration_from_work(project, index, &slots);
    }
}

/// Type an amount of work into one timescale cell of a usage view, the days
/// `from` up to but not including `until`, for one assignment.
///
/// What Project does: the cell takes the new amount, every other day keeps
/// the work it had, the assignment's contour becomes Contoured, and its Work
/// becomes the sum, which then moves the task by its type (`set_work`). The
/// days are kept on the task (`Task::contoured_work`) and read back as the
/// assignment's shape when it is laid out. Inside the cell the new amount
/// follows the shape the cell already had, or the working time of its days
/// when it had none.
pub fn set_period_work(
    project: &mut Project,
    index: usize,
    slot: usize,
    from: chrono::NaiveDate,
    until: chrono::NaiveDate,
    minutes: i64,
) {
    if !work_slots(project, index).contains(&slot) || project.is_summary(index) {
        return;
    }
    let task = &project.tasks[index];
    let resource = task.assignments[slot].resource;
    let calendar = crate::cost::row_calendar(project, index).into_owned();
    // The assignment as it is laid out now, day by day.
    let laid = crate::cost::phase_task(project, &calendar, index, task.scheduled.start, task.scheduled.finish);
    let mut days: std::collections::BTreeMap<chrono::NaiveDate, f64> = laid
        .assignments
        .iter()
        .find(|a| a.assignment == slot)
        .map(|a| a.work.entries.iter().filter(|e| e.value != 0.0).map(|e| (e.start, e.value)).collect())
        .unwrap_or_default();

    let in_cell = |date: &chrono::NaiveDate| *date >= from && *date < until;
    let had: f64 = days.iter().filter(|(d, _)| in_cell(d)).map(|(_, m)| *m).sum();
    let wanted = minutes.max(0) as f64;
    if had > 0.0 {
        for (_, m) in days.iter_mut().filter(|(d, _)| in_cell(d)) {
            *m *= wanted / had;
        }
    } else if wanted > 0.0 {
        let mut working: Vec<(chrono::NaiveDate, i64)> = Vec::new();
        let mut date = from;
        while date < until {
            let start = date.and_time(chrono::NaiveTime::MIN);
            let worked = calendar.work_minutes_between(start, start + chrono::Duration::days(1));
            if worked > 0 {
                working.push((date, worked));
            }
            date += chrono::Duration::days(1);
        }
        let open: i64 = working.iter().map(|(_, m)| *m).sum();
        if open > 0 {
            for (date, worked) in working {
                *days.entry(date).or_default() += wanted * worked as f64 / open as f64;
            }
        } else {
            *days.entry(from).or_default() += wanted;
        }
    }

    // Whole minutes, with what rounding loses put back on the last day so
    // the days add up to the Work exactly.
    let total = days.values().sum::<f64>().round() as i64;
    let mut kept: Vec<(chrono::NaiveDate, i64)> =
        days.into_iter().map(|(d, m)| (d, m.round() as i64)).filter(|(_, m)| *m > 0).collect();
    let drift = total - kept.iter().map(|(_, m)| *m).sum::<i64>();
    if let Some(last) = kept.last_mut() {
        last.1 += drift;
    }

    set_work(project, index, slot, total);
    let task = &mut project.tasks[index];
    if let Some(assignment) = task.assignments.get_mut(slot) {
        assignment.contour = WorkContour::Contoured;
    }
    if kept.is_empty() {
        task.contoured_work.remove(&resource);
    } else {
        task.contoured_work.insert(resource, kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Resource, ResourceKind};
    use crate::{MINUTES_PER_DAY, MINUTES_PER_HOUR};
    use chrono::NaiveDate;

    const TEN_DAYS: i64 = 10 * MINUTES_PER_DAY;

    /// One ten-day task with Ann on it full time, and Bob standing by.
    fn plan(task_type: TaskType, effort_driven: bool) -> Project {
        let mut project = Project::default();
        project.resources.push(Resource::new(1, "Ann"));
        project.resources.push(Resource::new(2, "Bob"));
        project.push_task("Survey", TEN_DAYS);
        project.tasks[0].task_type = task_type;
        project.tasks[0].effort_driven = effort_driven;
        assign(&mut project, 0, Assignment::new(1, 1.0));
        project
    }

    fn hours(minutes: i64) -> i64 {
        minutes / MINUTES_PER_HOUR
    }

    fn days(project: &Project) -> f64 {
        project.tasks[0].duration_minutes as f64 / MINUTES_PER_DAY as f64
    }

    /// The assignment's work by day, as the usage views and costs read it.
    fn work_by_day(project: &mut Project) -> Vec<(NaiveDate, i64)> {
        crate::schedule::schedule(project).unwrap();
        let calendar = crate::cost::row_calendar(project, 0).into_owned();
        let task = &project.tasks[0];
        let laid = crate::cost::phase_task(project, &calendar, 0, task.scheduled.start, task.scheduled.finish);
        laid.assignments[0].work.entries.iter().map(|e| (e.start, e.value.round() as i64)).collect()
    }

    #[test]
    fn a_typed_day_keeps_the_others_and_work_is_their_sum() {
        // Project: type 4h into one day of a 10 day, 8h a day assignment.
        // That day reads 4h, the other nine still read 8h, the contour is
        // Contoured and Work is 76h.
        let mut project = plan(TaskType::FixedDuration, false);
        let before = work_by_day(&mut project);
        let day = before[2].0;
        set_period_work(&mut project, 0, 0, day, day + chrono::Duration::days(1), 4 * 60);
        let after = work_by_day(&mut project);
        let assignment = project.tasks[0].assignments[0];
        assert_eq!(assignment.contour, WorkContour::Contoured);
        assert_eq!(hours(assignment.work_over(project.tasks[0].duration_minutes)), 76);
        let typed: i64 = after.iter().filter(|(d, _)| *d == day).map(|(_, m)| *m).sum();
        assert_eq!(typed, 4 * 60, "the typed day holds what was typed");
        for (d, m) in after.iter().filter(|(d, m)| *d != day && *m > 0) {
            assert_eq!(*m, MINUTES_PER_DAY, "{d} keeps its day of work");
        }
        let sum: i64 = after.iter().map(|(_, m)| *m).sum();
        assert_eq!(sum, 76 * 60, "the days add up to the Work");
    }

    #[test]
    fn a_delayed_assignment_works_later_and_its_work_holds() {
        // Project: a 10 day task, Ann on it from the start and Bob delayed
        // two days. Bob's first two days carry no work and his hours run two
        // days past Ann's; both keep 80 hours.
        let mut project = plan(TaskType::FixedUnits, false);
        assign(&mut project, 0, Assignment { delay_minutes: 2 * MINUTES_PER_DAY, ..Assignment::new(2, 1.0) });
        crate::schedule::schedule(&mut project).unwrap();
        let calendar = crate::cost::row_calendar(&project, 0).into_owned();
        let task = &project.tasks[0];
        let laid = crate::cost::phase_task(&project, &calendar, 0, task.scheduled.start, task.scheduled.finish);
        let days = |slot: usize| -> Vec<(NaiveDate, i64)> {
            laid.assignments[slot].work.entries.iter().filter(|e| e.value > 0.0).map(|e| (e.start, e.value.round() as i64)).collect()
        };
        let (ann, bob) = (days(0), days(1));
        assert_eq!(ann.iter().map(|(_, m)| m).sum::<i64>(), 80 * 60);
        assert_eq!(bob.iter().map(|(_, m)| m).sum::<i64>(), 80 * 60);
        assert_eq!(ann.len(), 10);
        assert_eq!(bob.len(), 10);
        assert!(bob[0].0 > ann[1].0, "Bob starts after Ann's second day");
        assert!(bob.last().unwrap().0.and_hms_opt(0, 0, 0).unwrap() < task.scheduled.finish);
    }

    #[test]
    fn a_named_contour_replaces_typed_days() {
        let mut project = plan(TaskType::FixedDuration, false);
        let day = work_by_day(&mut project)[0].0;
        set_period_work(&mut project, 0, 0, day, day + chrono::Duration::days(1), 60);
        assert!(!project.tasks[0].contoured_work.is_empty());
        set_contour(&mut project, 0, 0, WorkContour::Flat);
        assert!(project.tasks[0].contoured_work.is_empty());
    }

    // MSP reference: 10 day task, one resource at 100% (80 hrs), then a
    // second resource at 100% is added.

    #[test]
    fn fixed_units_not_effort_driven_adds_work() {
        let mut project = plan(TaskType::FixedUnits, false);
        assign(&mut project, 0, Assignment::new(2, 1.0));
        assert_eq!(days(&project), 10.0);
        assert_eq!(hours(task_work_minutes(&project, 0)), 160);
    }

    #[test]
    fn fixed_units_effort_driven_halves_the_duration() {
        let mut project = plan(TaskType::FixedUnits, true);
        assign(&mut project, 0, Assignment::new(2, 1.0));
        assert_eq!(days(&project), 5.0);
        assert_eq!(hours(task_work_minutes(&project, 0)), 80);
        assert_eq!(project.tasks[0].assignments[1].work_minutes, Some(40 * 60));
    }

    #[test]
    fn fixed_work_is_effort_driven_even_with_the_flag_off() {
        let mut project = plan(TaskType::FixedWork, false);
        assign(&mut project, 0, Assignment::new(2, 1.0));
        assert_eq!(days(&project), 5.0);
        assert_eq!(hours(task_work_minutes(&project, 0)), 80);
    }

    #[test]
    fn fixed_work_effort_driven_halves_the_duration() {
        let mut project = plan(TaskType::FixedWork, true);
        assign(&mut project, 0, Assignment::new(2, 1.0));
        assert_eq!(days(&project), 5.0);
        assert_eq!(hours(task_work_minutes(&project, 0)), 80);
    }

    #[test]
    fn fixed_duration_not_effort_driven_adds_work() {
        let mut project = plan(TaskType::FixedDuration, false);
        assign(&mut project, 0, Assignment::new(2, 1.0));
        assert_eq!(days(&project), 10.0);
        assert_eq!(hours(task_work_minutes(&project, 0)), 160);
        assert_eq!(project.tasks[0].assignments[0].units, 1.0);
    }

    #[test]
    fn fixed_duration_effort_driven_halves_everyones_units() {
        let mut project = plan(TaskType::FixedDuration, true);
        assign(&mut project, 0, Assignment::new(2, 1.0));
        assert_eq!(days(&project), 10.0);
        assert_eq!(hours(task_work_minutes(&project, 0)), 80);
        for assignment in &project.tasks[0].assignments {
            assert!((assignment.units - 0.5).abs() < 1e-9);
        }
    }

    #[test]
    fn taking_somebody_off_an_effort_driven_task_gives_their_work_back() {
        let mut project = plan(TaskType::FixedUnits, true);
        assign(&mut project, 0, Assignment::new(2, 1.0));
        let removed = unassign(&mut project, 0, 2).unwrap();
        assert_eq!(removed.resource, 2);
        assert_eq!(days(&project), 10.0);
        assert_eq!(hours(task_work_minutes(&project, 0)), 80);
    }

    #[test]
    fn a_material_resource_never_shares_out_work() {
        let mut project = plan(TaskType::FixedUnits, true);
        let mut cement = Resource::new(3, "Cement");
        cement.kind = ResourceKind::Material;
        project.resources.push(cement);
        assign(&mut project, 0, Assignment::new(3, 20.0));
        assert_eq!(days(&project), 10.0);
        assert_eq!(hours(task_work_minutes(&project, 0)), 80);
    }

    // MSP reference: the same task with one resource, editing one corner of
    // the triangle at a time.

    #[test]
    fn duration_edits_follow_the_task_type() {
        let mut units = plan(TaskType::FixedUnits, false);
        set_duration(&mut units, 0, 2 * TEN_DAYS);
        assert_eq!(hours(task_work_minutes(&units, 0)), 160, "fixed units: work follows");

        let mut work = plan(TaskType::FixedWork, false);
        set_duration(&mut work, 0, 2 * TEN_DAYS);
        assert_eq!(hours(task_work_minutes(&work, 0)), 80, "fixed work: work holds");
        assert!((work.tasks[0].assignments[0].units - 0.5).abs() < 1e-9, "and units drop");

        let mut duration = plan(TaskType::FixedDuration, false);
        set_duration(&mut duration, 0, 2 * TEN_DAYS);
        assert_eq!(hours(task_work_minutes(&duration, 0)), 160, "fixed duration: work follows");
    }

    #[test]
    fn units_edits_follow_the_task_type() {
        for task_type in [TaskType::FixedUnits, TaskType::FixedWork] {
            let mut project = plan(task_type, false);
            set_units(&mut project, 0, 0, 0.5);
            assert_eq!(days(&project), 20.0, "{task_type:?}: duration follows");
            assert_eq!(hours(task_work_minutes(&project, 0)), 80);
        }
        let mut project = plan(TaskType::FixedDuration, false);
        set_units(&mut project, 0, 0, 0.5);
        assert_eq!(days(&project), 10.0);
        assert_eq!(hours(task_work_minutes(&project, 0)), 40, "fixed duration: work follows");
    }

    #[test]
    fn work_edits_follow_the_task_type() {
        for task_type in [TaskType::FixedUnits, TaskType::FixedWork] {
            let mut project = plan(task_type, false);
            set_work(&mut project, 0, 0, 40 * 60);
            assert_eq!(days(&project), 5.0, "{task_type:?}: duration follows");
        }
        let mut project = plan(TaskType::FixedDuration, false);
        set_work(&mut project, 0, 0, 40 * 60);
        assert_eq!(days(&project), 10.0);
        assert!((project.tasks[0].assignments[0].units - 0.5).abs() < 1e-9, "units follow");

        let mut whole = plan(TaskType::FixedUnits, true);
        assign(&mut whole, 0, Assignment::new(2, 1.0));
        set_task_work(&mut whole, 0, 160 * 60);
        assert_eq!(days(&whole), 10.0, "two people, twice the work, the old duration");
        let mut fixed = plan(TaskType::FixedDuration, false);
        set_task_work(&mut fixed, 0, 40 * 60);
        assert_eq!(days(&fixed), 10.0);
        assert!((fixed.tasks[0].assignments[0].units - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_back_loaded_contour_stretches_a_fixed_units_task() {
        // 80 hrs at a 60% average peak of 100% takes 133.33 hours of span.
        let mut project = plan(TaskType::FixedUnits, false);
        set_contour(&mut project, 0, 0, WorkContour::BackLoaded);
        assert_eq!(project.tasks[0].duration_minutes, 8000);
        assert_eq!(hours(task_work_minutes(&project, 0)), 80);

        let mut fixed = plan(TaskType::FixedDuration, false);
        set_contour(&mut fixed, 0, 0, WorkContour::Bell);
        assert_eq!(days(&fixed), 10.0);
        assert!((fixed.tasks[0].assignments[0].units - 2.0).abs() < 1e-9);
    }

    #[test]
    fn every_contour_shares_out_all_the_work() {
        for contour in WorkContour::ALL {
            let whole = contour_share(contour, 4800, 0, 4800);
            assert!((whole - 1.0).abs() < 1e-9, "{contour:?}");
        }
        // A back loaded assignment does 10% of peak in its first tenth, out
        // of a total of six peak-tenths.
        let first = contour_share(WorkContour::BackLoaded, 1000, 0, 100);
        assert!((first - 0.1 / 6.0).abs() < 1e-9);
        assert!((contour_average(WorkContour::Turtle) - 0.7).abs() < 1e-9);
        assert!((contour_average(WorkContour::DoublePeak) - 0.5).abs() < 1e-9);
        assert!((contour_average(WorkContour::EarlyPeak) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn timephased_work_lands_in_working_time() {
        let calendar = WorkCalendar::standard();
        let at = |d, h| NaiveDate::from_ymd_opt(2026, 1, d).unwrap().and_hms_opt(h, 0, 0).unwrap();
        // Mon 5 Jan to Fri 9 Jan 17:00 is a week; buckets by day, plus the
        // weekend.
        let boundaries: Vec<_> = (5..=12).map(|d| at(d, 0)).collect();
        let flat = timephased_work(&calendar, at(5, 8), at(9, 17), 2400, WorkContour::Flat, &boundaries);
        assert_eq!(flat.len(), 7);
        for day in &flat[..5] {
            assert!((day - 480.0).abs() < 1e-6);
        }
        assert_eq!(flat[5], 0.0);
        let front = timephased_work(&calendar, at(5, 8), at(9, 17), 2400, WorkContour::FrontLoaded, &boundaries);
        assert!(front[0] > front[4]);
        assert!((front.iter().sum::<f64>() - 2400.0).abs() < 1e-6);
    }
}

//! Typing work into the usage views. The time-phased figures themselves are
//! `aop_core::view::usage`, re-exported here.

use chrono::NaiveDate;

use aop_core::earned_value::Period;
use aop_core::{ResourceId, ResourceKind, WorkContour};

use crate::state::Zoom;

pub use aop_core::view::usage::*;

/// The shared timescale the usage columns are cut by.
pub fn period_for(zoom: Zoom) -> Period {
    crate::reporting::period_for(zoom)
}

// ------------------------------------------------------------ typed work

impl crate::state::AppState {
    /// The days column `column` of the usage views covers at the current
    /// zoom, as `[from, until)`: the columns `Phasing::build` lays out.
    pub fn usage_period(&self, column: usize) -> Option<(NaiveDate, NaiveDate)> {
        let period = period_for(self.zoom);
        let (first, last) = crate::gantt::chart_range(&self.project);
        let mut at = period.start_of(first);
        for _ in 0..column.min(MAX_COLUMNS) {
            let next = period.next(at);
            if next <= at || next > last {
                return None;
            }
            at = next;
        }
        Some((at, period.next(at)))
    }

    /// Type work into the cell of a usage line in column `column`. An
    /// assignment's cell keeps the days typed, as Project does
    /// (`aop_core::assignment::set_period_work`); a task's line, which
    /// shares the change across its assignments, goes through
    /// `set_usage_work`.
    pub fn set_usage_work_in(&mut self, key: Key, column: usize, old_minutes: f64, new_minutes: f64) {
        let slot = match key {
            Key::Assignment { task, assignment } => Some((task, assignment)),
            Key::Booking { resource, task } => self
                .project
                .tasks
                .get(task)
                .and_then(|t| t.assignments.iter().position(|a| a.resource == resource))
                .map(|slot| (task, slot)),
            _ => None,
        };
        let is_work = |s: &Self, task: usize, slot: usize| {
            s.project.tasks[task]
                .assignments
                .get(slot)
                .and_then(|a| s.project.resource(a.resource))
                .is_some_and(|r| r.kind == ResourceKind::Work)
        };
        let (Some((task, slot)), Some((from, until))) = (slot, self.usage_period(column)) else {
            return self.set_usage_work(key, old_minutes, new_minutes);
        };
        if self.project.is_summary(task) || !is_work(self, task, slot) {
            return self.set_usage_work(key, old_minutes, new_minutes);
        }
        if (new_minutes.max(0.0) - old_minutes).round() == 0.0 {
            return;
        }
        let name = format!("Changed work on {}", self.project.tasks[task].name);
        self.checkpoint_unscripted();
        aop_core::assignment::set_period_work(&mut self.project, task, slot, from, until, new_minutes.max(0.0).round() as i64);
        self.status = name;
        self.reschedule();
        self.dirty = true;
    }

    /// Type work into one period of a usage line, as Project takes it in a
    /// Work cell of Task Usage or Resource Usage.
    ///
    /// The period's work goes from `old_minutes` to `new_minutes` and the
    /// line's total moves by the difference, through the same rule of three
    /// typing a Work column follows, so the task type decides whether the
    /// duration or the units give. The assignment's contour becomes
    /// Contoured, which is how Project marks hours that were edited by hand.
    /// A summary's line adds up its subtasks and takes nothing typed.
    pub fn set_usage_work(&mut self, key: Key, old_minutes: f64, new_minutes: f64) {
        let delta = (new_minutes.max(0.0) - old_minutes).round() as i64;
        if delta == 0 {
            return;
        }
        let project = &self.project;
        // The task, and the assignment slots the edit lands on (none means
        // the whole task, shared out over its work assignments).
        let (task, slot) = match key {
            Key::Assignment { task, assignment } => (task, Some(assignment)),
            Key::Booking { resource, task } => {
                let Some(slot) =
                    project.tasks.get(task).and_then(|t| t.assignments.iter().position(|a| a.resource == resource))
                else {
                    return;
                };
                (task, Some(slot))
            }
            Key::Task(task) => (task, None),
            Key::Resource(_) => {
                self.note("A resource's line adds up its assignments. Type the work on an assignment under it.");
                return;
            }
        };
        let Some(row) = project.tasks.get(task) else {
            return;
        };
        if project.is_summary(task) {
            self.note("A summary task's work adds up its subtasks. Type the work on a subtask.");
            return;
        }
        let is_work = |a: &aop_core::Assignment| project.resource(a.resource).is_some_and(|r| r.kind == ResourceKind::Work);
        let duration = row.duration_minutes;
        match slot {
            Some(slot) => {
                let Some(assignment) = row.assignments.get(slot).filter(|a| is_work(a)) else {
                    self.note("Only a work resource's assignment takes typed hours.");
                    return;
                };
                let total = (assignment.work_over(duration) + delta).max(0);
                let name = format!("Changed work on {}", row.name);
                self.checkpoint_unscripted();
                aop_core::assignment::set_work(&mut self.project, task, slot, total);
                if let Some(a) = self.project.tasks[task].assignments.get_mut(slot) {
                    a.contour = WorkContour::Contoured;
                }
                self.status = name;
            }
            None => {
                if !row.assignments.iter().any(is_work) {
                    self.note("Nobody is booked on this task, so there is no work to spread. Assign a resource first.");
                    return;
                }
                let total = (aop_core::assignment::task_work_minutes(project, task) + delta).max(0);
                let name = format!("Changed work on {}", row.name);
                self.checkpoint_unscripted();
                aop_core::assignment::set_task_work(&mut self.project, task, total);
                let resources: Vec<ResourceId> = self.project.resources.iter().filter(|r| r.kind == ResourceKind::Work).map(|r| r.id).collect();
                for a in &mut self.project.tasks[task].assignments {
                    if resources.contains(&a.resource) {
                        a.contour = WorkContour::Contoured;
                    }
                }
                self.status = name;
            }
        }
        self.reschedule();
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use aop_core::availability::LevelBasis;
    use super::*;
    use crate::state::AppState;

    #[test]
    fn a_task_with_no_resources_has_no_work_but_its_columns_span_the_plan() {
        let mut state = AppState::new();
        let row = state.append_task("Survey");
        let phasing = Phasing::build(&state.project, period_for(Zoom::Days), LevelBasis::Day);
        assert!(!phasing.periods.is_empty());
        let work = phasing.values(&state.project, Key::Task(row), Detail::Work);
        assert_eq!(work.len(), phasing.periods.len());
        assert!(work.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn cells_read_as_hours_or_money() {
        assert_eq!(cell_text(Detail::Work, 480.0, false, "$"), "8h");
        assert_eq!(cell_text(Detail::Work, 90.0, false, "$"), "1.5h");
        assert_eq!(cell_text(Detail::Cost, 12.5, false, "$"), "$12.50");
        assert_eq!(cell_text(Detail::Work, 0.0, false, "$"), "");
    }

    #[test]
    fn cumulative_work_is_the_running_total_of_work() {
        assert_eq!(cumulative(&[480.0, 0.0, 240.0]), vec![480.0, 480.0, 720.0]);
    }

    #[test]
    fn overallocation_and_remaining_availability_split_work_against_capacity() {
        // Project: a 40 hour week booked for 50 is 10 hours overallocated and
        // has nothing left; booked for 30 it has 10 hours remaining.
        let (over, left) = over_and_left(&[3000.0, 1800.0], &[2400.0, 2400.0]);
        assert_eq!(over, vec![600.0, 0.0]);
        assert_eq!(left, vec![0.0, 600.0]);
    }

    #[test]
    fn capacity_is_working_time_times_the_units_available_each_day() {
        let calendar = aop_core::WorkCalendar::standard();
        let mut resource = aop_core::Resource::new(1, "Ada");
        resource.max_units = 0.5;
        // Monday 2 to Sunday 8 March 2026: five eight hour days at half time.
        let monday = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap();
        let next = NaiveDate::from_ymd_opt(2026, 3, 9).unwrap();
        assert_eq!(capacity_minutes(&calendar, &resource, monday, next), 5.0 * 480.0 * 0.5);
        // An availability period from Thursday on doubles the last two days.
        resource.availability.push(aop_core::AvailabilityPeriod {
            from: NaiveDate::from_ymd_opt(2026, 3, 5).unwrap().and_hms_opt(8, 0, 0),
            to: None,
            units: 1.0,
        });
        assert_eq!(capacity_minutes(&calendar, &resource, monday, next), 3.0 * 240.0 + 2.0 * 480.0);
    }

    fn booked_plan() -> (AppState, usize) {
        let mut state = AppState::new();
        state.add_resource("Ada");
        let row = state.append_task("Survey");
        state.assign_resource_by_name(row, "Ada", 1.0);
        (state, row)
    }

    #[test]
    fn typing_work_into_a_period_moves_the_total_and_marks_the_contour() {
        let (mut state, row) = booked_plan();
        let before = state.project.tasks[row].assignments[0].work_over(state.project.tasks[row].duration_minutes);
        state.set_usage_work(Key::Assignment { task: row, assignment: 0 }, 480.0, 720.0);
        let task = &state.project.tasks[row];
        assert_eq!(task.assignments[0].work_over(task.duration_minutes), before + 240);
        assert_eq!(task.assignments[0].contour, WorkContour::Contoured);
    }

    #[test]
    fn a_typed_cell_keeps_its_hours_and_the_rest_keep_theirs() {
        // Project: an 8h day typed down to 2h reads 2h, the days either side
        // still read 8h, and Work drops by 6h.
        let (mut state, row) = booked_plan();
        state.zoom = Zoom::Days;
        let task = &state.project.tasks[row];
        let before = task.assignments[0].work_over(task.duration_minutes);
        let start = task.scheduled.start.date();
        let column = (0..400).find(|&c| state.usage_period(c).is_some_and(|(from, _)| from == start)).unwrap();
        state.set_usage_work_in(Key::Assignment { task: row, assignment: 0 }, column, 480.0, 120.0);
        let task = &state.project.tasks[row];
        assert_eq!(task.assignments[0].work_over(task.duration_minutes), before - 360);
        assert_eq!(task.assignments[0].contour, WorkContour::Contoured);
        assert_eq!(task.contoured_work[&state.project.resources[0].id][0], (start, 120));
    }

    #[test]
    fn a_resource_line_takes_no_typed_work() {
        let (mut state, row) = booked_plan();
        let id = state.project.resources[0].id;
        let before = state.project.tasks[row].assignments[0];
        state.set_usage_work(Key::Resource(id), 480.0, 960.0);
        assert_eq!(state.project.tasks[row].assignments[0].work_minutes, before.work_minutes);
        assert_eq!(state.project.tasks[row].assignments[0].contour, before.contour);
    }

    #[test]
    fn a_resource_overbooked_in_a_day_shows_it_in_that_column() {
        let (mut state, row) = booked_plan();
        let second = state.append_task("Drill");
        state.assign_resource_by_name(second, "Ada", 1.0);
        let id = state.project.resources[0].id;
        let phasing = Phasing::build(&state.project, period_for(Zoom::Days), LevelBasis::Day);
        let column = phasing
            .periods
            .iter()
            .position(|d| *d == state.project.tasks[row].scheduled.start.date())
            .expect("the task's day is a column");
        let over = phasing.values(&state.project, Key::Resource(id), Detail::Overallocation);
        let left = phasing.values(&state.project, Key::Resource(id), Detail::RemainingAvailability);
        // Two full days of work booked into one eight hour day.
        assert!((over[column] - 480.0).abs() < 0.01, "{}", over[column]);
        assert!(left[column].abs() < 0.01);
    }
}

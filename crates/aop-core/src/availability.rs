//! What a resource can give over time, and where the plan asks for more.
//!
//! Two Microsoft Project ideas live here. The first is the Resource
//! Availability table: a resource's maximum units are not one number but a
//! list of dated periods, so the contractor who is two people until March and
//! four after it is overbooked by a load that would have fitted in April. The
//! second is the "Level by" basis: Project only calls somebody overallocated
//! when the work booked inside one period (a minute, an hour, a day, a week or
//! a month) is more than they can give inside it. Day by Day is Project's
//! default, and it is why two half-day tasks on the same day at 100% are a
//! red flag in the Resource Usage view and not a reason to level: the day as a
//! whole still holds eight hours of work for an eight hour person.
//!
//! The comparison is made in unit-minutes of work, never in peak units, which
//! is what Project does for every basis coarser than a minute. Minute by
//! minute is the one basis where work and units agree, so there the load is
//! swept instant by instant instead of being bucketed.

use std::collections::HashMap;

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

use crate::calendar::WorkCalendar;
use crate::effective::{resource_calendar, EffectiveCalendars};
use crate::model::{Project, Resource, ResourceId, ResourceKind, Task};
use crate::parity::TaskSegment;

/// Ceiling on the day by day walk across one span, matching the guards the
/// scheduler and the calendar use, so runaway dates cannot hang the caller.
const MAX_SPAN_DAYS: u32 = 4000;

/// Unit-minutes are sums of fractions, so capacity is compared with a
/// tolerance rather than exactly.
const WORK_TOLERANCE: f64 = 1e-6;

/// How finely overallocation is judged. Project's "Level by" setting in the
/// Resource Leveling dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum LevelBasis {
    /// Any instant booked past the maximum. The strictest, and the only one
    /// that flags two overlapping hours inside an otherwise light day.
    Minute,
    Hour,
    /// Project's default.
    #[default]
    Day,
    /// Weeks start on Monday, the first day of the week the calendar uses.
    Week,
    Month,
}

impl LevelBasis {
    /// The first instant of the period holding `at`.
    pub(crate) fn period_start(self, at: NaiveDateTime) -> NaiveDateTime {
        let date = at.date();
        match self {
            LevelBasis::Minute => at.with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(at),
            LevelBasis::Hour => date.and_time(NaiveTime::from_hms_opt(at.hour(), 0, 0).unwrap_or(NaiveTime::MIN)),
            LevelBasis::Day => date.and_time(NaiveTime::MIN),
            LevelBasis::Week => {
                let back = i64::from(date.weekday().num_days_from_monday());
                (date - Duration::days(back)).and_time(NaiveTime::MIN)
            }
            LevelBasis::Month => NaiveDate::from_ymd_opt(date.year(), date.month(), 1)
                .unwrap_or(date)
                .and_time(NaiveTime::MIN),
        }
    }

    /// The first instant after the period holding `at`.
    pub(crate) fn period_end(self, at: NaiveDateTime) -> NaiveDateTime {
        let start = self.period_start(at);
        match self {
            LevelBasis::Minute => start + Duration::minutes(1),
            LevelBasis::Hour => start + Duration::hours(1),
            LevelBasis::Day => start + Duration::days(1),
            LevelBasis::Week => start + Duration::days(7),
            LevelBasis::Month => {
                let date = start.date();
                let (year, month) = if date.month() == 12 {
                    (date.year() + 1, 1)
                } else {
                    (date.year(), date.month() + 1)
                };
                NaiveDate::from_ymd_opt(year, month, 1)
                    .map_or(start + Duration::days(31), |next| next.and_time(NaiveTime::MIN))
            }
        }
    }
}

/// The maximum units `resource` offers at `at`.
///
/// Periods are half open, `[from, to)`: Project writes Available To as the
/// end of the last working day, so a period ending at 17:00 on 31 March covers
/// all of that day's work and none of April's. Where periods overlap the first
/// listed wins, which is the order Project's table is read in. Outside every
/// period, and for a resource with no periods at all, `max_units` applies, as
/// the model documents.
pub fn max_units_at(resource: &Resource, at: NaiveDateTime) -> f64 {
    resource
        .availability
        .iter()
        .find(|period| period.from.is_none_or(|from| from <= at) && period.to.is_none_or(|to| at < to))
        .map_or(resource.max_units, |period| period.units)
}

/// One stretch of time over which a resource is booked past what it offers.
#[derive(Debug, Clone, PartialEq)]
pub struct OverloadPeriod {
    pub resource: ResourceId,
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    /// Unit-minutes of work booked inside the period: one person for an hour
    /// is 60.
    pub booked: f64,
    /// Unit-minutes the resource offers inside it, from its own calendar and
    /// its availability.
    pub available: f64,
}

/// Every overallocated period in the plan, judged on `basis`, earliest first.
pub fn overallocations(project: &Project, basis: LevelBasis) -> Vec<OverloadPeriod> {
    let calendars = EffectiveCalendars::build(project);
    Load::build(project, &calendars).overloads(project, basis)
}

/// Resource > Next Overallocation: the first row after `after` (or from the
/// top) whose work overlaps one of its resources' overallocated periods,
/// wrapping round to the top. `None` when nothing is overallocated.
pub fn next_overallocated_row(project: &Project, after: Option<usize>, basis: LevelBasis) -> Option<usize> {
    let periods = overallocations(project, basis);
    if periods.is_empty() {
        return None;
    }
    let hits = |row: usize| {
        let task = &project.tasks[row];
        task.active
            && !project.is_summary(row)
            && task.assignments.iter().any(|a| {
                periods.iter().any(|p| {
                    p.resource == a.resource && p.start < task.scheduled.finish && task.scheduled.start < p.end
                })
            })
    };
    let rows = 0..project.tasks.len();
    let from = after.map_or(0, |row| row + 1);
    rows.clone().filter(|&row| row >= from).find(|&row| hits(row)).or_else(|| rows.into_iter().find(|&row| hits(row)))
}

/// A stretch of one row's work for one resource.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Booking {
    pub row: usize,
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    pub units: f64,
}

impl Booking {
    /// Unit-minutes of this booking that fall inside `[from, to)`.
    pub(crate) fn work_within(&self, from: NaiveDateTime, to: NaiveDateTime) -> f64 {
        let lo = self.start.max(from);
        let hi = self.end.min(to);
        if hi <= lo {
            return 0.0;
        }
        (hi - lo).num_minutes() as f64 * self.units
    }
}

/// Who is booked when, built in one pass over the plan.
pub(crate) struct Load {
    by_resource: HashMap<ResourceId, Vec<Booking>>,
}

impl Load {
    /// Book every work assignment on every active leaf row against the working
    /// time of the calendar that row is really worked to. Reading the project
    /// calendar instead would book somebody on a day they are away.
    pub(crate) fn build(project: &Project, calendars: &EffectiveCalendars) -> Self {
        let mut by_resource: HashMap<ResourceId, Vec<Booking>> = HashMap::new();
        for (row, task) in project.tasks.iter().enumerate() {
            if !task.active || project.is_summary(row) {
                continue;
            }
            let calendar = calendars.for_row(row);
            // Unshifted spans are shared by every assignment without a
            // levelling delay of its own, so they are worked out once.
            let mut plain: Option<Vec<(NaiveDateTime, NaiveDateTime)>> = None;
            for assignment in &task.assignments {
                if assignment.units <= 0.0
                    || !project
                        .resource(assignment.resource)
                        .is_some_and(|resource| resource.kind == ResourceKind::Work)
                {
                    continue;
                }
                let delay = crate::leveling::assignment_delay(task, assignment.resource);
                let delayed = task.assignments.iter().any(|a| a.delay_minutes > 0);
                let position = task.assignments.iter().position(|a| a.resource == assignment.resource).unwrap_or(0);
                let spans = if delayed && task.segments.is_empty() && !task.elapsed_duration {
                    // Each assignment books its own stretch when any of
                    // them is delayed, as its work is laid out.
                    let start = task.scheduled.start + Duration::minutes(delay.max(0));
                    let (from, to) = crate::cost::assignment_window(task, position, calendar, start, task.scheduled.finish);
                    working_intervals(calendar, from, to)
                } else if delay > 0 {
                    worked_spans(task, calendar, delay)
                } else {
                    plain.get_or_insert_with(|| worked_spans(task, calendar, 0)).clone()
                };
                let list = by_resource.entry(assignment.resource).or_default();
                list.extend(spans.into_iter().map(|(start, end)| Booking {
                    row,
                    start,
                    end,
                    units: assignment.units,
                }));
            }
        }
        Self { by_resource }
    }

    pub(crate) fn of(&self, resource: ResourceId) -> &[Booking] {
        self.by_resource.get(&resource).map_or(&[], Vec::as_slice)
    }

    /// Every overloaded period, earliest first, ties broken on resource id so
    /// two runs over one plan agree.
    pub(crate) fn overloads(&self, project: &Project, basis: LevelBasis) -> Vec<OverloadPeriod> {
        let mut out = Vec::new();
        for resource in &project.resources {
            let bookings = self.of(resource.id);
            if bookings.is_empty() || resource.kind != ResourceKind::Work {
                continue;
            }
            match basis {
                LevelBasis::Minute => sweep(resource, bookings, &mut out),
                _ => {
                    let calendar = resource_calendar(project, resource.id);
                    bucket(resource, &calendar, bookings, basis, &mut out);
                }
            }
        }
        out.sort_by_key(|period| (period.start, period.resource));
        out
    }
}

/// Minute by minute: walk the instants where the load or the availability
/// changes and report every stretch where the first is above the second.
fn sweep(resource: &Resource, bookings: &[Booking], out: &mut Vec<OverloadPeriod>) {
    let mut events: Vec<(NaiveDateTime, f64)> = Vec::with_capacity(bookings.len() * 2);
    for booking in bookings {
        events.push((booking.start, booking.units));
        events.push((booking.end, -booking.units));
    }
    for period in &resource.availability {
        events.extend(period.from.map(|at| (at, 0.0)));
        events.extend(period.to.map(|at| (at, 0.0)));
    }
    events.sort_by_key(|(at, _)| *at);

    let mut load = 0.0f64;
    let mut open: Option<OverloadPeriod> = None;
    let mut index = 0;
    while index < events.len() {
        let at = events[index].0;
        while index < events.len() && events[index].0 == at {
            load += events[index].1;
            index += 1;
        }
        let Some(&(next, _)) = events.get(index) else {
            break;
        };
        let limit = max_units_at(resource, at);
        let minutes = (next - at).num_minutes() as f64;
        if load > limit + WORK_TOLERANCE && minutes > 0.0 {
            let piece = open.get_or_insert(OverloadPeriod {
                resource: resource.id,
                start: at,
                end: at,
                booked: 0.0,
                available: 0.0,
            });
            piece.end = next;
            piece.booked += load * minutes;
            piece.available += limit * minutes;
        } else if let Some(done) = open.take() {
            out.push(done);
        }
    }
    out.extend(open);
}

/// Hour, day, week or month: total the work in each period and compare it
/// with what the resource's calendar and availability offer over the same
/// period.
fn bucket(
    resource: &Resource,
    calendar: &WorkCalendar,
    bookings: &[Booking],
    basis: LevelBasis,
    out: &mut Vec<OverloadPeriod>,
) {
    let mut booked: HashMap<NaiveDateTime, f64> = HashMap::new();
    for booking in bookings {
        let mut at = booking.start;
        while at < booking.end {
            let start = basis.period_start(at);
            let end = basis.period_end(at).min(booking.end);
            *booked.entry(start).or_insert(0.0) += booking.work_within(at, end);
            at = end;
        }
    }
    for (start, work) in booked {
        let end = basis.period_end(start);
        let available = capacity(resource, calendar, start, end);
        if work > available + WORK_TOLERANCE {
            out.push(OverloadPeriod { resource: resource.id, start, end, booked: work, available });
        }
    }
}

/// Unit-minutes `resource` offers inside `[from, to)`: its working time, each
/// minute weighted by the units available at that minute.
pub(crate) fn capacity(
    resource: &Resource,
    calendar: &WorkCalendar,
    from: NaiveDateTime,
    to: NaiveDateTime,
) -> f64 {
    let mut cuts: Vec<NaiveDateTime> = resource
        .availability
        .iter()
        .flat_map(|period| [period.from, period.to])
        .flatten()
        .filter(|at| from < *at && *at < to)
        .collect();
    cuts.sort_unstable();
    working_intervals(calendar, from, to)
        .into_iter()
        .map(|(start, end)| {
            let mut total = 0.0;
            let mut at = start;
            for &cut in cuts.iter().filter(|cut| start < **cut && **cut < end) {
                total += (cut - at).num_minutes() as f64 * max_units_at(resource, at);
                at = cut;
            }
            total + (end - at).num_minutes() as f64 * max_units_at(resource, at)
        })
        .sum()
}

/// The working stretches a task occupies when its work starts `delay` wall
/// clock minutes after its scheduled start.
///
/// A split task is walked piece by piece, so the gaps between its segments
/// carry no work, and an assignment levelling has held back is walked from
/// its own later start.
pub(crate) fn worked_spans(
    task: &Task,
    calendar: &WorkCalendar,
    delay: i64,
) -> Vec<(NaiveDateTime, NaiveDateTime)> {
    let start = task.scheduled.start;
    if task.segments.is_empty() && delay <= 0 {
        return working_intervals(calendar, start, task.scheduled.finish);
    }
    let mut at = start + Duration::minutes(delay.max(0));
    let mut out = Vec::new();
    for piece in pieces(task, calendar) {
        if piece.gap_before_minutes > 0 {
            at = calendar.add_minutes(at, piece.gap_before_minutes);
        }
        let from = calendar.next_working_instant(at);
        let to = calendar.add_minutes(from, piece.duration_minutes);
        out.extend(working_intervals(calendar, from, to));
        at = to;
    }
    out
}

/// A task's work as segments, an unsplit task being one segment of the
/// working time between its start and finish.
pub(crate) fn pieces(task: &Task, calendar: &WorkCalendar) -> Vec<TaskSegment> {
    if task.segments.is_empty() {
        vec![TaskSegment {
            gap_before_minutes: 0,
            duration_minutes: calendar.work_minutes_between(task.scheduled.start, task.scheduled.finish),
        }]
    } else {
        task.segments.clone()
    }
}

/// The calendar's working time inside `[from, to)`, as shift-sized pieces.
pub(crate) fn working_intervals(
    calendar: &WorkCalendar,
    from: NaiveDateTime,
    to: NaiveDateTime,
) -> Vec<(NaiveDateTime, NaiveDateTime)> {
    let mut out = Vec::new();
    let mut date = from.date();
    let mut seen = 0u32;
    while date <= to.date() && seen < MAX_SPAN_DAYS {
        for shift in &calendar.shifts_on(date).shifts {
            let lo = date.and_time(shift.start).max(from);
            let hi = date.and_time(shift.end).min(to);
            if hi > lo {
                out.push((lo, hi));
            }
        }
        date += Duration::days(1);
        seen += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Assignment;
    use crate::parity::AvailabilityPeriod;
    use crate::MINUTES_PER_DAY;

    fn at(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    fn assign(project: &mut Project, index: usize, resource: ResourceId, units: f64) {
        project.tasks[index].assignments.push(Assignment { resource, units, ..Default::default() });
    }

    #[test]
    fn availability_periods_override_max_units_only_inside_them() {
        let mut project = Project::blank(at(2026, 8, 17, 8));
        let ana = project.add_resource("Ana");
        let resource = project.resources.iter_mut().find(|r| r.id == ana).unwrap();
        resource.availability.push(AvailabilityPeriod {
            from: Some(at(2026, 8, 19, 0)),
            to: Some(at(2026, 8, 22, 0)),
            units: 0.5,
        });
        let resource = project.resource(ana).unwrap();
        assert_eq!(max_units_at(resource, at(2026, 8, 18, 9)), 1.0);
        assert_eq!(max_units_at(resource, at(2026, 8, 19, 9)), 0.5);
        assert_eq!(max_units_at(resource, at(2026, 8, 22, 0)), 1.0, "the end is exclusive");
    }

    #[test]
    fn availability_dropping_mid_task_is_an_overallocation() {
        // A week at 100% fits a full-time person. Halve her from Wednesday and
        // the same task is overbooked from Wednesday on, and not before.
        let mut project = Project::blank(at(2026, 8, 17, 8));
        let ana = project.add_resource("Ana");
        project.push_task("Build", 5 * MINUTES_PER_DAY);
        assign(&mut project, 0, ana, 1.0);
        let _ = crate::schedule(&mut project);
        assert!(overallocations(&project, LevelBasis::Day).is_empty());

        let resource = project.resources.iter_mut().find(|r| r.id == ana).unwrap();
        resource.availability.push(AvailabilityPeriod {
            from: Some(at(2026, 8, 19, 0)),
            to: None,
            units: 0.5,
        });
        let found = overallocations(&project, LevelBasis::Day);
        let days: Vec<NaiveDate> = found.iter().map(|p| p.start.date()).collect();
        assert_eq!(
            days,
            vec![
                NaiveDate::from_ymd_opt(2026, 8, 19).unwrap(),
                NaiveDate::from_ymd_opt(2026, 8, 20).unwrap(),
                NaiveDate::from_ymd_opt(2026, 8, 21).unwrap(),
            ]
        );
        assert_eq!(found[0].booked, 480.0);
        assert_eq!(found[0].available, 240.0);

        let minute = overallocations(&project, LevelBasis::Minute);
        // Minute by minute only working time can be overbooked, so lunch and
        // the nights between break it into one stretch per shift: two a day.
        assert_eq!(minute.len(), 6);
        assert_eq!(minute[0].start, at(2026, 8, 19, 8));
        assert_eq!(minute[5].end, at(2026, 8, 21, 17));
    }

    #[test]
    fn next_overallocation_steps_through_the_clashing_rows_and_wraps() {
        let mut project = Project::blank(at(2026, 8, 17, 8));
        let ana = project.add_resource("Ana");
        project.push_task("Alone", MINUTES_PER_DAY);
        project.push_task("Clash A", MINUTES_PER_DAY);
        project.push_task("Clash B", MINUTES_PER_DAY);
        assign(&mut project, 1, ana, 1.0);
        assign(&mut project, 2, ana, 1.0);
        let _ = crate::schedule(&mut project);
        assert_eq!(next_overallocated_row(&project, None, LevelBasis::Day), Some(1));
        assert_eq!(next_overallocated_row(&project, Some(1), LevelBasis::Day), Some(2));
        assert_eq!(next_overallocated_row(&project, Some(2), LevelBasis::Day), Some(1), "wraps");

        project.tasks[2].assignments.clear();
        let _ = crate::schedule(&mut project);
        assert_eq!(next_overallocated_row(&project, None, LevelBasis::Day), None);
    }

    /// Half of Ana all Monday, plus all of her for the first two hours.
    fn morning_spike() -> Project {
        let mut project = Project::blank(at(2026, 8, 17, 8));
        let ana = project.add_resource("Ana");
        project.push_task("Steady", MINUTES_PER_DAY);
        project.push_task("Spike", 120);
        assign(&mut project, 0, ana, 0.5);
        assign(&mut project, 1, ana, 1.0);
        let _ = crate::schedule(&mut project);
        project
    }

    #[test]
    fn the_basis_decides_whether_a_short_spike_counts() {
        // Six hours of work in an eight hour day: fine by the day, not fine
        // for the two hours where she is asked for one and a half of herself.
        // This is exactly Project's Minute by Minute against Day by Day.
        let project = morning_spike();
        let minute = overallocations(&project, LevelBasis::Minute);
        assert_eq!(minute.len(), 1);
        assert_eq!((minute[0].start, minute[0].end), (at(2026, 8, 17, 8), at(2026, 8, 17, 10)));
        assert_eq!(overallocations(&project, LevelBasis::Hour).len(), 2);
        assert!(overallocations(&project, LevelBasis::Day).is_empty());
    }

    #[test]
    fn a_week_or_month_basis_absorbs_a_crowded_day() {
        // Two full days of work on one Monday: overbooked that day, but well
        // inside the forty hours of her week and the month around it.
        let mut project = Project::blank(at(2026, 8, 17, 8));
        let ana = project.add_resource("Ana");
        project.push_task("One", MINUTES_PER_DAY);
        project.push_task("Two", MINUTES_PER_DAY);
        assign(&mut project, 0, ana, 1.0);
        assign(&mut project, 1, ana, 1.0);
        let _ = crate::schedule(&mut project);

        assert_eq!(overallocations(&project, LevelBasis::Day).len(), 1);
        assert!(overallocations(&project, LevelBasis::Week).is_empty());
        assert!(overallocations(&project, LevelBasis::Month).is_empty());
    }

    #[test]
    fn periods_line_up_with_the_calendar() {
        let wednesday = at(2026, 8, 19, 14);
        assert_eq!(LevelBasis::Week.period_start(wednesday), at(2026, 8, 17, 0));
        assert_eq!(LevelBasis::Month.period_end(wednesday), at(2026, 9, 1, 0));
        assert_eq!(LevelBasis::Month.period_end(at(2026, 12, 3, 9)), at(2027, 1, 1, 0));
        assert_eq!(LevelBasis::Hour.period_end(wednesday), at(2026, 8, 19, 15));
    }
}

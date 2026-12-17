//! Dates onto x positions, and the span of days a chart covers.
//!
//! The chart's x axis is days from its first day. Everything here is in the
//! chart's own units: a position is `days * px_per_day`, so a caller that
//! wants days rather than pixels asks with `px_per_day` of one. The Gantt
//! chart, the Team Planner, the usage views and the drawings over the chart
//! all place dates through this one type, so a date lands at the same x in
//! every one of them.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};

use crate::barstyle::{self as fmt, FiscalYear};
use crate::{Project, WorkCalendar};

/// Row height, the grid's and the chart's, so the two panes line up.
pub const ROW_H: f64 = 22.0;
/// Height of the timescale at one or two tiers, the least the heading of
/// either pane is.
pub const HEADER_H: f64 = 37.0;
/// The height a tier needs to be read, so a third tier makes the heading
/// taller rather than squeezing the other two.
pub const TIER_H: f64 = 18.0;
/// Days of chart drawn past the end of the plan, so the last bar is not flush
/// against the edge. Nothing is padded before the start: rounding back to the
/// previous Monday would leave a whole empty week in front of the plan.
pub const PAD_DAYS_AFTER: i64 = 10;
/// Four pixels an hour: from here a day column is wide enough that bars are
/// drawn at their clock times (see `Scale::x_work`).
pub const CLOCK_TIME_PX_PER_DAY: f64 = 96.0;
/// The narrowest a chart is laid out, however short the plan.
pub const MIN_CHART_W: f64 = 600.0;

/// Maps dates onto x positions.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Scale {
    pub origin: NaiveDate,
    pub px_per_day: f64,
}

impl Scale {
    /// Midnight on the chart's first day, which is x zero.
    fn zero(&self) -> NaiveDateTime {
        // Midnight exists on every date, so there is nothing here to fail.
        self.origin.and_hms_opt(0, 0, 0).expect("valid midnight")
    }

    /// Wall-clock position. Used by the timescale, where a day is a day.
    pub fn x(&self, at: NaiveDateTime) -> f64 {
        (at - self.zero()).num_minutes() as f64 / 1440.0 * self.px_per_day
    }

    /// The instant an x position falls on, the inverse of `x`.
    ///
    /// What a pointer landing on the canvas means, which is how a drawing gets
    /// a date to be pinned to rather than a pixel that stops meaning anything
    /// the moment the chart is zoomed.
    pub fn at_x(&self, x: f64) -> NaiveDateTime {
        if self.px_per_day <= 0.0 {
            return self.zero();
        }
        self.zero() + Duration::minutes((x / self.px_per_day * 1440.0).round() as i64)
    }

    pub fn x_date(&self, date: NaiveDate) -> f64 {
        (date - self.origin).num_days() as f64 * self.px_per_day
    }

    /// Position for a bar edge.
    ///
    /// Bars are drawn against *working* time stretched across the whole day
    /// column, which is what Project does. A task finishing at 17:00 therefore
    /// reaches the right-hand edge of its day and the next task, starting at
    /// 08:00 the following morning, begins exactly there. Measuring the
    /// overnight gap in wall-clock hours instead would leave a false gap
    /// between two tasks that actually run back to back.
    ///
    /// Once a day is wide enough to read hours in (a timescale of hours or
    /// minutes), stretching would put a bar's ends at the wrong hour, so from
    /// there on bars are drawn at their clock times.
    pub fn x_work(&self, calendar: &WorkCalendar, at: NaiveDateTime) -> f64 {
        if self.clock_time() {
            return self.x(at);
        }
        calendar.day_offset(self.origin, at) * self.px_per_day
    }

    /// Whether bars are placed at clock times rather than stretched over
    /// whole days.
    pub fn clock_time(&self) -> bool {
        self.px_per_day >= CLOCK_TIME_PX_PER_DAY
    }

    /// The working instant an x position stands for, the inverse of
    /// `x_work`: the day column it falls in, and that share of the day's
    /// working time.
    pub fn at_work_x(&self, calendar: &WorkCalendar, x: f64) -> NaiveDateTime {
        if self.px_per_day <= 0.0 {
            return self.zero();
        }
        if self.clock_time() {
            return calendar.next_working_instant(self.at_x(x));
        }
        let days = (x / self.px_per_day).floor();
        let share = x / self.px_per_day - days;
        let date = self.origin + Duration::days(days as i64);
        let midnight = date.and_hms_opt(0, 0, 0).expect("valid midnight");
        let minutes = (share * calendar.minutes_in_day(date) as f64).round() as i64;
        if minutes <= 0 {
            return calendar.next_working_instant(midnight);
        }
        calendar.add_minutes(calendar.next_working_instant(midnight), minutes)
    }
}

/// The Monday on or before a day.
pub fn start_of_week(date: NaiveDate) -> NaiveDate {
    date - Duration::days(date.weekday().num_days_from_monday() as i64)
}

/// How tall the headings of the table and the chart are for a number of
/// timescale tiers. One or two tiers keep the heading the chart has always
/// had; a third makes it taller.
pub fn header_for(tiers: usize) -> f64 {
    HEADER_H.max(tiers as f64 * TIER_H)
}

/// The plan's week start and fiscal year, as the timescale counts them.
pub fn calendar_options(project: &Project) -> (chrono::Weekday, FiscalYear) {
    let options = &project.options;
    (
        fmt::weekday(options.week_starts_on),
        FiscalYear { month: options.fiscal_year_starts.clamp(1, 12) as u32, starting_year: options.fiscal_year_uses_starting_year },
    )
}

/// The date window the chart covers: the plan's first week to ten days past
/// its last, widened for any drawing dated outside it.
pub fn chart_range(project: &Project) -> (NaiveDate, NaiveDate) {
    let start = project
        .tasks
        .iter()
        .map(|t| t.scheduled.start.date())
        .min()
        .unwrap_or(project.start_date.date())
        .min(project.start_date.date());
    let finish = project
        .tasks
        .iter()
        .map(|t| t.scheduled.finish.date())
        .max()
        .unwrap_or(project.start_date.date())
        .max(start);

    // A shape can be dated outside the plan, and one drawn past the last bar
    // has to have canvas under it or it is clipped away at the edge.
    let (start, finish) = project
        .drawings
        .iter()
        .filter_map(|d| d.date_span())
        .fold((start, finish), |(from, to), (at, until)| {
            (from.min(at.date()), to.max(until.date()))
        });

    (
        start_of_week(start),
        start_of_week(finish + Duration::days(PAD_DAYS_AFTER + 7)),
    )
}

/// The span a given set of rows covers, padded the way `chart_range` pads.
///
/// A report drawing one chain out of a long plan should be as wide as that
/// chain. Using the whole plan's range leaves a short path as a small cluster
/// of bars in a mostly empty chart, which is exactly what the report is meant
/// to show clearly.
pub fn rows_range(project: &Project, rows: &[usize]) -> Option<(NaiveDate, NaiveDate)> {
    let start = rows
        .iter()
        .filter_map(|&index| project.tasks.get(index))
        .map(|task| task.scheduled.start.date())
        .min()?;
    let finish = rows
        .iter()
        .filter_map(|&index| project.tasks.get(index))
        .map(|task| task.scheduled.finish.date())
        .max()?
        .max(start);

    Some((
        start_of_week(start),
        start_of_week(finish + Duration::days(PAD_DAYS_AFTER)),
    ))
}

/// How wide a chart over `(from, to)` is at `px_per_day`.
pub fn chart_width(from: NaiveDate, to: NaiveDate, px_per_day: f64) -> f64 {
    ((to - from).num_days() as f64 * px_per_day).max(MIN_CHART_W)
}

/// Left and right edge of a task's bar, snapped the way the chart snaps them.
///
/// Shared with the drawing tools: a shape dropped on a bar has to hit-test
/// against exactly the edges the chart drew, or it would anchor to a task the
/// pointer was never over.
pub fn bar_edges(project: &Project, scale: &Scale, round_bars: bool, index: usize) -> Option<(f64, f64)> {
    let task = project.tasks.get(index)?;
    let (mut left, mut right) = (
        scale.x_work(&project.calendar, task.scheduled.start),
        scale.x_work(&project.calendar, task.scheduled.finish),
    );
    if round_bars {
        // Snap out to whole days, so half a day of work still reads as a day
        // wide. The picture changes, the schedule does not.
        let day = scale.px_per_day.max(1.0);
        left = (left / day).floor() * day;
        right = (right / day).ceil() * day;
    }
    Some((left, right))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn a_date_and_its_x_round_trip() {
        let scale = Scale { origin: day(2026, 3, 2), px_per_day: 26.0 };
        let at = day(2026, 3, 5).and_hms_opt(12, 0, 0).unwrap();
        assert_eq!(scale.x(at), 3.5 * 26.0);
        assert_eq!(scale.at_x(scale.x(at)), at);
        assert_eq!(scale.x_date(day(2026, 3, 9)), 7.0 * 26.0);
    }

    #[test]
    fn a_heading_grows_only_for_a_third_tier() {
        assert_eq!(header_for(1), HEADER_H);
        assert_eq!(header_for(2), HEADER_H);
        assert_eq!(header_for(3), 54.0);
    }

    #[test]
    fn the_chart_starts_on_a_monday_and_runs_past_the_plan() {
        let project = Project::blank(day(2026, 3, 4).and_hms_opt(8, 0, 0).unwrap());
        let (from, to) = chart_range(&project);
        assert_eq!(from, day(2026, 3, 2));
        assert_eq!(from.weekday(), chrono::Weekday::Mon);
        assert!(to > day(2026, 3, 4) + Duration::days(PAD_DAYS_AFTER));
        assert_eq!(chart_width(from, to, 0.1), MIN_CHART_W);
    }
}

//! The Timeline band, laid out the way Project draws its Timeline view.
//!
//! Only the tasks the planner put on it (`Task::on_timeline`) are laid out.
//! Bars are packed into lanes so none overlap, each with the room its label
//! takes: inside the bar when it fits, otherwise a callout on the line above
//! the bar, cut short with an ellipsis rather than run into its neighbour.
//! Under the lanes is the project bar with a date scale whose step (days,
//! weeks, months, quarters, years) follows how much room a day has.
//!
//! Positions are in the strip's own pixels, `0..width`. Text widths come from
//! the caller's measure, so the lanes pack by what will actually be drawn.

use std::hash::{Hash, Hasher};

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};

use crate::{Project, WorkCalendar};

/// How the Timeline is drawn: the choices of its Format tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimelineFormat {
    /// Show/Hide: the plan's start and finish dates at the strip's ends.
    pub show_start_finish: bool,
    /// Show/Hide: dates under each task's name.
    pub show_task_dates: bool,
    /// Show/Hide: the date scale on the project bar.
    pub show_timescale: bool,
    /// Show/Hide: the line at today.
    pub show_today: bool,
    /// Date Format, a chrono pattern; empty is the application's own.
    pub date_format: String,
    /// The fill of an ordinary task bar, a palette name or `#rrggbb`; empty
    /// is the theme's.
    pub bar_colour: String,
    /// Text Styles: the task names' size in points, 0 for the default, and
    /// whether they are bold.
    pub text_size_pt: f32,
    pub text_bold: bool,
}

impl Default for TimelineFormat {
    fn default() -> Self {
        Self {
            show_start_finish: true,
            show_task_dates: false,
            show_timescale: true,
            show_today: true,
            date_format: String::new(),
            bar_colour: String::new(),
            text_size_pt: 0.0,
            text_bold: false,
        }
    }
}

impl TimelineFormat {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The Date Format choices Project offers, as (label, pattern).
    pub const DATE_FORMATS: [(&'static str, &'static str); 6] = [
        ("Default", ""),
        ("1/28/2026", "%-m/%-d/%Y"),
        ("28/01/2026", "%d/%m/%Y"),
        ("2026-01-28", "%Y-%m-%d"),
        ("Jan 28", "%b %-d"),
        ("Wed 1/28", "%a %-m/%-d"),
    ];

    /// The pattern dates are written in: the chosen one, or `fallback`.
    pub fn pattern<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.date_format.trim().is_empty() { fallback } else { &self.date_format }
    }
}

/// One lane: a line for a callout over a line for the bar, and some air.
pub const LANE_H: f64 = 30.0;
/// Where the bar sits in its lane, and how tall it is.
pub const BAR_TOP: f64 = 13.0;
pub const BAR_H: f64 = 14.0;
/// Half the width of a milestone's diamond.
pub const DIAMOND: f64 = 6.0;
/// The least a bar is drawn across, so a one day task in a ten year plan is
/// still a mark that can be seen.
pub const MIN_BAR_W: f64 = 4.0;
/// Clearance kept between two things sharing a lane.
pub const LANE_GAP: f64 = 6.0;
/// Room each side of a label drawn within its bar.
pub const INSIDE_PAD: f64 = 5.0;
/// The widest a callout is allowed before it is cut short.
pub const CALLOUT_MAX: f64 = 200.0;
/// How many lanes are on screen before the band scrolls.
pub const LANES_SHOWN: usize = 5;
/// The line the hint sits on when nothing has been added.
pub const HINT_H: f64 = 22.0;
/// The project bar with the date scale on it.
pub const SCALE_H: f64 = 20.0;
/// The type size of the labels on the bars and of the scale. Labels are
/// semibold.
pub const LABEL_SIZE: f32 = 10.5;
pub const SCALE_SIZE: f32 = 9.5;
/// The least room between two ticks of the scale.
pub const MIN_TICK_PX: f64 = 56.0;
/// What the strip says when nothing is on it.
pub const HINT: &str = "Right-click a task and choose Add to Timeline";

/// Where an instant falls along the strip, as a fraction of it.
///
/// Two tasks that run back to back must land on exactly the same point, with
/// no gap for the night between them, so the day is measured in working time
/// the way the chart's own bars are.
pub fn timeline_fraction(calendar: &WorkCalendar, first_day: NaiveDate, total_days: f64, at: NaiveDateTime) -> f64 {
    (calendar.day_offset(first_day, at) / total_days.max(1.0)).clamp(0.0, 1.0)
}

/// What a label says and where it goes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Label {
    /// No name to show.
    None,
    /// Within the bar, starting `INSIDE_PAD` in from its left.
    Inside { text: String },
    /// On the line above the bar, starting at `x`, `width` across.
    Callout { x: f64, width: f64, text: String },
}

/// Cut `text` short with an ellipsis so it measures no more than `room`.
pub fn ellipsize(text: &str, room: f64, measure: &mut dyn FnMut(&str) -> f64) -> String {
    if measure(text) <= room {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |n: usize| -> String {
        let mut out: String = chars[..n].iter().collect::<String>().trim_end().to_string();
        out.push('\u{2026}');
        out
    };
    // The longest start of the text that still fits with its ellipsis.
    let (mut fits, mut too_long) = (0usize, chars.len());
    while too_long - fits > 1 {
        let mid = (fits + too_long) / 2;
        if measure(&cut(mid)) <= room {
            fits = mid;
        } else {
            too_long = mid;
        }
    }
    let out = cut(fits);
    if measure(&out) <= room { out } else { String::new() }
}

/// Decide where a task's name goes, and what the task then takes up.
///
/// Returns the label and the span (left, right) of everything drawn for the
/// task, which is what the lanes are packed by: packing by the bar alone is
/// what let the next bar be drawn over a name.
pub fn place_label(
    name: &str,
    (left, right): (f64, f64),
    marker: bool,
    strip_w: f64,
    measure: &mut dyn FnMut(&str) -> f64,
) -> (Label, (f64, f64)) {
    let name = name.trim();
    if name.is_empty() {
        return (Label::None, (left, right));
    }
    let width = measure(name);
    if !marker && width + 2.0 * INSIDE_PAD <= right - left {
        return (Label::Inside { text: name.to_string() }, (left, right));
    }
    let room = CALLOUT_MAX.min(strip_w).max(0.0);
    let text = ellipsize(name, room, measure);
    if text.is_empty() {
        return (Label::None, (left, right));
    }
    let width = measure(&text).min(room);
    // Over the start of the bar, pulled back from the right hand end of the
    // strip so it is never cut off there.
    let x = left.min(strip_w - width).max(0.0);
    (Label::Callout { x, width, text }, (left.min(x), right.max(x + width)))
}

/// Put spans on as few lanes as possible without any two on a lane touching.
///
/// Greedy by start: each span goes on the first lane that is free by the time
/// it starts, which for intervals is the fewest lanes there can be. The lanes
/// come back in the order the spans were given.
pub fn pack_lanes(spans: &[(f64, f64)]) -> (Vec<usize>, usize) {
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by(|&a, &b| spans[a].0.total_cmp(&spans[b].0));
    let mut ends: Vec<f64> = Vec::new();
    let mut lanes = vec![0; spans.len()];
    for at in order {
        let (left, right) = spans[at];
        let lane = match ends.iter().position(|&end| left >= end + LANE_GAP) {
            Some(lane) => lane,
            None => {
                ends.push(f64::NEG_INFINITY);
                ends.len() - 1
            }
        };
        ends[lane] = right;
        lanes[at] = lane;
    }
    (lanes, ends.len())
}

/// How far apart the ticks of the scale are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    Day,
    Week,
    Month,
    Quarter,
    Year,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub unit: Unit,
    /// Years between ticks; one for every other unit.
    pub every: u32,
}

impl Unit {
    /// The fewest days one of these can be, so the ticks are never closer
    /// than the step promises, February included.
    pub fn shortest_days(self) -> f64 {
        match self {
            Unit::Day => 1.0,
            Unit::Week => 7.0,
            Unit::Month => 28.0,
            Unit::Quarter => 89.0,
            Unit::Year => 365.0,
        }
    }
}

/// The finest step whose ticks are at least [`MIN_TICK_PX`] apart.
pub fn tick_step(px_per_day: f64) -> Step {
    let px_per_day = px_per_day.max(1e-9);
    for unit in [Unit::Day, Unit::Week, Unit::Month, Unit::Quarter] {
        if unit.shortest_days() * px_per_day >= MIN_TICK_PX {
            return Step { unit, every: 1 };
        }
    }
    let year = Unit::Year.shortest_days() * px_per_day;
    let mut every = 1u32;
    for nice in [1u32, 2, 5, 10, 20, 50, 100, 200, 500, 1000] {
        every = nice;
        if year * nice as f64 >= MIN_TICK_PX {
            break;
        }
    }
    Step { unit: Unit::Year, every }
}

/// The dates the ticks fall on from `first` to `last`, each the start of its
/// unit: midnight, a Monday, the first of a month, of a quarter, of a year.
pub fn ticks(first: NaiveDate, last: NaiveDate, step: Step) -> Vec<NaiveDate> {
    let first_of_month = |year: i32, month: u32| NaiveDate::from_ymd_opt(year, month, 1);
    let next_month = |date: NaiveDate, months: u32| {
        let index = date.year() * 12 + date.month0() as i32 + months as i32;
        first_of_month(index.div_euclid(12), index.rem_euclid(12) as u32 + 1)
    };
    let mut at = match step.unit {
        Unit::Day => Some(first),
        Unit::Week => {
            let back = first.weekday().num_days_from_monday() as i64;
            Some(if back == 0 { first } else { first + Duration::days(7 - back) })
        }
        Unit::Month => if first.day() == 1 { Some(first) } else { next_month(first, 1) },
        Unit::Quarter => {
            let start = first_of_month(first.year(), first.month0() / 3 * 3 + 1);
            match start {
                Some(start) if start == first => Some(start),
                Some(start) => next_month(start, 3),
                None => None,
            }
        }
        Unit::Year => {
            let every = step.every.max(1) as i32;
            let mut year = first.year().div_euclid(every) * every;
            if NaiveDate::from_ymd_opt(year, 1, 1).is_some_and(|d| d < first) {
                year += every;
            }
            NaiveDate::from_ymd_opt(year, 1, 1)
        }
    };
    let mut out = Vec::new();
    while let Some(date) = at {
        if date > last || out.len() > 5000 {
            break;
        }
        out.push(date);
        at = match step.unit {
            Unit::Day => date.succ_opt(),
            Unit::Week => Some(date + Duration::days(7)),
            Unit::Month => next_month(date, 1),
            Unit::Quarter => next_month(date, 3),
            Unit::Year => NaiveDate::from_ymd_opt(date.year() + step.every.max(1) as i32, 1, 1),
        };
    }
    out
}

/// What a tick says.
pub fn tick_label(date: NaiveDate, unit: Unit) -> String {
    match unit {
        Unit::Day => date.format("%a %d").to_string(),
        Unit::Week => date.format("%d %b").to_string(),
        Unit::Month => date.format("%b %Y").to_string(),
        Unit::Quarter => format!("Q{} {}", date.month0() / 3 + 1, date.year()),
        Unit::Year => date.year().to_string(),
    }
}

/// One task as the strip draws it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// The task's row in the plan.
    pub index: usize,
    pub left: f64,
    pub right: f64,
    pub lane: usize,
    /// A milestone, drawn as a diamond centred between `left` and `right`.
    pub marker: bool,
    pub critical: bool,
    pub label: Label,
    /// Drawn as a callout: a bracket over the span with the name above it.
    #[serde(default)]
    pub callout: bool,
}

/// One task on the timeline, before it is laid out.
#[derive(Debug, Clone, Hash)]
pub struct Entry {
    pub index: usize,
    pub start: NaiveDateTime,
    pub finish: NaiveDateTime,
    pub marker: bool,
    pub critical: bool,
    pub name: String,
    pub callout: bool,
}

/// One tick of the scale: where it is, and its label, empty when it does not
/// fit before the next tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScaleTick {
    pub x: f64,
    pub label: String,
}

/// Everything the strip shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineLayout {
    /// What it was built from (see [`key_of`]); the same key means the same
    /// layout.
    pub key: u64,
    /// The width it was laid out for.
    pub width: f64,
    pub first_day: NaiveDate,
    pub total_days: f64,
    pub items: Vec<Item>,
    pub lanes: usize,
    pub ticks: Vec<ScaleTick>,
    pub caption: String,
    /// The plan's start and finish, written in the date pattern asked for.
    pub start: String,
    pub finish: String,
}

impl TimelineLayout {
    /// How tall the lanes are, all of them.
    pub fn lanes_height(&self) -> f64 {
        if self.items.is_empty() { HINT_H } else { self.lanes as f64 * LANE_H + 2.0 }
    }

    /// How tall the lanes are on screen, before the band scrolls.
    pub fn shown_height(&self) -> f64 {
        if self.items.is_empty() { HINT_H } else { self.lanes.min(LANES_SHOWN) as f64 * LANE_H + 2.0 }
    }

    /// Where a day falls on the strip.
    pub fn x_of(&self, date: NaiveDate) -> f64 {
        (date - self.first_day).num_days() as f64 / self.total_days * self.width
    }
}

/// The tasks on the timeline and the days the strip covers.
pub fn entries_of(project: &Project, show_critical: bool) -> (Vec<Entry>, NaiveDate, NaiveDate) {
    let entries: Vec<Entry> = project
        .tasks
        .iter()
        .enumerate()
        .filter(|(_, task)| task.on_timeline)
        .map(|(index, task)| Entry {
            index,
            start: task.scheduled.start,
            finish: task.scheduled.finish,
            marker: project.is_marker(index),
            critical: show_critical && crate::issues::shows_as_critical(project, index),
            name: task.name.clone(),
            callout: task.timeline_callout,
        })
        .collect();
    let first = entries.iter().map(|e| e.start.date()).fold(project.start_date.date(), NaiveDate::min);
    let last = entries
        .iter()
        .map(|e| e.finish.date())
        .fold(project.finish_date.date().max(first), NaiveDate::max);
    (entries, first, last)
}

/// A key that changes whenever anything the layout is built from does.
pub fn key_of(entries: &[Entry], (first, last): (NaiveDate, NaiveDate), project: &Project, width: f64) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    entries.hash(&mut hasher);
    (first, last, project.start_date, project.finish_date).hash(&mut hasher);
    (width.round() as i64).hash(&mut hasher);
    format!("{:?}", project.timeline_format).hash(&mut hasher);
    hasher.finish()
}

/// Lay the strip out at `width` pixels.
pub fn build(
    project: &Project,
    entries: Vec<Entry>,
    (first_day, last): (NaiveDate, NaiveDate),
    key: u64,
    width: f64,
    date_pattern: &str,
    measure: &mut dyn FnMut(&str) -> f64,
) -> TimelineLayout {
    let last_day = last + Duration::days(1);
    let total_days = (last_day - first_day).num_days().max(1) as f64;
    let x = |at: NaiveDateTime| timeline_fraction(&project.calendar, first_day, total_days, at) * width;
    let format = &project.timeline_format;
    let date_pattern = format.pattern(date_pattern);

    let mut items: Vec<Item> = Vec::with_capacity(entries.len());
    let mut spans: Vec<(f64, f64)> = Vec::with_capacity(entries.len());
    for entry in &entries {
        let start = x(entry.start);
        let bar = if entry.marker {
            (start - DIAMOND, start + DIAMOND)
        } else {
            let finish = x(entry.finish).max(start + MIN_BAR_W);
            (start, finish)
        };
        // With Show Task Dates on, the dates follow the name, as Project
        // writes them under it.
        let name = if format.show_task_dates {
            let start = entry.start.format(date_pattern).to_string();
            if entry.marker {
                format!("{}  {start}", entry.name)
            } else {
                format!("{}  {start} - {}", entry.name, entry.finish.format(date_pattern))
            }
        } else {
            entry.name.clone()
        };
        let (label, span) = if entry.callout {
            // A callout's name always sits over its span, never inside it.
            let text = ellipsize(&name, width.max(1.0), measure);
            let wide = measure(&text);
            let at = bar.0.clamp(0.0, (width - wide).max(0.0));
            (Label::Callout { x: at, width: wide, text }, (bar.0.min(at), bar.1.max(at + wide)))
        } else {
            place_label(&name, bar, entry.marker, width, measure)
        };
        spans.push(span);
        items.push(Item {
            index: entry.index,
            left: bar.0,
            right: bar.1,
            lane: 0,
            marker: entry.marker,
            critical: entry.critical,
            label,
            callout: entry.callout,
        });
    }
    let (lane_of, lanes) = pack_lanes(&spans);
    for (item, lane) in items.iter_mut().zip(lane_of) {
        item.lane = lane;
    }

    // The scale: ticks as far apart as the step promises, each named when
    // its name fits before the next one.
    let step = tick_step(width / total_days);
    let dates = ticks(first_day, last_day, step);
    let mut scale: Vec<ScaleTick> = Vec::with_capacity(dates.len());
    for (slot, date) in dates.iter().enumerate() {
        let at = (*date - first_day).num_days() as f64 / total_days * width;
        let next = dates
            .get(slot + 1)
            .map(|d| (*d - first_day).num_days() as f64 / total_days * width)
            .unwrap_or(width);
        let label = tick_label(*date, step.unit);
        let fits = measure(&label) * (SCALE_SIZE as f64 / LABEL_SIZE as f64) + 6.0 <= next - at;
        scale.push(ScaleTick { x: at, label: if fits { label } else { String::new() } });
    }

    let caption = match entries.len() {
        0 => "Timeline".to_string(),
        1 => "Timeline \u{2022} 1 task".to_string(),
        n => format!("Timeline \u{2022} {n} tasks"),
    };
    TimelineLayout {
        key,
        width,
        first_day,
        total_days,
        items,
        lanes,
        ticks: scale,
        caption,
        start: project.start_date.format(date_pattern).to_string(),
        finish: project.finish_date.max(project.start_date).format(date_pattern).to_string(),
    }
}

/// The task drawn at (`x`, `y`) of the lanes, if any: its bar, its diamond
/// or its name.
pub fn item_at(layout: &TimelineLayout, x: f64, y: f64) -> Option<usize> {
    let lane = (y / LANE_H).floor();
    if lane < 0.0 {
        return None;
    }
    let lane = lane as usize;
    layout.items.iter().find_map(|item| {
        let over_bar = (item.left - 2.0..=item.right + 2.0).contains(&x);
        let over_name = match &item.label {
            Label::Callout { x: at, width, .. } => (*at..=at + width).contains(&x),
            _ => false,
        };
        (item.lane == lane && (over_bar || over_name)).then_some(item.index)
    })
}

/// The Gantt chart's visible range on the strip, as (left, right) in the
/// strip's pixels, from the chart's scroll and scale.
pub fn window_on_strip(layout: &TimelineLayout, gantt_origin: NaiveDate, px_per_day: f64, (left, width): (f64, f64)) -> Option<(f64, f64)> {
    if px_per_day <= 0.0 || width <= 0.0 {
        return None;
    }
    let offset = (gantt_origin - layout.first_day).num_days() as f64;
    let from = (offset + left / px_per_day) / layout.total_days * layout.width;
    let to = (offset + (left + width) / px_per_day) / layout.total_days * layout.width;
    Some((from, to))
}

/// Where the chart is scrolled to put the left of its range at `x` on the
/// strip, the inverse of [`window_on_strip`].
pub fn chart_left_for(layout: &TimelineLayout, gantt_origin: NaiveDate, px_per_day: f64, x: f64) -> f64 {
    let offset = (gantt_origin - layout.first_day).num_days() as f64;
    (x / layout.width.max(1.0) * layout.total_days - offset) * px_per_day
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mono(text: &str) -> f64 {
        text.chars().count() as f64 * 6.0
    }

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn the_format_reaches_the_layout() {
        let start = day(2026, 3, 2).and_hms_opt(8, 0, 0).unwrap();
        let mut project = Project::blank(start);
        let id = project.allocate_task_id();
        let mut task = crate::model::Task::new(id, "Design", 5 * 480);
        task.on_timeline = true;
        task.timeline_callout = true;
        project.tasks.push(task);
        crate::schedule::schedule(&mut project).unwrap();
        project.timeline_format.show_task_dates = true;
        project.timeline_format.date_format = "%Y-%m-%d".into();
        let (entries, first, last) = entries_of(&project, false);
        let key = key_of(&entries, (first, last), &project, 800.0);
        let layout = build(&project, entries, (first, last), key, 800.0, "%d %b", &mut mono);
        assert!(layout.items[0].callout);
        assert!(matches!(&layout.items[0].label, Label::Callout { text, .. } if text.contains("2026-03-02")), "{:?}", layout.items[0].label);
        assert_eq!(layout.start, "2026-03-02", "the timeline's own date format");
        let mut plain = project.clone();
        plain.timeline_format = TimelineFormat::default();
        let (entries, ..) = entries_of(&plain, false);
        assert_ne!(key_of(&entries, (first, last), &plain, 800.0), key, "a format change lays out again");
    }

    #[test]
    fn packing_uses_as_few_lanes_as_the_deepest_overlap() {
        let (lanes, count) = pack_lanes(&[(0.0, 50.0), (10.0, 60.0), (70.0, 90.0), (20.0, 30.0)]);
        assert_eq!(count, 3);
        assert_eq!(lanes, vec![0, 1, 0, 2]);
    }

    #[test]
    fn a_name_that_fits_goes_inside_and_one_that_does_not_is_a_callout() {
        let (label, _) = place_label("Build", (0.0, 100.0), false, 1000.0, &mut mono);
        assert_eq!(label, Label::Inside { text: "Build".into() });
        let (label, span) = place_label("A long task name", (10.0, 30.0), false, 1000.0, &mut mono);
        assert!(matches!(label, Label::Callout { x, .. } if x == 10.0));
        assert_eq!(span, (10.0, 10.0 + 16.0 * 6.0));
    }

    #[test]
    fn the_scale_steps_up_as_a_day_gets_narrower() {
        assert_eq!(tick_step(60.0).unit, Unit::Day);
        assert_eq!(tick_step(10.0).unit, Unit::Week);
        assert_eq!(tick_step(2.5).unit, Unit::Month);
        assert_eq!(tick_step(0.01), Step { unit: Unit::Year, every: 20 });
    }

    #[test]
    fn ticks_fall_on_the_start_of_their_unit() {
        let months = ticks(day(2026, 1, 15), day(2026, 4, 30), Step { unit: Unit::Month, every: 1 });
        assert_eq!(months, vec![day(2026, 2, 1), day(2026, 3, 1), day(2026, 4, 1)]);
        assert_eq!(tick_label(day(2026, 4, 1), Unit::Quarter), "Q2 2026");
    }

    #[test]
    fn only_the_tasks_on_the_timeline_are_laid_out() {
        let mut project = Project::blank(day(2026, 3, 2).and_hms_opt(8, 0, 0).unwrap());
        project.tasks.push(crate::Task::new(1, "Off", 480));
        let mut on = crate::Task::new(2, "On", 480);
        on.on_timeline = true;
        project.tasks.push(on);
        crate::schedule(&mut project).unwrap();
        let (entries, first, last) = entries_of(&project, false);
        let layout = build(&project, entries, (first, last), 0, 800.0, "%d/%m/%y", &mut mono);
        assert_eq!(layout.items.iter().map(|i| i.index).collect::<Vec<_>>(), vec![1]);
        assert_eq!(layout.caption, "Timeline \u{2022} 1 task");
        assert_eq!(layout.lanes_height(), LANE_H + 2.0);
    }
}

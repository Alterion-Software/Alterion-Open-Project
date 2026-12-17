//! The Team Planner: one band per resource, each holding the tasks it is
//! booked on, stacked into sub-rows so no bar is drawn over another, and a
//! band at the bottom for the tasks nobody is booked on.
//!
//! Positions are pixels at the zoom asked for, with the resource names in a
//! column `NAME_COL_W` wide on the left, so a bar's x already includes it.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::scale::{Scale, chart_range, chart_width};
use super::theme::Token;
use crate::{Project, ResourceId};

/// Width of the left column, which holds the resource names.
pub const NAME_COL_W: f64 = 190.0;
/// Height of one bar, and the clear space below it before the next sub-row.
pub const BAR_H: f64 = 18.0;
pub const SUB_ROW_GAP: f64 = 4.0;
/// Space above the first sub-row of a band and below its last.
pub const BAND_PAD: f64 = 8.0;
/// The narrowest a bar is drawn. A milestone spans no time at all and would
/// otherwise be nothing.
pub const MIN_BAR_W: f64 = 3.0;
/// Clear space kept between a bar and a label drawn beside rather than in it.
pub const LABEL_GAP: f64 = 4.0;
/// How many sub-rows one band may grow to. What the cap turns away is counted
/// in the band's own note rather than dropped in silence.
pub const MAX_SUB_ROWS: usize = 12;
/// Roughly the width of a character at the size the labels are drawn.
pub const CHAR_W: f64 = 5.4;
/// Room a label keeps from the ends of its bar.
pub const LABEL_PADDING: f64 = 10.0;

/// What fits of a name in a bar `bar_width` across: the whole name, the
/// start of it with an ellipsis, or nothing when there is no room for
/// anything meaningful.
pub fn fit_bar_label(name: &str, bar_width: f64) -> String {
    let room = ((bar_width - LABEL_PADDING) / CHAR_W).floor();
    if room < 4.0 {
        return String::new();
    }
    let room = room as usize;
    if name.chars().count() <= room {
        return name.to_string();
    }
    name.chars().take(room.saturating_sub(1)).collect::<String>() + "\u{2026}"
}

/// A bar wanting a place in a band, in the pixels it will be drawn at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub task: usize,
    pub left: f64,
    pub right: f64,
}

/// A bar once the packing has placed it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub task: usize,
    pub left: f64,
    pub right: f64,
    /// Sub-row within the band, counted from the top of the band.
    pub row: usize,
    /// Clear pixels between this bar and the next one in the same sub-row, or
    /// infinity when nothing follows it.
    pub room_right: f64,
}

/// A packed band: where each bar goes, how tall the band came out, and what the
/// row cap turned away.
#[derive(Clone, Debug, PartialEq)]
pub struct Packed {
    pub slots: Vec<Slot>,
    pub rows: usize,
    pub turned_away: usize,
}

/// Stack a band's bars into sub-rows so that none is drawn over another.
///
/// Interval partitioning: bars are taken in start order and each goes in the
/// first sub-row whose last bar has already finished, which uses the fewest
/// rows. Bars that merely touch share a row, because a shared edge is not an
/// overlap.
pub fn pack_band(spans: &[Span], max_rows: usize) -> Packed {
    let mut ordered = spans.to_vec();
    // Ties keep the order they came in, so the same plan always packs the same.
    ordered.sort_by(|a, b| a.left.total_cmp(&b.left));

    let mut ends: Vec<f64> = Vec::new();
    let mut slots: Vec<Slot> = Vec::new();
    let mut turned_away = 0;

    for span in ordered {
        let row = match ends.iter().position(|end| *end <= span.left) {
            Some(row) => row,
            None if ends.len() < max_rows => {
                ends.push(span.right);
                ends.len() - 1
            }
            None => {
                turned_away += 1;
                continue;
            }
        };
        ends[row] = span.right;
        slots.push(Slot { task: span.task, left: span.left, right: span.right, row, room_right: f64::INFINITY });
    }

    // Slots are in start order, so within a sub-row each is followed by the bar
    // that crowds it. That distance is the room a narrow bar has for a label.
    let mut previous: Vec<Option<usize>> = vec![None; ends.len()];
    for i in 0..slots.len() {
        let (row, left) = (slots[i].row, slots[i].left);
        if let Some(before) = previous[row].replace(i) {
            slots[before].room_right = left - slots[before].right;
        }
    }

    Packed { slots, rows: ends.len(), turned_away }
}

/// How tall a band with this many sub-rows is drawn. An empty band is one
/// row tall: seeing who is idle is half the point of the view.
pub fn band_height(rows: usize) -> f64 {
    let rows = rows.max(1) as f64;
    BAND_PAD * 2.0 + rows * BAR_H + (rows - 1.0) * SUB_ROW_GAP
}

/// The y a sub-row's bars sit at, given the top of their band.
pub fn row_y(band_y: f64, row: usize) -> f64 {
    band_y + BAND_PAD + row as f64 * (BAR_H + SUB_ROW_GAP)
}

/// What the band says about work the row cap kept out of it.
pub fn cap_note(turned_away: usize) -> String {
    if turned_away == 0 {
        return String::new();
    }
    format!("+{turned_away} more, past the {MAX_SUB_ROWS} row cap")
}

/// One bar, ready to draw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamBar {
    pub task: usize,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub fill: Token,
    pub ink: Token,
    /// The name written in the bar, empty when the bar is too narrow for it.
    pub inside: String,
    /// The name written in the clear space after the bar, used only when it
    /// will not fit inside.
    pub outside: String,
}

/// One band, ready to draw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamBand {
    /// The resource the band is, or none for the unassigned tasks.
    pub resource: Option<ResourceId>,
    pub y: f64,
    pub height: f64,
    pub fill: Token,
    pub name: String,
    pub name_ink: Token,
    pub italic: bool,
    pub detail: String,
    pub detail_ink: Token,
    pub note: String,
    pub bars: Vec<TeamBar>,
}

/// The whole view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamScene {
    pub bands: Vec<TeamBand>,
    pub total_w: f64,
    pub height: f64,
    /// The timescale the bars are drawn at, to turn a drag back into days.
    pub px_per_day: f64,
}

/// Settle where a placed bar's label goes: inside when it fits, otherwise in
/// the clear space after it, never past the bar that follows nor off the end
/// of the chart.
pub fn bar_view(name: &str, slot: &Slot, band_y: f64, fill: Token, ink: Token, chart_right: f64) -> TeamBar {
    let w = slot.right - slot.left;
    let inside = fit_bar_label(name, w);
    let outside = if inside.is_empty() {
        let room = slot.room_right.min(chart_right - slot.right) - LABEL_GAP;
        fit_bar_label(name, room)
    } else {
        String::new()
    };
    TeamBar { task: slot.task, name: name.to_string(), x: slot.left, y: row_y(band_y, slot.row), w, fill, ink, inside, outside }
}

/// Lay the Team Planner out at `px_per_day`.
///
/// `overallocated` is the resources the last schedule found booked past what
/// they offer; their bands are marked, since spotting them is what the view
/// is laid out by resource for.
pub fn team_layout(project: &Project, px_per_day: f64, show_critical: bool, overallocated: &HashSet<ResourceId>) -> TeamScene {
    let (from, to) = chart_range(project);
    let scale = Scale { origin: from, px_per_day };
    let total_w = chart_width(from, to, scale.px_per_day) + NAME_COL_W;

    let span_of = |index: usize| {
        let task = &project.tasks[index];
        let left = NAME_COL_W + scale.x_work(&project.calendar, task.scheduled.start);
        let right = NAME_COL_W + scale.x_work(&project.calendar, task.scheduled.finish);
        Span { task: index, left, right: left + (right - left).max(MIN_BAR_W) }
    };

    let mut booked: HashMap<ResourceId, Vec<Span>> = HashMap::new();
    let mut waiting: Vec<Span> = Vec::new();
    for index in 0..project.tasks.len() {
        if project.is_summary(index) {
            continue;
        }
        let task = &project.tasks[index];
        if task.assignments.is_empty() {
            waiting.push(span_of(index));
            continue;
        }
        let span = span_of(index);
        let mut seen: Vec<ResourceId> = Vec::new();
        for assignment in &task.assignments {
            if !seen.contains(&assignment.resource) {
                seen.push(assignment.resource);
                booked.entry(assignment.resource).or_default().push(span);
            }
        }
    }

    let mut bands: Vec<TeamBand> = Vec::new();
    let mut y = 0.0;

    for (slot, resource) in project.resources.iter().enumerate() {
        let spans = booked.remove(&resource.id).unwrap_or_default();
        let count = spans.len();
        let packed = pack_band(&spans, MAX_SUB_ROWS);
        let height = band_height(packed.rows);
        let over = overallocated.contains(&resource.id);
        let bars = packed
            .slots
            .iter()
            .map(|slot| {
                let fill = if show_critical && crate::issues::shows_as_critical(project, slot.task) { Token::BarCritical } else { Token::Bar };
                bar_view(&project.tasks[slot.task].name, slot, y, fill, Token::OnBar, total_w)
            })
            .collect();
        bands.push(TeamBand {
            resource: Some(resource.id),
            y,
            height,
            fill: if over {
                Token::DangerBg
            } else if slot % 2 == 0 {
                Token::Surface
            } else {
                Token::Surface3
            },
            name: resource.name.clone(),
            name_ink: Token::Ink,
            italic: false,
            detail: if over { format!("{count} task(s) \u{00b7} overallocated") } else { format!("{count} task(s)") },
            detail_ink: if over { Token::Danger } else { Token::InkFaint },
            note: cap_note(packed.turned_away),
            bars,
        });
        y += height;
    }

    let count = waiting.len();
    let packed = pack_band(&waiting, MAX_SUB_ROWS);
    let height = band_height(packed.rows);
    let bars = packed
        .slots
        .iter()
        .map(|slot| bar_view(&project.tasks[slot.task].name, slot, y, Token::BarInactive, Token::Ink, total_w))
        .collect();
    bands.push(TeamBand {
        resource: None,
        y,
        height,
        fill: Token::Surface2,
        name: "Unassigned".to_string(),
        name_ink: Token::InkSoft,
        italic: true,
        detail: format!("{count} task(s) with nobody booked"),
        detail_ink: Token::InkFaint,
        note: cap_note(packed.turned_away),
        bars,
    });
    y += height;

    TeamScene { bands, total_w, height: y + 20.0, px_per_day: scale.px_per_day }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(task: usize, left: f64, right: f64) -> Span {
        Span { task, left, right }
    }

    #[test]
    fn overlapping_bars_stack_and_touching_ones_share_a_row() {
        let packed = pack_band(&[span(0, 0.0, 10.0), span(1, 5.0, 15.0), span(2, 10.0, 20.0)], 12);
        assert_eq!(packed.rows, 2);
        let row = |task: usize| packed.slots.iter().find(|s| s.task == task).unwrap().row;
        assert_eq!((row(0), row(1), row(2)), (0, 1, 0));
        assert_eq!(packed.slots.iter().find(|s| s.task == 0).unwrap().room_right, 0.0);
    }

    #[test]
    fn the_cap_counts_what_it_turns_away() {
        let spans: Vec<Span> = (0..5).map(|n| span(n, 0.0, 10.0)).collect();
        let packed = pack_band(&spans, 3);
        assert_eq!((packed.rows, packed.turned_away), (3, 2));
        assert_eq!(cap_note(2), "+2 more, past the 12 row cap");
    }

    #[test]
    fn a_band_is_as_tall_as_its_rows_and_an_empty_one_is_one_row() {
        assert_eq!(band_height(0), band_height(1));
        assert_eq!(band_height(2), 16.0 + 36.0 + 4.0);
        assert_eq!(row_y(100.0, 1), 100.0 + 8.0 + 22.0);
    }

    #[test]
    fn a_name_too_long_for_its_bar_is_cut_or_dropped() {
        assert_eq!(fit_bar_label("Design", 100.0), "Design");
        assert_eq!(fit_bar_label("A very long task name", 60.0), "A very l\u{2026}");
        assert_eq!(fit_bar_label("Design", 20.0), "");
    }

    #[test]
    fn every_resource_gets_a_band_and_the_unassigned_come_last() {
        let mut project = Project::blank(chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap());
        project.resources.push(crate::Resource::new(1, "Ana"));
        project.tasks.push(crate::Task::new(1, "Alone", 480));
        let scene = team_layout(&project, 26.0, false, &HashSet::new());
        assert_eq!(scene.bands.len(), 2);
        assert_eq!(scene.bands[1].name, "Unassigned");
        assert_eq!(scene.bands[1].bars.len(), 1);
        assert_eq!(scene.bands[0].fill, Token::Surface);
    }
}

//! The charts the Report tab and the Schedule Risk dialog draw: lines over a
//! date axis (cumulative cost, work burndown, an S-curve), horizontal bars
//! (percent complete, cost and work by task or resource) and a histogram with
//! its cumulative curve laid over it.
//!
//! Painted on a `canvas` with the same labels and rules as the agile burn
//! charts in `views`, so every chart in the product reads the same way.

use chrono::NaiveDate;
use gpui::{Bounds, Hsla, PathBuilder, canvas, point, prelude::*, px, size};

use crate::theme::Colours;
use crate::views::{hline, paint_label, stroke_points, vline};

pub use aop_core::view::charts::{axis_range, nice_ceiling};

/// One line of a line chart.
pub struct Line {
    pub values: Vec<f64>,
    pub colour: Hsla,
    pub width: f32,
    pub dashed: bool,
}

const LEFT: f32 = 64.0;
const RIGHT: f32 = 16.0;
const TOP: f32 = 10.0;
const BOTTOM: f32 = 30.0;

/// Lines across a date axis. `marker` is a date drawn as a dashed rule with
/// `marker_label` beside it: the status date on a report. A line may be
/// shorter than the axis: earned value stops at the status date.
pub fn line_chart(
    dates: Vec<NaiveDate>,
    lines: Vec<Line>,
    marker: Option<(NaiveDate, &'static str)>,
    tick: fn(f64) -> String,
    height: f32,
    c: Colours,
) -> impl IntoElement {
    let (floor, peak) = axis_range(lines.iter().flat_map(|l| l.values.iter().copied()));
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let width = f32::from(bounds.size.width);
            let (left, right, top, base) = (ox + LEFT, ox + width - RIGHT, oy + TOP, oy + height - BOTTOM);
            let count = dates.len();
            let x_of = |i: usize| if count <= 1 { left } else { left + i as f32 / (count - 1) as f32 * (right - left) };
            let y_of = |v: f64| base - ((v - floor) / (peak - floor)) as f32 * (base - top);

            for step in 0..=4 {
                let value = floor + (peak - floor) * step as f64 / 4.0;
                let y = y_of(value);
                hline(left, right, y, 1.0, c.grid_line, window);
                paint_label(tick(value), (left - 8.0, y + 3.5), 9.5, c.ink_faint, 1.0, window, cx);
            }
            vline(left, top, base, 1.5, c.line, window);
            hline(left, right, y_of(0.0), 1.5, c.line, window);

            let stride = (count / 6).max(1);
            for (i, date) in dates.iter().enumerate().filter(|(i, _)| i % stride == 0) {
                let x = x_of(i);
                vline(x, base, base + 4.0, 1.0, c.line, window);
                paint_label(date.format("%d %b %y").to_string(), (x, base + 16.0), 9.5, c.ink_faint, 0.5, window, cx);
            }

            if let Some((day, label)) = marker
                && let Some(i) = dates.iter().rposition(|d| *d <= day)
            {
                let x = x_of(i);
                let mut rule = PathBuilder::stroke(px(1.0)).dash_array(&[px(3.0), px(3.0)]);
                rule.move_to(point(px(x), px(top)));
                rule.line_to(point(px(x), px(base)));
                if let Ok(path) = rule.build() {
                    window.paint_path(path, c.contextual);
                }
                paint_label(label.to_string(), (x - 4.0, top + 9.0), 9.5, c.ink_faint, 1.0, window, cx);
            }

            for line in &lines {
                let points: Vec<(f64, f64)> =
                    line.values.iter().enumerate().map(|(i, v)| (x_of(i) as f64, y_of(*v) as f64)).collect();
                let dash = line.dashed.then_some([5.0, 4.0]);
                stroke_points(&points, 0.0, 0.0, line.width, dash, line.colour, window);
            }
        },
    )
    .w_full()
    .h(px(height))
}

/// One row of a bar chart: its label and its segments, drawn side by side
/// (`stacked` false) or end to end (`stacked` true).
pub struct BarRow {
    pub label: String,
    pub values: Vec<f64>,
}

const BAR_ROW_H: f32 = 26.0;
const BAR_LABEL_W: f32 = 170.0;

/// Horizontal bars, one row per item, scaled to the largest.
pub fn bar_chart(
    rows: Vec<BarRow>,
    colours: Vec<Hsla>,
    stacked: bool,
    tick: fn(f64) -> String,
    c: Colours,
) -> impl IntoElement {
    let reach = |row: &BarRow| if stacked { row.values.iter().sum() } else { row.values.iter().copied().fold(0.0, f64::max) };
    let peak = nice_ceiling(rows.iter().map(reach).fold(0.0, f64::max));
    let height = rows.len() as f32 * BAR_ROW_H + BOTTOM;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let width = f32::from(bounds.size.width);
            let left = ox + BAR_LABEL_W;
            let right = ox + width - RIGHT;
            let base = oy + rows.len() as f32 * BAR_ROW_H;
            let x_of = |v: f64| left + (v / peak).clamp(0.0, 1.0) as f32 * (right - left);

            for step in 0..=4 {
                let value = peak * step as f64 / 4.0;
                let x = x_of(value);
                vline(x, oy, base, 1.0, c.grid_line, window);
                paint_label(tick(value), (x, base + 16.0), 9.5, c.ink_faint, 0.5, window, cx);
            }
            vline(left, oy, base, 1.5, c.line, window);

            for (r, row) in rows.iter().enumerate() {
                let y = oy + r as f32 * BAR_ROW_H;
                paint_label(clip_label(&row.label, 26),(left - 8.0, y + BAR_ROW_H / 2.0 + 4.0), 10.5, c.ink_soft, 1.0, window, cx);
                let segments = row.values.len().max(1) as f32;
                let mut from = 0.0;
                for (s, value) in row.values.iter().enumerate() {
                    let colour = colours.get(s).copied().unwrap_or(c.bar);
                    let (x1, x2, y1, h) = if stacked {
                        let start = from;
                        from += value;
                        (x_of(start), x_of(from), y + 5.0, BAR_ROW_H - 10.0)
                    } else {
                        let h = (BAR_ROW_H - 10.0) / segments;
                        (left, x_of(*value), y + 5.0 + s as f32 * h, h)
                    };
                    if x2 > x1 {
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(px(x1), px(y1)), size(px(x2 - x1), px(h.max(2.0)))),
                            colour,
                        ));
                    }
                }
            }
        },
    )
    .w_full()
    .h(px(height))
}

/// Where a row label goes when it is too long for the room under a column
/// or beside a bar.
fn clip_label(label: &str, most: usize) -> String {
    if label.chars().count() > most {
        label.chars().take(most.saturating_sub(1)).chain(std::iter::once('\u{2026}')).collect()
    } else {
        label.to_string()
    }
}

const COLUMN_LABEL_H: f32 = 34.0;

/// Vertical columns, one group per row with its values side by side:
/// Project's Clustered Column chart. Negative values hang below the zero
/// line.
pub fn column_chart(
    rows: Vec<BarRow>,
    colours: Vec<Hsla>,
    tick: fn(f64) -> String,
    height: f32,
    c: Colours,
) -> impl IntoElement {
    let (floor, peak) = axis_range(rows.iter().flat_map(|r| r.values.iter().copied()));
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let width = f32::from(bounds.size.width);
            let (left, right, top, base) = (ox + LEFT, ox + width - RIGHT, oy + TOP, oy + height - COLUMN_LABEL_H);
            let y_of = |v: f64| base - ((v - floor) / (peak - floor)).clamp(0.0, 1.0) as f32 * (base - top);
            for step in 0..=4 {
                let value = floor + (peak - floor) * step as f64 / 4.0;
                let y = y_of(value);
                hline(left, right, y, 1.0, c.grid_line, window);
                paint_label(tick(value), (left - 8.0, y + 3.5), 9.5, c.ink_faint, 1.0, window, cx);
            }
            vline(left, top, base, 1.5, c.line, window);
            let zero = y_of(0.0);
            hline(left, right, zero, 1.5, c.line, window);

            let groups = rows.len().max(1) as f32;
            let slot = (right - left) / groups;
            let most = ((slot / 6.0) as usize).max(3);
            for (r, row) in rows.iter().enumerate() {
                let x = left + r as f32 * slot;
                let inner = slot * 0.7;
                let each = inner / row.values.len().max(1) as f32;
                for (s, value) in row.values.iter().enumerate() {
                    let colour = colours.get(s).copied().unwrap_or(c.bar);
                    let x1 = x + slot * 0.15 + s as f32 * each;
                    let (y1, y2) = {
                        let y = y_of(*value);
                        (y.min(zero), y.max(zero))
                    };
                    if y2 > y1 {
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(px(x1), px(y1)), size(px((each - 1.0).max(1.0)), px(y2 - y1))),
                            colour,
                        ));
                    }
                }
                paint_label(clip_label(&row.label, most), (x + slot / 2.0, base + 16.0), 9.5, c.ink_soft, 0.5, window, cx);
            }
        },
    )
    .w_full()
    .h(px(height))
}

/// One slice per row, sized by its share of the total: Project's Pie chart.
/// Rows at or below zero have no share to draw and are left out of the key's
/// percentages too.
pub fn pie_chart(slices: Vec<(String, f64)>, colours: Vec<Hsla>, height: f32, c: Colours) -> impl IntoElement {
    let total: f64 = slices.iter().map(|(_, v)| v.max(0.0)).sum();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let radius = (height / 2.0 - 12.0).max(10.0);
            let (cx0, cy0) = (ox + 12.0 + radius, oy + height / 2.0);
            if total <= 0.0 {
                paint_label("Nothing to share out.".into(), (ox + 12.0, cy0), 11.0, c.ink_soft, 0.0, window, cx);
                return;
            }
            let mut angle = -std::f64::consts::FRAC_PI_2;
            let key_x = cx0 + radius + 24.0;
            for (i, (label, value)) in slices.iter().enumerate() {
                let colour = colours.get(i % colours.len().max(1)).copied().unwrap_or(c.bar);
                let share = value.max(0.0) / total;
                if share > 0.0 {
                    let sweep = share * std::f64::consts::TAU;
                    // Short straight steps along the arc: a slice needs no
                    // more than one every three degrees to read as round.
                    let steps = ((sweep / 0.05).ceil() as usize).max(1);
                    let mut path = PathBuilder::fill();
                    path.move_to(point(px(cx0), px(cy0)));
                    for step in 0..=steps {
                        let a = angle + sweep * step as f64 / steps as f64;
                        path.line_to(point(px(cx0 + radius * a.cos() as f32), px(cy0 + radius * a.sin() as f32)));
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, colour);
                    }
                    angle += sweep;
                }
                let y = oy + 14.0 + i as f32 * 18.0;
                if y + 8.0 > oy + height {
                    continue;
                }
                window.paint_quad(gpui::fill(Bounds::new(point(px(key_x), px(y - 8.0)), size(px(10.0), px(10.0))), colour));
                paint_label(
                    format!("{} ({:.0}%)", clip_label(label, 30), share * 100.0),
                    (key_x + 16.0, y + 1.0),
                    10.5,
                    c.ink_soft,
                    0.0,
                    window,
                    cx,
                );
            }
        },
    )
    .w_full()
    .h(px(height))
}

/// A histogram of counts with a cumulative probability curve (0 to 100%)
/// over it on its own scale, read off the right-hand axis.
pub fn histogram(
    labels: Vec<String>,
    counts: Vec<u32>,
    cumulative: Vec<f64>,
    height: f32,
    c: Colours,
) -> impl IntoElement {
    let peak = nice_ceiling(counts.iter().copied().max().unwrap_or(1) as f64);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let width = f32::from(bounds.size.width);
            let (left, right, top, base) = (ox + 44.0, ox + width - 44.0, oy + TOP, oy + height - BOTTOM);
            let count = counts.len().max(1);
            let slot = (right - left) / count as f32;

            for step in 0..=4 {
                let share = step as f32 / 4.0;
                let y = base - share * (base - top);
                hline(left, right, y, 1.0, c.grid_line, window);
                paint_label(format!("{:.0}", peak * share as f64), (left - 6.0, y + 3.5), 9.5, c.ink_faint, 1.0, window, cx);
                paint_label(format!("{:.0}%", share * 100.0), (right + 6.0, y + 3.5), 9.5, c.ink_faint, 0.0, window, cx);
            }
            vline(left, top, base, 1.5, c.line, window);
            vline(right, top, base, 1.5, c.line, window);
            hline(left, right, base, 1.5, c.line, window);

            for (i, n) in counts.iter().enumerate() {
                let h = (*n as f64 / peak) as f32 * (base - top);
                let x = left + i as f32 * slot;
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(x + 1.0), px(base - h)), size(px((slot - 2.0).max(1.0)), px(h))),
                    c.bar,
                ));
            }
            let stride = (count / 6).max(1);
            for (i, label) in labels.iter().enumerate().filter(|(i, _)| i % stride == 0) {
                let x = left + (i as f32 + 0.5) * slot;
                paint_label(label.clone(), (x, base + 16.0), 9.5, c.ink_faint, 0.5, window, cx);
            }
            let points: Vec<(f64, f64)> = cumulative
                .iter()
                .enumerate()
                .map(|(i, p)| ((left + (i as f32 + 1.0) * slot) as f64, (base - *p as f32 * (base - top)) as f64))
                .collect();
            stroke_points(&points, 0.0, 0.0, 2.5, None, c.accent_bright, window);
        },
    )
    .w_full()
    .h(px(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_gridline_is_a_round_number_at_or_above_the_data() {
        assert_eq!(nice_ceiling(0.0), 1.0);
        assert_eq!(nice_ceiling(7.0), 10.0);
        assert_eq!(nice_ceiling(1234.0), 2000.0);
        assert_eq!(nice_ceiling(220.0), 250.0);
    }

    #[test]
    fn an_axis_reaches_below_zero_only_when_the_data_does() {
        assert_eq!(axis_range([3.0, 7.0].into_iter()), (0.0, 10.0));
        assert_eq!(axis_range([-30.0, 7.0].into_iter()), (-50.0, 10.0));
        assert_eq!(axis_range([-30.0, -2.0].into_iter()), (-50.0, 0.0));
        assert_eq!(axis_range(std::iter::empty()), (0.0, 1.0));
        assert_eq!(axis_range([f64::NAN, 4.0].into_iter()), (0.0, 5.0));
    }

    #[test]
    fn long_labels_are_cut_with_an_ellipsis() {
        assert_eq!(clip_label("Short", 26), "Short");
        assert_eq!(clip_label("abcdef", 4), "abc\u{2026}");
    }
}

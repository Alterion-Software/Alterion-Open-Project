//! Which rows and which stretch of a chart a scrolled pane is showing.
//!
//! Rows are a fixed height, so the ones inside a viewport can be worked out
//! arithmetically, and only those drawn. A renderer that draws the whole
//! scene at once (a printed page, a web view that virtualises on its own) can
//! ignore all of this.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::scale::ROW_H;

/// The rows a pane is showing, as a half open range.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RowWindow {
    /// Index into the visible-row list, not into the plan.
    pub first: usize,
    /// One past the last row to draw.
    pub end: usize,
}

impl RowWindow {
    /// The rows that are drawn.
    ///
    /// A range rather than a `contains` test, because that is what the callers
    /// actually want: the row list is held in the order it is drawn in, so the
    /// rows on screen are a slice of it, and asking a plan of a hundred and
    /// fifty thousand tasks which of them are on screen one at a time is the
    /// whole cost this window exists to avoid.
    pub fn lines(&self) -> Range<usize> {
        self.first..self.end
    }

    /// Whether anything between two rows is drawn.
    ///
    /// A link between two rows that are both off screen still crosses the pane
    /// when one is above it and the other below, so a link is kept whenever its
    /// span touches the window rather than only when an end does.
    pub fn spans(&self, a: usize, b: usize) -> bool {
        let (low, high) = if a <= b { (a, b) } else { (b, a) };
        low < self.end && high >= self.first
    }

    /// Every row of a list `rows` long.
    pub fn all(rows: usize) -> Self {
        RowWindow { first: 0, end: rows }
    }
}

/// The stretch of the timescale a pane is showing, in pixels.
///
/// The chart is as wide as the plan is long, so a year at day zoom is a few
/// thousand pixels of gridlines, tick labels and weekend shading that exist
/// whatever the pane happens to be scrolled to. Only the stretch on screen is
/// worth drawing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpanWindow {
    pub left: f64,
    pub right: f64,
}

impl SpanWindow {
    /// The whole width, for a chart drawn at once.
    pub const ALL: SpanWindow = SpanWindow { left: f64::NEG_INFINITY, right: f64::INFINITY };

    /// Whether something spanning `left..right` shows at all.
    ///
    /// Everything a chart draws has a width: a tick is a cell, a shaded day is
    /// a column and a bar runs from one date to another, so a point test would
    /// have to pick one of an element's two edges and would drop whatever
    /// straddles the edge of the window. A point is `overlaps(x, x)`.
    pub fn overlaps(&self, left: f64, right: f64) -> bool {
        right >= self.left && left <= self.right
    }
}

/// How tall the rows of a plan are altogether, with the line at the bottom
/// the table keeps for typing a new task into. The chart leaves the same line
/// empty, so both panes have the same height to scroll through.
pub fn content_height(rows: usize) -> f64 {
    (rows + 1) as f64 * ROW_H
}

/// How far down the panes can be scrolled.
pub fn max_top(rows: usize, height: f64) -> f64 {
    (content_height(rows) - height).max(0.0)
}

/// The lines a pane `height` tall scrolled to `top` shows, out of `total`.
pub fn lines_in_view(top: f64, height: f64, total: usize) -> Range<usize> {
    let first = ((top.max(0.0) / ROW_H).floor() as usize).min(total);
    let end = (((top.max(0.0) + height.max(0.0)) / ROW_H).ceil() as usize + 1).min(total);
    first..end.max(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_reaching_into_the_pane_is_kept_though_it_starts_before_it() {
        let span = SpanWindow { left: 2000.0, right: 2800.0 };
        assert!(span.overlaps(0.0, 5000.0));
        assert!(!span.overlaps(0.0, 100.0));
    }

    #[test]
    fn a_link_crossing_the_window_is_kept_though_neither_end_shows() {
        let w = RowWindow { first: 50, end: 60 };
        assert!(!w.lines().contains(&2));
        assert!(w.spans(2, 150));
        assert!(!w.spans(0, 1));
    }

    #[test]
    fn a_pane_builds_exactly_the_lines_it_shows() {
        assert_eq!(lines_in_view(ROW_H / 2.0, ROW_H * 10.0, 150_000), 0..12);
        assert_eq!(lines_in_view(ROW_H * 100.0, ROW_H * 10.0, 105), 100..105);
        assert_eq!(lines_in_view(0.0, 400.0, 0), 0..0);
        assert_eq!(max_top(100, ROW_H * 10.0), ROW_H * 91.0);
    }
}

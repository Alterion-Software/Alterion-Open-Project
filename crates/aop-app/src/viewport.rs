//! Which rows a scrolled pane is actually showing.
//!
//! A plan of a few hundred tasks draws tens of thousands of nodes if every row
//! is laid out, and all of them are re-diffed whenever anything in the plan
//! changes, whether or not it is on screen. Since rows are a fixed height, the
//! ones inside the scrolled viewport can be worked out arithmetically and only
//! those built. The grid and the chart share one vertical position
//! (`GridScroll`), which is why they use the arithmetic here rather than
//! gpui's own list. The simple case has a ready answer as well:
//! [`virtual_rows`] at the bottom wraps `uniform_list`, which measures one row
//! and lays out only the visible ones, and is what a single list (the
//! resource sheet, a long picker) should use.

use gpui::{App, Entity};

use crate::gantt::ROW_H;

/// The height to assume before a pane has told us its own.
///
/// A pane reports its height with its first scroll, which is after the first
/// paint. Guessing low would leave a gap at the bottom of the pane until
/// something moved, so this guesses high, but not as high as it used to: at
/// fourteen hundred the first paint drew ninety rows, and rows are the biggest
/// consumer of the renderer's ration of clipping layers. Nine hundred covers
/// any window this application is usable in and draws two thirds as many.
pub const ASSUMED_HEIGHT: f64 = 900.0;

/// The width to assume before a pane has told us its own. See `ASSUMED_HEIGHT`.
pub const ASSUMED_WIDTH: f64 = 2400.0;

pub use aop_core::view::window::{RowWindow, SpanWindow, content_height, lines_in_view, max_top};

/// A pane's scroll position and size, as its own events report them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneScroll {
    pub top: f64,
    pub height: f64,
    pub left: f64,
    pub width: f64,
}

impl Default for PaneScroll {
    fn default() -> Self {
        PaneScroll {
            top: 0.0,
            height: ASSUMED_HEIGHT,
            left: 0.0,
            width: ASSUMED_WIDTH,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_reaching_into_the_pane_is_kept_though_it_starts_before_it() {
        // A task running from January into June is drawn when the pane shows
        // March, even though neither of its ends is on screen.
        let span = SpanWindow { left: 2000.0, right: 2800.0 };
        assert!(span.overlaps(0.0, 5000.0));
        assert!(!span.overlaps(0.0, 100.0));
    }

    #[test]
    fn a_link_crossing_the_window_is_kept_though_neither_end_shows() {
        let w = RowWindow { first: 50, end: 60 };
        assert!(!w.lines().contains(&2));
        assert!(!w.lines().contains(&150));
        assert!(w.spans(2, 150), "its line still crosses the pane");
        assert!(!w.spans(0, 1), "this one is wholly above");
    }

    #[test]
    fn a_pane_builds_exactly_the_lines_it_shows() {
        // Scrolled half a line in, a pane ten lines tall shows parts of
        // eleven, and nothing past the end of the plan.
        assert_eq!(lines_in_view(ROW_H / 2.0, ROW_H * 10.0, 150_000), 0..12);
        assert_eq!(lines_in_view(ROW_H * 100.0, ROW_H * 10.0, 105), 100..105);
        assert_eq!(lines_in_view(0.0, 400.0, 0), 0..0);
    }

    #[test]
    fn the_panes_stop_with_the_last_line_at_the_bottom() {
        // The line for typing a new task is part of what can be scrolled to.
        assert_eq!(max_top(100, ROW_H * 10.0), ROW_H * 91.0);
        assert_eq!(max_top(3, 900.0), 0.0, "a short plan does not scroll");
    }
}

/// Which column is being dragged wider, where the drag started and how wide it
/// was then.
pub type ColumnDrag = Option<(usize, f64, f64)>;

/// Which rows both panes are showing, to the pixel.
///
/// The one vertical position for the table and the chart together. Each pane
/// reads `top` to place its rows and writes it (through [`scroll_rows`] or
/// [`scroll_to`]) when it is scrolled, so the two cannot come apart: there is
/// one number, not two being kept in step. `height` is the height of the
/// panes' bodies, written by whichever pane last measured it (both measure
/// the same box, below a heading of `gantt::header_height` and above a rail of
/// [`RAIL_H`]).
#[derive(Clone)]
pub struct GridScroll(pub Entity<PaneScroll>);

/// The strip along the bottom of each pane that scrolls it sideways, and the
/// width of the bar down the right that scrolls both panes.
pub const RAIL_H: f64 = 11.0;

/// A wheel's travel, in pixels of plan, and which way the plan should move.
///
/// gpui reports a wheel as positive when the content should come towards the
/// top of the window's coordinates (the finger moving up the trackpad), so it
/// is negated here: what comes back is how much to add to `top`. A line is
/// not a pixel: a mouse reports lines, a trackpad pixels.
pub fn wheel_travel(event: &gpui::ScrollEvent) -> (f64, f64) {
    // A plan is a long list, and one notch moving three rows makes getting
    // down it feel like work.
    const SPEED: f64 = 1.8;
    let delta = event.delta.pixel_delta(gpui::px(20.0));
    let x: f64 = f32::from(delta.x).into();
    let y: f64 = f32::from(delta.y).into();
    (-x * SPEED, -y * SPEED)
}

/// Move both panes down (or up, for a negative `by`) by `by` pixels.
pub fn scroll_rows(scroll: &GridScroll, by: f64, rows: usize, cx: &mut App) {
    let at = scroll.0.read(cx).top;
    scroll_to(scroll, at + by, rows, cx);
}

/// Put both panes at `top`, held inside the plan. Written only when it moves,
/// because every write redraws both panes.
pub fn scroll_to(scroll: &GridScroll, top: f64, rows: usize, cx: &mut App) {
    scroll.0.update(cx, |pane, cx| {
        let next = top.clamp(0.0, max_top(rows, pane.height));
        if (next - pane.top).abs() >= 0.5 {
            pane.top = next;
            cx.notify();
        }
    });
}

/// Scroll the least distance that puts `line` wholly on screen.
pub fn reveal(scroll: &GridScroll, line: usize, rows: usize, cx: &mut App) {
    let (top, height) = {
        let pane = scroll.0.read(cx);
        (pane.top, pane.height)
    };
    let y = line as f64 * ROW_H;
    if y < top {
        scroll_to(scroll, y, rows, cx);
    } else if y + ROW_H > top + height {
        scroll_to(scroll, y + ROW_H - height, rows, cx);
    }
}

/// Record how tall the panes' bodies are, when it has changed.
pub fn measured(scroll: &GridScroll, height: f64, cx: &mut App) {
    scroll.0.update(cx, |pane, cx| {
        if (pane.height - height).abs() >= 0.5 {
            pane.height = height;
            cx.notify();
        }
    });
}


/// Which rows and which stretch of the timescale the chart is showing.
#[derive(Clone)]
pub struct ChartScroll(pub Entity<PaneScroll>);

/// The shell's virtualised list, for the long lists that are not the table
/// beside the chart. That table and the chart keep one position between them
/// in [`GridScroll`] and build only [`lines_in_view`], since two panes that
/// must stay aligned to the row are better placed by one number than by two
/// copied back and forth.
pub use alterion_shell::viewport::virtual_rows;

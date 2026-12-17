//! What every view draws, worked out without drawing it.
//!
//! Each view of the plan (the Gantt chart, the Timeline, the usage views, the
//! Network Diagram, the Calendar, the Team Planner, the resource graph and the
//! reports) is computed here as a scene: plain, serialisable data in the
//! view's own units (days, rows, pixels at a stated zoom), with colours named
//! by theme token rather than given. The desktop application paints these
//! scenes; a web front end can ask for the same scene as JSON and paint it
//! the same way, so the two cannot drift apart.
//!
//! The one thing a scene cannot know is how wide a piece of text is in the
//! font it will be drawn in. That is the [`Measure`] the caller passes in.
//! [`Estimate`] is a measure for callers that have no font to ask.

pub mod calendar;
pub mod charts;
pub mod filter;
pub mod gantt;
pub mod graph;
pub mod links;
pub mod network;
pub mod report;
pub mod rows;
pub mod scale;
pub mod scene;
pub mod team;
pub mod theme;
pub mod timeline;
pub mod tips;
pub mod usage;
pub mod window;

pub use scene::{ViewKind, ViewRequest, ViewScene, scene, scene_json};

/// How wide a piece of text is when drawn.
///
/// Scenes fit labels to the room they have (inside a bar or beside it, cut
/// short with an ellipsis), so they need to know how wide a label will be.
/// The desktop application shapes the text with its own font; a web page can
/// pass a measure backed by a canvas, or take the [`Estimate`].
pub trait Measure {
    /// The width of `text` drawn at `size` pixels, in pixels.
    fn width(&self, text: &str, size: f32, bold: bool) -> f32;
}

/// A measure that needs no font: every character the same width, a fixed
/// share of the type size.
///
/// The share is what the chart's own label fitting has always assumed for
/// its type: 0.62 of the size per character, so a ten pixel label takes 6.2
/// pixels a character. Bold text is taken as a little wider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Estimate {
    pub em: f32,
}

impl Estimate {
    /// The chart's long-standing estimate.
    pub const CHART: Estimate = Estimate { em: 0.62 };
}

impl Default for Estimate {
    fn default() -> Self {
        Self::CHART
    }
}

impl Measure for Estimate {
    fn width(&self, text: &str, size: f32, bold: bool) -> f32 {
        let per = self.em * size * if bold { 1.06 } else { 1.0 };
        text.chars().count() as f32 * per
    }
}

/// A [`Measure`] for one size and weight, as the closures the layouts take.
pub fn measure_at<'a>(measure: &'a dyn Measure, size: f32, bold: bool) -> impl FnMut(&str) -> f64 + 'a {
    move |text: &str| measure.width(text, size, bold) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_estimate_is_the_charts_six_point_two_a_character_at_ten_pixels() {
        let w = Estimate::CHART.width("abcde", 10.0, false);
        assert!((w - 31.0).abs() < 1e-4);
        assert!(Estimate::CHART.width("abcde", 10.0, true) > w);
    }
}

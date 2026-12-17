//! The arithmetic every chart shares: round numbers for the top of an axis,
//! the range a value axis spans, and where a point of a series lands in a
//! plot. Every chart in the product (the report pages, the agile burn
//! charts, the resource graph, the risk histogram) scales its axis here, so
//! they all read the same way.

use serde::{Deserialize, Serialize};

/// A round number at or above `raw`, for the top gridline: 1, 2, 2.5 or 5
/// times a power of ten.
pub fn nice_ceiling(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let magnitude = 10f64.powf(raw.log10().floor());
    for step in [1.0, 2.0, 2.5, 5.0, 10.0] {
        if magnitude * step >= raw {
            return magnitude * step;
        }
    }
    raw
}

/// The range a value axis spans: zero to a round number above the data, and
/// down to a round number below it when anything is negative, so a variance
/// that goes under zero is drawn under the zero line rather than off the
/// chart.
pub fn axis_range(values: impl Iterator<Item = f64>) -> (f64, f64) {
    let (low, high) = values
        .filter(|v| v.is_finite())
        .fold((0.0f64, 0.0f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let floor = if low < 0.0 { -nice_ceiling(-low) } else { 0.0 };
    let peak = if high > 0.0 || floor == 0.0 { nice_ceiling(high) } else { 0.0 };
    (floor, peak)
}

/// A whole number at or above `raw` a person would choose for the top of an
/// axis of counts or minutes: 1, 2, 5 or 10 times a power of ten.
pub fn nice_peak(raw: i64) -> i64 {
    if raw <= 0 {
        return 1;
    }
    let magnitude = 10i64.pow(raw.to_string().len() as u32 - 1);
    for step in [1, 2, 5, 10] {
        let candidate = magnitude * step;
        if candidate >= raw {
            return candidate;
        }
    }
    raw
}

/// A tick label in the axis's own unit, without repeating the unit each
/// time: the unit is named once, in the axis title.
pub fn axis_tick(value: i64, per_unit: f64) -> String {
    let scaled = value as f64 / per_unit;
    if scaled.fract().abs() < 0.05 { format!("{scaled:.0}") } else { format!("{scaled:.1}") }
}

/// Where the plot sits inside a chart, leaving room for the labels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Plot {
    pub width: f64,
    pub height: f64,
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Plot {
    /// A plot with the margins the agile burn charts use.
    pub fn new(width: f64, height: f64) -> Self {
        Plot { width, height, left: 56.0, top: 10.0, right: 14.0, bottom: 30.0 }
    }

    pub fn inner_w(&self) -> f64 {
        self.width - self.left - self.right
    }

    pub fn inner_h(&self) -> f64 {
        self.height - self.top - self.bottom
    }

    /// Where a point sits, given its position in the series and its value.
    pub fn point(&self, index: usize, count: usize, value: i64, peak: i64) -> (f64, f64) {
        let x = if count <= 1 {
            self.left
        } else {
            self.left + index as f64 / (count - 1) as f64 * self.inner_w()
        };
        let y = if peak <= 0 {
            self.top + self.inner_h()
        } else {
            self.top + self.inner_h() - (value as f64 / peak as f64) * self.inner_h()
        };
        (x, y)
    }

    /// A series that stops short of the right edge, on the same scale as the
    /// ones that do not. The actual line ends at the status date, and drawing
    /// it over its own length would stretch it across the whole chart.
    pub fn partial_points(&self, values: &[i64], count: usize, peak: i64) -> Vec<(f64, f64)> {
        if values.len() < 2 {
            return Vec::new();
        }
        values.iter().enumerate().map(|(index, value)| self.point(index, count, *value, peak)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_gridline_is_a_round_number_at_or_above_the_data() {
        assert_eq!(nice_ceiling(73.0), 100.0);
        assert_eq!(nice_ceiling(2100.0), 2500.0);
        assert_eq!(nice_ceiling(0.0), 1.0);
        assert_eq!(nice_peak(73), 100);
        assert_eq!(nice_peak(14), 20);
    }

    #[test]
    fn an_axis_reaches_below_zero_only_when_the_data_does() {
        assert_eq!(axis_range([3.0, 7.0].into_iter()), (0.0, 10.0));
        assert_eq!(axis_range([-3.0, 7.0].into_iter()), (-5.0, 10.0));
    }

    #[test]
    fn a_short_series_is_drawn_on_the_full_axis() {
        let plot = Plot::new(370.0, 140.0);
        assert_eq!(plot.point(0, 5, 10, 10), (56.0, 10.0));
        assert_eq!(plot.point(4, 5, 0, 10), (356.0, 110.0));
        assert_eq!(plot.partial_points(&[10, 5], 5, 10)[1], (131.0, 60.0));
    }
}

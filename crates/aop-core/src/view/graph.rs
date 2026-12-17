//! The Resource Graph: one resource's load, column by column of the
//! timescale, as any of Project's measures, against what it has available.
//!
//! Every figure comes from `usage::Phasing`, the same layout the usage views
//! read, so the graph and the usage sheet agree.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::usage::{Detail, Key, Phasing, column_label, column_width, cumulative, over_and_left};
use crate::availability::max_units_at;
use crate::earned_value::Period;
use crate::{Project, ResourceId, ResourceKind};

/// What the graph plots, by Project's names for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GraphMeasure {
    PeakUnits,
    Work,
    CumulativeWork,
    Overallocation,
    PercentAllocation,
    RemainingAvailability,
    Cost,
    CumulativeCost,
    WorkAvailability,
    UnitAvailability,
}

impl GraphMeasure {
    pub const ALL: [GraphMeasure; 10] = [
        GraphMeasure::PeakUnits,
        GraphMeasure::Work,
        GraphMeasure::CumulativeWork,
        GraphMeasure::Overallocation,
        GraphMeasure::PercentAllocation,
        GraphMeasure::RemainingAvailability,
        GraphMeasure::Cost,
        GraphMeasure::CumulativeCost,
        GraphMeasure::WorkAvailability,
        GraphMeasure::UnitAvailability,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GraphMeasure::PeakUnits => "Peak Units",
            GraphMeasure::Work => "Work",
            GraphMeasure::CumulativeWork => "Cumulative Work",
            GraphMeasure::Overallocation => "Overallocation",
            GraphMeasure::PercentAllocation => "Percent Allocation",
            GraphMeasure::RemainingAvailability => "Remaining Availability",
            GraphMeasure::Cost => "Cost",
            GraphMeasure::CumulativeCost => "Cumulative Cost",
            GraphMeasure::WorkAvailability => "Work Availability",
            GraphMeasure::UnitAvailability => "Unit Availability",
        }
    }
}

/// How a graph's numbers read.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Unit {
    /// A share of one full-time unit, shown as a percentage.
    Units,
    Minutes,
    Money,
    Percent,
}

/// One column's figures for every measure, in one place so they can be
/// tested apart from any drawing.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Columns {
    pub work: Vec<f64>,
    pub capacity: Vec<f64>,
    pub cost: Vec<f64>,
    pub peak: Vec<f64>,
    pub available_units: Vec<f64>,
}

/// The bars of a measure, and the availability they are judged against
/// where the measure has one.
pub fn measure_series(columns: &Columns, measure: GraphMeasure) -> (Vec<f64>, Option<Vec<f64>>, Unit) {
    let (over, left) = over_and_left(&columns.work, &columns.capacity);
    match measure {
        GraphMeasure::PeakUnits => (columns.peak.clone(), Some(columns.available_units.clone()), Unit::Units),
        GraphMeasure::Work => (columns.work.clone(), Some(columns.capacity.clone()), Unit::Minutes),
        GraphMeasure::CumulativeWork => (cumulative(&columns.work), None, Unit::Minutes),
        GraphMeasure::Overallocation => (over, None, Unit::Minutes),
        GraphMeasure::PercentAllocation => {
            let percent = columns
                .work
                .iter()
                .zip(&columns.capacity)
                .map(|(work, capacity)| if *capacity > 0.0 { work / capacity * 100.0 } else { 0.0 })
                .collect();
            (percent, Some(vec![100.0; columns.work.len()]), Unit::Percent)
        }
        GraphMeasure::RemainingAvailability => (left, None, Unit::Minutes),
        GraphMeasure::Cost => (columns.cost.clone(), None, Unit::Money),
        GraphMeasure::CumulativeCost => (cumulative(&columns.cost), None, Unit::Money),
        GraphMeasure::WorkAvailability => (columns.capacity.clone(), None, Unit::Minutes),
        GraphMeasure::UnitAvailability => (columns.available_units.clone(), None, Unit::Units),
    }
}

/// The most units booked on any one day of each column, Project's Peak
/// Units: each day's work divided by that day's working time on the
/// resource's calendar.
pub fn peak_by_column(daily_work: &[f64], daily_minutes: &[i64], day_column: &[Option<usize>], columns: usize) -> Vec<f64> {
    let mut peak = vec![0.0_f64; columns];
    for ((work, minutes), column) in daily_work.iter().zip(daily_minutes).zip(day_column) {
        if let (Some(column), true) = (column, *minutes > 0) {
            peak[*column] = peak[*column].max(work / *minutes as f64);
        }
    }
    peak
}

/// The graph of one resource, worked out once per change to the plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Graph {
    pub name: String,
    pub index: usize,
    pub count: usize,
    pub labels: Vec<String>,
    pub column_w: f32,
    pub columns: Columns,
    pub currency: String,
}

pub fn build_graph(project: &Project, index: usize, period: Period, basis: crate::availability::LevelBasis) -> Option<Graph> {
    let resource = project.resources.get(index)?;
    let id: ResourceId = resource.id;
    let phasing = Phasing::build(project, period, basis);
    let work = phasing.values(project, Key::Resource(id), Detail::Work).to_vec();
    let cost = phasing.values(project, Key::Resource(id), Detail::Cost).to_vec();
    let capacity = phasing.capacity(project, id);
    let columns = phasing.periods.len();

    // Peak units need the load day by day, whatever the timescale.
    let days = Phasing::build(project, Period::Day, basis);
    let daily_work = days.values(project, Key::Resource(id), Detail::Work);
    let calendar = crate::effective::resource_calendar(project, id);
    let daily_minutes: Vec<i64> = days.periods.iter().map(|d| calendar.minutes_in_day(*d)).collect();
    let column_of = |day: NaiveDate| phasing.periods.binary_search(&phasing.period.start_of(day)).ok();
    let day_column: Vec<Option<usize>> = days.periods.iter().map(|d| column_of(*d)).collect();
    let peak = if resource.kind == ResourceKind::Work {
        peak_by_column(&daily_work, &daily_minutes, &day_column, columns)
    } else {
        vec![0.0; columns]
    };
    let available_units = (0..columns)
        .map(|c| {
            let Some((from, to)) = phasing.column_span(c) else {
                return 0.0;
            };
            from.iter_days()
                .take_while(|d| *d < to)
                .map(|d| max_units_at(resource, d.and_hms_opt(12, 0, 0).unwrap_or_default()))
                .fold(0.0, f64::max)
        })
        .collect();
    Some(Graph {
        name: resource.name.clone(),
        index,
        count: project.resources.len(),
        labels: phasing.periods.iter().map(|d| column_label(phasing.period, *d)).collect(),
        column_w: column_width(phasing.period),
        columns: Columns { work, capacity, cost, peak, available_units },
        currency: project.currency_symbol.clone(),
    })
}

/// A round number at or above `raw`, for the top of the scale.
pub fn nice_top(raw: f64) -> f64 {
    if raw <= 0.0 {
        return 1.0;
    }
    let magnitude = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|s| s * magnitude).find(|c| *c >= raw).unwrap_or(raw)
}

pub fn reading(value: f64, unit: Unit, currency: &str) -> String {
    match unit {
        Unit::Units => format!("{:.0}%", value * 100.0),
        Unit::Percent => format!("{value:.0}%"),
        Unit::Money => format!("{currency}{value:.0}"),
        Unit::Minutes => {
            let hours = value / 60.0;
            if hours.fract().abs() < 0.05 { format!("{hours:.0}h") } else { format!("{hours:.1}h") }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns() -> Columns {
        Columns {
            work: vec![600.0, 2400.0, 3000.0],
            capacity: vec![2400.0, 2400.0, 2400.0],
            cost: vec![10.0, 40.0, 50.0],
            peak: vec![0.5, 1.0, 1.25],
            available_units: vec![1.0, 1.0, 1.0],
        }
    }

    #[test]
    fn measures_split_on_capacity_and_run_on() {
        assert_eq!(measure_series(&columns(), GraphMeasure::CumulativeCost).0, vec![10.0, 50.0, 100.0]);
        assert_eq!(measure_series(&columns(), GraphMeasure::Overallocation).0, vec![0.0, 0.0, 600.0]);
        let (percent, limit, unit) = measure_series(&columns(), GraphMeasure::PercentAllocation);
        assert_eq!(percent, vec![25.0, 100.0, 125.0]);
        assert_eq!(limit, Some(vec![100.0; 3]));
        assert_eq!(unit, Unit::Percent);
    }

    #[test]
    fn peak_units_take_the_busiest_day_of_each_column() {
        let peak = peak_by_column(&[240.0, 480.0, 600.0], &[480, 480, 480], &[Some(0), Some(0), Some(1)], 2);
        assert_eq!(peak, vec![1.0, 1.25]);
        assert_eq!(nice_top(2100.0), 2500.0);
        assert_eq!(reading(90.0, Unit::Minutes, "$"), "1.5h");
    }
}

//! The Report tab's dashboards and reports as data: which report, the
//! figures read off the plan for it, and the way its numbers are written.
//!
//! Every figure comes from one `reports::ReportBasis`, which lays a plan out
//! in one pass. A renderer draws the result with the chart kinds in
//! `reports::ChartType` and the axis arithmetic in `view::charts`; the series
//! take the `SERIES` tokens in turn, so every chart reads alike.

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};

use super::theme::Token;
use crate::cost::CostSheet;
use crate::earned_value::Period;
use crate::reports::{
    BuiltElement, CashFlow, CostOverruns, CostOverview, EarnedValueReport, Figures, MilestoneReport,
    OverallocatedResources, ProjectOverview, ReportBasis, ReportValue, ResourceCostOverview, ResourceOverview,
    SlippingLine, TaskCostOverview, TaskLine, Unit, UpcomingTasks, WorkOverview,
};
use crate::{MINUTES_PER_DAY, Project, format_duration, format_work};

/// The colours a chart's series and slices take in turn, from the theme so a
/// chart reads in light and dark alike.
pub const SERIES: [Token; 8] = [
    Token::AccentBright,
    Token::BarProgress,
    Token::Warn,
    Token::BarCritical,
    Token::Baseline,
    Token::BarSummary,
    Token::Contextual,
    Token::Danger,
];

/// One of the reports: a built-in one, or one the planner designed, by its
/// place in `Project::report_designs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    ProjectOverview,
    CostOverview,
    WorkOverview,
    UpcomingTasks,
    ResourceOverview,
    OverallocatedResources,
    ResourceCostOverview,
    TaskCostOverview,
    CashFlow,
    CostOverruns,
    EarnedValue,
    CriticalTasks,
    LateTasks,
    MilestoneReport,
    SlippingTasks,
    Designed(u16),
}

impl ReportKind {
    /// The built-in reports, each menu's rows in Project's alphabetical
    /// order. Designed reports are not listed: they belong to the plan.
    pub const ALL: [ReportKind; 15] = [
        ReportKind::CostOverview,
        ReportKind::ProjectOverview,
        ReportKind::UpcomingTasks,
        ReportKind::WorkOverview,
        ReportKind::OverallocatedResources,
        ReportKind::ResourceOverview,
        ReportKind::CashFlow,
        ReportKind::CostOverruns,
        ReportKind::EarnedValue,
        ReportKind::ResourceCostOverview,
        ReportKind::TaskCostOverview,
        ReportKind::CriticalTasks,
        ReportKind::LateTasks,
        ReportKind::MilestoneReport,
        ReportKind::SlippingTasks,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ReportKind::ProjectOverview => "Project Overview",
            ReportKind::CostOverview => "Cost Overview",
            ReportKind::WorkOverview => "Work Overview",
            ReportKind::UpcomingTasks => "Upcoming Tasks",
            ReportKind::ResourceOverview => "Resource Overview",
            ReportKind::OverallocatedResources => "Overallocated Resources",
            ReportKind::ResourceCostOverview => "Resource Cost Overview",
            ReportKind::TaskCostOverview => "Task Cost Overview",
            ReportKind::CashFlow => "Cash Flow",
            ReportKind::CostOverruns => "Cost Overruns",
            ReportKind::EarnedValue => "Earned Value Report",
            ReportKind::CriticalTasks => "Critical Tasks",
            ReportKind::LateTasks => "Late Tasks",
            ReportKind::MilestoneReport => "Milestone Report",
            ReportKind::SlippingTasks => "Slipping Tasks",
            ReportKind::Designed(_) => "Custom Report",
        }
    }

    /// The Report tab menu the report sits under.
    pub fn menu(self) -> &'static str {
        match self {
            ReportKind::ProjectOverview
            | ReportKind::CostOverview
            | ReportKind::WorkOverview
            | ReportKind::UpcomingTasks => "Dashboards",
            ReportKind::ResourceOverview | ReportKind::OverallocatedResources => "Resources",
            ReportKind::ResourceCostOverview
            | ReportKind::TaskCostOverview
            | ReportKind::CashFlow
            | ReportKind::CostOverruns
            | ReportKind::EarnedValue => "Costs",
            ReportKind::CriticalTasks
            | ReportKind::LateTasks
            | ReportKind::MilestoneReport
            | ReportKind::SlippingTasks => "In Progress",
            ReportKind::Designed(_) => "Custom",
        }
    }

    /// A stable name for ribbon menu values. A designed report's key names
    /// no report in particular; `value` names the one.
    pub fn key(self) -> &'static str {
        match self {
            ReportKind::ProjectOverview => "project-overview",
            ReportKind::CostOverview => "cost-overview",
            ReportKind::WorkOverview => "work-overview",
            ReportKind::UpcomingTasks => "upcoming-tasks",
            ReportKind::ResourceOverview => "resource-overview",
            ReportKind::OverallocatedResources => "overallocated-resources",
            ReportKind::ResourceCostOverview => "resource-cost-overview",
            ReportKind::TaskCostOverview => "task-cost-overview",
            ReportKind::CashFlow => "cash-flow",
            ReportKind::CostOverruns => "cost-overruns",
            ReportKind::EarnedValue => "earned-value",
            ReportKind::CriticalTasks => "critical-tasks",
            ReportKind::LateTasks => "late-tasks",
            ReportKind::MilestoneReport => "milestone-report",
            ReportKind::SlippingTasks => "slipping-tasks",
            ReportKind::Designed(_) => "custom",
        }
    }

    /// A menu or picker value that reads back to this very report, designed
    /// ones included.
    pub fn value(self) -> String {
        match self {
            ReportKind::Designed(index) => format!("{DESIGN_PREFIX}{index}"),
            other => other.key().to_string(),
        }
    }

    pub fn from_key(key: &str) -> Option<ReportKind> {
        if let Some(index) = key.strip_prefix(DESIGN_PREFIX) {
            return index.parse().ok().map(ReportKind::Designed);
        }
        ReportKind::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

const DESIGN_PREFIX: &str = "design:";


/// What a report shows: the figures of one of the built-in reports, or the
/// elements of one the planner designed.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Data {
    Project(ProjectOverview),
    Cost(CostOverview),
    Work(WorkOverview),
    Upcoming(UpcomingTasks),
    Resources(ResourceOverview),
    ResourceCost(ResourceCostOverview),
    TaskCost(TaskCostOverview),
    Critical(Vec<TaskLine>),
    Late(Vec<TaskLine>),
    Milestones(MilestoneReport),
    CashFlow(CashFlow),
    Overruns(CostOverruns),
    EarnedValue(Box<EarnedValueReport>),
    Slipping(Vec<SlippingLine>),
    Overallocated(OverallocatedResources),
    Designed {
        name: String,
        comparison: bool,
        elements: Vec<BuiltElement>,
    },
    /// A designed report that has since been deleted.
    Gone,
}

/// One report, worked out.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Built {
    pub kind: ReportKind,
    pub period: Period,
    pub data: Data,
    pub as_of: NaiveDateTime,
    pub totals: Figures,
    pub budget_cost: f64,
    pub budget_work: f64,
    pub currency: String,
}

/// Lay the plan out and read one report off it. Long on a large plan: the
/// desktop application runs it on a worker.
pub fn build(project: &Project, kind: ReportKind, period: Period) -> Built {
    let basis = ReportBasis::new(project, period);
    let data = match kind {
        ReportKind::ProjectOverview => Data::Project(basis.project_overview()),
        ReportKind::CostOverview => Data::Cost(basis.cost_overview()),
        ReportKind::WorkOverview => Data::Work(basis.work_overview()),
        // Project reports the current week either side of the status date.
        ReportKind::UpcomingTasks => Data::Upcoming(basis.upcoming_tasks(7)),
        ReportKind::ResourceOverview => Data::Resources(basis.resource_overview()),
        ReportKind::ResourceCostOverview => Data::ResourceCost(basis.resource_cost_overview()),
        ReportKind::TaskCostOverview => Data::TaskCost(basis.task_cost_overview()),
        ReportKind::CriticalTasks => Data::Critical(basis.critical_tasks()),
        ReportKind::LateTasks => Data::Late(basis.late_tasks()),
        ReportKind::MilestoneReport => Data::Milestones(basis.milestone_report()),
        ReportKind::CashFlow => Data::CashFlow(basis.cash_flow()),
        ReportKind::CostOverruns => Data::Overruns(basis.cost_overruns()),
        ReportKind::EarnedValue => Data::EarnedValue(Box::new(basis.earned_value())),
        ReportKind::SlippingTasks => Data::Slipping(basis.slipping_tasks()),
        ReportKind::OverallocatedResources => Data::Overallocated(basis.overallocated_resources()),
        ReportKind::Designed(index) => match project.report_designs.designs.get(usize::from(index)) {
            Some(design) => Data::Designed {
                name: design.name.clone(),
                comparison: design.is_comparison(),
                elements: basis.designed(design),
            },
            None => Data::Gone,
        },
    };
    // Budget figures belong to the project summary and only the cost and
    // work pages show them, so the extra pass is only paid for there.
    let (budget_cost, budget_work) = match kind {
        ReportKind::CostOverview
        | ReportKind::WorkOverview
        | ReportKind::TaskCostOverview
        | ReportKind::CashFlow => {
            let sheet = CostSheet::build(project);
            (sheet.budget_cost(), sheet.budget_work_minutes())
        }
        _ => (0.0, 0.0),
    };
    Built {
        kind,
        period,
        as_of: basis.as_of(),
        totals: basis.totals(),
        data,
        budget_cost,
        budget_work,
        currency: project.currency_symbol.clone(),
    }
}

// ------------------------------------------------------------ formatting

pub fn money(currency: &str, value: f64) -> String {
    let negative = value < 0.0;
    let cents = (value.abs() * 100.0).round() as u64;
    let whole = (cents / 100).to_string();
    let mut grouped = String::new();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    format!("{}{currency}{grouped}.{:02}", if negative { "-" } else { "" }, cents % 100)
}

pub fn work(minutes: f64) -> String {
    format_work(minutes.round() as i64)
}

pub fn tick_money(value: f64) -> String {
    if value >= 1_000_000.0 {
        format!("{:.1}M", value / 1_000_000.0)
    } else if value >= 1_000.0 {
        format!("{:.0}k", value / 1_000.0)
    } else {
        format!("{value:.0}")
    }
}

pub fn tick_hours(minutes: f64) -> String {
    format!("{:.0}h", minutes / 60.0)
}

pub fn tick_percent(value: f64) -> String {
    format!("{value:.0}%")
}

pub fn tick_days(minutes: f64) -> String {
    format!("{:.0}d", minutes / MINUTES_PER_DAY as f64)
}

pub fn tick_ratio(value: f64) -> String {
    format!("{value:.2}")
}

/// Max Units are a share, 1.0 being one full-time person.
pub fn tick_units(value: f64) -> String {
    format!("{:.0}%", value * 100.0)
}

pub fn tick_plain(value: f64) -> String {
    format!("{value:.0}")
}

/// The tick a chart of fields measured in `unit` reads by.
pub fn tick_for(unit: Unit) -> fn(f64) -> String {
    match unit {
        Unit::Money => tick_money,
        Unit::Work => tick_hours,
        Unit::Duration => tick_days,
        Unit::Percent => tick_percent,
        Unit::Units => tick_units,
        Unit::Text | Unit::Date => tick_plain,
    }
}

/// A designed report's cell as Project writes it, dates in `date_pattern`.
pub fn value_text(value: &ReportValue, currency: &str, date_pattern: &str) -> String {
    match value {
        ReportValue::Text(text) => text.clone(),
        ReportValue::Date(at) => at.format(date_pattern).to_string(),
        ReportValue::Duration(minutes) => format_duration(*minutes),
        ReportValue::Work(minutes) => work(*minutes),
        ReportValue::Money(amount) => money(currency, *amount),
        ReportValue::Percent(share) => format!("{share:.0}%"),
        ReportValue::Units(share) => tick_units(*share),
        ReportValue::Quantity(count) => format!("{count:.2}"),
        ReportValue::Missing => "NA".to_string(),
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_is_grouped_and_signed() {
        assert_eq!(money("$", 1234567.891), "$1,234,567.89");
        assert_eq!(money("$", -12.5), "-$12.50");
        assert_eq!(tick_money(2_500_000.0), "2.5M");
        assert_eq!(tick_money(12_000.0), "12k");
        assert_eq!(tick_for(Unit::Work)(600.0), "10h");
    }

    #[test]
    fn a_report_key_reads_back_to_its_report() {
        for kind in ReportKind::ALL {
            assert_eq!(ReportKind::from_key(&kind.value()), Some(kind));
        }
        assert_eq!(ReportKind::from_key("design:3"), Some(ReportKind::Designed(3)));
    }

    #[test]
    fn a_built_report_serialises_with_its_kind() {
        let project = Project::blank(chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap());
        let built = build(&project, ReportKind::ProjectOverview, Period::Week);
        let json = serde_json::to_value(&built).unwrap();
        assert_eq!(json["kind"], "project_overview");
        assert_eq!(json["data"]["kind"], "project");
    }
}

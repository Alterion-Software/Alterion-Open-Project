//! The catalogue of columns a table can show, matching the fields Microsoft
//! Project offers in Insert Column.
//!
//! A field knows its own heading, its natural width, how it aligns, and how to
//! read itself off a task. Keeping that in one place means the grid, the CSV
//! export and the printed sheet can all be driven by the same list.

use serde::{Deserialize, Serialize};

use crate::duration::{format_duration_with, format_work};
use crate::model::{ConstraintType, Project};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Field {
    // identity and outline
    Id,
    Wbs,
    OutlineLevel,
    Indicators,
    TaskMode,
    Name,

    // scheduling
    Duration,
    Start,
    Finish,
    LateStart,
    LateFinish,
    TotalSlack,
    FreeSlack,
    Critical,

    // links
    Predecessors,
    Successors,

    // constraints
    ConstraintType,
    ConstraintDate,
    Deadline,

    // progress
    PercentComplete,
    Milestone,
    Summary,
    Active,

    // effort and money
    Work,
    Cost,
    FixedCost,
    ResourceNames,
    ResourceInitials,

    // baseline
    BaselineStart,
    BaselineFinish,
    BaselineDuration,
    BaselineCost,
    StartVariance,
    FinishVariance,
    BaselineWork,
    DurationVariance,
    WorkVariance,
    /// Project's Cost Variance: cost less baseline cost. Not the earned value
    /// `CostVariance` below, which Project keeps as a separate field, CV.
    BaselineCostVariance,
    /// Baseline1 to Baseline10, and how far the task has moved from each.
    BaselineOf(BaselineColumn),

    // what actually happened, as opposed to what was planned
    ActualStart,
    ActualFinish,
    ActualWork,
    ActualCost,
    RemainingWork,
    PhysicalPercentComplete,

    // earned value, all measured as at the status date. Named the way
    // Microsoft names them, with the older names people still ask for kept as
    // the column headings.
    PlannedValue,
    EarnedValue,
    CostVariance,
    ScheduleVariance,
    CostVariancePercent,
    ScheduleVariancePercent,
    Cpi,
    Spi,
    Eac,
    Bac,
    Vac,
    Tcpi,

    // Fields Project's built-in tables show that arrived with the tables.
    /// Project's Unique ID: the number a task keeps however the rows move.
    UniqueId,
    /// Project's Early Start and Early Finish, the forward pass's dates.
    EarlyStart,
    EarlyFinish,
    /// Late Start less Early Start, and Late Finish less Early Finish.
    StartSlack,
    FinishSlack,
    /// Complete, On Schedule, Late or Future Task, against the status date.
    Status,
    /// The task's priority, 0 to 1000. The column the table types into is
    /// `TaskField::Priority` in the app; this one exists so groups, sorts and
    /// filters can read it, and is left out of `ALL` so Insert Column does not
    /// offer the same field twice.
    TaskPriority,
    RemainingCost,
    OvertimeWork,
    ActualOvertimeWork,
    OvertimeCost,
    FixedCostAccrual,
    EarnedValueMethod,
    Created,
    Contact,
    /// The hyperlink's text, and the address it goes to.
    Hyperlink,
    HyperlinkAddress,
    HideBar,
    Rollup,

    // free text
    Notes,
}

/// One of the figures a baseline column can show.
///
/// The first five are Project's own Baseline1 Start to Baseline10 Cost. The
/// variances against baselines 1 to 10 are not fields Project has: it only
/// measures variance against plain Baseline. They are here because comparing
/// against an older baseline is the reason to keep eleven of them, and
/// otherwise every planner who wants it writes the same custom formula.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BaselineMeasure {
    Start,
    Finish,
    Duration,
    Work,
    Cost,
    StartVariance,
    FinishVariance,
    DurationVariance,
    WorkVariance,
    CostVariance,
}

impl BaselineMeasure {
    pub const ALL: [BaselineMeasure; 10] = [
        BaselineMeasure::Start,
        BaselineMeasure::Finish,
        BaselineMeasure::Duration,
        BaselineMeasure::Work,
        BaselineMeasure::Cost,
        BaselineMeasure::StartVariance,
        BaselineMeasure::FinishVariance,
        BaselineMeasure::DurationVariance,
        BaselineMeasure::WorkVariance,
        BaselineMeasure::CostVariance,
    ];

    fn is_date(self) -> bool {
        matches!(self, BaselineMeasure::Start | BaselineMeasure::Finish)
    }

    /// The column title for baseline `slot`, in Project's own words where it
    /// has them: "Baseline3 Start".
    fn title(self, slot: u8) -> String {
        let variance = |what: &str| format!("{what} Variance (Baseline{slot})");
        match self {
            BaselineMeasure::Start => format!("Baseline{slot} Start"),
            BaselineMeasure::Finish => format!("Baseline{slot} Finish"),
            BaselineMeasure::Duration => format!("Baseline{slot} Duration"),
            BaselineMeasure::Work => format!("Baseline{slot} Work"),
            BaselineMeasure::Cost => format!("Baseline{slot} Cost"),
            BaselineMeasure::StartVariance => variance("Start"),
            BaselineMeasure::FinishVariance => variance("Finish"),
            BaselineMeasure::DurationVariance => variance("Duration"),
            BaselineMeasure::WorkVariance => variance("Work"),
            BaselineMeasure::CostVariance => variance("Cost"),
        }
    }

    fn description(self) -> &'static str {
        match self {
            BaselineMeasure::Start => "Start when this baseline was saved",
            BaselineMeasure::Finish => "Finish when this baseline was saved",
            BaselineMeasure::Duration => "Duration when this baseline was saved",
            BaselineMeasure::Work => "Work when this baseline was saved",
            BaselineMeasure::Cost => "Cost when this baseline was saved",
            BaselineMeasure::StartVariance => "How far the start has moved from this baseline",
            BaselineMeasure::FinishVariance => "How far the finish has moved from this baseline",
            BaselineMeasure::DurationVariance => "Duration less this baseline's duration",
            BaselineMeasure::WorkVariance => "Work less this baseline's work",
            BaselineMeasure::CostVariance => "Cost less this baseline's cost",
        }
    }
}

/// A column over one of Baseline1 to Baseline10.
///
/// Plain Baseline keeps its own long-standing `Field` variants, so `slot` here
/// is 1 to 10.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BaselineColumn {
    pub slot: u8,
    pub measure: BaselineMeasure,
}

impl BaselineColumn {
    fn position(self) -> usize {
        (self.slot.clamp(1, 10) as usize - 1) * BaselineMeasure::ALL.len() + self.measure as usize
    }

    /// The column title. Built once for all hundred columns and kept, because
    /// `Field::label` hands out a `&'static str` and a heading is asked for on
    /// every frame the grid draws.
    fn label(self) -> &'static str {
        static LABELS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        let labels = LABELS.get_or_init(|| {
            (1..=10)
                .flat_map(|slot| BaselineMeasure::ALL.iter().map(move |m| m.title(slot)))
                .collect()
        });
        labels.get(self.position()).map(String::as_str).unwrap_or_default()
    }
}

/// Written as one word, `Baseline3StartVariance`, because a macro names a
/// field by its debug form and splits its arguments on spaces and commas.
impl std::fmt::Debug for BaselineColumn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Baseline{}{:?}", self.slot, self.measure)
    }
}

/// How a column's text sits in its cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Centre,
}

/// The groups Insert Column lists fields under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldGroup {
    Outline,
    Schedule,
    Links,
    Constraints,
    Progress,
    Cost,
    Baseline,
    Actual,
    EarnedValue,
    Text,
}

impl FieldGroup {
    pub const ORDER: [FieldGroup; 10] = [
        FieldGroup::Outline,
        FieldGroup::Schedule,
        FieldGroup::Links,
        FieldGroup::Constraints,
        FieldGroup::Progress,
        FieldGroup::Cost,
        FieldGroup::Baseline,
        FieldGroup::Actual,
        FieldGroup::EarnedValue,
        FieldGroup::Text,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FieldGroup::Outline => "Outline",
            FieldGroup::Schedule => "Schedule",
            FieldGroup::Links => "Links",
            FieldGroup::Constraints => "Constraints",
            FieldGroup::Progress => "Progress",
            FieldGroup::Cost => "Work and cost",
            FieldGroup::Actual => "Actuals",
            FieldGroup::EarnedValue => "Earned value",
            FieldGroup::Baseline => "Baseline",
            FieldGroup::Text => "Text",
        }
    }
}

impl Field {
    /// Every field, in the order Insert Column lists them: the plain Baseline
    /// columns, then Baseline1 to Baseline10, then what follows them.
    pub const ALL: [Field; 175] = {
        let mut all = [Field::Id; 175];
        let mut at = 0;
        let mut head = 0;
        while head < Self::BEFORE_NUMBERED_BASELINES.len() {
            all[at] = Self::BEFORE_NUMBERED_BASELINES[head];
            at += 1;
            head += 1;
        }
        let mut slot = 1u8;
        while slot <= 10 {
            let mut measure = 0;
            while measure < BaselineMeasure::ALL.len() {
                all[at] = Field::BaselineOf(BaselineColumn {
                    slot,
                    measure: BaselineMeasure::ALL[measure],
                });
                at += 1;
                measure += 1;
            }
            slot += 1;
        }
        let mut tail = 0;
        while tail < Self::AFTER_NUMBERED_BASELINES.len() {
            all[at] = Self::AFTER_NUMBERED_BASELINES[tail];
            at += 1;
            tail += 1;
        }
        all
    };

    const BEFORE_NUMBERED_BASELINES: [Field; 38] = [
        Field::Id,
        Field::Wbs,
        Field::OutlineLevel,
        Field::Indicators,
        Field::TaskMode,
        Field::Name,
        Field::Duration,
        Field::Start,
        Field::Finish,
        Field::LateStart,
        Field::LateFinish,
        Field::TotalSlack,
        Field::FreeSlack,
        Field::Critical,
        Field::Predecessors,
        Field::Successors,
        Field::ConstraintType,
        Field::ConstraintDate,
        Field::Deadline,
        Field::PercentComplete,
        Field::Milestone,
        Field::Summary,
        Field::Active,
        Field::Work,
        Field::Cost,
        Field::FixedCost,
        Field::ResourceNames,
        Field::ResourceInitials,
        Field::BaselineStart,
        Field::BaselineFinish,
        Field::BaselineDuration,
        Field::StartVariance,
        Field::FinishVariance,
        Field::BaselineCost,
        Field::BaselineWork,
        Field::DurationVariance,
        Field::WorkVariance,
        Field::BaselineCostVariance,
    ];

    const AFTER_NUMBERED_BASELINES: [Field; 37] = [
        Field::UniqueId,
        Field::EarlyStart,
        Field::EarlyFinish,
        Field::StartSlack,
        Field::FinishSlack,
        Field::Status,
        Field::RemainingCost,
        Field::OvertimeWork,
        Field::ActualOvertimeWork,
        Field::OvertimeCost,
        Field::FixedCostAccrual,
        Field::EarnedValueMethod,
        Field::Created,
        Field::Contact,
        Field::Hyperlink,
        Field::HyperlinkAddress,
        Field::HideBar,
        Field::Rollup,
        Field::ActualStart,
        Field::ActualFinish,
        Field::ActualWork,
        Field::ActualCost,
        Field::RemainingWork,
        Field::PhysicalPercentComplete,
        Field::PlannedValue,
        Field::EarnedValue,
        Field::CostVariance,
        Field::ScheduleVariance,
        Field::CostVariancePercent,
        Field::ScheduleVariancePercent,
        Field::Cpi,
        Field::Spi,
        Field::Eac,
        Field::Bac,
        Field::Vac,
        Field::Tcpi,
        Field::Notes,
    ];

    /// The columns a new plan opens with, the Project Entry table.
    /// What the entry table shows out of the box.
    ///
    /// No `Id` column. The row-number gutter is Project's, and this is the
    /// slot the outline number belongs in, so leaving a number there by
    /// default would put the wrong number in the right place. Anybody who
    /// wants it can add it back from the column menu.
    pub const ENTRY_TABLE: [Field; 8] = [
        Field::Indicators,
        Field::TaskMode,
        Field::Name,
        Field::Duration,
        Field::Start,
        Field::Finish,
        Field::Predecessors,
        Field::ResourceNames,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Field::Id => "ID",
            Field::Wbs => "WBS",
            Field::OutlineLevel => "Outline Level",
            Field::Indicators => "Indicators",
            Field::TaskMode => "Task Mode",
            Field::Name => "Task Name",
            Field::Duration => "Duration",
            Field::Start => "Start",
            Field::Finish => "Finish",
            Field::LateStart => "Late Start",
            Field::LateFinish => "Late Finish",
            Field::TotalSlack => "Total Slack",
            Field::FreeSlack => "Free Slack",
            Field::Critical => "Critical",
            Field::Predecessors => "Predecessors",
            Field::Successors => "Successors",
            Field::ConstraintType => "Constraint Type",
            Field::ConstraintDate => "Constraint Date",
            Field::Deadline => "Deadline",
            Field::PercentComplete => "% Complete",
            Field::Milestone => "Milestone",
            Field::Summary => "Summary",
            Field::Active => "Active",
            Field::Work => "Work",
            Field::Cost => "Cost",
            Field::FixedCost => "Fixed Cost",
            Field::ResourceNames => "Resource Names",
            Field::ResourceInitials => "Resource Initials",
            Field::BaselineStart => "Baseline Start",
            Field::BaselineFinish => "Baseline Finish",
            Field::BaselineDuration => "Baseline Duration",
            Field::StartVariance => "Start Variance",
            Field::BaselineCost => "Baseline Cost",
            Field::BaselineWork => "Baseline Work",
            Field::DurationVariance => "Duration Variance",
            Field::WorkVariance => "Work Variance",
            Field::BaselineCostVariance => "Cost Variance",
            Field::BaselineOf(column) => column.label(),
            Field::ActualStart => "Actual Start",
            Field::ActualFinish => "Actual Finish",
            Field::ActualWork => "Actual Work",
            Field::ActualCost => "Actual Cost",
            Field::RemainingWork => "Remaining Work",
            Field::PhysicalPercentComplete => "Physical % Complete",
            Field::PlannedValue => "Planned Value (BCWS)",
            Field::EarnedValue => "Earned Value (BCWP)",
            Field::CostVariance => "Cost Variance (CV)",
            Field::ScheduleVariance => "Schedule Variance (SV)",
            Field::CostVariancePercent => "CV %",
            Field::ScheduleVariancePercent => "SV %",
            Field::Cpi => "CPI",
            Field::Spi => "SPI",
            Field::Eac => "EAC",
            Field::Bac => "BAC",
            Field::Vac => "VAC",
            Field::Tcpi => "TCPI",
            Field::FinishVariance => "Finish Variance",
            Field::UniqueId => "Unique ID",
            Field::EarlyStart => "Early Start",
            Field::EarlyFinish => "Early Finish",
            Field::StartSlack => "Start Slack",
            Field::FinishSlack => "Finish Slack",
            Field::Status => "Status",
            Field::TaskPriority => "Priority",
            Field::RemainingCost => "Remaining Cost",
            Field::OvertimeWork => "Overtime Work",
            Field::ActualOvertimeWork => "Actual Overtime Work",
            Field::OvertimeCost => "Overtime Cost",
            Field::FixedCostAccrual => "Fixed Cost Accrual",
            Field::EarnedValueMethod => "Earned Value Method",
            Field::Created => "Created",
            Field::Contact => "Contact",
            Field::Hyperlink => "Hyperlink",
            Field::HyperlinkAddress => "Hyperlink Address",
            Field::HideBar => "Hide Bar",
            Field::Rollup => "Rollup",
            Field::Notes => "Notes",
        }
    }

    /// A short heading for the columns whose full name will not fit.
    pub fn heading(self) -> &'static str {
        match self {
            Field::Id => "",
            Field::Indicators => "\u{2139}",
            Field::TaskMode => "\u{25f4}",
            other => other.label(),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Field::Id => "Row number in the current order",
            Field::Wbs => "Dotted outline number, such as 2.1.3",
            Field::OutlineLevel => "How deeply the task is nested",
            Field::Indicators => "Warnings, notes, deadlines and constraints",
            Field::TaskMode => "Auto or manually scheduled",
            Field::Name => "The task name, indented by its outline level",
            Field::Duration => "How long the work takes, in working time",
            Field::Start => "Scheduled start",
            Field::Finish => "Scheduled finish",
            Field::LateStart => "The latest it can start without delaying the finish",
            Field::LateFinish => "The latest it can finish without delaying the finish",
            Field::TotalSlack => "How far it can slip before the project finish moves",
            Field::FreeSlack => "How far it can slip before anything else moves",
            Field::Critical => "Whether a slip moves the project finish",
            Field::Predecessors => "What has to happen first",
            Field::Successors => "What waits on this",
            Field::ConstraintType => "How the task is pinned to the calendar",
            Field::ConstraintDate => "The date the constraint refers to",
            Field::Deadline => "A date to flag against, which does not move the task",
            Field::PercentComplete => "How much of the work is done",
            Field::Milestone => "Whether it is a zero length marker",
            Field::Summary => "Whether it rolls up other tasks",
            Field::Active => "Inactive tasks are ignored by the scheduler",
            Field::Work => "Booked effort in hours",
            Field::Cost => "Resource cost plus fixed cost",
            Field::FixedCost => "A cost that does not come from a resource",
            Field::ResourceNames => "Who or what is booked, with units",
            Field::ResourceInitials => "The same, abbreviated",
            Field::BaselineStart => "Start when the baseline was taken",
            Field::BaselineFinish => "Finish when the baseline was taken",
            Field::BaselineDuration => "Duration when the baseline was taken",
            Field::StartVariance => "How far the start has moved from the baseline",
            Field::FinishVariance => "How far the finish has moved from the baseline",
            Field::BaselineCost => "What the plan said this would cost when the baseline was taken. Earned value calls it BAC",
            Field::BaselineWork => "Work when the baseline was taken",
            Field::DurationVariance => "Duration less baseline duration. Positive means it has grown",
            Field::WorkVariance => "Work less baseline work. Positive means more effort than planned",
            Field::BaselineCostVariance => "Cost less baseline cost. Positive means over the baseline",
            Field::BaselineOf(column) => column.measure.description(),
            Field::ActualStart => "When the work really began, as reported. Blank until it has",
            Field::ActualFinish => "When the work really ended, as reported. Blank until it has",
            Field::ActualWork => "Effort really spent, as reported",
            Field::ActualCost => "Money really spent, as reported. Earned value calls it ACWP",
            Field::RemainingWork => "Effort still to spend",
            Field::PhysicalPercentComplete => "How much of the deliverable exists, judged by hand rather than from elapsed time",
            Field::PlannedValue => "What the baseline said would have been spent by the status date",
            Field::EarnedValue => "What the work actually done was budgeted to cost",
            Field::CostVariance => "Earned value less actual cost. Negative means the work cost more than it was meant to",
            Field::ScheduleVariance => "Earned value less planned value, in money. Negative means less is done than planned",
            Field::CostVariancePercent => "Cost variance as a share of earned value, so tasks of different sizes compare",
            Field::ScheduleVariancePercent => "Schedule variance as a share of planned value",
            Field::Cpi => "Budgeted value earned per unit spent. Below 1 is over budget",
            Field::Spi => "The share of planned progress achieved. Below 1 is behind",
            Field::Eac => "What this will cost in total if today's efficiency holds",
            Field::Bac => "The budget at completion, which is the baseline cost",
            Field::Vac => "Budget less the forecast. Negative means it is heading over",
            Field::Tcpi => "The efficiency the remaining work must run at to still land on budget",
            Field::UniqueId => "The number the task keeps however the rows are moved or sorted",
            Field::EarlyStart => "The earliest it can start, from its predecessors and constraints",
            Field::EarlyFinish => "The earliest it can finish, from its predecessors and constraints",
            Field::StartSlack => "Late Start less Early Start, in working time",
            Field::FinishSlack => "Late Finish less Early Finish, in working time",
            Field::Status => "Complete, On Schedule, Late or Future Task, against the status date",
            Field::TaskPriority => "0 to 1000; levelling delays lower priorities first",
            Field::RemainingCost => "Cost still to be spent: cost less actual cost",
            Field::OvertimeWork => "The part of the work booked as overtime",
            Field::ActualOvertimeWork => "The part of the overtime work already done",
            Field::OvertimeCost => "What the overtime work costs at the overtime rates",
            Field::FixedCostAccrual => "When the fixed cost is spent: at the start, prorated, or at the end",
            Field::EarnedValueMethod => "Whether earned value reads % Complete or Physical % Complete",
            Field::Created => "When the task was added to the plan",
            Field::Contact => "Who to ask about the task",
            Field::Hyperlink => "The text shown for the task's hyperlink",
            Field::HyperlinkAddress => "The web address or file the hyperlink opens",
            Field::HideBar => "Whether the Gantt Chart leaves the task's bar out",
            Field::Rollup => "Whether the task's bar is also drawn on its summary's",
            Field::Notes => "Free text kept with the task",
        }
    }

    pub fn group(self) -> FieldGroup {
        match self {
            Field::Id | Field::Wbs | Field::OutlineLevel | Field::Indicators
            | Field::TaskMode | Field::Name => FieldGroup::Outline,
            Field::Duration | Field::Start | Field::Finish | Field::LateStart
            | Field::LateFinish | Field::TotalSlack | Field::FreeSlack | Field::Critical => {
                FieldGroup::Schedule
            }
            Field::Predecessors | Field::Successors => FieldGroup::Links,
            Field::ConstraintType | Field::ConstraintDate | Field::Deadline => {
                FieldGroup::Constraints
            }
            Field::PercentComplete | Field::Milestone | Field::Summary | Field::Active => {
                FieldGroup::Progress
            }
            Field::Work | Field::Cost | Field::FixedCost | Field::ResourceNames
            | Field::ResourceInitials => FieldGroup::Cost,
            Field::BaselineStart | Field::BaselineFinish | Field::BaselineDuration
            | Field::StartVariance | Field::FinishVariance => FieldGroup::Baseline,
            Field::BaselineCost
            | Field::BaselineWork
            | Field::DurationVariance
            | Field::WorkVariance
            | Field::BaselineCostVariance
            | Field::BaselineOf(_) => FieldGroup::Baseline,
            Field::ActualStart => FieldGroup::Actual,
            Field::ActualFinish => FieldGroup::Actual,
            Field::ActualWork => FieldGroup::Actual,
            Field::ActualCost => FieldGroup::Actual,
            Field::RemainingWork => FieldGroup::Actual,
            Field::PhysicalPercentComplete => FieldGroup::Actual,
            Field::PlannedValue => FieldGroup::EarnedValue,
            Field::EarnedValue => FieldGroup::EarnedValue,
            Field::CostVariance => FieldGroup::EarnedValue,
            Field::ScheduleVariance => FieldGroup::EarnedValue,
            Field::CostVariancePercent => FieldGroup::EarnedValue,
            Field::ScheduleVariancePercent => FieldGroup::EarnedValue,
            Field::Cpi => FieldGroup::EarnedValue,
            Field::Spi => FieldGroup::EarnedValue,
            Field::Eac => FieldGroup::EarnedValue,
            Field::Bac => FieldGroup::EarnedValue,
            Field::Vac => FieldGroup::EarnedValue,
            Field::Tcpi => FieldGroup::EarnedValue,
            Field::UniqueId => FieldGroup::Outline,
            Field::EarlyStart
            | Field::EarlyFinish
            | Field::StartSlack
            | Field::FinishSlack
            | Field::Status
            | Field::TaskPriority => FieldGroup::Schedule,
            Field::RemainingCost
            | Field::OvertimeWork
            | Field::OvertimeCost
            | Field::FixedCostAccrual => FieldGroup::Cost,
            Field::ActualOvertimeWork => FieldGroup::Actual,
            Field::EarnedValueMethod => FieldGroup::EarnedValue,
            Field::HideBar | Field::Rollup => FieldGroup::Progress,
            Field::Created
            | Field::Contact
            | Field::Hyperlink
            | Field::HyperlinkAddress
            | Field::Notes => FieldGroup::Text,
        }
    }

    /// The field a name means: its label, its variant name, or the heading a
    /// built-in table gives it, ignoring case. How a table definition stored
    /// in a plan refers to its columns.
    pub fn named(name: &str) -> Option<Field> {
        let name = name.trim();
        Field::ALL
            .into_iter()
            .chain([Field::TaskPriority])
            .find(|field| format!("{field:?}").eq_ignore_ascii_case(name))
            .or_else(|| {
                Field::ALL
                    .into_iter()
                    .chain([Field::TaskPriority])
                    .find(|field| field.label().eq_ignore_ascii_case(name))
            })
    }

    pub fn default_width(self) -> f64 {
        match self {
            Field::Id => 34.0,
            Field::Indicators | Field::TaskMode => 26.0,
            Field::Name => 210.0,
            Field::Notes => 220.0,
            Field::ResourceNames => 136.0,
            Field::Wbs | Field::OutlineLevel | Field::PercentComplete => 64.0,
            Field::Milestone | Field::Summary | Field::Active | Field::Critical
            | Field::HideBar | Field::Rollup | Field::UniqueId | Field::TaskPriority => 62.0,
            Field::Hyperlink | Field::HyperlinkAddress | Field::Contact => 140.0,
            Field::EarlyStart | Field::EarlyFinish | Field::Created => 96.0,
            Field::Duration | Field::BaselineDuration => 76.0,
            Field::Start | Field::Finish | Field::LateStart | Field::LateFinish
            | Field::ConstraintDate | Field::Deadline | Field::BaselineStart
            | Field::BaselineFinish => 96.0,
            Field::BaselineOf(column) if column.measure.is_date() => 96.0,
            Field::BaselineOf(_) => 120.0,
            Field::ConstraintType => 128.0,
            _ => 92.0,
        }
    }

    pub fn align(self) -> Align {
        match self {
            Field::Id => Align::Centre,
            Field::Indicators | Field::TaskMode | Field::Milestone | Field::Summary
            | Field::Active | Field::Critical | Field::HideBar | Field::Rollup => Align::Centre,
            Field::Duration | Field::PercentComplete | Field::Work | Field::Cost
            | Field::FixedCost | Field::TotalSlack | Field::FreeSlack | Field::OutlineLevel
            | Field::BaselineDuration | Field::StartVariance | Field::FinishVariance
            | Field::BaselineWork | Field::DurationVariance | Field::WorkVariance
            | Field::BaselineCostVariance | Field::UniqueId | Field::StartSlack
            | Field::FinishSlack | Field::TaskPriority | Field::RemainingCost
            | Field::OvertimeWork | Field::ActualOvertimeWork | Field::OvertimeCost => Align::Right,
            Field::BaselineOf(column) if !column.measure.is_date() => Align::Right,
            _ => Align::Left,
        }
    }

    /// Whether a cell of this field can be typed into.
    pub fn editable(self) -> bool {
        matches!(
            self,
            Field::Name
                | Field::Duration
                | Field::Start
                | Field::Finish
                | Field::Predecessors
                | Field::Successors
                | Field::ResourceNames
                | Field::PercentComplete
                | Field::FixedCost
                | Field::Deadline
                | Field::Notes
        )
    }

    /// Read this field off a task, formatted the way the table shows it.
    pub fn value(self, project: &Project, index: usize, date_format: &str) -> String {
        let Some(task) = project.tasks.get(index) else {
            return String::new();
        };
        let date = |value: chrono::NaiveDateTime| value.format(date_format).to_string();
        // Durations in the plan's own day and week lengths (Options >
        // Schedule), as Project shows them.
        let units = project.duration_units();
        let format_duration = |minutes: i64| format_duration_with(minutes, false, units);
        let signed = |minutes: i64| {
            if minutes < 0 {
                format!("-{}", format_duration(-minutes))
            } else {
                format_duration(minutes)
            }
        };
        let yes_no = |flag: bool| if flag { "Yes" } else { "No" }.to_string();

        match self {
            Field::Id => (index + 1).to_string(),
            Field::Wbs => project.wbs(index),
            Field::OutlineLevel => (task.outline_level + 1).to_string(),
            Field::Indicators => String::new(),
            Field::TaskMode => task.mode.label().to_string(),
            Field::Name => task.name.clone(),
            Field::Duration => {
                format_duration_with(task.scheduled.duration_minutes, task.estimated, units)
            }
            Field::Start => date(task.scheduled.start),
            Field::Finish => date(task.scheduled.finish),
            Field::LateStart => date(task.scheduled.late_start),
            Field::LateFinish => date(task.scheduled.late_finish),
            Field::TotalSlack => signed(task.scheduled.total_slack_minutes),
            Field::FreeSlack => signed(task.scheduled.free_slack_minutes),
            Field::Critical => yes_no(task.scheduled.critical),
            Field::Predecessors => project.predecessor_text(task.id),
            // The same links the Predecessors cell shows, read from the other
            // end, and written in the same language so that a planner can type
            // `5FS+2d` into either cell and mean the one relationship.
            Field::Successors => project.successor_text(task.id),
            Field::ConstraintType => task.constraint.label().to_string(),
            Field::ConstraintDate => task
                .constraint_date
                .filter(|_| task.constraint != ConstraintType::AsSoonAsPossible)
                .map(date)
                .unwrap_or_default(),
            Field::Deadline => task.deadline.map(date).unwrap_or_default(),
            Field::PercentComplete => format!("{}%", task.percent_complete),
            Field::Milestone => yes_no(task.is_milestone()),
            Field::Summary => yes_no(project.is_summary(index)),
            Field::Active => yes_no(task.active),
            Field::Work => format_work(task.scheduled.work_minutes),
            Field::Cost => format!("{}{:.2}", project.currency_symbol, task.scheduled.cost),
            Field::FixedCost => format!("{}{:.2}", project.currency_symbol, task.fixed_cost),
            Field::ResourceNames => project.resource_text(task),
            Field::ResourceInitials => task
                .assignments
                .iter()
                .filter_map(|a| project.resource(a.resource))
                .map(|r| r.initials.clone())
                .collect::<Vec<_>>()
                .join(","),
            Field::BaselineStart => task.baselines[0].map(|b| date(b.start)).unwrap_or_default(),
            Field::BaselineFinish => task.baselines[0].map(|b| date(b.finish)).unwrap_or_default(),
            Field::BaselineDuration => task
                .baselines[0]
                .map(|b| format_duration(b.duration_minutes))
                .unwrap_or_default(),
            // Variance is a span of working time, so it is measured in the time
            // this task is actually worked in rather than the project's.
            Field::StartVariance => task
                .start_variance_minutes(&crate::effective::effective_calendar(project, index))
                .map(signed)
                .unwrap_or_default(),
            Field::FinishVariance => task
                .finish_variance_minutes(&crate::effective::effective_calendar(project, index))
                .map(signed)
                .unwrap_or_default(),
            Field::BaselineCost => task
                .baselines[0]
                .as_ref()
                .map(|b| format!("{}{:.2}", project.currency_symbol, b.cost))
                .unwrap_or_default(),
            Field::BaselineWork => {
                baseline_text(project, index, 0, BaselineMeasure::Work, date_format)
            }
            Field::DurationVariance => {
                baseline_text(project, index, 0, BaselineMeasure::DurationVariance, date_format)
            }
            Field::WorkVariance => {
                baseline_text(project, index, 0, BaselineMeasure::WorkVariance, date_format)
            }
            Field::BaselineCostVariance => {
                baseline_text(project, index, 0, BaselineMeasure::CostVariance, date_format)
            }
            Field::BaselineOf(column) => baseline_text(
                project,
                index,
                column.slot as usize,
                column.measure,
                date_format,
            ),
            Field::ActualStart => task
                .actual_start
                .map(|at| at.format(date_format).to_string())
                .unwrap_or_default(),
            Field::ActualFinish => task
                .actual_finish
                .map(|at| at.format(date_format).to_string())
                .unwrap_or_default(),
            Field::ActualWork => crate::format_work(task.reported_actual_work_minutes()),
            Field::ActualCost => {
                format!("{}{:.2}", project.currency_symbol, task.reported_actual_cost())
            }
            Field::RemainingWork => crate::format_work(task.remaining_work()),
            Field::PhysicalPercentComplete => task
                .physical_percent_complete
                .map(|percent| format!("{percent}%"))
                .unwrap_or_default(),

            // Read from the one place that knows how to work these out, so a
            // column and a report can never give different answers. Blank
            // rather than zero when there is no baseline: zero is an answer,
            // and there is no answer to give.
            Field::PlannedValue
            | Field::EarnedValue
            | Field::CostVariance
            | Field::ScheduleVariance
            | Field::CostVariancePercent
            | Field::ScheduleVariancePercent
            | Field::Cpi
            | Field::Spi
            | Field::Eac
            | Field::Bac
            | Field::Vac
            | Field::Tcpi => match crate::earned_value::task_earned_value(project, index) {
                None => String::new(),
                Some(value) => {
                    let money = |amount: f64| format!("{}{:.2}", project.currency_symbol, amount);
                    match self {
                        Field::PlannedValue => money(value.planned_value),
                        Field::EarnedValue => money(value.earned_value),
                        Field::CostVariance => money(value.cost_variance()),
                        Field::ScheduleVariance => money(value.schedule_variance()),
                        Field::CostVariancePercent => {
                            format!("{:.0}%", value.cost_variance_percent())
                        }
                        Field::ScheduleVariancePercent => {
                            format!("{:.0}%", value.schedule_variance_percent())
                        }
                        Field::Cpi => format!("{:.2}", value.cpi()),
                        Field::Spi => format!("{:.2}", value.spi()),
                        Field::Eac => money(value.eac()),
                        Field::Bac => money(value.bac),
                        Field::Vac => money(value.vac()),
                        _ => format!("{:.2}", value.tcpi()),
                    }
                }
            },
            Field::UniqueId => task.id.to_string(),
            // The forward pass is the schedule, so the early dates are the
            // scheduled ones, as Project shows them for an automatically
            // scheduled task.
            Field::EarlyStart => date(task.scheduled.start),
            Field::EarlyFinish => date(task.scheduled.finish),
            Field::StartSlack => signed(slack_between(project, index, task.scheduled.start, task.scheduled.late_start)),
            Field::FinishSlack => {
                signed(slack_between(project, index, task.scheduled.finish, task.scheduled.late_finish))
            }
            Field::Status => task_status(project, index).label().to_string(),
            Field::TaskPriority => task.priority.to_string(),
            Field::RemainingCost => format!("{}{:.2}", project.currency_symbol, remaining_cost(task)),
            Field::OvertimeWork => format_work(overtime_work(task)),
            Field::ActualOvertimeWork => format_work(actual_overtime_work(task)),
            Field::OvertimeCost => format!("{}{:.2}", project.currency_symbol, overtime_cost(project, index)),
            Field::FixedCostAccrual => task.fixed_cost_accrual.label().to_string(),
            Field::EarnedValueMethod => task.earned_value_method.label().to_string(),
            // Project shows NA for a date it has no value for.
            Field::Created => task.created.map(date).unwrap_or_else(|| "NA".to_string()),
            Field::Contact => task.contact.clone(),
            Field::Hyperlink => task
                .hyperlink
                .as_ref()
                .map(|link| if link.text.is_empty() { link.address.clone() } else { link.text.clone() })
                .unwrap_or_default(),
            Field::HyperlinkAddress => task.hyperlink.as_ref().map(|link| link.address.clone()).unwrap_or_default(),
            Field::HideBar => yes_no(task.hide_bar),
            Field::Rollup => yes_no(task.rollup),
            Field::Notes => task.notes.replace('\n', " "),
        }
    }
}

/// Project's Status field, worked out against the status date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskStatus {
    Complete,
    OnSchedule,
    Late,
    FutureTask,
}

impl TaskStatus {
    pub fn label(self) -> &'static str {
        match self {
            TaskStatus::Complete => "Complete",
            TaskStatus::OnSchedule => "On Schedule",
            TaskStatus::Late => "Late",
            TaskStatus::FutureTask => "Future Task",
        }
    }
}

/// Project's rule for Status. A finished task is Complete; one that starts
/// after the status date is a Future Task; otherwise the task is On Schedule
/// when the work reported so far reaches the status date (its Stop date is on
/// or after it) and Late when it does not. A plan with no status date is
/// measured against today, as Project measures it.
pub fn task_status(project: &Project, index: usize) -> TaskStatus {
    let Some(task) = project.tasks.get(index) else {
        return TaskStatus::FutureTask;
    };
    if task.percent_complete >= 100 {
        return TaskStatus::Complete;
    }
    let status = project.status_date.unwrap_or_else(|| chrono::Local::now().naive_local());
    if task.scheduled.start > status {
        return TaskStatus::FutureTask;
    }
    let stop = task.stop.unwrap_or_else(|| {
        let done = task.actual_duration_minutes.unwrap_or(
            task.scheduled.duration_minutes * i64::from(task.percent_complete) / 100,
        );
        crate::effective::effective_calendar(project, index).add_minutes(task.scheduled.start, done)
    });
    if stop >= status { TaskStatus::OnSchedule } else { TaskStatus::Late }
}

/// Working time from `from` to `to` on the task's calendar, negative when
/// `to` is earlier: how Start Slack and Finish Slack are measured.
pub fn slack_between(project: &Project, index: usize, from: chrono::NaiveDateTime, to: chrono::NaiveDateTime) -> i64 {
    let calendar = crate::effective::effective_calendar(project, index);
    if to >= from {
        calendar.work_minutes_between(from, to)
    } else {
        -calendar.work_minutes_between(to, from)
    }
}

/// Project's Remaining Cost: what is left once the actual cost is spent.
pub fn remaining_cost(task: &crate::model::Task) -> f64 {
    (task.scheduled.cost - task.reported_actual_cost()).max(0.0)
}

/// The overtime booked on every assignment of the task.
pub fn overtime_work(task: &crate::model::Task) -> i64 {
    task.assignments.iter().map(|a| a.overtime_work_minutes.max(0)).sum()
}

/// The overtime done so far. Assignments keep no actual overtime of their
/// own, so it is the overtime in the same share as the work that is done,
/// which is how Project spreads actual work over regular and overtime hours
/// when only a total is reported.
pub fn actual_overtime_work(task: &crate::model::Task) -> i64 {
    let percent = i64::from(task.percent_work_complete.unwrap_or(task.percent_complete).min(100));
    overtime_work(task) * percent / 100
}

/// What the overtime costs: each assignment's overtime hours at the overtime
/// rate of the rate table it uses, read at the task's start. Only work
/// resources have overtime.
pub fn overtime_cost(project: &Project, index: usize) -> f64 {
    let Some(task) = project.tasks.get(index) else {
        return 0.0;
    };
    task.assignments
        .iter()
        .filter_map(|a| {
            let resource = project.resource(a.resource)?;
            (resource.kind == crate::model::ResourceKind::Work).then(|| {
                let rate = crate::cost::rate_at(resource, a.rate_table, task.scheduled.start);
                a.overtime_work_minutes.max(0) as f64 * rate.overtime_rate / 60.0
            })
        })
        .sum()
}

/// One figure of baseline `slot` for a row, or its variance, as the table
/// shows it. Blank when the row has no such baseline, as Project shows NA,
/// because a zero variance against a baseline nobody saved would be a claim.
fn baseline_text(
    project: &Project,
    index: usize,
    slot: usize,
    measure: BaselineMeasure,
    date_format: &str,
) -> String {
    let Some(baseline) = project
        .tasks
        .get(index)
        .and_then(|task| task.baselines.get(slot).copied().flatten())
    else {
        return String::new();
    };
    let money = |amount: f64| format!("{}{:.2}", project.currency_symbol, amount);
    let units = project.duration_units();
    let format_duration = |minutes: i64| format_duration_with(minutes, false, units);
    let signed = |minutes: i64, format: &dyn Fn(i64) -> String| {
        if minutes < 0 {
            format!("-{}", format(-minutes))
        } else {
            format(minutes)
        }
    };
    match measure {
        BaselineMeasure::Start => baseline.start.format(date_format).to_string(),
        BaselineMeasure::Finish => baseline.finish.format(date_format).to_string(),
        BaselineMeasure::Duration => format_duration(baseline.duration_minutes),
        BaselineMeasure::Work => format_work(baseline.work_minutes),
        BaselineMeasure::Cost => money(baseline.cost),
        variance => {
            let Some(moved) = crate::baselines::variances(project, index, slot) else {
                return String::new();
            };
            match variance {
                BaselineMeasure::StartVariance => signed(moved.start_minutes, &format_duration),
                BaselineMeasure::FinishVariance => signed(moved.finish_minutes, &format_duration),
                BaselineMeasure::DurationVariance => {
                    signed(moved.duration_minutes, &format_duration)
                }
                BaselineMeasure::WorkVariance => signed(moved.work_minutes, &format_work),
                _ => money(moved.cost),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::schedule;
    use crate::templates;

    fn sample() -> Project {
        let start = chrono::NaiveDate::from_ymd_opt(2026, 8, 17)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap();
        let spec = templates::by_id("simple").unwrap();
        let mut project = templates::build(spec, start);
        project.set_baseline();
        schedule(&mut project).unwrap();
        project
    }

    #[test]
    fn status_follows_the_status_date() {
        let mut project = sample();
        let index = (0..project.tasks.len()).find(|&i| !project.is_summary(i)).unwrap();
        let start = project.tasks[index].scheduled.start;
        project.status_date = Some(start - chrono::Duration::days(1));
        assert_eq!(task_status(&project, index), TaskStatus::FutureTask);
        project.status_date = Some(project.tasks[index].scheduled.finish + chrono::Duration::days(1));
        assert_eq!(task_status(&project, index), TaskStatus::Late, "nothing reported by the status date");
        project.tasks[index].stop = project.status_date;
        assert_eq!(task_status(&project, index), TaskStatus::OnSchedule);
        project.tasks[index].percent_complete = 100;
        assert_eq!(task_status(&project, index), TaskStatus::Complete);
        assert_eq!(Field::Status.value(&project, index, "%Y"), "Complete");
    }

    #[test]
    fn slack_is_signed_working_time() {
        let project = sample();
        let index = (0..project.tasks.len()).find(|&i| !project.is_summary(i)).unwrap();
        let start = project.tasks[index].scheduled.start;
        let later = project.calendar.add_minutes(start, 480);
        assert_eq!(slack_between(&project, index, start, later), 480);
        assert_eq!(slack_between(&project, index, later, start), -480);
    }

    #[test]
    fn remaining_and_overtime_figures() {
        let mut project = sample();
        let index = (0..project.tasks.len()).find(|&i| !project.is_summary(i)).unwrap();
        let task = &mut project.tasks[index];
        task.scheduled.cost = 1000.0;
        assert_eq!(remaining_cost(task), 1000.0 - task.reported_actual_cost());
        for assignment in &mut task.assignments {
            assignment.overtime_work_minutes = 0;
        }
        assert_eq!(overtime_work(task), 0);
        if let Some(first) = task.assignments.first_mut() {
            first.overtime_work_minutes = 120;
            task.percent_complete = 50;
            task.percent_work_complete = None;
            assert_eq!(overtime_work(task), 120);
            assert_eq!(actual_overtime_work(task), 60);
        }
        let _ = overtime_cost(&project, index);
    }

    #[test]
    fn fields_are_found_by_name_and_label() {
        assert_eq!(Field::named("UniqueId"), Some(Field::UniqueId));
        assert_eq!(Field::named("Unique ID"), Some(Field::UniqueId));
        assert_eq!(Field::named("TaskPriority"), Some(Field::TaskPriority));
        assert_eq!(Field::named("no such field"), None);
        assert!(!Field::ALL.contains(&Field::TaskPriority), "Priority is a column of the app's own");
        let project = sample();
        assert_eq!(Field::UniqueId.value(&project, 0, "%Y"), project.tasks[0].id.to_string());
    }

    #[test]
    fn every_field_reads_without_panicking() {
        let project = sample();
        for field in Field::ALL {
            for index in 0..project.tasks.len() {
                let _ = field.value(&project, index, "%d/%m/%y");
            }
        }
    }

    #[test]
    fn every_field_is_listed_exactly_once() {
        let mut seen = Field::ALL.to_vec();
        let total = seen.len();
        seen.sort_by_key(|f| format!("{f:?}"));
        seen.dedup();
        assert_eq!(seen.len(), total, "a field is listed twice");
    }

    #[test]
    fn every_field_belongs_to_a_group_that_lists_it() {
        for field in Field::ALL {
            let group = field.group();
            assert!(
                FieldGroup::ORDER.contains(&group),
                "{:?} is in a group the picker never shows",
                field
            );
        }
    }

    #[test]
    fn the_entry_table_is_made_of_real_fields() {
        for field in Field::ENTRY_TABLE {
            assert!(Field::ALL.contains(&field));
            assert!(field.default_width() > 0.0);
        }
    }

    #[test]
    fn values_read_what_they_claim_to() {
        let project = sample();
        // Row 2 of the simple template is the kickoff meeting, one day long.
        assert_eq!(Field::Id.value(&project, 1, "%d/%m/%y"), "2");
        // Ends in a stop, so a top level code reads as a number in a list
        // rather than a bare digit against the name beside it.
        assert_eq!(Field::Wbs.value(&project, 1, "%d/%m/%y"), "1.1.");
        assert_eq!(Field::Duration.value(&project, 1, "%d/%m/%y"), "1 day");
        assert_eq!(Field::Summary.value(&project, 0, "%d/%m/%y"), "Yes");
        assert_eq!(Field::Summary.value(&project, 1, "%d/%m/%y"), "No");
        assert!(!Field::BaselineStart.value(&project, 1, "%d/%m/%y").is_empty());
    }

    #[test]
    fn variance_columns_read_current_less_baseline() {
        use crate::baselines::{set_baseline, RollUp, Scope};
        let mut project = sample();
        set_baseline(&mut project, 0, Scope::EntireProject, RollUp::default());
        set_baseline(&mut project, 4, Scope::EntireProject, RollUp::default());
        // Row 1, the one day kickoff, grows to three days and costs 40 more.
        project.tasks[1].duration_minutes = 3 * 480;
        project.tasks[1].fixed_cost += 40.0;
        schedule(&mut project).unwrap();

        let fmt = "%d/%m/%y";
        let against_four = |measure| {
            Field::BaselineOf(BaselineColumn { slot: 4, measure }).value(&project, 1, fmt)
        };
        assert_eq!(against_four(BaselineMeasure::DurationVariance), "2 days");
        assert_eq!(against_four(BaselineMeasure::FinishVariance), "2 days");
        // The cost moves by the 40 typed in plus two more days of whoever is
        // booked on it, so the expected figure is read off the plan.
        let saved = project.tasks[1].baselines[4].unwrap().cost;
        let moved = project.tasks[1].scheduled.cost - saved;
        assert!(moved >= 40.0);
        assert_eq!(
            against_four(BaselineMeasure::CostVariance),
            format!("{}{:.2}", project.currency_symbol, moved)
        );
        assert_eq!(against_four(BaselineMeasure::Duration), "1 day");
        // Plain Baseline was saved at the same moment, so its variance
        // columns say the same, and a slot never saved says nothing.
        assert_eq!(Field::DurationVariance.value(&project, 1, fmt), "2 days");
        let never = Field::BaselineOf(BaselineColumn { slot: 9, measure: BaselineMeasure::Start });
        assert_eq!(never.value(&project, 1, fmt), "");
    }

    #[test]
    fn numbered_baseline_columns_have_project_names_and_one_word_debug_forms() {
        let column = BaselineColumn { slot: 3, measure: BaselineMeasure::Start };
        assert_eq!(Field::BaselineOf(column).label(), "Baseline3 Start");
        assert_eq!(format!("{:?}", Field::BaselineOf(column)), "BaselineOf(Baseline3Start)");
        let last = BaselineColumn { slot: 10, measure: BaselineMeasure::CostVariance };
        assert_eq!(Field::BaselineOf(last).label(), "Cost Variance (Baseline10)");
        assert!(Field::ALL.contains(&Field::BaselineOf(last)));
        assert_eq!(Field::ALL.last(), Some(&Field::Notes));
    }

    #[test]
    fn a_task_without_a_baseline_shows_nothing_rather_than_a_wrong_date() {
        let mut project = sample();
        project.clear_baseline();
        assert_eq!(Field::BaselineStart.value(&project, 1, "%d/%m/%y"), "");
        assert_eq!(Field::FinishVariance.value(&project, 1, "%d/%m/%y"), "");
    }
}

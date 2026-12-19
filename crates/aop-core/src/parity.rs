//! The parts of the model that exist to match what Microsoft Project stores.
//!
//! Task types, work contours, rate tables, interim plans, recurrence, outline
//! codes: each one is a setting a planner coming from Project expects to find,
//! and each one arrives in an imported file whether or not this build acts on
//! it yet. Keeping them here rather than in `model` keeps the core structs
//! readable, and keeping them at all means a plan that passes through this
//! application comes out holding what it went in with.
//!
//! Every default reproduces what the application did before the field
//! existed, so a plan written by an older build opens and schedules exactly as
//! it did.

use chrono::{NaiveDate, NaiveDateTime};
use serde::{Deserialize, Deserializer, Serialize};

use crate::model::Baseline;

/// How many baselines a task keeps: Baseline, then Baseline 1 to 10.
pub const BASELINE_COUNT: usize = 11;

/// How many interim plans a task keeps: Start1/Finish1 to Start10/Finish10.
pub const INTERIM_COUNT: usize = 10;

/// How many rate tables a resource keeps: A to E.
pub const RATE_TABLE_COUNT: usize = 5;

/// The priority a task has until somebody changes it. Project's own default,
/// and the middle of its 0 to 1000 range.
pub const DEFAULT_PRIORITY: u16 = 500;

/// The highest priority there is. Project treats 1000 as "never level this".
pub const MAX_PRIORITY: u16 = 1000;

pub(crate) fn default_priority() -> u16 {
    DEFAULT_PRIORITY
}

// ---- tasks ---------------------------------------------------------------

/// Which of duration, work and units stays put when one of the others is
/// edited.
///
/// Project's rule of three: work is duration times units, so changing one of
/// them has to move another, and the task type says which. Fixed units is
/// Project's default and is also what this application has always done: the
/// duration typed is the duration kept, and work follows from it.
///
/// Project's file codes are 0 for fixed units, 1 for fixed duration and 2 for
/// fixed work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TaskType {
    #[default]
    FixedUnits,
    FixedWork,
    FixedDuration,
}

impl TaskType {
    pub const ALL: [TaskType; 3] = [TaskType::FixedUnits, TaskType::FixedWork, TaskType::FixedDuration];

    pub fn label(self) -> &'static str {
        match self {
            TaskType::FixedUnits => "Fixed Units",
            TaskType::FixedWork => "Fixed Work",
            TaskType::FixedDuration => "Fixed Duration",
        }
    }
}

/// One of a task's ten interim plans: a start and finish saved at some point
/// for comparison, without the work and cost a full baseline keeps.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InterimPlan {
    pub start: NaiveDateTime,
    pub finish: NaiveDateTime,
}

/// One working stretch of a split task.
///
/// Held as working minutes relative to the task rather than as dates, because
/// Project moves a split task's pieces with it when the task is rescheduled:
/// the split is "stop after two days, resume a day later", not "stop on the
/// fourth". Dates would have to be rewritten on every reschedule, and would be
/// wrong in a saved plan the moment anything upstream moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSegment {
    /// Working minutes of idle time between the end of the previous segment
    /// and the start of this one. Zero for the first segment.
    pub gap_before_minutes: i64,
    /// Working minutes of work time in this segment.
    pub duration_minutes: i64,
}

/// Which week of the month a monthly or yearly pattern falls in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WeekOfMonth {
    First,
    Second,
    Third,
    Fourth,
    Last,
}

/// How often a recurring task comes round.
///
/// Weekdays are numbered from Monday as 0 to Sunday as 6, matching
/// `chrono::Weekday::num_days_from_monday`. A weekday set is a bit mask over
/// the same numbering, bit 0 being Monday.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecurrencePattern {
    /// Every `every` days, or every `every` working days.
    Daily { every: u16, working_days_only: bool },
    /// Every `every` weeks, on each weekday in the mask.
    Weekly { every: u16, weekdays: u8 },
    /// Day `day` of every `every` months.
    MonthlyOnDay { every: u16, day: u8 },
    /// The given weekday in the given week of every `every` months.
    MonthlyOnWeekday { every: u16, week: WeekOfMonth, weekday: u8 },
    /// The same date every year.
    YearlyOnDate { month: u8, day: u8 },
    /// The given weekday in the given week of a month, every year.
    YearlyOnWeekday { month: u8, week: WeekOfMonth, weekday: u8 },
}

/// Where a recurring task stops coming round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecurrenceEnd {
    /// After this many occurrences.
    After(u32),
    /// On or before this date.
    Until(NaiveDate),
}

/// The rule a recurring task was made from.
///
/// In Project a recurring task is a summary whose children are the
/// occurrences, so the occurrences are ordinary tasks in the outline below it.
/// This keeps the rule that made them, so the series can be edited as one
/// rather than reverse-engineered from the dates it produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recurrence {
    pub pattern: RecurrencePattern,
    /// The first day an occurrence may fall on.
    pub start: NaiveDate,
    pub end: RecurrenceEnd,
    /// How long each occurrence lasts, in working minutes.
    pub occurrence_duration_minutes: i64,
}

/// Read a task's baselines from either the current array or the single
/// `baseline` a plan from an older build carries.
///
/// The old key is accepted through a serde alias, so this sees either an
/// eleven-slot array or one optional baseline. The single one becomes slot 0,
/// which is what Project calls plain "Baseline", so an older plan's variance
/// columns read exactly what they did.
pub(crate) fn deserialize_baselines<'de, D>(
    deserializer: D,
) -> Result<[Option<Baseline>; BASELINE_COUNT], D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        // Boxed, because eleven baselines inline make every `Wire` as big as
        // the largest one, a single optional baseline included.
        All(Box<[Option<Baseline>; BASELINE_COUNT]>),
        One(Option<Baseline>),
    }
    Ok(match Wire::deserialize(deserializer)? {
        Wire::All(all) => *all,
        Wire::One(one) => {
            let mut all = [None; BASELINE_COUNT];
            all[0] = one;
            all
        }
    })
}

pub(crate) fn all_none<T, const N: usize>(slots: &[Option<T>; N]) -> bool {
    slots.iter().all(Option::is_none)
}

// ---- links ---------------------------------------------------------------

/// What a link's lag is measured in.
///
/// The number itself stays in `Link::lag_minutes` whatever the format, so a
/// plan that never touches this reads its lags exactly as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LagFormat {
    /// Working minutes on the successor's calendar. What every lag has always
    /// been.
    #[default]
    Working,
    /// Wall-clock minutes, nights and weekends included: the concrete that
    /// cures over a weekend.
    Elapsed,
    /// A percentage of the predecessor's duration. `lag_minutes` then holds
    /// the whole percentage, so 50 means half the predecessor and -25 a lead
    /// of a quarter of it.
    PercentOfPredecessor,
}

// ---- assignments ---------------------------------------------------------

/// How an assignment's work is spread across its span.
///
/// Flat is an even spread and what every assignment has always had. The rest
/// are Project's named shapes, in the order Project numbers them in its files
/// (0 for flat to 8 for contoured). Contoured means the hours were edited by
/// hand and follow no named shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WorkContour {
    #[default]
    Flat,
    BackLoaded,
    FrontLoaded,
    DoublePeak,
    EarlyPeak,
    LatePeak,
    Bell,
    Turtle,
    Contoured,
}

impl WorkContour {
    pub const ALL: [WorkContour; 9] = [
        WorkContour::Flat,
        WorkContour::BackLoaded,
        WorkContour::FrontLoaded,
        WorkContour::DoublePeak,
        WorkContour::EarlyPeak,
        WorkContour::LatePeak,
        WorkContour::Bell,
        WorkContour::Turtle,
        WorkContour::Contoured,
    ];

    pub fn label(self) -> &'static str {
        match self {
            WorkContour::Flat => "Flat",
            WorkContour::BackLoaded => "Back Loaded",
            WorkContour::FrontLoaded => "Front Loaded",
            WorkContour::DoublePeak => "Double Peak",
            WorkContour::EarlyPeak => "Early Peak",
            WorkContour::LatePeak => "Late Peak",
            WorkContour::Bell => "Bell",
            WorkContour::Turtle => "Turtle",
            WorkContour::Contoured => "Contoured",
        }
    }
}

/// Which of a resource's five rate tables an assignment is costed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RateTable {
    #[default]
    A,
    B,
    C,
    D,
    E,
}

impl RateTable {
    pub const ALL: [RateTable; RATE_TABLE_COUNT] =
        [RateTable::A, RateTable::B, RateTable::C, RateTable::D, RateTable::E];

    /// Position in `Resource::rate_tables`.
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            RateTable::A => "A",
            RateTable::B => "B",
            RateTable::C => "C",
            RateTable::D => "D",
            RateTable::E => "E",
        }
    }
}

// ---- resources -----------------------------------------------------------

/// One row of a rate table: the rates that apply from a date onwards.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RateEntry {
    /// When these rates take over. `None` means from the beginning of time,
    /// which is how Project shows the first row of every table.
    pub effective_from: Option<NaiveDateTime>,
    pub standard_rate: f64,
    pub overtime_rate: f64,
    pub cost_per_use: f64,
}

/// When a resource's cost is counted as spent.
///
/// Matters only to cost over time and earned value, never to the total.
/// Prorated is Project's default for work resources and what this application
/// has always assumed. Project's file codes are 1 for start, 2 for end and 3
/// for prorated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AccrueAt {
    Start,
    #[default]
    Prorated,
    End,
}

impl AccrueAt {
    pub const ALL: [AccrueAt; 3] = [AccrueAt::Start, AccrueAt::Prorated, AccrueAt::End];

    pub fn label(self) -> &'static str {
        match self {
            AccrueAt::Start => "Start",
            AccrueAt::Prorated => "Prorated",
            AccrueAt::End => "End",
        }
    }
}

/// A stretch of time over which a resource offers a different maximum.
///
/// The contractor who is two people until March and four after it. Outside
/// every period the resource's own `max_units` applies.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AvailabilityPeriod {
    /// `None` means from the beginning of time.
    pub from: Option<NaiveDateTime>,
    /// `None` means for ever after.
    pub to: Option<NaiveDateTime>,
    /// 1.0 is one full-time unit, as in `Resource::max_units`.
    pub units: f64,
}

// ---- outline codes and WBS -------------------------------------------------

/// What one level of a code is allowed to contain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CodeCharacters {
    #[default]
    Numbers,
    UppercaseLetters,
    LowercaseLetters,
    /// Anything at all.
    Characters,
}

/// One level of a code mask: what it holds, how long it is, and what
/// separates it from the level below.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CodeMaskLevel {
    pub characters: CodeCharacters,
    /// Exact length. Zero means any length, which is Project's "Any".
    pub length: u8,
    /// Written after this level when a deeper one follows. Usually ".".
    pub separator: String,
}

/// One entry in an outline code's lookup table.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OutlineCodeValue {
    /// The whole code, separators included, such as "EU.FR.02". Its parent is
    /// whatever it reads as with the last level taken off, so the hierarchy
    /// needs no ids of its own and survives values being reordered.
    pub code: String,
    pub description: String,
}

/// A hierarchical code the planner has defined, such as a cost breakdown or a
/// region tree, that tasks or resources can be tagged with.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OutlineCodeDefinition {
    /// Which of Project's Outline Code 1 to 10 this is.
    pub number: u8,
    /// The name the planner gave it. Empty means "Outline Code" and the number.
    #[serde(default)]
    pub alias: String,
    /// The shape every code must have, one entry per level. Empty means any
    /// text is accepted.
    #[serde(default)]
    pub mask: Vec<CodeMaskLevel>,
    /// The lookup table.
    #[serde(default)]
    pub values: Vec<OutlineCodeValue>,
    /// Reject anything not in the lookup table.
    #[serde(default)]
    pub only_listed_values: bool,
    /// Accept only values with nothing below them in the table.
    #[serde(default)]
    pub only_leaf_values: bool,
}

/// How a plan writes its WBS codes.
///
/// The default, no prefix and no levels, is the dotted outline number
/// `Project::wbs` has always produced, so a plan that never sets a mask keeps
/// the codes it had.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WbsMask {
    /// Written in front of every code, such as a project number.
    #[serde(default)]
    pub prefix: String,
    /// One entry per outline level. Levels deeper than the list follow the
    /// last entry.
    #[serde(default)]
    pub levels: Vec<CodeMaskLevel>,
}

impl WbsMask {
    /// Whether this is the automatic dotted numbering rather than a mask
    /// somebody defined.
    pub fn is_default(&self) -> bool {
        self.prefix.is_empty() && self.levels.is_empty()
    }
}

// ---- links, bookings and calendars ---------------------------------------

/// A hyperlink on a task or a resource: Project's Hyperlink, Hyperlink
/// Address and Hyperlink SubAddress fields, as the Insert Hyperlink dialog
/// edits them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Hyperlink {
    /// What is shown in place of the address. Empty means show the address.
    #[serde(default)]
    pub text: String,
    /// A web address or a file path.
    #[serde(default)]
    pub address: String,
    /// A place inside the target, such as a bookmark or a cell.
    #[serde(default)]
    pub sub_address: String,
}

/// Whether a resource is really held for the plan or only pencilled in.
///
/// Committed is Project's default and what every resource has been until
/// now. Leveling can be told to leave proposed bookings out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BookingType {
    #[default]
    Committed,
    Proposed,
}

impl BookingType {
    pub const ALL: [BookingType; 2] = [BookingType::Committed, BookingType::Proposed];

    pub fn label(self) -> &'static str {
        match self {
            BookingType::Committed => "Committed",
            BookingType::Proposed => "Proposed",
        }
    }
}

/// How a calendar exception comes round again, as Project's Details dialog
/// for an exception sets it: a pattern, and where the series stops. The
/// exception's own dates are the first occurrence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExceptionRecurrence {
    pub pattern: RecurrencePattern,
    pub end: RecurrenceEnd,
}

/// A stretch of dates with a working week of its own: Project's Work Weeks
/// tab, for the summer hours or the shutdown fortnight that changes the
/// pattern rather than removing single days.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkWeek {
    pub name: String,
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// Seven entries, Monday through Sunday, as `WorkCalendar::week`.
    pub week: Vec<crate::calendar::DayShifts>,
}

// ---- project options -----------------------------------------------------

/// The settings Project keeps per plan under Options (Schedule, Calculation,
/// Advanced) and Change Working Time > Options.
///
/// Every default is what this application has always done, so a plan saved
/// before these existed opens with values that change nothing. Where Project
/// ships a different default, the field says so; turning it on is the
/// planner's choice, never a side effect of opening an old file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectOptions {
    /// The task type a new task is created with.
    pub default_task_type: TaskType,
    /// Whether a new task is effort driven. Off, as Project ships it.
    pub new_tasks_effort_driven: bool,
    /// Link a task inserted or moved into a chain of linked tasks. Project
    /// ships it on; this application has never done it, so it starts off.
    pub autolink: bool,
    /// Let rescheduling split a task that is under way.
    pub split_in_progress: bool,
    /// Constraints win over links when the two disagree.
    pub honor_constraints: bool,
    /// Give every chain of tasks its own critical path rather than one for
    /// the plan.
    pub multiple_critical_paths: bool,
    /// Wait for Calculate Project rather than rescheduling after every edit.
    pub manual_calculation: bool,
    /// Level resources as edits overallocate them.
    pub automatic_leveling: bool,
    /// The first day of the week the calendars draw, numbered from Monday
    /// as 0, as `chrono::Weekday::num_days_from_monday` numbers them.
    pub week_starts_on: u8,
    /// The month the fiscal year starts in, 1 to 12.
    pub fiscal_year_starts: u8,
    /// Number a fiscal year after the calendar year it starts in rather
    /// than the one it ends in.
    pub fiscal_year_uses_starting_year: bool,
    /// When a task given only a date starts and finishes.
    pub default_start_time: chrono::NaiveTime,
    pub default_end_time: chrono::NaiveTime,
    /// What a day, a week and a month of duration mean, in working minutes.
    pub minutes_per_day: i64,
    pub minutes_per_week: i64,
    pub days_per_month: u8,
    /// The rates a new work resource is given.
    pub default_standard_rate: f64,
    pub default_overtime_rate: f64,
    /// When a new task's fixed cost counts as spent.
    pub default_fixed_cost_accrual: AccrueAt,
    /// The earned value method a new task is given.
    pub default_earned_value_method: crate::earned_value::EarnedValueMethod,
    /// Which baseline earned value measures against, 0 to 10.
    pub earned_value_baseline: u8,
    /// Actual costs follow from actual work. Off means they are typed.
    pub actual_costs_calculated: bool,
    /// "Move end of completed parts after status date back to status date".
    pub move_completed_back: bool,
    /// "And move start of remaining parts back to status date", which only
    /// applies with `move_completed_back`.
    pub and_move_remaining_back: bool,
    /// "And move end of completed parts forward to status date", which only
    /// applies with `Project::move_remaining_to_status_date`, the one of the
    /// four that existed before these.
    pub and_move_completed_forward: bool,
    /// "Show scheduling messages": say so when an edit leaves a task unable
    /// to meet its constraint or deadline. Project ships it on; this
    /// application never said, so it starts off.
    pub show_scheduling_messages: bool,
    /// "Show assignment units as a": decimal (`1.5`) rather than percentage
    /// (`150%`), for showing and for reading what is typed.
    pub units_as_decimal: bool,
    /// "Auto scheduled tasks scheduled on: Current Date": a new automatically
    /// scheduled task starts no earlier than the plan's current date rather
    /// than wherever its links put it from the project start.
    pub new_tasks_on_current_date: bool,
    /// "Duration is entered in": the unit a bare number typed as a duration
    /// means.
    pub duration_entry_unit: crate::duration::DurationUnit,
    /// "Work is entered in": the unit a bare number typed as work means.
    pub work_entry_unit: crate::duration::DurationUnit,
    /// "Keep task on nearest working day when changing to Manually Scheduled":
    /// a task switched to manual whose start falls in non-working time is
    /// pinned to the next working moment instead.
    pub keep_manual_on_working_day: bool,
    /// "Updating task status updates resource status": % Complete typed on a
    /// task spreads to its assignments' actual work. Project ships it on;
    /// assignments here only ever had the actual work typed on them, so it
    /// starts off.
    pub task_status_updates_resources: bool,
    /// "Inserted projects are calculated like summary tasks": off gives every
    /// inserted project a critical path of its own, measured against its own
    /// finish rather than the master's.
    #[serde(default = "default_true")]
    pub inserted_projects_like_summary: bool,
}

impl Default for ProjectOptions {
    fn default() -> Self {
        Self {
            default_task_type: TaskType::default(),
            new_tasks_effort_driven: false,
            autolink: false,
            split_in_progress: true,
            honor_constraints: true,
            multiple_critical_paths: false,
            manual_calculation: false,
            automatic_leveling: false,
            week_starts_on: 0,
            fiscal_year_starts: 1,
            fiscal_year_uses_starting_year: false,
            default_start_time: chrono::NaiveTime::from_hms_opt(8, 0, 0).expect("a valid time"),
            default_end_time: chrono::NaiveTime::from_hms_opt(17, 0, 0).expect("a valid time"),
            minutes_per_day: crate::MINUTES_PER_DAY,
            minutes_per_week: crate::MINUTES_PER_WEEK,
            days_per_month: (crate::MINUTES_PER_MONTH / crate::MINUTES_PER_DAY) as u8,
            default_standard_rate: 0.0,
            default_overtime_rate: 0.0,
            default_fixed_cost_accrual: AccrueAt::default(),
            default_earned_value_method: crate::earned_value::EarnedValueMethod::default(),
            earned_value_baseline: 0,
            actual_costs_calculated: true,
            move_completed_back: false,
            and_move_remaining_back: false,
            and_move_completed_forward: false,
            show_scheduling_messages: false,
            units_as_decimal: false,
            new_tasks_on_current_date: false,
            duration_entry_unit: crate::duration::DurationUnit::Days,
            work_entry_unit: crate::duration::DurationUnit::Hours,
            keep_manual_on_working_day: false,
            task_status_updates_resources: false,
            inserted_projects_like_summary: true,
        }
    }
}

impl ProjectOptions {
    /// Whether nothing has been changed, so a saved plan need not carry them.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Assignment units as the options say to show them: `150%`, or `1.5`.
    pub fn units_text(&self, units: f64) -> String {
        if self.units_as_decimal {
            let text = format!("{units:.2}");
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            format!("{:.0}%", units * 100.0)
        }
    }

    /// Assignment units read back from what was typed. A `%` always means a
    /// percentage; a bare number is read as the options show units.
    pub fn parse_units(&self, text: &str) -> Option<f64> {
        let text = text.trim();
        let (number, percent) = match text.strip_suffix('%') {
            Some(rest) => (rest.trim(), true),
            None => (text, !self.units_as_decimal),
        };
        let value = number.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)?;
        Some(if percent { value / 100.0 } else { value })
    }
}

pub(crate) fn default_true() -> bool {
    true
}

pub(crate) fn is_true(value: &bool) -> bool {
    *value
}

pub(crate) fn is_zero_u8(value: &u8) -> bool {
    *value == 0
}

pub(crate) fn is_false(value: &bool) -> bool {
    !*value
}

pub(crate) fn is_default_priority(value: &u16) -> bool {
    *value == DEFAULT_PRIORITY
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Assignment, Project, Resource, Task};

    /// A plan written before the fields above existed: the same plan, with
    /// every key they added taken out of the file.
    fn without_new_keys(project: &Project) -> Project {
        let mut value = serde_json::to_value(project).expect("a plan serialises");
        for resource in value["resources"].as_array_mut().expect("resources") {
            resource.as_object_mut().expect("a map").remove("booking");
        }
        for task in value["tasks"].as_array_mut().expect("tasks") {
            for assignment in task["assignments"].as_array_mut().expect("assignments") {
                assignment.as_object_mut().expect("a map").remove("delay_minutes");
            }
        }
        serde_json::from_value(value).expect("an older plan opens")
    }

    #[test]
    fn an_older_plan_opens_with_options_that_change_nothing() {
        let mut project = Project::default();
        let id = project.allocate_resource_id();
        project.resources.push(Resource::new(id, "Ada"));
        let first = project.allocate_task_id();
        let mut task = Task::new(first, "Dig", 3 * crate::MINUTES_PER_DAY);
        task.assignments.push(Assignment::new(id, 1.0));
        project.tasks.push(task);

        let mut old = without_new_keys(&project);
        assert!(old.options.is_default());
        assert_eq!(old.priority, DEFAULT_PRIORITY);
        assert!(old.tables.is_empty() && old.bar_style_rows.is_empty() && old.report_designs.is_empty());
        assert!(old.pool.is_none());
        let ada = &old.resources[0];
        assert!(ada.active && !ada.generic && ada.week.is_none() && ada.custom.is_empty());
        assert_eq!(ada.booking, BookingType::Committed);
        let dig = &old.tasks[0];
        assert!(!dig.hide_bar && !dig.rollup && !dig.on_timeline && !dig.marked_milestone);
        assert!(dig.hyperlink.is_none() && dig.subproject.is_none() && dig.created.is_none());
        assert_eq!(dig.assignments[0].delay_minutes, 0);
        assert!(old.calendar.work_weeks.is_empty());

        crate::schedule::schedule(&mut project).expect("the plan schedules");
        crate::schedule::schedule(&mut old).expect("the older plan schedules");
        assert_eq!(old.tasks[0].scheduled, project.tasks[0].scheduled);
    }

    #[test]
    fn options_left_alone_are_not_written() {
        let value = serde_json::to_value(Project::default()).expect("a plan serialises");
        for key in ["options", "priority", "tables", "bar_style_rows", "report_designs", "pool", "subject"] {
            assert!(value.get(key).is_none(), "{key} was written");
        }
    }
}

//! Importing Microsoft Project plans.
//!
//! Project's own `.mpp` is an undocumented OLE compound document and is not
//! read here. What is read is **MSPDI**, the documented XML that Project writes
//! from Save As -> XML Format (`*.xml`), which carries the whole plan: the task
//! outline, links with lag, constraints, calendars, resources and assignments.
//!
//! The mapping is deliberately forgiving. Unknown elements are skipped rather
//! than rejected, because real files carry a great deal this app has no use for.

use std::collections::{HashMap, HashSet};

use chrono::{NaiveDateTime, NaiveTime, Timelike};
use quick_xml::events::Event;
use quick_xml::Reader;

use crate::calendar::{CalendarException, DayShifts, Shift, WorkCalendar};
use crate::custom::{CustomField, CustomKind, LookupValue, Slot};
use crate::earned_value::EarnedValueMethod;
use crate::model::{
    Assignment, Baseline, ConstraintType, Link, LinkType, Project, Resource, ResourceKind,
    ScheduleFrom, Task, TaskMode,
};
use crate::parity::{
    AccrueAt, AvailabilityPeriod, BookingType, CodeCharacters, CodeMaskLevel, ExceptionRecurrence,
    Hyperlink, InterimPlan, LagFormat, OutlineCodeDefinition, OutlineCodeValue, ProjectOptions,
    RateEntry, RateTable, RecurrenceEnd, RecurrencePattern, TaskType, WbsMask, WeekOfMonth,
    WorkContour, WorkWeek, BASELINE_COUNT, INTERIM_COUNT, MAX_PRIORITY, RATE_TABLE_COUNT,
};
use crate::MINUTES_PER_DAY;

#[derive(Debug)]
pub enum ImportError {
    Io(std::io::Error),
    /// The file parsed as XML but is not a Project plan.
    NotMspdi,
    /// The binary `.mpp` reader could not make sense of the file.
    Mpp(String),
    Xml(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::Io(e) => write!(f, "{e}"),
            ImportError::NotMspdi => write!(
                f,
                "This XML file is not a Microsoft Project plan (no <Project> element was found)."
            ),
            ImportError::Mpp(detail) => write!(f, "{detail}"),
            ImportError::Xml(detail) => write!(f, "The file could not be read: {detail}"),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<std::io::Error> for ImportError {
    fn from(e: std::io::Error) -> Self {
        ImportError::Io(e)
    }
}

/// Every OLE compound document, and therefore every `.mpp`, starts with this.
const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Open a Microsoft Project plan, picking the reader from the file's own
/// contents rather than its name: a compound document is a binary `.mpp`,
/// anything else is treated as MSPDI XML.
pub fn open(path: &std::path::Path) -> Result<Project, ImportError> {
    let bytes = alterion_fs::read(path)?;
    if bytes.len() >= 8 && bytes[..8] == OLE_MAGIC {
        return crate::mpp::open(path);
    }
    // Everything the Open page lists as a Project file comes through here, so
    // the formats that are neither XML nor a compound file are picked out
    // first: MPX by the word its first record starts with, whatever the file
    // is called, and delimited text by its extension, since a CSV has no
    // signature of its own.
    if bytes.starts_with(b"MPX") {
        return crate::persist::from_mpx(&bytes).map_err(|e| ImportError::Mpp(e.to_string()));
    }
    let extension = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if matches!(extension.as_str(), "csv" | "txt") {
        return crate::excel::open(path).map_err(|e| ImportError::Mpp(e.to_string()));
    }
    let text = String::from_utf8_lossy(&bytes);
    from_xml(&text)
}

// ---------------------------------------------------------------- raw rows

#[derive(Default)]
struct RawTask {
    uid: u32,
    name: String,
    outline_level: u16,
    duration_minutes: i64,
    start: Option<NaiveDateTime>,
    finish: Option<NaiveDateTime>,
    percent_complete: u8,
    milestone: bool,
    summary: bool,
    manual: bool,
    active: bool,
    estimated: bool,
    /// The DurationFormat code, which says whether the duration is elapsed.
    duration_format: u8,
    stop: Option<NaiveDateTime>,
    resume: Option<NaiveDateTime>,
    notes: String,
    fixed_cost: f64,
    /// FixedCostAccrual, in Project's AccrueAt codes. Prorated by default.
    fixed_cost_accrual: u8,
    constraint_type: u8,
    constraint_date: Option<NaiveDateTime>,
    deadline: Option<NaiveDateTime>,
    /// The calendar this task is worked to, when the file names one.
    calendar_uid: Option<u32>,
    ignore_resource_calendars: bool,
    /// What really happened, for a plan that has been tracked.
    actual_start: Option<NaiveDateTime>,
    actual_finish: Option<NaiveDateTime>,
    actual_work_minutes: i64,
    actual_cost: f64,
    remaining_work_minutes: i64,
    physical_percent_complete: Option<u8>,
    earned_value_method: u8,
    /// Baseline, then Baseline1 to Baseline10.
    baselines: [Option<Baseline>; BASELINE_COUNT],
    /// Project's Type code: 0 fixed units, 1 fixed duration, 2 fixed work.
    task_type: u8,
    effort_driven: bool,
    priority: u16,
    /// Leveling Delay in tenths of a minute, with its format code.
    leveling_delay: i64,
    leveling_delay_format: u8,
    /// Every `<ExtendedAttribute>` value as (FieldID, Value). Custom fields
    /// and the interim plans both travel this way.
    extended: Vec<(u32, String)>,
    /// The WBS code as the file states it.
    wbs: String,
    /// Outline code values as (FieldID, ValueID) into the code's table.
    outline_values: Vec<(u32, u32)>,
    predecessors: Vec<(u32, u8, i64, u8)>,
    hyperlink: Hyperlink,
    hide_bar: bool,
    rollup: bool,
    /// Project 2010's Display on Timeline (Task > Add to Timeline).
    on_timeline: bool,
    created: Option<NaiveDateTime>,
    contact: String,
}

/// One `<Assignment>` as the file states it.
#[derive(Default, Clone)]
struct RawAssignment {
    /// Stretches of work, from TimephasedData, as (start, finish, minutes).
    /// The gaps between them are how a split task shows in the file.
    timephased: Vec<(NaiveDateTime, NaiveDateTime, i64)>,
    /// What a budget resource's assignment on the project summary carries.
    budget_cost: f64,
    budget_work_minutes: i64,
    leveling_delay: i64,
    leveling_delay_format: u8,
    task_uid: u32,
    resource_uid: u32,
    units: f64,
    work_minutes: Option<i64>,
    rate_table: u8,
    contour: u8,
    overtime_work_minutes: i64,
    actual_work_minutes: i64,
    actual_cost: f64,
    /// Assignment Delay, in tenths of a working minute.
    delay: i64,
    notes: String,
}

/// One `<Rate>` row: which table it belongs to and from when.
#[derive(Default, Clone, Copy)]
struct RawRate {
    table: u8,
    from: Option<NaiveDateTime>,
    standard_rate: f64,
    overtime_rate: f64,
    cost_per_use: f64,
}

/// One project-level `<ExtendedAttribute>`: what a custom field is called and
/// what its lookup table holds.
#[derive(Default, Clone)]
struct RawFieldDefinition {
    field_id: u32,
    alias: String,
    restrict_values: bool,
    formula: String,
    values: Vec<LookupValue>,
}

/// One `<Value>` of an outline code's table, before its full code is rebuilt
/// from the chain of parents.
#[derive(Default, Clone)]
struct RawCodeValue {
    id: u32,
    parent: u32,
    value: String,
    description: String,
}

#[derive(Default, Clone)]
struct RawOutlineCode {
    field_id: u32,
    field_name: String,
    alias: String,
    values: Vec<RawCodeValue>,
    masks: Vec<CodeMaskLevel>,
    leaf_only: bool,
    only_table_values: bool,
}

/// One `<Baseline>` as the file states it. Every part is optional there, and a
/// baseline with no dates is not one this model can hold.
#[derive(Default)]
struct RawBaseline {
    number: u8,
    start: Option<NaiveDateTime>,
    finish: Option<NaiveDateTime>,
    duration_minutes: i64,
    work_minutes: i64,
    cost: f64,
}

/// One `<Calendar>` as the file states it, before inheritance is resolved.
///
/// A weekday is `None` where this calendar says nothing about it, which is not
/// the same as saying it is non-working: a calendar derived from another lists
/// only the days it changes, and the rest come from its base.
#[derive(Default, Clone)]
struct RawCalendar {
    uid: u32,
    name: String,
    base_uid: Option<u32>,
    /// Monday through Sunday, matching `WorkCalendar::week`.
    week: [Option<DayShifts>; 7],
    exceptions: Vec<CalendarException>,
    work_weeks: Vec<RawWorkWeek>,
}

/// One `<WorkWeek>`: a dated stretch with a week of its own. A day it leaves
/// out keeps the calendar's ordinary hours, so the days stay optional until
/// the calendar itself is resolved.
#[derive(Default, Clone)]
struct RawWorkWeek {
    name: String,
    from: Option<chrono::NaiveDate>,
    to: Option<chrono::NaiveDate>,
    week: [Option<DayShifts>; 7],
}

#[derive(Default)]
struct RawResource {
    uid: u32,
    /// Which `<Calendar>` this person keeps to, when the file says.
    calendar_uid: Option<u32>,
    name: String,
    initials: String,
    group: String,
    kind: u8,
    /// Project 2007 has no resource type for money, so a cost resource is a
    /// work resource carrying this flag instead.
    is_cost: bool,
    max_units: f64,
    standard_rate: f64,
    overtime_rate: f64,
    cost_per_use: f64,
    notes: String,
    email: String,
    code: String,
    accrue_at: u8,
    budget: bool,
    availability: Vec<AvailabilityPeriod>,
    rates: Vec<RawRate>,
    outline_values: Vec<(u32, u32)>,
    material_label: String,
    generic: bool,
    inactive: bool,
    /// BookingType: 0 committed, 1 proposed.
    booking: u8,
    hyperlink: Hyperlink,
    /// Custom field values as (FieldID, Value).
    extended: Vec<(u32, String)>,
}

/// Project's ConstraintType codes.
fn constraint_from(code: u8) -> ConstraintType {
    match code {
        1 => ConstraintType::AsLateAsPossible,
        2 => ConstraintType::MustStartOn,
        3 => ConstraintType::MustFinishOn,
        4 => ConstraintType::StartNoEarlierThan,
        5 => ConstraintType::StartNoLaterThan,
        6 => ConstraintType::FinishNoEarlierThan,
        7 => ConstraintType::FinishNoLaterThan,
        _ => ConstraintType::AsSoonAsPossible,
    }
}

/// Project's PredecessorLink Type codes.
fn link_from(code: u8) -> LinkType {
    match code {
        0 => LinkType::FF,
        2 => LinkType::SF,
        3 => LinkType::SS,
        _ => LinkType::FS,
    }
}

// ------------------------------------------------- codes shared with the writer

/// Project's task Type codes: 0 fixed units, 1 fixed duration, 2 fixed work.
pub(crate) fn task_type_code(kind: TaskType) -> u8 {
    match kind {
        TaskType::FixedUnits => 0,
        TaskType::FixedDuration => 1,
        TaskType::FixedWork => 2,
    }
}

fn task_type_from(code: u8) -> TaskType {
    match code {
        1 => TaskType::FixedDuration,
        2 => TaskType::FixedWork,
        _ => TaskType::FixedUnits,
    }
}

/// `WorkContour` codes, 0 flat to 8 contoured, in `WorkContour::ALL` order.
pub(crate) fn contour_code(contour: WorkContour) -> u8 {
    WorkContour::ALL.iter().position(|c| *c == contour).unwrap_or(0) as u8
}

/// `AccrueAt` codes: 1 start, 2 end, 3 prorated.
pub(crate) fn accrue_code(accrue: AccrueAt) -> u8 {
    match accrue {
        AccrueAt::Start => 1,
        AccrueAt::End => 2,
        AccrueAt::Prorated => 3,
    }
}

fn accrue_from(code: u8) -> AccrueAt {
    match code {
        1 => AccrueAt::Start,
        2 => AccrueAt::End,
        _ => AccrueAt::Prorated,
    }
}

/// `LagFormat` codes. Project names the display unit, and the elapsed and
/// percent units change what `LinkLag` holds: tenths of a wall-clock minute
/// for elapsed, the bare percentage for percent. Days and elapsed days are
/// what this application writes; on the way in every working unit (3, 5, 7,
/// 9, 11 and their estimated forms) reads as working time and every elapsed
/// one as elapsed.
pub(crate) const LAG_DAYS: u8 = 7;
pub(crate) const LAG_ELAPSED_DAYS: u8 = 8;
pub(crate) const LAG_PERCENT: u8 = 19;
const LAG_ELAPSED_PERCENT: u8 = 20;

/// Whether a DurationFormat code is one of the elapsed units: em, eh, ed,
/// ew, emo and their estimated forms, plus the elapsed percent.
pub(crate) fn is_elapsed_format(code: u8) -> bool {
    let code = if code > 32 { code - 32 } else { code };
    matches!(code, 4 | 6 | LAG_ELAPSED_DAYS | 10 | 12 | LAG_ELAPSED_PERCENT)
}

/// A split task's segments, read off one assignment's timephased work.
///
/// Project writes no segment list in MSPDI; a split shows only as a stretch
/// with no work in the middle of an assignment's timephased data. Runs of
/// work separated by nothing but non-working time are one segment. Gaps and
/// durations are working minutes on the task's calendar, which is what
/// `TaskSegment` holds. `None` for an unsplit task, the common case.
fn segments_from(
    timephased: &[(NaiveDateTime, NaiveDateTime, i64)],
    calendar: &WorkCalendar,
) -> Option<Vec<crate::parity::TaskSegment>> {
    let mut working: Vec<(NaiveDateTime, NaiveDateTime)> = timephased
        .iter()
        .filter(|(start, finish, minutes)| *minutes > 0 && finish > start)
        .map(|(start, finish, _)| (*start, *finish))
        .collect();
    working.sort();
    let mut runs: Vec<(NaiveDateTime, NaiveDateTime)> = Vec::new();
    for (start, finish) in working {
        match runs.last_mut() {
            Some(last) if calendar.work_minutes_between(last.1, start) <= 0 => {
                last.1 = last.1.max(finish)
            }
            _ => runs.push((start, finish)),
        }
    }
    if runs.len() < 2 {
        return None;
    }
    let mut segments = Vec::with_capacity(runs.len());
    let mut previous: Option<NaiveDateTime> = None;
    for (start, finish) in runs {
        segments.push(crate::parity::TaskSegment {
            gap_before_minutes: previous.map_or(0, |end| calendar.work_minutes_between(end, start)),
            duration_minutes: calendar.work_minutes_between(start, finish),
        });
        previous = Some(finish);
    }
    Some(segments)
}

fn lag_format_from(code: u8) -> LagFormat {
    // Estimated forms are the same unit plus 32.
    let code = if code > 32 { code - 32 } else { code };
    match code {
        LAG_PERCENT | LAG_ELAPSED_PERCENT => LagFormat::PercentOfPredecessor,
        _ if is_elapsed_format(code) => LagFormat::Elapsed,
        _ => LagFormat::Working,
    }
}

/// The `FieldID` Project gives a task custom field.
///
/// These are `pjTask...` values from Project's `PjField` enumeration, which is
/// `0x0B400000` plus a field index. The first few of each kind were in the
/// original task table, interleaved, and the later ones were added as one
/// contiguous block from Cost4 through Text30, which is why each kind's
/// numbers jump partway.
pub(crate) fn custom_field_id(slot: Slot) -> Option<u32> {
    const TASK: u32 = 0x0B40_0000;
    let n = slot.number as u32;
    if n == 0 || n > slot.kind.count() as u32 {
        return None;
    }
    let index = match slot.kind {
        CustomKind::Text if n <= 5 => 51 + 3 * (n - 1),
        CustomKind::Text if n <= 10 => 66 + (n - 6),
        CustomKind::Text => 317 + (n - 11),
        CustomKind::Start if n <= 5 => 52 + 3 * (n - 1),
        CustomKind::Start => 282 + 2 * (n - 6),
        CustomKind::Finish if n <= 5 => 53 + 3 * (n - 1),
        CustomKind::Finish => 283 + 2 * (n - 6),
        CustomKind::Number if n <= 5 => 87 + (n - 1),
        CustomKind::Number => 302 + (n - 6),
        CustomKind::Flag if n <= 10 => 72 + (n - 1),
        CustomKind::Flag => 292 + (n - 11),
        CustomKind::Date => 265 + (n - 1),
        CustomKind::Duration if n <= 3 => 103 + (n - 1),
        CustomKind::Duration => 275 + (n - 4),
        CustomKind::Cost if n <= 3 => 106 + (n - 1),
        CustomKind::Cost => 258 + (n - 4),
    };
    Some(TASK + index)
}

/// Every task custom field slot by its `FieldID`, for reading.
fn custom_slots_by_id() -> HashMap<u32, Slot> {
    CustomKind::ALL
        .iter()
        .flat_map(|&kind| (1..=kind.count()).map(move |n| Slot::new(kind, n)))
        .filter_map(|slot| custom_field_id(slot).map(|id| (id, slot)))
        .collect()
}

/// The `FieldID` Project gives a resource custom field.
///
/// The `pjResource...` values of `PjField`: `0x0C400000` plus the field's
/// index in Project's resource table. As with tasks, the first few of each
/// kind sit in the original table and the rest were added later as blocks,
/// and Flag10 sits just before Flag1 because it was added first.
pub(crate) fn resource_custom_field_id(slot: Slot) -> Option<u32> {
    const RESOURCE: u32 = 0x0C40_0000;
    let n = slot.number as u32;
    if n == 0 || n > slot.kind.count() as u32 {
        return None;
    }
    let index = match slot.kind {
        CustomKind::Text if n <= 2 => 8 + (n - 1),
        CustomKind::Text if n <= 5 => 30 + (n - 3),
        CustomKind::Text if n <= 10 => 97 + (n - 6),
        CustomKind::Text => 225 + (n - 11),
        CustomKind::Start if n <= 5 => 102 + (n - 1),
        CustomKind::Start => 220 + (n - 6),
        CustomKind::Finish if n <= 5 => 107 + (n - 1),
        CustomKind::Finish => 190 + (n - 6),
        CustomKind::Number if n <= 5 => 112 + (n - 1),
        CustomKind::Number => 205 + (n - 6),
        CustomKind::Flag if n == 10 => 126,
        CustomKind::Flag if n <= 9 => 127 + (n - 1),
        CustomKind::Flag => 195 + (n - 11),
        CustomKind::Date => 173 + (n - 1),
        CustomKind::Duration if n <= 3 => 117 + (n - 1),
        CustomKind::Duration => 183 + (n - 4),
        CustomKind::Cost if n <= 3 => 123 + (n - 1),
        CustomKind::Cost => 166 + (n - 4),
    };
    Some(RESOURCE + index)
}

/// Every resource custom field slot by its `FieldID`, for reading.
fn resource_slots_by_id() -> HashMap<u32, Slot> {
    CustomKind::ALL
        .iter()
        .flat_map(|&kind| (1..=kind.count()).map(move |n| Slot::new(kind, n)))
        .filter_map(|slot| resource_custom_field_id(slot).map(|id| (id, slot)))
        .collect()
}

/// Project's `WeekStartDay`: 0 is Sunday. The model counts from Monday.
pub(crate) fn week_start_code(monday_based: u8) -> u8 {
    (monday_based % 7 + 1) % 7
}

fn week_start_from(code: u8) -> u8 {
    (code % 7 + 6) % 7
}

/// A weekday mask in the model's numbering (bit 0 Monday) as Project's
/// `DaysOfWeek`, where 1 is Sunday, 2 Monday and so on to 64 for Saturday.
pub(crate) fn days_of_week_code(monday_mask: u8) -> u8 {
    (0..7u8)
        .filter(|day| monday_mask & (1 << day) != 0)
        .map(|day| 1u8 << ((day + 1) % 7))
        .fold(0, |mask, bit| mask | bit)
}

fn days_of_week_from(code: u8) -> u8 {
    (0..7u8)
        .filter(|bit| code & (1 << bit) != 0)
        .map(|bit| 1u8 << ((bit + 6) % 7))
        .fold(0, |mask, day| mask | day)
}

/// A weekday (0 Monday) as an exception's `MonthItem`, which counts 3 for
/// Sunday to 9 for Saturday after its "day", "weekday" and "weekend day".
pub(crate) fn month_item_code(weekday: u8) -> u8 {
    3 + (weekday % 7 + 1) % 7
}

fn month_item_from(code: u8) -> u8 {
    (code.clamp(3, 9) - 3 + 6) % 7
}

/// `MonthPosition`: 0 first to 3 fourth, 4 last.
pub(crate) fn month_position_code(week: WeekOfMonth) -> u8 {
    match week {
        WeekOfMonth::First => 0,
        WeekOfMonth::Second => 1,
        WeekOfMonth::Third => 2,
        WeekOfMonth::Fourth => 3,
        WeekOfMonth::Last => 4,
    }
}

fn month_position_from(code: u8) -> WeekOfMonth {
    match code {
        0 => WeekOfMonth::First,
        1 => WeekOfMonth::Second,
        2 => WeekOfMonth::Third,
        3 => WeekOfMonth::Fourth,
        _ => WeekOfMonth::Last,
    }
}

/// An exception's recurrence as Project's `Exception` elements state it.
///
/// `Type` is 1 daily, 2 yearly on a date, 3 yearly on a weekday of a month,
/// 4 monthly on a date, 5 monthly on a weekday of the month and 6 weekly.
/// `Month` counts January as 0. Everything a pattern does not use is absent.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExceptionCodes {
    pub kind: u8,
    pub period: Option<u16>,
    pub days_of_week: Option<u8>,
    pub month_item: Option<u8>,
    pub month_position: Option<u8>,
    pub month: Option<u8>,
    pub month_day: Option<u8>,
}

pub(crate) fn exception_codes(pattern: RecurrencePattern) -> ExceptionCodes {
    let none = ExceptionCodes::default();
    match pattern {
        // Project's exception has no "working days only" daily form. Every
        // working day is the same series as Monday to Friday every week, which
        // is how Project's own dialog would have to be set to get it.
        RecurrencePattern::Daily { every: 1, working_days_only: true } => ExceptionCodes {
            kind: 6,
            period: Some(1),
            days_of_week: Some(days_of_week_code(0b001_1111)),
            ..none
        },
        RecurrencePattern::Daily { every, .. } => ExceptionCodes { kind: 1, period: Some(every), ..none },
        RecurrencePattern::Weekly { every, weekdays } => ExceptionCodes {
            kind: 6,
            period: Some(every),
            days_of_week: Some(days_of_week_code(weekdays)),
            ..none
        },
        RecurrencePattern::MonthlyOnDay { every, day } => ExceptionCodes {
            kind: 4,
            period: Some(every),
            month_day: Some(day),
            ..none
        },
        RecurrencePattern::MonthlyOnWeekday { every, week, weekday } => ExceptionCodes {
            kind: 5,
            period: Some(every),
            month_item: Some(month_item_code(weekday)),
            month_position: Some(month_position_code(week)),
            ..none
        },
        RecurrencePattern::YearlyOnDate { month, day } => ExceptionCodes {
            kind: 2,
            month: Some(month.clamp(1, 12) - 1),
            month_day: Some(day),
            ..none
        },
        RecurrencePattern::YearlyOnWeekday { month, week, weekday } => ExceptionCodes {
            kind: 3,
            month_item: Some(month_item_code(weekday)),
            month_position: Some(month_position_code(week)),
            month: Some(month.clamp(1, 12) - 1),
            ..none
        },
    }
}

/// The pattern an `Exception` describes, or `None` for a plain run of days:
/// a daily exception every single day is how Project writes a holiday of
/// several days, which this model holds as one dated exception.
fn exception_pattern(codes: &ExceptionCodes) -> Option<RecurrencePattern> {
    let every = codes.period.unwrap_or(1).max(1);
    let month = codes.month.unwrap_or(0).min(11) + 1;
    let day = codes.month_day.unwrap_or(1).clamp(1, 31);
    let weekday = month_item_from(codes.month_item.unwrap_or(4));
    let week = month_position_from(codes.month_position.unwrap_or(0));
    match codes.kind {
        1 if every > 1 => Some(RecurrencePattern::Daily { every, working_days_only: false }),
        2 => Some(RecurrencePattern::YearlyOnDate { month, day }),
        3 => Some(RecurrencePattern::YearlyOnWeekday { month, week, weekday }),
        4 => Some(RecurrencePattern::MonthlyOnDay { every, day }),
        5 => Some(RecurrencePattern::MonthlyOnWeekday { every, week, weekday }),
        6 => Some(RecurrencePattern::Weekly {
            every,
            weekdays: days_of_week_from(codes.days_of_week.unwrap_or(0)),
        }),
        _ => None,
    }
}

/// The `FieldID` of task Outline Code `number`, 1 to 10. Each code is
/// followed by its hidden index field, hence the step of two.
pub(crate) fn outline_code_field_id(number: u8) -> u32 {
    0x0B40_0000 + 416 + 2 * (number.max(1) as u32 - 1)
}

/// Mask `Type` codes, shared by outline code masks and the WBS mask.
pub(crate) fn code_characters_code(characters: CodeCharacters) -> u8 {
    match characters {
        CodeCharacters::Numbers => 0,
        CodeCharacters::UppercaseLetters => 1,
        CodeCharacters::LowercaseLetters => 2,
        CodeCharacters::Characters => 3,
    }
}

fn code_characters_from(code: u8) -> CodeCharacters {
    match code {
        1 => CodeCharacters::UppercaseLetters,
        2 => CodeCharacters::LowercaseLetters,
        3 => CodeCharacters::Characters,
        _ => CodeCharacters::Numbers,
    }
}

/// A custom field value as this model keeps it, turned into what an
/// `<ExtendedAttribute>` carries: the value, and a `DurationFormat` for a
/// duration. `None` when the text does not read as the kind it claims to be,
/// because a value Project cannot parse makes it refuse the file.
pub(crate) fn custom_value_out(kind: CustomKind, text: &str) -> Option<(String, Option<u8>)> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let number = || {
        text.chars()
            .filter(|c| c.is_ascii_digit() || matches!(c, '.' | '-'))
            .collect::<String>()
            .parse::<f64>()
            .ok()
    };
    match kind {
        CustomKind::Text => Some((text.to_string(), None)),
        CustomKind::Number => number().map(|n| (format!("{n}"), None)),
        CustomKind::Flag => match text.to_ascii_lowercase().as_str() {
            "yes" | "true" | "1" => Some(("1".into(), None)),
            "no" | "false" | "0" => Some(("0".into(), None)),
            _ => None,
        },
        // Project keeps currency in a custom field as hundredths.
        CustomKind::Cost => number().map(|n| (format!("{}", (n * 100.0).round()), None)),
        CustomKind::Duration => crate::duration::parse_duration(text)
            .map(|(minutes, _)| (format!("PT{}H{}M0S", minutes / 60, minutes % 60), Some(LAG_DAYS))),
        CustomKind::Date | CustomKind::Start | CustomKind::Finish => parse_custom_date(text)
            .map(|at| (at.format("%Y-%m-%dT%H:%M:%S").to_string(), None)),
    }
}

/// The other direction: an `<ExtendedAttribute>` value as this model keeps a
/// custom field, the way someone would have typed it here.
fn custom_value_in(kind: CustomKind, value: &str) -> Option<String> {
    let value = value.trim();
    match kind {
        CustomKind::Text | CustomKind::Number => Some(value.to_string()),
        CustomKind::Flag => Some(if parse_bool(value) { "Yes" } else { "No" }.into()),
        CustomKind::Cost => value.parse::<f64>().ok().map(|n| format!("{}", n / 100.0)),
        CustomKind::Duration => parse_iso_duration(value).map(crate::duration::format_duration),
        CustomKind::Date | CustomKind::Start | CustomKind::Finish => {
            parse_datetime(value).map(|at| {
                if at.time() == NaiveTime::MIN {
                    at.format("%Y-%m-%d").to_string()
                } else {
                    at.format("%Y-%m-%d %H:%M").to_string()
                }
            })
        }
    }
}

/// A date typed into a custom field: with or without a time, with a space or
/// a `T` between them. A bare date is midnight, which is how it reads back.
fn parse_custom_date(text: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M")
        .ok()
        .or_else(|| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S").ok())
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .ok()
                .map(|d| d.and_time(NaiveTime::MIN))
        })
}

/// Project writes durations as an ISO 8601 period, for example `PT40H0M0S`.
pub(crate) fn parse_iso_duration(text: &str) -> Option<i64> {
    let text = text.trim();
    let rest = text.strip_prefix('P')?;
    let (date_part, time_part) = match rest.split_once('T') {
        Some((d, t)) => (d, t),
        None => (rest, ""),
    };

    let mut minutes = 0i64;
    let mut number = String::new();
    for c in date_part.chars() {
        if c.is_ascii_digit() || c == '.' {
            number.push(c);
        } else {
            let value: f64 = number.parse().unwrap_or(0.0);
            number.clear();
            // Calendar periods are read against an 8 hour working day.
            minutes += match c {
                'Y' => (value * 12.0 * 20.0 * MINUTES_PER_DAY as f64) as i64,
                'M' => (value * 20.0 * MINUTES_PER_DAY as f64) as i64,
                'W' => (value * 5.0 * MINUTES_PER_DAY as f64) as i64,
                'D' => (value * MINUTES_PER_DAY as f64) as i64,
                _ => 0,
            };
        }
    }

    number.clear();
    for c in time_part.chars() {
        if c.is_ascii_digit() || c == '.' {
            number.push(c);
        } else {
            let value: f64 = number.parse().unwrap_or(0.0);
            number.clear();
            minutes += match c {
                'H' => (value * 60.0) as i64,
                'M' => value as i64,
                'S' => (value / 60.0) as i64,
                _ => 0,
            };
        }
    }
    Some(minutes)
}

fn parse_datetime(text: &str) -> Option<NaiveDateTime> {
    let text = text.trim();
    NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S")
        .ok()
        .or_else(|| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M").ok())
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(8, 0, 0))
        })
}

/// The text an element collected, with the whitespace a pretty printer put
/// around it taken off. The trim happens once over the whole run rather than
/// per piece, because a name split at an entity has real spaces inside it.
fn take_text(buffer: &mut String) -> String {
    let trimmed = buffer.trim();
    if trimmed.len() == buffer.len() {
        return std::mem::take(buffer);
    }
    let value = trimmed.to_string();
    buffer.clear();
    value
}

/// Put back the character an `&...;` reference stood for.
///
/// A reference this does not know is written back as it was found rather than
/// dropped: losing a run of text silently is what this whole path is here to
/// stop, and a file carrying its own entity declarations is better read
/// slightly wrong than read short.
fn push_reference(buffer: &mut String, reference: &quick_xml::events::BytesRef<'_>) {
    if let Ok(Some(resolved)) = reference.resolve_char_ref() {
        buffer.push(resolved);
        return;
    }
    let name = reference.decode().unwrap_or_default();
    match name.as_ref() {
        "amp" => buffer.push('&'),
        "lt" => buffer.push('<'),
        "gt" => buffer.push('>'),
        "quot" => buffer.push('"'),
        "apos" => buffer.push('\''),
        other => {
            buffer.push('&');
            buffer.push_str(other);
            buffer.push(';');
        }
    }
}

fn parse_bool(text: &str) -> bool {
    matches!(text.trim(), "1" | "true" | "True")
}

/// Project writes a shift boundary as `08:00:00`, sometimes with a date on the
/// front when the same element is reused for a datetime.
fn parse_time(text: &str) -> Option<NaiveTime> {
    let text = text.trim();
    let clock = text.rsplit('T').next().unwrap_or(text);
    NaiveTime::parse_from_str(clock, "%H:%M:%S")
        .ok()
        .or_else(|| NaiveTime::parse_from_str(clock, "%H:%M").ok())
}

/// MSPDI numbers weekdays from Sunday; `WorkCalendar` counts from Monday.
///
/// `DayType` 0 is not a weekday at all: it marks the older way of writing an
/// exception, as a `<WeekDay>` carrying a `<TimePeriod>`.
fn weekday_slot(day_type: u8) -> Option<usize> {
    (1..=7).contains(&day_type).then(|| (day_type as usize + 5) % 7)
}

/// A day's shifts as the file gave them, falling back to the Standard day when
/// it said the day is working but not which hours.
fn shifts_from(working: bool, times: &[Shift]) -> DayShifts {
    if !working {
        return DayShifts::nonworking();
    }
    if times.is_empty() {
        return DayShifts::standard();
    }
    DayShifts {
        shifts: times.to_vec(),
    }
}

/// Turn the file's calendars into real ones, keyed by UID.
///
/// Inheritance is resolved here: a derived calendar lists only the weekdays it
/// changes, so anything it left unstated is taken from its base, and from that
/// base's base if it too said nothing. The walk is depth limited because a file
/// can name a base that names it back, and that must not hang an import.
fn resolve_calendars(raws: &[RawCalendar]) -> HashMap<u32, WorkCalendar> {
    const MAX_INHERITANCE: usize = 8;
    let by_uid: HashMap<u32, &RawCalendar> = raws.iter().map(|cal| (cal.uid, cal)).collect();

    let mut resolved = HashMap::new();
    for raw in raws {
        let mut week: Vec<DayShifts> = Vec::with_capacity(7);
        for slot in 0..7 {
            let mut found = None;
            let mut current = Some(raw);
            let mut seen = Vec::new();
            for _ in 0..MAX_INHERITANCE {
                let Some(cal) = current else { break };
                if seen.contains(&cal.uid) {
                    break;
                }
                seen.push(cal.uid);
                if let Some(shifts) = cal.week[slot].clone() {
                    found = Some(shifts);
                    break;
                }
                current = cal.base_uid.and_then(|uid| by_uid.get(&uid).copied());
            }
            // A calendar that says nothing at all about a day, and has no base
            // that does, gets the Standard week's answer for it. Treating
            // silence as non-working would turn a file that simply left the
            // defaults out into a plan nobody can work in.
            week.push(found.unwrap_or_else(|| {
                if slot < 5 {
                    DayShifts::standard()
                } else {
                    DayShifts::nonworking()
                }
            }));
        }

        // A work week names only the days it changes; the rest keep the
        // calendar's own hours, which is what Project's Work Weeks tab shows
        // for a day left at "use Project default times".
        let work_weeks = raw
            .work_weeks
            .iter()
            .filter_map(|raw_week| {
                let from = raw_week.from?;
                Some(WorkWeek {
                    name: raw_week.name.clone(),
                    from,
                    to: raw_week.to.unwrap_or(from),
                    week: (0..7)
                        .map(|slot| raw_week.week[slot].clone().unwrap_or_else(|| week[slot].clone()))
                        .collect(),
                })
            })
            .collect();

        resolved.insert(
            raw.uid,
            WorkCalendar {
                name: if raw.name.trim().is_empty() {
                    format!("Calendar {}", raw.uid)
                } else {
                    raw.name.clone()
                },
                week,
                exceptions: raw.exceptions.clone(),
                work_weeks,
            },
        );
    }
    resolved
}

// ------------------------------------------------------------------ parser

/// Parse an MSPDI document into a plan.
pub fn from_xml(text: &str) -> Result<Project, ImportError> {
    let mut reader = Reader::from_str(text);
    // Deliberately not trimming each text event. The parser breaks a run of
    // text at every entity, and trimming the pieces would eat the spaces
    // either side of an `&` in a task name. The whitespace a pretty printer
    // leaves between elements is taken off once, in `take_text`, where the
    // whole run is back in one piece.
    reader.config_mut().trim_text(false);

    let mut seen_project = false;
    let mut project_name = String::new();
    let mut project_start: Option<NaiveDateTime> = None;
    let mut project_finish: Option<NaiveDateTime> = None;
    let mut status_date: Option<NaiveDateTime> = None;
    let mut current_date: Option<NaiveDateTime> = None;
    let mut schedule_from_start = true;
    let mut move_remaining_forward = false;
    // One `<TimephasedData>` row: type, start, finish and value.
    let mut phase: (u8, Option<NaiveDateTime>, Option<NaiveDateTime>, i64) = (0, None, None, 0);
    let mut critical_slack_days: i64 = 0;
    let mut author = String::new();
    let mut company = String::new();
    let mut currency = String::new();
    let mut subject = String::new();
    let mut category = String::new();
    let mut manager = String::new();
    // MSPDI leaves out an option at its default, and a file that says nothing
    // has to read as this model's defaults, which are what the engine does.
    let mut options = ProjectOptions::default();

    let mut tasks: Vec<RawTask> = Vec::new();
    let mut resources: Vec<RawResource> = Vec::new();
    let mut assignments: Vec<RawAssignment> = Vec::new();
    let mut field_definitions: Vec<RawFieldDefinition> = Vec::new();
    let mut outline_codes: Vec<RawOutlineCode> = Vec::new();
    let mut wbs_mask = WbsMask::default();
    let mut calendars: Vec<RawCalendar> = Vec::new();
    let mut project_calendar_uid: Option<u32> = None;

    // Where the parser currently is. MSPDI nests shallowly, so a small stack of
    // element names is enough to tell a Task's <Name> from a Resource's.
    let mut path: Vec<String> = Vec::new();
    let mut text_buffer = String::new();

    // Scratch rows for whichever element is open.
    let mut task = RawTask::default();
    let mut baseline = RawBaseline::default();
    let mut resource = RawResource::default();
    let mut predecessor: (u32, u8, i64, u8) = (0, 1, 0, 7);
    let mut assignment = RawAssignment::default();
    // `<ExtendedAttribute>` is both a definition at project level and a value
    // on a task, and the two share FieldID, so one scratch serves both.
    let mut extended = RawFieldDefinition::default();
    let mut extended_value = String::new();
    let mut code_value = RawCodeValue::default();
    let mut outline_code = RawOutlineCode::default();
    let mut mask = CodeMaskLevel::default();
    let mut rate = RawRate::default();
    let mut period = AvailabilityPeriod { from: None, to: None, units: 1.0 };
    let mut exception_name = String::new();
    let mut exception_working = true;
    let mut exception_codes = ExceptionCodes::default();
    let mut entered_by_occurrences = false;
    let mut occurrences: u32 = 1;
    let mut work_week = RawWorkWeek::default();
    let mut calendar = RawCalendar::default();
    let mut day_type: u8 = 0;
    let mut day_working = false;
    // `<TimePeriod>` and `<WorkingTimes>` appear inside both a `<WeekDay>` and
    // an `<Exception>`, and neither ever nests, so one set of scratch values
    // serves both: whichever element closes first consumes them.
    let mut period_from: Option<chrono::NaiveDate> = None;
    let mut period_to: Option<chrono::NaiveDate> = None;
    let mut times: Vec<Shift> = Vec::new();
    let mut time_from: Option<NaiveTime> = None;
    let mut time_to: Option<NaiveTime> = None;

    loop {
        match reader.read_event() {
            Err(e) => return Err(ImportError::Xml(e.to_string())),
            Ok(Event::Eof) => break,

            Ok(Event::Start(element)) => {
                let name = String::from_utf8_lossy(element.local_name().as_ref()).to_string();
                match name.as_str() {
                    "Project" => seen_project = true,
                    "Task" if path.last().map(String::as_str) == Some("Tasks") => {
                        // MSPDI omits fields that hold their default, so a
                        // fresh row starts at Project's defaults, not zero.
                        task = RawTask {
                            active: true,
                            priority: crate::parity::DEFAULT_PRIORITY,
                            fixed_cost_accrual: accrue_code(AccrueAt::Prorated),
                            duration_format: LAG_DAYS,
                            ..RawTask::default()
                        };
                    }
                    "Resource" if path.last().map(String::as_str) == Some("Resources") => {
                        resource = RawResource {
                            max_units: 1.0,
                            ..RawResource::default()
                        };
                    }
                    "PredecessorLink" => predecessor = (0, 1, 0, 7),
                    "Baseline" => baseline = RawBaseline::default(),
                    "Assignment" => {
                        assignment = RawAssignment {
                            units: 1.0,
                            ..RawAssignment::default()
                        }
                    }
                    "ExtendedAttribute" => {
                        extended = RawFieldDefinition::default();
                        extended_value.clear();
                    }
                    "Value" if matches!(path.last().map(String::as_str), Some("ValueList" | "Values")) => {
                        code_value = RawCodeValue::default();
                    }
                    "OutlineCode" if path.last().map(String::as_str) == Some("OutlineCodes") => {
                        outline_code = RawOutlineCode::default();
                    }
                    "Mask" | "WBSMask" => mask = CodeMaskLevel::default(),
                    "Rate" => rate = RawRate::default(),
                    "AvailabilityPeriod" => {
                        period = AvailabilityPeriod { from: None, to: None, units: 1.0 }
                    }
                    "Calendar" if path.last().map(String::as_str) == Some("Calendars") => {
                        calendar = RawCalendar::default();
                    }
                    "WeekDay" => {
                        day_type = 0;
                        day_working = false;
                        times.clear();
                    }
                    "Exception" => {
                        exception_name = String::from("Holiday");
                        exception_working = true;
                        exception_codes = ExceptionCodes::default();
                        entered_by_occurrences = false;
                        occurrences = 1;
                        times.clear();
                    }
                    "WorkWeek" => {
                        work_week = RawWorkWeek::default();
                        period_from = None;
                        period_to = None;
                    }
                    "TimePeriod" => {
                        period_from = None;
                        period_to = None;
                    }
                    "WorkingTimes" => times.clear(),
                    "TimephasedData" => phase = (0, None, None, 0),
                    "WorkingTime" => {
                        time_from = None;
                        time_to = None;
                    }
                    _ => {}
                }
                path.push(name);
                text_buffer.clear();
            }

            // An element's text arrives in pieces rather than in one event:
            // the parser breaks the run at every `&...;`, so a task named
            // "R&D" comes through as "R", a reference, then "D". Appending
            // rather than replacing is what keeps the first two.
            Ok(Event::Text(bytes)) => {
                if let Ok(chunk) = bytes.decode() {
                    text_buffer.push_str(&chunk);
                }
            }
            Ok(Event::CData(bytes)) => {
                if let Ok(chunk) = bytes.decode() {
                    text_buffer.push_str(&chunk);
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                push_reference(&mut text_buffer, &reference);
            }

            Ok(Event::End(element)) => {
                let name = String::from_utf8_lossy(element.local_name().as_ref()).to_string();
                let value = take_text(&mut text_buffer);
                path.pop();
                let parent = path.last().map(String::as_str).unwrap_or("");

                match (parent, name.as_str()) {
                    // ---- project header ---------------------------------
                    ("Project", "Name") | ("Project", "Title") => {
                        if project_name.is_empty() {
                            project_name = value;
                        }
                    }
                    ("Project", "StartDate") => project_start = parse_datetime(&value),
                    ("Project", "FinishDate") => project_finish = parse_datetime(&value),
                    ("Project", "StatusDate") => status_date = parse_datetime(&value),
                    ("Project", "CurrentDate") => current_date = parse_datetime(&value),
                    ("Project", "ScheduleFromStart") => schedule_from_start = parse_bool(&value),
                    ("Project", "MoveRemainingStartsForward") => {
                        move_remaining_forward = parse_bool(&value)
                    }
                    ("Task", "DurationFormat") => {
                        task.duration_format = value.trim().parse().unwrap_or(LAG_DAYS)
                    }
                    ("Task", "Stop") => task.stop = parse_datetime(&value),
                    ("Task", "Resume") => task.resume = parse_datetime(&value),
                    ("TimephasedData", "Type") => phase.0 = value.trim().parse().unwrap_or(0),
                    ("TimephasedData", "Start") => phase.1 = parse_datetime(&value),
                    ("TimephasedData", "Finish") => phase.2 = parse_datetime(&value),
                    ("TimephasedData", "Value") => phase.3 = parse_iso_duration(&value).unwrap_or(0),
                    // Types 1 and 2 are an assignment's remaining and actual
                    // work, which between them cover the whole span.
                    ("Assignment", "TimephasedData") => {
                        if let (1 | 2, Some(start), Some(finish), minutes) = phase {
                            assignment.timephased.push((start, finish, minutes));
                        }
                    }
                    ("Project", "CriticalSlackLimit") => {
                        critical_slack_days = value.trim().parse().unwrap_or(0)
                    }
                    ("Project", "CalendarUID") => {
                        project_calendar_uid = value.trim().parse().ok()
                    }
                    ("Project", "Author") => author = value,
                    ("Project", "Company") => company = value,
                    ("Project", "CurrencySymbol") => currency = value,
                    ("Project", "Subject") => subject = value,
                    ("Project", "Category") => category = value,
                    ("Project", "Manager") => manager = value,
                    ("Project", "FYStartDate") => {
                        if let Ok(month) = value.trim().parse::<u8>() {
                            options.fiscal_year_starts = month.clamp(1, 12);
                        }
                    }
                    ("Project", "FiscalYearStart") => {
                        options.fiscal_year_uses_starting_year = parse_bool(&value)
                    }
                    ("Project", "WeekStartDay") => {
                        if let Ok(code) = value.trim().parse::<u8>() {
                            options.week_starts_on = week_start_from(code);
                        }
                    }
                    ("Project", "DefaultStartTime") => {
                        if let Some(at) = parse_time(&value) {
                            options.default_start_time = at;
                        }
                    }
                    ("Project", "DefaultFinishTime") => {
                        if let Some(at) = parse_time(&value) {
                            options.default_end_time = at;
                        }
                    }
                    ("Project", "MinutesPerDay") => {
                        if let Some(minutes) = value.trim().parse::<i64>().ok().filter(|m| *m > 0) {
                            options.minutes_per_day = minutes;
                        }
                    }
                    ("Project", "MinutesPerWeek") => {
                        if let Some(minutes) = value.trim().parse::<i64>().ok().filter(|m| *m > 0) {
                            options.minutes_per_week = minutes;
                        }
                    }
                    ("Project", "DaysPerMonth") => {
                        if let Some(days) = value.trim().parse::<u8>().ok().filter(|d| *d > 0) {
                            options.days_per_month = days;
                        }
                    }
                    ("Project", "DefaultTaskType") => {
                        options.default_task_type = task_type_from(value.trim().parse().unwrap_or(0))
                    }
                    ("Project", "DefaultFixedCostAccrual") => {
                        options.default_fixed_cost_accrual = accrue_from(value.trim().parse().unwrap_or(3))
                    }
                    ("Project", "DefaultStandardRate") => {
                        options.default_standard_rate = value.trim().parse().unwrap_or(0.0)
                    }
                    ("Project", "DefaultOvertimeRate") => {
                        options.default_overtime_rate = value.trim().parse().unwrap_or(0.0)
                    }
                    // Editable actual costs is the other side of "actual costs
                    // are always calculated by Project".
                    ("Project", "EditableActualCosts") => {
                        options.actual_costs_calculated = !parse_bool(&value)
                    }
                    ("Project", "HonorConstraints") => options.honor_constraints = parse_bool(&value),
                    ("Project", "EarnedValueMethod") | ("Project", "DefaultTaskEVMethod") => {
                        options.default_earned_value_method = if value.trim() == "1" {
                            EarnedValueMethod::PhysicalPercentComplete
                        } else {
                            EarnedValueMethod::PercentComplete
                        }
                    }
                    ("Project", "MultipleCriticalPaths") => {
                        options.multiple_critical_paths = parse_bool(&value)
                    }
                    ("Project", "NewTasksEffortDriven") => {
                        options.new_tasks_effort_driven = parse_bool(&value)
                    }
                    ("Project", "SplitsInProgressTasks") => {
                        options.split_in_progress = parse_bool(&value)
                    }
                    ("Project", "MoveCompletedEndsBack") => {
                        options.move_completed_back = parse_bool(&value)
                    }
                    ("Project", "MoveRemainingStartsBack") => {
                        options.and_move_remaining_back = parse_bool(&value)
                    }
                    ("Project", "MoveCompletedEndsForward") => {
                        options.and_move_completed_forward = parse_bool(&value)
                    }
                    ("Project", "BaselineForEarnedValue") => {
                        options.earned_value_baseline =
                            value.trim().parse::<u8>().unwrap_or(0).min(BASELINE_COUNT as u8 - 1)
                    }
                    ("Project", "Autolink") => options.autolink = parse_bool(&value),

                    // ---- tasks ------------------------------------------
                    ("Task", "UID") => task.uid = value.trim().parse().unwrap_or(0),
                    ("Task", "Name") => task.name = value,
                    ("Task", "OutlineLevel") => {
                        // MSPDI counts from one, this model counts from zero.
                        let level: u16 = value.trim().parse().unwrap_or(1);
                        task.outline_level = level.saturating_sub(1);
                    }
                    ("Task", "Duration") => {
                        task.duration_minutes = parse_iso_duration(&value).unwrap_or(0)
                    }
                    ("Task", "Start") => task.start = parse_datetime(&value),
                    ("Task", "Finish") => task.finish = parse_datetime(&value),
                    ("Task", "PercentComplete") => {
                        task.percent_complete = value.trim().parse::<u8>().unwrap_or(0).min(100)
                    }
                    ("Task", "Milestone") => task.milestone = parse_bool(&value),
                    ("Task", "Summary") => task.summary = parse_bool(&value),
                    ("Task", "Manual") => task.manual = parse_bool(&value),
                    ("Task", "Active") => task.active = parse_bool(&value),
                    ("Task", "Estimated") => task.estimated = parse_bool(&value),
                    ("Task", "CalendarUID") => task.calendar_uid = value.trim().parse().ok(),
                    ("Task", "IgnoreResourceCalendar") => {
                        task.ignore_resource_calendars = parse_bool(&value)
                    }
                    ("Task", "ActualStart") => task.actual_start = parse_datetime(&value),
                    ("Task", "ActualFinish") => task.actual_finish = parse_datetime(&value),
                    ("Task", "ActualWork") => {
                        task.actual_work_minutes = parse_iso_duration(&value).unwrap_or(0)
                    }
                    ("Task", "ActualCost") => task.actual_cost = value.trim().parse().unwrap_or(0.0),
                    ("Task", "RemainingWork") => {
                        task.remaining_work_minutes = parse_iso_duration(&value).unwrap_or(0)
                    }
                    ("Task", "PhysicalPercentComplete") => {
                        task.physical_percent_complete =
                            value.trim().parse::<u8>().ok().map(|p| p.min(100))
                    }
                    ("Task", "EarnedValueMethod") => {
                        task.earned_value_method = value.trim().parse().unwrap_or(0)
                    }
                    ("Task", "Notes") => task.notes = value,
                    ("Task", "CreateDate") => task.created = parse_datetime(&value),
                    ("Task", "Contact") => task.contact = value,
                    ("Task", "Hyperlink") => task.hyperlink.text = value,
                    ("Task", "HyperlinkAddress") => task.hyperlink.address = value,
                    ("Task", "HyperlinkSubAddress") => task.hyperlink.sub_address = value,
                    ("Task", "HideBar") => task.hide_bar = parse_bool(&value),
                    ("Task", "Rollup") => task.rollup = parse_bool(&value),
                    ("Task", "DisplayOnTimeline") => task.on_timeline = parse_bool(&value),
                    ("Task", "FixedCost") => task.fixed_cost = value.trim().parse().unwrap_or(0.0),
                    ("Task", "FixedCostAccrual") => {
                        task.fixed_cost_accrual = value.trim().parse().unwrap_or(3)
                    }
                    ("Assignment", "BudgetCost") => {
                        assignment.budget_cost = value.trim().parse().unwrap_or(0.0)
                    }
                    ("Assignment", "BudgetWork") => {
                        assignment.budget_work_minutes = parse_iso_duration(&value).unwrap_or(0)
                    }
                    ("Task", "ConstraintType") => {
                        task.constraint_type = value.trim().parse().unwrap_or(0)
                    }
                    ("Task", "ConstraintDate") => task.constraint_date = parse_datetime(&value),
                    ("Task", "Deadline") => task.deadline = parse_datetime(&value),
                    ("Task", "LevelingDelay") => {
                        task.leveling_delay = value.trim().parse().unwrap_or(0)
                    }
                    ("Task", "LevelingDelayFormat") => {
                        task.leveling_delay_format = value.trim().parse().unwrap_or(LAG_ELAPSED_DAYS)
                    }
                    ("Assignment", "LevelingDelay") => {
                        assignment.leveling_delay = value.trim().parse().unwrap_or(0)
                    }
                    ("Assignment", "LevelingDelayFormat") => {
                        assignment.leveling_delay_format =
                            value.trim().parse().unwrap_or(LAG_ELAPSED_DAYS)
                    }
                    ("Baseline", "Number") => baseline.number = value.trim().parse().unwrap_or(0),
                    ("Baseline", "Start") => baseline.start = parse_datetime(&value),
                    ("Baseline", "Finish") => baseline.finish = parse_datetime(&value),
                    ("Baseline", "Duration") => {
                        baseline.duration_minutes = parse_iso_duration(&value).unwrap_or(0)
                    }
                    ("Baseline", "Work") => {
                        baseline.work_minutes = parse_iso_duration(&value).unwrap_or(0)
                    }
                    ("Baseline", "Cost") => baseline.cost = value.trim().parse().unwrap_or(0.0),
                    ("Task", "Baseline") => {
                        // Number 0 is plain Baseline, 1 to 10 are Baseline1
                        // to Baseline10. A baseline without both dates is one
                        // Project never finished saving and is left out.
                        let raw = std::mem::take(&mut baseline);
                        if let (Some(slot), Some(start), Some(finish)) =
                            (task.baselines.get_mut(raw.number as usize), raw.start, raw.finish)
                        {
                            *slot = Some(Baseline {
                                start,
                                finish,
                                duration_minutes: raw.duration_minutes,
                                work_minutes: raw.work_minutes,
                                cost: raw.cost,
                            });
                        }
                    }
                    ("Task", "Type") => task.task_type = value.trim().parse().unwrap_or(0),
                    ("Task", "WBS") => task.wbs = value,
                    // A task's or resource's outline code value names its
                    // code by FieldID, as a definition does, and its value by
                    // ValueID in that code's table. The definition scratch is
                    // borrowed for the FieldID and emptied again here.
                    ("OutlineCode", "ValueID") => code_value.id = value.trim().parse().unwrap_or(0),
                    ("Task", "OutlineCode") => {
                        let field = std::mem::take(&mut outline_code).field_id;
                        task.outline_values.push((field, std::mem::take(&mut code_value).id));
                    }
                    ("Resource", "OutlineCode") => {
                        let field = std::mem::take(&mut outline_code).field_id;
                        resource.outline_values.push((field, std::mem::take(&mut code_value).id));
                    }
                    ("Task", "EffortDriven") => task.effort_driven = parse_bool(&value),
                    ("Task", "Priority") => {
                        task.priority = value
                            .trim()
                            .parse::<u16>()
                            .map(|p| p.min(MAX_PRIORITY))
                            .unwrap_or(crate::parity::DEFAULT_PRIORITY)
                    }
                    ("Task", "ExtendedAttribute") => task
                        .extended
                        .push((extended.field_id, std::mem::take(&mut extended_value))),

                    // ---- custom field definitions -----------------------
                    ("ExtendedAttribute", "FieldID") => {
                        extended.field_id = value.trim().parse().unwrap_or(0)
                    }
                    ("ExtendedAttribute", "Value") => extended_value = value,
                    ("ExtendedAttribute", "Alias") => extended.alias = value,
                    ("ExtendedAttribute", "Formula") => extended.formula = value,
                    ("ExtendedAttribute", "RestrictValues") => {
                        extended.restrict_values = parse_bool(&value)
                    }
                    ("Value", "Value") => code_value.value = value,
                    ("Value", "Description") => code_value.description = value,
                    ("Value", "ValueID") | ("Value", "ID") => {
                        code_value.id = value.trim().parse().unwrap_or(0)
                    }
                    ("Value", "ParentValueID") => {
                        code_value.parent = value.trim().parse().unwrap_or(0)
                    }
                    ("ValueList", "Value") => {
                        let raw = std::mem::take(&mut code_value);
                        extended.values.push(LookupValue {
                            value: raw.value,
                            description: raw.description,
                        });
                    }
                    ("ExtendedAttributes", "ExtendedAttribute") => {
                        field_definitions.push(std::mem::take(&mut extended))
                    }

                    // ---- outline codes and the WBS mask -----------------
                    ("OutlineCode", "FieldID") => {
                        outline_code.field_id = value.trim().parse().unwrap_or(0)
                    }
                    ("OutlineCode", "FieldName") => outline_code.field_name = value,
                    ("OutlineCode", "Alias") => outline_code.alias = value,
                    ("OutlineCode", "LeafOnly") => outline_code.leaf_only = parse_bool(&value),
                    ("OutlineCode", "OnlyTableValuesAllowed") => {
                        outline_code.only_table_values = parse_bool(&value)
                    }
                    ("Values", "Value") => outline_code.values.push(std::mem::take(&mut code_value)),
                    ("Mask", "Type") | ("WBSMask", "Type") => {
                        mask.characters = code_characters_from(value.trim().parse().unwrap_or(0))
                    }
                    // Project writes "*" for any length, which this reads as
                    // the zero that means the same here.
                    ("Mask", "Length") | ("WBSMask", "Length") => {
                        mask.length = value.trim().parse().unwrap_or(0)
                    }
                    ("Mask", "Separator") | ("WBSMask", "Separator") => mask.separator = value,
                    ("Masks", "Mask") => outline_code.masks.push(std::mem::take(&mut mask)),
                    ("OutlineCodes", "OutlineCode") => {
                        outline_codes.push(std::mem::take(&mut outline_code))
                    }
                    ("WBSMasks", "Prefix") => wbs_mask.prefix = value,
                    ("WBSMasks", "WBSMask") => wbs_mask.levels.push(std::mem::take(&mut mask)),
                    ("Tasks", "Task") => tasks.push(std::mem::take(&mut task)),

                    // ---- links ------------------------------------------
                    ("PredecessorLink", "PredecessorUID") => {
                        predecessor.0 = value.trim().parse().unwrap_or(0)
                    }
                    ("PredecessorLink", "Type") => predecessor.1 = value.trim().parse().unwrap_or(1),
                    ("PredecessorLink", "LinkLag") => {
                        predecessor.2 = value.trim().parse().unwrap_or(0)
                    }
                    ("PredecessorLink", "LagFormat") => {
                        predecessor.3 = value.trim().parse().unwrap_or(7)
                    }
                    ("Task", "PredecessorLink") => task.predecessors.push(predecessor),

                    // ---- resources --------------------------------------
                    ("Resource", "UID") => resource.uid = value.trim().parse().unwrap_or(0),
                    ("Resource", "CalendarUID") => {
                        resource.calendar_uid = value.trim().parse().ok()
                    }
                    ("Resource", "Name") => resource.name = value,
                    ("Resource", "Initials") => resource.initials = value,
                    ("Resource", "Group") => resource.group = value,
                    ("Resource", "Type") => resource.kind = value.trim().parse().unwrap_or(1),
                    ("Resource", "IsCostResource") => resource.is_cost = parse_bool(&value),
                    ("Resource", "Notes") => resource.notes = value,
                    ("Resource", "EmailAddress") => resource.email = value,
                    ("Resource", "Code") => resource.code = value,
                    ("Resource", "MaxUnits") => {
                        resource.max_units = value.trim().parse().unwrap_or(1.0)
                    }
                    ("Resource", "StandardRate") => {
                        resource.standard_rate = value.trim().parse().unwrap_or(0.0)
                    }
                    ("Resource", "OvertimeRate") => {
                        resource.overtime_rate = value.trim().parse().unwrap_or(0.0)
                    }
                    ("Resource", "CostPerUse") => {
                        resource.cost_per_use = value.trim().parse().unwrap_or(0.0)
                    }
                    ("Resource", "AccrueAt") => resource.accrue_at = value.trim().parse().unwrap_or(3),
                    ("Resource", "IsBudget") => resource.budget = parse_bool(&value),
                    ("Resource", "MaterialLabel") => resource.material_label = value,
                    ("Resource", "IsGeneric") => resource.generic = parse_bool(&value),
                    ("Resource", "IsInactive") => resource.inactive = parse_bool(&value),
                    ("Resource", "BookingType") => resource.booking = value.trim().parse().unwrap_or(0),
                    ("Resource", "Hyperlink") => resource.hyperlink.text = value,
                    ("Resource", "HyperlinkAddress") => resource.hyperlink.address = value,
                    ("Resource", "HyperlinkSubAddress") => resource.hyperlink.sub_address = value,
                    ("Resource", "ExtendedAttribute") => resource
                        .extended
                        .push((extended.field_id, std::mem::take(&mut extended_value))),
                    ("Rate", "RatesFrom") => rate.from = parse_datetime(&value),
                    ("Rate", "RateTable") => rate.table = value.trim().parse().unwrap_or(0),
                    ("Rate", "StandardRate") => rate.standard_rate = value.trim().parse().unwrap_or(0.0),
                    ("Rate", "OvertimeRate") => rate.overtime_rate = value.trim().parse().unwrap_or(0.0),
                    ("Rate", "CostPerUse") => rate.cost_per_use = value.trim().parse().unwrap_or(0.0),
                    ("Rates", "Rate") => resource.rates.push(rate),
                    ("AvailabilityPeriod", "AvailableFrom") => {
                        period.from = parse_datetime(&value).filter(|at| !is_edge_of_time(*at))
                    }
                    ("AvailabilityPeriod", "AvailableTo") => {
                        period.to = parse_datetime(&value).filter(|at| !is_edge_of_time(*at))
                    }
                    ("AvailabilityPeriod", "AvailableUnits") => {
                        period.units = value.trim().parse().unwrap_or(1.0)
                    }
                    ("AvailabilityPeriods", "AvailabilityPeriod") => {
                        // Project writes an undated period covering all time
                        // for every resource. It says no more than MaxUnits
                        // already does, so only a dated one is kept.
                        if period.from.is_some() || period.to.is_some() {
                            resource.availability.push(period);
                        }
                    }
                    ("Resources", "Resource") => resources.push(std::mem::take(&mut resource)),

                    // ---- assignments ------------------------------------
                    ("Assignment", "TaskUID") => {
                        assignment.task_uid = value.trim().parse().unwrap_or(0)
                    }
                    ("Assignment", "ResourceUID") => {
                        assignment.resource_uid = value.trim().parse().unwrap_or(0)
                    }
                    ("Assignment", "Units") => {
                        assignment.units = value.trim().parse().unwrap_or(1.0)
                    }
                    ("Assignment", "Work") => assignment.work_minutes = parse_iso_duration(&value),
                    ("Assignment", "CostRateTable") => {
                        assignment.rate_table = value.trim().parse().unwrap_or(0)
                    }
                    ("Assignment", "WorkContour") => {
                        assignment.contour = value.trim().parse().unwrap_or(0)
                    }
                    ("Assignment", "OvertimeWork") => {
                        assignment.overtime_work_minutes = parse_iso_duration(&value).unwrap_or(0)
                    }
                    ("Assignment", "ActualWork") => {
                        assignment.actual_work_minutes = parse_iso_duration(&value).unwrap_or(0)
                    }
                    ("Assignment", "ActualCost") => {
                        assignment.actual_cost = value.trim().parse().unwrap_or(0.0)
                    }
                    ("Assignment", "Delay") => assignment.delay = value.trim().parse().unwrap_or(0),
                    ("Assignment", "Notes") => assignment.notes = value,
                    ("Assignments", "Assignment") => {
                        assignments.push(std::mem::take(&mut assignment))
                    }

                    // ---- calendars --------------------------------------
                    ("Calendar", "UID") => calendar.uid = value.trim().parse().unwrap_or(0),
                    ("Calendar", "Name") => calendar.name = value,
                    ("Calendar", "BaseCalendarUID") => {
                        // Project writes -1 for "this is a base calendar".
                        calendar.base_uid = value.trim().parse::<i64>().ok().and_then(|uid| {
                            (uid > 0).then_some(uid as u32)
                        })
                    }
                    ("Calendars", "Calendar") => {
                        calendars.push(std::mem::take(&mut calendar))
                    }

                    // ---- the working week -------------------------------
                    ("WeekDay", "DayType") => day_type = value.trim().parse().unwrap_or(0),
                    ("WeekDay", "DayWorking") => day_working = parse_bool(&value),
                    ("WorkingTime", "FromTime") => time_from = parse_time(&value),
                    ("WorkingTime", "ToTime") => time_to = parse_time(&value),
                    ("WorkingTimes", "WorkingTime") => {
                        if let (Some(from), Some(to)) = (time_from, time_to)
                            && to > from
                        {
                            times.push(Shift { start: from, end: to });
                        }
                    }
                    // A work week's days are its own, not the calendar's.
                    ("WeekDays", "WeekDay") if path.iter().any(|p| p == "WorkWeek") => {
                        if let Some(slot) = weekday_slot(day_type) {
                            work_week.week[slot] = Some(shifts_from(day_working, &times));
                        }
                    }
                    ("WorkWeek", "Name") => work_week.name = value,
                    ("WorkWeeks", "WorkWeek") => {
                        work_week.from = period_from;
                        work_week.to = period_to;
                        calendar.work_weeks.push(std::mem::take(&mut work_week));
                    }
                    ("WeekDays", "WeekDay") => {
                        if let Some(slot) = weekday_slot(day_type) {
                            calendar.week[slot] = Some(shifts_from(day_working, &times));
                        } else if let Some(from) = period_from {
                            // DayType 0 is the older way of writing an
                            // exception: a weekday entry carrying a date range.
                            calendar.exceptions.push(CalendarException {
                                name: "Exception".into(),
                                from,
                                to: period_to.unwrap_or(from),
                                shifts: shifts_from(day_working, &times),
                                recurrence: None,
                            });
                        }
                    }

                    // ---- calendar exceptions ----------------------------
                    ("Exception", "Name") => exception_name = value,
                    ("Exception", "DayWorking") => exception_working = parse_bool(&value),
                    ("Exception", "EnteredByOccurrences") => {
                        entered_by_occurrences = parse_bool(&value)
                    }
                    ("Exception", "Occurrences") => occurrences = value.trim().parse().unwrap_or(1),
                    ("Exception", "Type") => exception_codes.kind = value.trim().parse().unwrap_or(1),
                    ("Exception", "Period") => exception_codes.period = value.trim().parse().ok(),
                    ("Exception", "DaysOfWeek") => {
                        exception_codes.days_of_week = value.trim().parse().ok()
                    }
                    ("Exception", "MonthItem") => exception_codes.month_item = value.trim().parse().ok(),
                    ("Exception", "MonthPosition") => {
                        exception_codes.month_position = value.trim().parse().ok()
                    }
                    ("Exception", "Month") => exception_codes.month = value.trim().parse().ok(),
                    ("Exception", "MonthDay") => exception_codes.month_day = value.trim().parse().ok(),
                    ("TimePeriod", "FromDate") => {
                        period_from = parse_datetime(&value).map(|d| d.date())
                    }
                    ("TimePeriod", "ToDate") => {
                        period_to = parse_datetime(&value).map(|d| d.date())
                    }
                    ("Exceptions", "Exception") => {
                        // A recurring exception's period is the range the series
                        // runs over; its first day is the first occurrence, and
                        // the series ends after a count or on the range's last
                        // day, as EnteredByOccurrences says.
                        let recurrence = exception_pattern(&exception_codes).map(|pattern| ExceptionRecurrence {
                            pattern,
                            end: match (entered_by_occurrences, period_to.or(period_from)) {
                                (false, Some(last)) => RecurrenceEnd::Until(last),
                                _ => RecurrenceEnd::After(occurrences.max(1)),
                            },
                        });
                        if recurrence.is_some() {
                            period_to = period_from;
                        }
                        if let Some(from) = period_from {
                            calendar.exceptions.push(CalendarException {
                                name: {
                                    let name = std::mem::take(&mut exception_name);
                                    if name.trim().is_empty() {
                                        "Holiday".into()
                                    } else {
                                        name
                                    }
                                },
                                from,
                                to: period_to.unwrap_or(from),
                                shifts: shifts_from(exception_working, &times),
                                recurrence,
                            });
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    if !seen_project {
        return Err(ImportError::NotMspdi);
    }

    Ok(assemble(
        Header {
            name: project_name,
            start: project_start,
            finish: project_finish,
            status_date,
            current_date,
            schedule_from_start,
            move_remaining_forward,
            critical_slack_days,
            author,
            company,
            currency,
            subject,
            category,
            manager,
            options,
        },
        tasks,
        resources,
        assignments,
        calendars,
        project_calendar_uid,
        Definitions {
            fields: field_definitions,
            outline_codes,
            wbs_mask,
        },
    ))
}

/// What the file defines for the whole plan rather than per row: custom
/// fields, outline codes and the WBS mask.
struct Definitions {
    fields: Vec<RawFieldDefinition>,
    outline_codes: Vec<RawOutlineCode>,
    wbs_mask: WbsMask,
}

/// What the file said about the plan itself, before any of its rows.
struct Header {
    name: String,
    start: Option<NaiveDateTime>,
    finish: Option<NaiveDateTime>,
    status_date: Option<NaiveDateTime>,
    current_date: Option<NaiveDateTime>,
    schedule_from_start: bool,
    move_remaining_forward: bool,
    critical_slack_days: i64,
    author: String,
    company: String,
    currency: String,
    subject: String,
    category: String,
    manager: String,
    options: ProjectOptions,
}

fn assemble(
    header: Header,
    raw_tasks: Vec<RawTask>,
    raw_resources: Vec<RawResource>,
    assignments: Vec<RawAssignment>,
    raw_calendars: Vec<RawCalendar>,
    project_calendar_uid: Option<u32>,
    definitions: Definitions,
) -> Project {
    let Header {
        name,
        start,
        finish,
        status_date,
        current_date,
        schedule_from_start,
        move_remaining_forward,
        critical_slack_days,
        author,
        company,
        currency,
        subject,
        category,
        manager,
        options,
    } = header;

    let fallback_start = start
        .or_else(|| raw_tasks.iter().filter_map(|t| t.start).min())
        .unwrap_or_else(|| {
            chrono::NaiveDate::from_ymd_opt(2026, 1, 5)
                .unwrap()
                .and_hms_opt(8, 0, 0)
                .unwrap()
        });

    let mut project = Project::blank(fallback_start);
    project.name = if name.trim().is_empty() {
        "Imported Project".into()
    } else {
        name
    };
    project.author = author;
    project.company = company;
    if !currency.trim().is_empty() {
        project.currency_symbol = currency;
    }
    if let Some(finish) = finish {
        project.finish_date = finish;
    }
    project.status_date = status_date;
    if let Some(current) = current_date {
        project.current_date = current;
    }
    project.schedule_from = if schedule_from_start {
        ScheduleFrom::ProjectStartDate
    } else {
        ScheduleFrom::ProjectFinishDate
    };
    project.critical_slack_minutes = critical_slack_days.max(0) * MINUTES_PER_DAY;
    project.move_remaining_to_status_date = move_remaining_forward;
    project.subject = subject;
    project.category = category;
    project.manager = manager;
    project.options = options;
    // The project's own priority is the priority of its summary row, UID 0.
    if let Some(summary) = raw_tasks.iter().find(|t| t.uid == 0) {
        project.priority = summary.priority;
    }

    // ---- the calendar library -------------------------------------------
    //
    // A file's calendars come in two shapes. A base calendar is a working week
    // the whole organisation can name, and belongs in the plan's library. A
    // derived one that a single person points at is that person's own calendar,
    // and in this model that is a base plus their exceptions rather than a
    // library entry, so it is unpicked into those two halves below.
    let resolved = resolve_calendars(&raw_calendars);

    let project_calendar_uid = project_calendar_uid
        .filter(|uid| resolved.contains_key(uid))
        .or_else(|| {
            raw_calendars
                .iter()
                .find(|cal| cal.name.trim() == "Standard")
                .map(|cal| cal.uid)
        })
        .or_else(|| raw_calendars.first().map(|cal| cal.uid));

    project.calendar = project_calendar_uid
        .and_then(|uid| resolved.get(&uid).cloned())
        .unwrap_or_else(WorkCalendar::standard);

    let personal: HashSet<u32> = raw_calendars
        .iter()
        .filter(|cal| cal.base_uid.is_some())
        .filter(|cal| raw_resources.iter().any(|r| r.calendar_uid == Some(cal.uid)))
        .map(|cal| cal.uid)
        .collect();

    // The name a calendar ended up with, which is not always the name the file
    // gave it: `add_base_calendar` renames a clash, and anything pointing at it
    // has to follow.
    let mut library_name: HashMap<u32, String> = HashMap::new();
    if let Some(uid) = project_calendar_uid {
        library_name.insert(uid, project.calendar.name.clone());
    }
    for raw in &raw_calendars {
        if Some(raw.uid) == project_calendar_uid || personal.contains(&raw.uid) {
            continue;
        }
        if let Some(cal) = resolved.get(&raw.uid) {
            let name = project.add_base_calendar(cal.clone());
            library_name.insert(raw.uid, name);
        }
    }

    // Definitions before rows, so a task's values can be checked against the
    // fields they belong to.
    let slots_by_id = custom_slots_by_id();
    let code_values = read_definitions(&mut project, &definitions, &slots_by_id);

    // MSPDI keeps a UID 0 row for the project summary; it is not a real task.
    let rows: Vec<&RawTask> = raw_tasks.iter().filter(|t| t.uid != 0).collect();

    let mut uid_to_id: HashMap<u32, u32> = HashMap::new();
    for raw in &rows {
        let id = project.allocate_task_id();
        uid_to_id.insert(raw.uid, id);

        // Project's Milestone flag is "Mark task as milestone". On a task with
        // no duration it says nothing more; on one with a duration it is the
        // marked milestone that keeps its length.
        let duration = raw.duration_minutes.max(0);
        let mut task = Task::new(id, raw.name.clone(), duration);
        task.marked_milestone = raw.milestone && duration > 0;
        task.hide_bar = raw.hide_bar;
        task.rollup = raw.rollup;
        task.on_timeline = raw.on_timeline;
        task.created = raw.created;
        task.contact = raw.contact.clone();
        task.hyperlink = hyperlink_from(&raw.hyperlink);
        task.outline_level = raw.outline_level;
        task.percent_complete = raw.percent_complete;
        task.notes = raw.notes.clone();
        task.fixed_cost = raw.fixed_cost;
        task.fixed_cost_accrual = accrue_from(raw.fixed_cost_accrual);
        task.elapsed_duration = is_elapsed_format(raw.duration_format);
        task.stop = raw.stop;
        task.resume = raw.resume;
        task.active = raw.active;
        task.estimated = raw.estimated;
        task.ignore_resource_calendars = raw.ignore_resource_calendars;
        task.actual_start = raw.actual_start;
        task.actual_finish = raw.actual_finish;
        task.actual_work_minutes = raw.actual_work_minutes;
        task.actual_cost = raw.actual_cost;
        task.remaining_work_minutes = raw.remaining_work_minutes;
        task.physical_percent_complete = raw.physical_percent_complete;
        task.earned_value_method = if raw.earned_value_method == 1 {
            EarnedValueMethod::PhysicalPercentComplete
        } else {
            EarnedValueMethod::PercentComplete
        };
        task.baselines = raw.baselines;
        task.task_type = task_type_from(raw.task_type);
        task.effort_driven = raw.effort_driven;
        task.priority = raw.priority;
        read_extended(&mut task, &raw.extended, &slots_by_id, &project.custom_fields);
        task.mode = if raw.manual { TaskMode::Manual } else { TaskMode::Auto };
        task.manual_start = if raw.manual { raw.start } else { None };
        task.constraint = constraint_from(raw.constraint_type);
        task.constraint_date = if task.constraint.needs_date() {
            raw.constraint_date
        } else {
            None
        };
        task.deadline = raw.deadline;
        apply_leveling_delay(&mut task, raw);
        task.outline_codes = outline_values(&raw.outline_values, &code_values);
        project.tasks.push(task);
    }

    // Links come second so every UID already has an id.
    for raw in &rows {
        let Some(&successor) = uid_to_id.get(&raw.uid) else {
            continue;
        };
        for (pred_uid, kind, lag, lag_format) in &raw.predecessors {
            let Some(&predecessor) = uid_to_id.get(pred_uid) else {
                continue;
            };
            project.add_link(Link {
                predecessor,
                successor,
                kind: link_from(*kind),
                lag_minutes: lag_minutes(*lag, *lag_format),
                lag_format: lag_format_from(*lag_format),
            });
        }
    }

    let resource_slots = resource_slots_by_id();
    let mut resource_ids: HashMap<u32, u32> = HashMap::new();
    for raw in raw_resources.iter().filter(|r| !r.name.trim().is_empty()) {
        let id = project.allocate_resource_id();
        resource_ids.insert(raw.uid, id);
        let mut resource = Resource::new(id, raw.name.clone());
        if !raw.initials.trim().is_empty() {
            resource.initials = raw.initials.clone();
        }
        resource.group = raw.group.clone();
        resource.kind = match raw.kind {
            _ if raw.is_cost => ResourceKind::Cost,
            0 => ResourceKind::Material,
            2 => ResourceKind::Cost,
            _ => ResourceKind::Work,
        };
        resource.notes = raw.notes.clone();
        resource.email = raw.email.clone();
        resource.code = raw.code.clone();
        resource.max_units = if raw.max_units > 0.0 { raw.max_units } else { 1.0 };
        resource.standard_rate = raw.standard_rate;
        resource.overtime_rate = raw.overtime_rate;
        resource.cost_per_use = raw.cost_per_use;
        resource.accrue_at = accrue_from(raw.accrue_at);
        resource.budget = raw.budget;
        resource.availability = raw.availability.clone();
        resource.rate_tables = rate_tables(raw);
        resource.outline_codes = outline_values(&raw.outline_values, &code_values);
        resource.material_label = raw.material_label.clone();
        resource.generic = raw.generic;
        resource.active = !raw.inactive;
        resource.booking = if raw.booking == 1 { BookingType::Proposed } else { BookingType::Committed };
        resource.hyperlink = hyperlink_from(&raw.hyperlink);
        for (field_id, value) in &raw.extended {
            if let Some(&slot) = resource_slots.get(field_id)
                && let Some(text) = custom_value_in(slot.kind, value)
            {
                resource.custom.insert(slot, text);
            }
        }

        if let Some(uid) = raw.calendar_uid {
            if let Some(name) = library_name.get(&uid) {
                resource.base_calendar = name.clone();
            } else if let Some(own) = resolved.get(&uid) {
                let derived = raw_calendars.iter().find(|cal| cal.uid == uid);
                let base_uid = derived.and_then(|cal| cal.base_uid);
                let base_name = base_uid.and_then(|uid| library_name.get(&uid)).cloned();
                let base_week = base_uid.and_then(|uid| resolved.get(&uid)).map(|cal| &cal.week);

                match (base_name, base_week) {
                    // Only the exceptions differ, which is exactly this model's
                    // shape: a named base plus this person's own time off.
                    (Some(base_name), Some(week)) if *week == own.week => {
                        resource.base_calendar = base_name;
                        resource.calendar_exceptions =
                            derived.map(|cal| cal.exceptions.clone()).unwrap_or_default();
                    }
                    // It changes the working week too, a four day week or a
                    // night shift, which a list of exceptions cannot express.
                    // That is a base calendar in its own right, so it goes into
                    // the library under this person's name.
                    _ => {
                        let mut own = own.clone();
                        own.name = raw.name.clone();
                        resource.base_calendar = project.add_base_calendar(own);
                        library_name.insert(uid, resource.base_calendar.clone());
                    }
                }
            }
        }

        project.resources.push(resource);
    }

    // Task calendars come after the people, because a task can be worked to a
    // calendar that only became a library entry when the person who keeps to
    // it was read. A task pointed at somebody's personal calendar is left
    // alone: that is one person's leave, not a working week a task can follow.
    for raw in &rows {
        let Some(uid) = raw.calendar_uid else { continue };
        let (Some(&id), Some(name)) = (uid_to_id.get(&raw.uid), library_name.get(&uid)) else {
            continue;
        };
        let name = name.clone();
        if let Some(task) = project.task_mut(id) {
            task.calendar = name;
        }
    }

    // Tasks were pushed in row order with ids handed out in the same order,
    // so a task's row is found from its id here without a scan per booking.
    let row_of: HashMap<u32, usize> = project
        .tasks
        .iter()
        .enumerate()
        .map(|(row, task)| (task.id, row))
        .collect();
    for raw in assignments {
        // Project keeps budget resources on the project summary, UID 0, and
        // nowhere else. Their figures are typed budgets, so they are read
        // into what `cost` sums: hours for a work resource, and for a cost
        // resource units of its rate, since that is how a budget cost is
        // priced here.
        if raw.task_uid == 0 {
            let Some(resource) = resource_ids
                .get(&raw.resource_uid)
                .and_then(|&id| project.resources.iter().find(|r| r.id == id))
                .filter(|r| r.budget)
            else {
                continue;
            };
            let mut budget = Assignment::new(resource.id, 1.0);
            match resource.kind {
                ResourceKind::Cost if resource.standard_rate != 0.0 => {
                    budget.units = raw.budget_cost / resource.standard_rate
                }
                ResourceKind::Cost => budget.units = raw.budget_cost,
                ResourceKind::Work => budget.work_minutes = Some(raw.budget_work_minutes),
                ResourceKind::Material => budget.units = raw.units,
            }
            project.budget_assignments.push(budget);
            continue;
        }
        let (Some(&task_id), Some(&resource_id)) =
            (uid_to_id.get(&raw.task_uid), resource_ids.get(&raw.resource_uid))
        else {
            continue;
        };
        let split = row_of.get(&task_id).and_then(|&row| {
            let calendar = project.calendar_or_project(&project.tasks[row].calendar);
            segments_from(&raw.timephased, calendar)
        });
        let Some(task) = row_of.get(&task_id).and_then(|&row| project.tasks.get_mut(row)) else {
            continue;
        };
        if task.assignments.iter().any(|a| a.resource == resource_id) {
            continue;
        }
        let units = if raw.units > 0.0 { raw.units } else { 1.0 };
        // Project always writes Work, even where it is only duration times
        // units. Kept only where it says something else, so an imported
        // assignment nobody refined still derives its work the way every
        // assignment here always has.
        let derived = (task.duration_minutes as f64 * units).round() as i64;
        let work_minutes = raw.work_minutes.filter(|&work| (work - derived).abs() > 1);
        if task.segments.is_empty()
            && let Some(split) = split
        {
            task.segments = split;
        }
        let mut booking = Assignment::new(resource_id, units);
        booking.work_minutes = work_minutes;
        booking.contour = WorkContour::ALL
            .get(raw.contour as usize)
            .copied()
            .unwrap_or_default();
        booking.rate_table = RateTable::ALL
            .get(raw.rate_table as usize)
            .copied()
            .unwrap_or_default();
        booking.overtime_work_minutes = raw.overtime_work_minutes;
        booking.actual_work_minutes = raw.actual_work_minutes;
        booking.actual_cost = raw.actual_cost;
        booking.delay_minutes = raw.delay.max(0) / 10;
        if !raw.notes.trim().is_empty() {
            task.assignment_notes.insert(resource_id, raw.notes.clone());
        }
        task.assignments.push(booking);
        let delay = delay_minutes(raw.leveling_delay, raw.leveling_delay_format);
        if delay > 0 {
            leveling_record(task).assignment_delays.push((resource_id, delay));
        }
    }

    // Project writes a WBS code for every task. Only one that differs from
    // what this plan would generate itself was typed or renumbered there,
    // so only that one is kept as the task's own: the rest keep following
    // the outline. Project leaves off the trailing stop the default
    // numbering here ends in, which is no difference.
    let generated = crate::outline_code::wbs_codes(&project);
    for ((task, raw), generated) in project.tasks.iter_mut().zip(&rows).zip(&generated) {
        let file = raw.wbs.trim();
        if !file.is_empty() && file.trim_end_matches('.') != generated.trim_end_matches('.') {
            task.wbs_code = file.to_string();
        }
    }

    // Keep the plan's own start honest for the scheduler.
    if let Some(earliest) = start {
        project.start_date = earliest;
    }
    project.start_date = project
        .calendar
        .next_working_instant(project.start_date.with_second(0).unwrap_or(project.start_date));

    project
}

/// A hyperlink, or `None` when the file left all three parts empty.
fn hyperlink_from(raw: &Hyperlink) -> Option<Hyperlink> {
    let empty = raw.text.trim().is_empty() && raw.address.trim().is_empty() && raw.sub_address.trim().is_empty();
    (!empty).then(|| raw.clone())
}

/// MSPDI writes LinkLag in tenths of a minute, working or elapsed as the
/// LagFormat says, except for a percentage lag, where it is the percentage
/// itself. `Link::lag_minutes` holds the percentage in that case too.
fn lag_minutes(lag: i64, format: u8) -> i64 {
    match lag_format_from(format) {
        LagFormat::PercentOfPredecessor => lag,
        LagFormat::Working | LagFormat::Elapsed => lag / 10,
    }
}

/// Whether a date is Project's start or end of time: it writes 1984-01-01
/// for "always has been" and 2049-12-31 for "for ever after", where this
/// model leaves the date out.
fn is_edge_of_time(at: NaiveDateTime) -> bool {
    let year = chrono::Datelike::year(&at);
    year <= 1984 || year >= 2049
}

/// A Leveling Delay as elapsed minutes, which is what
/// `LevelingDelay::elapsed_minutes` holds. The file writes tenths of a minute
/// in the unit its format names; a working-time format is taken as elapsed
/// minutes too, since Project itself always shows the field as elapsed days
/// and never writes anything else for it.
fn delay_minutes(tenths: i64, _format: u8) -> i64 {
    tenths.max(0) / 10
}

/// The levelling record of an imported task, opened with the task's own
/// constraint as the one to put back on Clear Leveling.
fn leveling_record(task: &mut Task) -> &mut crate::leveling::LevelingDelay {
    let prior = crate::leveling::LevelingDelay {
        elapsed_minutes: 0,
        prior_constraint: task.constraint,
        prior_constraint_date: task.constraint_date,
        prior_segments: task.segments.clone(),
        assignment_delays: Vec::new(),
    };
    task.leveling_delay.get_or_insert(prior)
}

/// Carry a levelled task's delay over in the form levelling here leaves it.
///
/// Project applies Leveling Delay on top of the task's own constraint. This
/// engine applies it as a Start No Earlier Than at the levelled start, with
/// the planner's constraint kept in the record so Clear Leveling restores it.
/// The file's Start is that levelled start, so it is the date the constraint
/// takes. A manually scheduled task is not moved by levelling in either.
fn apply_leveling_delay(task: &mut Task, raw: &RawTask) {
    let delay = delay_minutes(raw.leveling_delay, raw.leveling_delay_format);
    if delay == 0 || task.mode == TaskMode::Manual {
        return;
    }
    leveling_record(task).elapsed_minutes = delay;
    if let Some(start) = raw.start {
        task.constraint = ConstraintType::StartNoEarlierThan;
        task.constraint_date = Some(start);
    }
}

/// A resource's rate tables from its `<Rate>` rows.
///
/// Project writes all five tables for every resource, each with at least one
/// row dated from the start of time. A table whose only row is undated and
/// says no more than the flat rates already do (table A) or holds nothing at
/// all (B to E, untouched) is left empty here, because empty is how this model
/// says "the flat rates", and a plan imported from Project should cost the
/// way it did before rate tables existed unless it really uses them.
fn rate_tables(raw: &RawResource) -> [Vec<RateEntry>; RATE_TABLE_COUNT] {
    let mut tables: [Vec<RateEntry>; RATE_TABLE_COUNT] = Default::default();
    for row in &raw.rates {
        let Some(table) = tables.get_mut(row.table as usize) else {
            continue;
        };
        let from = row.from.filter(|at| !is_edge_of_time(*at));
        table.push(RateEntry {
            effective_from: from,
            standard_rate: row.standard_rate,
            overtime_rate: row.overtime_rate,
            cost_per_use: row.cost_per_use,
        });
    }
    for (index, table) in tables.iter_mut().enumerate() {
        table.sort_by_key(|entry| entry.effective_from);
        let says_nothing = match table.as_slice() {
            [only] if only.effective_from.is_none() => {
                let flat = (raw.standard_rate, raw.overtime_rate, raw.cost_per_use);
                let row = (only.standard_rate, only.overtime_rate, only.cost_per_use);
                (index == 0 && row == flat) || row == (0.0, 0.0, 0.0)
            }
            _ => false,
        };
        if says_nothing {
            table.clear();
        }
    }
    tables
}

/// A task's `<ExtendedAttribute>` values, sorted into interim plans and
/// custom fields.
///
/// Project's Start1 to Start10 and Finish1 to Finish10 are one set of fields
/// with two uses: the interim plans write into them, and a planner can also
/// rename one and type into it. A start and finish that come as a pair are
/// read as an interim plan. Either one is also kept as a custom value when the
/// file defines that field, and a lone start or finish can only be a custom
/// value, since an interim plan always saves both.
fn read_extended(
    task: &mut Task,
    values: &[(u32, String)],
    slots_by_id: &HashMap<u32, Slot>,
    defined: &crate::custom::CustomFields,
) {
    let mut starts: [Option<NaiveDateTime>; INTERIM_COUNT] = [None; INTERIM_COUNT];
    let mut finishes: [Option<NaiveDateTime>; INTERIM_COUNT] = [None; INTERIM_COUNT];
    for (field_id, value) in values {
        let Some(&slot) = slots_by_id.get(field_id) else {
            continue;
        };
        let n = slot.number as usize - 1;
        match slot.kind {
            CustomKind::Start => starts[n] = parse_datetime(value),
            CustomKind::Finish => finishes[n] = parse_datetime(value),
            _ => {}
        }
    }
    for (field_id, value) in values {
        let Some(&slot) = slots_by_id.get(field_id) else {
            continue;
        };
        let n = slot.number as usize - 1;
        let interim = matches!(slot.kind, CustomKind::Start | CustomKind::Finish)
            && starts[n].is_some()
            && finishes[n].is_some();
        if interim && !defined.contains_key(&slot) {
            continue;
        }
        if let Some(text) = custom_value_in(slot.kind, value) {
            task.custom.insert(slot, text);
        }
    }
    for n in 0..INTERIM_COUNT {
        if let (Some(start), Some(finish)) = (starts[n], finishes[n]) {
            task.interims[n] = Some(InterimPlan { start, finish });
        }
    }
}

/// The plan-wide definitions: custom field names and lookup tables, and the
/// outline codes with their masks and values.
/// Each outline code's table by FieldID: the code's number, and each
/// ValueID's whole code.
type CodeValues = HashMap<u32, (u8, HashMap<u32, String>)>;

/// A row's outline code values, from the references the file gave it.
/// A reference to a code or value the file never defined is dropped.
fn outline_values(references: &[(u32, u32)], tables: &CodeValues) -> std::collections::BTreeMap<u8, String> {
    references
        .iter()
        .filter_map(|(field, value)| {
            let (number, values) = tables.get(field)?;
            Some((*number, values.get(value)?.clone()))
        })
        .collect()
}

fn read_definitions(
    project: &mut Project,
    definitions: &Definitions,
    slots_by_id: &HashMap<u32, Slot>,
) -> CodeValues {
    project.wbs_mask = definitions.wbs_mask.clone();
    let mut tables = CodeValues::new();
    for raw in &definitions.fields {
        let Some(&slot) = slots_by_id.get(&raw.field_id) else {
            continue;
        };
        let mut field = CustomField::new(slot);
        field.title = raw.alias.clone();
        field.lookup = raw.values.clone();
        field.lookup_only = raw.restrict_values;
        field.formula = raw.formula.clone();
        project.custom_fields.insert(slot, field);
    }

    for raw in &definitions.outline_codes {
        let number = (1..=10u8)
            .find(|&n| outline_code_field_id(n) == raw.field_id)
            .or_else(|| {
                raw.field_name
                    .trim_start_matches(|c: char| !c.is_ascii_digit())
                    .parse()
                    .ok()
            });
        // Project's resource outline codes are separate fields numbered 1
        // to 10 as well. This plan has one set of codes shared by tasks and
        // people, so the first definition of a number is the one kept; a
        // resource code of the same number still lends its values to the
        // people who use it.
        let Some(number) = number.filter(|n| (1..=10).contains(n)) else {
            continue;
        };
        let values = full_codes(&raw.values, &raw.masks);
        tables.insert(
            raw.field_id,
            (
                number,
                raw.values.iter().map(|v| v.id).zip(values.iter().map(|v| v.code.clone())).collect(),
            ),
        );
        if project.outline_codes.iter().any(|code| code.number == number) {
            continue;
        }
        project.outline_codes.push(OutlineCodeDefinition {
            number,
            alias: raw.alias.clone(),
            mask: raw.masks.clone(),
            values,
            only_listed_values: raw.only_table_values,
            only_leaf_values: raw.leaf_only,
        });
    }
    tables
}

/// Rebuild each outline code value's whole code from its chain of parents.
///
/// The file keeps one level per value, "FR" under "EU", and this model keeps
/// the whole "EU.FR". The separator between two levels is the one the mask
/// gives the upper of them, or a stop where the mask says nothing. Values are
/// listed parents first in Project's files, but nothing relies on that: each
/// code is built by walking up, with the depth capped so a file whose parents
/// loop cannot hang an import.
fn full_codes(values: &[RawCodeValue], masks: &[CodeMaskLevel]) -> Vec<OutlineCodeValue> {
    const MAX_DEPTH: usize = 32;
    let by_id: HashMap<u32, &RawCodeValue> = values.iter().map(|v| (v.id, v)).collect();
    values
        .iter()
        .map(|value| {
            let mut chain = vec![value.value.as_str()];
            let mut current = value;
            while current.parent != 0
                && chain.len() < MAX_DEPTH
                && let Some(parent) = by_id.get(&current.parent)
            {
                chain.push(parent.value.as_str());
                current = parent;
            }
            chain.reverse();
            let mut code = String::new();
            for (level, segment) in chain.iter().enumerate() {
                if level > 0 {
                    let separator = masks
                        .get(level - 1)
                        .map(|mask| mask.separator.as_str())
                        .filter(|separator| !separator.is_empty())
                        .unwrap_or(".");
                    code.push_str(separator);
                }
                code.push_str(segment);
            }
            OutlineCodeValue {
                code,
                description: value.description.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::schedule;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Name>Bridge Refit</Name>
  <Author>A Planner</Author>
  <CurrencySymbol>£</CurrencySymbol>
  <StartDate>2026-08-17T08:00:00</StartDate>
  <Calendars><Calendar><UID>1</UID><Name>Standard</Name>
    <Exceptions><Exception><EnteredByOccurrences>0</EnteredByOccurrences>
      <TimePeriod><FromDate>2026-08-19T00:00:00</FromDate><ToDate>2026-08-19T23:59:00</ToDate></TimePeriod>
      <Occurrences>1</Occurrences><Name>Site closed</Name><Type>1</Type><DayWorking>0</DayWorking>
    </Exception></Exceptions>
  </Calendar></Calendars>
  <Tasks>
    <Task><UID>0</UID><ID>0</ID><Name>Bridge Refit</Name><OutlineLevel>0</OutlineLevel><Summary>1</Summary></Task>
    <Task><UID>1</UID><ID>1</ID><Name>Survey</Name><OutlineLevel>1</OutlineLevel>
      <Duration>PT16H0M0S</Duration><Start>2026-08-17T08:00:00</Start><PercentComplete>50</PercentComplete>
      <Milestone>0</Milestone><Summary>0</Summary><Manual>0</Manual><Active>1</Active>
    </Task>
    <Task><UID>2</UID><ID>2</ID><Name>Strip deck</Name><OutlineLevel>1</OutlineLevel>
      <Duration>PT40H0M0S</Duration><Milestone>0</Milestone><Summary>0</Summary><Active>1</Active>
      <ConstraintType>4</ConstraintType><ConstraintDate>2026-08-24T08:00:00</ConstraintDate>
      <PredecessorLink><PredecessorUID>1</PredecessorUID><Type>1</Type><LinkLag>4800</LinkLag><LagFormat>7</LagFormat></PredecessorLink>
    </Task>
    <Task><UID>3</UID><ID>3</ID><Name>Deck clear</Name><OutlineLevel>1</OutlineLevel>
      <Duration>PT0H0M0S</Duration><Milestone>1</Milestone><Summary>0</Summary><Active>1</Active>
      <PredecessorLink><PredecessorUID>2</PredecessorUID><Type>1</Type><LinkLag>0</LinkLag></PredecessorLink>
    </Task>
  </Tasks>
  <Resources>
    <Resource><UID>0</UID><Name></Name></Resource>
    <Resource><UID>1</UID><Name>Ana Reyes</Name><Initials>AR</Initials><Group>Survey</Group>
      <Type>1</Type><MaxUnits>1</MaxUnits><StandardRate>75</StandardRate></Resource>
  </Resources>
  <Assignments>
    <Assignment><UID>1</UID><TaskUID>1</TaskUID><ResourceUID>1</ResourceUID><Units>0.5</Units></Assignment>
  </Assignments>
</Project>
"#;

    #[test]
    fn iso_durations_are_read_in_working_time() {
        assert_eq!(parse_iso_duration("PT8H0M0S"), Some(480));
        assert_eq!(parse_iso_duration("PT40H0M0S"), Some(2400));
        assert_eq!(parse_iso_duration("PT0H0M0S"), Some(0));
        assert_eq!(parse_iso_duration("P2D"), Some(960));
    }

    #[test]
    fn the_project_header_is_read() {
        let project = from_xml(SAMPLE).unwrap();
        assert_eq!(project.name, "Bridge Refit");
        assert_eq!(project.author, "A Planner");
        assert_eq!(project.currency_symbol, "£");
    }

    #[test]
    fn the_outline_is_rebuilt_without_the_project_summary_row() {
        let project = from_xml(SAMPLE).unwrap();
        // UID 0 is Project's own summary row and must not become a task.
        assert_eq!(project.tasks.len(), 3);
        assert_eq!(project.tasks[0].name, "Survey");
        // MSPDI levels count from one, this model counts from zero.
        assert_eq!(project.tasks[0].outline_level, 0);
    }

    #[test]
    fn durations_milestones_and_progress_survive() {
        let project = from_xml(SAMPLE).unwrap();
        assert_eq!(project.tasks[0].duration_minutes, 960);
        assert_eq!(project.tasks[0].percent_complete, 50);
        assert_eq!(project.tasks[1].duration_minutes, 2400);
        assert!(project.tasks[2].is_milestone());
    }

    #[test]
    fn links_carry_their_type_and_lag() {
        let project = from_xml(SAMPLE).unwrap();
        assert_eq!(project.links.len(), 2);
        let first = project.links[0];
        assert_eq!(first.kind, LinkType::FS);
        // 4800 tenths of a minute is 480 minutes, which is one working day.
        assert_eq!(first.lag_minutes, 480);
    }

    #[test]
    fn constraints_map_onto_the_right_kind() {
        let project = from_xml(SAMPLE).unwrap();
        assert_eq!(
            project.tasks[1].constraint,
            ConstraintType::StartNoEarlierThan
        );
        assert!(project.tasks[1].constraint_date.is_some());
        // An As Soon As Possible task must not keep a stray constraint date.
        assert_eq!(project.tasks[0].constraint, ConstraintType::AsSoonAsPossible);
        assert!(project.tasks[0].constraint_date.is_none());
    }

    #[test]
    fn resources_and_their_bookings_come_across() {
        let project = from_xml(SAMPLE).unwrap();
        assert_eq!(project.resources.len(), 1, "the blank UID 0 row is skipped");
        assert_eq!(project.resources[0].name, "Ana Reyes");
        assert_eq!(project.resources[0].standard_rate, 75.0);
        assert_eq!(project.tasks[0].assignments.len(), 1);
        assert_eq!(project.tasks[0].assignments[0].units, 0.5);
    }

    #[test]
    fn calendar_exceptions_become_non_working_days() {
        let project = from_xml(SAMPLE).unwrap();
        let closed = chrono::NaiveDate::from_ymd_opt(2026, 8, 19).unwrap();
        assert!(!project.calendar.is_working_day(closed));
    }

    /// A file with a real calendar library: a base with a four day week, and a
    /// personal calendar derived from Standard carrying one person's leave.
    const CALENDARS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Name>Calendars</Name>
  <StartDate>2026-08-17T08:00:00</StartDate>
  <CalendarUID>1</CalendarUID>
  <Calendars>
    <Calendar><UID>1</UID><Name>Standard</Name><IsBaseCalendar>1</IsBaseCalendar>
      <BaseCalendarUID>-1</BaseCalendarUID>
      <WeekDays>
        <WeekDay><DayType>1</DayType><DayWorking>0</DayWorking></WeekDay>
        <WeekDay><DayType>2</DayType><DayWorking>1</DayWorking><WorkingTimes>
          <WorkingTime><FromTime>08:00:00</FromTime><ToTime>12:00:00</ToTime></WorkingTime>
          <WorkingTime><FromTime>13:00:00</FromTime><ToTime>17:00:00</ToTime></WorkingTime>
        </WorkingTimes></WeekDay>
        <WeekDay><DayType>3</DayType><DayWorking>1</DayWorking><WorkingTimes>
          <WorkingTime><FromTime>08:00:00</FromTime><ToTime>12:00:00</ToTime></WorkingTime>
          <WorkingTime><FromTime>13:00:00</FromTime><ToTime>17:00:00</ToTime></WorkingTime>
        </WorkingTimes></WeekDay>
        <WeekDay><DayType>4</DayType><DayWorking>1</DayWorking><WorkingTimes>
          <WorkingTime><FromTime>08:00:00</FromTime><ToTime>12:00:00</ToTime></WorkingTime>
          <WorkingTime><FromTime>13:00:00</FromTime><ToTime>17:00:00</ToTime></WorkingTime>
        </WorkingTimes></WeekDay>
        <WeekDay><DayType>5</DayType><DayWorking>1</DayWorking><WorkingTimes>
          <WorkingTime><FromTime>08:00:00</FromTime><ToTime>12:00:00</ToTime></WorkingTime>
          <WorkingTime><FromTime>13:00:00</FromTime><ToTime>17:00:00</ToTime></WorkingTime>
        </WorkingTimes></WeekDay>
        <WeekDay><DayType>6</DayType><DayWorking>1</DayWorking><WorkingTimes>
          <WorkingTime><FromTime>08:00:00</FromTime><ToTime>12:00:00</ToTime></WorkingTime>
          <WorkingTime><FromTime>13:00:00</FromTime><ToTime>17:00:00</ToTime></WorkingTime>
        </WorkingTimes></WeekDay>
        <WeekDay><DayType>7</DayType><DayWorking>0</DayWorking></WeekDay>
      </WeekDays>
    </Calendar>
    <Calendar><UID>2</UID><Name>Four Day Week</Name><IsBaseCalendar>1</IsBaseCalendar>
      <BaseCalendarUID>-1</BaseCalendarUID>
      <WeekDays>
        <WeekDay><DayType>6</DayType><DayWorking>0</DayWorking></WeekDay>
      </WeekDays>
    </Calendar>
    <Calendar><UID>3</UID><Name>Ada</Name><IsBaseCalendar>0</IsBaseCalendar>
      <BaseCalendarUID>1</BaseCalendarUID>
      <Exceptions><Exception>
        <TimePeriod><FromDate>2026-08-18T00:00:00</FromDate><ToDate>2026-08-19T23:59:00</ToDate></TimePeriod>
        <Name>Leave</Name><DayWorking>0</DayWorking>
      </Exception></Exceptions>
    </Calendar>
  </Calendars>
  <Tasks><Task><UID>1</UID><Name>Write it</Name><OutlineLevel>1</OutlineLevel>
    <Duration>PT16H0M0S</Duration><Start>2026-08-17T08:00:00</Start></Task></Tasks>
  <Resources>
    <Resource><UID>1</UID><Name>Ada</Name><Type>1</Type><CalendarUID>3</CalendarUID></Resource>
    <Resource><UID>2</UID><Name>Ben</Name><Type>1</Type><CalendarUID>2</CalendarUID></Resource>
  </Resources>
  <Assignments><Assignment><UID>1</UID><TaskUID>1</TaskUID><ResourceUID>1</ResourceUID><Units>1</Units></Assignment></Assignments>
</Project>"#;

    #[test]
    fn the_calendar_library_comes_across_and_the_project_takes_its_own() {
        let project = from_xml(CALENDARS).unwrap();
        assert_eq!(project.calendar.name, "Standard");
        assert!(
            project.calendar_named("Four Day Week").is_some(),
            "a base calendar goes into the library"
        );
        // A calendar only one person points at is that person's, not a base.
        assert!(
            project.calendar_named("Ada").is_none(),
            "a personal calendar is unpicked into a base plus exceptions"
        );
    }

    #[test]
    fn a_derived_weekday_falls_back_to_its_base() {
        // "Four Day Week" states only the Friday. The rest come from Standard.
        let project = from_xml(CALENDARS).unwrap();
        let four_day = project.calendar_named("Four Day Week").expect("in the library");
        let friday = chrono::NaiveDate::from_ymd_opt(2026, 8, 21).unwrap();
        let thursday = chrono::NaiveDate::from_ymd_opt(2026, 8, 20).unwrap();
        assert!(!four_day.is_working_day(friday));
        assert!(four_day.is_working_day(thursday));
    }

    #[test]
    fn a_persons_calendar_becomes_a_base_and_their_own_time_off() {
        let project = from_xml(CALENDARS).unwrap();
        let ada = project
            .resources
            .iter()
            .find(|r| r.name == "Ada")
            .expect("imported");
        assert_eq!(ada.base_calendar, "Standard");
        assert_eq!(ada.calendar_exceptions.len(), 1);
        assert_eq!(ada.calendar_exceptions[0].name, "Leave");

        let ben = project
            .resources
            .iter()
            .find(|r| r.name == "Ben")
            .expect("imported");
        assert_eq!(
            ben.base_calendar, "Four Day Week",
            "somebody pointed straight at a base just names it"
        );
    }

    #[test]
    fn an_imported_persons_leave_actually_moves_their_work() {
        let mut project = from_xml(CALENDARS).unwrap();
        schedule(&mut project).unwrap();
        // Two days of work from Monday, with Ada away Tuesday and Wednesday.
        assert_eq!(
            project.tasks[0].scheduled.finish,
            chrono::NaiveDate::from_ymd_opt(2026, 8, 20)
                .unwrap()
                .and_hms_opt(17, 0, 0)
                .unwrap()
        );
    }

    #[test]
    fn an_imported_plan_schedules_cleanly() {
        let mut project = from_xml(SAMPLE).unwrap();
        let report = schedule(&mut project).unwrap();
        assert!(report.finish > report.start);
        assert!(report.critical_task_count > 0);
    }

    #[test]
    fn a_compound_document_is_handed_to_the_binary_reader() {
        let dir = std::env::temp_dir().join("aop-mspdi-test");
        alterion_fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plan.mpp");
        // Only the magic, so the binary reader will reject it, but it proves
        // the routing: this must not be treated as XML.
        alterion_fs::write(&path, OLE_MAGIC).unwrap();

        let error = open(&path).unwrap_err();
        assert!(
            matches!(error, ImportError::Mpp(_)),
            "a compound document must go to the mpp reader, got {error:?}"
        );
        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn custom_field_ids_are_projects_own() {
        // Hand-checked against PjField: pjTaskText1 188743731, pjTaskFlag10
        // 188743761, pjTaskText30 188744016, pjTaskOutlineCode4 188744102.
        assert_eq!(custom_field_id(Slot::new(CustomKind::Text, 1)), Some(188_743_731));
        assert_eq!(custom_field_id(Slot::new(CustomKind::Flag, 10)), Some(188_743_761));
        assert_eq!(custom_field_id(Slot::new(CustomKind::Text, 30)), Some(188_744_016));
        assert_eq!(custom_field_id(Slot::new(CustomKind::Text, 31)), None);
        assert_eq!(outline_code_field_id(4), 188_744_102);
        assert_eq!(custom_slots_by_id().len(), 120, "every slot has its own id");
    }

    /// The shape Project itself writes: all five rate tables for every
    /// resource, an undated availability period, and Work on every
    /// assignment whether anyone fixed it or not.
    const AS_PROJECT_WRITES_IT: &str = r#"<Project xmlns="http://schemas.microsoft.com/project">
  <Name>Shape</Name><StartDate>2026-08-17T08:00:00</StartDate>
  <Tasks><Task><UID>1</UID><Name>Dig</Name><OutlineLevel>1</OutlineLevel><Type>1</Type>
    <Priority>700</Priority><Duration>PT16H0M0S</Duration>
    <PredecessorLink><PredecessorUID>2</PredecessorUID><LinkLag>28800</LinkLag><LagFormat>8</LagFormat></PredecessorLink>
    <ExtendedAttribute><FieldID>188743732</FieldID><Value>2026-08-20T08:00:00</Value></ExtendedAttribute>
    <Baseline><Number>7</Number><Start>2026-08-17T08:00:00</Start><Finish>2026-08-18T17:00:00</Finish><Cost>5</Cost></Baseline>
  </Task><Task><UID>2</UID><Name>Prep</Name><OutlineLevel>1</OutlineLevel><Duration>PT8H0M0S</Duration></Task></Tasks>
  <Resources><Resource><UID>1</UID><Name>Ana</Name><Type>1</Type><StandardRate>75</StandardRate>
    <AvailabilityPeriods><AvailabilityPeriod><AvailableFrom>1984-01-01T00:00:00</AvailableFrom><AvailableUnits>1</AvailableUnits></AvailabilityPeriod></AvailabilityPeriods>
    <Rates>
      <Rate><RatesFrom>1984-01-01T00:00:00</RatesFrom><RatesTo>2049-12-31T23:59:00</RatesTo><RateTable>0</RateTable><StandardRate>75</StandardRate></Rate>
      <Rate><RatesFrom>1984-01-01T00:00:00</RatesFrom><RatesTo>2049-12-31T23:59:00</RatesTo><RateTable>1</RateTable><StandardRate>0</StandardRate></Rate>
    </Rates></Resource></Resources>
  <Assignments><Assignment><TaskUID>1</TaskUID><ResourceUID>1</ResourceUID><Units>1</Units><Work>PT16H0M0S</Work></Assignment></Assignments>
</Project>"#;

    #[test]
    fn what_project_writes_by_default_reads_as_this_models_defaults() {
        let project = from_xml(AS_PROJECT_WRITES_IT).unwrap();
        let dig = &project.tasks[0];
        assert_eq!(dig.task_type, TaskType::FixedDuration);
        assert_eq!(dig.priority, 700);
        assert!(dig.baselines[7].is_some() && dig.baselines[0].is_none());
        // A lone Start1 is a custom value, not half an interim plan.
        assert!(dig.interims[0].is_none());
        assert_eq!(dig.custom[&Slot::new(CustomKind::Start, 1)], "2026-08-20 08:00");
        // Work equal to duration times units is not a fixed figure.
        assert_eq!(dig.assignments[0].work_minutes, None);
        let ana = &project.resources[0];
        assert!(ana.rate_tables.iter().all(Vec::is_empty));
        assert!(ana.availability.is_empty());
        // Two elapsed days, written in tenths of a minute.
        assert_eq!(project.links[0].lag_format, LagFormat::Elapsed);
        assert_eq!(project.links[0].lag_minutes, 2880);
    }

    /// A two day task split around a one day gap, the way Project shows a
    /// split in MSPDI: work on Monday, none on Tuesday, work on Wednesday.
    const SPLIT: &str = r#"<Project xmlns="http://schemas.microsoft.com/project">
  <Name>Split</Name><StartDate>2026-08-17T08:00:00</StartDate>
  <Tasks><Task><UID>1</UID><Name>Pour</Name><OutlineLevel>1</OutlineLevel><Duration>PT16H0M0S</Duration></Task></Tasks>
  <Resources><Resource><UID>1</UID><Name>Crew</Name><Type>1</Type></Resource></Resources>
  <Assignments><Assignment><TaskUID>1</TaskUID><ResourceUID>1</ResourceUID><Units>1</Units>
    <TimephasedData><Type>1</Type><Start>2026-08-17T08:00:00</Start><Finish>2026-08-17T17:00:00</Finish><Value>PT8H0M0S</Value></TimephasedData>
    <TimephasedData><Type>1</Type><Start>2026-08-18T08:00:00</Start><Finish>2026-08-18T17:00:00</Finish><Value>PT0H0M0S</Value></TimephasedData>
    <TimephasedData><Type>1</Type><Start>2026-08-19T08:00:00</Start><Finish>2026-08-19T17:00:00</Finish><Value>PT8H0M0S</Value></TimephasedData>
  </Assignment></Assignments>
</Project>"#;

    #[test]
    fn a_split_is_read_off_the_timephased_work() {
        let project = from_xml(SPLIT).unwrap();
        let segments = &project.tasks[0].segments;
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].duration_minutes, 480);
        assert_eq!(segments[1].gap_before_minutes, 480, "one working day idle");
        assert_eq!(segments[1].duration_minutes, 480);
        // An unsplit task's timephased data, a day of work then the next, is
        // one stretch and leaves the task unsplit.
        let joined = SPLIT.replace("<Value>PT0H0M0S</Value>", "<Value>PT8H0M0S</Value>");
        assert!(from_xml(&joined).unwrap().tasks[0].segments.is_empty());
    }

    #[test]
    fn resource_custom_field_ids_are_projects_own() {
        // PjField: pjResourceText1 205520904, pjResourceFlag10 205521022,
        // pjResourceText30 205521140, pjResourceNumber6 205521101.
        assert_eq!(resource_custom_field_id(Slot::new(CustomKind::Text, 1)), Some(205_520_904));
        assert_eq!(resource_custom_field_id(Slot::new(CustomKind::Flag, 10)), Some(205_521_022));
        assert_eq!(resource_custom_field_id(Slot::new(CustomKind::Flag, 1)), Some(205_521_023));
        assert_eq!(resource_custom_field_id(Slot::new(CustomKind::Text, 30)), Some(205_521_140));
        assert_eq!(resource_custom_field_id(Slot::new(CustomKind::Number, 6)), Some(205_521_101));
        assert_eq!(resource_custom_field_id(Slot::new(CustomKind::Text, 31)), None);
        assert_eq!(resource_slots_by_id().len(), 120, "every slot has its own id");
    }

    #[test]
    fn weekday_codes_count_from_sunday_as_project_does() {
        assert_eq!(week_start_code(0), 1, "Monday");
        assert_eq!(week_start_code(6), 0, "Sunday");
        for day in 0..7 {
            assert_eq!(week_start_from(week_start_code(day)), day);
        }
        assert_eq!(days_of_week_code(0b000_0001), 2, "Monday alone");
        assert_eq!(days_of_week_code(0b100_0000), 1, "Sunday alone");
        assert_eq!(days_of_week_code(0b001_1111), 62, "Monday to Friday");
        assert_eq!(days_of_week_from(62), 0b001_1111);
        assert_eq!(month_item_code(6), 3, "Sunday");
        assert_eq!(month_item_code(0), 4, "Monday");
        assert_eq!(month_item_code(5), 9, "Saturday");
        for day in 0..7 {
            assert_eq!(month_item_from(month_item_code(day)), day);
        }
    }

    #[test]
    fn every_exception_pattern_has_projects_codes_and_comes_back() {
        use RecurrencePattern::*;
        let cases = [
            (Daily { every: 3, working_days_only: false }, 1),
            (Weekly { every: 2, weekdays: 0b001_0100 }, 6),
            (MonthlyOnDay { every: 1, day: 15 }, 4),
            (MonthlyOnWeekday { every: 2, week: WeekOfMonth::Last, weekday: 0 }, 5),
            (YearlyOnDate { month: 12, day: 25 }, 2),
            (YearlyOnWeekday { month: 11, week: WeekOfMonth::Fourth, weekday: 3 }, 3),
        ];
        for (pattern, kind) in cases {
            let codes = exception_codes(pattern);
            assert_eq!(codes.kind, kind, "{pattern:?}");
            assert_eq!(exception_pattern(&codes), Some(pattern));
        }
        // December is 11: Project counts months from zero here.
        assert_eq!(exception_codes(YearlyOnDate { month: 12, day: 25 }).month, Some(11));
        // Every working day has no daily form in Project; it is the weekdays.
        let weekdays = exception_codes(Daily { every: 1, working_days_only: true });
        assert_eq!((weekdays.kind, weekdays.days_of_week), (6, Some(62)));
        // A daily run of single days is a holiday of several days, not a series.
        assert_eq!(exception_pattern(&ExceptionCodes { kind: 1, period: Some(1), ..Default::default() }), None);
    }

    /// The header and rows as Project writes them, with the options and the
    /// fields Package 0 added, a recurring exception and a work week.
    const WITH_OPTIONS: &str = r#"<Project xmlns="http://schemas.microsoft.com/project">
  <Name>Options</Name><Subject>Refit</Subject><Manager>M. Lead</Manager>
  <StartDate>2026-08-17T08:00:00</StartDate><FYStartDate>4</FYStartDate>
  <DefaultStartTime>09:00:00</DefaultStartTime><DefaultFinishTime>18:00:00</DefaultFinishTime>
  <MinutesPerDay>450</MinutesPerDay><MinutesPerWeek>2250</MinutesPerWeek><DaysPerMonth>21</DaysPerMonth>
  <DefaultTaskType>2</DefaultTaskType><DefaultFixedCostAccrual>2</DefaultFixedCostAccrual>
  <DefaultStandardRate>55.5</DefaultStandardRate><DefaultOvertimeRate>80</DefaultOvertimeRate>
  <EditableActualCosts>1</EditableActualCosts><HonorConstraints>0</HonorConstraints>
  <MultipleCriticalPaths>1</MultipleCriticalPaths><NewTasksEffortDriven>1</NewTasksEffortDriven>
  <SplitsInProgressTasks>0</SplitsInProgressTasks><FiscalYearStart>1</FiscalYearStart>
  <WeekStartDay>0</WeekStartDay><MoveCompletedEndsBack>1</MoveCompletedEndsBack>
  <BaselineForEarnedValue>3</BaselineForEarnedValue><Autolink>1</Autolink>
  <DefaultTaskEVMethod>1</DefaultTaskEVMethod>
  <Calendars><Calendar><UID>1</UID><Name>Standard</Name><IsBaseCalendar>1</IsBaseCalendar>
    <Exceptions><Exception><EnteredByOccurrences>1</EnteredByOccurrences>
      <TimePeriod><FromDate>2026-12-25T00:00:00</FromDate><ToDate>2030-12-25T23:59:00</ToDate></TimePeriod>
      <Occurrences>5</Occurrences><Name>Christmas</Name><Type>2</Type><Month>11</Month><MonthDay>25</MonthDay>
      <DayWorking>0</DayWorking></Exception></Exceptions>
    <WorkWeeks><WorkWeek><TimePeriod><FromDate>2026-07-01T00:00:00</FromDate><ToDate>2026-08-31T23:59:00</ToDate></TimePeriod>
      <Name>Summer</Name><WeekDays><WeekDay><DayType>6</DayType><DayWorking>0</DayWorking></WeekDay></WeekDays>
    </WorkWeek></WorkWeeks></Calendar></Calendars>
  <Tasks><Task><UID>0</UID><Name>Options</Name><Priority>800</Priority><OutlineLevel>0</OutlineLevel></Task>
    <Task><UID>1</UID><Name>Review</Name><CreateDate>2026-08-01T10:30:00</CreateDate><Contact>Dana</Contact>
    <OutlineLevel>1</OutlineLevel><Duration>PT16H0M0S</Duration><Milestone>1</Milestone>
    <Hyperlink>Spec</Hyperlink><HyperlinkAddress>https://example.com/spec</HyperlinkAddress>
    <HideBar>1</HideBar><Rollup>1</Rollup></Task></Tasks>
  <Resources><Resource><UID>1</UID><Name>Steel</Name><Type>0</Type><MaterialLabel>t</MaterialLabel>
    <IsGeneric>1</IsGeneric><IsInactive>1</IsInactive><BookingType>1</BookingType>
    <ExtendedAttribute><FieldID>205520904</FieldID><Value>North</Value></ExtendedAttribute></Resource></Resources>
  <Assignments><Assignment><UID>1</UID><TaskUID>1</TaskUID><ResourceUID>1</ResourceUID><Delay>4800</Delay>
    <Notes>Order early</Notes><Units>1</Units></Assignment></Assignments>
</Project>"#;

    #[test]
    fn the_options_and_the_new_fields_are_read_as_project_wrote_them() {
        let project = from_xml(WITH_OPTIONS).unwrap();
        assert_eq!((project.subject.as_str(), project.manager.as_str()), ("Refit", "M. Lead"));
        assert_eq!(project.priority, 800, "the project's priority is its summary row's");
        let o = &project.options;
        assert_eq!(o.fiscal_year_starts, 4);
        assert!(o.fiscal_year_uses_starting_year);
        assert_eq!(o.default_start_time, NaiveTime::from_hms_opt(9, 0, 0).unwrap());
        assert_eq!(o.default_end_time, NaiveTime::from_hms_opt(18, 0, 0).unwrap());
        assert_eq!((o.minutes_per_day, o.minutes_per_week, o.days_per_month), (450, 2250, 21));
        assert_eq!(o.default_task_type, TaskType::FixedWork);
        assert_eq!(o.default_fixed_cost_accrual, AccrueAt::End);
        assert_eq!((o.default_standard_rate, o.default_overtime_rate), (55.5, 80.0));
        assert!(!o.actual_costs_calculated, "editable actual costs means typed");
        assert!(!o.honor_constraints);
        assert!(o.multiple_critical_paths && o.new_tasks_effort_driven && o.autolink);
        assert!(!o.split_in_progress);
        assert_eq!(o.week_starts_on, 6, "Sunday, counted from Monday");
        assert!(o.move_completed_back);
        assert_eq!(o.earned_value_baseline, 3);
        assert_eq!(o.default_earned_value_method, EarnedValueMethod::PhysicalPercentComplete);

        let christmas = &project.calendar.exceptions[0];
        assert_eq!(christmas.from, christmas.to, "one day per occurrence");
        assert_eq!(
            christmas.recurrence,
            Some(ExceptionRecurrence {
                pattern: RecurrencePattern::YearlyOnDate { month: 12, day: 25 },
                end: RecurrenceEnd::After(5),
            })
        );
        let summer = &project.calendar.work_weeks[0];
        assert_eq!(summer.name, "Summer");
        assert!(!summer.week[4].is_working(), "Friday off");
        assert!(summer.week[0].is_working(), "a day it leaves out keeps the calendar's hours");

        let review = &project.tasks[0];
        assert_eq!(review.duration_minutes, 960, "a marked milestone keeps its length");
        assert!(review.marked_milestone && review.hide_bar && review.rollup);
        assert_eq!(review.contact, "Dana");
        assert!(review.created.is_some());
        let link = review.hyperlink.as_ref().expect("a hyperlink");
        assert_eq!((link.text.as_str(), link.address.as_str()), ("Spec", "https://example.com/spec"));

        let steel = &project.resources[0];
        assert_eq!(steel.material_label, "t");
        assert!(steel.generic && !steel.active);
        assert_eq!(steel.booking, BookingType::Proposed);
        assert_eq!(steel.custom.get(&Slot::new(CustomKind::Text, 1)).map(String::as_str), Some("North"));

        let booking = &review.assignments[0];
        assert_eq!(booking.delay_minutes, 480, "tenths of a minute");
        assert_eq!(review.assignment_notes.get(&steel.id).map(String::as_str), Some("Order early"));
    }

    #[test]
    fn a_file_without_options_reads_as_this_models_defaults() {
        // Old files and files from other tools say nothing about the options,
        // and nothing must then change how the plan schedules.
        let project = from_xml(SAMPLE).unwrap();
        assert!(project.options.is_default());
        assert!(project.resources.iter().all(|r| r.active && !r.generic));
        assert!(project.tasks.iter().all(|t| !t.marked_milestone && !t.hide_bar && t.hyperlink.is_none()));
    }

    #[test]
    fn a_non_project_xml_file_is_refused() {
        let error = from_xml("<?xml version=\"1.0\"?><catalogue><book/></catalogue>").unwrap_err();
        assert!(matches!(error, ImportError::NotMspdi));
    }

    #[test]
    fn open_reads_mpx_and_delimited_text_as_well_as_xml() {
        let dir = std::env::temp_dir().join(format!("aop-mspdi-open-{}", std::process::id()));
        alterion_fs::create_dir_all(&dir).unwrap();

        let mpx = dir.join("plan.mpx");
        alterion_fs::write(&mpx, "MPX,Microsoft Project for Windows,4.0,ANSI\r\n61,Name,Duration\r\n70,Design,3d\r\n").unwrap();
        let project = open(&mpx).expect("an MPX file opens");
        assert!(project.tasks.iter().any(|t| t.name == "Design"));

        let csv = dir.join("plan.csv");
        alterion_fs::write(&csv, "Name,Duration\nBuild,2 days\n").unwrap();
        let project = open(&csv).expect("a CSV file opens");
        assert!(project.tasks.iter().any(|t| t.name == "Build"));

        alterion_fs::remove_dir_all(&dir).ok();
    }
}

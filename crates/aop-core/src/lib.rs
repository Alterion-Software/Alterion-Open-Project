//! Scheduling core for Alterion Open Project.
//!
//! This crate holds the plan and the maths and knows nothing about the user
//! interface, so the critical path engine can be exercised entirely from tests.

pub mod agile;
pub mod assignment;
pub mod barstyle;
pub mod availability;
pub mod baselines;
pub mod best_practice;
pub mod calendar;
pub mod command;
pub mod compare;
pub mod cost;
pub mod custom;
pub mod draw;
pub mod duration;
pub mod earned_value;
pub mod effective;
pub mod excel;
pub mod fields;
pub mod filter;
pub mod flow;
pub mod formula;
pub mod grouping;
pub mod holidays;
pub mod history;
pub mod issues;
pub mod leveling;
pub mod model;
pub mod mpp;
pub mod mpp_write;
pub mod mpp_extras;
pub mod parity;
pub mod patch;
pub mod mspdi;
pub mod mspdi_write;
pub mod organizer;
pub mod outlook;
pub mod outline_code;
pub mod pdf;
pub mod xps;
pub mod persist;
pub mod pert;
pub mod pool;
pub mod recurrence;
pub mod reports;
pub mod risk;
pub mod schedule;
pub mod sheet;
pub mod spelling;
pub mod sprint_fit;
pub mod subproject;
pub mod tables;
pub mod templates;
pub mod textstyle;
pub mod update;
pub mod versions;
pub mod view;
pub mod visual_reports;

pub use calendar::{CalendarException, DayShifts, Shift, WorkCalendar};
pub use effective::{effective_calendar, resource_calendar, EffectiveCalendars};
pub use fields::{Align, Field, FieldGroup};
pub use duration::{
    format_duration, format_duration_flagged, format_duration_with, format_work, parse_duration,
    parse_duration_in, parse_duration_with, DurationUnit, DurationUnits,
};
pub use model::{
    Assignment, BarStyles, Baseline, CalendarTarget, ConstraintType, Link, LinkType, Project,
    Resource, ResourceId, ResourceKind, ScheduleFrom, Scheduled, Task, TaskId, TaskMode,
};
pub use parity::{
    AccrueAt, AvailabilityPeriod, BookingType, CodeCharacters, CodeMaskLevel,
    ExceptionRecurrence, Hyperlink, InterimPlan, LagFormat, OutlineCodeDefinition,
    OutlineCodeValue, ProjectOptions, RateEntry, RateTable, Recurrence, RecurrenceEnd,
    RecurrencePattern, TaskSegment, TaskType, WbsMask, WeekOfMonth, WorkContour, WorkWeek,
    BASELINE_COUNT, DEFAULT_PRIORITY, INTERIM_COUNT, MAX_PRIORITY, RATE_TABLE_COUNT,
};
pub use mspdi::ImportError;
pub use mspdi_write::ExportError as ProjectXmlError;
pub use persist::{FileError, FILE_EXTENSION, FILE_TYPE_NAME};
pub use schedule::{
    apply_remedy, critical_path, critical_path_duration_minutes, critical_path_span_minutes,
    critical_paths, critical_reason, diagnose, schedule, CriticalChain,
    CriticalStep, Overallocation, Remedy, ScheduleError,
    ScheduleReport,
};

/// Working minutes in one hour, day, week and month.
///
/// These mirror the Microsoft Project defaults, where a "day" of duration means
/// eight hours of work rather than twenty-four hours of wall clock.
pub const MINUTES_PER_HOUR: i64 = 60;
pub const MINUTES_PER_DAY: i64 = 8 * MINUTES_PER_HOUR;
pub const MINUTES_PER_WEEK: i64 = 5 * MINUTES_PER_DAY;
pub const MINUTES_PER_MONTH: i64 = 20 * MINUTES_PER_DAY;

/// Product name shown in the title bar and the Backstage view.
pub const APP_NAME: &str = "Alterion Open Project";

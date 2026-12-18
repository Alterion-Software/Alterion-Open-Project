//! Writing a plan as Microsoft Project XML.
//!
//! The other half of `mspdi`. Project's own `.mpp` is an undocumented binary,
//! so MSPDI is the only honest route into Project: it opens a `.xml` with
//! File -> Open, gets a real editable plan, and can save it as `.mpp` itself.
//!
//! Two things govern what is written here. The first is `mspdi`'s reader,
//! which is the working specification of what has to survive: anything it
//! parses is written, so a plan can go out and come back. The second is the
//! Project Data Interchange schema, whose element order is a `xsd:sequence`
//! rather than a set. Project reports nothing useful when it refuses a file,
//! so the order below follows the schema exactly and is not to be rearranged
//! for tidiness.

use std::collections::HashMap;
use std::fmt::Display;
use std::io;

use chrono::{NaiveDateTime, NaiveTime};
use quick_xml::Writer;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};

use crate::calendar::{CalendarException, DayShifts, WorkCalendar};
use crate::earned_value::EarnedValueMethod;
use crate::custom::{CustomKind, Slot};
use crate::model::{
    Baseline, ConstraintType, LinkType, Project, Resource, ResourceId, ResourceKind, ScheduleFrom,
    Task, TaskMode,
};
use crate::mspdi::{
    accrue_code, code_characters_code, contour_code, custom_field_id, custom_value_out,
    exception_codes, outline_code_field_id, resource_custom_field_id, task_type_code,
    week_start_code, LAG_DAYS, LAG_ELAPSED_DAYS, LAG_PERCENT,
};
use crate::parity::{
    BookingType, CodeMaskLevel, Hyperlink, LagFormat, OutlineCodeDefinition, ProjectOptions,
    RecurrenceEnd, WorkContour, WorkWeek, BASELINE_COUNT, DEFAULT_PRIORITY,
};
use crate::MINUTES_PER_DAY;

#[derive(Debug)]
pub enum ExportError {
    Io(io::Error),
    /// The document was built but is not valid UTF-8, which can only happen if
    /// the writer itself is wrong.
    Encoding(String),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExportError::Io(error) => write!(f, "{error}"),
            ExportError::Encoding(detail) => {
                write!(f, "The Project XML could not be written: {detail}")
            }
        }
    }
}

impl std::error::Error for ExportError {}

impl From<io::Error> for ExportError {
    fn from(error: io::Error) -> Self {
        ExportError::Io(error)
    }
}

/// The namespace Project writes on the root element and looks for on the way
/// back in. Not the schema's own target namespace, which carries a year.
const NAMESPACE: &str = "http://schemas.microsoft.com/project";

/// Project 2010, the version this document claims to have been saved by.
///
/// Not 2007, because two of the things the plan has to carry, whether a task
/// is active and whether it is scheduled by hand, arrived in 2010 and are not
/// in the 2007 schema at all. A schema sequence only ever grows at the end, so
/// those two are written last in the task, after everything 2007 knows about.
const SAVE_VERSION: u32 = 14;

/// `DurationFormat` code for days, and what Project adds to any format code
/// for the question mark it shows on an estimated duration: days estimated
/// is 39.
const FORMAT_DAYS: u32 = 7;
const FORMAT_ESTIMATED: u32 = 32;

/// The first and last moments Project's rate tables and availability know.
/// A rate table's first row runs from the one and its last row to the other.
const START_OF_TIME: &str = "1984-01-01T00:00:00";
const END_OF_TIME: &str = "2049-12-31T23:59:00";


/// `StandardRateFormat` and `OvertimeRateFormat`: per hour, which is what a
/// rate in this model means.
const RATE_PER_HOUR: u32 = 2;

/// `WorkFormat`: hours.
const WORK_FORMAT_HOURS: u32 = 2;

/// A calendar exception written as a single non-recurring run of days.
const EXCEPTION_TYPE_DAILY: u32 = 1;

/// The schema allows no more than five working times on one day.
const MAX_WORKING_TIMES: usize = 5;

/// Write a plan to a file as Project XML.
pub fn save(path: &std::path::Path, project: &Project) -> Result<(), ExportError> {
    let xml = to_xml(project)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        alterion_fs::create_dir_all(parent)?;
    }
    alterion_fs::write(path, xml)?;
    Ok(())
}

/// Render a plan as a Project XML document.
///
/// Separate from `save` because it is the whole of the work and none of the
/// side effects, which is what the round trip tests exercise.
pub fn to_xml(project: &Project) -> Result<String, ExportError> {
    let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
    write_document(&mut writer, project)?;
    String::from_utf8(writer.into_inner()).map_err(|e| ExportError::Encoding(e.to_string()))
}

// ------------------------------------------------------------- identity

/// Which UID everything is written under.
///
/// MSPDI refers to a task by `UID` rather than by row, and a link names both
/// ends, so the same answer has to come out everywhere. The plan's own ids are
/// unique and non-zero, so they are used directly; the map exists for the one
/// case they are not, since UID 0 is reserved for the project summary row and
/// a task written under it would be dropped on the way back in.
struct Ids {
    tasks: HashMap<crate::model::TaskId, u32>,
    resources: HashMap<ResourceId, u32>,
}

impl Ids {
    fn build(project: &Project) -> Self {
        let mut tasks = HashMap::new();
        let mut spare = project
            .tasks
            .iter()
            .map(|task| task.id)
            .max()
            .unwrap_or(0)
            .max(1);
        for task in &project.tasks {
            let uid = if task.id == 0 {
                spare += 1;
                spare
            } else {
                task.id
            };
            tasks.insert(task.id, uid);
        }

        let mut resources = HashMap::new();
        let mut spare = project
            .resources
            .iter()
            .map(|resource| resource.id)
            .max()
            .unwrap_or(0)
            .max(1);
        for resource in &project.resources {
            let uid = if resource.id == 0 {
                spare += 1;
                spare
            } else {
                resource.id
            };
            resources.insert(resource.id, uid);
        }

        Self { tasks, resources }
    }
}

/// Every calendar the file will hold, and the UID each one answers to.
///
/// This model keeps a person's own time off on the person rather than in the
/// calendar library, because leave is not something the organisation shares.
/// MSPDI has no such place, so one is made here: a derived calendar naming the
/// person, based on whichever library calendar they follow and listing nothing
/// but their exceptions. Leaving its `WeekDays` out is what makes it derived
/// rather than a base, and is what lets the reader unpick it again.
struct Calendars<'a> {
    /// In write order, so UIDs come out in the order they were handed out.
    entries: Vec<CalendarEntry<'a>>,
    project_uid: u32,
    by_name: HashMap<&'a str, u32>,
    personal: HashMap<ResourceId, u32>,
}

struct CalendarEntry<'a> {
    uid: u32,
    name: &'a str,
    /// `None` for a person's own calendar, which states only its exceptions.
    week: Option<&'a [DayShifts]>,
    exceptions: &'a [CalendarException],
    /// The calendar this one is derived from, or `None` for a base.
    base: Option<u32>,
    work_weeks: &'a [WorkWeek],
    /// The calendar a recurring exception's dates are counted on, for the
    /// last day of a series that ends after a number of occurrences.
    counted_on: &'a WorkCalendar,
}

impl<'a> Calendars<'a> {
    fn build(project: &'a Project) -> Self {
        let mut entries = Vec::new();
        let mut by_name: HashMap<&str, u32> = HashMap::new();
        let mut next = 1u32;

        let project_uid = next;
        next += 1;
        by_name.insert(project.calendar.name.as_str(), project_uid);
        entries.push(CalendarEntry {
            uid: project_uid,
            name: project.calendar.name.as_str(),
            week: Some(project.calendar.week.as_slice()),
            exceptions: project.calendar.exceptions.as_slice(),
            base: None,
            work_weeks: project.calendar.work_weeks.as_slice(),
            counted_on: &project.calendar,
        });

        for calendar in &project.calendars {
            let uid = next;
            next += 1;
            // Two library calendars cannot normally share a name, but a plan
            // that has been through a merge could; the first keeps the name so
            // anything pointing at it still resolves, and the second is still
            // written so its content is not lost.
            by_name.entry(calendar.name.as_str()).or_insert(uid);
            entries.push(CalendarEntry {
                uid,
                name: calendar.name.as_str(),
                week: Some(calendar.week.as_slice()),
                exceptions: calendar.exceptions.as_slice(),
                base: None,
                work_weeks: calendar.work_weeks.as_slice(),
                counted_on: calendar,
            });
        }

        let mut personal = HashMap::new();
        for resource in &project.resources {
            if resource.calendar_exceptions.is_empty() {
                continue;
            }
            let uid = next;
            next += 1;
            personal.insert(resource.id, uid);
            entries.push(CalendarEntry {
                uid,
                name: resource.name.as_str(),
                week: None,
                exceptions: resource.calendar_exceptions.as_slice(),
                base: Some(
                    by_name
                        .get(resource.base_calendar.as_str())
                        .copied()
                        .unwrap_or(project_uid),
                ),
                work_weeks: &[],
                counted_on: project.calendar_or_project(&resource.base_calendar),
            });
        }

        Self {
            entries,
            project_uid,
            by_name,
            personal,
        }
    }

    /// The UID a named calendar answers to, falling back to the project's for
    /// a name the library has lost. That is the same fallback
    /// `Project::calendar_or_project` makes, so the file says what the plan
    /// meant rather than what it happened to have written down.
    fn named(&self, name: &str) -> u32 {
        if name.trim().is_empty() {
            return self.project_uid;
        }
        self.by_name
            .get(name)
            .copied()
            .unwrap_or(self.project_uid)
    }

    /// The calendar a person keeps to: their own if they have time off of
    /// their own, otherwise whichever base they follow.
    fn for_resource(&self, resource: &Resource) -> u32 {
        self.personal
            .get(&resource.id)
            .copied()
            .unwrap_or_else(|| self.named(&resource.base_calendar))
    }
}

// --------------------------------------------------------------- writing

type Xml = Writer<Vec<u8>>;

fn open(w: &mut Xml, name: &str) -> io::Result<()> {
    w.write_event(Event::Start(BytesStart::new(name)))
}

fn open_with(w: &mut Xml, name: &str, attribute: (&str, &str)) -> io::Result<()> {
    let mut tag = BytesStart::new(name);
    tag.push_attribute(attribute);
    w.write_event(Event::Start(tag))
}

fn close(w: &mut Xml, name: &str) -> io::Result<()> {
    w.write_event(Event::End(BytesEnd::new(name)))
}

/// A text element. `BytesText::new` escapes, which is the whole reason this
/// module builds XML rather than formatting strings: a task name is free text
/// and routinely holds `&`, `<`, quotes and newlines.
fn text(w: &mut Xml, name: &str, value: &str) -> io::Result<()> {
    w.create_element(name)
        .write_text_content(BytesText::new(value))?;
    Ok(())
}

/// A text element, written only when there is something to say. MSPDI omits
/// what holds its default, and so does this.
fn text_if(w: &mut Xml, name: &str, value: &str) -> io::Result<()> {
    if value.trim().is_empty() {
        return Ok(());
    }
    text(w, name, value)
}

fn number(w: &mut Xml, name: &str, value: impl Display) -> io::Result<()> {
    text(w, name, &value.to_string())
}

/// A decimal, written so it reads back as the same number.
fn decimal(w: &mut Xml, name: &str, value: f64) -> io::Result<()> {
    let value = if value.is_finite() { value } else { 0.0 };
    text(w, name, &format!("{value}"))
}

fn flag(w: &mut Xml, name: &str, value: bool) -> io::Result<()> {
    text(w, name, if value { "1" } else { "0" })
}

/// MSPDI writes a moment as local time with no zone and no fraction.
fn datetime(w: &mut Xml, name: &str, value: NaiveDateTime) -> io::Result<()> {
    text(w, name, &value.format("%Y-%m-%dT%H:%M:%S").to_string())
}

fn datetime_if(w: &mut Xml, name: &str, value: Option<NaiveDateTime>) -> io::Result<()> {
    match value {
        Some(value) => datetime(w, name, value),
        None => Ok(()),
    }
}

fn time(w: &mut Xml, name: &str, value: NaiveTime) -> io::Result<()> {
    text(w, name, &value.format("%H:%M:%S").to_string())
}

/// MSPDI writes a duration as an ISO 8601 period.
///
/// Always as hours and minutes, never as days: the reader has to guess how
/// long a day is when it sees `P1D`, and eight hours written as `PT8H0M0S`
/// leaves it nothing to guess at.
fn iso_duration(minutes: i64) -> String {
    let minutes = minutes.max(0);
    format!("PT{}H{}M0S", minutes / 60, minutes % 60)
}

fn duration(w: &mut Xml, name: &str, minutes: i64) -> io::Result<()> {
    text(w, name, &iso_duration(minutes))
}

// ------------------------------------------------------------- the plan

fn write_document(w: &mut Xml, project: &Project) -> io::Result<()> {
    w.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), Some("yes"))))?;

    let ids = Ids::build(project);
    let calendars = Calendars::build(project);
    let codes = CodeTables::build(project);

    open_with(w, "Project", ("xmlns", NAMESPACE))?;
    write_header(w, project, &calendars, &codes)?;
    write_calendars(w, &calendars)?;
    write_tasks(w, project, &ids, &calendars, &codes)?;
    write_resources(w, project, &ids, &calendars, &codes)?;
    write_assignments(w, project, &ids)?;
    close(w, "Project")?;
    Ok(())
}

fn write_header(
    w: &mut Xml,
    project: &Project,
    calendars: &Calendars,
    codes: &CodeTables,
) -> io::Result<()> {
    let options = &project.options;
    number(w, "SaveVersion", SAVE_VERSION)?;
    text(w, "Name", &project.name)?;
    text(w, "Title", &project.name)?;
    text_if(w, "Subject", &project.subject)?;
    text_if(w, "Category", &project.category)?;
    text_if(w, "Company", &project.company)?;
    text_if(w, "Manager", &project.manager)?;
    text_if(w, "Author", &project.author)?;
    flag(
        w,
        "ScheduleFromStart",
        project.schedule_from == ScheduleFrom::ProjectStartDate,
    )?;
    datetime(w, "StartDate", project.start_date)?;
    datetime(w, "FinishDate", project.finish_date)?;
    number(w, "FYStartDate", options.fiscal_year_starts.clamp(1, 12))?;
    // Project states this limit in whole days.
    number(w, "CriticalSlackLimit", project.critical_slack_minutes / MINUTES_PER_DAY)?;
    number(w, "CurrencyDigits", 2)?;
    text_if(w, "CurrencySymbol", &project.currency_symbol)?;
    // Required by the schema even though this model has only a symbol, and a
    // symbol is not a code. Project shows the symbol, so the code costs
    // nothing but has to be there.
    text(w, "CurrencyCode", currency_code(&project.currency_symbol))?;
    // The app writes money as symbol then amount, with no space between.
    number(w, "CurrencySymbolPosition", 0)?;
    number(w, "CalendarUID", calendars.project_uid)?;

    // When a date typed without a time starts and finishes, so Project
    // agrees with this plan about what such a date means. Options left
    // untouched follow the project calendar's own day, as they always have.
    let (start, finish) = default_times(project);
    time(w, "DefaultStartTime", start)?;
    time(w, "DefaultFinishTime", finish)?;

    // Duration in this engine is working time, and these three are what turn
    // a period back into a number of days on the other side. Exporting a
    // duration without them produces a plan that says the wrong thing.
    number(w, "MinutesPerDay", options.minutes_per_day)?;
    number(w, "MinutesPerWeek", options.minutes_per_week)?;
    number(w, "DaysPerMonth", options.days_per_month)?;

    number(w, "DefaultTaskType", task_type_code(options.default_task_type))?;
    number(w, "DefaultFixedCostAccrual", accrue_code(options.default_fixed_cost_accrual))?;
    decimal(w, "DefaultStandardRate", options.default_standard_rate)?;
    decimal(w, "DefaultOvertimeRate", options.default_overtime_rate)?;
    number(w, "DurationFormat", FORMAT_DAYS)?;
    number(w, "WorkFormat", WORK_FORMAT_HOURS)?;
    // Editable actual costs is Project's name for the opposite of "actual
    // costs are always calculated by Project".
    flag(w, "EditableActualCosts", !options.actual_costs_calculated)?;
    flag(w, "HonorConstraints", options.honor_constraints)?;
    number(w, "EarnedValueMethod", earned_value_code(options.default_earned_value_method))?;
    flag(w, "MultipleCriticalPaths", options.multiple_critical_paths)?;
    flag(w, "NewTasksEffortDriven", options.new_tasks_effort_driven)?;
    flag(w, "SplitsInProgressTasks", options.split_in_progress)?;
    flag(w, "FiscalYearStart", options.fiscal_year_uses_starting_year)?;
    number(w, "WeekStartDay", week_start_code(options.week_starts_on))?;
    flag(w, "MoveCompletedEndsBack", options.move_completed_back)?;
    flag(w, "MoveRemainingStartsBack", options.and_move_remaining_back)?;
    flag(w, "MoveRemainingStartsForward", project.move_remaining_to_status_date)?;
    flag(w, "MoveCompletedEndsForward", options.and_move_completed_forward)?;
    number(w, "BaselineForEarnedValue", options.earned_value_baseline)?;
    datetime_if(w, "StatusDate", project.status_date)?;
    datetime(w, "CurrentDate", project.current_date)?;
    flag(w, "Autolink", options.autolink)?;
    number(w, "DefaultTaskEVMethod", earned_value_code(options.default_earned_value_method))?;
    write_outline_codes(w, codes)?;
    write_wbs_mask(w, project)?;
    write_field_definitions(w, project)?;
    Ok(())
}

// ------------------------------------------------------- definitions

/// Every outline code's lookup table as it will be written, with the ids
/// rows refer to their values by.
///
/// The file names a task's or resource's code value by its ValueID in the
/// table, so a value nobody listed has to be added for the row to say it.
/// Project does the same when a value is typed into a code that allows
/// values outside the table.
struct CodeTables<'a> {
    tables: Vec<CodeTable<'a>>,
}

/// One definition's table as written, in plan order.
struct CodeTable<'a> {
    definition: &'a OutlineCodeDefinition,
    /// Each value's whole code and description. The id it is written under
    /// is its position plus one.
    values: Vec<(String, String)>,
    ids: HashMap<String, usize>,
}

impl<'a> CodeTables<'a> {
    fn build(project: &'a Project) -> Self {
        let tables = project
            .outline_codes
            .iter()
            .map(|definition| {
                let mut values: Vec<(String, String)> = Vec::new();
                let mut ids: HashMap<String, usize> = HashMap::new();
                let mut add = |code: &str, description: &str| {
                    if !code.is_empty() && !ids.contains_key(code) {
                        ids.insert(code.to_string(), values.len() + 1);
                        values.push((code.to_string(), description.to_string()));
                    }
                };
                for value in &definition.values {
                    add(&value.code, &value.description);
                }
                let used = project
                    .tasks
                    .iter()
                    .map(|task| &task.outline_codes)
                    .chain(project.resources.iter().map(|resource| &resource.outline_codes));
                for codes in used {
                    if let Some(code) = codes.get(&definition.number) {
                        add(code, "");
                    }
                }
                CodeTable { definition, values, ids }
            })
            .collect();
        Self { tables }
    }

    /// The ValueID a row's value of code `number` is written as.
    fn value_id(&self, number: u8, code: &str) -> Option<usize> {
        self.tables
            .iter()
            .find(|table| table.definition.number == number)
            .and_then(|table| table.ids.get(code).copied())
    }
}

/// The code one level above `code`, if the table holds it.
///
/// With a mask, the mask says where the levels split, and `outline_code`
/// knows how to read it. Without one the separator can be anything, so
/// every place a non-alphanumeric character could end a parent is tried,
/// longest first, which puts "EU.FR.02" under "EU.FR" rather than "EU".
fn parent_of<'s>(
    definition: &OutlineCodeDefinition,
    code: &'s str,
    ids: &HashMap<String, usize>,
) -> Option<(usize, &'s str)> {
    if !definition.mask.is_empty() {
        let parent = crate::outline_code::parent_code(definition, code)?;
        let id = *ids.get(&parent)?;
        let rest = code.get(parent.len()..)?;
        let segment = rest.trim_start_matches(|c: char| !c.is_alphanumeric());
        return Some((id, segment));
    }
    code.char_indices()
        .rev()
        .filter(|(_, c)| !c.is_alphanumeric())
        .find_map(|(at, c)| ids.get(&code[..at]).map(|&id| (id, &code[at + c.len_utf8()..])))
}

/// The outline codes the plan defines, each with its mask and lookup table.
///
/// The file keeps one level of a code per `<Value>`, pointing at its parent
/// by `ParentValueID`, where this model keeps whole codes.
fn write_outline_codes(w: &mut Xml, codes: &CodeTables) -> io::Result<()> {
    if codes.tables.is_empty() {
        return Ok(());
    }
    open(w, "OutlineCodes")?;
    for CodeTable { definition: code, values, ids } in &codes.tables {
        open(w, "OutlineCode")?;
        number(w, "FieldID", outline_code_field_id(code.number))?;
        text(w, "FieldName", &format!("Outline Code{}", code.number))?;
        text_if(w, "Alias", &code.alias)?;
        if !values.is_empty() {
            open(w, "Values")?;
            for (index, (value, description)) in values.iter().enumerate() {
                let (parent_id, segment) =
                    parent_of(code, value, ids).unwrap_or((0, value.as_str()));
                open(w, "Value")?;
                number(w, "ValueID", index + 1)?;
                number(w, "ParentValueID", parent_id)?;
                text(w, "Value", segment)?;
                text_if(w, "Description", description)?;
                close(w, "Value")?;
            }
            close(w, "Values")?;
        }
        flag(w, "LeafOnly", code.only_leaf_values)?;
        flag(w, "OnlyTableValuesAllowed", code.only_listed_values)?;
        write_masks(w, "Masks", "Mask", &code.mask)?;
        close(w, "OutlineCode")?;
    }
    close(w, "OutlineCodes")?;
    Ok(())
}

/// A task's or resource's outline code values, each as a reference into its
/// code's table. Task Outline Code N's FieldID is used for a resource too:
/// this plan has one set of codes shared by both.
fn write_row_codes(
    w: &mut Xml,
    codes: &std::collections::BTreeMap<u8, String>,
    tables: &CodeTables,
) -> io::Result<()> {
    for (&code, value) in codes {
        let Some(id) = tables.value_id(code, value) else {
            continue;
        };
        open(w, "OutlineCode")?;
        number(w, "FieldID", outline_code_field_id(code))?;
        number(w, "ValueID", id)?;
        close(w, "OutlineCode")?;
    }
    Ok(())
}

fn write_masks(w: &mut Xml, outer: &str, inner: &str, levels: &[CodeMaskLevel]) -> io::Result<()> {
    if levels.is_empty() {
        return Ok(());
    }
    if !outer.is_empty() {
        open(w, outer)?;
    }
    for (index, level) in levels.iter().enumerate() {
        open(w, inner)?;
        number(w, "Level", index + 1)?;
        number(w, "Type", code_characters_code(level.characters))?;
        number(w, "Length", level.length)?;
        text(w, "Separator", &level.separator)?;
        close(w, inner)?;
    }
    if !outer.is_empty() {
        close(w, outer)?;
    }
    Ok(())
}

/// The WBS mask, when the plan has one. The default is plain outline
/// numbering, which is also what Project does with no mask, so it is left out.
fn write_wbs_mask(w: &mut Xml, project: &Project) -> io::Result<()> {
    if project.wbs_mask.is_default() {
        return Ok(());
    }
    open(w, "WBSMasks")?;
    flag(w, "VerifyUniqueCodes", false)?;
    flag(w, "GenerateCodes", true)?;
    text_if(w, "Prefix", &project.wbs_mask.prefix)?;
    // The levels sit directly inside WBSMasks, with no wrapper of their own.
    write_masks(w, "", "WBSMask", &project.wbs_mask.levels)?;
    close(w, "WBSMasks")?;
    Ok(())
}

/// The custom fields the plan has put to use: their names and lookup tables.
///
/// Rollups and indicators are not written. Project expresses both through
/// its own formula and graphical indicator settings, which this model does
/// not share, and a half-translated one would show the wrong thing.
fn write_field_definitions(w: &mut Xml, project: &Project) -> io::Result<()> {
    let used: Vec<_> = project
        .custom_fields
        .values()
        .filter(|field| field.is_in_use())
        .filter_map(|field| custom_field_id(field.slot).map(|id| (id, field)))
        .collect();
    if used.is_empty() {
        return Ok(());
    }
    open(w, "ExtendedAttributes")?;
    for (id, field) in used {
        open(w, "ExtendedAttribute")?;
        number(w, "FieldID", id)?;
        text(w, "FieldName", &field.slot.default_title())?;
        text_if(w, "Alias", &field.title)?;
        text_if(w, "Formula", &field.formula)?;
        if !field.lookup.is_empty() {
            flag(w, "RestrictValues", field.lookup_only)?;
            open(w, "ValueList")?;
            for (index, entry) in field.lookup.iter().enumerate() {
                open(w, "Value")?;
                number(w, "ID", index + 1)?;
                text(w, "Value", &entry.value)?;
                text_if(w, "Description", &entry.description)?;
                close(w, "Value")?;
            }
            close(w, "ValueList")?;
        }
        close(w, "ExtendedAttribute")?;
    }
    close(w, "ExtendedAttributes")?;
    Ok(())
}

/// The ISO 4217 code for a currency symbol.
///
/// `XXX` is the code for "no currency", and is the honest answer where the
/// symbol says nothing about which currency it is: `$` alone is a dozen of
/// them. Anything already written as a three letter code is taken at its word.
fn currency_code(symbol: &str) -> &str {
    let symbol = symbol.trim();
    match symbol {
        "£" => "GBP",
        "€" => "EUR",
        "¥" => "JPY",
        "₹" => "INR",
        "R" => "ZAR",
        "kr" => "SEK",
        "CHF" | "USD" | "GBP" | "EUR" | "JPY" | "AUD" | "CAD" | "NZD" | "INR" | "ZAR" => symbol,
        _ => "XXX",
    }
}

/// The default start and finish times the file states: the planner's own
/// once they have set them, otherwise the project calendar's day, which is
/// what every file said before the options existed.
fn default_times(project: &Project) -> (NaiveTime, NaiveTime) {
    let options = &project.options;
    let untouched = ProjectOptions::default();
    if options.default_start_time == untouched.default_start_time
        && options.default_end_time == untouched.default_end_time
    {
        default_day(&project.calendar)
    } else {
        (options.default_start_time, options.default_end_time)
    }
}

/// Project's EarnedValueMethod codes: 0 % Complete, 1 Physical % Complete.
fn earned_value_code(method: EarnedValueMethod) -> u8 {
    match method {
        EarnedValueMethod::PercentComplete => 0,
        EarnedValueMethod::PhysicalPercentComplete => 1,
    }
}

/// The first and last working moment of a normal day on this calendar, used
/// for the defaults Project applies to a date typed without a time.
fn default_day(calendar: &WorkCalendar) -> (NaiveTime, NaiveTime) {
    let fallback = (
        NaiveTime::from_hms_opt(8, 0, 0).unwrap_or_default(),
        NaiveTime::from_hms_opt(17, 0, 0).unwrap_or_default(),
    );
    let Some(day) = calendar.week.iter().find(|day| day.is_working()) else {
        return fallback;
    };
    let start = day.shifts.iter().map(|shift| shift.start).min();
    let finish = day.shifts.iter().map(|shift| shift.end).max();
    match (start, finish) {
        (Some(start), Some(finish)) => (start, finish),
        _ => fallback,
    }
}

// ------------------------------------------------------------ calendars

fn write_calendars(w: &mut Xml, calendars: &Calendars) -> io::Result<()> {
    open(w, "Calendars")?;
    for entry in &calendars.entries {
        write_calendar(w, entry)?;
    }
    close(w, "Calendars")?;
    Ok(())
}

fn write_calendar(w: &mut Xml, entry: &CalendarEntry) -> io::Result<()> {
    open(w, "Calendar")?;
    number(w, "UID", entry.uid)?;
    text(w, "Name", entry.name)?;
    flag(w, "IsBaseCalendar", entry.base.is_none())?;
    // Project writes -1 rather than omitting it when a calendar has no base.
    match entry.base {
        Some(base) => number(w, "BaseCalendarUID", base)?,
        None => number(w, "BaseCalendarUID", -1)?,
    }

    if let Some(week) = entry.week {
        open(w, "WeekDays")?;
        for (slot, day) in week.iter().enumerate().take(7) {
            write_weekday(w, slot, day)?;
        }
        close(w, "WeekDays")?;
    }

    if !entry.exceptions.is_empty() {
        open(w, "Exceptions")?;
        for exception in entry.exceptions {
            write_exception(w, exception, entry.counted_on)?;
        }
        close(w, "Exceptions")?;
    }

    if !entry.work_weeks.is_empty() {
        open(w, "WorkWeeks")?;
        for work_week in entry.work_weeks {
            open(w, "WorkWeek")?;
            open(w, "TimePeriod")?;
            if let Some(from) = work_week.from.and_hms_opt(0, 0, 0) {
                datetime(w, "FromDate", from)?;
            }
            if let Some(to) = work_week.to.and_hms_opt(23, 59, 0) {
                datetime(w, "ToDate", to)?;
            }
            close(w, "TimePeriod")?;
            text_if(w, "Name", &work_week.name)?;
            // Every day is stated, so the week reads the same whatever the
            // calendar's own week becomes later.
            open(w, "WeekDays")?;
            for (slot, day) in work_week.week.iter().enumerate().take(7) {
                write_weekday(w, slot, day)?;
            }
            close(w, "WeekDays")?;
            close(w, "WorkWeek")?;
        }
        close(w, "WorkWeeks")?;
    }

    close(w, "Calendar")?;
    Ok(())
}

/// MSPDI numbers weekdays from Sunday; `WorkCalendar` counts from Monday.
fn day_type(slot: usize) -> u32 {
    ((slot as u32 + 1) % 7) + 1
}

fn write_weekday(w: &mut Xml, slot: usize, day: &DayShifts) -> io::Result<()> {
    open(w, "WeekDay")?;
    number(w, "DayType", day_type(slot))?;
    let working = day.is_working();
    flag(w, "DayWorking", working)?;
    if working {
        write_working_times(w, day)?;
    }
    close(w, "WeekDay")?;
    Ok(())
}

fn write_working_times(w: &mut Xml, day: &DayShifts) -> io::Result<()> {
    open(w, "WorkingTimes")?;
    for shift in day
        .shifts
        .iter()
        .filter(|shift| shift.end > shift.start)
        .take(MAX_WORKING_TIMES)
    {
        open(w, "WorkingTime")?;
        time(w, "FromTime", shift.start)?;
        time(w, "ToTime", shift.end)?;
        close(w, "WorkingTime")?;
    }
    close(w, "WorkingTimes")?;
    Ok(())
}

fn write_exception(w: &mut Xml, exception: &CalendarException, counted_on: &WorkCalendar) -> io::Result<()> {
    open(w, "Exception")?;
    // A plain exception is a run of dates stated once. A recurring one states
    // the range its series runs over and, when it stops after a count, the
    // count, which is what Project reads first.
    let (by_count, occurrences, last) = match exception.recurrence {
        None => (false, 1, exception.to),
        Some(recurrence) => {
            let last = match recurrence.end {
                RecurrenceEnd::Until(until) => until,
                RecurrenceEnd::After(_) => counted_on
                    .exception_spans(exception)
                    .last()
                    .map_or(exception.to, |span| span.1),
            };
            match recurrence.end {
                RecurrenceEnd::After(count) => (true, count.max(1), last),
                RecurrenceEnd::Until(_) => (false, counted_on.exception_spans(exception).len().max(1) as u32, last),
            }
        }
    };
    flag(w, "EnteredByOccurrences", by_count)?;
    open(w, "TimePeriod")?;
    if let Some(from) = exception.from.and_hms_opt(0, 0, 0) {
        datetime(w, "FromDate", from)?;
    }
    // Project writes the last minute of the closing day, not midnight, so the
    // day itself is inside the range rather than just up against it.
    if let Some(to) = last.and_hms_opt(23, 59, 0) {
        datetime(w, "ToDate", to)?;
    }
    close(w, "TimePeriod")?;
    number(w, "Occurrences", occurrences)?;
    text(w, "Name", &exception.name)?;
    match exception.recurrence {
        None => number(w, "Type", EXCEPTION_TYPE_DAILY)?,
        Some(recurrence) => {
            let codes = exception_codes(recurrence.pattern);
            number(w, "Type", codes.kind)?;
            for (name, value) in [
                ("Period", codes.period),
                ("DaysOfWeek", codes.days_of_week.map(u16::from)),
                ("MonthItem", codes.month_item.map(u16::from)),
                ("MonthPosition", codes.month_position.map(u16::from)),
                ("Month", codes.month.map(u16::from)),
                ("MonthDay", codes.month_day.map(u16::from)),
            ] {
                if let Some(value) = value {
                    number(w, name, value)?;
                }
            }
        }
    }
    let working = exception.shifts.is_working();
    flag(w, "DayWorking", working)?;
    if working {
        write_working_times(w, &exception.shifts)?;
    }
    close(w, "Exception")?;
    Ok(())
}

// ---------------------------------------------------------------- tasks

fn constraint_code(constraint: ConstraintType) -> u32 {
    match constraint {
        ConstraintType::AsSoonAsPossible => 0,
        ConstraintType::AsLateAsPossible => 1,
        ConstraintType::MustStartOn => 2,
        ConstraintType::MustFinishOn => 3,
        ConstraintType::StartNoEarlierThan => 4,
        ConstraintType::StartNoLaterThan => 5,
        ConstraintType::FinishNoEarlierThan => 6,
        ConstraintType::FinishNoLaterThan => 7,
    }
}

fn link_code(kind: LinkType) -> u32 {
    match kind {
        LinkType::FF => 0,
        LinkType::FS => 1,
        LinkType::SF => 2,
        LinkType::SS => 3,
    }
}

fn write_tasks(
    w: &mut Xml,
    project: &Project,
    ids: &Ids,
    calendars: &Calendars,
    codes: &CodeTables,
) -> io::Result<()> {
    // A link names its successor, and the file lists it under that successor,
    // so the links are bucketed once rather than scanned per task: a plan of
    // any size otherwise pays for every task against every link.
    let mut incoming: HashMap<crate::model::TaskId, Vec<&crate::model::Link>> = HashMap::new();
    for link in &project.links {
        incoming.entry(link.successor).or_default().push(link);
    }

    open(w, "Tasks")?;
    write_project_summary(w, project)?;
    // One pass for every code, the typed ones and the generated ones.
    let wbs = crate::outline_code::wbs_codes(project);
    let plan = PlanTables { project, ids, calendars, codes };
    for (index, task) in project.tasks.iter().enumerate() {
        let uid = ids.tasks.get(&task.id).copied().unwrap_or(index as u32 + 1);
        write_task(
            w,
            &plan,
            index,
            task,
            uid,
            incoming.get(&task.id).map(Vec::as_slice).unwrap_or(&[]),
            wbs.get(index).map(String::as_str).unwrap_or_default(),
        )?;
    }
    close(w, "Tasks")?;
    Ok(())
}

/// What every task's entry is written against: the plan and the tables
/// worked out once for the whole file.
#[derive(Clone, Copy)]
struct PlanTables<'a> {
    project: &'a Project,
    ids: &'a Ids,
    calendars: &'a Calendars<'a>,
    codes: &'a CodeTables<'a>,
}

fn write_task(
    w: &mut Xml,
    plan: &PlanTables,
    index: usize,
    task: &Task,
    uid: u32,
    incoming: &[&crate::model::Link],
    wbs: &str,
) -> io::Result<()> {
    let PlanTables { project, ids, calendars, codes } = *plan;
    let summary = project.is_summary(index);
    let manual = task.mode == TaskMode::Manual;

    open(w, "Task")?;
    number(w, "UID", uid)?;
    // ID is the row, UID is the identity. Links use the latter.
    number(w, "ID", index + 1)?;
    text(w, "Name", &task.name)?;
    number(w, "Type", task_type_code(task.task_type))?;
    datetime_if(w, "CreateDate", task.created)?;
    text_if(w, "Contact", &task.contact)?;
    // The default numbering here ends each code in a stop, which Project's
    // own never does, so a generated one goes without it.
    let wbs = if task.wbs_code.is_empty() && project.wbs_mask.is_default() {
        wbs.trim_end_matches('.')
    } else {
        wbs
    };
    text(w, "WBS", wbs)?;
    // MSPDI counts outline levels from one, this model counts from zero.
    number(w, "OutlineLevel", task.outline_level as u32 + 1)?;
    number(w, "Priority", task.priority)?;

    // A manually scheduled task's start is the planner's answer rather than
    // the scheduler's, and is the one Project has to be given.
    let start = match (manual, task.manual_start) {
        (true, Some(start)) => start,
        _ => task.scheduled.start,
    };
    datetime(w, "Start", start)?;
    datetime(w, "Finish", task.scheduled.finish)?;
    duration(w, "Duration", task.duration_minutes)?;
    // Days, or elapsed days for a duration in wall-clock time, with
    // Project's estimated forms being the same unit plus 32. The Duration
    // itself is minutes either way, working or wall-clock as the format says.
    let format = if task.elapsed_duration { LAG_ELAPSED_DAYS as u32 } else { FORMAT_DAYS };
    number(
        w,
        "DurationFormat",
        if task.estimated { format + FORMAT_ESTIMATED } else { format },
    )?;
    duration(w, "Work", task.scheduled.work_minutes)?;
    datetime_if(w, "Stop", task.stop)?;
    datetime_if(w, "Resume", task.resume)?;
    flag(w, "EffortDriven", task.effort_driven)?;
    // Only the flag: MSPDI has no element for the pattern a recurring task
    // was made from, so Project reads the occurrences as ordinary subtasks.
    if task.recurrence.is_some() {
        flag(w, "Recurring", true)?;
    }
    flag(w, "Estimated", task.estimated)?;
    // A summary row has no duration of its own, so it is never the marker a
    // milestone is even when its own duration reads as zero. A task marked as
    // a milestone keeps its duration and is flagged all the same, which is
    // what Project's "Mark task as milestone" writes.
    flag(w, "Milestone", (task.is_milestone() || task.marked_milestone) && !summary)?;
    flag(w, "Summary", summary)?;
    flag(w, "Critical", task.scheduled.critical)?;
    decimal(w, "FixedCost", task.fixed_cost)?;
    // Project's AccrueAt codes: 1 start, 2 end, 3 prorated. This once wrote
    // 2 meaning prorated, which Project read as accrue at end.
    number(w, "FixedCostAccrual", accrue_code(task.fixed_cost_accrual))?;
    number(w, "PercentComplete", task.percent_complete)?;
    decimal(w, "Cost", task.scheduled.cost)?;

    datetime_if(w, "ActualStart", task.actual_start)?;
    datetime_if(w, "ActualFinish", task.actual_finish)?;
    if task.actual_cost != 0.0 {
        decimal(w, "ActualCost", task.actual_cost)?;
    }
    if task.actual_work_minutes != 0 {
        duration(w, "ActualWork", task.actual_work_minutes)?;
    }
    if task.remaining_work_minutes != 0 {
        duration(w, "RemainingWork", task.remaining_work_minutes)?;
    }

    // A levelled task carries levelling's Start No Earlier Than here. Project
    // applies Leveling Delay on top of the planner's own constraint instead,
    // so that is the one written, and the delay beside it.
    let (constraint, constraint_date) = match &task.leveling_delay {
        Some(record) => (record.prior_constraint, record.prior_constraint_date),
        None => (task.constraint, task.constraint_date),
    };
    number(w, "ConstraintType", constraint_code(constraint))?;
    if !task.calendar.trim().is_empty() {
        number(w, "CalendarUID", calendars.named(&task.calendar))?;
    }
    if constraint.needs_date() {
        datetime_if(w, "ConstraintDate", constraint_date)?;
    }
    datetime_if(w, "Deadline", task.deadline)?;
    let delay = crate::leveling::leveling_delay_minutes(task);
    if delay != 0 {
        // Tenths of an elapsed minute, shown as elapsed days.
        number(w, "LevelingDelay", delay * 10)?;
        number(w, "LevelingDelayFormat", LAG_ELAPSED_DAYS)?;
    }
    write_hyperlink(w, task.hyperlink.as_ref())?;
    flag(w, "IgnoreResourceCalendar", task.ignore_resource_calendars)?;
    text_if(w, "Notes", &task.notes)?;
    // Both are off for almost every task and Project reads absence as off.
    if task.hide_bar {
        flag(w, "HideBar", true)?;
    }
    if task.rollup {
        flag(w, "Rollup", true)?;
    }
    if let Some(physical) = task.physical_percent_complete {
        number(w, "PhysicalPercentComplete", physical)?;
    }
    number(w, "EarnedValueMethod", earned_value_code(task.earned_value_method))?;

    for link in incoming {
        let Some(&predecessor) = ids.tasks.get(&link.predecessor) else {
            continue;
        };
        open(w, "PredecessorLink")?;
        number(w, "PredecessorUID", predecessor)?;
        number(w, "Type", link_code(link.kind))?;
        flag(w, "CrossProject", false)?;
        // Lag is tenths of a minute, working or elapsed, and is negative for
        // an overlap. A percentage lag is the percentage itself.
        let (lag, format) = match link.lag_format {
            LagFormat::Working => (link.lag_minutes * 10, LAG_DAYS),
            LagFormat::Elapsed => (link.lag_minutes * 10, LAG_ELAPSED_DAYS),
            LagFormat::PercentOfPredecessor => (link.lag_minutes, LAG_PERCENT),
        };
        number(w, "LinkLag", lag)?;
        number(w, "LagFormat", format)?;
        close(w, "PredecessorLink")?;
    }

    write_extended(w, task_extended_values(task))?;

    for (number_of, baseline) in task.baselines.iter().enumerate().take(BASELINE_COUNT) {
        if let Some(baseline) = baseline {
            write_task_baseline(w, number_of, baseline)?;
        }
    }
    write_row_codes(w, &task.outline_codes, codes)?;
    write_task_baseline_phasing(w, project, index, uid)?;

    // Last, and in this order, because they are the 2010 additions and a
    // schema sequence grows only at its end.
    flag(w, "Manual", manual)?;
    flag(w, "Active", task.active)?;
    // Off for nearly every task, and Project reads absence as off.
    if task.on_timeline {
        flag(w, "DisplayOnTimeline", true)?;
    }

    close(w, "Task")?;
    Ok(())
}

/// Hyperlink, Hyperlink Address and Hyperlink SubAddress, each only when it
/// says something.
fn write_hyperlink(w: &mut Xml, link: Option<&Hyperlink>) -> io::Result<()> {
    let Some(link) = link else { return Ok(()) };
    text_if(w, "Hyperlink", &link.text)?;
    text_if(w, "HyperlinkAddress", &link.address)?;
    text_if(w, "HyperlinkSubAddress", &link.sub_address)?;
    Ok(())
}

/// Baseline `slot` of a task: 0 is plain Baseline, 1 to 10 Baseline1 to
/// Baseline10, which is exactly what MSPDI's `Number` means.
fn write_task_baseline(w: &mut Xml, slot: usize, baseline: &Baseline) -> io::Result<()> {
    open(w, "Baseline")?;
    number(w, "Number", slot)?;
    datetime(w, "Start", baseline.start)?;
    datetime(w, "Finish", baseline.finish)?;
    duration(w, "Duration", baseline.duration_minutes)?;
    number(w, "DurationFormat", FORMAT_DAYS)?;
    duration(w, "Work", baseline.work_minutes)?;
    decimal(w, "Cost", baseline.cost)?;
    close(w, "Baseline")?;
    Ok(())
}

/// A task's custom field values and interim plans, both of which MSPDI
/// carries as `<ExtendedAttribute>` values keyed by `FieldID`.
///
/// Interim plan N is Project's Start N and Finish N, so it is written there.
/// Where the planner has also typed into Start N or Finish N as a custom
/// field, the interim plan wins: that is the order Project itself applies
/// them in, Set Interim Plan overwriting whatever the field held. Written in
/// `FieldID` order so the file reads the same every time it is saved.
fn task_extended_values(task: &Task) -> Vec<(u32, String, Option<u8>)> {
    let mut values: Vec<(u32, String, Option<u8>)> = Vec::new();
    for (n, interim) in task.interims.iter().enumerate() {
        let Some(interim) = interim else { continue };
        for (kind, at) in [(CustomKind::Start, interim.start), (CustomKind::Finish, interim.finish)] {
            if let Some(id) = custom_field_id(Slot::new(kind, n as u8 + 1)) {
                values.push((id, at.format("%Y-%m-%dT%H:%M:%S").to_string(), None));
            }
        }
    }
    for (slot, text) in &task.custom {
        let Some(id) = custom_field_id(*slot) else { continue };
        if values.iter().any(|(taken, _, _)| *taken == id) {
            continue;
        }
        if let Some((value, format)) = custom_value_out(slot.kind, text) {
            values.push((id, value, format));
        }
    }
    // A value in a field the plan never defined is still the planner's data
    // and is written regardless: Project accepts a value for any of its own
    // fields, defined or not.
    values
}

/// A resource's custom field values, under Project's resource `FieldID`s.
fn resource_extended_values(resource: &Resource) -> Vec<(u32, String, Option<u8>)> {
    resource
        .custom
        .iter()
        .filter_map(|(slot, text)| {
            let id = resource_custom_field_id(*slot)?;
            let (value, format) = custom_value_out(slot.kind, text)?;
            Some((id, value, format))
        })
        .collect()
}

/// `<ExtendedAttribute>` values, written in `FieldID` order so the file
/// reads the same every time it is saved.
fn write_extended(w: &mut Xml, mut values: Vec<(u32, String, Option<u8>)>) -> io::Result<()> {
    values.sort_by_key(|(id, _, _)| *id);
    for (id, value, format) in values {
        open(w, "ExtendedAttribute")?;
        number(w, "FieldID", id)?;
        text(w, "Value", &value)?;
        if let Some(format) = format {
            number(w, "DurationFormat", format)?;
        }
        close(w, "ExtendedAttribute")?;
    }
    Ok(())
}

// ------------------------------------------------------------ resources

fn write_resources(
    w: &mut Xml,
    project: &Project,
    ids: &Ids,
    calendars: &Calendars,
    codes: &CodeTables,
) -> io::Result<()> {
    open(w, "Resources")?;
    for (index, resource) in project.resources.iter().enumerate() {
        let uid = ids
            .resources
            .get(&resource.id)
            .copied()
            .unwrap_or(index as u32 + 1);
        open(w, "Resource")?;
        number(w, "UID", uid)?;
        number(w, "ID", index + 1)?;
        text(w, "Name", &resource.name)?;
        // The schema knows only material and work here. A cost resource is a
        // work resource with `IsCostResource` set, further down.
        number(
            w,
            "Type",
            match resource.kind {
                ResourceKind::Material => 0,
                _ => 1,
            },
        )?;
        text_if(w, "Initials", &resource.initials)?;
        text_if(w, "MaterialLabel", &resource.material_label)?;
        text_if(w, "Code", &resource.code)?;
        text_if(w, "Group", &resource.group)?;
        text_if(w, "EmailAddress", &resource.email)?;
        write_hyperlink(w, resource.hyperlink.as_ref())?;
        decimal(w, "MaxUnits", resource.max_units)?;
        number(w, "AccrueAt", accrue_code(resource.accrue_at))?;
        decimal(w, "StandardRate", resource.standard_rate)?;
        number(w, "StandardRateFormat", RATE_PER_HOUR)?;
        decimal(w, "OvertimeRate", resource.overtime_rate)?;
        number(w, "OvertimeRateFormat", RATE_PER_HOUR)?;
        decimal(w, "CostPerUse", resource.cost_per_use)?;
        number(w, "CalendarUID", calendars.for_resource(resource))?;
        text_if(w, "Notes", &resource.notes)?;
        // Each is written only away from Project's default, which is what
        // every resource had before these existed.
        if resource.generic {
            flag(w, "IsGeneric", true)?;
        }
        if !resource.active {
            flag(w, "IsInactive", true)?;
        }
        if resource.booking == BookingType::Proposed {
            number(w, "BookingType", 1)?;
        }
        write_extended(w, resource_extended_values(resource))?;
        write_row_codes(w, &resource.outline_codes, codes)?;
        write_availability(w, resource)?;
        write_rates(w, resource)?;
        // The schema puts these after the baselines, outline codes, periods
        // and rates, so they come last, in this order.
        flag(w, "IsCostResource", resource.kind == ResourceKind::Cost)?;
        if resource.budget {
            flag(w, "IsBudget", true)?;
        }
        close(w, "Resource")?;
    }
    close(w, "Resources")?;
    Ok(())
}

/// The periods over which a resource offers a different maximum. An open
/// end is written as Project's own start or end of time.
fn write_availability(w: &mut Xml, resource: &Resource) -> io::Result<()> {
    if resource.availability.is_empty() {
        return Ok(());
    }
    open(w, "AvailabilityPeriods")?;
    for period in &resource.availability {
        open(w, "AvailabilityPeriod")?;
        match period.from {
            Some(from) => datetime(w, "AvailableFrom", from)?,
            None => text(w, "AvailableFrom", START_OF_TIME)?,
        }
        match period.to {
            Some(to) => datetime(w, "AvailableTo", to)?,
            None => text(w, "AvailableTo", END_OF_TIME)?,
        }
        decimal(w, "AvailableUnits", period.units)?;
        close(w, "AvailabilityPeriod")?;
    }
    close(w, "AvailabilityPeriods")?;
    Ok(())
}

/// Rate tables A to E, each row running from its effective date to the day
/// before the next row's, the last to the end of time, as Project writes
/// them. Only tables that hold rows are written: an empty one means the flat
/// rates, which the resource already states.
fn write_rates(w: &mut Xml, resource: &Resource) -> io::Result<()> {
    if resource.rate_tables.iter().all(Vec::is_empty) {
        return Ok(());
    }
    open(w, "Rates")?;
    for (table, rows) in resource.rate_tables.iter().enumerate() {
        let mut rows: Vec<_> = rows.iter().collect();
        rows.sort_by_key(|row| row.effective_from);
        for (at, row) in rows.iter().enumerate() {
            open(w, "Rate")?;
            match row.effective_from {
                Some(from) => datetime(w, "RatesFrom", from)?,
                None => text(w, "RatesFrom", START_OF_TIME)?,
            }
            match rows.get(at + 1).and_then(|next| next.effective_from) {
                Some(to) => datetime(w, "RatesTo", to)?,
                None => text(w, "RatesTo", END_OF_TIME)?,
            }
            number(w, "RateTable", table)?;
            decimal(w, "StandardRate", row.standard_rate)?;
            number(w, "StandardRateFormat", RATE_PER_HOUR)?;
            decimal(w, "OvertimeRate", row.overtime_rate)?;
            number(w, "OvertimeRateFormat", RATE_PER_HOUR)?;
            decimal(w, "CostPerUse", row.cost_per_use)?;
            close(w, "Rate")?;
        }
    }
    close(w, "Rates")?;
    Ok(())
}

// ---------------------------------------------------------- assignments

/// Project's own summary row, UID 0, written only when budget resources need
/// somewhere to be assigned, Project allowing them on that row alone, or when
/// the project's priority is not the default, since that row's priority is
/// the project's. A plan with neither is written as it always was.
fn write_project_summary(w: &mut Xml, project: &Project) -> io::Result<()> {
    if project.budget_assignments.is_empty() && project.priority == DEFAULT_PRIORITY {
        return Ok(());
    }
    open(w, "Task")?;
    number(w, "UID", 0)?;
    number(w, "ID", 0)?;
    text(w, "Name", &project.name)?;
    number(w, "OutlineLevel", 0)?;
    number(w, "Priority", project.priority)?;
    datetime(w, "Start", project.start_date)?;
    datetime(w, "Finish", project.finish_date)?;
    flag(w, "Summary", true)?;
    close(w, "Task")?;
    Ok(())
}

/// The budget resources' assignments on the project summary. Only the budget
/// figure is written: it is a typed amount, not something Project works out.
fn write_budget_assignments(w: &mut Xml, project: &Project, ids: &Ids, uid: &mut u32) -> io::Result<()> {
    for budget in &project.budget_assignments {
        let (Some(&resource_uid), Some(resource)) =
            (ids.resources.get(&budget.resource), project.resource(budget.resource))
        else {
            continue;
        };
        *uid += 1;
        open(w, "Assignment")?;
        number(w, "UID", *uid)?;
        number(w, "TaskUID", 0)?;
        number(w, "ResourceUID", resource_uid)?;
        decimal(w, "Units", budget.units)?;
        match resource.kind {
            ResourceKind::Cost => decimal(w, "BudgetCost", budget.units * resource.standard_rate)?,
            ResourceKind::Work => duration(w, "BudgetWork", budget.work_minutes.unwrap_or(0))?,
            ResourceKind::Material => {}
        }
        close(w, "Assignment")?;
    }
    Ok(())
}

fn write_assignments(w: &mut Xml, project: &Project, ids: &Ids) -> io::Result<()> {
    open(w, "Assignments")?;
    let mut uid = 0u32;
    write_budget_assignments(w, project, ids, &mut uid)?;
    for (index, task) in project.tasks.iter().enumerate() {
        let Some(&task_uid) = ids.tasks.get(&task.id) else {
            continue;
        };
        for assignment in &task.assignments {
            let Some(&resource_uid) = ids.resources.get(&assignment.resource) else {
                continue;
            };
            uid += 1;
            open(w, "Assignment")?;
            number(w, "UID", uid)?;
            number(w, "TaskUID", task_uid)?;
            number(w, "ResourceUID", resource_uid)?;
            number(w, "PercentWorkComplete", task.percent_complete)?;
            if assignment.actual_cost != 0.0 {
                decimal(w, "ActualCost", assignment.actual_cost)?;
            }
            if assignment.actual_work_minutes != 0 {
                duration(w, "ActualWork", assignment.actual_work_minutes)?;
            }
            // Table A is 0, the schema's own default, so it is left out.
            if assignment.rate_table.index() != 0 {
                number(w, "CostRateTable", assignment.rate_table.index())?;
            }
            // Tenths of a working minute, as Project counts Assignment Delay.
            if assignment.delay_minutes != 0 {
                number(w, "Delay", assignment.delay_minutes * 10)?;
            }
            let delay = crate::leveling::assignment_delay(task, assignment.resource);
            if delay != 0 {
                number(w, "LevelingDelay", delay * 10)?;
                number(w, "LevelingDelayFormat", LAG_ELAPSED_DAYS)?;
            }
            if let Some(notes) = task.assignment_notes.get(&assignment.resource) {
                text_if(w, "Notes", notes)?;
            }
            if assignment.overtime_work_minutes != 0 {
                duration(w, "OvertimeWork", assignment.overtime_work_minutes)?;
            }
            decimal(w, "Units", assignment.units)?;
            // Only work somebody fixed is written. Derived work is duration
            // times units, which Project works out for itself on open, and
            // writing it would freeze the figure the day the file was saved.
            if let Some(work) = assignment.work_minutes {
                duration(w, "Work", work)?;
            }
            if assignment.contour != WorkContour::Flat {
                number(w, "WorkContour", contour_code(assignment.contour))?;
            }
            write_assignment_phasing(w, project, index, assignment, uid)?;
            close(w, "Assignment")?;
        }
    }
    close(w, "Assignments")?;
    Ok(())
}

// ------------------------------------------------------------ timephased

/// TimephasedData `Type` codes from the Project XML schema.
const PHASE_REMAINING_WORK: u32 = 1;
const PHASE_ACTUAL_WORK: u32 = 2;
/// Task Baseline Work and Cost. Baseline1 onwards follow at 18 and 19, each
/// later baseline six on, because every baseline has a work and a cost for
/// assignments, tasks and resources in turn.
const PHASE_TASK_BASELINE_WORK: u32 = 9;
const PHASE_TASK_BASELINE_COST: u32 = 10;
const PHASE_TASK_BASELINE1_WORK: u32 = 18;
const PHASE_BASELINE_STEP: u32 = 6;
/// `Unit` 2 is days: each row is one day's share.
const PHASE_UNIT_DAY: u32 = 2;

/// The working stretches a task's work falls in, split where the task is
/// split, each segment starting its gap after the one before.
fn windows(
    task: &Task,
    calendar: &WorkCalendar,
    start: NaiveDateTime,
    finish: NaiveDateTime,
) -> Vec<(NaiveDateTime, NaiveDateTime)> {
    if task.segments.is_empty() {
        return vec![(start, finish)];
    }
    let mut cursor = start;
    task.segments
        .iter()
        .map(|segment| {
            let from = calendar.add_minutes(cursor, segment.gap_before_minutes);
            let to = calendar.add_minutes(from, segment.duration_minutes);
            cursor = to;
            (from, to)
        })
        .collect()
}

/// Each day the windows touch, as its first and last working moment inside
/// them and its weight: the working minutes the day holds, shaped by the
/// contour across each window as the scheduler shapes work.
fn daily_weights(
    calendar: &WorkCalendar,
    windows: &[(NaiveDateTime, NaiveDateTime)],
    contour: WorkContour,
) -> Vec<(NaiveDateTime, NaiveDateTime, f64)> {
    let mut days = Vec::new();
    for &(from, to) in windows {
        if to <= from {
            continue;
        }
        let mut boundaries = vec![from];
        let mut date = from.date();
        while let Some(next) = date.succ_opt().and_then(|d| d.and_hms_opt(0, 0, 0)) {
            if next >= to {
                break;
            }
            boundaries.push(next);
            date = next.date();
        }
        boundaries.push(to);
        let span = calendar.work_minutes_between(from, to);
        let shares = crate::assignment::timephased_work(calendar, from, to, span, contour, &boundaries);
        for (pair, share) in boundaries.windows(2).zip(shares) {
            if share <= 0.0 {
                continue;
            }
            let first = calendar.next_working_instant(pair[0]);
            let last = calendar.prev_working_instant(pair[1]);
            days.push((first, last.max(first), share));
        }
    }
    days
}

/// Share `total` out by `weights`, rounding the running total rather than
/// each share, so the parts always add up to the whole. `scale` is how many
/// parts make a unit: 1 for whole minutes, 100 for cents.
fn apportion(total: f64, weights: &[f64], scale: f64) -> Vec<f64> {
    let sum: f64 = weights.iter().sum();
    if sum <= 0.0 {
        return vec![0.0; weights.len()];
    }
    let mut running = 0.0;
    let mut written = 0.0;
    weights
        .iter()
        .map(|weight| {
            running += total * weight / sum;
            let rounded = (running * scale).round() / scale;
            let part = rounded - written;
            written = rounded;
            part
        })
        .collect()
}

fn write_phase(
    w: &mut Xml,
    kind: u32,
    uid: u32,
    (start, finish): (NaiveDateTime, NaiveDateTime),
    value: &str,
) -> io::Result<()> {
    open(w, "TimephasedData")?;
    number(w, "Type", kind)?;
    number(w, "UID", uid)?;
    datetime(w, "Start", start)?;
    datetime(w, "Finish", finish)?;
    number(w, "Unit", PHASE_UNIT_DAY)?;
    text(w, "Value", value)?;
    close(w, "TimephasedData")?;
    Ok(())
}

/// An assignment's work day by day, the way Project writes it: what has been
/// done as actual work and the rest as remaining work, each day one row.
///
/// The days come from the same spread the cost and usage figures use, the
/// assignment's work over the task's dates and calendar with its contour, so
/// the file agrees with what the plan shows. A delayed assignment starts its
/// delay after the task does. Only a work resource has work over time; a
/// material or cost resource's figures are not hours and are left out.
fn write_assignment_phasing(
    w: &mut Xml,
    project: &Project,
    index: usize,
    assignment: &crate::model::Assignment,
    uid: u32,
) -> io::Result<()> {
    let task = &project.tasks[index];
    let is_work = project
        .resource(assignment.resource)
        .is_some_and(|resource| resource.kind == ResourceKind::Work);
    let work = assignment.work_over(task.scheduled.duration_minutes);
    if !is_work || work <= 0 {
        return Ok(());
    }
    let calendar = crate::cost::row_calendar(project, index).flattened();
    let start = calendar.add_minutes(task.scheduled.start, assignment.delay_minutes.max(0));
    let finish = if assignment.delay_minutes > 0 {
        calendar.add_minutes(task.scheduled.finish, assignment.delay_minutes)
    } else {
        task.scheduled.finish
    };
    let days = daily_weights(&calendar, &windows(task, &calendar, start, finish), assignment.contour);
    let weights: Vec<f64> = days.iter().map(|day| day.2).collect();
    let mut actual_left = assignment.actual_work_minutes.clamp(0, work);
    for ((first, last, _), minutes) in days.iter().zip(apportion(work as f64, &weights, 1.0)) {
        let minutes = minutes.round() as i64;
        let actual = minutes.min(actual_left);
        actual_left -= actual;
        if actual > 0 {
            write_phase(w, PHASE_ACTUAL_WORK, uid, (*first, *last), &iso_duration(actual))?;
        }
        if minutes > actual {
            write_phase(w, PHASE_REMAINING_WORK, uid, (*first, *last), &iso_duration(minutes - actual))?;
        }
    }
    Ok(())
}

/// Each saved baseline's work and cost day by day on the task, spread evenly
/// over the baseline's own dates. The baseline keeps its totals rather than
/// the day by day figures, so an even spread is what can honestly be said.
fn write_task_baseline_phasing(w: &mut Xml, project: &Project, index: usize, uid: u32) -> io::Result<()> {
    let task = &project.tasks[index];
    if task.baselines.iter().all(Option::is_none) {
        return Ok(());
    }
    let calendar = crate::cost::row_calendar(project, index).flattened();
    for (slot, baseline) in task.baselines.iter().enumerate() {
        let Some(baseline) = baseline else { continue };
        let (work_kind, cost_kind) = match slot {
            0 => (PHASE_TASK_BASELINE_WORK, PHASE_TASK_BASELINE_COST),
            n => {
                let work = PHASE_TASK_BASELINE1_WORK + PHASE_BASELINE_STEP * (n as u32 - 1);
                (work, work + 1)
            }
        };
        let days = daily_weights(&calendar, &[(baseline.start, baseline.finish)], WorkContour::Flat);
        let weights: Vec<f64> = days.iter().map(|day| day.2).collect();
        if baseline.work_minutes > 0 {
            for ((first, last, _), minutes) in days.iter().zip(apportion(baseline.work_minutes as f64, &weights, 1.0)) {
                write_phase(w, work_kind, uid, (*first, *last), &iso_duration(minutes.round() as i64))?;
            }
        }
        if baseline.cost != 0.0 {
            for ((first, last, _), cost) in days.iter().zip(apportion(baseline.cost, &weights, 100.0)) {
                write_phase(w, cost_kind, uid, (*first, *last), &format!("{cost:.2}"))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::Shift;
    use crate::model::{Assignment, Link, Task};
    use crate::mspdi::from_xml;
    use crate::parity::{AccrueAt, TaskType};
    use crate::schedule::schedule;
    use chrono::{NaiveDate, Timelike};

    /// What a moment looks like once it has been through the file: MSPDI
    /// carries whole seconds, which is all this engine ever schedules to.
    fn truncated(value: NaiveDateTime) -> NaiveDateTime {
        value.with_nanosecond(0).unwrap_or(value)
    }

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).expect("a real date")
    }

    fn moment(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        day(y, m, d).and_hms_opt(h, 0, 0).expect("a real time")
    }

    /// A plan with one of everything the writer claims to carry.
    fn sample() -> Project {
        let mut project = Project::blank(moment(2026, 8, 17, 8));
        project.name = "Bridge Refit".into();
        project.author = "A Planner".into();
        project.company = "Ironworks".into();
        project.currency_symbol = "£".into();
        project.calendar.exceptions.push(CalendarException {
            name: "Site closed".into(),
            from: day(2026, 8, 26),
            to: day(2026, 8, 26),
            shifts: DayShifts::nonworking(),
            recurrence: None,
        });

        let survey = project.allocate_task_id();
        let mut task = Task::new(survey, "Survey & report <draft>", 960);
        task.percent_complete = 50;
        task.notes = "Watch the \"tide\"\nand the wind".into();
        project.tasks.push(task);

        let strip = project.allocate_task_id();
        let mut task = Task::new(strip, "Strip deck", 2400);
        task.constraint = ConstraintType::StartNoEarlierThan;
        task.constraint_date = Some(moment(2026, 8, 24, 8));
        task.deadline = Some(moment(2026, 9, 4, 17));
        task.fixed_cost = 1250.5;
        project.tasks.push(task);

        let clear = project.allocate_task_id();
        project.tasks.push(Task::milestone(clear, "Deck clear"));

        project.add_link(Link {
            predecessor: survey,
            successor: strip,
            kind: LinkType::SS,
            // A negative lag is an overlap, and is the one that gets lost.
            lag_minutes: -240,
            ..Default::default()
        });
        project.add_link(Link {
            predecessor: strip,
            successor: clear,
            kind: LinkType::FS,
            lag_minutes: 480,
            ..Default::default()
        });

        let ana = project.add_resource("Ana Reyes");
        if let Some(resource) = project.resources.iter_mut().find(|r| r.id == ana) {
            resource.group = "Survey".into();
            resource.standard_rate = 75.0;
            resource.overtime_rate = 112.5;
            resource.cost_per_use = 40.0;
            resource.max_units = 0.5;
        }
        if let Some(task) = project.task_mut(survey) {
            task.assignments.push(Assignment {
                resource: ana,
                units: 0.5,
                ..Default::default()
            });
        }

        project
    }

    /// Write, read back, and hand back what came home.
    fn round_trip(project: &Project) -> Project {
        let xml = to_xml(project).expect("the writer produced a document");
        from_xml(&xml).expect("the reader accepted it")
    }

    /// Give a plan one of everything Project stores beyond the basics: every
    /// baseline, interims, a rate table, availability, custom fields with a
    /// lookup, an outline code and a WBS mask, and a refined assignment.
    fn dress_with_parity(project: &mut Project) {
        use crate::custom::{CustomField, LookupValue};
        use crate::parity::{
            AccrueAt, AvailabilityPeriod, CodeCharacters, InterimPlan, OutlineCodeValue,
            RateEntry, RateTable, WbsMask,
        };

        schedule(project).expect("schedules");
        for slot in 0..BASELINE_COUNT {
            crate::baselines::set_baseline(
                project,
                slot,
                crate::baselines::Scope::EntireProject,
                crate::baselines::RollUp::default(),
            );
            // Each slot different, so a slot read into the wrong place shows.
            for task in &mut project.tasks {
                if let Some(baseline) = task.baselines[slot].as_mut() {
                    baseline.cost += slot as f64;
                    baseline.work_minutes += slot as i64 * 60;
                }
            }
        }
        if let Some(task) = project.tasks.first_mut() {
            task.task_type = TaskType::FixedWork;
            task.effort_driven = true;
            task.priority = 900;
            task.interims[0] = Some(InterimPlan {
                start: moment(2026, 8, 17, 8),
                finish: moment(2026, 8, 18, 17),
            });
            task.interims[9] = Some(InterimPlan {
                start: moment(2026, 9, 1, 8),
                finish: moment(2026, 9, 2, 17),
            });
            task.custom.insert(Slot::new(CustomKind::Text, 3), "Civil".into());
            task.custom.insert(Slot::new(CustomKind::Text, 30), "Last slot".into());
            task.custom.insert(Slot::new(CustomKind::Number, 7), "42.5".into());
            task.custom.insert(Slot::new(CustomKind::Flag, 10), "Yes".into());
            task.custom.insert(Slot::new(CustomKind::Cost, 2), "1250.75".into());
            task.custom.insert(Slot::new(CustomKind::Duration, 4), "3 days".into());
            task.custom.insert(Slot::new(CustomKind::Date, 1), "2026-10-01".into());
            if let Some(booking) = task.assignments.first_mut() {
                booking.work_minutes = Some(600);
                booking.contour = WorkContour::Bell;
                booking.rate_table = RateTable::C;
                booking.overtime_work_minutes = 60;
                booking.actual_work_minutes = 120;
                booking.actual_cost = 150.0;
            }
        }
        let mut department = CustomField::new(Slot::new(CustomKind::Text, 3));
        department.title = "Department".into();
        department.lookup_only = true;
        department.lookup = vec![
            LookupValue { value: "Civil".into(), description: "Civil works".into() },
            LookupValue { value: "M&E".into(), description: String::new() },
        ];
        project.custom_fields.insert(department.slot, department);

        if let Some(resource) = project.resources.first_mut() {
            resource.accrue_at = AccrueAt::End;
            resource.budget = true;
            resource.availability = vec![AvailabilityPeriod {
                from: Some(moment(2026, 9, 1, 8)),
                to: Some(moment(2026, 12, 31, 17)),
                units: 0.5,
            }];
            resource.rate_tables[0] = vec![
                RateEntry {
                    effective_from: None,
                    standard_rate: 75.0,
                    overtime_rate: 112.5,
                    cost_per_use: 40.0,
                },
                RateEntry {
                    effective_from: Some(moment(2027, 1, 1, 0)),
                    standard_rate: 80.0,
                    overtime_rate: 120.0,
                    cost_per_use: 40.0,
                },
            ];
            resource.rate_tables[2] = vec![RateEntry {
                effective_from: None,
                standard_rate: 95.0,
                overtime_rate: 140.0,
                cost_per_use: 0.0,
            }];
        }

        let ana = project.resources[0].id;
        project.budget_assignments.push(crate::model::Assignment {
            work_minutes: Some(400 * 60),
            ..crate::model::Assignment::new(ana, 1.0)
        });
        let contingency = project.add_resource("Contingency");
        if let Some(resource) = project.resources.iter_mut().find(|r| r.id == contingency) {
            resource.kind = ResourceKind::Cost;
            resource.budget = true;
            resource.standard_rate = 1.0;
        }
        project
            .budget_assignments
            .push(crate::model::Assignment::new(contingency, 5000.0));
        if let Some(task) = project.tasks.get_mut(1) {
            task.fixed_cost_accrual = AccrueAt::Start;
        }

        let level = |characters, length, separator: &str| CodeMaskLevel {
            characters,
            length,
            separator: separator.into(),
        };
        project.outline_codes = vec![OutlineCodeDefinition {
            number: 4,
            alias: "Region".into(),
            mask: vec![
                level(CodeCharacters::UppercaseLetters, 2, "."),
                level(CodeCharacters::UppercaseLetters, 2, "-"),
                level(CodeCharacters::Numbers, 0, "."),
            ],
            values: [("EU", "Europe"), ("EU.FR", "France"), ("EU.FR-02", "Paris"), ("AS", "")]
                .into_iter()
                .map(|(code, description)| OutlineCodeValue {
                    code: code.into(),
                    description: description.into(),
                })
                .collect(),
            only_listed_values: true,
            only_leaf_values: true,
        }];
        project.wbs_mask = WbsMask {
            prefix: "BR-".into(),
            levels: vec![level(CodeCharacters::Numbers, 0, "/")],
        };
        project.tasks[0].outline_codes.insert(4, "EU.FR-02".into());
        project.tasks[1].outline_codes.insert(4, "AS".into());
        project.resources[0].outline_codes.insert(4, "EU".into());
        project.tasks[2].wbs_code = "BR-X9".into();

        let mut margin = CustomField::new(Slot::new(CustomKind::Number, 7));
        margin.title = "Margin".into();
        margin.formula = "[Cost] - [Baseline Cost]".into();
        project.custom_fields.insert(margin.slot, margin);
    }

    #[test]
    fn baselines_one_to_ten_survive_in_their_own_slots() {
        let mut here = sample();
        dress_with_parity(&mut here);
        let there = round_trip(&here);
        for (before, after) in here.tasks.iter().zip(&there.tasks) {
            for slot in 0..BASELINE_COUNT {
                let (Some(b), Some(a)) = (before.baselines[slot], after.baselines[slot]) else {
                    panic!("{} lost baseline {slot}", before.name);
                };
                assert_eq!(a.start, truncated(b.start));
                assert_eq!(a.finish, truncated(b.finish));
                assert_eq!(a.duration_minutes, b.duration_minutes);
                assert_eq!(a.work_minutes, b.work_minutes, "baseline {slot}");
                assert_eq!(a.cost, b.cost, "baseline {slot}");
            }
        }
    }

    #[test]
    fn task_type_effort_priority_and_interims_survive() {
        let mut here = sample();
        dress_with_parity(&mut here);
        let there = round_trip(&here);
        let (before, after) = (&here.tasks[0], &there.tasks[0]);
        assert_eq!(after.task_type, TaskType::FixedWork);
        assert!(after.effort_driven);
        assert_eq!(after.priority, 900);
        assert_eq!(there.tasks[1].priority, crate::parity::DEFAULT_PRIORITY);
        assert_eq!(after.interims, before.interims);
        // Interims are not custom values on the way back unless defined.
        assert!(!after.custom.contains_key(&Slot::new(CustomKind::Start, 1)));
    }

    #[test]
    fn custom_fields_and_their_definitions_survive() {
        let mut here = sample();
        dress_with_parity(&mut here);
        let there = round_trip(&here);
        assert_eq!(there.tasks[0].custom, here.tasks[0].custom);
        let department = &there.custom_fields[&Slot::new(CustomKind::Text, 3)];
        assert_eq!(department.title, "Department");
        assert!(department.lookup_only);
        assert_eq!(department.lookup, here.custom_fields[&department.slot].lookup);
    }

    #[test]
    fn rate_tables_availability_and_accrual_survive() {
        let mut here = sample();
        dress_with_parity(&mut here);
        let there = round_trip(&here);
        let (before, after) = (&here.resources[0], &there.resources[0]);
        assert_eq!(after.rate_tables, before.rate_tables);
        assert_eq!(after.availability, before.availability);
        assert_eq!(after.accrue_at, before.accrue_at);
        assert!(after.budget);
        let booking = there.tasks[0].assignments[0];
        assert_eq!(booking, here.tasks[0].assignments[0]);
    }

    #[test]
    fn budget_resources_and_fixed_cost_accrual_survive() {
        let mut here = sample();
        dress_with_parity(&mut here);
        let xml = to_xml(&here).expect("written");
        assert!(xml.contains("<BudgetCost>5000</BudgetCost>"));
        let there = from_xml(&xml).expect("read back");
        assert_eq!(there.tasks.len(), here.tasks.len(), "the summary row is not a task");
        assert_eq!(there.budget_assignments, here.budget_assignments);
        assert_eq!(there.tasks[1].fixed_cost_accrual, AccrueAt::Start);
        assert_eq!(there.tasks[0].fixed_cost_accrual, AccrueAt::Prorated);
        // Prorated is 3 in Project's codes, not the 2 that means End.
        assert!(xml.contains("<FixedCostAccrual>3</FixedCostAccrual>"));
    }

    #[test]
    fn outline_codes_and_the_wbs_mask_survive() {
        let mut here = sample();
        dress_with_parity(&mut here);
        let xml = to_xml(&here).expect("written");
        // The mask's prefix and separator are in every code Project reads.
        assert!(xml.contains("<WBS>BR-1</WBS>"), "a top level code");
        let there = from_xml(&xml).expect("read back");
        assert_eq!(there.outline_codes, here.outline_codes);
        assert_eq!(there.wbs_mask, here.wbs_mask);
        for (before, after) in here.tasks.iter().zip(&there.tasks) {
            assert_eq!(after.outline_codes, before.outline_codes, "{}", before.name);
            assert_eq!(after.wbs_code, before.wbs_code, "only a typed code is kept");
        }
        assert_eq!(there.resources[0].outline_codes, here.resources[0].outline_codes);
        let margin = &there.custom_fields[&Slot::new(CustomKind::Number, 7)];
        assert_eq!(margin.formula, "[Cost] - [Baseline Cost]");
    }

    #[test]
    fn a_code_value_nobody_listed_is_added_to_the_table_so_it_can_be_named() {
        let mut here = sample();
        dress_with_parity(&mut here);
        here.tasks[1].outline_codes.insert(4, "AS.JP".into());
        let there = round_trip(&here);
        assert_eq!(there.tasks[1].outline_codes[&4], "AS.JP");
        let table = &there.outline_codes[0].values;
        assert_eq!(table.len(), here.outline_codes[0].values.len() + 1);
    }

    #[test]
    fn a_leveling_delay_survives_and_still_clears_to_the_planners_constraint() {
        let mut here = sample();
        schedule(&mut here).expect("schedules");
        let ana = here.resources[0].id;
        let levelled_start = moment(2026, 8, 19, 8);
        if let Some(task) = here.tasks.first_mut() {
            task.leveling_delay = Some(crate::leveling::LevelingDelay {
                elapsed_minutes: 2 * 24 * 60,
                prior_constraint: ConstraintType::AsSoonAsPossible,
                prior_constraint_date: None,
                prior_segments: Vec::new(),
                assignment_delays: vec![(ana, 24 * 60)],
            });
            task.constraint = ConstraintType::StartNoEarlierThan;
            task.constraint_date = Some(levelled_start);
            task.scheduled.start = levelled_start;
        }
        let xml = to_xml(&here).expect("written");
        assert!(xml.contains("<LevelingDelay>28800</LevelingDelay>"), "two elapsed days");
        let there = from_xml(&xml).expect("read back");
        let back = &there.tasks[0];
        assert_eq!(crate::leveling::leveling_delay_minutes(back), 2 * 24 * 60);
        assert_eq!(crate::leveling::assignment_delay(back, there.resources[0].id), 24 * 60);
        assert_eq!(back.constraint, ConstraintType::StartNoEarlierThan);
        assert_eq!(back.constraint_date, Some(levelled_start));
        let record = back.leveling_delay.as_ref().expect("a record");
        assert_eq!(record.prior_constraint, ConstraintType::AsSoonAsPossible);
    }

    #[test]
    fn elapsed_durations_stop_resume_and_the_status_date_option_survive() {
        let mut here = sample();
        here.move_remaining_to_status_date = true;
        if let Some(task) = here.tasks.get_mut(1) {
            task.elapsed_duration = true;
            task.estimated = true;
            task.duration_minutes = 3 * 24 * 60;
            task.stop = Some(moment(2026, 8, 25, 12));
            task.resume = Some(moment(2026, 8, 27, 8));
        }
        let xml = to_xml(&here).expect("written");
        // Elapsed days estimated: 8 plus 32.
        assert!(xml.contains("<DurationFormat>40</DurationFormat>"));
        let there = from_xml(&xml).expect("read back");
        let (before, after) = (&here.tasks[1], &there.tasks[1]);
        assert!(after.elapsed_duration && after.estimated);
        assert_eq!(after.duration_minutes, before.duration_minutes);
        assert_eq!(after.stop, before.stop);
        assert_eq!(after.resume, before.resume);
        assert!(!there.tasks[0].elapsed_duration);
        assert!(there.move_remaining_to_status_date);
    }

    #[test]
    fn elapsed_and_percentage_lags_keep_their_meaning() {
        let mut here = sample();
        here.links[0].lag_format = LagFormat::Elapsed;
        here.links[0].lag_minutes = 2 * 24 * 60;
        here.links[1].lag_format = LagFormat::PercentOfPredecessor;
        here.links[1].lag_minutes = -25;
        let there = round_trip(&here);
        for (before, after) in here.links.iter().zip(&there.links) {
            assert_eq!(after.lag_format, before.lag_format);
            assert_eq!(after.lag_minutes, before.lag_minutes);
        }
    }

    #[test]
    fn iso_durations_match_what_the_reader_expects() {
        assert_eq!(iso_duration(960), "PT16H0M0S");
        assert_eq!(iso_duration(0), "PT0H0M0S");
        assert_eq!(iso_duration(90), "PT1H30M0S");
        assert_eq!(crate::mspdi::parse_iso_duration(&iso_duration(2400)), Some(2400));
    }

    #[test]
    fn the_weekday_numbering_is_the_readers_own() {
        // Monday is slot zero here and DayType 2 there; Sunday is slot six and
        // DayType 1.
        assert_eq!(day_type(0), 2);
        assert_eq!(day_type(5), 7);
        assert_eq!(day_type(6), 1);
    }

    #[test]
    fn the_header_survives() {
        let there = round_trip(&sample());
        assert_eq!(there.name, "Bridge Refit");
        assert_eq!(there.author, "A Planner");
        assert_eq!(there.company, "Ironworks");
        assert_eq!(there.currency_symbol, "£");
        assert_eq!(there.start_date, moment(2026, 8, 17, 8));
    }

    #[test]
    fn tasks_keep_their_names_outline_durations_and_progress() {
        let here = sample();
        let there = round_trip(&here);
        assert_eq!(there.tasks.len(), here.tasks.len());
        for (before, after) in here.tasks.iter().zip(&there.tasks) {
            assert_eq!(after.name, before.name);
            assert_eq!(after.outline_level, before.outline_level);
            assert_eq!(after.duration_minutes, before.duration_minutes);
            assert_eq!(after.percent_complete, before.percent_complete);
            assert_eq!(after.is_milestone(), before.is_milestone());
            assert_eq!(after.notes, before.notes);
            assert_eq!(after.fixed_cost, before.fixed_cost);
        }
    }

    #[test]
    fn a_name_full_of_xml_metacharacters_comes_back_whole() {
        let mut here = Project::blank(moment(2026, 8, 17, 8));
        let id = here.allocate_task_id();
        let awkward = "R&D <phase 1> \"final\" 'draft', plain\ttab & line\nbreak";
        here.tasks.push(Task::new(id, awkward, 480));
        let there = round_trip(&here);
        assert_eq!(there.tasks[0].name, awkward);
    }

    #[test]
    fn the_outline_keeps_its_shape() {
        let mut here = Project::blank(moment(2026, 8, 17, 8));
        for (name, level) in [
            ("Phase one", 0u16),
            ("Design", 1),
            ("Draw it", 2),
            ("Check it", 2),
            ("Phase two", 0),
        ] {
            let id = here.allocate_task_id();
            let mut task = Task::new(id, name, 480);
            task.outline_level = level;
            here.tasks.push(task);
        }
        let there = round_trip(&here);
        let levels: Vec<u16> = there.tasks.iter().map(|t| t.outline_level).collect();
        assert_eq!(levels, vec![0, 1, 2, 2, 0]);
        assert!(there.is_summary(0), "a parent is still a parent");
        assert!(!there.is_summary(3));
    }

    #[test]
    fn links_keep_their_type_and_their_lag_including_an_overlap() {
        let here = sample();
        let there = round_trip(&here);
        assert_eq!(there.links.len(), here.links.len());

        let by_shape: Vec<(LinkType, i64)> =
            there.links.iter().map(|l| (l.kind, l.lag_minutes)).collect();
        assert!(by_shape.contains(&(LinkType::SS, -240)), "an overlap is a negative lag");
        assert!(by_shape.contains(&(LinkType::FS, 480)));

        // Both ends of every link still name real tasks, and the same pair.
        let names = |plan: &Project, link: &Link| {
            (
                plan.task(link.predecessor).map(|t| t.name.clone()),
                plan.task(link.successor).map(|t| t.name.clone()),
            )
        };
        let mut before: Vec<_> = here.links.iter().map(|l| names(&here, l)).collect();
        let mut after: Vec<_> = there.links.iter().map(|l| names(&there, l)).collect();
        before.sort();
        after.sort();
        assert_eq!(after, before);
    }

    #[test]
    fn every_link_type_survives() {
        let mut here = Project::blank(moment(2026, 8, 17, 8));
        let first = here.allocate_task_id();
        here.tasks.push(Task::new(first, "First", 480));
        for kind in LinkType::ALL {
            let id = here.allocate_task_id();
            here.tasks.push(Task::new(id, kind.code(), 480));
            here.add_link(Link {
                predecessor: first,
                successor: id,
                kind,
                lag_minutes: 0,
                ..Default::default()
            });
        }
        let there = round_trip(&here);
        let mut kinds: Vec<&str> = there.links.iter().map(|l| l.kind.code()).collect();
        kinds.sort_unstable();
        assert_eq!(kinds, vec!["FF", "FS", "SF", "SS"]);
    }

    #[test]
    fn every_constraint_survives_with_its_date() {
        let mut here = Project::blank(moment(2026, 8, 17, 8));
        for constraint in ConstraintType::ALL {
            let id = here.allocate_task_id();
            let mut task = Task::new(id, constraint.label(), 480);
            task.constraint = constraint;
            if constraint.needs_date() {
                task.constraint_date = Some(moment(2026, 9, 1, 8));
            }
            task.deadline = Some(moment(2026, 10, 1, 17));
            here.tasks.push(task);
        }
        let there = round_trip(&here);
        for (before, after) in here.tasks.iter().zip(&there.tasks) {
            assert_eq!(after.constraint, before.constraint, "{}", before.name);
            assert_eq!(after.constraint_date, before.constraint_date, "{}", before.name);
            assert_eq!(after.deadline, before.deadline, "{}", before.name);
        }
    }

    #[test]
    fn resources_and_their_bookings_survive() {
        let here = sample();
        let there = round_trip(&here);
        assert_eq!(there.resources.len(), 1);
        let ana = &there.resources[0];
        assert_eq!(ana.name, "Ana Reyes");
        assert_eq!(ana.group, "Survey");
        assert_eq!(ana.standard_rate, 75.0);
        assert_eq!(ana.overtime_rate, 112.5);
        assert_eq!(ana.cost_per_use, 40.0);
        assert_eq!(ana.max_units, 0.5);

        let survey = &there.tasks[0];
        assert_eq!(survey.assignments.len(), 1);
        assert_eq!(survey.assignments[0].resource, ana.id);
        assert_eq!(survey.assignments[0].units, 0.5);
    }

    #[test]
    fn a_cost_resource_is_still_a_cost_resource() {
        let mut here = Project::blank(moment(2026, 8, 17, 8));
        for kind in ResourceKind::ALL {
            let id = here.add_resource(kind.label());
            if let Some(resource) = here.resources.iter_mut().find(|r| r.id == id) {
                resource.kind = kind;
            }
        }
        let there = round_trip(&here);
        let kinds: Vec<ResourceKind> = there.resources.iter().map(|r| r.kind).collect();
        assert_eq!(kinds, ResourceKind::ALL.to_vec());
    }

    #[test]
    fn the_project_calendar_and_its_exceptions_survive() {
        let here = sample();
        let there = round_trip(&here);
        assert_eq!(there.calendar.name, here.calendar.name);
        assert_eq!(there.calendar.week, here.calendar.week);
        assert_eq!(there.calendar.exceptions, here.calendar.exceptions);
        assert!(!there.calendar.is_working_day(day(2026, 8, 26)));
    }

    #[test]
    fn a_base_calendar_with_its_own_week_survives() {
        let mut here = sample();
        let mut nights = WorkCalendar::standard();
        nights.name = "Night Shift".into();
        for day in nights.week.iter_mut().take(5) {
            *day = DayShifts::night();
        }
        // A four day week, so the Friday is the one that has to come back.
        nights.week[4] = DayShifts::nonworking();
        nights.exceptions.push(CalendarException {
            name: "Shutdown".into(),
            from: day(2026, 12, 24),
            to: day(2027, 1, 2),
            shifts: DayShifts::nonworking(),
            recurrence: None,
        });
        here.add_base_calendar(nights.clone());

        let there = round_trip(&here);
        let back = there
            .calendar_named("Night Shift")
            .expect("a base calendar goes into the library");
        assert_eq!(back.week, nights.week);
        assert_eq!(back.exceptions, nights.exceptions);
        assert!(!back.is_working_day(day(2026, 8, 21)), "Friday is off");
    }

    #[test]
    fn a_working_exception_keeps_the_hours_it_names() {
        let mut here = sample();
        here.calendar.exceptions.push(CalendarException {
            name: "Weekend push".into(),
            from: day(2026, 8, 29),
            to: day(2026, 8, 30),
            shifts: DayShifts {
                shifts: vec![Shift::new(9, 0, 13, 30)],
            },
            recurrence: None,
        });
        let there = round_trip(&here);
        let back = there
            .calendar
            .exceptions
            .iter()
            .find(|e| e.name == "Weekend push")
            .expect("kept");
        assert_eq!(back.from, day(2026, 8, 29));
        assert_eq!(back.to, day(2026, 8, 30));
        assert_eq!(back.shifts.shifts, vec![Shift::new(9, 0, 13, 30)]);
        assert!(there.calendar.is_working_day(day(2026, 8, 29)));
    }

    #[test]
    fn a_persons_own_calendar_and_their_leave_survive() {
        let mut here = sample();
        let mut four_day = WorkCalendar::standard();
        four_day.name = "Four Day Week".into();
        four_day.week[4] = DayShifts::nonworking();
        here.add_base_calendar(four_day);

        let ben = here.add_resource("Ben Okafor");
        let leave = CalendarException {
            name: "Leave".into(),
            from: day(2026, 8, 18),
            to: day(2026, 8, 19),
            shifts: DayShifts::nonworking(),
            recurrence: None,
        };
        if let Some(resource) = here.resources.iter_mut().find(|r| r.id == ben) {
            resource.base_calendar = "Four Day Week".into();
            resource.calendar_exceptions.push(leave.clone());
        }
        // Somebody who names a base and has no time off of their own.
        let cara = here.add_resource("Cara Lin");
        if let Some(resource) = here.resources.iter_mut().find(|r| r.id == cara) {
            resource.base_calendar = "Four Day Week".into();
        }

        let there = round_trip(&here);
        let back = there
            .resources
            .iter()
            .find(|r| r.name == "Ben Okafor")
            .expect("kept");
        assert_eq!(back.base_calendar, "Four Day Week");
        assert_eq!(back.calendar_exceptions, vec![leave]);

        let cara = there
            .resources
            .iter()
            .find(|r| r.name == "Cara Lin")
            .expect("kept");
        assert_eq!(cara.base_calendar, "Four Day Week");
        assert!(
            cara.calendar_exceptions.is_empty(),
            "nobody gains time off they never had"
        );

        // And the person's calendar is not left lying about in the library.
        assert!(there.calendar_named("Ben Okafor").is_none());
    }

    #[test]
    fn a_persons_leave_still_moves_their_work() {
        let mut here = sample();
        let id = here.allocate_task_id();
        here.tasks.push(Task::new(id, "Write it", 960));
        let ada = here.add_resource("Ada");
        if let Some(resource) = here.resources.iter_mut().find(|r| r.id == ada) {
            resource.calendar_exceptions.push(CalendarException {
                name: "Leave".into(),
                from: day(2026, 8, 18),
                to: day(2026, 8, 19),
                shifts: DayShifts::nonworking(),
                recurrence: None,
            });
        }
        if let Some(task) = here.task_mut(id) {
            task.assignments.push(Assignment {
                resource: ada,
                units: 1.0,
                ..Default::default()
            });
        }

        let mut there = round_trip(&here);
        schedule(&mut there).expect("the imported plan schedules");
        let back = there.tasks.iter().find(|t| t.name == "Write it").expect("kept");
        // Two days of work from Monday, with Ada away Tuesday and Wednesday.
        assert_eq!(back.scheduled.finish, moment(2026, 8, 20, 17));
    }

    #[test]
    fn a_task_calendar_survives() {
        let mut here = sample();
        let mut seven = WorkCalendar::standard();
        seven.name = "Seven Day".into();
        seven.week[5] = DayShifts::standard();
        seven.week[6] = DayShifts::standard();
        here.add_base_calendar(seven);
        if let Some(task) = here.tasks.first_mut() {
            task.calendar = "Seven Day".into();
            task.ignore_resource_calendars = true;
        }

        let there = round_trip(&here);
        assert_eq!(there.tasks[0].calendar, "Seven Day");
        assert!(there.tasks[0].ignore_resource_calendars);
    }

    #[test]
    fn a_baseline_survives() {
        let mut here = sample();
        schedule(&mut here).expect("schedules");
        here.set_baseline();
        let there = round_trip(&here);
        assert!(there.has_baseline());
        for (before, after) in here.tasks.iter().zip(&there.tasks) {
            let (Some(before), Some(after)) = (before.baselines[0], after.baselines[0]) else {
                panic!("every task was baselined");
            };
            assert_eq!(after.start, truncated(before.start));
            assert_eq!(after.finish, truncated(before.finish));
            assert_eq!(after.duration_minutes, before.duration_minutes);
            assert_eq!(after.work_minutes, before.work_minutes);
            assert_eq!(after.cost, before.cost);
        }
    }

    #[test]
    fn what_really_happened_survives() {
        let mut here = sample();
        if let Some(task) = here.tasks.first_mut() {
            task.actual_start = Some(moment(2026, 8, 17, 8));
            task.actual_finish = Some(moment(2026, 8, 18, 17));
            task.actual_work_minutes = 900;
            task.actual_cost = 675.0;
            task.remaining_work_minutes = 120;
            task.physical_percent_complete = Some(40);
            task.earned_value_method = EarnedValueMethod::PhysicalPercentComplete;
        }
        let there = round_trip(&here);
        let back = &there.tasks[0];
        assert_eq!(back.actual_start, Some(moment(2026, 8, 17, 8)));
        assert_eq!(back.actual_finish, Some(moment(2026, 8, 18, 17)));
        assert_eq!(back.actual_work_minutes, 900);
        assert_eq!(back.actual_cost, 675.0);
        assert_eq!(back.remaining_work_minutes, 120);
        assert_eq!(back.physical_percent_complete, Some(40));
        assert_eq!(
            back.earned_value_method,
            EarnedValueMethod::PhysicalPercentComplete
        );
    }

    #[test]
    fn a_manual_task_keeps_its_typed_start() {
        let mut here = sample();
        if let Some(task) = here.tasks.last_mut() {
            task.mode = TaskMode::Manual;
            task.manual_start = Some(moment(2026, 9, 7, 8));
        }
        let there = round_trip(&here);
        let back = there.tasks.last().expect("kept");
        assert_eq!(back.mode, TaskMode::Manual);
        assert_eq!(back.manual_start, Some(moment(2026, 9, 7, 8)));
    }

    #[test]
    fn an_inactive_task_stays_inactive() {
        let mut here = sample();
        if let Some(task) = here.tasks.first_mut() {
            task.active = false;
        }
        let there = round_trip(&here);
        assert!(!there.tasks[0].active);
        assert!(there.tasks[1].active);
    }

    #[test]
    fn an_empty_plan_writes_a_file_that_reads_back() {
        let here = Project::blank(moment(2026, 8, 17, 8));
        let xml = to_xml(&here).expect("written");
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>"));
        assert!(xml.contains(NAMESPACE));
        let there = from_xml(&xml).expect("read back");
        assert!(there.tasks.is_empty());
        assert!(there.resources.is_empty());
        assert_eq!(there.calendar.week, here.calendar.week);
    }

    #[test]
    fn the_dates_a_scheduled_plan_worked_out_come_back_the_same() {
        let mut here = sample();
        schedule(&mut here).expect("schedules");
        let mut there = round_trip(&here);
        schedule(&mut there).expect("schedules again");
        for (before, after) in here.tasks.iter().zip(&there.tasks) {
            assert_eq!(after.scheduled.start, before.scheduled.start, "{}", before.name);
            assert_eq!(after.scheduled.finish, before.scheduled.finish, "{}", before.name);
        }
    }

    /// The schema's own order for the elements this writer emits, taken from
    /// the Project Data Interchange schema. `Manual` and `Active` are the 2010
    /// additions and sit after everything the 2007 schema declares.
    const TASK_ORDER: [&str; 34] = [
        "UID", "ID", "Name", "Type", "CreateDate", "Contact", "WBS", "OutlineLevel", "Priority", "Start", "Finish",
        "Duration", "DurationFormat", "Work", "Stop", "Resume", "EffortDriven", "Recurring", "Estimated", "Milestone", "Summary", "Critical", "FixedCost",
        "FixedCostAccrual", "PercentComplete", "Cost", "ActualStart", "ActualFinish", "ActualCost",
        "ActualWork", "RemainingWork", "ConstraintType", "CalendarUID", "ConstraintDate",
    ];

    const TASK_TAIL: [&str; 20] = [
        "Deadline", "LevelingDelay", "LevelingDelayFormat", "Hyperlink", "HyperlinkAddress",
        "HyperlinkSubAddress", "IgnoreResourceCalendar", "Notes", "HideBar", "Rollup",
        "PhysicalPercentComplete", "EarnedValueMethod", "PredecessorLink", "ExtendedAttribute",
        "Baseline", "OutlineCode", "TimephasedData", "Manual", "Active", "DisplayOnTimeline",
    ];

    const PROJECT_ORDER: [&str; 53] = [
        "SaveVersion", "Name", "Title", "Subject", "Category", "Company", "Manager", "Author",
        "ScheduleFromStart", "StartDate", "FinishDate", "FYStartDate", "CriticalSlackLimit",
        "CurrencyDigits", "CurrencySymbol", "CurrencyCode", "CurrencySymbolPosition", "CalendarUID",
        "DefaultStartTime", "DefaultFinishTime", "MinutesPerDay", "MinutesPerWeek", "DaysPerMonth",
        "DefaultTaskType", "DefaultFixedCostAccrual", "DefaultStandardRate", "DefaultOvertimeRate",
        "DurationFormat", "WorkFormat", "EditableActualCosts", "HonorConstraints",
        "EarnedValueMethod", "MultipleCriticalPaths", "NewTasksEffortDriven",
        "SplitsInProgressTasks", "FiscalYearStart", "WeekStartDay", "MoveCompletedEndsBack",
        "MoveRemainingStartsBack", "MoveRemainingStartsForward", "MoveCompletedEndsForward",
        "BaselineForEarnedValue", "StatusDate", "CurrentDate", "Autolink", "DefaultTaskEVMethod",
        "OutlineCodes", "WBSMasks", "ExtendedAttributes", "Calendars", "Tasks", "Resources",
        "Assignments",
    ];

    const RESOURCE_ORDER: [&str; 30] = [
        "UID", "ID", "Name", "Type", "Initials", "MaterialLabel", "Code", "Group", "EmailAddress",
        "Hyperlink", "HyperlinkAddress", "HyperlinkSubAddress", "MaxUnits", "AccrueAt",
        "StandardRate", "StandardRateFormat", "OvertimeRate", "OvertimeRateFormat", "CostPerUse",
        "CalendarUID", "Notes", "IsGeneric", "IsInactive", "BookingType", "ExtendedAttribute",
        "OutlineCode", "AvailabilityPeriods", "Rates", "IsCostResource", "IsBudget",
    ];

    const ASSIGNMENT_ORDER: [&str; 18] = [
        "UID", "TaskUID", "ResourceUID", "PercentWorkComplete", "ActualCost", "ActualWork",
        "CostRateTable", "Delay", "LevelingDelay", "LevelingDelayFormat", "Notes", "OvertimeWork",
        "Units", "Work", "WorkContour", "BudgetCost", "BudgetWork", "TimephasedData",
    ];

    /// A definition and a row's value share the element name; a row's is
    /// FieldID then ValueID, and both are subsequences of this.
    const OUTLINE_CODE_ORDER: [&str; 8] = [
        "FieldID", "ValueID", "FieldName", "Alias", "Values", "LeafOnly", "OnlyTableValuesAllowed", "Masks",
    ];

    const RATE_ORDER: [&str; 8] = [
        "RatesFrom", "RatesTo", "RateTable", "StandardRate", "StandardRateFormat",
        "OvertimeRate", "OvertimeRateFormat", "CostPerUse",
    ];

    /// A definition (FieldID, FieldName, Alias, RestrictValues, ValueList)
    /// and a task's value (FieldID, Value, DurationFormat) share the element
    /// name, and each is a subsequence of this.
    const EXTENDED_ORDER: [&str; 8] = [
        "FieldID", "FieldName", "Value", "Alias", "Formula", "RestrictValues", "ValueList",
        "DurationFormat",
    ];

    const CALENDAR_ORDER: [&str; 7] = [
        "UID", "Name", "IsBaseCalendar", "BaseCalendarUID", "WeekDays", "Exceptions", "WorkWeeks",
    ];

    const WORK_WEEK_ORDER: [&str; 3] = ["TimePeriod", "Name", "WeekDays"];

    const TIMEPHASED_ORDER: [&str; 6] = ["Type", "UID", "Start", "Finish", "Unit", "Value"];

    const EXCEPTION_ORDER: [&str; 13] = [
        "EnteredByOccurrences", "TimePeriod", "Occurrences", "Name", "Type", "Period", "DaysOfWeek",
        "MonthItem", "MonthPosition", "Month", "MonthDay", "DayWorking",
        "WorkingTimes",
    ];

    /// The direct children of every `<parent>` in the document, in the order
    /// they were written.
    fn children_of(xml: &str, parent: &str) -> Vec<Vec<String>> {
        use quick_xml::Reader;
        use quick_xml::events::Event;

        let mut reader = Reader::from_str(xml);
        reader.config_mut().trim_text(true);
        let mut path: Vec<String> = Vec::new();
        let mut found: Vec<Vec<String>> = Vec::new();
        loop {
            match reader.read_event() {
                Ok(Event::Eof) | Err(_) => break,
                Ok(Event::Start(element)) => {
                    let name = String::from_utf8_lossy(element.name().as_ref()).to_string();
                    if name == parent {
                        found.push(Vec::new());
                    } else if path.last().map(String::as_str) == Some(parent)
                        && let Some(row) = found.last_mut()
                    {
                        row.push(name.clone());
                    }
                    path.push(name);
                }
                Ok(Event::End(_)) => {
                    path.pop();
                }
                _ => {}
            }
        }
        found
    }

    /// Whether what was written keeps to the order the schema declares. A
    /// repeatable element, a baseline or a link, may come several times in a
    /// row, which is one place in the sequence.
    fn in_schema_order(written: &[String], schema: &[&str]) -> bool {
        let mut written = written.to_vec();
        written.dedup();
        let mut at = 0usize;
        for name in &written {
            let Some(found) = schema[at..].iter().position(|s| s == name) else {
                return false;
            };
            at += found + 1;
        }
        true
    }

    #[test]
    fn every_element_is_written_in_the_order_the_schema_declares() {
        // Project validates a file against a sequence, not a set, and says
        // nothing useful when it refuses one. This is the guard on that.
        let mut here = sample();
        schedule(&mut here).expect("schedules");
        here.set_baseline();
        if let Some(task) = here.tasks.first_mut() {
            task.actual_start = Some(moment(2026, 8, 17, 8));
            task.actual_work_minutes = 480;
            task.actual_cost = 300.0;
            task.remaining_work_minutes = 480;
            task.physical_percent_complete = Some(25);
            task.calendar = here_calendar_name();
        }
        let mut four_day = WorkCalendar::standard();
        four_day.name = here_calendar_name();
        four_day.week[4] = DayShifts::nonworking();
        here.add_base_calendar(four_day);
        if let Some(resource) = here.resources.first_mut() {
            resource.email = "ana@example.com".into();
            resource.code = "AR-1".into();
            resource.notes = "Away in August".into();
            resource.calendar_exceptions.push(CalendarException {
                name: "Leave".into(),
                from: day(2026, 9, 14),
                to: day(2026, 9, 18),
                shifts: DayShifts::nonworking(),
                recurrence: None,
            });
        }

        dress_with_parity(&mut here);
        dress_with_package_zero(&mut here);

        let xml = to_xml(&here).expect("written");

        let full_task: Vec<&str> = TASK_ORDER.iter().chain(TASK_TAIL.iter()).copied().collect();
        for (which, rows, order) in [
            ("Project", children_of(&xml, "Project"), PROJECT_ORDER.to_vec()),
            ("Task", children_of(&xml, "Task"), full_task),
            ("Resource", children_of(&xml, "Resource"), RESOURCE_ORDER.to_vec()),
            ("Assignment", children_of(&xml, "Assignment"), ASSIGNMENT_ORDER.to_vec()),
            ("OutlineCode", children_of(&xml, "OutlineCode"), OUTLINE_CODE_ORDER.to_vec()),
            ("Rate", children_of(&xml, "Rate"), RATE_ORDER.to_vec()),
            (
                "ExtendedAttribute",
                children_of(&xml, "ExtendedAttribute"),
                EXTENDED_ORDER.to_vec(),
            ),
            ("Calendar", children_of(&xml, "Calendar"), CALENDAR_ORDER.to_vec()),
            ("Exception", children_of(&xml, "Exception"), EXCEPTION_ORDER.to_vec()),
            ("WorkWeek", children_of(&xml, "WorkWeek"), WORK_WEEK_ORDER.to_vec()),
            ("TimephasedData", children_of(&xml, "TimephasedData"), TIMEPHASED_ORDER.to_vec()),
        ] {
            assert!(!rows.is_empty(), "{which} was never written");
            for row in &rows {
                assert!(
                    in_schema_order(row, &order),
                    "{which} children are out of schema order: {row:?}"
                );
            }
        }

        // The three collections come last, and in this order.
        let root = children_of(&xml, "Project").pop().expect("a root");
        let tail: Vec<&String> = root
            .iter()
            .filter(|name| matches!(name.as_str(), "Calendars" | "Tasks" | "Resources" | "Assignments"))
            .collect();
        assert_eq!(tail, vec!["Calendars", "Tasks", "Resources", "Assignments"]);
    }

    /// Give a plan a value away from its default in every field Package 0
    /// added that MSPDI has an element for.
    fn dress_with_package_zero(project: &mut Project) {
        use crate::custom::{CustomKind, Slot};
        use crate::earned_value::EarnedValueMethod;
        use crate::parity::{
            AccrueAt, ExceptionRecurrence, RecurrencePattern, TaskType, WeekOfMonth,
        };

        project.subject = "Refit".into();
        project.manager = "M. Lead".into();
        project.priority = 700;
        let o = &mut project.options;
        o.default_task_type = TaskType::FixedDuration;
        o.new_tasks_effort_driven = true;
        o.autolink = true;
        o.split_in_progress = false;
        o.honor_constraints = false;
        o.multiple_critical_paths = true;
        o.week_starts_on = 6;
        o.fiscal_year_starts = 4;
        o.fiscal_year_uses_starting_year = true;
        o.default_start_time = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
        o.default_end_time = NaiveTime::from_hms_opt(18, 0, 0).unwrap();
        o.minutes_per_day = 450;
        o.minutes_per_week = 2250;
        o.days_per_month = 21;
        o.default_standard_rate = 55.5;
        o.default_overtime_rate = 80.0;
        o.default_fixed_cost_accrual = AccrueAt::End;
        o.default_earned_value_method = EarnedValueMethod::PhysicalPercentComplete;
        o.earned_value_baseline = 3;
        o.actual_costs_calculated = false;
        o.move_completed_back = true;
        o.and_move_remaining_back = true;
        o.and_move_completed_forward = true;

        let ana = project.resources[0].id;
        if let Some(task) = project.tasks.first_mut() {
            task.hyperlink = Some(Hyperlink {
                text: "Spec".into(),
                address: "https://example.com/spec".into(),
                sub_address: "section-2".into(),
            });
            task.hide_bar = true;
            task.rollup = true;
            task.on_timeline = true;
            task.created = Some(moment(2026, 8, 1, 10));
            task.contact = "Dana".into();
            task.assignment_notes.insert(ana, "Bring waders".into());
            if let Some(booking) = task.assignments.first_mut() {
                booking.delay_minutes = 240;
            }
        }
        if let Some(task) = project.tasks.get_mut(1) {
            task.marked_milestone = true;
        }
        if let Some(resource) = project.resources.first_mut() {
            resource.generic = true;
            resource.active = false;
            resource.booking = BookingType::Proposed;
            resource.hyperlink = Some(Hyperlink { text: String::new(), address: "mailto:ana@example.com".into(), sub_address: String::new() });
            resource.custom.insert(Slot::new(CustomKind::Text, 1), "North".into());
            resource.custom.insert(Slot::new(CustomKind::Number, 6), "12".into());
            resource.custom.insert(Slot::new(CustomKind::Flag, 10), "Yes".into());
        }
        let steel = project.add_resource("Steel");
        if let Some(resource) = project.resources.iter_mut().find(|r| r.id == steel) {
            resource.kind = ResourceKind::Material;
            resource.material_label = "t".into();
        }

        let every = |pattern, end| CalendarException {
            name: "Series".into(),
            from: day(2026, 9, 4),
            to: day(2026, 9, 4),
            shifts: DayShifts::nonworking(),
            recurrence: Some(ExceptionRecurrence { pattern, end }),
        };
        project.calendar.exceptions.push(every(
            RecurrencePattern::Weekly { every: 2, weekdays: 0b001_0000 },
            RecurrenceEnd::After(3),
        ));
        project.calendar.exceptions.push(CalendarException {
            from: day(2026, 9, 28),
            to: day(2026, 9, 28),
            ..every(
                RecurrencePattern::MonthlyOnWeekday { every: 1, week: WeekOfMonth::Last, weekday: 0 },
                RecurrenceEnd::Until(day(2027, 3, 31)),
            )
        });
        project.calendar.exceptions.push(CalendarException {
            from: day(2026, 12, 25),
            to: day(2026, 12, 25),
            ..every(RecurrencePattern::YearlyOnDate { month: 12, day: 25 }, RecurrenceEnd::After(5))
        });
        let mut summer = project.calendar.week.clone();
        summer[4] = DayShifts::nonworking();
        project.calendar.work_weeks.push(WorkWeek {
            name: "Summer".into(),
            from: day(2026, 7, 1),
            to: day(2026, 8, 31),
            week: summer,
        });
    }

    #[test]
    fn every_field_package_zero_added_survives_the_round_trip() {
        let mut here = sample();
        dress_with_package_zero(&mut here);
        let there = round_trip(&here);

        assert_eq!(there.subject, here.subject);
        assert_eq!(there.manager, here.manager);
        assert_eq!(there.priority, 700);
        let mut expected = here.options.clone();
        // Neither has an MSPDI element: they are Project settings kept with
        // the application rather than the file.
        expected.manual_calculation = there.options.manual_calculation;
        expected.automatic_leveling = there.options.automatic_leveling;
        assert_eq!(there.options, expected);

        assert_eq!(there.calendar.exceptions, here.calendar.exceptions);
        assert_eq!(there.calendar.work_weeks, here.calendar.work_weeks);

        let (before, after) = (&here.tasks[0], &there.tasks[0]);
        assert_eq!(after.hyperlink, before.hyperlink);
        assert!(after.hide_bar && after.rollup);
        assert!(after.on_timeline, "Display on Timeline survives");
        assert!(!there.tasks[1].on_timeline, "and is not set where it was not");
        assert_eq!(after.created, before.created);
        assert_eq!(after.contact, "Dana");
        assert_eq!(after.assignments[0].delay_minutes, 240);
        let ana = there.resources[0].id;
        assert_eq!(after.assignment_notes.get(&ana).map(String::as_str), Some("Bring waders"));
        assert!(there.tasks[1].marked_milestone);
        assert_eq!(there.tasks[1].duration_minutes, here.tasks[1].duration_minutes);
        assert!(!there.tasks[2].marked_milestone, "a zero length task is a milestone, not a marked one");

        let (before, after) = (&here.resources[0], &there.resources[0]);
        assert!(after.generic && !after.active);
        assert_eq!(after.booking, BookingType::Proposed);
        assert_eq!(after.hyperlink, before.hyperlink);
        assert_eq!(after.custom, before.custom);
        let steel = there.resources.iter().find(|r| r.name == "Steel").expect("Steel came back");
        assert_eq!(steel.material_label, "t");
    }

    #[test]
    fn a_plan_with_nothing_set_writes_none_of_the_new_row_elements() {
        // An older plan holds every new field at its default, and a row then
        // reads exactly as it always did.
        let mut here = sample();
        schedule(&mut here).expect("schedules");
        let xml = to_xml(&here).expect("written");
        for absent in [
            "<CreateDate>", "<Contact>", "<Hyperlink>", "<HideBar>", "<Rollup>", "<MaterialLabel>",
            "<IsGeneric>", "<IsInactive>", "<BookingType>", "<Delay>", "<WorkWeeks>", "<Period>",
            "<Subject>", "<Manager>",
        ] {
            assert!(!xml.contains(absent), "{absent} written for a plan that never set it");
        }
        // The header still says what it always said where it said anything.
        for present in [
            "<DefaultStartTime>08:00:00</DefaultStartTime>",
            "<MinutesPerDay>480</MinutesPerDay>",
            "<MinutesPerWeek>2400</MinutesPerWeek>",
            "<DefaultTaskType>0</DefaultTaskType>",
            "<DefaultFixedCostAccrual>3</DefaultFixedCostAccrual>",
            "<HonorConstraints>1</HonorConstraints>",
            "<WeekStartDay>1</WeekStartDay>",
        ] {
            assert!(xml.contains(present), "{present} missing");
        }
        let there = round_trip(&here);
        assert!(there.options.is_default(), "a plan with default options reads back with them");
    }

    /// Every `<TimephasedData>` as (type, start, finish, value).
    fn phases(xml: &str) -> Vec<(u32, String, String, String)> {
        let mut out = Vec::new();
        for block in xml.split("<TimephasedData>").skip(1) {
            let block = block.split("</TimephasedData>").next().unwrap_or_default();
            let field = |name: &str| {
                block
                    .split(&format!("<{name}>"))
                    .nth(1)
                    .and_then(|rest| rest.split(&format!("</{name}>")).next())
                    .unwrap_or_default()
                    .to_string()
            };
            out.push((field("Type").parse().unwrap_or(0), field("Start"), field("Finish"), field("Value")));
        }
        out
    }

    #[test]
    fn an_assignment_is_written_day_by_day_as_actual_then_remaining_work() {
        // Two days at half time is eight hours of work, four a day. Two hours
        // are done, so the first day is two actual and two remaining.
        let mut here = sample();
        here.tasks[0].assignments[0].actual_work_minutes = 120;
        schedule(&mut here).expect("schedules");
        let xml = to_xml(&here).expect("written");
        let rows: Vec<_> = phases(&xml).into_iter().filter(|row| row.0 <= 2).collect();
        assert_eq!(
            rows,
            vec![
                (2, "2026-08-17T08:00:00".into(), "2026-08-17T17:00:00".into(), "PT2H0M0S".into()),
                (1, "2026-08-17T08:00:00".into(), "2026-08-17T17:00:00".into(), "PT2H0M0S".into()),
                (1, "2026-08-18T08:00:00".into(), "2026-08-18T17:00:00".into(), "PT4H0M0S".into()),
            ]
        );
        assert!(xml.contains("<Unit>2</Unit>"), "a row is a day");
    }

    #[test]
    fn the_days_add_up_to_the_work_whatever_the_contour() {
        let mut here = sample();
        here.tasks[0].duration_minutes = 7 * 480;
        here.tasks[0].assignments[0].contour = WorkContour::Bell;
        schedule(&mut here).expect("schedules");
        let work = here.tasks[0].assignments[0].work_over(here.tasks[0].scheduled.duration_minutes);
        let xml = to_xml(&here).expect("written");
        let minutes: i64 = phases(&xml)
            .iter()
            .filter(|row| row.0 == 1)
            .filter_map(|row| crate::mspdi::parse_iso_duration(&row.3))
            .sum();
        assert_eq!(minutes, work);
        let read = round_trip(&here);
        assert_eq!(read.tasks[0].assignments[0].contour, WorkContour::Bell, "the shape travels by name");
        assert!(read.tasks[0].segments.is_empty(), "working days back to back are one stretch");
    }

    #[test]
    fn a_split_task_comes_back_split() {
        use crate::parity::TaskSegment;
        let mut here = sample();
        here.tasks[0].segments = vec![
            TaskSegment { gap_before_minutes: 0, duration_minutes: 480 },
            TaskSegment { gap_before_minutes: 480, duration_minutes: 480 },
        ];
        schedule(&mut here).expect("schedules");
        let there = round_trip(&here);
        assert_eq!(there.tasks[0].segments, here.tasks[0].segments);
    }

    #[test]
    fn a_saved_baseline_is_spread_over_its_own_days() {
        let mut here = sample();
        schedule(&mut here).expect("schedules");
        here.set_baseline();
        let xml = to_xml(&here).expect("written");
        let rows = phases(&xml);
        let baseline = here.tasks[0].baselines[0].expect("a baseline");
        let work: i64 = rows
            .iter()
            .filter(|row| row.0 == PHASE_TASK_BASELINE_WORK)
            .filter_map(|row| crate::mspdi::parse_iso_duration(&row.3))
            .sum();
        assert_eq!(work, baseline.work_minutes);
        let cost: f64 = rows
            .iter()
            .filter(|row| row.0 == PHASE_TASK_BASELINE_COST)
            .filter_map(|row| row.3.parse::<f64>().ok())
            .sum();
        let strip = here.tasks[1].baselines[0].expect("a baseline").cost;
        let strip_cost: f64 = cost - baseline.cost;
        assert!((strip_cost - strip).abs() < 0.005, "every task's cost is shared out in full");
    }

    #[test]
    fn later_baselines_use_their_own_type_codes() {
        // Baseline1 Work is 18, Baseline2 Work 24, Baseline10 Work 72.
        let code = |slot: u32| PHASE_TASK_BASELINE1_WORK + PHASE_BASELINE_STEP * (slot - 1);
        assert_eq!(code(1), 18);
        assert_eq!(code(2), 24);
        assert_eq!(code(10), 72);
    }

    fn here_calendar_name() -> String {
        "Four Day Week".into()
    }

    #[test]
    fn a_file_is_actually_written() {
        let dir = std::env::temp_dir().join("aop-mspdi-write-test");
        let path = dir.join("plan.xml");
        let _ = alterion_fs::remove_file(&path);
        save(&path, &sample()).expect("written");
        let text = alterion_fs::read_to_string(&path).expect("readable");
        assert!(text.contains("Bridge Refit"));
        let _ = alterion_fs::remove_file(&path);
    }
}

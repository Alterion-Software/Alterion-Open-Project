//! The arguments a command line carries, and how each is written and read.
//!
//! `render` and `parse` are each other's inverse for every type here, which is
//! what lets a round trip test hold for every command without listing them.

use chrono::{NaiveDate, NaiveDateTime};

use crate::{Field, LinkType, TaskMode};

/// A value that can be written into a script line and read back out of one.
pub trait ScriptArg: Sized {
    fn render(&self) -> String;
    /// The message is plain, without a line number: the caller knows the line.
    fn parse(text: &str) -> Result<Self, String>;
}

/// Give an enum a script spelling taken from its own variant names.
///
/// The `render` match is exhaustive on purpose. Adding a variant to one of
/// these enums stops the build here, rather than shipping something the ribbon
/// offers and no script can name.
#[macro_export]
macro_rules! enum_arg {
    ($ty:ident { $($variant:ident),* $(,)? }) => {
        impl $crate::command::ScriptArg for $ty {
            fn render(&self) -> String {
                match self {
                    $($ty::$variant => stringify!($variant).to_string(),)*
                }
            }

            fn parse(text: &str) -> Result<Self, String> {
                $(if text.eq_ignore_ascii_case(stringify!($variant)) {
                    return Ok($ty::$variant);
                })*
                Err(format!(
                    "expected one of {}, found {text}",
                    [$(stringify!($variant)),*].join(", ")
                ))
            }
        }
    };
}

/// A position as the planner sees it, counting from 1.
///
/// `Field::Id` renders `index + 1`, so a script that says `select_rows(3, 7)`
/// has to mean the two rows labelled 3 and 7 on screen. Every command
/// therefore carries `Row`, and the methods below are the one place it turns
/// into a `usize` offset. Doing the subtraction anywhere else is how a macro
/// system ends up off by one in half its commands.
///
/// Used for anything the planner counts from 1: task rows, resource rows and
/// column positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Row(pub u32);

/// A row a command named that is not there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowError {
    /// Rows are numbered from 1 the way the ID column shows them.
    CountsFromOne,
    NoSuchRow { row: u32, rows: usize },
}

impl Row {
    /// The offset this row points at, checked against how many there are.
    pub fn index(self, len: usize) -> Result<usize, RowError> {
        let index = self.offset()?;
        if index >= len {
            return Err(RowError::NoSuchRow { row: self.0, rows: len });
        }
        Ok(index)
    }

    /// The offset to insert at, which may legitimately be one past the end.
    pub fn insert_index(self, len: usize) -> Result<usize, RowError> {
        let index = self.offset()?;
        if index > len {
            return Err(RowError::NoSuchRow { row: self.0, rows: len });
        }
        Ok(index)
    }

    fn offset(self) -> Result<usize, RowError> {
        match self.0.checked_sub(1) {
            Some(index) => Ok(index as usize),
            None => Err(RowError::CountsFromOne),
        }
    }
}

/// A column of the resource sheet.
///
/// Named here instead of carried as a string key, so a typo in a script is
/// caught by the parser rather than silently changing nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceField {
    Name,
    Initials,
    Group,
    MaxUnits,
    Rate,
    Kind,
}

impl ResourceField {
    /// The key a resource sheet cell edit matches on.
    pub fn key(self) -> &'static str {
        match self {
            ResourceField::Name => "name",
            ResourceField::Initials => "initials",
            ResourceField::Group => "group",
            ResourceField::MaxUnits => "max",
            ResourceField::Rate => "rate",
            ResourceField::Kind => "kind",
        }
    }
}

enum_arg!(ResourceField { Name, Initials, Group, MaxUnits, Rate, Kind });
enum_arg!(TaskMode { Manual, Auto });

use crate::view::filter::TaskFilter;
enum_arg!(TaskFilter { All, Critical, Milestones, Incomplete });

impl ScriptArg for LinkType {
    /// Written the way a Predecessors cell writes it, so `3FS+2d` in the grid
    /// and `FS` in a script mean the same thing to the same reader.
    fn render(&self) -> String {
        self.code().to_string()
    }

    fn parse(text: &str) -> Result<Self, String> {
        LinkType::parse(text).ok_or_else(|| format!("expected FS, SS, FF or SF, found {text}"))
    }
}

impl ScriptArg for Field {
    /// A field is named by its variant rather than its label. Labels have
    /// spaces and punctuation in them and get reworded; the variant name is the
    /// part that is safe to write into a file somebody keeps.
    fn render(&self) -> String {
        format!("{self:?}")
    }

    fn parse(text: &str) -> Result<Self, String> {
        Field::ALL
            .into_iter()
            .find(|field| format!("{field:?}").eq_ignore_ascii_case(text))
            .ok_or_else(|| format!("there is no field called {text}"))
    }
}

impl ScriptArg for crate::patch::Patch {
    /// Its own text form, in quotes like any other text.
    fn render(&self) -> String {
        self.to_text().render()
    }

    fn parse(text: &str) -> Result<Self, String> {
        crate::patch::Patch::from_text(&String::parse(text)?).map_err(|e| e.to_string())
    }
}

impl ScriptArg for Option<Field> {
    fn render(&self) -> String {
        match self {
            Some(field) => field.render(),
            None => "none".to_string(),
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        if text.eq_ignore_ascii_case("none") {
            return Ok(None);
        }
        Field::parse(text).map(Some)
    }
}

impl ScriptArg for Row {
    fn render(&self) -> String {
        self.0.to_string()
    }

    fn parse(text: &str) -> Result<Self, String> {
        text.parse::<u32>()
            .map(Row)
            .map_err(|_| format!("expected a row number, found {text}"))
    }
}

impl ScriptArg for u8 {
    fn render(&self) -> String {
        self.to_string()
    }

    fn parse(text: &str) -> Result<Self, String> {
        text.parse::<u8>()
            .map_err(|_| format!("expected a whole number from 0 to 255, found {text}"))
    }
}

impl ScriptArg for i64 {
    fn render(&self) -> String {
        self.to_string()
    }

    fn parse(text: &str) -> Result<Self, String> {
        text.parse::<i64>()
            .map_err(|_| format!("expected a whole number, found {text}"))
    }
}

impl ScriptArg for f64 {
    /// A round figure is written without a trailing `.0`, because `100` is what
    /// a planner typing units expects to see written back.
    fn render(&self) -> String {
        if self.fract() == 0.0 && self.is_finite() {
            format!("{self:.0}")
        } else {
            self.to_string()
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        match text.parse::<f64>() {
            Ok(value) if value.is_finite() => Ok(value),
            _ => Err(format!("expected a number, found {text}")),
        }
    }
}

impl ScriptArg for bool {
    fn render(&self) -> String {
        if *self { "true" } else { "false" }.to_string()
    }

    fn parse(text: &str) -> Result<Self, String> {
        match text.to_ascii_lowercase().as_str() {
            "true" | "on" | "yes" => Ok(true),
            "false" | "off" | "no" => Ok(false),
            _ => Err(format!("expected true or false, found {text}")),
        }
    }
}

impl ScriptArg for String {
    fn render(&self) -> String {
        let mut out = String::with_capacity(self.len() + 2);
        out.push('"');
        for character in self.chars() {
            match character {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                other => out.push(other),
            }
        }
        out.push('"');
        out
    }

    fn parse(text: &str) -> Result<Self, String> {
        let inner = text
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .ok_or_else(|| format!("expected text in double quotes, found {text}"))?;
        let mut out = String::with_capacity(inner.len());
        let mut characters = inner.chars();
        while let Some(character) = characters.next() {
            if character != '\\' {
                out.push(character);
                continue;
            }
            match characters.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => return Err(format!("\\{other} means nothing in a script")),
                None => return Err("a backslash at the end of the text".to_string()),
            }
        }
        Ok(out)
    }
}

/// A moment, written the way [`parse_date`] reads it.
///
/// Always with the time, even at midnight: a bare date is read back as eight in
/// the morning, so writing one would not round trip.
const DATE_IN_SCRIPT: &str = "%Y-%m-%d %H:%M";

impl ScriptArg for NaiveDateTime {
    fn render(&self) -> String {
        self.format(DATE_IN_SCRIPT).to_string().render()
    }

    fn parse(text: &str) -> Result<Self, String> {
        let quoted = String::parse(text)?;
        parse_date(&quoted).ok_or_else(|| format!("{quoted} is not a date this build understands"))
    }
}

/// A date typed into a Start cell: the time typed with it, or Options >
/// Schedule's default start time when there is none, as Project does.
pub fn typed_start(project: &crate::model::Project, input: &str) -> Option<NaiveDateTime> {
    parse_date_at(input, project.options.default_start_time)
}

/// A date typed into a Finish cell for `row`: a milestone happens at the
/// first working moment of its day, anything else ends at the time typed or
/// at the default end time.
pub fn typed_finish(project: &crate::model::Project, row: usize, input: &str) -> Option<NaiveDateTime> {
    let date = parse_date_at(input, project.options.default_end_time)?;
    if project.tasks.get(row).is_some_and(|t| t.is_milestone()) {
        Some(project.calendar.next_working_instant(date.date().and_hms_opt(0, 0, 0).unwrap_or(date)))
    } else {
        Some(date)
    }
}

/// `parse_date`, with `time` for a date typed without one.
pub fn parse_date_at(input: &str, time: chrono::NaiveTime) -> Option<NaiveDateTime> {
    let text = input.trim();
    for format in ["%Y-%m-%d %H:%M", "%d/%m/%Y %H:%M", "%m/%d/%Y %H:%M"] {
        if let Ok(value) = NaiveDateTime::parse_from_str(text, format) {
            return Some(value);
        }
    }
    parse_date(text).map(|at| at.date().and_time(time))
}

/// Accepts `2026-08-17`, `17/08/2026` and `08/17/2026`, with optional time.
///
/// Here rather than in the application because a command that carries a date
/// has to mean the same moment on every copy that replays it, the server's
/// included.
pub fn parse_date(input: &str) -> Option<NaiveDateTime> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    for format in ["%Y-%m-%d %H:%M", "%d/%m/%Y %H:%M", "%m/%d/%Y %H:%M"] {
        if let Ok(value) = NaiveDateTime::parse_from_str(text, format) {
            return Some(value);
        }
    }
    for format in ["%Y-%m-%d", "%d/%m/%Y", "%m/%d/%Y", "%d %b %y", "%d %B %Y"] {
        if let Ok(date) = NaiveDate::parse_from_str(text, format) {
            return date.and_hms_opt(8, 0, 0);
        }
    }
    None
}

#[cfg(test)]
mod typed_date_tests {
    use super::*;
    use crate::model::Project;
    use chrono::{NaiveDate, NaiveTime};

    fn plan() -> Project {
        let start = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(8, 0, 0).unwrap();
        let mut project = Project::blank(start);
        project.push_task("Work", crate::MINUTES_PER_DAY);
        project.push_task("Gate", 0);
        project
    }

    #[test]
    fn a_bare_date_takes_the_default_start_and_end_times() {
        let mut project = plan();
        project.options.default_start_time = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
        project.options.default_end_time = NaiveTime::from_hms_opt(18, 0, 0).unwrap();
        let day = NaiveDate::from_ymd_opt(2026, 1, 7).unwrap();
        assert_eq!(typed_start(&project, "2026-01-07"), Some(day.and_hms_opt(9, 0, 0).unwrap()));
        assert_eq!(typed_finish(&project, 0, "2026-01-07"), Some(day.and_hms_opt(18, 0, 0).unwrap()));
        assert_eq!(
            typed_start(&project, "2026-01-07 13:30"),
            Some(day.and_hms_opt(13, 30, 0).unwrap()),
            "a typed time wins"
        );
        assert_eq!(typed_finish(&project, 1, "2026-01-07"), Some(day.and_hms_opt(8, 0, 0).unwrap()), "a milestone");
        assert_eq!(typed_start(&project, "soon"), None);
    }
}

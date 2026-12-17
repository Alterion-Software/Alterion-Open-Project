//! Reading a tool's arguments, with errors an assistant can act on.
//!
//! The bridge passes arguments through unchecked, so everything is checked
//! here, against the plan, where it can be checked properly. Every error names
//! the argument by its path (`tasks[2].duration`) and says what was expected,
//! because the reader is a model that will fix the call and try again, and a
//! vague refusal is a guess it has to make.

use alterion_shell::mcp::ToolError;
use aop_core::{ConstraintType, LinkType, Project, ResourceId, TaskId};
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use serde_json::{Map, Value};

pub type Checked<T> = Result<T, ToolError>;

/// One JSON object of arguments, and where it sits in the call.
pub struct Obj<'a> {
    map: &'a Map<String, Value>,
    at: String,
}

impl<'a> Obj<'a> {
    /// The object at `at`, or a refusal saying it is not one.
    pub fn of(value: &'a Value, at: impl Into<String>) -> Checked<Obj<'a>> {
        let at = at.into();
        match value {
            Value::Object(map) => Ok(Obj { map, at }),
            _ => Err(ToolError::invalid(format!("{} must be an object.", Self::label(&at)))),
        }
    }

    fn label(at: &str) -> &str {
        if at.is_empty() { "the arguments" } else { at }
    }

    /// The path of one of this object's fields, for messages.
    pub fn path(&self, key: &str) -> String {
        if self.at.is_empty() { key.to_string() } else { format!("{}.{key}", self.at) }
    }

    /// Refuse fields the tool does not have. A misspelt field silently
    /// ignored is an edit the assistant believes it made.
    pub fn allow(&self, keys: &[&str]) -> Checked<()> {
        match self.map.keys().find(|key| !keys.contains(&key.as_str())) {
            Some(unknown) => Err(ToolError::invalid(format!(
                "{} is not something this tool takes. It takes: {}.",
                self.path(unknown),
                keys.join(", ")
            ))),
            None => Ok(()),
        }
    }

    pub fn has(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    /// The raw value, with an explicit null read as absent.
    pub fn get(&self, key: &str) -> Option<&'a Value> {
        self.map.get(key).filter(|value| !value.is_null())
    }

    /// Whether the field was given as null on purpose, which some fields read
    /// as "clear it".
    pub fn is_null(&self, key: &str) -> bool {
        self.map.get(key).is_some_and(Value::is_null)
    }

    fn wrong(&self, key: &str, wanted: &str) -> ToolError {
        ToolError::invalid(format!("{} must be {wanted}.", self.path(key)))
    }

    pub fn text(&self, key: &str) -> Checked<Option<&'a str>> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.as_str())),
            Some(_) => Err(self.wrong(key, "text")),
        }
    }

    pub fn need_text(&self, key: &str) -> Checked<&'a str> {
        self.text(key)?.ok_or_else(|| ToolError::invalid(format!("{} is required.", self.path(key))))
    }

    pub fn flag(&self, key: &str) -> Checked<Option<bool>> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::Bool(flag)) => Ok(Some(*flag)),
            Some(_) => Err(self.wrong(key, "true or false")),
        }
    }

    pub fn whole(&self, key: &str, low: i64, high: i64) -> Checked<Option<i64>> {
        match self.get(key) {
            None => Ok(None),
            Some(value) => match value.as_i64() {
                Some(n) if (low..=high).contains(&n) => Ok(Some(n)),
                _ => Err(self.wrong(key, &format!("a whole number from {low} to {high}"))),
            },
        }
    }

    pub fn number(&self, key: &str) -> Checked<Option<f64>> {
        match self.get(key) {
            None => Ok(None),
            Some(value) => match value.as_f64() {
                Some(n) if n.is_finite() && n >= 0.0 => Ok(Some(n)),
                _ => Err(self.wrong(key, "a number, 0 or more")),
            },
        }
    }

    pub fn uid(&self, key: &str) -> Checked<Option<u32>> {
        match self.get(key) {
            None => Ok(None),
            Some(value) => match value.as_u64() {
                Some(n) if n >= 1 && n <= u32::MAX as u64 => Ok(Some(n as u32)),
                _ => Err(self.wrong(key, "a uid, a whole number from 1")),
            },
        }
    }

    pub fn need_uid(&self, key: &str) -> Checked<u32> {
        self.uid(key)?.ok_or_else(|| ToolError::invalid(format!("{} is required.", self.path(key))))
    }

    /// A list, or nothing when the field is absent.
    pub fn list(&self, key: &str) -> Checked<Option<&'a Vec<Value>>> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::Array(items)) => Ok(Some(items)),
            Some(_) => Err(self.wrong(key, "a list")),
        }
    }

    /// A list that must be there and must not be empty.
    pub fn need_list(&self, key: &str) -> Checked<&'a Vec<Value>> {
        match self.list(key)? {
            Some(items) if !items.is_empty() => Ok(items),
            _ => Err(ToolError::invalid(format!("{} is required, with at least one item.", self.path(key)))),
        }
    }

    /// A required, non-empty list of uids, each given once.
    pub fn need_uids(&self, key: &str) -> Checked<Vec<u32>> {
        let mut out = Vec::new();
        for (index, value) in self.need_list(key)?.iter().enumerate() {
            match value.as_u64() {
                Some(n) if n >= 1 && n <= u32::MAX as u64 => {
                    if out.contains(&(n as u32)) {
                        return Err(ToolError::invalid(format!("{}[{index}]: uid {n} is listed twice.", self.path(key))));
                    }
                    out.push(n as u32);
                }
                _ => return Err(ToolError::invalid(format!("{}[{index}] must be a uid, a whole number from 1.", self.path(key)))),
            }
        }
        Ok(out)
    }

    /// A plan's own date: `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM`, and whether a
    /// time was given.
    pub fn date(&self, key: &str) -> Checked<Option<(NaiveDate, Option<NaiveTime>)>> {
        match self.text(key)? {
            None => Ok(None),
            Some(text) => read_date(text)
                .map(Some)
                .ok_or_else(|| self.wrong(key, &format!("a date as YYYY-MM-DD or YYYY-MM-DDTHH:MM, not {text:?}"))),
        }
    }

    pub fn need_date(&self, key: &str) -> Checked<(NaiveDate, Option<NaiveTime>)> {
        self.date(key)?.ok_or_else(|| ToolError::invalid(format!("{} is required.", self.path(key))))
    }

    /// A duration in working time, in the plan's own units, with whether it
    /// was marked as an estimate.
    pub fn duration(&self, key: &str, project: &Project, unit: aop_core::DurationUnit) -> Checked<Option<(i64, bool)>> {
        match self.text(key)? {
            None => Ok(None),
            Some(text) => aop_core::parse_duration_with(text, unit, project.duration_units())
                .filter(|(minutes, _)| *minutes >= 0)
                .map(Some)
                .ok_or_else(|| self.wrong(key, &format!("a duration such as 3d, 4h, 2w or 30m, not {text:?}"))),
        }
    }

    pub fn link_type(&self, key: &str) -> Checked<LinkType> {
        match self.text(key)? {
            None => Ok(LinkType::FS),
            Some(text) => LinkType::parse(text).ok_or_else(|| self.wrong(key, "one of FS, SS, FF, SF")),
        }
    }

    pub fn lag(&self, key: &str, project: &Project) -> Checked<(i64, aop_core::LagFormat)> {
        match self.text(key)? {
            None => Ok((0, aop_core::LagFormat::Working)),
            Some(text) => aop_core::duration::parse_lag_with(text, project.duration_units())
                .ok_or_else(|| self.wrong(key, &format!("a lag such as 2d, -1d, 50% or 3ed, not {text:?}"))),
        }
    }

    pub fn constraint_type(&self, key: &str) -> Checked<ConstraintType> {
        let text = self.need_text(key)?;
        Ok(match text.to_ascii_lowercase().as_str() {
            "asap" => ConstraintType::AsSoonAsPossible,
            "alap" => ConstraintType::AsLateAsPossible,
            "snet" => ConstraintType::StartNoEarlierThan,
            "snlt" => ConstraintType::StartNoLaterThan,
            "fnet" => ConstraintType::FinishNoEarlierThan,
            "fnlt" => ConstraintType::FinishNoLaterThan,
            "mso" => ConstraintType::MustStartOn,
            "mfo" => ConstraintType::MustFinishOn,
            _ => return Err(self.wrong(key, "one of asap, alap, snet, snlt, fnet, fnlt, mso, mfo")),
        })
    }

    /// An absolute path.
    pub fn need_path(&self, key: &str) -> Checked<std::path::PathBuf> {
        let path = std::path::PathBuf::from(self.need_text(key)?);
        if !path.is_absolute() {
            return Err(self.wrong(key, "an absolute path"));
        }
        Ok(path)
    }

    /// A resource named by uid or by name.
    pub fn resource(&self, key: &str, project: &Project) -> Checked<ResourceId> {
        let found = match self.get(key) {
            None => return Err(ToolError::invalid(format!("{} is required.", self.path(key)))),
            Some(Value::String(name)) => resource_named(project, name),
            Some(value) => match value.as_u64() {
                Some(id) => project.resources.iter().find(|r| r.id as u64 == id).map(|r| r.id),
                None => return Err(self.wrong(key, "a resource uid or name")),
            },
        };
        found.ok_or_else(|| {
            ToolError::not_found(format!(
                "{}: there is no resource {} on the resource sheet. list_resources shows them; create_resources adds one.",
                self.path(key),
                self.get(key).map(Value::to_string).unwrap_or_default()
            ))
        })
    }
}

/// A resource by its exact name, or by its name ignoring case when only one
/// matches that way.
pub fn resource_named(project: &Project, name: &str) -> Option<ResourceId> {
    let name = name.trim();
    if let Some(exact) = project.resources.iter().find(|r| r.name == name) {
        return Some(exact.id);
    }
    let mut loose = project.resources.iter().filter(|r| r.name.eq_ignore_ascii_case(name));
    match (loose.next(), loose.next()) {
        (Some(only), None) => Some(only.id),
        _ => None,
    }
}

/// `YYYY-MM-DD`, with an optional `THH:MM` (or a space, and optional seconds).
pub fn read_date(text: &str) -> Option<(NaiveDate, Option<NaiveTime>)> {
    let text = text.trim();
    if let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return Some((date, None));
    }
    for format in ["%Y-%m-%dT%H:%M", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(at) = NaiveDateTime::parse_from_str(text, format) {
            return Some((at.date(), Some(at.time())));
        }
    }
    None
}

/// A time of day as `HH:MM`.
pub fn read_time(text: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(text.trim(), "%H:%M").ok()
}

/// The row a uid is on, or a refusal naming it.
pub fn row_of(project: &Project, uid: TaskId, at: &str) -> Checked<usize> {
    project
        .index_of(uid)
        .ok_or_else(|| ToolError::not_found(format!("{at}: there is no task with uid {uid}. list_tasks shows the uids.")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dates_read_with_and_without_a_time() {
        assert_eq!(read_date("2026-03-02").map(|d| d.1), Some(None));
        assert!(read_date("2026-03-02T13:30").is_some_and(|d| d.1.is_some()));
        assert!(read_date("02/03/2026").is_none(), "only the unambiguous form is read");
    }

    #[test]
    fn errors_name_the_field_by_its_path() {
        let value = json!({"tasks": [{"name": 4, "durration": "2d"}]});
        let top = Obj::of(&value, "").expect("an object");
        let first = Obj::of(&top.need_list("tasks").expect("a list")[0], "tasks[0]").expect("an object");
        let wrong = first.need_text("name").expect_err("not text");
        assert!(wrong.message.contains("tasks[0].name"), "{}", wrong.message);
        let misspelt = first.allow(&["name", "duration"]).expect_err("misspelt");
        assert!(misspelt.message.contains("tasks[0].durration"), "{}", misspelt.message);
        assert!(Obj::of(&json!([1]), "").is_err());
    }
}

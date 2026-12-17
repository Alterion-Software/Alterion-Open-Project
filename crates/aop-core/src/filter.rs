//! Filter and group definitions the planner writes, the way Microsoft Project
//! has them: a filter is rows of field, test and value joined by And or Or,
//! and a group is a named way of banding the rows.
//!
//! They live in the plan, as Project keeps them in the .mpp, so a filter
//! somebody built for a plan is there the next time anyone opens it. Applying
//! one, and the filters Project builds in, are the interface's business.

use chrono::{NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};

use crate::duration::parse_duration;
use crate::fields::Field;
use crate::grouping::GroupBy;
use crate::model::Project;

/// The comparison a filter row makes, worded as Project's Filter Definition
/// dialog words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Test {
    Equals,
    NotEquals,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    Within,
    NotWithin,
    Contains,
    NotContains,
}

impl Test {
    pub const ALL: [Test; 10] = [
        Test::Equals,
        Test::NotEquals,
        Test::Greater,
        Test::GreaterOrEqual,
        Test::Less,
        Test::LessOrEqual,
        Test::Within,
        Test::NotWithin,
        Test::Contains,
        Test::NotContains,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Test::Equals => "equals",
            Test::NotEquals => "does not equal",
            Test::Greater => "is greater than",
            Test::GreaterOrEqual => "is greater than or equal to",
            Test::Less => "is less than",
            Test::LessOrEqual => "is less than or equal to",
            Test::Within => "is within",
            Test::NotWithin => "is not within",
            Test::Contains => "contains",
            Test::NotContains => "does not contain",
        }
    }

    pub fn from_label(label: &str) -> Option<Test> {
        Test::ALL.into_iter().find(|t| t.label() == label)
    }

    /// Whether the test takes a second value, the upper end of a range.
    pub fn ranged(self) -> bool {
        matches!(self, Test::Within | Test::NotWithin)
    }
}

/// A value read for comparing. Dates, durations and numbers compare by
/// magnitude; anything else compares as text, ignoring case.
#[derive(Debug, Clone, PartialEq, PartialOrd)]
enum Value {
    Number(f64),
    Text(String),
}

fn read_value(text: &str, date_format: &str) -> Value {
    let trimmed = text.trim();
    for pattern in [date_format, "%Y-%m-%d", "%d/%m/%Y", "%m/%d/%Y", "%d %b %Y"] {
        if let Ok(at) = NaiveDateTime::parse_from_str(trimmed, pattern) {
            return Value::Number(at.and_utc().timestamp() as f64);
        }
        if let Ok(day) = NaiveDate::parse_from_str(trimmed, pattern) {
            return Value::Number(day.and_hms_opt(0, 0, 0).map_or(0.0, |at| at.and_utc().timestamp() as f64));
        }
    }
    // Money, percentages and plain numbers: the symbols around a figure are
    // how the table shows it, not part of the value.
    let bare: String = trimmed
        .chars()
        .filter(|c| !matches!(c, ',' | '%' | '$' | '\u{a3}' | '\u{20ac}' | '\u{a5}'))
        .collect();
    if let Ok(number) = bare.trim().parse::<f64>() {
        return Value::Number(number);
    }
    if let Some((minutes, _)) = parse_duration(trimmed) {
        return Value::Number(minutes as f64);
    }
    Value::Text(trimmed.to_lowercase())
}

/// Whether `cell` passes `test` against `value` (and `upper`, for a range).
///
/// Both sides have to read as the same kind for a magnitude test; a number
/// against a word falls back to comparing them as text, which is what
/// Project does with a value it cannot convert.
pub fn passes_test(cell: &str, test: Test, value: &str, upper: &str, date_format: &str) -> bool {
    let lower_case = |s: &str| s.to_lowercase();
    match test {
        Test::Contains => return lower_case(cell).contains(&lower_case(value.trim())),
        Test::NotContains => return !lower_case(cell).contains(&lower_case(value.trim())),
        _ => {}
    }
    let mut left = read_value(cell, date_format);
    let mut right = read_value(value, date_format);
    if std::mem::discriminant(&left) != std::mem::discriminant(&right) {
        left = Value::Text(lower_case(cell.trim()));
        right = Value::Text(lower_case(value.trim()));
    }
    let compare = |a: &Value, b: &Value| a.partial_cmp(b);
    use std::cmp::Ordering::*;
    match test {
        Test::Equals => left == right,
        Test::NotEquals => left != right,
        Test::Greater => compare(&left, &right) == Some(Greater),
        Test::GreaterOrEqual => matches!(compare(&left, &right), Some(Greater | Equal)),
        Test::Less => compare(&left, &right) == Some(Less),
        Test::LessOrEqual => matches!(compare(&left, &right), Some(Less | Equal)),
        Test::Within | Test::NotWithin => {
            let top = read_value(upper, date_format);
            let inside = matches!(compare(&left, &right), Some(Greater | Equal))
                && matches!(compare(&left, &top), Some(Less | Equal));
            inside == (test == Test::Within)
        }
        Test::Contains | Test::NotContains => unreachable!("handled above"),
    }
}

/// One row of a filter definition: And or Or with the rows above, a field, a
/// test and the value it is tested against.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilterRow {
    /// Joined to the rows above with And when true, Or when false. Ignored on
    /// the first row.
    pub and: bool,
    pub field: Field,
    pub test: Test,
    pub value: String,
    /// The top of the range for `is within` and `is not within`.
    #[serde(default)]
    pub upper: String,
}

impl Default for FilterRow {
    /// Name contains nothing yet: the row a new definition starts with.
    fn default() -> Self {
        Self { and: true, field: Field::Name, test: Test::Contains, value: String::new(), upper: String::new() }
    }
}

/// A filter the planner defined.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilterDef {
    pub name: String,
    pub rows: Vec<FilterRow>,
    /// Project's "Show related summary rows": keep a summary on screen when
    /// any task under it passes.
    #[serde(default)]
    pub show_summary_rows: bool,
}

impl FilterDef {
    /// Rows are read top to bottom, each And or Or with everything above it,
    /// as Project reads them.
    pub fn passes(&self, project: &Project, index: usize, date_format: &str) -> bool {
        let mut result: Option<bool> = None;
        for row in &self.rows {
            let cell = row.field.value(project, index, date_format);
            let here = passes_test(&cell, row.test, &row.value, &row.upper, date_format);
            result = Some(match result {
                None => here,
                Some(sofar) if row.and => sofar && here,
                Some(sofar) => sofar || here,
            });
        }
        result.unwrap_or(true)
    }
}

/// A group the planner defined.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupDef {
    pub name: String,
    pub spec: GroupBy,
}

impl Project {
    /// Add a filter definition, or replace the one with the same name.
    pub fn save_filter(&mut self, def: FilterDef) {
        match self.filters.iter_mut().find(|f| f.name == def.name) {
            Some(existing) => *existing = def,
            None => self.filters.push(def),
        }
    }

    /// Add a group definition, or replace the one with the same name.
    pub fn save_group(&mut self, def: GroupDef) {
        match self.groups.iter_mut().find(|g| g.name == def.name) {
            Some(existing) => *existing = def,
            None => self.groups.push(def),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnitudes_compare_as_numbers_not_as_text() {
        assert!(passes_test("10 days", Test::Greater, "9d", "", "%Y-%m-%d"));
        assert!(passes_test("$1,200.00", Test::GreaterOrEqual, "1000", "", "%Y-%m-%d"));
        assert!(passes_test("2026-03-04", Test::Within, "2026-03-01", "2026-03-31", "%Y-%m-%d"));
        assert!(!passes_test("2026-04-04", Test::Within, "2026-03-01", "2026-03-31", "%Y-%m-%d"));
    }

    #[test]
    fn text_tests_ignore_case() {
        assert!(passes_test("Pour Foundations", Test::Contains, "pour", "", "%Y-%m-%d"));
        assert!(passes_test("Pour", Test::Equals, "POUR", "", "%Y-%m-%d"));
        assert!(passes_test("Pour", Test::NotContains, "frame", "", "%Y-%m-%d"));
    }

    #[test]
    fn definitions_are_kept_by_name() {
        let mut project = Project::blank(NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(8, 0, 0).unwrap());
        let def = FilterDef { name: "Mine".into(), rows: vec![FilterRow::default()], show_summary_rows: true };
        project.save_filter(def.clone());
        project.save_filter(FilterDef { show_summary_rows: false, ..def });
        assert_eq!(project.filters.len(), 1);
        assert!(!project.filters[0].show_summary_rows, "the second save replaced the first");
        let group = GroupDef { name: "By start".into(), spec: GroupBy::new(Field::Start) };
        project.save_group(group.clone());
        project.save_group(group);
        assert_eq!(project.groups.len(), 1);
    }
}

//! Outline codes and WBS codes, held to their masks the way Project holds them.
//!
//! Both are hierarchical codes such as `EU.FR.02` or `P7-1.A.03`, and both are
//! described by a code mask: one entry per level saying whether the level is
//! numbers, uppercase letters, lowercase letters or any characters, how long it
//! is, and what separator follows it. Project checks every code typed against
//! that mask, and for outline codes against the lookup table as well. It
//! generates WBS codes from the mask as tasks are added, and Renumber writes
//! them out again in outline order.

use std::fmt;

use crate::model::Project;
use crate::parity::{CodeCharacters, CodeMaskLevel, OutlineCodeDefinition, WbsMask};

/// Why a code was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeError {
    /// No outline code with this number is defined in the plan.
    NoSuchCode(u8),
    /// The code has more levels than the mask describes.
    TooDeep { levels: usize },
    /// A level is the wrong length for the mask. Levels count from 1.
    WrongLength { level: usize, expected: u8 },
    /// A level holds characters its mask does not allow.
    WrongCharacters { level: usize, expected: CodeCharacters },
    /// A level is empty, as in `EU..02`.
    EmptyLevel { level: usize },
    /// The WBS code does not start with the plan's prefix.
    MissingPrefix,
    /// The definition only allows values from its lookup table.
    NotListed,
    /// The definition only allows values with nothing below them.
    NotLeaf,
    /// A lookup table value whose parent is not in the table.
    MissingParent(String),
    /// A value that appears twice in a lookup table, or a WBS code another
    /// task already has.
    Duplicate(String),
    /// No task or resource at that position.
    NoSuchRow,
}

impl fmt::Display for CodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodeError::NoSuchCode(number) => write!(f, "Outline Code{number} is not defined"),
            CodeError::TooDeep { levels } => write!(f, "the code has {levels} levels, more than the mask allows"),
            CodeError::WrongLength { level, expected } => {
                write!(f, "level {level} must be {expected} characters long")
            }
            CodeError::WrongCharacters { level, expected } => {
                write!(f, "level {level} must be {}", characters_label(*expected))
            }
            CodeError::EmptyLevel { level } => write!(f, "level {level} is empty"),
            CodeError::MissingPrefix => f.write_str("the code does not start with the project's prefix"),
            CodeError::NotListed => f.write_str("only values in the lookup table are allowed"),
            CodeError::NotLeaf => f.write_str("only values with nothing below them are allowed"),
            CodeError::MissingParent(code) => write!(f, "{code} has no parent in the lookup table"),
            CodeError::Duplicate(code) => write!(f, "{code} is already used"),
            CodeError::NoSuchRow => f.write_str("there is no such row"),
        }
    }
}

impl std::error::Error for CodeError {}

/// How Project's Code Mask dialog names each kind of level.
pub fn characters_label(characters: CodeCharacters) -> &'static str {
    match characters {
        CodeCharacters::Numbers => "Numbers",
        CodeCharacters::UppercaseLetters => "Uppercase Letters",
        CodeCharacters::LowercaseLetters => "Lowercase Letters",
        CodeCharacters::Characters => "Characters",
    }
}

/// The mask entry for a level, counting from 0. A WBS mask lets levels deeper
/// than its list follow the last entry; an outline code mask does not.
fn level_mask(mask: &[CodeMaskLevel], level: usize, repeat_last: bool) -> Option<&CodeMaskLevel> {
    mask.get(level).or_else(|| if repeat_last { mask.last() } else { None })
}

/// Split a code into its levels by the mask's separators and lengths.
///
/// A fixed length level is cut at its length; an "Any" length level runs to
/// its separator. The pieces are checked by `check_levels`, not here, so a
/// code with the wrong separator shows up as a level of the wrong shape.
fn split<'a>(mask: &[CodeMaskLevel], code: &'a str, repeat_last: bool) -> Result<Vec<&'a str>, CodeError> {
    let mut levels = Vec::new();
    let mut rest = code;
    while !rest.is_empty() {
        let Some(entry) = level_mask(mask, levels.len(), repeat_last) else {
            return Err(CodeError::TooDeep { levels: levels.len() + 1 });
        };
        let cut = if entry.length > 0 {
            rest.char_indices().nth(entry.length as usize).map_or(rest.len(), |(at, _)| at)
        } else if entry.separator.is_empty() {
            rest.len()
        } else {
            rest.find(entry.separator.as_str()).unwrap_or(rest.len())
        };
        levels.push(&rest[..cut]);
        rest = &rest[cut..];
        if !rest.is_empty() {
            // A deeper level follows, so this level's separator must be here.
            match rest.strip_prefix(entry.separator.as_str()) {
                Some(after) if !entry.separator.is_empty() => {
                    rest = after;
                    if rest.is_empty() {
                        return Err(CodeError::EmptyLevel { level: levels.len() + 1 });
                    }
                }
                _ => {
                    return Err(CodeError::WrongLength { level: levels.len(), expected: entry.length });
                }
            }
        }
    }
    Ok(levels)
}

fn fits(characters: CodeCharacters, piece: &str) -> bool {
    match characters {
        CodeCharacters::Numbers => piece.chars().all(|c| c.is_ascii_digit()),
        CodeCharacters::UppercaseLetters => piece.chars().all(|c| c.is_alphabetic() && !c.is_lowercase()),
        CodeCharacters::LowercaseLetters => piece.chars().all(|c| c.is_alphabetic() && !c.is_uppercase()),
        CodeCharacters::Characters => true,
    }
}

fn check_levels(mask: &[CodeMaskLevel], code: &str, repeat_last: bool) -> Result<Vec<String>, CodeError> {
    let levels = split(mask, code, repeat_last)?;
    for (at, piece) in levels.iter().enumerate() {
        let entry = level_mask(mask, at, repeat_last).expect("split checked the depth");
        let level = at + 1;
        if piece.is_empty() {
            return Err(CodeError::EmptyLevel { level });
        }
        if entry.length > 0 && piece.chars().count() != entry.length as usize {
            return Err(CodeError::WrongLength { level, expected: entry.length });
        }
        if !fits(entry.characters, piece) {
            return Err(CodeError::WrongCharacters { level, expected: entry.characters });
        }
    }
    Ok(levels.into_iter().map(str::to_string).collect())
}

/// Join levels back into a code with the mask's separators.
fn join(mask: &[CodeMaskLevel], levels: &[String], repeat_last: bool) -> String {
    let mut code = String::new();
    for (at, piece) in levels.iter().enumerate() {
        if at > 0 {
            let separator = level_mask(mask, at - 1, repeat_last).map_or(".", |entry| entry.separator.as_str());
            code.push_str(separator);
        }
        code.push_str(piece);
    }
    code
}

/// Check a code's shape against an outline code's mask. An empty mask accepts
/// any text, as an outline code with no mask does in Project.
pub fn check_mask(definition: &OutlineCodeDefinition, code: &str) -> Result<(), CodeError> {
    if definition.mask.is_empty() {
        return Ok(());
    }
    check_levels(&definition.mask, code, false).map(|_| ())
}

/// The code one level up, or `None` for a top level code.
pub fn parent_code(definition: &OutlineCodeDefinition, code: &str) -> Option<String> {
    if definition.mask.is_empty() {
        return None;
    }
    let levels = split(&definition.mask, code, false).ok()?;
    (levels.len() > 1).then(|| {
        let owned: Vec<String> = levels[..levels.len() - 1].iter().map(|s| s.to_string()).collect();
        join(&definition.mask, &owned, false)
    })
}

/// Whether a value may go into a task or resource for this outline code.
///
/// Clearing a value is always allowed. Otherwise the mask comes first, then
/// "Only allow codes listed in the lookup table", then "Only allow selection
/// of codes with no subordinate values". Listed values match without regard
/// to case, as Project's lookup does. With only listed values on and an empty
/// table nothing can be chosen, which is Project's rule too.
pub fn validate(definition: &OutlineCodeDefinition, value: &str) -> Result<(), CodeError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(());
    }
    check_mask(definition, value)?;
    let listed = definition.values.iter().any(|entry| entry.code.eq_ignore_ascii_case(value));
    if definition.only_listed_values && !listed {
        return Err(CodeError::NotListed);
    }
    if definition.only_leaf_values {
        let has_children = definition.values.iter().any(|entry| {
            parent_code(definition, &entry.code).is_some_and(|parent| parent.eq_ignore_ascii_case(value))
        });
        if has_children {
            return Err(CodeError::NotLeaf);
        }
    }
    Ok(())
}

/// Problems with a lookup table, by position: values that break the mask,
/// values that appear twice, and values whose parent is missing. Project will
/// not close the lookup table dialog while any of these remain.
pub fn validate_table(definition: &OutlineCodeDefinition) -> Vec<(usize, CodeError)> {
    let mut seen = std::collections::HashSet::new();
    let listed: std::collections::HashSet<String> =
        definition.values.iter().map(|entry| entry.code.to_lowercase()).collect();
    let mut problems = Vec::new();
    for (at, entry) in definition.values.iter().enumerate() {
        if let Err(error) = check_mask(definition, &entry.code) {
            problems.push((at, error));
        } else if !seen.insert(entry.code.to_lowercase()) {
            problems.push((at, CodeError::Duplicate(entry.code.clone())));
        } else if let Some(parent) = parent_code(definition, &entry.code)
            && !listed.contains(&parent.to_lowercase())
        {
            problems.push((at, CodeError::MissingParent(parent)));
        }
    }
    problems
}

/// The name an outline code shows: its alias, or "Outline Code" and its
/// number.
pub fn title(definition: &OutlineCodeDefinition) -> String {
    if definition.alias.trim().is_empty() {
        format!("Outline Code{}", definition.number)
    } else {
        definition.alias.clone()
    }
}

fn definition(project: &Project, number: u8) -> Result<&OutlineCodeDefinition, CodeError> {
    project
        .outline_codes
        .iter()
        .find(|code| code.number == number)
        .ok_or(CodeError::NoSuchCode(number))
}

/// The value as the lookup table spells it, so "eu" typed against a table
/// holding "EU" is stored as "EU".
fn canonical(definition: &OutlineCodeDefinition, value: &str) -> String {
    definition
        .values
        .iter()
        .find(|entry| entry.code.eq_ignore_ascii_case(value))
        .map_or_else(|| value.to_string(), |entry| entry.code.clone())
}

/// Give a task a value for an outline code, if the code will take it. An
/// empty value clears it.
pub fn set_task_code(project: &mut Project, index: usize, number: u8, value: &str) -> Result<(), CodeError> {
    let definition = definition(project, number)?;
    validate(definition, value)?;
    let stored = canonical(definition, value.trim());
    let task = project.tasks.get_mut(index).ok_or(CodeError::NoSuchRow)?;
    if stored.is_empty() {
        task.outline_codes.remove(&number);
    } else {
        task.outline_codes.insert(number, stored);
    }
    Ok(())
}

/// Give a resource a value for an outline code, under the same rules as a
/// task.
pub fn set_resource_code(project: &mut Project, index: usize, number: u8, value: &str) -> Result<(), CodeError> {
    let definition = definition(project, number)?;
    validate(definition, value)?;
    let stored = canonical(definition, value.trim());
    let resource = project.resources.get_mut(index).ok_or(CodeError::NoSuchRow)?;
    if stored.is_empty() {
        resource.outline_codes.remove(&number);
    } else {
        resource.outline_codes.insert(number, stored);
    }
    Ok(())
}

// ---- WBS -------------------------------------------------------------------

/// The text a level shows for its `n`th entry, counting from 1.
///
/// Numbers count and are padded with zeros to a fixed length. Letters count
/// A to Z, then AA, AB, as Project's do, or at a fixed length run AA, AB from
/// the start. "Characters" cannot be counted, so Project writes an asterisk
/// for the planner to replace, and so does this.
fn level_text(entry: &CodeMaskLevel, n: u32) -> String {
    let width = entry.length as usize;
    let letters = |upper: bool| {
        let base = if upper { b'A' } else { b'a' };
        let mut out = Vec::new();
        if width > 0 {
            let mut rest = n - 1;
            for _ in 0..width {
                out.push(base + (rest % 26) as u8);
                rest /= 26;
            }
        } else {
            let mut rest = n;
            while rest > 0 {
                rest -= 1;
                out.push(base + (rest % 26) as u8);
                rest /= 26;
            }
        }
        out.reverse();
        String::from_utf8(out).expect("ASCII letters")
    };
    match entry.characters {
        CodeCharacters::Numbers => format!("{n:0width$}"),
        CodeCharacters::UppercaseLetters => letters(true),
        CodeCharacters::LowercaseLetters => letters(false),
        CodeCharacters::Characters => "*".repeat(width.max(1)),
    }
}

/// The code the mask generates from a row's outline position.
fn generated(mask: &WbsMask, counters: &[u32]) -> String {
    let levels: Vec<String> = counters
        .iter()
        .enumerate()
        .map(|(at, &n)| level_text(level_mask(&mask.levels, at, true).expect("a defined mask"), n))
        .collect();
    format!("{}{}", mask.prefix, join(&mask.levels, &levels, true))
}

/// Every task's WBS code, in one pass over the outline.
///
/// A code typed into a task wins. Otherwise the plan's mask generates one,
/// and a plan with the default mask gets the dotted outline number it has
/// always shown.
pub fn wbs_codes(project: &Project) -> Vec<String> {
    let mut counters: Vec<u32> = Vec::new();
    project
        .tasks
        .iter()
        .enumerate()
        .map(|(index, task)| {
            let level = task.outline_level as usize;
            counters.resize(level + 1, 0);
            counters[level] += 1;
            if !task.wbs_code.is_empty() {
                task.wbs_code.clone()
            } else if project.wbs_mask.is_default() {
                project.wbs(index)
            } else {
                generated(&project.wbs_mask, &counters)
            }
        })
        .collect()
}

/// One task's WBS code. For a whole column use `wbs_codes`, which is one pass
/// rather than one per row.
pub fn wbs_code(project: &Project, index: usize) -> String {
    let Some(task) = project.tasks.get(index) else {
        return String::new();
    };
    if !task.wbs_code.is_empty() {
        return task.wbs_code.clone();
    }
    if project.wbs_mask.is_default() {
        return project.wbs(index);
    }
    let mut counters: Vec<u32> = Vec::new();
    for row in &project.tasks[..=index] {
        let level = row.outline_level as usize;
        counters.resize(level + 1, 0);
        counters[level] += 1;
    }
    generated(&project.wbs_mask, &counters)
}

/// Check a WBS code against the plan's mask: the prefix, then each level.
pub fn validate_wbs(mask: &WbsMask, code: &str) -> Result<(), CodeError> {
    let rest = code.strip_prefix(mask.prefix.as_str()).ok_or(CodeError::MissingPrefix)?;
    if mask.levels.is_empty() {
        return Ok(());
    }
    if rest.is_empty() {
        return Err(CodeError::EmptyLevel { level: 1 });
    }
    check_levels(&mask.levels, rest, true).map(|_| ())
}

/// Type a WBS code into a task, as editing the WBS cell does in Project.
///
/// The code is held to the mask, and with `unique` (Project's "Verify
/// uniqueness of new WBS codes", on by default) it may not be one another
/// task already shows. An empty code goes back to the generated one.
pub fn set_wbs_code(project: &mut Project, index: usize, code: &str, unique: bool) -> Result<(), CodeError> {
    let code = code.trim();
    if index >= project.tasks.len() {
        return Err(CodeError::NoSuchRow);
    }
    if !code.is_empty() {
        if !project.wbs_mask.is_default() {
            validate_wbs(&project.wbs_mask, code)?;
        }
        if unique {
            let clash = wbs_codes(project).iter().enumerate().any(|(at, other)| at != index && other == code);
            if clash {
                return Err(CodeError::Duplicate(code.to_string()));
            }
        }
    }
    project.tasks[index].wbs_code = code.to_string();
    Ok(())
}

/// Project's Renumber: put the generated codes back on a run of tasks, or on
/// every task, throwing away anything typed over them. Returns how many
/// tasks changed.
pub fn renumber_wbs(project: &mut Project, rows: Option<std::ops::Range<usize>>) -> usize {
    let rows = rows.unwrap_or(0..project.tasks.len());
    let end = rows.end.min(project.tasks.len());
    let mut changed = 0;
    for task in &mut project.tasks[rows.start.min(end)..end] {
        if !task.wbs_code.is_empty() {
            task.wbs_code.clear();
            changed += 1;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parity::OutlineCodeValue;

    fn level(characters: CodeCharacters, length: u8, separator: &str) -> CodeMaskLevel {
        CodeMaskLevel { characters, length, separator: separator.into() }
    }

    /// A region code like Project's own example: two uppercase letters, then
    /// two more, then a two digit number.
    fn region() -> OutlineCodeDefinition {
        let values = ["EU", "EU.FR", "EU.FR.01", "EU.DE", "NA"]
            .iter()
            .map(|code| OutlineCodeValue { code: code.to_string(), description: String::new() })
            .collect();
        OutlineCodeDefinition {
            number: 2,
            alias: "Region".into(),
            mask: vec![
                level(CodeCharacters::UppercaseLetters, 2, "."),
                level(CodeCharacters::UppercaseLetters, 2, "."),
                level(CodeCharacters::Numbers, 2, "."),
            ],
            values,
            only_listed_values: false,
            only_leaf_values: false,
        }
    }

    #[test]
    fn codes_are_held_to_the_mask_level_by_level() {
        let code = region();
        assert_eq!(check_mask(&code, "EU.FR.01"), Ok(()));
        assert_eq!(check_mask(&code, "EU"), Ok(()), "a code may stop at any level");
        assert_eq!(
            check_mask(&code, "eu"),
            Err(CodeError::WrongCharacters { level: 1, expected: CodeCharacters::UppercaseLetters })
        );
        assert_eq!(check_mask(&code, "EU.FR.1"), Err(CodeError::WrongLength { level: 3, expected: 2 }));
        assert_eq!(
            check_mask(&code, "EU.FR.AB"),
            Err(CodeError::WrongCharacters { level: 3, expected: CodeCharacters::Numbers })
        );
        assert_eq!(check_mask(&code, "EU.FR.01.02"), Err(CodeError::TooDeep { levels: 4 }));
        assert_eq!(check_mask(&code, "EU-FR"), Err(CodeError::WrongLength { level: 1, expected: 2 }));
        assert_eq!(check_mask(&code, "EU."), Err(CodeError::EmptyLevel { level: 2 }));
    }

    #[test]
    fn any_length_levels_run_to_their_separator() {
        let mut code = region();
        code.mask = vec![level(CodeCharacters::Characters, 0, "-"), level(CodeCharacters::LowercaseLetters, 0, "")];
        assert_eq!(check_mask(&code, "Site 4-north"), Ok(()));
        assert_eq!(parent_code(&code, "Site 4-north").as_deref(), Some("Site 4"));
        assert!(check_mask(&code, "Site-North").is_err());
        code.mask.clear();
        assert_eq!(check_mask(&code, "anything at all"), Ok(()), "no mask, no rule");
    }

    #[test]
    fn listed_and_leaf_only_options_narrow_what_can_be_chosen() {
        let mut code = region();
        assert_eq!(validate(&code, "AS"), Ok(()));
        code.only_listed_values = true;
        assert_eq!(validate(&code, "AS"), Err(CodeError::NotListed));
        assert_eq!(validate(&code, "eu"), Err(CodeError::WrongCharacters {
            level: 1,
            expected: CodeCharacters::UppercaseLetters
        }));
        assert_eq!(validate(&code, ""), Ok(()), "clearing is always allowed");
        code.only_leaf_values = true;
        assert_eq!(validate(&code, "EU.FR"), Err(CodeError::NotLeaf));
        assert_eq!(validate(&code, "EU.DE"), Ok(()));
        assert_eq!(validate(&code, "EU.FR.01"), Ok(()));
        code.values.clear();
        assert_eq!(validate(&code, "NA"), Err(CodeError::NotListed), "an empty table lists nothing");
    }

    #[test]
    fn a_lookup_table_needs_parents_and_no_repeats() {
        let mut code = region();
        assert!(validate_table(&code).is_empty());
        code.values.push(OutlineCodeValue { code: "AS.JP".into(), description: String::new() });
        code.values.push(OutlineCodeValue { code: "eu".into(), description: String::new() });
        code.values.push(OutlineCodeValue { code: "NA".into(), description: String::new() });
        let problems = validate_table(&code);
        assert_eq!(problems[0], (5, CodeError::MissingParent("AS".into())));
        assert!(matches!(problems[1], (6, CodeError::WrongCharacters { .. })));
        assert_eq!(problems[2], (7, CodeError::Duplicate("NA".into())));
    }

    #[test]
    fn tasks_and_resources_carry_their_own_values() {
        let mut project = Project::default();
        project.push_task("Survey", 480);
        project.add_resource("Ada");
        let mut code = region();
        code.only_listed_values = true;
        project.outline_codes.push(code);

        assert_eq!(set_task_code(&mut project, 0, 2, "eu.fr"), Err(CodeError::WrongCharacters {
            level: 1,
            expected: CodeCharacters::UppercaseLetters
        }));
        set_task_code(&mut project, 0, 2, "EU.FR").unwrap();
        assert_eq!(project.tasks[0].outline_codes.get(&2).map(String::as_str), Some("EU.FR"));
        set_resource_code(&mut project, 0, 2, "NA").unwrap();
        assert_eq!(project.resources[0].outline_codes.get(&2).map(String::as_str), Some("NA"));
        set_task_code(&mut project, 0, 2, "").unwrap();
        assert!(project.tasks[0].outline_codes.is_empty());
        assert_eq!(set_task_code(&mut project, 0, 3, "EU"), Err(CodeError::NoSuchCode(3)));
        assert_eq!(set_resource_code(&mut project, 4, 2, "EU"), Err(CodeError::NoSuchRow));
        assert_eq!(title(&project.outline_codes[0]), "Region");
        project.outline_codes[0].alias.clear();
        assert_eq!(title(&project.outline_codes[0]), "Outline Code2");
    }

    #[test]
    fn lookup_values_are_stored_as_the_table_spells_them() {
        let mut project = Project::default();
        project.push_task("Survey", 480);
        let mut code = region();
        code.mask.clear();
        project.outline_codes.push(code);
        set_task_code(&mut project, 0, 2, "eu.fr").unwrap();
        assert_eq!(project.tasks[0].outline_codes[&2], "EU.FR");
    }

    /// Phase, two tasks, a second phase with a nested task, and a third
    /// top level row.
    fn outline() -> Project {
        let mut project = Project::default();
        for (name, level) in [("A", 0), ("A1", 1), ("A2", 1), ("B", 0), ("B1", 1), ("B1a", 2), ("C", 0)] {
            project.push_task(name, 480);
            project.tasks.last_mut().unwrap().outline_level = level;
        }
        project
    }

    #[test]
    fn the_default_mask_keeps_the_outline_number() {
        let project = outline();
        let codes = wbs_codes(&project);
        assert_eq!(codes, ["1.", "1.1.", "1.2.", "2.", "2.1.", "2.1.1.", "3."]);
        for (index, code) in codes.iter().enumerate() {
            assert_eq!(&wbs_code(&project, index), code);
            assert_eq!(code, &project.wbs(index));
        }
    }

    #[test]
    fn a_mask_generates_codes_with_prefix_levels_and_separators() {
        let mut project = outline();
        project.wbs_mask = WbsMask {
            prefix: "P7-".into(),
            levels: vec![
                level(CodeCharacters::Numbers, 2, "."),
                level(CodeCharacters::UppercaseLetters, 0, "-"),
                level(CodeCharacters::LowercaseLetters, 2, "."),
            ],
        };
        let codes = wbs_codes(&project);
        assert_eq!(codes, ["P7-01", "P7-01.A", "P7-01.B", "P7-02", "P7-02.A", "P7-02.A-aa", "P7-03"]);
        assert_eq!(wbs_code(&project, 5), "P7-02.A-aa");
        for code in &codes {
            assert_eq!(validate_wbs(&project.wbs_mask, code), Ok(()), "{code} should fit its own mask");
        }
    }

    #[test]
    fn levels_past_the_mask_follow_its_last_entry_and_letters_carry_on_past_z() {
        let entry = level(CodeCharacters::UppercaseLetters, 0, ".");
        assert_eq!(level_text(&entry, 1), "A");
        assert_eq!(level_text(&entry, 26), "Z");
        assert_eq!(level_text(&entry, 27), "AA");
        assert_eq!(level_text(&level(CodeCharacters::UppercaseLetters, 2, "."), 27), "BA");
        assert_eq!(level_text(&level(CodeCharacters::Characters, 0, "."), 4), "*");
        assert_eq!(level_text(&level(CodeCharacters::Numbers, 3, "."), 7), "007");

        let mut project = outline();
        project.wbs_mask = WbsMask { prefix: String::new(), levels: vec![level(CodeCharacters::Numbers, 0, "/")] };
        assert_eq!(wbs_code(&project, 5), "2/1/1");
    }

    #[test]
    fn wbs_codes_are_validated_against_prefix_and_mask() {
        let mask = WbsMask {
            prefix: "P7-".into(),
            levels: vec![level(CodeCharacters::Numbers, 2, "."), level(CodeCharacters::UppercaseLetters, 1, ".")],
        };
        assert_eq!(validate_wbs(&mask, "P7-04.C"), Ok(()));
        assert_eq!(validate_wbs(&mask, "04.C"), Err(CodeError::MissingPrefix));
        assert_eq!(validate_wbs(&mask, "P7-4.C"), Err(CodeError::WrongLength { level: 1, expected: 2 }));
        assert_eq!(
            validate_wbs(&mask, "P7-04.c"),
            Err(CodeError::WrongCharacters { level: 2, expected: CodeCharacters::UppercaseLetters })
        );
        assert_eq!(validate_wbs(&mask, "P7-"), Err(CodeError::EmptyLevel { level: 1 }));
        // Deeper levels follow the last entry, single uppercase letters.
        assert_eq!(validate_wbs(&mask, "P7-04.C.D"), Ok(()));
    }

    #[test]
    fn typed_codes_override_until_renumbered() {
        let mut project = outline();
        project.wbs_mask = WbsMask { prefix: "X".into(), levels: vec![level(CodeCharacters::Numbers, 0, ".")] };
        assert_eq!(set_wbs_code(&mut project, 2, "X1.1", true), Err(CodeError::Duplicate("X1.1".into())));
        assert_eq!(set_wbs_code(&mut project, 2, "Y9", true), Err(CodeError::MissingPrefix));
        set_wbs_code(&mut project, 2, "X1.9", true).unwrap();
        set_wbs_code(&mut project, 4, "X1.1", false).unwrap();
        assert_eq!(wbs_code(&project, 2), "X1.9");
        assert_eq!(wbs_codes(&project)[4], "X1.1");
        assert_eq!(set_wbs_code(&mut project, 99, "X5", true), Err(CodeError::NoSuchRow));

        assert_eq!(renumber_wbs(&mut project, Some(0..3)), 1);
        assert_eq!(wbs_code(&project, 2), "X1.2");
        assert_eq!(wbs_code(&project, 4), "X1.1", "outside the renumbered rows");
        assert_eq!(renumber_wbs(&mut project, None), 1);
        assert_eq!(wbs_code(&project, 4), "X2.1");
        set_wbs_code(&mut project, 4, "X2.7", true).unwrap();
        set_wbs_code(&mut project, 4, "", true).unwrap();
        assert_eq!(wbs_code(&project, 4), "X2.1", "clearing goes back to the generated code");
    }

    #[test]
    fn errors_read_as_sentences() {
        assert_eq!(
            CodeError::WrongCharacters { level: 2, expected: CodeCharacters::Numbers }.to_string(),
            "level 2 must be Numbers"
        );
        assert_eq!(characters_label(CodeCharacters::LowercaseLetters), "Lowercase Letters");
        assert_eq!(CodeError::NoSuchCode(4).to_string(), "Outline Code4 is not defined");
    }
}

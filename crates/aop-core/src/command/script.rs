//! Command text, in both directions.
//!
//! What is stored is the script, not a serialised `Vec<Cmd>`. A planner who
//! opens a macro has to be able to read it, change a number, and have the
//! changed thing be what runs; a server that keeps the log has to store what
//! the planner's copy wrote, byte for byte.
//!
//! The format is deliberately dull: `//` comments, one call per line, arguments
//! in brackets, a semicolon at the end. There are no expressions, no variables
//! and no control flow, because every one of those is a thing a reader would
//! have to work out rather than read.

use super::{Cmd, LocalCommand, FORMAT_VERSION};

/// A line of a script that could not be read, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ScriptError {}

/// What the comment header at the top of a script says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Header {
    pub name: Option<String>,
    pub description: Option<String>,
    pub format: Option<u32>,
}

/// Write a whole macro out as the text that would be stored on disk.
pub fn to_script<L: LocalCommand>(name: &str, description: &str, body: &[Cmd<L>]) -> String {
    let mut out = String::new();
    out.push_str("// Alterion Open Project macro\n");
    out.push_str(&header_line("name:", name));
    out.push_str(&header_line("description:", &one_line(description)));
    out.push_str(&header_line("format:", &FORMAT_VERSION.to_string()));
    out.push('\n');
    for command in body {
        out.push_str(&command.to_script());
        out.push('\n');
    }
    out
}

/// Read the header back off a script.
///
/// Kept separate from parsing the body so that a standalone `.aopm` file can be
/// listed by name and description without running anything in it.
pub fn read_header(text: &str) -> Header {
    let mut header = Header::default();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // The header is the comment block at the top. Anything else ends it,
        // so a `// name:` written halfway down is a comment and nothing more.
        let Some(comment) = trimmed.strip_prefix("//") else {
            break;
        };
        let comment = comment.trim();
        if let Some(value) = field_after(comment, "name:") {
            header.name = Some(value);
        } else if let Some(value) = field_after(comment, "description:") {
            header.description = Some(value);
        } else if let Some(value) = field_after(comment, "format:") {
            header.format = value.parse().ok();
        }
    }
    header
}

/// Read a script into the commands it asks for.
pub fn parse<L: LocalCommand>(text: &str) -> Result<Vec<Cmd<L>>, ScriptError> {
    Ok(parse_lines(text)?.into_iter().map(|(_, command)| command).collect())
}

/// The same, keeping the line each command came from.
pub fn parse_lines<L: LocalCommand>(text: &str) -> Result<Vec<(usize, Cmd<L>)>, ScriptError> {
    let mut out = Vec::new();
    for (offset, raw) in text.lines().enumerate() {
        let line = offset + 1;
        let fail = |message: String| ScriptError { line, message };
        let code = strip_comment(raw).map_err(fail)?;
        let code = code.trim();
        if code.is_empty() {
            continue;
        }
        let command = parse_statement(code).map_err(|message| ScriptError { line, message })?;
        out.push((line, command));
    }
    Ok(out)
}

// ---- the grammar ----------------------------------------------------------

/// The line with any trailing `//` comment removed, ignoring a `//` that sits
/// inside quoted text.
fn strip_comment(line: &str) -> Result<&str, String> {
    let bytes = line.as_bytes();
    let mut in_text = false;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if in_text => index += 1,
            b'"' => in_text = !in_text,
            b'/' if !in_text && bytes.get(index + 1) == Some(&b'/') => {
                return Ok(&line[..index]);
            }
            _ => {}
        }
        index += 1;
    }
    if in_text {
        return Err("the text on this line is missing its closing quote".to_string());
    }
    Ok(line)
}

fn parse_statement<L: LocalCommand>(code: &str) -> Result<Cmd<L>, String> {
    let Some(open) = code.find('(') else {
        return Err(format!("expected a command such as indent(); this line says {code}"));
    };
    let name = code[..open].trim();
    check_name(name)?;

    let close = closing_bracket(code, open)?;
    let inside = &code[open + 1..close];

    let after = code[close + 1..].trim();
    match after.strip_prefix(';') {
        None => Err(format!("{name}(...) needs a semicolon after it")),
        Some(rest) if !rest.trim().is_empty() => Err(format!(
            "there is more on this line after the semicolon: {}",
            rest.trim()
        )),
        Some(_) => Cmd::from_call(name, &split_arguments(inside)?),
    }
}

fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("there is no command name before the bracket".to_string());
    }
    let ok = name
        .chars()
        .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_');
    if ok {
        Ok(())
    } else {
        Err(format!("{name} is not a command name"))
    }
}

fn closing_bracket(code: &str, open: usize) -> Result<usize, String> {
    let bytes = code.as_bytes();
    let mut in_text = false;
    let mut depth = 0usize;
    let mut index = open;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if in_text => index += 1,
            b'"' => in_text = !in_text,
            b'(' if !in_text => depth += 1,
            b')' if !in_text => {
                depth -= 1;
                if depth == 0 {
                    return Ok(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    Err("the brackets on this line are not closed".to_string())
}

/// Split the inside of the brackets on commas, keeping quoted text whole.
fn split_arguments(inside: &str) -> Result<Vec<String>, String> {
    if inside.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_text = false;
    let mut characters = inside.chars();
    while let Some(character) = characters.next() {
        match character {
            '\\' if in_text => {
                current.push(character);
                if let Some(escaped) = characters.next() {
                    current.push(escaped);
                }
            }
            '"' => {
                in_text = !in_text;
                current.push(character);
            }
            ',' if !in_text => {
                out.push(std::mem::take(&mut current));
            }
            other => current.push(other),
        }
    }
    out.push(current);

    let trimmed: Vec<String> = out.iter().map(|piece| piece.trim().to_string()).collect();
    if trimmed.iter().any(String::is_empty) {
        return Err("there is an empty argument between the commas".to_string());
    }
    Ok(trimmed)
}

// ---- the header ---------------------------------------------------------

/// How wide the labels in the header are padded, so the values line up.
const LABEL_WIDTH: usize = 13;

fn header_line(label: &str, value: &str) -> String {
    format!("// {label:<LABEL_WIDTH$}{value}\n")
}

fn field_after(comment: &str, label: &str) -> Option<String> {
    comment.strip_prefix(label).map(|value| value.trim().to_string())
}

/// A description is one line in the header, whatever it was when it was typed.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

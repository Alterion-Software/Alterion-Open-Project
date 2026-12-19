//! The ribbon, the Quick Access Toolbar, the File menu, the keyboard map and
//! the icons they draw, written out as data for the DuneSpan Projects page.
//!
//! The page rebuilds this window's chrome in the browser, and it has to stay
//! the same chrome. Rather than keep a second copy of every tab by hand, the
//! definition is read out of `ribbon.rs` itself: each `k.big`, `k.small`,
//! `k.menu`, `k.check` and `k.group_with` call, with its id, glyph, caption,
//! the condition it is enabled under (kept as the name `ribbon.rs` gives it,
//! such as `has_selection`), and the command it runs. A menu built by a helper
//! function is followed into that function, here or in a dialog module.
//!
//! ```text
//!   ribbon.rs ─┐
//!   keymap.rs ─┼─▶ web_export (this test) ─▶ web/ribbon.json ─▶ the page
//!   state.rs  ─┘                          (and any copy named in
//!   shell icons                            AOP_RIBBON_JSON_COPIES)
//! ```
//!
//! The test fails when the checked-in JSON no longer matches the code, so a
//! change to the ribbon cannot quietly leave the page behind. Write the files
//! again with `AOP_WRITE_RIBBON_JSON=1 cargo test -p aop-app web_export`.
//!
//! What cannot be read as data (the font boxes, the bar style gallery, a
//! caption worked out at run time) is written as `{"type": "custom"}` with
//! the expression it came from, and the page draws its own control there.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gpui::AssetSource;
use serde_json::{Map, Value, json};

use crate::keymap::Action;
use crate::state::{BackstagePage, OptionsPage, QatCommand, RibbonTab};

/// The tabs in the order the strip shows them, the contextual one last, each
/// with the function that builds it.
const TABS: [(RibbonTab, &str); 7] = [
    (RibbonTab::Task, "task_tab"),
    (RibbonTab::Resource, "resource_tab"),
    (RibbonTab::Report, "report_tab"),
    (RibbonTab::Project, "project_tab"),
    (RibbonTab::View, "view_tab"),
    (RibbonTab::Help, "help_tab"),
    (RibbonTab::Format, "format_tab"),
];

// ------------------------------------------------------------ the scanner

/// Where the closing bracket of the one at `open` is, past strings, chars
/// and comments.
fn matching(s: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < s.len() {
        match s[i] {
            b'"' => i = skip_string(s, i),
            b'r' if is_raw_string(s, i) => i = skip_string(s, i),
            b'\'' => i = skip_char(s, i),
            b'/' if s.get(i + 1) == Some(&b'/') => {
                while i < s.len() && s[i] != b'\n' {
                    i += 1;
                }
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                i += 1;
            }
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn is_raw_string(s: &[u8], i: usize) -> bool {
    let before_ok = i == 0 || !(s[i - 1].is_ascii_alphanumeric() || s[i - 1] == b'_');
    let mut j = i + 1;
    while s.get(j) == Some(&b'#') {
        j += 1;
    }
    before_ok && s.get(j) == Some(&b'"')
}

/// The index just past the string literal starting at `i`.
fn skip_string(s: &[u8], i: usize) -> usize {
    if s[i] == b'r' {
        let mut j = i + 1;
        let mut hashes = 0;
        while s.get(j) == Some(&b'#') {
            hashes += 1;
            j += 1;
        }
        j += 1;
        while j < s.len() {
            if s[j] == b'"' && s[j + 1..].iter().take(hashes).filter(|&&c| c == b'#').count() == hashes {
                return j + 1 + hashes;
            }
            j += 1;
        }
        return s.len();
    }
    let mut j = i + 1;
    while j < s.len() {
        match s[j] {
            b'\\' => j += 2,
            b'"' => return j + 1,
            _ => j += 1,
        }
    }
    s.len()
}

/// The index past a char literal, or past the quote of a lifetime.
fn skip_char(s: &[u8], i: usize) -> usize {
    if s.get(i + 1) == Some(&b'\\') {
        let mut j = i + 2;
        while j < s.len() && s[j] != b'\'' {
            j += 1;
        }
        return j + 1;
    }
    // A char is one UTF-8 scalar then a quote.
    let mut j = i + 2;
    while j < s.len() && j < i + 6 && s[j] != b'\'' {
        j += 1;
    }
    if s.get(j) == Some(&b'\'') && !s[i + 1..j].contains(&b' ') { j + 1 } else { i + 1 }
}

/// Split at `sep` where it is not inside brackets, a literal, a comment or
/// the parameter list of a closure.
fn split_top(text: &str, sep: u8) -> Vec<&str> {
    let s = text.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < s.len() {
        let at_start = text[start..i].trim().is_empty() || text[start..i].trim() == "move";
        match s[i] {
            b'|' if at_start => {
                let close = s[i + 1..].iter().position(|&c| c == b'|').map(|p| i + 1 + p).unwrap_or(s.len());
                i = close + 1;
            }
            b'"' => i = skip_string(s, i),
            b'r' if is_raw_string(s, i) => i = skip_string(s, i),
            b'\'' => i = skip_char(s, i),
            b'/' if s.get(i + 1) == Some(&b'/') => {
                while i < s.len() && s[i] != b'\n' {
                    i += 1;
                }
            }
            b'(' | b'[' | b'{' => i = matching(s, i).map(|c| c + 1).unwrap_or(s.len()),
            c if c == sep => {
                parts.push(&text[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    parts.push(&text[start..]);
    parts.into_iter().filter(|p| !strip_comments(p).trim().is_empty()).collect()
}

fn strip_comments(text: &str) -> String {
    text.lines().map(|line| if line.trim_start().starts_with("//") { "" } else { line }).collect::<Vec<_>>().join("\n")
}

/// A Rust string literal's text.
fn unquote(text: &str) -> Option<String> {
    let t = text.trim();
    let s = t.as_bytes();
    if !(t.starts_with('"') && skip_string(s, 0) == s.len()) {
        return None;
    }
    let inner = &t[1..t.len() - 1];
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let code: String = chars.by_ref().skip(1).take_while(|&c| c != '}').collect();
                if let Some(c) = u32::from_str_radix(&code, 16).ok().and_then(char::from_u32) {
                    out.push(c);
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    Some(out)
}

/// Every string literal in a piece of code, in order.
fn literals(text: &str) -> Vec<String> {
    let s = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'"' => {
                let end = skip_string(s, i);
                if let Some(lit) = unquote(&text[i..end]) {
                    out.push(lit);
                }
                i = end;
            }
            b'\'' => i = skip_char(s, i),
            _ => i += 1,
        }
    }
    out
}

/// One line, with runs of whitespace closed up.
fn compact(text: &str) -> String {
    strip_comments(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The word after `marker` in `text`, if `marker` is in it.
fn word_after(text: &str, marker: &str) -> Option<String> {
    let at = text.find(marker)? + marker.len();
    let word: String = text[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    (!word.is_empty()).then_some(word)
}

// ------------------------------------------------------------ the sources

/// Every function in the crate's sources, by name, as its body text.
struct Sources {
    bodies: BTreeMap<String, String>,
}

impl Sources {
    fn read() -> Sources {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect(&root, &mut files);
        // The ribbon's own functions win over a namesake elsewhere.
        files.sort_by_key(|p| !p.ends_with("ribbon.rs"));
        let mut bodies = BTreeMap::new();
        for file in files {
            let Ok(text) = alterion_fs::read_to_string(&file) else { continue };
            for (name, body) in functions(&text) {
                bodies.entry(name).or_insert(body);
            }
        }
        Sources { bodies }
    }

    fn body(&self, name: &str) -> Option<&str> {
        self.bodies.get(name).map(String::as_str)
    }
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = alterion_fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// `fn name(...) ... { body }`, for every function in a file.
fn functions(text: &str) -> Vec<(String, String)> {
    let s = text.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("fn ") {
        let at = from + at;
        from = at + 3;
        if at > 0 && (s[at - 1].is_ascii_alphanumeric() || s[at - 1] == b'_') {
            continue;
        }
        let name: String = text[at + 3..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if name.is_empty() {
            continue;
        }
        // The body is the first brace at the signature's own depth.
        let mut i = at + 3 + name.len();
        let mut found = None;
        while i < s.len() {
            match s[i] {
                b'(' | b'[' => i = matching(s, i).map(|c| c + 1).unwrap_or(s.len()),
                b'<' => {
                    // Generics: skip to the matching angle, nesting counted.
                    let mut depth = 0;
                    while i < s.len() {
                        match s[i] {
                            b'<' => depth += 1,
                            b'>' if s[i - 1] != b'-' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                    i += 1;
                }
                b';' => break,
                b'{' => {
                    found = Some(i);
                    break;
                }
                _ => i += 1,
            }
        }
        if let Some(open) = found
            && let Some(close) = matching(s, open)
        {
            out.push((name, text[open + 1..close].to_string()));
        }
    }
    out
}

/// The value a block ends with: its last statement when that has no
/// semicolon.
fn tail(body: &str) -> &str {
    split_top(body, b';').last().copied().unwrap_or("")
}

/// `let name = value;` in a body, by name.
fn binding<'a>(body: &'a str, name: &str) -> Option<&'a str> {
    for statement in split_top(body, b';') {
        let t = statement.trim();
        let Some(rest) = t.strip_prefix("let ") else { continue };
        let rest = rest.trim_start().strip_prefix("mut ").unwrap_or(rest.trim_start());
        let Some(rest) = rest.strip_prefix(name) else { continue };
        let rest = rest.trim_start();
        let rest = match rest.strip_prefix(':') {
            // A type annotation, up to the `=`.
            Some(typed) => &typed[typed.find('=')?..],
            None => rest,
        };
        if let Some(value) = rest.strip_prefix('=') {
            return Some(value.trim());
        }
    }
    None
}

// ------------------------------------------------------------ the reader

struct Reader<'a> {
    sources: &'a Sources,
    icons: BTreeSet<String>,
}

impl Reader<'_> {
    /// One expression of a tab function, in the scope of `body`.
    fn read(&mut self, expr: &str, body: &str, depth: usize) -> Value {
        let t = strip_comments(expr);
        let t = t.trim().trim_end_matches(".into_any_element()").trim();
        // Only a guard against a helper that calls itself.
        if depth > 24 {
            return custom(t);
        }
        if let Some(text) = unquote(t) {
            return Value::String(text);
        }
        // A body's last line after an `if` block with no semicolon: the
        // block has been read with the statements, the value is what follows.
        if t.starts_with("if ") {
            let rest = after_conditionals(t);
            if !rest.is_empty() && rest.len() < t.len() {
                return self.read(rest, body, depth + 1);
            }
        }
        if let Some(inner) = t.strip_prefix("vec![").and_then(|r| r.strip_suffix(']')) {
            let mut items = Vec::new();
            for part in split_top(inner, b',') {
                match self.read(part, body, depth + 1) {
                    Value::Array(nested) => items.extend(nested),
                    other => items.push(other),
                }
            }
            return Value::Array(items);
        }
        if t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            if let Some(value) = binding(body, t) {
                let value = value.to_string();
                // A list filled by the statements after it (`let mut groups =
                // Vec::new();` then `groups.extend(...)`): what they push and
                // extend it with, in order. Pushes made only under an `if`
                // are left to the page.
                let mut items = match value.as_str() {
                    "Vec::new()" | "vec![]" => Vec::new(),
                    _ => match self.read(&value, body, depth + 1) {
                        Value::Array(items) => items,
                        other => return other,
                    },
                };
                for statement in split_top(body, b';') {
                    let s = strip_comments(statement);
                    // What `if flag { list.push(..); }` adds, with `"when":
                    // "flag"` on each, so the page shows it on the same
                    // condition. Only a bare flag is read; anything more is
                    // left to the page, as before.
                    // Only a flag the body itself binds (`let chart = ..`),
                    // which names a state the page can tell; a parameter
                    // such as `highlight` means two menus, and is left out.
                    for (flag, inner) in flag_blocks(s.trim()).into_iter().filter(|(flag, _)| binding(&strip_comments(body), flag).is_some()) {
                        for inside in split_top(&inner, b';') {
                            let inside = strip_comments(inside);
                            for added in self.added(t, inside.trim(), body, depth) {
                                items.push(match added {
                                    Value::Object(mut group) => {
                                        group.insert("when".into(), Value::String(flag.clone()));
                                        Value::Object(group)
                                    }
                                    other => other,
                                });
                            }
                        }
                    }
                    let s = after_conditionals(s.trim());
                    items.extend(self.added(t, s, body, depth));
                }
                return Value::Array(items);
            }
            return custom(t);
        }
        // A block: what it ends with, in its own scope.
        if t.starts_with('{') && matching(t.as_bytes(), 0) == Some(t.len() - 1) {
            let inner = t[1..t.len() - 1].to_string();
            return self.read(tail(&inner), &inner, depth + 1);
        }
        let callee: String = t.chars().take_while(|c| c.is_ascii_alphanumeric() || "_:.".contains(*c)).collect();
        let s = t.as_bytes();
        if callee.is_empty() || s.get(callee.len()) != Some(&b'(') {
            return custom(t);
        }
        let Some(close) = matching(s, callee.len()) else { return custom(t) };
        let args: Vec<&str> = split_top(&t[callee.len() + 1..close], b',');
        let arg = |n: usize| args.get(n).copied().unwrap_or("").trim();
        // A call of a closure bound in this scope: its body, with the
        // arguments in place of its parameters.
        if let Some(closure) = binding(body, &callee).filter(|v| v.starts_with('|') || v.starts_with("move |")) {
            let closure = closure.trim_start_matches("move ").trim();
            if let Some(end) = closure[1..].find('|').map(|e| e + 1) {
                let params: Vec<String> = closure[1..end]
                    .split(',')
                    .map(|p| p.split(':').next().unwrap_or("").trim().to_string())
                    .collect();
                let mut code = closure[end + 1..].trim().to_string();
                for (n, param) in params.iter().enumerate() {
                    if !param.is_empty() {
                        code = replace_word(&code, param, arg(n));
                    }
                }
                return self.read(&code, body, depth + 1);
            }
        }
        let last = callee.rsplit(['.', ':']).next().unwrap_or("");
        match callee.as_str() {
            "k.group_with" | "k.group" => {
                let (launcher, items) = if callee == "k.group" { (false, arg(1)) } else { (arg(1) == "true", arg(2)) };
                let items = match self.read(items, body, depth + 1) {
                    Value::Array(items) => items,
                    other => vec![other],
                };
                json!({ "group": unquote(arg(0)).unwrap_or_default(), "launcher": launcher, "items": items })
            }
            "k.big" | "k.small" => {
                let icon = self.icon(arg(1));
                let mut control = json!({
                    "type": "button",
                    "size": if callee == "k.big" { "large" } else { "small" },
                    "id": unquote(arg(0)).unwrap_or_default(),
                    "icon": icon,
                    "enabled": compact(arg(3)),
                    "command": command(arg(4)),
                });
                label_into(&mut control, arg(2), body);
                control
            }
            "k.check" => {
                let mut control = json!({
                    "type": "check",
                    "id": unquote(arg(0)).unwrap_or_default(),
                    "checked": compact(arg(2)),
                    "command": command(arg(3)),
                });
                label_into(&mut control, arg(1), body);
                control
            }
            "k.toggle" | "k.icon_button" => {
                let (checked, on) = if callee == "k.toggle" { (compact(arg(3)), arg(4)) } else { ("false".into(), arg(3)) };
                json!({
                    "type": "toggle",
                    "id": unquote(arg(0)).unwrap_or_else(|| compact(arg(0))),
                    "icon": self.icon(arg(1)),
                    "label": unquote(arg(2)).unwrap_or_else(|| compact(arg(2))),
                    "checked": checked,
                    "command": command(on),
                })
            }
            "k.menu" => {
                let pair = arg(0).trim_start_matches('(').trim_end_matches(')');
                let pair = split_top(pair, b',');
                let fit = arg(2);
                let enabled = fit
                    .find(".enabled(")
                    .map(|at| fit[at + 9..fit.rfind(')').unwrap_or(fit.len())].trim().to_string())
                    .unwrap_or_else(|| "true".into());
                let options_text = arg(3);
                let options = match self.read(options_text, body, depth + 1) {
                    Value::Array(options) => Value::Array(options.into_iter().map(|o| self.option_icon(o)).collect()),
                    other => other,
                };
                let mut control = json!({
                    "type": "menu",
                    "size": if fit.contains("LARGE") { "large" } else { "small" },
                    "id": unquote(pair.first().copied().unwrap_or("")).unwrap_or_default(),
                    "icon": self.icon(pair.get(1).copied().unwrap_or("")),
                    "enabled": enabled,
                    "options": options,
                    "handler": handler(arg(4)),
                });
                if options_text.starts_with("with_defined(") {
                    control["definedViews"] = json!(if options_text.contains("true)") { "resources" } else { "tasks" });
                }
                label_into(&mut control, arg(1), body);
                control
            }
            "col" | "row" => {
                let items = match self.read(arg(0), body, depth + 1) {
                    Value::Array(items) => items,
                    other => vec![other],
                };
                json!({ "type": if callee == "col" { "column" } else { "row" }, "items": items })
            }
            "MenuOption::new" => json!({
                "icon": unquote(arg(0)).unwrap_or_default(),
                "label": unquote(arg(1)).unwrap_or_else(|| compact(arg(1))),
                "value": unquote(arg(2)).unwrap_or_else(|| compact(arg(2))),
            }),
            "MenuOption::separator" => json!({ "separator": true }),
            "with_defined" => self.read(arg(0), body, depth + 1),
            _ => match self.sources.body(last) {
                // A helper that builds the menu: read what it returns.
                Some(helper) if !matches!(last, "act" | "run") => {
                    let helper = helper.to_string();
                    match self.read(tail(&helper), &helper, depth + 1) {
                        found @ (Value::Array(_) | Value::Object(_)) if !is_custom(&found) => found,
                        _ => custom(t),
                    }
                }
                _ => custom(t),
            },
        }
    }

    /// What one `list.push(..)` or `list.extend(..)` statement adds to
    /// `list`.
    fn added(&mut self, list: &str, statement: &str, body: &str, depth: usize) -> Vec<Value> {
        for (verb, many) in [(".extend(", true), (".push(", false)] {
            let Some(rest) = statement.strip_prefix(list).and_then(|r| r.strip_prefix(verb)) else { continue };
            let inner = rest.strip_suffix(')').unwrap_or(rest).to_string();
            return match (self.read(&inner, body, depth + 1), many) {
                (Value::Array(more), true) => more,
                (other, _) => vec![other],
            };
        }
        Vec::new()
    }

    fn icon(&mut self, text: &str) -> Value {
        match unquote(text) {
            Some(name) => {
                self.icons.insert(name.clone());
                Value::String(name)
            }
            None => Value::String(compact(text)),
        }
    }

    fn option_icon(&mut self, option: Value) -> Value {
        if let Some(name) = option.get("icon").and_then(Value::as_str)
            && !name.is_empty()
        {
            self.icons.insert(name.to_string());
        }
        option
    }
}

/// A statement with any `if ... { ... } else { ... }` in front of it taken
/// off: a block with no semicolon runs into the statement after it.
fn after_conditionals(mut text: &str) -> &str {
    while text.starts_with("if ") || text.starts_with("else") {
        let Some(open) = text.find('{') else { return text };
        let Some(close) = matching(text.as_bytes(), open) else { return text };
        text = text[close + 1..].trim_start();
    }
    text
}

/// The `if flag { ... }` blocks in front of a statement whose condition is
/// one bare name, with what is inside each.
fn flag_blocks(mut text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while text.starts_with("if ") || text.starts_with("else") {
        let Some(open) = text.find('{') else { break };
        let Some(close) = matching(text.as_bytes(), open) else { break };
        let condition = text[..open].trim().strip_prefix("if ").map(str::trim);
        if let Some(flag) = condition.filter(|c| !c.is_empty() && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_')) {
            out.push((flag.to_string(), text[open + 1..close].to_string()));
        }
        text = text[close + 1..].trim_start();
    }
    out
}

/// `text` with every whole-word `word` replaced.
fn replace_word(text: &str, word: &str, with: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(word) {
        let before = rest[..at].chars().last();
        let after = rest[at + word.len()..].chars().next();
        let edge = |c: Option<char>| c.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
        out.push_str(&rest[..at]);
        out.push_str(if edge(before) && edge(after) { with } else { word });
        rest = &rest[at + word.len()..];
    }
    out.push_str(rest);
    out
}

fn custom(text: &str) -> Value {
    json!({ "type": "custom", "expr": compact(text) })
}

fn is_custom(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("custom")
}

/// A caption: the literal, or for one worked out at run time, the
/// expression and the first wording it can take.
fn label_into(control: &mut Value, text: &str, body: &str) {
    if let Some(label) = unquote(text) {
        control["label"] = Value::String(label);
        return;
    }
    let source = binding(body, text.trim()).unwrap_or(text);
    control["label"] = Value::String(literals(source).into_iter().next().unwrap_or_else(|| compact(text)));
    control["labelExpr"] = Value::String(compact(text));
}

/// What pressing a button does, as the names the page maps to its own
/// commands: a keyboard `Action`, an `AppState` method, a dialog or a view.
fn command(text: &str) -> Value {
    let t = compact(text);
    let mut out = Map::new();
    if let Some(action) = word_after(&t, "Action::") {
        out.insert("action".into(), action.into());
    }
    if let Some(dialog) = word_after(&t, "Dialog::") {
        out.insert("dialog".into(), dialog.into());
    }
    if let Some(view) = word_after(&t, "ViewKind::") {
        out.insert("view".into(), view.into());
    }
    if out.is_empty() {
        if let Some(method) = word_after(&t, "s.") {
            out.insert("state".into(), method.into());
        } else if let Some(call) = t.split('(').next().and_then(|c| c.rsplit([':', ' ', '|']).next()).filter(|c| !c.is_empty()) {
            // `|state, _, cx| open_resource_information(state, 2, cx)`: the
            // function after the parameters.
            let after = t.rsplit_once("| ").map(|(_, r)| r).unwrap_or(&t);
            let name: String = after.split('(').next().unwrap_or(call).rsplit("::").next().unwrap_or(call).to_string();
            out.insert("call".into(), name.into());
        }
    }
    Value::Object(out)
}

/// What a menu does with the row picked: per value where the handler
/// matches on it, and the commands it can reach.
fn handler(text: &str) -> Value {
    let t = compact(text);
    let mut out = Map::new();
    let mut by_value = Map::new();
    if let Some(at) = t.find("match ") {
        let s = t.as_bytes();
        if let Some(open) = t[at..].find('{').map(|o| at + o)
            && let Some(close) = matching(s, open)
        {
            for arm in split_top(&t[open + 1..close], b',') {
                let Some((pattern, body)) = arm.split_once("=>") else { continue };
                let target = command(body);
                for value in pattern.split('|') {
                    let key = unquote(value).unwrap_or_else(|| value.trim().to_string());
                    by_value.insert(key, target.clone());
                }
            }
        }
    }
    if !by_value.is_empty() {
        out.insert("values".into(), Value::Object(by_value));
    } else {
        let after = t.rsplit_once("| ").map(|(_, r)| r).unwrap_or(&t);
        let name: String = after.split('(').next().unwrap_or("").rsplit("::").next().unwrap_or("").trim().to_string();
        if !name.is_empty() && !name.contains(' ') {
            out.insert("call".into(), name.into());
        }
    }
    let actions: BTreeSet<String> = t.match_indices("Action::").filter_map(|(at, _)| word_after(&t[at..], "Action::")).collect();
    if !actions.is_empty() {
        out.insert("actions".into(), json!(actions));
    }
    Value::Object(out)
}

// ------------------------------------------------------------ the document

fn shell_icons_source() -> Option<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../alterion-open-app-shell/crates/alterion-open-app-shell/src/icons.rs");
    alterion_fs::read_to_string(path).ok()
}

/// The colour each glyph takes, from the shell's `tint_for`, as CSS.
fn tints(icons: &BTreeSet<String>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(source) = shell_icons_source() else { return out };
    let Some(body) = functions(&source).into_iter().find(|(name, _)| name == "tint_for").map(|(_, b)| b) else {
        return out;
    };
    let s = body.as_bytes();
    let Some(open) = body.find('{') else { return out };
    let Some(close) = matching(s, open) else { return out };
    for arm in split_top(&body[open + 1..close], b',') {
        let Some((pattern, value)) = arm.split_once("=>") else { continue };
        let Some(tint) = literals(value).into_iter().next() else { continue };
        if tint == "currentColor" {
            continue;
        }
        for name in literals(pattern) {
            if icons.contains(&name) {
                out.insert(name, tint.clone());
            }
        }
    }
    out
}

/// The SVG body of one glyph, drawn in `currentColor` so the page's theme
/// colours it.
fn glyph(name: &str) -> String {
    let markup = crate::icons::Assets
        .load(&format!("icons/{name}.svg"))
        .ok()
        .flatten()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let open = markup.find('>').map(|i| i + 1).unwrap_or(0);
    let close = markup.rfind("</svg>").unwrap_or(markup.len());
    markup[open..close].replace("#000", "currentColor")
}

fn default_qat() -> Vec<String> {
    let source = alterion_fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/state.rs")).unwrap_or_default();
    let Some(at) = source.find("const DEFAULT_QAT") else { return Vec::new() };
    let rest = &source[at..];
    let Some(open) = rest.find("= [").map(|o| o + 2) else { return Vec::new() };
    let Some(close) = matching(rest.as_bytes(), open) else { return Vec::new() };
    split_top(&rest[open + 1..close], b',')
        .into_iter()
        .filter_map(|p| p.trim().strip_prefix("QatCommand::").map(str::to_string))
        .collect()
}

/// The whole document the page reads.
pub fn document() -> Value {
    let sources = Sources::read();
    let mut reader = Reader { sources: &sources, icons: BTreeSet::new() };
    let mut tabs = Vec::new();
    for (tab, function) in TABS {
        let body = sources.body(function).unwrap_or_default().to_string();
        let groups = match reader.read(tail(&body), &body, 0) {
            Value::Array(groups) => groups,
            other => vec![other],
        };
        tabs.push(json!({
            "id": format!("{tab:?}").to_lowercase(),
            "label": tab.label(),
            "contextual": !RibbonTab::ORDER.contains(&tab),
            "groups": groups,
        }));
    }

    let qat: Vec<Value> = QatCommand::ALL
        .iter()
        .map(|&command| {
            reader.icons.insert(command.glyph().to_string());
            json!({ "id": format!("{command:?}"), "label": command.label(), "icon": command.glyph() })
        })
        .collect();

    let mut file_menu: Vec<BackstagePage> = BackstagePage::file_menu(true);
    file_menu.extend([BackstagePage::About, BackstagePage::Options]);
    let backstage: Vec<Value> = file_menu
        .iter()
        .map(|&page| {
            reader.icons.insert(page.glyph().to_string());
            json!({ "id": format!("{page:?}"), "label": page.label(), "icon": page.glyph() })
        })
        .collect();

    let keymap: Vec<Value> = Action::ALL
        .iter()
        .map(|&action| {
            json!({
                "action": format!("{action:?}"),
                "key": action.key(),
                "label": action.label(),
                "group": action.group(),
                "binding": action.default_binding(),
            })
        })
        .collect();

    // Glyphs the page draws itself, beside the ribbon's own.
    for extra in ["chevron-up", "chevron-down", "close-doc", "zoom-in", "zoom-out", "caret-down", "check", "hide", "back", "x", "warning", "col-indicators", "col-mode", "mode-auto", "mode-manual", "font-color", "fill-color", "layout-left", "layout-right", "layout-split", "chevron-left", "chevron-right", "file-pdf", "page-single", "file-code", "file-csv", "file-spreadsheet", "gantt", "globe", "new", "printer", "settings", "apps"] {
        reader.icons.insert(extra.to_string());
    }
    let tint = tints(&reader.icons);
    let icons: BTreeMap<String, Value> = reader
        .icons
        .iter()
        .filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .map(|name| {
            let mut icon = json!({ "svg": glyph(name) });
            if let Some(t) = tint.get(name) {
                icon["tint"] = Value::String(t.clone());
            }
            (name.clone(), icon)
        })
        .collect();

    json!({
        "generatedBy": "crates/aop-app/src/web_export.rs",
        "tabs": tabs,
        "qat": { "commands": qat, "default": default_qat() },
        "backstage": backstage,
        "options": OptionsPage::ORDER.iter().map(|page| page.label()).collect::<Vec<_>>(),
        "keymap": keymap,
        "icons": icons,
    })
}

fn pretty(value: &Value) -> String {
    let mut text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.push('\n');
    text
}

/// Where the checked-in copies live: this repository's, and any others
/// named in `AOP_RIBBON_JSON_COPIES` (paths joined with `:`), such as the
/// DuneSpan page's.
fn copies() -> Vec<PathBuf> {
    let mut out = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("web/ribbon.json")];
    if let Ok(extra) = std::env::var("AOP_RIBBON_JSON_COPIES") {
        out.extend(extra.split(':').filter(|p| !p.is_empty()).map(PathBuf::from));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scanner_splits_arguments_past_closures_and_literals() {
        let parts = split_top(r#""a, b", |state, value, _, cx| f(state, value), vec![1, 2], 'x'"#, b',');
        assert_eq!(parts.len(), 4);
        assert_eq!(unquote(parts[0]).as_deref(), Some("a, b"));
    }

    #[test]
    fn every_tab_reads_as_groups_of_controls() {
        let doc = document();
        let tabs = doc["tabs"].as_array().unwrap();
        assert_eq!(tabs.len(), TABS.len());
        for tab in tabs {
            let groups = tab["groups"].as_array().unwrap();
            assert!(!groups.is_empty(), "{} has no groups", tab["label"]);
            for group in groups {
                assert!(group["group"].is_string(), "{} has a group that did not read: {group}", tab["label"]);
            }
        }
        // A button the Task tab is known to have, with its condition by name.
        let task = &tabs[0];
        let link = task["groups"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| flatten(&g["items"]))
            .find(|c| c["id"] == "task-link")
            .expect("the Link button");
        assert_eq!(link["label"], "Link");
        assert_eq!(link["enabled"], "multi");
        assert_eq!(link["command"]["action"], "Link");
    }

    #[test]
    fn the_format_tab_marks_the_chart_groups_with_their_condition() {
        let doc = document();
        let format = doc["tabs"].as_array().unwrap().iter().find(|t| t["label"] == "Format").expect("the Format tab");
        let groups = format["groups"].as_array().unwrap();
        let when = |name: &str| groups.iter().find(|g| g["group"] == name).map(|g| g["when"].clone());
        assert_eq!(when("Bar Styles"), Some(json!("chart")));
        assert_eq!(when("Drawings"), Some(json!("chart")));
        assert_eq!(when("Show/Hide"), Some(Value::Null), "shown on every view");
        assert!(flag_blocks("if a.b() { x }").is_empty(), "only a bare flag is read");
    }

    #[test]
    fn every_glyph_the_page_needs_is_drawn() {
        let doc = document();
        for (name, icon) in doc["icons"].as_object().unwrap() {
            assert!(icon["svg"].as_str().is_some_and(|s| s.contains('<')), "{name} has no markup");
        }
    }

    /// The drift check. Run with `AOP_WRITE_RIBBON_JSON=1` to write the
    /// copies instead.
    #[test]
    fn the_checked_in_ribbon_json_matches_the_code() {
        let text = pretty(&document());
        let write = std::env::var("AOP_WRITE_RIBBON_JSON").is_ok_and(|v| v == "1");
        for path in copies() {
            if write {
                if let Some(dir) = path.parent() {
                    alterion_fs::create_dir_all(dir).unwrap();
                }
                alterion_fs::write(&path, &text).unwrap();
                continue;
            }
            let on_disk = alterion_fs::read_to_string(&path).unwrap_or_default();
            assert!(
                on_disk == text,
                "{} is out of date with ribbon.rs, keymap.rs or the icons; \
                 run AOP_WRITE_RIBBON_JSON=1 cargo test -p aop-app web_export",
                path.display()
            );
        }
    }

    fn flatten(items: &Value) -> Vec<Value> {
        let mut out = Vec::new();
        for item in items.as_array().into_iter().flatten() {
            match item.get("items") {
                Some(children) => out.extend(flatten(children)),
                None => out.push(item.clone()),
            }
        }
        out
    }
}

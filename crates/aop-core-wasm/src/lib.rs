//! aop-core for a web page.
//!
//! The DuneSpan Projects page holds the plan in this engine and draws what it
//! answers, so the page and the desktop application work every date out with
//! the same code. An edit is a line of the command script both of them log:
//! the page runs it here, then sends the same line to the server's sync log,
//! which replays it into the stored plan and passes it on to the desktop.
//!
//! ```text
//!   ribbon, grid, dialog ──script──▶ Engine::apply ──▶ scene, grid, status
//!                                         │
//!                                         └── the line it ran ──▶ POST .../changes
//! ```
//!
//! Undo is the exception the log cannot replay (`undo()` means nothing on a
//! copy that did not make the edit), so undoing here restores the plan as it
//! was and logs the difference as a `patch(...)` entry, which every copy can
//! apply. The same goes for a dialog that edits something no command names:
//! [`Engine::apply_doc`] takes the edited plan and logs what it changed.
//!
//! Everything crosses the boundary as JSON text, in the shapes
//! `docs/VIEW-API.md` describes for scenes.

use aop_core::command::replay::{reschedule, Session};
use aop_core::command::{Cmd, RawCall};
use aop_core::fields::Field;
use aop_core::grouping::GroupRow;
use aop_core::patch::Patch;
use aop_core::view::{self, ViewRequest};
use aop_core::Project;
use serde::Serialize;
use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

/// How many steps Undo keeps. The desktop keeps the same number.
const UNDO_DEPTH: usize = 100;

/// The plan in the page, with its selection and its undo history.
#[wasm_bindgen]
pub struct Engine {
    project: Project,
    selection: Vec<usize>,
    undo: Vec<Project>,
    redo: Vec<Project>,
}

fn error(message: impl std::fmt::Display) -> JsError {
    JsError::new(&message.to_string())
}

/// Whether two plans differ in anything a copy of the plan would store.
fn differs(before: &Project, after: &Project) -> bool {
    !Patch::between(&mut before.clone(), &mut after.clone()).is_empty()
}

/// The `patch(...)` line that turns `before` into `after`, or nothing when
/// they are the same plan.
fn patch_line(before: &Project, after: &Project) -> Option<String> {
    let patch = Patch::between(&mut before.clone(), &mut after.clone());
    (!patch.is_empty()).then(|| Cmd::<RawCall>::Patch { change: patch }.to_script())
}

#[derive(Serialize)]
struct Applied {
    /// Whether the plan changed. A script of selection commands alone does not.
    changed: bool,
    /// The line to send to the sync log, when there is one to send.
    log: Option<String>,
    /// How many commands ran before one was refused, and why it was.
    ran: usize,
    refused: Option<String>,
}

impl Engine {
    fn with(project: Project) -> Engine {
        Engine { project, selection: Vec::new(), undo: Vec::new(), redo: Vec::new() }
    }

    fn remember(&mut self, before: Project) {
        self.undo.push(before);
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Run a script against the plan, keeping the selection it leaves.
    fn run(&mut self, script: &str) -> (usize, Option<String>) {
        let mut session = Session { project: &mut self.project, selection: std::mem::take(&mut self.selection) };
        let mut ran = 0;
        let mut refused = None;
        match aop_core::command::script::parse::<RawCall>(script) {
            Err(e) => refused = Some(e.to_string()),
            Ok(commands) => {
                for command in &commands {
                    if let Err(e) = session.apply(command) {
                        refused = Some(e.to_string());
                        break;
                    }
                    ran += 1;
                }
            }
        }
        self.selection = session.selection;
        let _ = reschedule(&mut self.project);
        (ran, refused)
    }

    fn cells(&self, index: usize, fields: &[Option<Field>], date_pattern: &str) -> Vec<String> {
        fields
            .iter()
            .map(|field| match field {
                Some(Field::Indicators) => indicators(&self.project, index),
                Some(Field::TaskMode) => match self.project.tasks[index].mode {
                    aop_core::TaskMode::Manual => "manual".into(),
                    aop_core::TaskMode::Auto => "auto".into(),
                },
                Some(field) => field.value(&self.project, index, date_pattern),
                None => String::new(),
            })
            .collect()
    }
}

/// The Indicators column as words the page draws as icons, in the order the
/// desktop draws them.
fn indicators(project: &Project, index: usize) -> String {
    let task = &project.tasks[index];
    let mut marks: Vec<&str> = Vec::new();
    if !task.active {
        marks.push("inactive");
    }
    if task.percent_complete >= 100 {
        marks.push("complete");
    }
    if !task.notes.trim().is_empty() {
        marks.push("note");
    }
    if task.deadline.is_some_and(|deadline| task.scheduled.finish > deadline) {
        marks.push("missed-deadline");
    }
    if !matches!(task.constraint, aop_core::ConstraintType::AsSoonAsPossible) {
        marks.push("constraint");
    }
    marks.join(" ")
}

#[wasm_bindgen]
impl Engine {
    /// A plan from its JSON document, as the DuneSpan pm plugin stores it.
    #[wasm_bindgen(js_name = fromJson)]
    pub fn from_json(doc: &str) -> Result<Engine, JsError> {
        let mut project: Project = serde_json::from_str(doc).map_err(error)?;
        let _ = reschedule(&mut project);
        Ok(Engine::with(project))
    }

    /// A plan from a file: an Open Project `.aop`/`.aprj` or a Microsoft
    /// Project XML file.
    #[wasm_bindgen(js_name = fromFile)]
    pub fn from_file(bytes: &[u8], name: &str) -> Result<Engine, JsError> {
        let lower = name.to_ascii_lowercase();
        let mut project = if lower.ends_with(".xml") || lower.ends_with(".mspdi") {
            let text = std::str::from_utf8(bytes).map_err(error)?;
            aop_core::mspdi::from_xml(text).map_err(error)?
        } else {
            aop_core::persist::from_bytes(bytes).map_err(error)?
        };
        let _ = reschedule(&mut project);
        Ok(Engine::with(project))
    }

    /// A new plan starting on `start` (`2026-03-02`), as File > New makes.
    pub fn blank(start: &str) -> Result<Engine, JsError> {
        let date = chrono::NaiveDate::parse_from_str(start, "%Y-%m-%d").map_err(error)?;
        let at = date.and_hms_opt(8, 0, 0).ok_or_else(|| error("bad start"))?;
        Ok(Engine::with(Project::blank(at)))
    }

    /// Take the server's copy of the plan in place of this one. History is
    /// dropped: it described a plan that is no longer the one on screen.
    pub fn replace(&mut self, doc: &str) -> Result<(), JsError> {
        let mut project: Project = serde_json::from_str(doc).map_err(error)?;
        let _ = reschedule(&mut project);
        self.project = project;
        self.selection.retain(|&row| row < self.project.tasks.len());
        self.undo.clear();
        self.redo.clear();
        Ok(())
    }

    /// Run an edit the page made. Answers JSON: whether the plan changed,
    /// the line to log, and a refusal if a command did not apply.
    pub fn apply(&mut self, script: &str) -> String {
        let before = self.project.clone();
        let (ran, refused) = self.run(script);
        let changed = differs(&before, &self.project);
        if changed {
            self.remember(before);
        }
        let log = changed.then(|| script.trim().to_string());
        serde_json::to_string(&Applied { changed, log, ran, refused }).unwrap_or_default()
    }

    /// Run an entry somebody else logged. It is not this page's to undo.
    pub fn replay(&mut self, script: &str) -> String {
        let keep = std::mem::take(&mut self.selection);
        let (ran, refused) = self.run(script);
        self.selection = keep;
        self.selection.retain(|&row| row < self.project.tasks.len());
        serde_json::to_string(&Applied { changed: true, log: None, ran, refused }).unwrap_or_default()
    }

    /// Take an edited copy of the whole plan (a dialog's work) and log what
    /// changed as a patch.
    #[wasm_bindgen(js_name = applyDoc)]
    pub fn apply_doc(&mut self, doc: &str) -> Result<String, JsError> {
        let mut next: Project = serde_json::from_str(doc).map_err(error)?;
        let _ = reschedule(&mut next);
        let before = self.project.clone();
        let log = patch_line(&before, &next);
        if log.is_some() {
            self.project = next;
            self.remember(before);
        }
        Ok(serde_json::to_string(&Applied { changed: log.is_some(), log, ran: 1, refused: None }).unwrap_or_default())
    }

    /// Undo the last edit made here. Answers the same JSON as `apply`, whose
    /// `log` is the patch that every other copy applies to follow.
    pub fn undo(&mut self) -> String {
        let Some(previous) = self.undo.pop() else {
            return serde_json::to_string(&Applied { changed: false, log: None, ran: 0, refused: None }).unwrap_or_default();
        };
        let log = patch_line(&self.project, &previous);
        let now = std::mem::replace(&mut self.project, previous);
        self.redo.push(now);
        self.selection.retain(|&row| row < self.project.tasks.len());
        serde_json::to_string(&Applied { changed: true, log, ran: 1, refused: None }).unwrap_or_default()
    }

    pub fn redo(&mut self) -> String {
        let Some(next) = self.redo.pop() else {
            return serde_json::to_string(&Applied { changed: false, log: None, ran: 0, refused: None }).unwrap_or_default();
        };
        let log = patch_line(&self.project, &next);
        let now = std::mem::replace(&mut self.project, next);
        self.undo.push(now);
        self.selection.retain(|&row| row < self.project.tasks.len());
        serde_json::to_string(&Applied { changed: true, log, ran: 1, refused: None }).unwrap_or_default()
    }

    #[wasm_bindgen(js_name = canUndo)]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    #[wasm_bindgen(js_name = canRedo)]
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The selected rows, 0-based, the first being the primary.
    pub fn selection(&self) -> Vec<u32> {
        self.selection.iter().map(|&row| row as u32).collect()
    }

    /// Select rows without logging anything: a selection is not an edit.
    #[wasm_bindgen(js_name = setSelection)]
    pub fn set_selection(&mut self, rows: &[u32]) {
        let len = self.project.tasks.len();
        self.selection = rows.iter().map(|&row| row as usize).filter(|&row| row < len).collect();
    }

    /// A view's scene, for a `ViewRequest` in JSON. See docs/VIEW-API.md.
    pub fn scene(&self, request: &str) -> Result<String, JsError> {
        let value = view::scene_json(&self.project, request).map_err(error)?;
        Ok(value.to_string())
    }

    /// The task sheet beside a chart: the table's columns and, for each
    /// row the chart draws, the text of every cell, as the desktop grid
    /// writes it. `request` is the same `ViewRequest` the chart was drawn
    /// with, so the two cannot disagree on the rows.
    pub fn grid(&self, request: &str, table: &str) -> Result<String, JsError> {
        let request: ViewRequest = serde_json::from_str(request).map_err(error)?;
        let definition = self
            .project
            .tables
            .table(table, false)
            .or_else(|| self.project.tables.table("Entry", false))
            .ok_or_else(|| error(format!("there is no table called {table}")))?;
        let fields: Vec<Option<Field>> = definition.columns.iter().map(|c| Field::named(&c.field)).collect();
        let columns: Vec<Value> = definition
            .columns
            .iter()
            .zip(&fields)
            .map(|(column, field)| {
                let heading = if !column.title.is_empty() {
                    column.title.clone()
                } else {
                    field.map(|f| f.label().to_string()).unwrap_or_else(|| column.field.clone())
                };
                json!({
                    "field": column.field,
                    "title": heading,
                    "width": if column.width > 0.0 { column.width as f64 } else { field.map(|f| f.default_width()).unwrap_or(92.0) },
                    "align": match field.map(|f| f.align()) {
                        Some(aop_core::Align::Right) => "right",
                        Some(aop_core::Align::Centre) => "center",
                        _ => "left",
                    },
                    "editable": field.is_some_and(|f| f.editable()),
                })
            })
            .collect();
        let date_pattern = request.date_pattern.clone();
        let rows: Vec<Value> = view::rows::layout_rows(&self.project, &request.rows())
            .into_iter()
            .map(|row| match row {
                GroupRow::Band { label, count, depth, .. } => json!({ "band": label, "count": count, "depth": depth }),
                GroupRow::Task(index) => {
                    let task = &self.project.tasks[index];
                    let collapsed = match &request.collapsed {
                        Some(set) => set.contains(&task.id),
                        None => task.collapsed,
                    };
                    json!({
                        "index": index,
                        "id": task.id,
                        "level": task.outline_level,
                        "summary": self.project.is_summary(index),
                        "milestone": task.is_milestone(),
                        "collapsed": collapsed,
                        "critical": task.scheduled.critical,
                        "active": task.active,
                        "manual": matches!(task.mode, aop_core::TaskMode::Manual),
                        "cells": self.cells(index, &fields, &date_pattern),
                    })
                }
            })
            .collect();
        let tables: Vec<String> = self.project.tables.all_tables(false).into_iter().map(|t| t.name).collect();
        Ok(json!({ "table": definition.name, "tables": tables, "columns": columns, "rows": rows }).to_string())
    }

    /// The plan as the pm plugin stores it.
    pub fn doc(&self) -> String {
        serde_json::to_string(&self.project).unwrap_or_default()
    }

    /// What the status bar and the File > Info page show.
    pub fn summary(&self) -> String {
        let p = &self.project;
        let leaves: Vec<&aop_core::Task> =
            p.tasks.iter().enumerate().filter(|(i, _)| !p.is_summary(*i)).map(|(_, t)| t).collect();
        let start = p.tasks.iter().map(|t| t.scheduled.start).min();
        let finish = p.tasks.iter().map(|t| t.scheduled.finish).max();
        json!({
            "name": p.name,
            "tasks": p.tasks.len(),
            "resources": p.resources.len(),
            "start": start.map(|d| d.to_string()),
            "finish": finish.map(|d| d.to_string()),
            "critical": leaves.iter().filter(|t| t.scheduled.critical).count(),
            "complete": leaves.iter().filter(|t| t.percent_complete >= 100).count(),
            "manualCalculation": p.options.manual_calculation,
        })
        .to_string()
    }

    /// What the desktop's status bar shows, worked out and worded as aop-app's
    /// `status_bar` does: the schedule's report on a copy of the plan, so
    /// asking never moves anything.
    pub fn status(&self) -> String {
        let p = &self.project;
        let mut copy = p.clone();
        let report = aop_core::schedule::schedule(&mut copy);
        let units = p.duration_units();
        match report {
            Ok(r) => json!({
                "tasks": p.tasks.len(),
                "critical": r.critical_task_count,
                "duration": aop_core::format_duration_with(r.duration_minutes, false, units),
                "start": r.start.format("%d %B %Y").to_string(),
                "finish": r.finish.format("%d %B %Y").to_string(),
                "work": aop_core::format_work(r.total_work_minutes),
                "cost": format!("{}{:.2}", p.currency_symbol, r.total_cost),
                "percent": p.percent_complete(),
                "overallocated": r.overallocations.len(),
                "error": Value::Null,
            }),
            Err(e) => json!({
                "tasks": p.tasks.len(),
                "critical": 0,
                "duration": "-",
                "start": "-",
                "finish": "-",
                "work": "-",
                "cost": "-",
                "percent": p.percent_complete(),
                "overallocated": 0,
                "error": e.to_string(),
            }),
        }
        .to_string()
    }

    /// The plan as Microsoft Project XML.
    #[wasm_bindgen(js_name = exportXml)]
    pub fn export_xml(&self) -> Result<String, JsError> {
        aop_core::mspdi_write::to_xml(&self.project).map_err(error)
    }

    /// The plan as an Open Project file.
    #[wasm_bindgen(js_name = exportFile)]
    pub fn export_file(&self) -> Result<Vec<u8>, JsError> {
        aop_core::persist::to_bytes(&self.project).map_err(error)
    }

    /// The plan as CSV, the desktop's File > Export > CSV.
    #[wasm_bindgen(js_name = exportCsv)]
    pub fn export_csv(&self) -> String {
        aop_core::persist::to_csv(&self.project)
    }

    /// The printable page File > Print shows.
    #[wasm_bindgen(js_name = printHtml)]
    pub fn print_html(&self) -> String {
        aop_core::persist::to_print_html(&self.project)
    }

    /// File > Print's document and Export > PDF: the bytes of the PDF
    /// `aop_core::pdf::render` writes, for the Print page's settings in JSON
    /// (the body the pm plugin's `print.pdf` takes, plus `file` and `printed`
    /// for the header and footer codes).
    pub fn pdf(&self, options: &str) -> Result<Vec<u8>, JsError> {
        let options = PrintRequest::parse(options)?.options();
        Ok(aop_core::pdf::render(&self.printed(), &options))
    }

    /// What the print preview needs besides the document: how many pages,
    /// and the chart's pages across and down. The same JSON as `pdf` takes.
    #[wasm_bindgen(js_name = printLayout)]
    pub fn print_layout(&self, options: &str) -> Result<String, JsError> {
        let options = PrintRequest::parse(options)?.options();
        let plan = self.printed();
        let mut whole = options.clone();
        whole.pages = None;
        let (across, down) = aop_core::pdf::chart_grid(&plan, &options);
        Ok(json!({ "pages": aop_core::pdf::page_count(&plan, &whole), "grid": [across, down] }).to_string())
    }
}

impl Engine {
    /// The plan as it prints: scheduled, as the server schedules it before printing.
    fn printed(&self) -> Project {
        let mut plan = self.project.clone();
        let _ = aop_core::schedule::schedule(&mut plan);
        plan
    }
}

/// The Print page's settings, in the shape the pm plugin's `PrintBody` reads,
/// with the stamp the server would add from its own clock and the plan's name.
#[derive(serde::Deserialize)]
#[serde(default)]
struct PrintRequest {
    paper: Option<String>,
    orientation: Option<String>,
    include_chart: bool,
    include_table: bool,
    include_resources: bool,
    show_critical: bool,
    pages: Option<(u32, u32)>,
    dates: Option<(chrono::NaiveDate, chrono::NaiveDate)>,
    day_width: Option<f32>,
    setup: aop_core::pdf::PageSetup,
    view: Option<String>,
    /// The file name the `&[File]` code prints.
    file: String,
    /// The browser's local time: a page has no clock of its own here.
    printed: Option<chrono::NaiveDateTime>,
}

impl Default for PrintRequest {
    fn default() -> Self {
        let d = aop_core::pdf::PrintOptions::default();
        PrintRequest {
            paper: None,
            orientation: None,
            include_chart: d.include_chart,
            include_table: d.include_table,
            include_resources: d.include_resources,
            show_critical: d.show_critical,
            pages: None,
            dates: None,
            day_width: None,
            setup: d.setup,
            view: None,
            file: String::new(),
            printed: None,
        }
    }
}

impl PrintRequest {
    fn parse(json: &str) -> Result<PrintRequest, JsError> {
        serde_json::from_str(json).map_err(error)
    }

    /// The same `PrintOptions` pm-views-backend's files.rs builds from the same settings.
    fn options(self) -> aop_core::pdf::PrintOptions {
        use aop_core::pdf::{Orientation, PrintOptions, Stamp, A4, PAPERS};
        let paper = self
            .paper
            .as_deref()
            .and_then(|n| PAPERS.into_iter().find(|p| p.name.eq_ignore_ascii_case(n.trim())))
            .unwrap_or(A4);
        let orientation = match self.orientation.as_deref().map(|o| o.trim().to_ascii_lowercase()).as_deref() {
            Some("portrait") => Orientation::Portrait,
            _ => Orientation::Landscape,
        };
        PrintOptions {
            paper,
            orientation,
            include_chart: self.include_chart,
            include_table: self.include_table,
            include_resources: self.include_resources,
            usage: None,
            view: None,
            show_critical: self.show_critical,
            pages: self.pages,
            dates: self.dates,
            day_width: self.day_width.filter(|w| w.is_finite() && *w > 0.0),
            setup: self.setup,
            stamp: Stamp {
                file: self.file,
                view: self.view.filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "Gantt Chart".to_string()),
                printed: self.printed,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Engine {
        let mut e = Engine::blank("2026-03-02").unwrap_or_else(|_| panic!("blank"));
        let out: Value = serde_json::from_str(&e.apply("append_task(\"Design\");\nappend_task(\"Build\");")).unwrap();
        assert_eq!(out["changed"], true, "{out}");
        e
    }

    #[test]
    fn an_edit_is_logged_as_the_line_that_made_it() {
        let mut e = engine();
        let out: Value = serde_json::from_str(&e.apply("select_rows(1, 2);\nlink();")).unwrap();
        assert_eq!(out["log"], "select_rows(1, 2);\nlink();");
        assert_eq!(e.project.links.len(), 1);
    }

    #[test]
    fn a_selection_alone_changes_nothing_and_logs_nothing() {
        let mut e = engine();
        let out: Value = serde_json::from_str(&e.apply("select_row(1);")).unwrap();
        assert_eq!(out["changed"], false);
        assert!(out["log"].is_null());
        assert_eq!(e.selection(), vec![0]);
    }

    #[test]
    fn undo_logs_a_patch_that_brings_another_copy_back() {
        let mut e = engine();
        let mut other = Project::clone(&e.project);
        e.apply("select_rows(1, 2);\nlink();");
        aop_core::command::replay::replay_entries(&mut other, ["select_rows(1, 2);\nlink();"]);
        let out: Value = serde_json::from_str(&e.undo()).unwrap();
        let line = out["log"].as_str().unwrap().to_string();
        assert!(line.starts_with("patch("));
        aop_core::command::replay::replay_entries(&mut other, [line.as_str()]);
        assert_eq!(other.links.len(), 0);
        assert!(e.can_redo());
        e.redo();
        assert_eq!(e.project.links.len(), 1);
    }

    #[test]
    fn the_grid_has_the_entry_table_and_a_row_per_task() {
        let e = engine();
        let grid: Value = serde_json::from_str(&e.grid("{}", "Entry").unwrap_or_default()).unwrap();
        let titles: Vec<&str> = grid["columns"].as_array().unwrap().iter().map(|c| c["field"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Indicators", "TaskMode", "Name", "Duration", "Start", "Finish", "Predecessors", "ResourceNames"]);
        assert_eq!(grid["rows"].as_array().unwrap().len(), 2);
        assert_eq!(grid["rows"][0]["cells"][2], "Design");
    }

    #[test]
    fn the_pdf_is_a_pdf_with_the_pages_the_layout_counts() {
        let e = engine();
        let settings = r#"{"paper":"Letter","orientation":"Portrait","file":"Plan","printed":"2026-12-17T09:30:00","setup":{}}"#;
        let bytes = e.pdf(settings).unwrap_or_else(|_| panic!("pdf"));
        assert!(bytes.starts_with(b"%PDF"), "{:?}", &bytes[..bytes.len().min(8)]);
        let layout: Value = serde_json::from_str(&e.print_layout(settings).unwrap_or_default()).unwrap();
        assert!(layout["pages"].as_u64().unwrap() >= 1, "{layout}");
        // `{}` is the Print page as it opens, as on the server.
        assert!(e.pdf("{}").unwrap_or_default().starts_with(b"%PDF"));
    }

    #[test]
    fn the_scene_is_the_one_the_server_draws() {
        let e = engine();
        let ours: Value = serde_json::from_str(&e.scene(r#"{"kind":"gantt"}"#).unwrap_or_default()).unwrap();
        let theirs = view::scene_json(&e.project, r#"{"kind":"gantt"}"#).unwrap();
        assert_eq!(ours, theirs);
    }
}

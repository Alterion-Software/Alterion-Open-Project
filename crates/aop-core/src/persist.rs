//! Reading and writing `.aprj` files, the Alterion Open Project format.
//!
//! The container is JSON with a format tag and a version number so older files
//! stay loadable as the model grows.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use chrono::Datelike;

use crate::duration::{format_duration_with, format_work};
use crate::model::Project;

mod mpx;
pub mod protect;
pub use mpx::{MpxError, from_mpx};

/// The file extension the Save As dialog defaults to.
pub const FILE_EXTENSION: &str = "aprj";
pub const FILE_TYPE_NAME: &str = "Alterion Project";

/// Every `.aprj` starts with these four bytes, so the type is identifiable
/// without looking at the name.
const MAGIC: &[u8; 4] = b"APRJ";
/// Container revision. Bumped when the header layout changes, not when the
/// model gains a field, which MessagePack tolerates on its own.
const CONTAINER_VERSION: u16 = 2;
/// The revision a password-protected file is written as, so a build from
/// before protection says the file is newer instead of failing to decode it.
const PROTECTED_VERSION: u16 = 3;
/// Header flag: the payload is deflate compressed.
const FLAG_DEFLATE: u16 = 1 << 0;
/// Header flag: the payload is encrypted under a password (`protect`).
const FLAG_ENCRYPTED: u16 = 1 << 1;
/// Header is magic(4) + version(2) + flags(2) + raw length(4).
const HEADER_LEN: usize = 12;
/// Refuse absurd allocations from a corrupt or hostile header.
const MAX_PAYLOAD: u32 = 256 * 1024 * 1024;

/// The legacy JSON container, still readable so older files keep opening.
const LEGACY_TAG: &str = "alterion-open-project";

#[derive(Debug, Serialize, Deserialize)]
struct LegacyFile {
    format: String,
    version: u32,
    project: Project,
}

#[derive(Debug)]
pub enum FileError {
    Io(std::io::Error),
    /// The bytes are not a project file at all.
    NotAProject,
    /// Written by a newer build than this one.
    TooNew(u16),
    /// The container is intact but the contents could not be decoded.
    Corrupt(String),
    /// The file is password protected and no password was given.
    PasswordRequired,
    /// The password does not open it, or the file was altered since.
    WrongPassword,
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FileError::Io(e) => write!(f, "{e}"),
            FileError::NotAProject => write!(
                f,
                "This is not an Alterion Project file. Expected a .{FILE_EXTENSION} file starting with APRJ."
            ),
            FileError::TooNew(v) => write!(
                f,
                "This file was saved by a newer version of Alterion Open Project (container {v})."
            ),
            FileError::Corrupt(detail) => write!(f, "The file could not be read: {detail}"),
            FileError::PasswordRequired => write!(f, "This file is protected with a password."),
            FileError::WrongPassword => {
                write!(f, "That password does not open this file, or the file has been changed since it was saved.")
            }
        }
    }
}

impl std::error::Error for FileError {}

impl From<std::io::Error> for FileError {
    fn from(e: std::io::Error) -> Self {
        FileError::Io(e)
    }
}

/// Force the `.aprj` extension onto whatever the user typed.
pub fn with_extension(path: &Path) -> PathBuf {
    match path.extension() {
        Some(ext) if ext.eq_ignore_ascii_case(FILE_EXTENSION) => path.to_path_buf(),
        _ => path.with_extension(FILE_EXTENSION),
    }
}

/// Encode a plan into the binary container.
///
/// The payload is MessagePack with field names kept, so a file written by an
/// older build still loads once the model gains fields, then deflated.
pub fn to_bytes(project: &Project) -> Result<Vec<u8>, FileError> {
    to_bytes_protected(project, None)
}

/// Encode a plan, encrypted under `password` when there is one.
pub fn to_bytes_protected(project: &Project, password: Option<&str>) -> Result<Vec<u8>, FileError> {
    let packed = rmp_serde::to_vec_named(project)
        .map_err(|e| FileError::Corrupt(format!("could not encode the plan: {e}")))?;
    let raw_len = packed.len() as u32;

    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut encoder, &packed)?;
    let compressed = encoder.finish()?;

    // Only keep the compression if it actually paid for itself.
    let (flags, payload) = if compressed.len() < packed.len() {
        (FLAG_DEFLATE, compressed)
    } else {
        (0, packed)
    };

    let password = password.filter(|p| !p.is_empty());
    let (version, flags) = match password {
        Some(_) => (PROTECTED_VERSION, flags | FLAG_ENCRYPTED),
        None => (CONTAINER_VERSION, flags),
    };
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&raw_len.to_le_bytes());
    if let Some(password) = password {
        return Ok(protect::seal(&out, &payload, password));
    }
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decode a plan. Accepts the binary container and, for older saves, the
/// original JSON one.
pub fn from_bytes(bytes: &[u8]) -> Result<Project, FileError> {
    from_bytes_protected(bytes, None)
}

/// Whether the bytes are a password-protected `.aprj`.
pub fn is_protected(bytes: &[u8]) -> bool {
    bytes.len() >= HEADER_LEN
        && &bytes[..4] == MAGIC
        && u16::from_le_bytes([bytes[6], bytes[7]]) & FLAG_ENCRYPTED != 0
}

/// Decode a plan, with the password a protected file needs.
pub fn from_bytes_protected(bytes: &[u8], password: Option<&str>) -> Result<Project, FileError> {
    if bytes.len() >= HEADER_LEN && &bytes[..4] == MAGIC {
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version > PROTECTED_VERSION {
            return Err(FileError::TooNew(version));
        }
        let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
        let raw_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        if raw_len > MAX_PAYLOAD {
            return Err(FileError::Corrupt(format!(
                "declared payload of {raw_len} bytes is implausible"
            )));
        }
        let opened;
        let body = if flags & FLAG_ENCRYPTED != 0 {
            let password = password.filter(|p| !p.is_empty()).ok_or(FileError::PasswordRequired)?;
            opened = protect::open(bytes, HEADER_LEN, password)?;
            &opened[..]
        } else {
            &bytes[HEADER_LEN..]
        };

        let packed = if flags & FLAG_DEFLATE != 0 {
            let mut out = Vec::with_capacity(raw_len as usize);
            let mut decoder = flate2::read::DeflateDecoder::new(body).take(MAX_PAYLOAD as u64 + 1);
            std::io::Read::read_to_end(&mut decoder, &mut out)
                .map_err(|e| FileError::Corrupt(format!("could not decompress: {e}")))?;
            out
        } else {
            body.to_vec()
        };

        return rmp_serde::from_slice(&packed)
            .map_err(|e| FileError::Corrupt(format!("could not decode the plan: {e}")));
    }

    // Anything starting with a brace is the JSON container this format replaced.
    if bytes.first().is_some_and(|b| *b == b'{') {
        let text = std::str::from_utf8(bytes)
            .map_err(|e| FileError::Corrupt(format!("not valid UTF-8: {e}")))?;
        let file: LegacyFile = serde_json::from_str(text)
            .map_err(|e| FileError::Corrupt(format!("invalid JSON: {e}")))?;
        if file.format != LEGACY_TAG {
            return Err(FileError::NotAProject);
        }
        return Ok(file.project);
    }

    Err(FileError::NotAProject)
}

pub fn save(path: &Path, project: &Project) -> Result<PathBuf, FileError> {
    let path = with_extension(path);
    if let Some(parent) = path.parent() {
        alterion_fs::create_dir_all(parent)?;
    }
    alterion_fs::write(&path, to_bytes(project)?)?;
    Ok(path)
}

pub fn open(path: &Path) -> Result<Project, FileError> {
    from_bytes(&alterion_fs::read(path)?)
}

/// Save with a password, or without one when `password` is `None`.
pub fn save_protected(path: &Path, project: &Project, password: Option<&str>) -> Result<PathBuf, FileError> {
    let path = with_extension(path);
    if let Some(parent) = path.parent() {
        alterion_fs::create_dir_all(parent)?;
    }
    alterion_fs::write(&path, to_bytes_protected(project, password)?)?;
    Ok(path)
}

/// Open a file that may be protected.
pub fn open_protected(path: &Path, password: Option<&str>) -> Result<Project, FileError> {
    from_bytes_protected(&alterion_fs::read(path)?, password)
}

/// Which readers can produce a plan, and the extensions that pick them.
///
/// Anything the application will open belongs here, so that everything which
/// has to open a file (the Open page, a recent entry, a preview card, the
/// command line) agrees on what is supported instead of each deciding for
/// itself. A preview card that quietly drops a format the Open page accepts is
/// the shape of bug this exists to prevent.
///
/// `.mpt` is a Project template, the same container as `.mpp`; `.mpx` is
/// Project 98's text exchange format; `.csv` and `.txt` are delimited text,
/// read through the spreadsheet import as Project's Import Wizard reads them.
pub const IMPORTED_EXTENSIONS: [&str; 11] =
    ["xml", "mpp", "mpt", "mpx", "mspdi", "xlsx", "xlsm", "xls", "ods", "csv", "txt"];

/// Open any plan the application understands, whatever wrote it.
pub fn open_any(path: &Path) -> Result<Project, String> {
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    let mut project = if matches!(extension.as_str(), "xlsx" | "xlsm" | "xls" | "ods" | "csv" | "txt") {
        crate::excel::open(path).map_err(|e| e.to_string())?
    } else if extension == "mpx" {
        from_mpx(&alterion_fs::read(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?
    } else if IMPORTED_EXTENSIONS.contains(&extension.as_str()) {
        crate::mspdi::open(path).map_err(|e| e.to_string())?
    } else {
        open(path).map_err(|e| e.to_string())?
    };

    // Everything derived comes from the scheduler: dates, slack, the critical
    // path, rolled up summary durations, cost. A plan handed back before that
    // has run carries whatever the file happened to hold, which for an import
    // is mostly nothing, so anything reading it straight away sees zeros. The
    // window reschedules after opening and so looked right; an export did not
    // and wrote a duration of zero for every task.
    //
    // A plan that will not schedule is still returned: the caller shows the
    // error and lets the planner fix it, which they cannot do if opening fails.
    let _ = crate::schedule(&mut project);
    Ok(project)
}

/// Export the task table as CSV, for the Export command.
pub fn to_csv(project: &Project) -> String {
    fn quote(value: &str) -> String {
        if value.contains([',', '"', '\n']) {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value.to_string()
        }
    }

    let mut out = String::from(
        "ID,WBS,Name,Duration,Start,Finish,Predecessors,Resources,% Complete,Work,Cost,Critical\n",
    );
    for index in 0..project.tasks.len() {
        let task = &project.tasks[index];
        let indent = "    ".repeat(task.outline_level as usize);
        let fields = [
            (index + 1).to_string(),
            project.wbs(index),
            format!("{indent}{}", task.name),
            format_duration_with(task.scheduled.duration_minutes, false, project.duration_units()),
            task.scheduled.start.format("%Y-%m-%d %H:%M").to_string(),
            task.scheduled.finish.format("%Y-%m-%d %H:%M").to_string(),
            project.predecessor_text(task.id),
            project.resource_text(task),
            format!("{}%", task.percent_complete),
            format_work(task.scheduled.work_minutes),
            format!("{}{:.2}", project.currency_symbol, task.scheduled.cost),
            if task.scheduled.critical { "Yes" } else { "No" }.to_string(),
        ];
        out.push_str(
            &fields
                .iter()
                .map(|f| quote(f))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
    }
    out
}

/// Escape text for embedding in HTML.
fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The printable body: a title band, headline figures, the chart as inline SVG,
/// a legend and the task table. Used for both the on-screen print preview and
/// the saved file, so the two can never drift apart.
pub fn print_body(project: &Project) -> String {
    let mut out = String::new();

    let critical = (0..project.tasks.len())
        // A count of what the schedule says, not of what the warning list is
        // currently showing.
        .filter(|&i| !project.is_summary(i) && project.tasks[i].scheduled.critical)
        .count();
    let duration = format_duration_with(
        project
            .calendar
            .work_minutes_between(project.start_date, project.finish_date),
        false,
        project.duration_units(),
    );

    out.push_str(&format!(
        "<header class=\"sheet-head\">\
           <div class=\"sheet-title\"><h1>{}</h1><p>{} to {}</p></div>\
           <div class=\"sheet-brand\">Alterion Open Project</div>\
         </header>\n",
        escape(&project.name),
        project.start_date.format("%d %B %Y"),
        project.finish_date.format("%d %B %Y"),
    ));

    let figures = [
        ("Duration", duration),
        ("Tasks", project.tasks.len().to_string()),
        ("Critical", critical.to_string()),
        ("Complete", format!("{}%", project.percent_complete())),
        ("Work", format_work(project.total_work_minutes())),
        (
            "Cost",
            format!("{}{:.2}", project.currency_symbol, project.total_cost()),
        ),
    ];
    out.push_str("<section class=\"figures\">");
    for (label, value) in figures {
        out.push_str(&format!(
            "<div class=\"figure\"><span class=\"fig-value\">{}</span><span class=\"fig-label\">{}</span></div>",
            escape(&value),
            label
        ));
    }
    out.push_str("</section>\n");

    let legend = "<section class=\"legend\">\
           <span><i class=\"sw bar\"></i>Task</span>\
           <span><i class=\"sw crit\"></i>Critical</span>\
           <span><i class=\"sw summ\"></i>Summary</span>\
           <span><i class=\"sw ms\"></i>Milestone</span>\
           <span><i class=\"sw prog\"></i>Complete</span>\
         </section>\n";

    // The chart takes as many pages as it needs, each starting a fresh sheet.
    let pages = gantt_pages(project, 1000.0);
    let last = pages.len().saturating_sub(1);
    for (number, page) in pages.into_iter().enumerate() {
        let class = if number == 0 { "chart-page" } else { "chart-page break" };
        out.push_str(&format!("<section class=\"{class}\">"));
        if number > 0 {
            out.push_str(&format!(
                "<h2 class=\"cont\">{} <span>chart, continued</span></h2>",
                escape(&project.name)
            ));
        }
        out.push_str(&page);
        if number == last {
            out.push_str(legend);
        }
        out.push_str("</section>\n");
    }

    // The table starts its own sheet rather than trailing off the chart's.
    out.push_str("<section class=\"table-page break\">\n");
    out.push_str("<h2>Task Table</h2>\n");
    out.push_str("<table>\n<thead><tr>\
        <th class=\"n\">ID</th><th class=\"n\">WBS</th><th>Task Name</th>\
        <th class=\"n\">Duration</th><th>Start</th><th>Finish</th>\
        <th>Predecessors</th><th>Resources</th>\
        <th class=\"n\">%</th><th class=\"n\">Work</th><th class=\"n\">Cost</th>\
        </tr></thead>\n<tbody>\n");

    for index in 0..project.tasks.len() {
        let task = &project.tasks[index];
        let summary = project.is_summary(index);
        let indent = task.outline_level as usize * 13;

        let mut classes = Vec::new();
        if summary {
            classes.push("summary");
        }
        if !summary && crate::issues::shows_as_critical(project, index) {
            classes.push("critical");
        }
        if project.is_marker(index) {
            classes.push("milestone");
        }
        let row_class = if classes.is_empty() {
            String::new()
        } else {
            format!(" class=\"{}\"", classes.join(" "))
        };

        out.push_str(&format!(
            "<tr{row_class}>\
               <td class=\"n\">{}</td><td class=\"n\">{}</td>\
               <td><span style=\"padding-left:{indent}px\">{}</span></td>\
               <td class=\"n\">{}</td><td>{}</td><td>{}</td>\
               <td>{}</td><td>{}</td>\
               <td class=\"n\">{}%</td><td class=\"n\">{}</td><td class=\"n\">{}{:.2}</td>\
             </tr>\n",
            index + 1,
            escape(&project.wbs(index)),
            escape(&task.name),
            format_duration_with(task.scheduled.duration_minutes, false, project.duration_units()),
            task.scheduled.start.format("%d/%m/%y"),
            task.scheduled.finish.format("%d/%m/%y"),
            escape(&project.predecessor_text(task.id)),
            escape(&project.resource_text(task)),
            task.percent_complete,
            format_work(task.scheduled.work_minutes),
            project.currency_symbol,
            task.scheduled.cost,
        ));
    }
    out.push_str("</tbody></table>\n");

    if !project.resources.is_empty() {
        out.push_str("<h2>Resources</h2>\n<table>\n<thead><tr>\
            <th class=\"n\">ID</th><th>Resource Name</th><th>Type</th><th>Group</th>\
            <th class=\"n\">Max. Units</th><th class=\"n\">Std. Rate</th></tr></thead>\n<tbody>\n");
        for (index, resource) in project.resources.iter().enumerate() {
            out.push_str(&format!(
                "<tr><td class=\"n\">{}</td><td>{}</td><td>{}</td><td>{}</td>\
                 <td class=\"n\">{:.0}%</td><td class=\"n\">{}{:.2}/hr</td></tr>\n",
                index + 1,
                escape(&resource.name),
                resource.kind.label(),
                escape(&resource.group),
                resource.max_units * 100.0,
                project.currency_symbol,
                resource.standard_rate,
            ));
        }
        out.push_str("</tbody></table>\n");
    }
    out.push_str("</section>\n");

    out
}

/// How many chart rows fit on one printed page.
///
/// A4 landscape less its margins is about 186mm of height, and a row is 13px,
/// which leaves room for the timescale and a little air.
const CHART_ROWS_PER_PAGE: usize = 46;

/// The plan as inline SVG, broken into one block per printed page.
///
/// Every page repeats the timescale and shares the same one, so a bar in March
/// sits under March on whichever page it lands. Pages exist because a plan of
/// a few hundred tasks is taller than any sheet of paper, and a single tall
/// SVG does not split across pages, it gets clipped.
fn gantt_pages(project: &Project, width: f64) -> Vec<String> {
    if project.tasks.is_empty() {
        return Vec::new();
    }
    (0..project.tasks.len())
        .collect::<Vec<_>>()
        .chunks(CHART_ROWS_PER_PAGE)
        .map(|chunk| gantt_svg(project, width, chunk))
        .collect()
}

/// One page of the chart: `rows` drawn against the whole plan's timescale.
fn gantt_svg(project: &Project, width: f64, rows: &[usize]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let row_h = 13.0f64;
    let label_w = 210.0f64;
    let height = rows.len() as f64 * row_h + 26.0;
    let chart_w = width - label_w - 12.0;

    // The timescale spans every task in the plan, not just this page's rows,
    // so the pages line up with each other when they are laid side by side.
    let start = project
        .tasks
        .iter()
        .map(|t| t.scheduled.start)
        .min()
        .unwrap_or(project.start_date);
    let finish = project
        .tasks
        .iter()
        .map(|t| t.scheduled.finish)
        .max()
        .unwrap_or(project.finish_date);
    let span = (finish - start).num_minutes().max(1) as f64;
    let at = |value: chrono::NaiveDateTime| {
        label_w + (value - start).num_minutes() as f64 / span * chart_w
    };

    let mut out = format!(
        "<svg class=\"chart\" viewBox=\"0 0 {width} {height}\" width=\"100%\" height=\"{height}\">"
    );

    // Month ticks along the top give the bars something to read against.
    let mut tick = chrono::NaiveDate::from_ymd_opt(start.year(), start.month(), 1)
        .unwrap_or(start.date());
    while tick <= finish.date() {
        let x = at(tick.and_hms_opt(0, 0, 0).unwrap_or(start));
        if x >= label_w {
            out.push_str(&format!(
                "<line x1=\"{x}\" y1=\"14\" x2=\"{x}\" y2=\"{height}\" class=\"tick\"/>\
                 <text x=\"{}\" y=\"10\" class=\"tickly\">{}</text>",
                x + 3.0,
                tick.format("%b %y")
            ));
        }
        tick = if tick.month() == 12 {
            chrono::NaiveDate::from_ymd_opt(tick.year() + 1, 1, 1)
        } else {
            chrono::NaiveDate::from_ymd_opt(tick.year(), tick.month() + 1, 1)
        }
        .unwrap_or(finish.date() + chrono::Duration::days(1));
    }

    for (line, &index) in rows.iter().enumerate() {
        let task = &project.tasks[index];
        let y = 20.0 + line as f64 * row_h;
        let left = at(task.scheduled.start);
        let right = at(task.scheduled.finish);
        let w = (right - left).max(1.5);
        let summary = project.is_summary(index);
        let indent = 6.0 + task.outline_level as f64 * 9.0;

        let name: String = task.name.chars().take(34).collect();
        out.push_str(&format!(
            "<text x=\"{indent}\" y=\"{}\" class=\"rowlbl{}\">{}</text>",
            y + 7.0,
            if summary { " b" } else { "" },
            escape(&name)
        ));

        if project.is_marker(index) {
            out.push_str(&format!(
                "<polygon points=\"{left},{} {},{} {left},{} {},{}\" class=\"ms\"/>",
                y + 1.5,
                left + 4.0,
                y + 5.5,
                y + 9.5,
                left - 4.0,
                y + 5.5
            ));
        } else if summary {
            out.push_str(&format!(
                "<rect x=\"{left}\" y=\"{}\" width=\"{w}\" height=\"3.5\" class=\"summ\"/>",
                y + 3.5
            ));
        } else {
            let class = if crate::issues::shows_as_critical(project, index) {
                "crit"
            } else {
                "bar"
            };
            out.push_str(&format!(
                "<rect x=\"{left}\" y=\"{}\" width=\"{w}\" height=\"7\" rx=\"1.5\" class=\"{class}\"/>",
                y + 1.5
            ));
            let done = w * task.percent_complete as f64 / 100.0;
            if done > 0.8 {
                out.push_str(&format!(
                    "<rect x=\"{left}\" y=\"{}\" width=\"{done}\" height=\"2.5\" class=\"prog\"/>",
                    y + 3.75
                ));
            }
        }
    }

    out.push_str("</svg>");
    out
}

/// A standalone, print-ready document.
pub fn to_print_html(project: &Project) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{}</title>\n<style>\n{}</style></head>\n<body>\n<main class=\"sheet\">\n{}</main>\n\
<footer class=\"sheet-foot\">Generated by Alterion Open Project</footer>\n</body></html>\n",
        escape(&project.name),
        PRINT_CSS,
        print_body(project)
    )
}

/// Styling shared by the saved page and the in-app print preview.
pub const PRINT_CSS: &str = r#"
:root {
  --ink: #10201f; --soft: #55706f; --faint: #8aa3a2;
  --rule: #d3e0e0; --band: #eef4f4; --brand: #2f5f5e;
  --bar: #4b8b8b; --crit: #b3565c; --summ: #20403f; --prog: #d8ecec;
}
* { box-sizing: border-box; }
body {
  margin: 0; padding: 26px;
  font-family: Inter, "Segoe UI", system-ui, sans-serif;
  color: var(--ink); background: #f2f5f5;
  -webkit-font-smoothing: antialiased;
}
.sheet { background: #fff; max-width: 1000px; margin: 0 auto; padding: 30px 32px 34px; box-shadow: 0 2px 14px rgba(16,32,31,0.10); }
.sheet-head { display: flex; align-items: flex-start; justify-content: space-between; gap: 20px; padding-bottom: 16px; border-bottom: 2px solid var(--brand); }
.sheet-title h1 { margin: 0 0 4px; font-size: 21px; font-weight: 650; letter-spacing: -0.3px; }
.sheet-title p { margin: 0; font-size: 11.5px; color: var(--soft); }
.sheet-brand { font-size: 10.5px; letter-spacing: 1.4px; text-transform: uppercase; color: var(--brand); font-weight: 600; white-space: nowrap; padding-top: 4px; }
.figures { display: flex; flex-wrap: wrap; gap: 10px; margin: 18px 0 22px; }
.figure { flex: 1 1 120px; background: var(--band); border-radius: 7px; padding: 11px 13px; display: flex; flex-direction: column; gap: 3px; }
.fig-value { font-size: 16px; font-weight: 650; letter-spacing: -0.2px; }
.fig-label { font-size: 9.5px; letter-spacing: 0.9px; text-transform: uppercase; color: var(--soft); }
.chart { display: block; margin: 4px 0 10px; width: 100%; }
/* Each chart page and the table start their own sheet. On screen the same
   rule reads as a divider, so the preview shows where the paper will end. */
.chart-page, .table-page { display: block; }
.break { break-before: page; page-break-before: always; border-top: 1px dashed var(--rule); padding-top: 18px; margin-top: 22px; }
h2.cont { color: var(--soft); font-weight: 600; }
h2.cont span { font-weight: 400; color: var(--faint); }
.chart .bar { fill: var(--bar); } .chart .crit { fill: var(--crit); }
.chart .summ { fill: var(--summ); } .chart .ms { fill: var(--summ); }
.chart .prog { fill: var(--prog); }
.chart .tick { stroke: var(--rule); stroke-width: 1; }
.chart .tickly { font-size: 8px; fill: var(--faint); }
.chart .rowlbl { font-size: 8.5px; fill: var(--soft); }
.chart .rowlbl.b { fill: var(--ink); font-weight: 650; }
.legend { display: flex; gap: 16px; flex-wrap: wrap; margin: 4px 0 20px; font-size: 10px; color: var(--soft); }
.legend span { display: inline-flex; align-items: center; gap: 6px; }
.sw { width: 16px; height: 7px; border-radius: 2px; display: inline-block; }
.sw.bar { background: var(--bar); } .sw.crit { background: var(--crit); }
.sw.summ { background: var(--summ); height: 3px; }
.sw.ms { background: var(--summ); width: 8px; height: 8px; transform: rotate(45deg); border-radius: 1px; }
.sw.prog { background: var(--prog); height: 3px; }
h2 { font-size: 13px; margin: 26px 0 8px; padding-bottom: 5px; border-bottom: 1px solid var(--rule); font-weight: 650; }
table { width: 100%; border-collapse: collapse; font-size: 10px; }
thead th { background: var(--band); color: var(--soft); font-weight: 600; text-align: left; padding: 6px 7px; border-bottom: 1.5px solid var(--rule); font-size: 9.5px; letter-spacing: 0.3px; text-transform: uppercase; white-space: nowrap; }
tbody td { padding: 4px 7px; border-bottom: 1px solid #eaf1f1; vertical-align: top; }
tbody tr:nth-child(even) td { background: #fafcfc; }
tbody tr.summary td { font-weight: 650; background: #f3f8f8; }
tbody tr.critical td:nth-child(3) { color: var(--crit); }
tbody tr.milestone td:nth-child(3) { font-style: italic; }
th.n, td.n { text-align: right; white-space: nowrap; }
th:nth-child(3), td:nth-child(3) { width: 34%; }
.sheet-foot { max-width: 1000px; margin: 12px auto 0; font-size: 9.5px; color: var(--faint); text-align: right; }
@media print {
  body { background: #fff; padding: 0; }
  .sheet { box-shadow: none; max-width: none; padding: 0; }
  /* On paper the sheet edge is the divider, so the on-screen one goes away. */
  .break { border-top: none; padding-top: 0; margin-top: 0; }
  .chart-page, .table-page { break-inside: auto; }
  thead { display: table-header-group; }
  tbody tr { break-inside: avoid; }
  @page { size: A4 landscape; margin: 12mm; }
}
"#;

#[cfg(test)]
mod tests {
    #[test]
    fn a_protected_plan_needs_its_password() {
        let mut project = Project::blank(
            chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap(),
        );
        let id = project.allocate_task_id();
        project.tasks.push(crate::model::Task::new(id, "Confidential bid", 480));
        let bytes = to_bytes_protected(&project, Some("s3cret")).expect("written");
        assert!(is_protected(&bytes));
        assert!(!bytes.windows(16).any(|w| w == b"Confidential bid"));
        assert!(matches!(from_bytes(&bytes), Err(FileError::PasswordRequired)));
        assert!(matches!(from_bytes_protected(&bytes, Some("guess")), Err(FileError::WrongPassword)));
        let back = from_bytes_protected(&bytes, Some("s3cret")).expect("opens");
        assert_eq!(back.tasks[0].name, "Confidential bid");
        // No password, or an empty one, writes the ordinary file.
        let plain = to_bytes_protected(&project, Some("")).unwrap();
        assert!(!is_protected(&plain));
        assert!(from_bytes(&plain).is_ok());
    }

    #[test]
    fn a_plan_comes_back_from_open_already_scheduled() {
        // Everything derived hangs off the scheduler. Handing a plan back
        // before it has run left every task with a scheduled duration of
        // zero, which the window hid by rescheduling itself and an export
        // did not.
        let mut project = Project::blank(
            chrono::NaiveDate::from_ymd_opt(2026, 3, 2)
                .unwrap()
                .and_hms_opt(8, 0, 0)
                .unwrap(),
        );
        for name in ["One", "Two"] {
            let id = project.allocate_task_id();
            project.tasks.push(crate::model::Task::new(id, name, 480));
        }
        let dir = std::env::temp_dir().join(format!("aop-open-{}", std::process::id()));
        let _ = alterion_fs::create_dir_all(&dir);
        let path = dir.join("plan.aprj");
        save(&path, &project).expect("written");

        let back = open_any(&path).expect("read");
        for task in &back.tasks {
            assert_eq!(
                task.duration_minutes, task.scheduled.duration_minutes,
                "{} came back unscheduled",
                task.name
            );
        }
        let _ = alterion_fs::remove_file(&path);
    }


    use super::*;
    use crate::templates;
    use chrono::NaiveDate;

    fn sample() -> Project {
        let start = NaiveDate::from_ymd_opt(2026, 8, 17)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap();
        let spec = templates::by_id("simple").unwrap();
        let mut project = templates::build(spec, start);
        crate::schedule::schedule(&mut project).unwrap();
        project
    }

    #[test]
    fn a_project_survives_a_save_and_load_round_trip() {
        let project = sample();
        let bytes = to_bytes(&project).unwrap();
        let restored = from_bytes(&bytes).unwrap();

        assert_eq!(restored.name, project.name);
        assert_eq!(restored.tasks.len(), project.tasks.len());
        assert_eq!(restored.links.len(), project.links.len());
        assert_eq!(restored.resources.len(), project.resources.len());
        assert_eq!(
            restored.tasks[3].scheduled.start,
            project.tasks[3].scheduled.start
        );
    }

    #[test]
    fn the_file_starts_with_its_magic_bytes() {
        let bytes = to_bytes(&sample()).unwrap();
        assert_eq!(&bytes[..4], b"APRJ");
        assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), CONTAINER_VERSION);
    }

    #[test]
    fn the_binary_container_is_smaller_than_the_json_it_replaced() {
        let project = sample();
        let binary = to_bytes(&project).unwrap();
        let json = serde_json::to_vec(&project).unwrap();
        assert!(
            binary.len() < json.len(),
            "binary {} bytes was not smaller than json {} bytes",
            binary.len(),
            json.len()
        );
    }

    #[test]
    fn files_written_by_the_old_json_container_still_open() {
        let project = sample();
        let legacy = serde_json::to_string(&LegacyFile {
            format: LEGACY_TAG.into(),
            version: 1,
            project: project.clone(),
        })
        .unwrap();

        let restored = from_bytes(legacy.as_bytes()).unwrap();
        assert_eq!(restored.tasks.len(), project.tasks.len());
        assert_eq!(restored.links.len(), project.links.len());
    }

    #[test]
    fn a_foreign_file_is_rejected() {
        assert!(matches!(
            from_bytes(b"PK\x03\x04 not a plan").unwrap_err(),
            FileError::NotAProject
        ));
        assert!(matches!(
            from_bytes(b"{\"format\":\"other-tool\",\"version\":1}").unwrap_err(),
            FileError::NotAProject | FileError::Corrupt(_)
        ));
    }

    #[test]
    fn a_file_from_a_newer_build_is_refused_rather_than_misread() {
        let mut bytes = to_bytes(&sample()).unwrap();
        bytes[4] = 99;
        assert!(matches!(from_bytes(&bytes).unwrap_err(), FileError::TooNew(99)));
    }

    #[test]
    fn a_truncated_file_reports_rather_than_panicking() {
        let bytes = to_bytes(&sample()).unwrap();
        let truncated = &bytes[..bytes.len() / 2];
        assert!(from_bytes(truncated).is_err());
    }

    #[test]
    fn an_implausible_header_length_is_refused() {
        let mut bytes = to_bytes(&sample()).unwrap();
        bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(from_bytes(&bytes).unwrap_err(), FileError::Corrupt(_)));
    }

    #[test]
    fn the_extension_is_forced_on() {
        assert_eq!(
            with_extension(Path::new("/tmp/plan")),
            PathBuf::from("/tmp/plan.aprj")
        );
        assert_eq!(
            with_extension(Path::new("/tmp/plan.aprj")),
            PathBuf::from("/tmp/plan.aprj")
        );
    }

    #[test]
    fn print_html_contains_the_plan() {
        let project = sample();
        let html = to_print_html(&project);
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("<svg"));
        for task in &project.tasks {
            if !task.name.is_empty() {
                assert!(html.contains(&task.name), "missing {}", task.name);
            }
        }
    }

    #[test]
    fn html_escaping_neutralises_markup_in_task_names() {
        let mut project = sample();
        project.tasks[1].name = "Ship <script>alert(1)</script>".into();
        let html = to_print_html(&project);
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
    }

    #[test]
    fn csv_export_has_a_row_per_task() {
        let project = sample();
        let csv = to_csv(&project);
        assert_eq!(csv.lines().count(), project.tasks.len() + 1);
    }

    /// Pack a JSON tree into a binary container, the way an older build would
    /// have written it.
    fn binary_of(value: &serde_json::Value) -> Vec<u8> {
        let packed = rmp_serde::to_vec_named(value).expect("the tree packs");
        let mut binary = Vec::new();
        binary.extend_from_slice(b"APRJ");
        binary.extend_from_slice(&2u16.to_le_bytes());
        binary.extend_from_slice(&0u16.to_le_bytes());
        binary.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        binary.extend_from_slice(&packed);
        binary
    }

    #[test]
    fn a_file_written_before_project_parity_fields_still_opens() {
        use crate::model::*;

        // Every key the parity fields added, removed level by level to stand in
        // for a file from an older build. Not stripped recursively, because
        // names such as `work_minutes` and `actual_cost` were already in use
        // elsewhere in the tree and must survive.
        const TASK: [&str; 12] = [
            "baselines",
            "task_type",
            "effort_driven",
            "priority",
            "interims",
            "segments",
            "recurrence",
            "actual_duration_minutes",
            "remaining_duration_minutes",
            "percent_work_complete",
            "stop",
            "resume",
        ];
        const ASSIGNMENT: [&str; 7] = [
            "work_minutes",
            "contour",
            "rate_table",
            "overtime_work_minutes",
            "actual_work_minutes",
            "actual_cost",
            "delay_minutes",
        ];
        const RESOURCE: [&str; 5] = ["rate_tables", "accrue_at", "budget", "availability", "booking"];
        const PROJECT: [&str; 2] = ["outline_codes", "wbs_mask"];

        let mut project = sample();
        let id = project.allocate_resource_id();
        project.resources.push(Resource::new(id, "Ada"));
        project.tasks[1].assignments.push(Assignment::new(id, 1.0));
        let saved = Baseline {
            start: project.tasks[1].scheduled.start,
            finish: project.tasks[1].scheduled.finish,
            duration_minutes: 960,
            work_minutes: 960,
            cost: 250.0,
        };

        let mut expected = project.clone();
        crate::schedule::schedule(&mut expected).unwrap();

        let mut value = serde_json::to_value(&project).expect("a plan serialises");
        let remove = |map: &mut serde_json::Value, keys: &[&str]| {
            let map = map.as_object_mut().expect("a map");
            for key in keys {
                // The two slot arrays are left out of the file while empty.
                let skipped = matches!(*key, "baselines" | "interims");
                assert!(map.remove(*key).is_some() || skipped, "{key} was written");
            }
        };
        remove(&mut value, &PROJECT);
        for link in value["links"].as_array_mut().expect("links") {
            remove(link, &["lag_format"]);
        }
        for resource in value["resources"].as_array_mut().expect("resources") {
            remove(resource, &RESOURCE);
        }
        let tasks = value["tasks"].as_array_mut().expect("tasks");
        for (index, task) in tasks.iter_mut().enumerate() {
            remove(task, &TASK);
            let map = task.as_object_mut().expect("a task is a map");
            // The single baseline every older plan wrote, present on every
            // task and set on one.
            let old = if index == 1 {
                serde_json::to_value(saved).unwrap()
            } else {
                serde_json::Value::Null
            };
            map.insert("baseline".into(), old);
            for assignment in map["assignments"].as_array_mut().expect("assignments") {
                remove(assignment, &ASSIGNMENT);
                assert_eq!(assignment.as_object().unwrap().len(), 2, "only resource and units are left");
            }
        }

        let legacy = serde_json::json!({
            "format": "alterion-open-project",
            "version": 1,
            "project": value.clone(),
        });
        let from_json = from_bytes(&serde_json::to_vec(&legacy).unwrap()).expect("old JSON opens");
        let from_binary = from_bytes(&binary_of(&value)).expect("an older binary file opens");

        for back in [from_json, from_binary] {
            assert_eq!(back.tasks[1].baselines[0], Some(saved), "the old baseline is slot 0");
            assert!(back.tasks[1].baselines[1..].iter().all(Option::is_none));
            assert!(back.tasks.iter().enumerate().all(|(i, t)| i == 1 || t.baselines[0].is_none()));
            for task in &back.tasks {
                assert_eq!(task.task_type, TaskType::FixedUnits);
                assert!(!task.effort_driven);
                assert_eq!(task.priority, DEFAULT_PRIORITY);
                assert!(task.interims.iter().all(Option::is_none));
                assert!(task.segments.is_empty());
                assert!(task.recurrence.is_none());
                assert_eq!(task.actual_duration_minutes, None);
                assert_eq!(task.remaining_duration_minutes, None);
                assert_eq!(task.percent_work_complete, None);
                assert_eq!((task.stop, task.resume), (None, None));
            }
            assert!(back.links.iter().all(|l| l.lag_format == LagFormat::Working));
            assert_eq!(back.tasks[1].assignments, project.tasks[1].assignments);
            let ada = back.resources.iter().find(|r| r.id == id).unwrap();
            assert!(ada.rate_tables.iter().all(Vec::is_empty));
            assert_eq!(ada.accrue_at, AccrueAt::Prorated);
            assert!(!ada.budget);
            assert!(ada.availability.is_empty());
            assert!(back.outline_codes.is_empty());
            assert!(back.wbs_mask.is_default());

            // Nothing the older build would not have produced.
            let mut again = back.clone();
            crate::schedule::schedule(&mut again).unwrap();
            for (a, b) in again.tasks.iter().zip(&expected.tasks) {
                assert_eq!(a.scheduled, b.scheduled);
            }
        }
    }

    #[test]
    fn the_parity_fields_survive_a_save_and_load_round_trip() {
        use crate::model::*;
        use chrono::NaiveDate;

        let at = |d: u32| NaiveDate::from_ymd_opt(2026, 9, d).unwrap().and_hms_opt(8, 0, 0).unwrap();
        let mut project = sample();
        let id = project.allocate_resource_id();
        let mut ada = Resource::new(id, "Ada");
        ada.rate_tables[RateTable::C.index()] = vec![
            RateEntry { effective_from: None, standard_rate: 50.0, overtime_rate: 75.0, cost_per_use: 0.0 },
            RateEntry { effective_from: Some(at(1)), standard_rate: 60.0, overtime_rate: 90.0, cost_per_use: 5.0 },
        ];
        ada.accrue_at = AccrueAt::End;
        ada.budget = true;
        ada.availability = vec![AvailabilityPeriod { from: Some(at(1)), to: None, units: 2.0 }];
        project.resources.push(ada.clone());

        let task = &mut project.tasks[1];
        task.task_type = TaskType::FixedWork;
        task.effort_driven = true;
        task.priority = 900;
        let base = Baseline { start: at(1), finish: at(4), duration_minutes: 1440, work_minutes: 1440, cost: 9.5 };
        task.baselines[0] = Some(base);
        task.baselines[10] = Some(base);
        task.interims[3] = Some(InterimPlan { start: at(2), finish: at(3) });
        task.segments = vec![
            TaskSegment { gap_before_minutes: 0, duration_minutes: 480 },
            TaskSegment { gap_before_minutes: 960, duration_minutes: 480 },
        ];
        task.recurrence = Some(Recurrence {
            pattern: RecurrencePattern::MonthlyOnWeekday { every: 1, week: WeekOfMonth::Last, weekday: 4 },
            start: at(1).date(),
            end: RecurrenceEnd::After(6),
            occurrence_duration_minutes: 60,
        });
        task.actual_duration_minutes = Some(0);
        task.remaining_duration_minutes = Some(480);
        task.percent_work_complete = Some(40);
        task.stop = Some(at(2));
        task.resume = Some(at(3));
        task.assignments = vec![Assignment {
            resource: id,
            units: 0.5,
            work_minutes: Some(720),
            contour: WorkContour::Turtle,
            rate_table: RateTable::C,
            overtime_work_minutes: 60,
            actual_work_minutes: 120,
            actual_cost: 33.0,
            delay_minutes: 0,
        }];
        project.links[0].lag_format = LagFormat::PercentOfPredecessor;
        project.links[0].lag_minutes = 50;
        project.outline_codes = vec![OutlineCodeDefinition {
            number: 2,
            alias: "Region".into(),
            mask: vec![CodeMaskLevel { characters: CodeCharacters::UppercaseLetters, length: 2, separator: ".".into() }],
            values: vec![OutlineCodeValue { code: "EU".into(), description: "Europe".into() }],
            only_listed_values: true,
            only_leaf_values: false,
        }];
        project.wbs_mask = WbsMask {
            prefix: "P7-".into(),
            levels: vec![CodeMaskLevel { characters: CodeCharacters::Numbers, length: 0, separator: ".".into() }],
        };

        let back = from_bytes(&to_bytes(&project).unwrap()).unwrap();
        let (was, now) = (&project.tasks[1], &back.tasks[1]);
        assert_eq!(now.task_type, was.task_type);
        assert_eq!(now.effort_driven, was.effort_driven);
        assert_eq!(now.priority, was.priority);
        assert_eq!(now.baselines, was.baselines);
        assert_eq!(now.interims, was.interims);
        assert_eq!(now.segments, was.segments);
        assert_eq!(now.recurrence, was.recurrence);
        assert_eq!(now.actual_duration_minutes, Some(0));
        assert_eq!(now.remaining_duration_minutes, was.remaining_duration_minutes);
        assert_eq!(now.percent_work_complete, was.percent_work_complete);
        assert_eq!((now.stop, now.resume), (was.stop, was.resume));
        assert_eq!(now.assignments, was.assignments);
        assert_eq!(back.links[0], project.links[0]);
        let ada_back = back.resources.iter().find(|r| r.id == id).unwrap();
        assert_eq!(ada_back.rate_tables, ada.rate_tables);
        assert_eq!(ada_back.accrue_at, ada.accrue_at);
        assert_eq!(ada_back.budget, ada.budget);
        assert_eq!(ada_back.availability, ada.availability);
        assert_eq!(back.outline_codes, project.outline_codes);
        assert_eq!(back.wbs_mask, project.wbs_mask);
    }

    /// A plan with every field the Project parity scaffolding added set away
    /// from its default, so a save that dropped any of them would show.
    fn plan_with_every_scaffold_field() -> (Project, crate::model::ResourceId) {
        use crate::calendar::{CalendarException, DayShifts};
        use crate::custom::{CustomKind, Slot};
        use crate::model::*;
        use chrono::NaiveDate;

        let day = |d: u32| NaiveDate::from_ymd_opt(2026, 9, d).unwrap();
        let mut project = sample();
        let id = project.allocate_resource_id();
        let mut ada = Resource::new(id, "Ada");
        ada.material_label = "tonnes".into();
        ada.generic = true;
        ada.booking = BookingType::Proposed;
        ada.active = false;
        ada.week = Some(vec![DayShifts::nonworking(); 7]);
        ada.custom.insert(Slot::new(CustomKind::Text, 3), "Crane".into());
        ada.hyperlink = Some(Hyperlink { text: "Card".into(), address: "https://example.com".into(), sub_address: String::new() });
        project.resources.push(ada);

        let task = &mut project.tasks[1];
        task.hyperlink = Some(Hyperlink { text: String::new(), address: "C:/plans/spec.docx".into(), sub_address: "Section2".into() });
        task.hide_bar = true;
        task.rollup = true;
        task.on_timeline = true;
        task.marked_milestone = true;
        task.created = Some(day(1).and_hms_opt(9, 30, 0).unwrap());
        task.contact = "Grace".into();
        task.custom.insert(Slot::new(CustomKind::Number, 7), "42".into());
        task.assignments.push(Assignment { delay_minutes: 480, ..Assignment::new(id, 1.0) });
        task.assignment_notes.insert(id, "Bring the crane".into());
        task.subproject = Some(crate::subproject::SubprojectLink {
            tasks: Vec::new(),
            path: "/plans/sub.aprj".into(),
            linked: true,
            read_only: true,
        });

        project.calendar.exceptions.push(CalendarException {
            name: "Founders day".into(),
            from: day(14),
            to: day(14),
            shifts: DayShifts::nonworking(),
            recurrence: Some(ExceptionRecurrence {
                pattern: RecurrencePattern::YearlyOnDate { month: 9, day: 14 },
                end: RecurrenceEnd::After(5),
            }),
        });
        project.calendar.work_weeks.push(WorkWeek {
            name: "Summer".into(),
            from: day(1),
            to: day(30),
            week: vec![DayShifts::standard(); 7],
        });

        project.subject = "Depot".into();
        project.manager = "Grace".into();
        project.keywords = "depot, crane".into();
        project.priority = 800;
        project.options.honor_constraints = false;
        project.options.week_starts_on = 6;
        project.options.minutes_per_day = 450;
        project.options.default_standard_rate = 35.0;
        project.tables.tables.push(crate::tables::TableDefinition::new(
            "Mine",
            false,
            vec![crate::tables::TableColumn::new("Name", "", 200.0)],
        ));
        project.bar_style_rows.rows.push(crate::barstyle::BarStyleRow {
            name: "Task".into(),
            show_for: vec!["Normal".into()],
            colour: "#336699".into(),
            ..Default::default()
        });
        project.report_designs.designs.push(crate::reports::ReportDesign {
            name: "Board".into(),
            kind: "Blank".into(),
            elements: Vec::new(),
        });
        project.pool = Some(crate::pool::PoolLink { path: "/plans/pool.aprj".into(), pool_wins: true, sharers: Vec::new() });
        (project, id)
    }

    #[test]
    fn every_scaffold_field_survives_a_save_and_load_round_trip() {
        let (project, id) = plan_with_every_scaffold_field();
        let back = from_bytes(&to_bytes(&project).unwrap()).unwrap();

        let (was, now) = (&project.tasks[1], &back.tasks[1]);
        assert_eq!(now.hyperlink, was.hyperlink);
        assert_eq!((now.hide_bar, now.rollup, now.on_timeline, now.marked_milestone), (true, true, true, true));
        assert_eq!(now.created, was.created);
        assert_eq!(now.contact, was.contact);
        assert_eq!(now.custom, was.custom);
        assert_eq!(now.assignments, was.assignments);
        assert_eq!(now.assignment_notes, was.assignment_notes);
        assert_eq!(now.subproject, was.subproject);

        let ada = |p: &Project| p.resources.iter().find(|r| r.id == id).cloned().unwrap();
        let (r_was, r_now) = (ada(&project), ada(&back));
        assert_eq!(r_now.material_label, r_was.material_label);
        assert_eq!((r_now.generic, r_now.booking, r_now.active), (r_was.generic, r_was.booking, r_was.active));
        assert_eq!(r_now.week, r_was.week);
        assert_eq!(r_now.custom, r_was.custom);
        assert_eq!(r_now.hyperlink, r_was.hyperlink);

        assert_eq!(back.calendar, project.calendar, "exception recurrence and work weeks");
        assert_eq!(
            (&back.subject, &back.manager, &back.keywords, back.priority),
            (&project.subject, &project.manager, &project.keywords, project.priority)
        );
        assert_eq!(back.options, project.options);
        assert_eq!(back.tables, project.tables);
        assert_eq!(back.bar_style_rows, project.bar_style_rows);
        assert_eq!(back.report_designs, project.report_designs);
        assert_eq!(back.pool, project.pool);
    }

    #[test]
    fn a_plan_at_the_scaffold_defaults_writes_none_of_them_and_reads_back_the_defaults() {
        // A plan that never touched the new fields must save exactly as an
        // older build would have, which is what lets an older build open it,
        // and an older file (which has none of the keys) must read as such a
        // plan.
        const PROJECT: [&str; 14] = [
            "timeline_format", "resource_custom_fields", "subject", "manager", "keywords", "category", "comments", "hyperlink_base", "priority", "options", "tables", "bar_style_rows", "report_designs", "pool",
        ];
        const TASK: [&str; 10] = [
            "hyperlink", "hide_bar", "rollup", "on_timeline", "timeline_callout", "marked_milestone", "created", "contact",
            "assignment_notes", "subproject",
        ];
        const RESOURCE: [&str; 7] = ["material_label", "generic", "active", "week", "custom", "hyperlink", "booking"];

        let mut project = sample();
        let id = project.allocate_resource_id();
        project.resources.push(crate::model::Resource::new(id, "Ada"));
        // The same serde rules write the binary container, so the keys a JSON
        // tree of the plan carries are the keys the file carries.
        let packed = serde_json::to_value(&project).expect("a plan serialises");
        let has = |value: &serde_json::Value, key: &str| value.as_object().is_some_and(|m| m.contains_key(key));
        for key in PROJECT {
            assert!(!has(&packed, key), "project {key} was written at its default");
        }
        for task in packed["tasks"].as_array().unwrap() {
            for key in TASK {
                assert!(!has(task, key), "task {key} was written at its default");
            }
        }
        for resource in packed["resources"].as_array().unwrap() {
            // Booking is still written at its default. It has a serde
            // default, so an older file reads without it all the same.
            for key in RESOURCE.iter().filter(|k| **k != "booking") {
                assert!(!has(resource, key), "resource {key} was written at its default");
            }
        }

        // An older file: the full plan with every new key taken out. Custom
        // values are keyed by a slot, which a JSON tree cannot hold as a key,
        // so they are emptied before the plan becomes one; their absence is
        // what the keys being removed below stands for anyway.
        let (mut full, _) = plan_with_every_scaffold_field();
        full.tasks.iter_mut().for_each(|t| t.custom.clear());
        full.resources.iter_mut().for_each(|r| r.custom.clear());
        let mut value = serde_json::to_value(&full).unwrap();
        let map = value.as_object_mut().unwrap();
        for key in PROJECT {
            map.remove(key);
        }
        if let Some(calendar) = map.get_mut("calendar").and_then(|c| c.as_object_mut()) {
            calendar.remove("work_weeks");
            for exception in calendar["exceptions"].as_array_mut().unwrap() {
                exception.as_object_mut().unwrap().remove("recurrence");
            }
        }
        for task in map["tasks"].as_array_mut().unwrap() {
            let task = task.as_object_mut().unwrap();
            for key in TASK {
                task.remove(key);
            }
            for assignment in task["assignments"].as_array_mut().unwrap() {
                assignment.as_object_mut().unwrap().remove("delay_minutes");
            }
        }
        for resource in map["resources"].as_array_mut().unwrap() {
            let resource = resource.as_object_mut().unwrap();
            for key in RESOURCE {
                resource.remove(key);
            }
        }
        let older = from_bytes(&binary_of(&value)).expect("an older file opens");
        let defaults = crate::model::Resource::new(id, "x");
        for resource in &older.resources {
            assert!(resource.material_label.is_empty() && !resource.generic && resource.active);
            assert_eq!(resource.booking, defaults.booking);
            assert!(resource.week.is_none() && resource.custom.is_empty() && resource.hyperlink.is_none());
        }
        for task in &older.tasks {
            assert!(task.hyperlink.is_none() && !task.hide_bar && !task.rollup && !task.on_timeline);
            assert!(!task.marked_milestone && task.created.is_none() && task.contact.is_empty());
            assert!(task.assignment_notes.is_empty() && task.subproject.is_none());
            assert!(task.assignments.iter().all(|a| a.delay_minutes == 0));
        }
        assert!(older.calendar.work_weeks.is_empty());
        assert!(older.calendar.exceptions.iter().all(|e| e.recurrence.is_none()));
        assert!(older.subject.is_empty() && older.manager.is_empty() && older.keywords.is_empty());
        assert_eq!(older.priority, crate::parity::DEFAULT_PRIORITY);
        assert!(older.options.is_default());
        assert!(older.tables.is_empty() && older.bar_style_rows.is_empty() && older.report_designs.is_empty());
        assert!(older.pool.is_none());
    }

    #[test]
    fn saved_filters_groups_and_macros_travel_with_the_plan_and_older_files_have_none() {
        use crate::fields::Field;
        use crate::filter::{FilterDef, FilterRow, GroupDef, Test};
        use crate::grouping::GroupBy;

        let mut project = sample();
        project.save_filter(FilterDef {
            name: "Long work".into(),
            rows: vec![FilterRow { field: Field::Duration, test: Test::Greater, value: "5d".into(), ..FilterRow::default() }],
            show_summary_rows: true,
        });
        project.save_group(GroupDef { name: "By start".into(), spec: GroupBy::new(Field::Start) });
        project.macros.push("// name: Indent\nindent();\n".into());

        let back = from_bytes(&to_bytes(&project).expect("a plan saves")).expect("and opens");
        assert_eq!(back.filters, project.filters);
        assert_eq!(back.groups, project.groups);
        assert_eq!(back.macros, project.macros);

        // A plan from before definitions and macros were saved has none of
        // the keys.
        let mut value = serde_json::to_value(&project).expect("a plan serialises");
        if let Some(map) = value.as_object_mut() {
            map.remove("filters");
            map.remove("groups");
            map.remove("macros");
        }
        let older = from_bytes(&binary_of(&value)).expect("an older binary file still opens");
        assert!(older.filters.is_empty());
        assert!(older.groups.is_empty());
        assert!(older.macros.is_empty());
        assert_eq!(older.tasks.len(), project.tasks.len());
    }

    #[test]
    fn a_file_written_before_calendars_existed_still_opens() {
        // Every field the calendar library added is serde-defaulted, so a plan
        // saved by an older build has to load with the library empty and
        // nothing naming a calendar. This strips those keys back out of a
        // freshly written plan to stand in for such a file.
        const ADDED_SINCE: [&str; 4] = [
            "calendars",
            "calendar_exceptions",
            "ignore_resource_calendars",
            "no_working_time",
        ];

        let mut project = sample();
        let id = project.allocate_resource_id();
        project
            .resources
            .push(crate::model::Resource::new(id, "Ada"));

        let mut value = serde_json::to_value(&project).expect("a plan serialises");
        // The task-level `calendar` key is stripped by name below rather than
        // through this list, because `Project` has a `calendar` of its own that
        // has always been written and must survive.
        strip(&mut value, &ADDED_SINCE);
        if let Some(tasks) = value.get_mut("tasks").and_then(|t| t.as_array_mut()) {
            for task in tasks {
                if let Some(map) = task.as_object_mut() {
                    map.remove("calendar");
                }
            }
        }

        // The binary container is what a real `.aprj` is: MessagePack with the
        // field names kept. Re-encoding the stripped tree through it is as
        // close to a file from an older build as this can get without keeping
        // one in the repository.
        let packed = rmp_serde::to_vec_named(&value).expect("the stripped plan packs");
        let mut binary = Vec::new();
        binary.extend_from_slice(b"APRJ");
        binary.extend_from_slice(&2u16.to_le_bytes());
        binary.extend_from_slice(&0u16.to_le_bytes());
        binary.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        binary.extend_from_slice(&packed);
        let from_binary = from_bytes(&binary).expect("an older binary file still opens");
        assert!(from_binary.calendars.is_empty());
        assert!(from_binary.tasks.iter().all(|task| task.calendar.is_empty()));

        let legacy = serde_json::json!({
            "format": "alterion-open-project",
            "version": 1,
            "project": value,
        });
        let bytes = serde_json::to_vec(&legacy).expect("a container serialises");

        let back = from_bytes(&bytes).expect("an older file still opens");
        assert!(back.calendars.is_empty(), "the library starts empty");
        assert_eq!(back.calendar.name, project.calendar.name);
        assert!(back.tasks.iter().all(|task| task.calendar.is_empty()));
        assert!(
            back.tasks
                .iter()
                .all(|task| !task.ignore_resource_calendars)
        );
        assert!(
            back.resources
                .iter()
                .all(|r| r.calendar_exceptions.is_empty())
        );
    }

    /// Drop a set of keys from every object in a JSON tree.
    fn strip(value: &mut serde_json::Value, keys: &[&str]) {
        match value {
            serde_json::Value::Object(map) => {
                for key in keys {
                    map.remove(*key);
                }
                for entry in map.values_mut() {
                    strip(entry, keys);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    strip(item, keys);
                }
            }
            _ => {}
        }
    }
}

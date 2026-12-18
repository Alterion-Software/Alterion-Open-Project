//! Printing the views that are not a table under a timescale: the Network
//! Diagram, the Calendar and the reports. Each makes plain pages for the
//! document, drawn into the page body the way the resource sheet is.

use chrono::{Datelike, NaiveDate};
use pdf_writer::{Content, Name};
use serde_json::Value;

use super::{Layout, filled_rect, fit, ink, masthead, text, text_width};
use crate::earned_value::Period;
use crate::model::Project;
use crate::view::calendar::{CalendarOptions, CalendarRange, Chip, calendar_page};
use crate::view::network::{BoxKind, NetworkOptions, network_scene};
use crate::view::report::{ReportKind, build};

/// A view other than the chart, table and sheets, to print after them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ViewPrint {
    Network { descriptive: bool },
    Calendar,
    Report { kind: ReportKind, period: Period },
}

pub(super) fn pages(project: &Project, view: ViewPrint, layout: &Layout, show_critical: bool) -> Vec<Vec<u8>> {
    match view {
        ViewPrint::Network { descriptive } => network(project, descriptive, layout, show_critical),
        ViewPrint::Calendar => calendar(project, layout, show_critical),
        ViewPrint::Report { kind, period } => report(project, kind, period, layout),
    }
}

fn stroke(content: &mut Content, colour: (f32, f32, f32), width: f32) {
    content.set_stroke_rgb(colour.0, colour.1, colour.2);
    content.set_line_width(width);
}

/// The diagram at full size where it fits across the page, smaller where it
/// does not, and cut into as many pages down as its height needs.
fn network(project: &Project, descriptive: bool, layout: &Layout, show_critical: bool) -> Vec<Vec<u8>> {
    let scene = network_scene(project, NetworkOptions::default(), descriptive, show_critical, "%d/%m/%y");
    if scene.boxes.is_empty() {
        return Vec::new();
    }
    let head = 48.0;
    let room = (layout.height - head).max(40.0);
    let scale = (layout.width / scene.width.max(1.0)).min(1.0);
    let slice = room / scale;
    let count = ((scene.height / slice).ceil() as usize).max(1);
    let title = if descriptive { "Descriptive Network Diagram" } else { "Network Diagram" };
    (0..count)
        .map(|page| {
            let mut content = Content::new();
            let subtitle = format!("{title} (page {} of {count})", page + 1);
            let top = masthead(&mut content, layout, &project.name, &subtitle) - 10.0;
            let from = page as f32 * slice;
            let at = |x: f32, y: f32| (x * scale, top - (y - from) * scale);
            content.save_state();
            content.rect(0.0, top - room, layout.width, room);
            content.clip_nonzero();
            content.end_path();
            for line in &scene.links {
                let critical = scene.boxes.iter().any(|b| b.task == line.from && b.critical)
                    && scene.boxes.iter().any(|b| b.task == line.to && b.critical);
                stroke(&mut content, if critical { ink::CRITICAL } else { ink::SOFT }, 0.8);
                let mut points = line.route.points.iter().map(|&(x, y)| at(x, y));
                if let Some((x, y)) = points.next() {
                    content.move_to(x, y);
                    for (x, y) in points {
                        content.line_to(x, y);
                    }
                    content.stroke();
                }
                let (hx, hy) = at(line.route.head.0, line.route.head.1);
                filled_rect(&mut content, ink::SOFT, hx - 1.5, hy - 1.5, 3.0, 3.0);
                if !line.label.is_empty() {
                    let (lx, ly) = at(line.route.label_at.0, line.route.label_at.1);
                    text(&mut content, Name(b"F1"), 6.0 * scale.max(0.6), ink::SOFT, lx, ly, &line.label);
                }
            }
            let (w, h) = (scene.box_w * scale, scene.box_h * scale);
            let size = (7.0 * scale).max(4.0);
            for node in &scene.boxes {
                let (x, y) = at(node.x, node.y);
                if y < top - room - h || y > top + h {
                    continue;
                }
                filled_rect(&mut content, (1.0, 1.0, 1.0), x, y - h, w, h);
                let edge = if node.critical { ink::CRITICAL } else if node.kind == BoxKind::Summary { ink::SUMMARY } else { ink::BAR };
                stroke(&mut content, edge, if node.kind == BoxKind::Milestone { 1.6 } else { 0.9 });
                content.rect(x, y - h, w, h);
                content.stroke();
                let mut line_y = y - size - 2.0;
                text(&mut content, Name(b"F2"), size, ink::TEXT, x + 3.0, line_y, &fit(&node.title, size, w - 6.0));
                for (left, right) in &node.lines {
                    line_y -= size + 2.0;
                    if line_y < y - h + 1.0 {
                        break;
                    }
                    let half = if right.is_some() { w / 2.0 - 4.0 } else { w - 6.0 };
                    text(&mut content, Name(b"F1"), size, ink::SOFT, x + 3.0, line_y, &fit(left, size, half));
                    if let Some(right) = right {
                        text(&mut content, Name(b"F1"), size, ink::SOFT, x + w / 2.0, line_y, &fit(right, size, half));
                    }
                }
                if node.progress > 0 {
                    stroke(&mut content, ink::FAINT, 0.6);
                    content.move_to(x, y - h);
                    content.line_to(x + w, y);
                    if node.progress >= 100 {
                        content.move_to(x, y);
                        content.line_to(x + w, y - h);
                    }
                    content.stroke();
                }
            }
            content.restore_state();
            content.finish().to_vec()
        })
        .collect()
}

/// One page per month the plan runs through, each a grid of weeks with the
/// tasks of each day written in it, as Project prints its Calendar.
fn calendar(project: &Project, layout: &Layout, show_critical: bool) -> Vec<Vec<u8>> {
    let leaves: Vec<_> = project.tasks.iter().map(|t| (t.scheduled.start.date(), t.scheduled.finish.date())).collect();
    let (Some(first), Some(last)) = (leaves.iter().map(|l| l.0).min(), leaves.iter().map(|l| l.1).max()) else {
        return Vec::new();
    };
    let mut month = NaiveDate::from_ymd_opt(first.year(), first.month(), 1).unwrap_or(first);
    let mut out = Vec::new();
    while month <= last && out.len() < 120 {
        let options = CalendarOptions { range: CalendarRange::Month, anchor: Some(month), ..CalendarOptions::default() };
        let scene = calendar_page(project, &options, None, show_critical);
        let mut content = Content::new();
        let top = masthead(&mut content, layout, &project.name, &format!("Calendar: {}", scene.label)) - 8.0;
        let columns = 7.0;
        let cell_w = layout.width / columns;
        let weeks = scene.weeks.len().max(1) as f32;
        let head = 14.0;
        let cell_h = (top - head) / weeks;
        filled_rect(&mut content, ink::BAND, 0.0, top - head, layout.width, head);
        let names = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
        for column in 0..7 {
            let name = names[(column + scene.week_start as usize) % 7];
            text(&mut content, Name(b"F2"), 7.0, ink::SOFT, column as f32 * cell_w + 4.0, top - 10.0, name);
        }
        for (row, week) in scene.weeks.iter().enumerate() {
            for (column, day) in week.iter().enumerate() {
                let x = column as f32 * cell_w;
                let y = top - head - (row as f32 + 1.0) * cell_h;
                if !day.working {
                    filled_rect(&mut content, ink::BAND, x, y, cell_w, cell_h);
                }
                stroke(&mut content, ink::RULE, 0.5);
                content.rect(x, y, cell_w, cell_h);
                content.stroke();
                let colour = if day.outside { ink::FAINT } else { ink::TEXT };
                let number = day.date.day().to_string();
                text(&mut content, Name(b"F2"), 7.0, colour, x + cell_w - text_width(&number, 7.0) - 3.0, y + cell_h - 9.0, &number);
                let mut line_y = y + cell_h - 19.0;
                for chip in &day.chips {
                    if line_y < y + 3.0 {
                        break;
                    }
                    let fill = match chip.kind {
                        Chip::Critical => ink::CRITICAL,
                        Chip::Summary => ink::SUMMARY,
                        Chip::Milestone => ink::TEXT,
                        Chip::Plain => ink::BAR,
                    };
                    filled_rect(&mut content, fill, x + 2.0, line_y - 2.0, cell_w - 4.0, 9.0);
                    text(&mut content, Name(b"F1"), 6.0, (1.0, 1.0, 1.0), x + 4.0, line_y + 0.5, &fit(&chip.text, 6.0, cell_w - 8.0));
                    line_y -= 10.0;
                }
                if day.more > 0 && line_y >= y + 3.0 {
                    text(&mut content, Name(b"F1"), 6.0, ink::SOFT, x + 4.0, line_y + 0.5, &format!("{} more", day.more));
                }
            }
        }
        out.push(content.finish().to_vec());
        month = month.checked_add_months(chrono::Months::new(1)).unwrap_or(last + chrono::Duration::days(1));
    }
    out
}

/// A report printed as what it holds: its figures as label and value, and
/// each list as a table, in the order the report lays them out.
fn report(project: &Project, kind: ReportKind, period: Period, layout: &Layout) -> Vec<Vec<u8>> {
    let built = build(project, kind, period);
    let Ok(value) = serde_json::to_value(&built.data) else { return Vec::new() };
    let mut lines = Vec::new();
    flatten(&value, "", &mut lines);
    let mut pages = Vec::new();
    let mut content = Content::new();
    let title = format!("{} report", kind.label());
    let mut y = masthead(&mut content, layout, &project.name, &title) - 14.0;
    let row_h = 11.0;
    for line in lines {
        if y < row_h * 2.0 {
            pages.push(std::mem::replace(&mut content, Content::new()).finish().to_vec());
            y = masthead(&mut content, layout, &project.name, &format!("{title} (continued)")) - 14.0;
        }
        match line {
            Line::Heading(name) => {
                y -= 4.0;
                text(&mut content, Name(b"F2"), 9.0, ink::BRAND, 0.0, y - 8.0, &name);
                y -= row_h + 2.0;
            }
            Line::Pair(label, value) => {
                text(&mut content, Name(b"F1"), 7.5, ink::SOFT, 0.0, y - 8.0, &fit(&label, 7.5, 170.0));
                text(&mut content, Name(b"F1"), 7.5, ink::TEXT, 180.0, y - 8.0, &fit(&value, 7.5, layout.width - 180.0));
                y -= row_h;
            }
            Line::Row(cells, head) => {
                let width = layout.width / cells.len().max(1) as f32;
                if head {
                    filled_rect(&mut content, ink::BAND, 0.0, y - 12.0, layout.width, 13.0);
                }
                for (i, cell) in cells.iter().enumerate() {
                    let font = if head { Name(b"F2") } else { Name(b"F1") };
                    text(&mut content, font, 7.0, if head { ink::SOFT } else { ink::TEXT }, i as f32 * width + 3.0, y - 8.0, &fit(cell, 7.0, width - 6.0));
                }
                y -= row_h;
            }
        }
    }
    pages.push(content.finish().to_vec());
    pages
}

enum Line {
    Heading(String),
    Pair(String, String),
    Row(Vec<String>, bool),
}

/// A serialized field's name as a heading: `budget_cost` as "Budget cost".
fn label(key: &str) -> String {
    let spaced = key.replace('_', " ");
    let mut chars = spaced.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(if *b { "Yes" } else { "No" }.into()),
        Value::Number(n) => Some(match n.as_f64() {
            Some(f) if f.fract() != 0.0 => format!("{f:.2}"),
            _ => n.to_string(),
        }),
        Value::Null => Some(String::new()),
        _ => None,
    }
}

fn flatten(value: &Value, key: &str, out: &mut Vec<Line>) {
    match value {
        Value::Object(map) => {
            // An enum's one variant wraps the report's own fields.
            if map.len() == 1 && key.is_empty() {
                if let Some((_, inner)) = map.iter().next() {
                    return flatten(inner, "", out);
                }
            }
            if !key.is_empty() {
                out.push(Line::Heading(label(key)));
            }
            for (name, inner) in map {
                match scalar(inner) {
                    Some(text) => out.push(Line::Pair(label(name), text)),
                    None => flatten(inner, name, out),
                }
            }
        }
        Value::Array(items) => {
            let rows: Vec<&serde_json::Map<String, Value>> = items.iter().filter_map(Value::as_object).collect();
            if !key.is_empty() {
                out.push(Line::Heading(label(key)));
            }
            if rows.len() == items.len() && !rows.is_empty() {
                let columns: Vec<&String> = rows[0].keys().filter(|k| scalar(&rows[0][*k]).is_some()).take(8).collect();
                out.push(Line::Row(columns.iter().map(|c| label(c)).collect(), true));
                for row in rows.iter().take(500) {
                    out.push(Line::Row(columns.iter().map(|c| row.get(*c).and_then(scalar).unwrap_or_default()).collect(), false));
                }
            } else {
                for item in items.iter().take(500) {
                    match scalar(item) {
                        Some(text) => out.push(Line::Pair(String::new(), text)),
                        None => flatten(item, "", out),
                    }
                }
            }
        }
        other => {
            if let Some(text) = scalar(other) {
                out.push(Line::Pair(label(key), text));
            }
        }
    }
}

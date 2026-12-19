//! Paste Special, Copy Picture, and the Task tab's Paste and Clear menus.
//!
//! Owned by the editing work (Package 9 in `docs/MSP-PARITY.md`). The
//! ribbon takes both menus' rows from here, so Copy Picture and the rest of
//! Clear (formats, notes, hyperlinks, entire row) are added without the
//! ribbon changing.
//!
//! Paste Special pastes what was copied either as Project data (the tasks
//! themselves, which is what Paste does) or as text data from the system
//! clipboard, one task per line with tab-separated cells laid into the
//! table's columns from Task Name on, which is how text from a spreadsheet or
//! a document arrives in Project. Paste Link needs the embedding Windows
//! offers Project and nothing here has, so it is shown and not offered.

use gpui::{
    App, ClipboardEntry, ClipboardItem, ClipboardString, Context, Entity, FocusHandle, Image, ImageFormat, Window, div,
    prelude::*, px,
};

use aop_core::Field;

use crate::controls::{Button, Checkbox, MenuOption};
use crate::extra_dialogs::{frame, note, take_focus};
use crate::keymap::Action;
use crate::state::{AppState, ColumnKey, Edit};
use crate::workspace::{Shared, run_action};

/// The rows of the Task tab's Paste menu.
pub fn paste_menu() -> Vec<MenuOption> {
    vec![
        MenuOption::new("paste", "Paste", "paste"),
        MenuOption::new("paste", "Paste Special...", "special"),
        MenuOption::separator(),
        MenuOption::new("copy", "Copy Picture", "picture"),
    ]
}

/// Act on a row of the Paste menu.
pub fn pick_paste(state: &Entity<AppState>, value: &str, cx: &mut App) {
    match value {
        "special" => run_action(state, Action::PasteSpecial, cx),
        "picture" => copy_picture(state, cx),
        _ => run_action(state, Action::Paste, cx),
    }
}

/// The rows of the Task tab's Clear menu: Project's Clear rows, then the
/// clearing commands this menu always had.
pub fn clear_menu() -> Vec<MenuOption> {
    vec![
        MenuOption::new("clear", "Clear All", "all"),
        MenuOption::new("clear", "Clear Formatting", "formats"),
        MenuOption::new("clear", "Clear Contents", "contents"),
        MenuOption::new("notes", "Clear Notes", "notes"),
        MenuOption::new("unlink", "Clear Hyperlinks", "hyperlinks"),
        MenuOption::new("clear", "Clear Entire Row", "row"),
        MenuOption::separator(),
        MenuOption::new("unlink", "Clear links", "links"),
        MenuOption::new("percent", "Clear progress", "progress"),
        MenuOption::new("respect-links", "Clear constraint", "constraint"),
    ]
}

/// Act on a row of the Clear menu.
pub fn pick_clear(state: &Entity<AppState>, value: &str, cx: &mut App) {
    match value {
        "formats" => state.edit(cx, |s| s.clear_selected(Clear { formats: true, notes: false, hyperlinks: false })),
        "all" => state.edit(cx, |s| {
            if s.fill_field.is_some() {
                s.clear_contents();
            }
            s.clear_selected(Clear { formats: true, notes: true, hyperlinks: true });
        }),
        "contents" => state.edit(cx, |s| s.clear_contents()),
        "notes" => state.edit(cx, |s| s.clear_selected(Clear { formats: false, notes: true, hyperlinks: false })),
        "hyperlinks" => state.edit(cx, |s| s.clear_selected(Clear { formats: false, notes: false, hyperlinks: true })),
        "links" => run_action(state, Action::Unlink, cx),
        "progress" => state.edit(cx, |s| s.set_percent_complete(0)),
        "constraint" => state.edit(cx, |s| s.clear_constraints()),
        // Clearing a whole row in Project takes the task with it.
        _ => run_action(state, Action::Delete, cx),
    }
}

/// What a Clear command takes off the selected tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clear {
    pub formats: bool,
    pub notes: bool,
    pub hyperlinks: bool,
}

impl AppState {
    /// Clear Contents: blank the column last clicked, on every selected row.
    pub fn clear_contents(&mut self) {
        let Some(field) = self.fill_field else {
            self.note("Click a cell first so Clear Contents knows which column to clear.");
            return;
        };
        let rows: Vec<usize> = self.selection.clone();
        let day = aop_core::duration::DurationUnits::of(&self.project.options).minutes_per_day;
        self.checkpoint_unscripted();
        match aop_core::grouping::clear_contents(&mut self.project, field, &rows, day) {
            None => {
                self.roll_back();
                self.note(format!("{} cannot be cleared.", field.label()));
            }
            Some(0) => self.roll_back(),
            Some(n) => {
                self.dirty = true;
                self.reschedule();
                self.status = format!("Cleared {} on {n} task(s)", field.label());
            }
        }
    }

    /// Take formatting, notes or hyperlinks off every selected task, as one
    /// edit.
    pub fn clear_selected(&mut self, what: Clear) {
        let rows: Vec<usize> = self.selection.iter().copied().filter(|&r| r < self.project.tasks.len()).collect();
        let changes = |task: &aop_core::Task| {
            let formatted = !task.text_colour.is_empty()
                || !task.fill_colour.is_empty()
                || task.bold
                || task.italic
                || task.underline
                || !task.font_family.is_empty()
                || task.font_size_pt > 0.0;
            (what.formats && formatted) || (what.notes && !task.notes.is_empty()) || (what.hyperlinks && task.hyperlink.is_some())
        };
        if !rows.iter().any(|&r| changes(&self.project.tasks[r])) {
            return;
        }
        self.checkpoint_unscripted();
        for row in rows {
            let task = &mut self.project.tasks[row];
            if what.formats {
                task.text_colour.clear();
                task.fill_colour.clear();
                task.bold = false;
                task.italic = false;
                task.underline = false;
                task.font_family.clear();
                task.font_size_pt = 0.0;
            }
            if what.notes {
                task.notes.clear();
            }
            if what.hyperlinks {
                task.hyperlink = None;
            }
        }
        self.dirty = true;
        self.status = "Cleared".into();
    }

    /// Paste text as Project pastes text data: one task per line, inserted
    /// below the selection, each line's tab-separated cells laid into the
    /// table's columns from Task Name on. Name, Duration, Notes and Contact
    /// are taken; a cell under any other column is left out, and the status
    /// line says how many were. One edit, however many lines.
    pub fn paste_text(&mut self, text: &str) -> usize {
        let lines: Vec<Vec<&str>> = text
            .lines()
            .map(|line| line.trim_end_matches('\r'))
            .filter(|line| !line.trim().is_empty())
            .map(|line| line.split('\t').collect())
            .collect();
        if lines.is_empty() {
            return 0;
        }
        let first = self.columns.iter().position(|c| c.key == ColumnKey::Core(Field::Name)).unwrap_or(0);
        let fields: Vec<Option<Field>> = self.columns[first.min(self.columns.len())..].iter().map(|c| c.field()).collect();
        self.checkpoint_unscripted();
        let mut at = self.primary().map_or(self.project.tasks.len(), |row| (row + 1).min(self.project.tasks.len()));
        let start = at;
        let mut skipped = 0;
        for cells in &lines {
            let id = self.project.insert_task(at, "");
            let mode = self.new_tasks_mode;
            if let Some(task) = self.project.task_mut(id) {
                task.mode = mode;
            }
            for (cell, field) in cells.iter().zip(fields.iter().chain(std::iter::repeat(&None))) {
                let cell = cell.trim();
                match field {
                    Some(Field::Name) => self.project.tasks[at].name = cell.to_string(),
                    Some(Field::Notes) => self.project.tasks[at].notes = cell.to_string(),
                    Some(Field::Contact) => self.project.tasks[at].contact = cell.to_string(),
                    Some(Field::Duration) => match aop_core::parse_duration_with(cell, self.project.options.duration_entry_unit, self.project.duration_units()) {
                        Some((minutes, estimated)) => {
                            aop_core::assignment::set_duration(&mut self.project, at, minutes);
                            self.project.tasks[at].estimated = estimated;
                        }
                        None => skipped += 1,
                    },
                    _ if cell.is_empty() => {}
                    _ => skipped += 1,
                }
            }
            at += 1;
        }
        self.selection = (start..at).collect();
        self.reschedule();
        self.status = match skipped {
            0 => format!("Pasted {} line(s) as tasks", lines.len()),
            n => format!("Pasted {} line(s) as tasks; {n} cell(s) could not be pasted into their columns", lines.len()),
        };
        lines.len()
    }
}

// ------------------------------------------------------------ Copy Picture

/// The rows Copy Picture draws: the selected rows, or every visible row
/// when none is selected, which is Project's "Rows on screen".
fn picture_rows(s: &AppState) -> Vec<usize> {
    let visible = s.visible_rows();
    let picked: Vec<usize> = visible.iter().copied().filter(|r| s.selection.contains(r)).collect();
    if picked.is_empty() { visible } else { picked }
}

/// Escape text for an SVG document.
fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The table as a picture: its column titles and the chosen rows, drawn as
/// an SVG, the vector picture every program that takes a pasted image reads.
pub fn table_picture(s: &AppState) -> String {
    const ROW: f64 = 22.0;
    let rows = picture_rows(s);
    let columns: Vec<(String, f64)> = s
        .columns
        .iter()
        .filter(|c| c.key != ColumnKey::Core(Field::Indicators))
        .map(|c| (c.look(&s.project).title, c.width.max(30.0)))
        .collect();
    let width: f64 = 40.0 + columns.iter().map(|(_, w)| w).sum::<f64>();
    let height = ROW * (rows.len() + 1) as f64;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width:.0}\" height=\"{height:.0}\" font-family=\"sans-serif\" font-size=\"11\">\
         <rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/><rect width=\"100%\" height=\"{ROW}\" fill=\"#eef1f5\"/>"
    );
    let mut x = 40.0;
    for (title, w) in &columns {
        svg += &format!("<text x=\"{:.0}\" y=\"15\" font-weight=\"bold\">{}</text>", x + 4.0, xml(title));
        x += w;
    }
    let specs: Vec<_> = s.columns.iter().filter(|c| c.key != ColumnKey::Core(Field::Indicators)).collect();
    for (line, &row) in rows.iter().enumerate() {
        let y = ROW * (line + 1) as f64;
        svg += &format!(
            "<line x1=\"0\" y1=\"{y:.0}\" x2=\"{width:.0}\" y2=\"{y:.0}\" stroke=\"#d5dae1\"/><text x=\"6\" y=\"{:.0}\">{}</text>",
            y + 15.0,
            row + 1
        );
        let mut x = 40.0;
        for spec in &specs {
            let mut text = crate::taskfields::column_text(s, spec, row);
            if spec.key == ColumnKey::Core(Field::Name) {
                let indent = s.project.tasks[row].outline_level as usize;
                text = format!("{}{}", "  ".repeat(indent), text);
            }
            let bold = if s.project.is_summary(row) { " font-weight=\"bold\"" } else { "" };
            svg += &format!("<text x=\"{:.0}\" y=\"{:.0}\"{bold} xml:space=\"preserve\">{}</text>", x + 4.0, y + 15.0, xml(&text));
            x += spec.width.max(30.0);
        }
    }
    svg + "</svg>"
}

/// The same rows as tab-separated text, for programs that take text only.
fn table_text(s: &AppState) -> String {
    let specs: Vec<_> = s.columns.iter().filter(|c| c.key != ColumnKey::Core(Field::Indicators)).collect();
    let mut out: Vec<String> = vec![specs.iter().map(|c| c.look(&s.project).title).collect::<Vec<_>>().join("\t")];
    for row in picture_rows(s) {
        out.push(specs.iter().map(|spec| crate::taskfields::column_text(s, spec, row)).collect::<Vec<_>>().join("\t"));
    }
    out.join("\n")
}

/// Project's Copy Picture: the table's selected rows (or all of them on
/// screen) put on the clipboard as a picture, with the same rows as text
/// beside it for programs that cannot take a picture.
pub fn copy_picture(state: &Entity<AppState>, cx: &mut App) {
    let (svg, text, count) = {
        let s = state.read(cx);
        (table_picture(s), table_text(s), picture_rows(s).len())
    };
    let image = Image::from_bytes(ImageFormat::Svg, svg.into_bytes());
    cx.write_to_clipboard(ClipboardItem {
        entries: vec![ClipboardEntry::Image(image), ClipboardEntry::String(ClipboardString::new(text))],
    });
    state.edit(cx, |s| s.status = format!("Copied a picture of {count} row(s)"));
}

// ------------------------------------------------------------ Paste Special

/// Paste Special: paste, or paste link, as Project data or as text data.
pub struct PasteSpecialDialog {
    shared: Shared,
    focus: FocusHandle,
    as_text: bool,
    problem: Option<String>,
}

impl PasteSpecialDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        Self { shared: shared.clone(), focus, as_text: false, problem: None }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if !self.as_text {
            self.shared.state.edit(cx, |s| s.dialog = None);
            run_action(&self.shared.state, Action::Paste, cx);
            return;
        }
        // The browser hands the clipboard over asynchronously.
        #[cfg(target_family = "wasm")]
        {
            let read = cx.read_from_clipboard_async();
            cx.spawn(async move |this, cx| {
                let text = read.await.ok().flatten().and_then(|item| item.text()).unwrap_or_default();
                let _ = this.update(cx, |this, cx| this.paste_text(text, cx));
            })
            .detach();
            return;
        }
        #[cfg_attr(target_family = "wasm", allow(unreachable_code))]
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        self.paste_text(text, cx);
    }

    fn paste_text(&mut self, text: String, cx: &mut Context<Self>) {
        let pasted = self.shared.state.edit(cx, |s| s.paste_text(&text));
        if pasted == 0 {
            self.problem = Some("The clipboard holds no text to paste.".into());
            cx.notify();
            return;
        }
        self.shared.state.edit(cx, |s| s.dialog = None);
    }
}

impl Render for PasteSpecialDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity().downgrade();
        let choice = |id: &'static str, label: &'static str, text: bool| {
            let target = this.clone();
            Checkbox::new(id, self.as_text == text).label(label).on_toggle(move |_, _, cx| {
                let _ = target.update(cx, |t, cx| {
                    t.as_text = text;
                    t.problem = None;
                    cx.notify();
                });
            })
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(Checkbox::new("ps-paste", true).label("Paste"))
            .child(div().opacity(0.45).child(Checkbox::new("ps-link", false).label("Paste Link")))
            .child(note("Paste Link needs object linking, which this build does not have.", false, cx))
            .child(div().mt(px(6.0)).child("As:"))
            .child(choice("ps-project", "Project Data", false))
            .child(choice("ps-text", "Text Data", true))
            .child(note(
                if self.as_text {
                    "Each line of text becomes a task below the selection; tab-separated cells fill the columns from Task Name on."
                } else {
                    "The tasks last copied or cut are pasted, with their fields and links."
                },
                false,
                cx,
            ))
            .children(self.problem.clone().map(|p| note(p, true, cx)));
        let closing = state.clone();
        let foot = vec![
            Button::new("ps-ok", "OK").primary().on_click(cx.listener(|t, _, _, cx| t.paste(cx))).into_any_element(),
            Button::new("ps-cancel", "Cancel").on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None)).into_any_element(),
        ];
        frame("Paste Special", 440.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn duration_of(state: &AppState, row: usize) -> String {
        aop_core::format_duration(state.project.tasks[row].duration_minutes)
    }

    #[test]
    fn text_lines_become_tasks_in_one_edit() {
        let mut state = AppState::new();
        state.append_task("First");
        state.select(0);
        state.write_unscripted();
        let pasted = state.paste_text("Survey\t3d\nDig\t2d\n\n");
        state.write_unscripted();
        assert_eq!(pasted, 2);
        assert_eq!(state.project.tasks[1].name, "Survey");
        assert_eq!(duration_of(&state, 1), "3 days");
        assert_eq!(state.project.tasks[2].name, "Dig");
        state.undo();
        assert_eq!(state.project.tasks.len(), 1, "one Undo takes the whole paste back");
    }

    #[test]
    fn clear_takes_off_only_what_it_names() {
        let mut state = AppState::new();
        state.append_task("Design");
        state.select(0);
        state.project.tasks[0].bold = true;
        state.project.tasks[0].notes = "keep".into();
        state.clear_selected(Clear { formats: true, notes: false, hyperlinks: false });
        assert!(!state.project.tasks[0].bold);
        assert_eq!(state.project.tasks[0].notes, "keep");
        state.clear_selected(Clear { formats: false, notes: true, hyperlinks: true });
        assert!(state.project.tasks[0].notes.is_empty());
    }

    #[test]
    fn a_picture_of_the_table_is_an_svg_of_its_rows() {
        let mut state = AppState::new();
        state.append_task("A <b> & c");
        let svg = table_picture(&state);
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("Task Name"));
        assert!(svg.contains("A &lt;b&gt; &amp; c"));
        assert!(table_text(&state).lines().count() == 2);
    }
}

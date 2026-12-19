//! Task > Insert > Import Outlook Tasks: pick a file Outlook writes (an
//! iCalendar `.ics`, a vCalendar `.vcs`, or Outlook's CSV export of a task
//! folder) and its tasks are added to the end of the plan
//! (`aop_core::outlook`).

use std::path::PathBuf;

use gpui::{Context, Entity, FocusHandle, Subscription, Window, div, prelude::*, px};

use crate::backstage::{Browse, BrowserEvent, FileBrowser};
use crate::controls::Button;
use crate::extra_dialogs::{frame, note, take_focus};
use crate::state::{AppState, Edit};
use crate::workspace::Shared;

impl AppState {
    /// Add the tasks in an Outlook export to the end of the plan.
    pub fn import_outlook_tasks(&mut self, path: &std::path::Path) -> Result<usize, String> {
        let bytes = alterion_fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let text = String::from_utf8_lossy(&bytes);
        let tasks = aop_core::outlook::parse(&text);
        if tasks.is_empty() {
            return Err("No tasks were found in that file.".to_string());
        }
        self.checkpoint_unscripted();
        let added = aop_core::outlook::add_tasks(&mut self.project, &tasks);
        self.dirty = true;
        self.reschedule();
        self.status = format!("Imported {added} Outlook task{}", if added == 1 { "" } else { "s" });
        Ok(added)
    }
}

pub struct OutlookDialog {
    shared: Shared,
    focus: FocusHandle,
    picked: Option<PathBuf>,
    trouble: Option<String>,
    browser: Entity<FileBrowser>,
    _picked: Subscription,
}

impl OutlookDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let accept = Some(vec!["ics".to_string(), "vcs".to_string(), "csv".to_string()]);
        let browser = cx.new(|cx| FileBrowser::new(shared, Browse::Pick, accept, window, cx));
        let picked = cx.subscribe(&browser, |this: &mut Self, _, event: &BrowserEvent, cx| {
            let BrowserEvent::Picked(path) = event;
            this.picked = Some(path.clone());
            this.trouble = None;
            cx.notify();
        });
        Self { shared: shared.clone(), focus, picked: None, trouble: None, browser, _picked: picked }
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.picked.clone() else {
            self.trouble = Some("Pick a file first.".to_string());
            cx.notify();
            return;
        };
        match self.shared.state.edit(cx, |s| s.import_outlook_tasks(&path)) {
            Ok(_) => self.shared.state.edit(cx, |s| s.dialog = None),
            Err(trouble) => {
                self.trouble = Some(trouble);
                cx.notify();
            }
        }
    }
}

impl Render for OutlookDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state: Entity<AppState> = self.shared.state.clone();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(note(
                "Export the task folder from Outlook (File > Open & Export > Import/Export > Export to a file, \
                 Comma Separated Values), or save tasks as an iCalendar file, then pick it here. Each task is \
                 added at the end of the plan with its dates, notes and progress.",
                false,
                cx,
            ))
            .child(div().h(px(300.0)).child(self.browser.clone()))
            .children(self.picked.as_ref().map(|p| note(format!("Picked: {}", p.display()), false, cx)))
            .children(self.trouble.clone().map(|t| note(t, true, cx)));
        let foot = vec![
            Button::new("outlook-cancel", "Cancel")
                .on_click(cx.listener(|this, _, _, cx| this.shared.state.edit(cx, |s| s.dialog = None)))
                .into_any_element(),
            Button::new("outlook-import", "Import")
                .primary()
                .disabled(self.picked.is_none())
                .on_click(cx.listener(|this, _, _, cx| this.import(cx)))
                .into_any_element(),
        ];
        frame("Import Outlook Tasks", 620.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outlook_export_adds_its_tasks_and_undoes_in_one_step() {
        let dir = std::env::temp_dir().join(format!("aop-outlook-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("tasks.csv");
        std::fs::write(&path, "Subject,Due Date\r\nCall supplier,3/6/2026\r\nBook crane,\r\n").unwrap();
        let mut state = AppState::new();
        let before = state.project.tasks.len();
        assert_eq!(state.import_outlook_tasks(&path), Ok(2));
        assert_eq!(state.project.tasks.len(), before + 2);
        assert!(state.dirty);
        state.undo();
        assert_eq!(state.project.tasks.len(), before, "one undo takes the import back");
        std::fs::write(&path, "Nothing,Here\r\n").unwrap();
        assert!(state.import_outlook_tasks(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

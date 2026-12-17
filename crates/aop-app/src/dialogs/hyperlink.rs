//! Insert Hyperlink, on a task or a resource, and following one.
//!
//! Owned by the editing work (Package 9 in `docs/MSP-PARITY.md`). Project's
//! dialog has the text to display, the address (a web page or a file) and a
//! place inside it; Remove Link takes the link off. The link is a field of the
//! plan, so setting it is an edit that Undo takes back and the log records.

use gpui::{Context, Entity, FocusHandle, Window, div, prelude::*};

use aop_core::parity::Hyperlink;

use crate::controls::{Button, TextInput};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::state::{AppState, Edit, ViewKind};
use crate::workspace::Shared;

/// Whether the hyperlink commands work on the selected resource rather than
/// the selected tasks: they do in the views that list resources.
fn on_resources(s: &AppState) -> bool {
    matches!(s.view, ViewKind::ResourceSheet | ViewKind::ResourceUsage | ViewKind::ResourceForm) && s.selected_resource.is_some()
}

impl AppState {
    /// The link the dialog opens on: the selected resource's, or the first
    /// selected task's.
    pub fn selected_hyperlink(&self) -> Option<Hyperlink> {
        if on_resources(self) {
            return self.selected_resource.and_then(|i| self.project.resources.get(i)).and_then(|r| r.hyperlink.clone());
        }
        self.primary().and_then(|row| self.project.tasks.get(row)).and_then(|t| t.hyperlink.clone())
    }

    /// Set or remove the hyperlink on the selection: every selected task, or
    /// the selected resource. An empty address removes it, as clearing the
    /// Address box does in Project.
    pub fn set_hyperlink(&mut self, link: Option<Hyperlink>) {
        let link = link.filter(|l| !l.address.trim().is_empty());
        let said = if link.is_some() { "Hyperlink set" } else { "Hyperlink removed" };
        if on_resources(self) {
            let Some(index) = self.selected_resource.filter(|&i| i < self.project.resources.len()) else {
                return;
            };
            if self.project.resources[index].hyperlink == link {
                return;
            }
            self.checkpoint_unscripted();
            self.project.resources[index].hyperlink = link;
        } else {
            let rows: Vec<usize> = self.selection.iter().copied().filter(|&r| r < self.project.tasks.len()).collect();
            if rows.iter().all(|&r| self.project.tasks[r].hyperlink == link) {
                return;
            }
            self.checkpoint_unscripted();
            for row in rows {
                self.project.tasks[row].hyperlink = link.clone();
            }
        }
        self.dirty = true;
        self.status = said.into();
    }

    /// Open a hyperlink with whatever the desktop opens such an address
    /// with: a web page in the browser, a file in its program. A place inside
    /// a web page is its fragment.
    pub fn follow_hyperlink(&mut self, link: &Hyperlink) {
        let address = link.address.trim();
        if address.is_empty() {
            return;
        }
        let target = match link.sub_address.trim() {
            "" => address.to_string(),
            place if address.contains("://") => format!("{address}#{place}"),
            _ => address.to_string(),
        };
        self.status = match crate::cloud::oauth::open_in_browser(&target) {
            Ok(()) => format!("Opened {target}"),
            Err(_) => format!("Could not open {target}"),
        };
    }
}

/// Insert Hyperlink.
pub struct HyperlinkDialog {
    shared: Shared,
    focus: FocusHandle,
    text: Entity<TextInput>,
    address: Entity<TextInput>,
    sub_address: Entity<TextInput>,
    had_link: bool,
}

fn input(text: String, placeholder: &'static str, cx: &mut Context<HyperlinkDialog>) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut input = TextInput::new(placeholder, cx);
        input.set_text(text, cx);
        input
    })
}

impl HyperlinkDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let link = shared.state.read(cx).selected_hyperlink();
        let had_link = link.is_some();
        let link = link.unwrap_or_default();
        Self {
            shared: shared.clone(),
            focus,
            text: input(link.text, "The text shown in the Hyperlink column", cx),
            address: input(link.address, "https://... or a file path", cx),
            sub_address: input(link.sub_address, "A bookmark or place in the target", cx),
            had_link,
        }
    }

    fn typed(&self, cx: &Context<Self>) -> Hyperlink {
        Hyperlink {
            text: self.text.read(cx).text().trim().to_string(),
            address: self.address.read(cx).text().trim().to_string(),
            sub_address: self.sub_address.read(cx).text().trim().to_string(),
        }
    }
}

impl Render for HyperlinkDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let (nothing, target) = {
            let s = state.read(cx);
            let resources = on_resources(s);
            (
                !resources && s.selection.is_empty(),
                if resources { "the selected resource" } else { "the selected tasks" },
            )
        };
        let body = div()
            .child(labelled("Text to display:", 120.0, self.text.clone(), cx))
            .child(labelled("Address:", 120.0, self.address.clone(), cx))
            .child(labelled("Sub-address:", 120.0, self.sub_address.clone(), cx))
            .child(note(
                if nothing { "Select a task first.".to_string() } else { format!("The link is set on {target}.") },
                nothing,
                cx,
            ));
        let (removing, closing) = (state.clone(), state.clone());
        let mut foot = Vec::new();
        if self.had_link {
            foot.push(
                Button::new("link-remove", "Remove Link")
                    .on_click(move |_, _, cx| {
                        removing.edit(cx, |s| {
                            s.set_hyperlink(None);
                            s.dialog = None;
                        })
                    })
                    .into_any_element(),
            );
        }
        foot.push(
            Button::new("link-ok", "OK")
                .primary()
                .disabled(nothing)
                .on_click(cx.listener(|t, _, _, cx| {
                    let link = t.typed(cx);
                    t.shared.state.edit(cx, |s| {
                        s.set_hyperlink(Some(link));
                        s.dialog = None;
                    });
                }))
                .into_any_element(),
        );
        foot.push(
            Button::new("link-cancel", "Cancel").on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None)).into_any_element(),
        );
        frame("Insert Hyperlink", 500.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_set_on_every_selected_task_undone_and_removed() {
        let mut state = AppState::new();
        state.append_task("Design");
        state.append_task("Build");
        state.selection = vec![0, 1];
        state.write_unscripted();
        let link = Hyperlink { text: "Spec".into(), address: "https://example.com/spec".into(), sub_address: String::new() };
        state.set_hyperlink(Some(link.clone()));
        state.write_unscripted();
        assert!(state.project.tasks.iter().all(|t| t.hyperlink.as_ref() == Some(&link)));
        assert_eq!(aop_core::Field::Hyperlink.value(&state.project, 0, "%Y"), "Spec");
        state.undo();
        assert!(state.project.tasks.iter().all(|t| t.hyperlink.is_none()));
        state.redo();
        state.set_hyperlink(Some(Hyperlink { address: "  ".into(), ..link }));
        assert!(state.project.tasks.iter().all(|t| t.hyperlink.is_none()), "an empty address removes it");
    }
}

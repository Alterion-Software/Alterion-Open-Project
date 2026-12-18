//! View > Macros > View Macros: Project's Macros dialog. Lists the plan's
//! macros; runs, edits, renames and deletes them. Editing is of the script
//! text itself, since a macro here is a script in this application's own
//! command language rather than VBA.

use gpui::{Context, Entity, FocusHandle, Window, div, prelude::*, px};

use crate::controls::{Button, TextInput};
use crate::extra_dialogs::{frame, note, take_focus};
use crate::state::{AppState, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

pub struct MacrosDialog {
    shared: Shared,
    focus: FocusHandle,
    /// The macro picked in the list, by its place in the plan's list.
    picked: Option<usize>,
    /// The script being edited, when Edit has been pressed.
    editing: Option<(usize, Entity<TextInput>)>,
}

impl MacrosDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let picked = (!shared.state.read(cx).project.macros.is_empty()).then_some(0);
        Self { shared: shared.clone(), focus, picked, editing: None }
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.picked else { return };
        self.shared.state.edit(cx, |s| {
            s.dialog = None;
            s.run_macro(index);
        });
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.picked else { return };
        self.shared.state.edit(cx, |s| s.delete_macro(index));
        let left = self.shared.state.read(cx).project.macros.len();
        self.picked = (left > 0).then(|| index.min(left - 1));
        self.editing = None;
        cx.notify();
    }

    fn edit(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.picked else { return };
        let Some(text) = self.shared.state.read(cx).project.macros.get(index).cloned() else { return };
        let input = cx.new(|cx| {
            let mut input = TextInput::multi_line("", cx);
            input.set_text(text, cx);
            input
        });
        self.editing = Some((index, input));
        cx.notify();
    }

    fn save_edit(&mut self, cx: &mut Context<Self>) {
        let Some((index, input)) = self.editing.take() else { return };
        let text = input.read(cx).text().to_string();
        self.shared.state.edit(cx, |s| s.replace_macro(index, text));
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.shared.state.edit(cx, |s| s.dialog = None);
    }
}

impl Render for MacrosDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state: Entity<AppState> = self.shared.state.clone();
        let c = *cx.colours();
        let names = state.read(cx).macro_names();
        let mut body = div().flex().flex_col().gap(px(4.0));
        if let Some((_, input)) = &self.editing {
            body = body
                .child(note("Edit the script, then Save. The first lines are its header: name and description.", false, cx))
                .child(div().h(px(260.0)).border_1().border_color(c.line).child(input.clone()));
        } else if names.is_empty() {
            body = body.child(note("This plan has no macros. Record one from View > Macros > Record New Macro.", false, cx));
        } else {
            let mut list = div().flex().flex_col().border_1().border_color(c.line).max_h(px(260.0));
            for (index, name) in names.iter().enumerate() {
                let on = self.picked == Some(index);
                let this = cx.entity().downgrade();
                list = list.child(
                    div()
                        .id(("macro-row", index))
                        .px(px(8.0))
                        .py(px(4.0))
                        .cursor_pointer()
                        .when(on, |row| row.bg(c.selection))
                        .hover(move |row| row.bg(c.hover))
                        .on_click(move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.picked = Some(index);
                                cx.notify();
                            });
                        })
                        .child(name.clone()),
                );
            }
            body = body.child(list);
        }
        let picked = self.picked.is_some();
        let mut foot = Vec::new();
        if self.editing.is_some() {
            foot.push(
                Button::new("macro-cancel-edit", "Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.editing = None;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            foot.push(
                Button::new("macro-save", "Save")
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| this.save_edit(cx)))
                    .into_any_element(),
            );
        } else {
            foot.push(
                Button::new("macro-delete", "Delete")
                    .disabled(!picked)
                    .on_click(cx.listener(|this, _, _, cx| this.delete(cx)))
                    .into_any_element(),
            );
            foot.push(
                Button::new("macro-edit", "Edit")
                    .disabled(!picked)
                    .on_click(cx.listener(|this, _, _, cx| this.edit(cx)))
                    .into_any_element(),
            );
            foot.push(
                Button::new("macro-close", "Close").on_click(cx.listener(|this, _, _, cx| this.close(cx))).into_any_element(),
            );
            foot.push(
                Button::new("macro-run", "Run")
                    .primary()
                    .disabled(!picked)
                    .on_click(cx.listener(|this, _, _, cx| this.run(cx)))
                    .into_any_element(),
            );
        }
        frame("Macros", 520.0, &self.focus, body, foot, &state, cx)
    }
}

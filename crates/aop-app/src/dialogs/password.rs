//! A password on the plan's file: the box a protected `.aprj` asks for
//! before it opens, and File > Info > Protect with Password, which sets,
//! changes or removes the one it is saved under (`aop_core::persist::protect`).

use std::path::PathBuf;

use gpui::{Context, Entity, FocusHandle, Window, div, prelude::*};

use crate::controls::{Button, TextInput};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::state::{AppState, Edit};
use crate::workspace::Shared;

/// The shortest password the Protect box takes. Not a strength meter, only
/// a floor under a password that would fall to the first guesses.
pub const SHORTEST: usize = 8;

impl AppState {
    /// Set or remove the password the plan is saved under. Saved at once
    /// when the plan has a file, so the file on disk matches what was asked.
    pub fn set_file_password(&mut self, password: Option<String>) {
        self.file_password = password.filter(|p| !p.is_empty());
        self.status = match self.file_password {
            Some(_) => "The plan will be saved with a password".into(),
            None => "The plan's password is removed".into(),
        };
        if let Some(path) = self.file_path.clone().filter(|p| aop_core::persist::with_extension(p) == *p) {
            self.save_to(path);
        } else {
            self.dirty = true;
        }
        // A snapshot written before the password was set holds the plan in
        // the clear: it goes.
        if self.file_password.is_some() {
            crate::recovery::discard();
        }
    }
}

fn masked<T: 'static>(placeholder: &'static str, cx: &mut Context<T>) -> Entity<TextInput> {
    cx.new(|cx| TextInput::password(placeholder, cx))
}

/// The box a protected file asks for.
pub struct OpenPasswordDialog {
    shared: Shared,
    focus: FocusHandle,
    path: PathBuf,
    wrong: bool,
    /// Open as an untitled copy (New from existing project).
    copy: bool,
    password: Entity<TextInput>,
}

impl OpenPasswordDialog {
    pub fn new(shared: &Shared, path: PathBuf, wrong: bool, copy: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        Self { shared: shared.clone(), focus, path, wrong, copy, password: masked("Password", cx) }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let password = self.password.read(cx).text().to_string();
        let path = self.path.clone();
        let copy = self.copy;
        self.shared.state.edit(cx, |s| {
            s.dialog = None;
            if copy {
                s.new_from_existing_with(path, Some(password));
            } else {
                s.open_path_with(path, Some(password));
            }
        });
    }
}

impl Render for OpenPasswordDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state: Entity<AppState> = self.shared.state.clone();
        let name = self.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let body = div()
            .child(note(format!("{name} is protected. Type its password to open it."), false, cx))
            .child(labelled("Password:", 100.0, self.password.clone(), cx))
            .children(self.wrong.then(|| {
                note("That password does not open this file, or the file has been changed since it was saved.", true, cx)
            }));
        let foot = vec![
            Button::new("password-cancel", "Cancel")
                .on_click(cx.listener(|this, _, _, cx| this.shared.state.edit(cx, |s| s.dialog = None)))
                .into_any_element(),
            Button::new("password-open", "Open")
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.open(cx)))
                .into_any_element(),
        ];
        frame("Password", 420.0, &self.focus, body, foot, &state, cx)
    }
}

/// File > Info > Protect with Password.
pub struct ProtectDialog {
    shared: Shared,
    focus: FocusHandle,
    password: Entity<TextInput>,
    again: Entity<TextInput>,
    trouble: Option<String>,
}

impl ProtectDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        Self {
            shared: shared.clone(),
            focus,
            password: masked("New password", cx),
            again: masked("The same again", cx),
            trouble: None,
        }
    }

    fn set(&mut self, cx: &mut Context<Self>) {
        let password = self.password.read(cx).text().to_string();
        let again = self.again.read(cx).text().to_string();
        self.trouble = if password.chars().count() < SHORTEST {
            Some(format!("Use at least {SHORTEST} characters."))
        } else if password != again {
            Some("The two passwords differ.".into())
        } else {
            None
        };
        if self.trouble.is_some() {
            cx.notify();
            return;
        }
        self.shared.state.edit(cx, |s| {
            s.dialog = None;
            s.set_file_password(Some(password));
        });
    }
}

impl Render for ProtectDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state: Entity<AppState> = self.shared.state.clone();
        let protected = state.read(cx).file_password.is_some();
        let body = div()
            .child(note(
                "The plan is encrypted with this password each time it is saved, and does not open without it. \
                 There is no way to recover a forgotten password: keep it somewhere safe.",
                false,
                cx,
            ))
            .child(labelled("Password:", 120.0, self.password.clone(), cx))
            .child(labelled("Confirm:", 120.0, self.again.clone(), cx))
            .children(self.trouble.clone().map(|t| note(t, true, cx)));
        let mut foot = Vec::new();
        if protected {
            foot.push(
                Button::new("protect-remove", "Remove Password")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shared.state.edit(cx, |s| {
                            s.dialog = None;
                            s.set_file_password(None);
                        })
                    }))
                    .into_any_element(),
            );
        }
        foot.push(
            Button::new("protect-cancel", "Cancel")
                .on_click(cx.listener(|this, _, _, cx| this.shared.state.edit(cx, |s| s.dialog = None)))
                .into_any_element(),
        );
        foot.push(
            Button::new("protect-set", if protected { "Change" } else { "Protect" })
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.set(cx)))
                .into_any_element(),
        );
        frame("Protect with Password", 460.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_protected_plan_saves_encrypted_and_asks_for_its_password() {
        let dir = std::env::temp_dir().join(format!("aop-protect-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("bid.aprj");
        let mut state = AppState::new();
        state.append_task("Confidential");
        state.save_to(path.clone());
        state.set_file_password(Some("long enough".into()));
        let bytes = std::fs::read(&path).unwrap();
        assert!(aop_core::persist::is_protected(&bytes), "saved again under the password");

        let mut other = AppState::new();
        other.open_path(path.clone());
        assert!(matches!(&other.dialog, Some(crate::state::Dialog::FilePassword { wrong: false, .. })));
        other.open_path_with(path.clone(), Some("guess".into()));
        assert!(matches!(&other.dialog, Some(crate::state::Dialog::FilePassword { wrong: true, .. })));
        other.dialog = None;
        other.open_path_with(path.clone(), Some("long enough".into()));
        assert!(other.project.tasks.iter().any(|t| t.name == "Confidential"));
        // The next save keeps the protection.
        other.save_to(path.clone());
        assert!(aop_core::persist::is_protected(&std::fs::read(&path).unwrap()));
        other.set_file_password(None);
        assert!(!aop_core::persist::is_protected(&std::fs::read(&path).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_from_a_protected_plan_is_an_untitled_copy_after_the_password() {
        let dir = std::env::temp_dir().join(format!("aop-protect-copy-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("bid.aprj");
        let mut source = AppState::new();
        source.append_task("Confidential");
        source.project.name = "Bid".into();
        source.save_to(path.clone());
        source.set_file_password(Some("long enough".into()));

        let mut state = AppState::new();
        state.new_from_existing(path.clone());
        assert!(matches!(&state.dialog, Some(crate::state::Dialog::FilePassword { copy: true, .. })));
        state.new_from_existing_with(path.clone(), Some("guess".into()));
        assert!(matches!(&state.dialog, Some(crate::state::Dialog::FilePassword { wrong: true, copy: true, .. })));
        state.new_from_existing_with(path.clone(), Some("long enough".into()));
        assert_eq!(state.file_path, None, "an untitled copy");
        assert_eq!(state.file_password, None, "the copy is not protected until asked");
        assert_eq!(state.project.name, "Bid (copy)");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

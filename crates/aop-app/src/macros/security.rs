//! Macro security: which macros may run.
//!
//! Owned by the window and help work (Package 12 in `docs/MSP-PARITY.md`).
//!
//! Project's Trust Center offers four settings: disable every macro without
//! saying so, disable them with a notification, disable all but signed
//! ones, and enable all. Macros here are scripts in this application's own
//! language and are never signed, so the third setting has nothing to tell
//! apart and is not offered. The default is Project's: disabled with a
//! notification, which asks once per plan and remembers the answer the way
//! Project's Trusted Documents do. A plan that has never been saved was made
//! in this copy of the application, so its macros were recorded here and
//! need no asking.
//!
//! The setting and the trusted plans are the machine's, not the plan's, so
//! they live in their own file beside the settings file rather than in the
//! plan, where a plan could vouch for itself.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use gpui::{Context, Entity, FocusHandle, KeyDownEvent, Window, div, prelude::*, px};

use crate::controls::{Button, Checkbox};
use crate::extra_dialogs::{frame, note, take_focus};
use crate::state::{AppState, Edit};
use crate::workspace::Shared;

/// The Trust Center's macro settings, less the one about signatures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MacroLevel {
    /// Disable all macros without notification.
    DisableSilently,
    /// Disable all macros with notification: ask before a plan's macros run.
    #[default]
    Ask,
    /// Enable all macros.
    EnableAll,
}

impl MacroLevel {
    pub const ALL: [MacroLevel; 3] = [MacroLevel::DisableSilently, MacroLevel::Ask, MacroLevel::EnableAll];

    pub fn label(self) -> &'static str {
        match self {
            MacroLevel::DisableSilently => "Disable all macros without notification",
            MacroLevel::Ask => "Disable all macros with notification",
            MacroLevel::EnableAll => "Enable all macros (not recommended)",
        }
    }

    fn key(self) -> &'static str {
        match self {
            MacroLevel::DisableSilently => "disable",
            MacroLevel::Ask => "ask",
            MacroLevel::EnableAll => "enable",
        }
    }
}

/// What the machine has decided about macros.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Trust {
    level: MacroLevel,
    /// Plans whose macros were enabled when asked.
    trusted: Vec<PathBuf>,
    /// The script of a macro that asked and is waiting on the answer.
    pending: Option<String>,
}

impl Trust {
    fn to_text(&self) -> String {
        let mut text = String::from(
            "# Alterion Open Project macro security\n\
             # level: disable, ask or enable. Each trusted line is a plan whose macros may run.\n",
        );
        text.push_str(&format!("level = {}\n", self.level.key()));
        for path in &self.trusted {
            text.push_str(&format!("trusted = {}\n", path.display()));
        }
        text
    }

    fn from_text(text: &str) -> Self {
        let mut trust = Trust::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key.trim() {
                "level" => {
                    if let Some(level) = MacroLevel::ALL.into_iter().find(|level| level.key() == value) {
                        trust.level = level;
                    }
                }
                "trusted" if !value.is_empty() => trust.trusted.push(PathBuf::from(value)),
                _ => {}
            }
        }
        trust
    }
}

/// Whether a plan's macros may run now, decided from the setting and from
/// whether the plan is trusted. Pure, so the rule can be tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Run,
    Refuse,
    Ask,
}

fn verdict(level: MacroLevel, file: Option<&Path>, trusted: &[PathBuf]) -> Verdict {
    match level {
        MacroLevel::EnableAll => Verdict::Run,
        MacroLevel::DisableSilently => Verdict::Refuse,
        MacroLevel::Ask => match file {
            // Never saved, so made here, macros and all.
            None => Verdict::Run,
            Some(file) if trusted.iter().any(|path| path == file) => Verdict::Run,
            Some(_) => Verdict::Ask,
        },
    }
}

/// Where the setting is kept. Tests keep nothing, so a setting on the
/// machine running them cannot change what they find.
fn file_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    crate::settings::config_root().map(|dir| dir.join("macro-security.cfg"))
}

fn trust() -> MutexGuard<'static, Trust> {
    static TRUST: OnceLock<Mutex<Trust>> = OnceLock::new();
    TRUST
        .get_or_init(|| {
            let read = file_path().and_then(|path| alterion_fs::read_to_string(path).ok());
            Mutex::new(read.as_deref().map(Trust::from_text).unwrap_or_default())
        })
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Write the setting down. A file that cannot be written costs only the
/// remembering, so the reason goes to the log rather than to the planner.
fn save(trust: &Trust) {
    let Some(path) = file_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = alterion_fs::create_dir_all(dir);
    }
    if let Err(why) = alterion_fs::write(&path, trust.to_text()) {
        crate::applog::applog!("macro security: could not write {}: {why}", path.display());
    }
}

/// Whether `script`, one of the plan's macros, may run. Refused with the
/// reason when not; under the asking setting the script is kept, so Macro
/// Security can offer to enable the plan's macros and run it.
///
/// Called by `macros::run` before it runs anything.
pub fn may_run(state: &AppState, script: &str) -> Result<(), super::MacroError> {
    let mut held = trust();
    let why = match verdict(held.level, state.file_path.as_deref(), &held.trusted) {
        Verdict::Run => return Ok(()),
        Verdict::Refuse => "macros are disabled. View > Macros > Macro Security changes that.",
        Verdict::Ask => {
            held.pending = Some(script.to_string());
            "macros in a plan that came from elsewhere are disabled until enabled for it. View > Macros > \
             Macro Security enables this plan's macros."
        }
    };
    Err(super::MacroError::Refused { what: "Security warning".into(), why: why.into() })
}

/// Macro Security: the setting, and the question a plan's macro asks when
/// the setting says to ask.
pub struct MacroSecurityDialog {
    shared: Shared,
    focus: FocusHandle,
    level: MacroLevel,
    /// The script of the macro waiting to run, taken from the request when
    /// the dialog opened, so closing the dialog any way at all answers it.
    pending: Option<String>,
}

impl MacroSecurityDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let (level, pending) = {
            let mut held = trust();
            (held.level, held.pending.take())
        };
        Self { shared: shared.clone(), focus, level, pending }
    }

    fn save_level(&self) {
        let mut held = trust();
        if held.level != self.level {
            held.level = self.level;
            save(&held);
        }
    }

    /// Enable this plan's macros: remember the plan as trusted, and run the
    /// macro that asked.
    fn enable(&mut self, cx: &mut Context<Self>) {
        let state = self.shared.state.clone();
        if let Some(file) = state.read(cx).file_path.clone() {
            let mut held = trust();
            if !held.trusted.contains(&file) {
                held.trusted.push(file);
                save(&held);
            }
        }
        let pending = self.pending.take();
        state.edit(cx, |s| {
            s.dialog = None;
            // Found by its text, since the plan's list may have changed
            // while the question was up.
            if let Some(index) = pending.and_then(|script| s.project.macros.iter().position(|text| *text == script)) {
                s.run_macro(index);
            }
        });
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.save_level();
        self.shared.state.edit(cx, |s| s.dialog = None);
    }
}

impl Render for MacroSecurityDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state: Entity<AppState> = self.shared.state.clone();
        let mut body = div().flex().flex_col().gap(px(4.0)).on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "enter" {
                this.close(cx);
                cx.stop_propagation();
            }
        }));
        if let Some(script) = &self.pending {
            let name = super::script::read_header(script).name.unwrap_or_else(|| "without a name".into());
            body = body
                .child(note(
                    format!(
                        "This plan's macro {name} wants to run. Macros change the plan the way the commands they \
                         name do, so only enable them in a plan whose source you trust."
                    ),
                    true,
                    cx,
                ))
                .child(div().h(px(8.0)));
        }
        body = body.child(note("Macro settings", false, cx));
        for (at, level) in MacroLevel::ALL.into_iter().enumerate() {
            let this = cx.entity().downgrade();
            body = body.child(Checkbox::new(("macro-level", at), self.level == level).label(level.label()).on_toggle(
                move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.level = level;
                        cx.notify();
                    });
                },
            ));
        }
        body = body.child(note(
            "Signed macros are not offered: macros here are scripts in this application's own language and carry no \
             signature. A plan never saved was made here and its macros always run under the middle setting.",
            false,
            cx,
        ));
        let mut foot = Vec::new();
        if self.pending.is_some() {
            foot.push(
                Button::new("macro-enable", "Enable Macros")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save_level();
                        this.enable(cx);
                    }))
                    .into_any_element(),
            );
        }
        foot.push(
            Button::new("macro-ok", if self.pending.is_some() { "Keep Disabled" } else { "OK" })
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                .into_any_element(),
        );
        frame("Macro Security", 500.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_decides_and_a_trusted_or_unsaved_plan_is_not_asked_about() {
        let mine = PathBuf::from("/plans/mine.aprj");
        let theirs = PathBuf::from("/plans/theirs.aprj");
        let trusted = vec![mine.clone()];
        assert_eq!(verdict(MacroLevel::Ask, Some(&theirs), &trusted), Verdict::Ask);
        assert_eq!(verdict(MacroLevel::Ask, Some(&mine), &trusted), Verdict::Run);
        assert_eq!(verdict(MacroLevel::Ask, None, &trusted), Verdict::Run, "never saved, so made here");
        assert_eq!(verdict(MacroLevel::DisableSilently, None, &trusted), Verdict::Refuse);
        assert_eq!(verdict(MacroLevel::EnableAll, Some(&theirs), &[]), Verdict::Run);
    }

    #[test]
    fn the_file_reads_back_what_was_written_and_ignores_what_it_does_not_know() {
        let trust = Trust {
            level: MacroLevel::EnableAll,
            trusted: vec![PathBuf::from("/plans/a.aprj"), PathBuf::from("/plans/b c.aprj")],
            pending: None,
        };
        assert_eq!(Trust::from_text(&trust.to_text()), trust);
        assert_eq!(Trust::from_text("level = sideways\nnonsense\n").level, MacroLevel::Ask, "Project's default");
    }
}

//! AutoCorrect options, and the correcting itself.
//!
//! Owned by the editing work (Package 9 in `docs/MSP-PARITY.md`); reached
//! from the Proofing page of Options, which `project_options` draws.
//!
//! Project's AutoCorrect corrects task and resource names as they are typed:
//! two initial capitals, the first letter of a day's name, a word typed with
//! Caps Lock on by accident, and a list of replacements ("teh" for "the").
//! Like Project's, the options belong to the person and not to the plan, so
//! they are kept in a file of their own beside the settings rather than in
//! the plan or in `AppState`.

use std::path::PathBuf;

use gpui::{App, Context, Entity, FocusHandle, Global, Window, div, prelude::*, px};

use crate::controls::{Button, Checkbox, TextInput};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::state::Edit;
use crate::workspace::Shared;

/// The options, and the replacement list, as Project's dialog has them.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoCorrect {
    pub two_initial_capitals: bool,
    pub capitalize_days: bool,
    pub caps_lock: bool,
    pub replace_as_you_type: bool,
    /// What is typed, and what replaces it. Matched as a whole word, case
    /// ignored.
    pub replacements: Vec<(String, String)>,
}

impl Global for AutoCorrect {}

impl Default for AutoCorrect {
    /// Everything on, with the short list of slips Project ships with that
    /// matter in a plan.
    fn default() -> Self {
        let pairs = [
            ("teh", "the"),
            ("adn", "and"),
            ("taht", "that"),
            ("recieve", "receive"),
            ("seperate", "separate"),
            ("occured", "occurred"),
            ("untill", "until"),
            ("wich", "which"),
            ("acheive", "achieve"),
            ("begining", "beginning"),
            ("comittee", "committee"),
            ("definately", "definitely"),
            ("enviroment", "environment"),
            ("goverment", "government"),
            ("managment", "management"),
            ("(c)", "\u{a9}"),
            ("(r)", "\u{ae}"),
        ];
        Self {
            two_initial_capitals: true,
            capitalize_days: true,
            caps_lock: true,
            replace_as_you_type: true,
            replacements: pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        }
    }
}

const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

impl AutoCorrect {
    /// Correct one typed name, word by word, keeping the spaces between.
    pub fn correct(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut word = String::new();
        for ch in text.chars() {
            if ch.is_whitespace() {
                out += &self.word(&word);
                word.clear();
                out.push(ch);
            } else {
                word.push(ch);
            }
        }
        out += &self.word(&word);
        out
    }

    fn word(&self, word: &str) -> String {
        if word.is_empty() {
            return String::new();
        }
        if self.replace_as_you_type {
            let lower = word.to_lowercase();
            if let Some((_, with)) = self.replacements.iter().find(|(typed, _)| typed.to_lowercase() == lower) {
                return with.clone();
            }
        }
        let letters: Vec<char> = word.chars().collect();
        let alphabetic = letters.iter().all(|c| c.is_alphabetic());
        // "pLANNING": a lower case letter followed only by capitals is Caps
        // Lock left on, and Project turns the case round.
        if self.caps_lock
            && alphabetic
            && letters.len() > 2
            && letters[0].is_lowercase()
            && letters[1..].iter().all(|c| c.is_uppercase())
        {
            return letters.iter().map(|c| if c.is_uppercase() { c.to_lowercase().next().unwrap_or(*c) } else { c.to_uppercase().next().unwrap_or(*c) }).collect();
        }
        // "PLanning": two capitals then lower case is a slow shift key. A
        // word in capitals throughout ("QA", "HVAC") is left alone.
        if self.two_initial_capitals
            && alphabetic
            && letters.len() > 2
            && letters[0].is_uppercase()
            && letters[1].is_uppercase()
            && letters[2..].iter().all(|c| c.is_lowercase())
        {
            let mut fixed: String = letters[..1].iter().collect();
            fixed.extend(letters[1].to_lowercase());
            fixed.extend(&letters[2..]);
            return fixed;
        }
        if self.capitalize_days && DAYS.contains(&word.to_lowercase().as_str()) && letters[0].is_lowercase() {
            let mut fixed: String = letters[0].to_uppercase().collect();
            fixed.extend(&letters[1..]);
            return fixed;
        }
        word.to_string()
    }

    /// The options as the file keeps them: one `key = yes|no` line per
    /// option, then one `typed => replacement` line per pair.
    pub fn to_text(&self) -> String {
        let yes = |on: bool| if on { "yes" } else { "no" };
        let mut text = format!(
            "# AutoCorrect options\ntwo_initial_capitals = {}\ncapitalize_days = {}\ncaps_lock = {}\nreplace_as_you_type = {}\n",
            yes(self.two_initial_capitals),
            yes(self.capitalize_days),
            yes(self.caps_lock),
            yes(self.replace_as_you_type)
        );
        for (typed, with) in &self.replacements {
            text += &format!("{typed} => {with}\n");
        }
        text
    }

    /// Read the file back. A line it does not understand is skipped, so a
    /// hand edit cannot lose the rest.
    pub fn from_text(text: &str) -> Self {
        let mut options = Self { replacements: Vec::new(), ..Self::default() };
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if let Some((typed, with)) = line.split_once("=>") {
                let typed = typed.trim();
                if !typed.is_empty() {
                    options.replacements.push((typed.to_string(), with.trim().to_string()));
                }
            } else if let Some((key, value)) = line.split_once('=') {
                let on = value.trim() == "yes";
                match key.trim() {
                    "two_initial_capitals" => options.two_initial_capitals = on,
                    "capitalize_days" => options.capitalize_days = on,
                    "caps_lock" => options.caps_lock = on,
                    "replace_as_you_type" => options.replace_as_you_type = on,
                    _ => {}
                }
            }
        }
        options
    }
}

fn path() -> Option<PathBuf> {
    crate::settings::config_root().map(|dir| dir.join("autocorrect.cfg"))
}

/// The options in force: read from the file the first time they are wanted,
/// and the defaults when there is none.
pub fn options(cx: &mut App) -> AutoCorrect {
    if let Some(options) = cx.try_global::<AutoCorrect>() {
        return options.clone();
    }
    let options = path()
        .and_then(|p| alterion_fs::read_to_string(p).ok())
        .map(|text| AutoCorrect::from_text(&text))
        .unwrap_or_default();
    cx.set_global(options.clone());
    options
}

/// Correct a typed name with the options in force.
pub fn correct(text: &str, cx: &mut App) -> String {
    options(cx).correct(text)
}

fn save(options: AutoCorrect, cx: &mut App) -> Result<(), String> {
    let path = path().ok_or("There is no settings folder to keep the options in.")?;
    if let Some(dir) = path.parent() {
        alterion_fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    alterion_fs::write(&path, options.to_text()).map_err(|e| e.to_string())?;
    cx.set_global(options);
    Ok(())
}

/// AutoCorrect.
pub struct AutoCorrectDialog {
    shared: Shared,
    focus: FocusHandle,
    options: AutoCorrect,
    typed: Entity<TextInput>,
    with: Entity<TextInput>,
    picked: Option<usize>,
    problem: Option<String>,
}

impl AutoCorrectDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let options = options(cx);
        Self {
            shared: shared.clone(),
            focus,
            options,
            typed: cx.new(|cx| TextInput::new("Replace", cx)),
            with: cx.new(|cx| TextInput::new("With", cx)),
            picked: None,
            problem: None,
        }
    }

    /// Add the typed pair, or change the one already listed for that word.
    fn add(&mut self, cx: &mut Context<Self>) {
        let typed = self.typed.read(cx).text().trim().to_string();
        let with = self.with.read(cx).text().trim().to_string();
        if typed.is_empty() || with.is_empty() {
            self.problem = Some("Type both the word to replace and what replaces it.".into());
            cx.notify();
            return;
        }
        match self.options.replacements.iter_mut().find(|(t, _)| t.eq_ignore_ascii_case(&typed)) {
            Some(pair) => pair.1 = with,
            None => self.options.replacements.push((typed, with)),
        }
        self.problem = None;
        cx.notify();
    }

    fn option(&self, id: &'static str, label: &'static str, on: bool, set: fn(&mut AutoCorrect, bool), cx: &mut Context<Self>) -> Checkbox {
        let this = cx.entity().downgrade();
        Checkbox::new(id, on).label(label).on_toggle(move |on, _, cx| {
            let _ = this.update(cx, |t, cx| {
                set(&mut t.options, on);
                cx.notify();
            });
        })
    }
}

impl Render for AutoCorrectDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *crate::theme::ActiveTheme::colours(&**cx);
        let state = self.shared.state.clone();
        let o = self.options.clone();
        let list = div()
            .id("ac-list")
            .h(px(160.0))
            .overflow_y_scroll()
            .border_1()
            .border_color(c.line)
            .rounded(px(3.0))
            .children(o.replacements.iter().enumerate().map(|(i, (typed, with))| {
                let picked = self.picked == Some(i);
                let (typed_text, with_text) = (typed.clone(), with.clone());
                div()
                    .id(("ac-pair", i))
                    .flex()
                    .px(px(6.0))
                    .py(px(2.0))
                    .text_size(px(12.0))
                    .when(picked, |row| row.bg(c.accent_dim))
                    .hover(move |row| row.bg(c.hover))
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.picked = Some(i);
                        t.typed.update(cx, |input, cx| input.set_text(typed_text.clone(), cx));
                        t.with.update(cx, |input, cx| input.set_text(with_text.clone(), cx));
                        cx.notify();
                    }))
                    .child(div().w(px(160.0)).child(typed.clone()))
                    .child(div().flex_1().child(with.clone()))
            }));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(self.option("ac-two", "Correct TWo INitial CApitals", o.two_initial_capitals, |o, on| o.two_initial_capitals = on, cx))
            .child(self.option("ac-days", "Capitalize names of days", o.capitalize_days, |o, on| o.capitalize_days = on, cx))
            .child(self.option("ac-caps", "Correct accidental use of cAPS LOCK key", o.caps_lock, |o, on| o.caps_lock = on, cx))
            .child(self.option("ac-replace", "Replace text as you type", o.replace_as_you_type, |o, on| o.replace_as_you_type = on, cx))
            .child(labelled("Replace:", 70.0, self.typed.clone(), cx))
            .child(labelled("With:", 70.0, self.with.clone(), cx))
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(Button::new("ac-add", "Add").on_click(cx.listener(|t, _, _, cx| t.add(cx))))
                    .child(Button::new("ac-delete", "Delete").disabled(self.picked.is_none()).on_click(cx.listener(|t, _, _, cx| {
                        if let Some(i) = t.picked.take().filter(|&i| i < t.options.replacements.len()) {
                            t.options.replacements.remove(i);
                        }
                        cx.notify();
                    }))),
            )
            .child(list)
            .child(note("Corrects task and resource names as they are typed. The options are yours, not the plan's.", false, cx))
            .children(self.problem.clone().map(|p| note(p, true, cx)));
        let closing = state.clone();
        let foot = vec![
            Button::new("ac-ok", "OK")
                .primary()
                .on_click(cx.listener(|t, _, _, cx| match save(t.options.clone(), cx) {
                    Ok(()) => t.shared.state.edit(cx, |s| s.dialog = None),
                    Err(why) => {
                        t.problem = Some(format!("The options could not be saved: {why}"));
                        cx.notify();
                    }
                }))
                .into_any_element(),
            Button::new("ac-cancel", "Cancel").on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None)).into_any_element(),
        ];
        frame("AutoCorrect", 480.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrects_as_project_does() {
        let ac = AutoCorrect::default();
        assert_eq!(ac.correct("PLan teh site visit on monday"), "Plan the site visit on Monday");
        assert_eq!(ac.correct("pOUR  foundations"), "Pour  foundations");
        assert_eq!(ac.correct("HVAC QA review"), "HVAC QA review", "all capitals is left alone");
        let off = AutoCorrect { two_initial_capitals: false, replace_as_you_type: false, ..AutoCorrect::default() };
        assert_eq!(off.correct("PLan teh"), "PLan teh");
    }

    #[test]
    fn the_file_round_trips_and_skips_what_it_cannot_read() {
        let mut ac = AutoCorrect { caps_lock: false, ..AutoCorrect::default() };
        ac.replacements.push(("bldg".into(), "building".into()));
        let back = AutoCorrect::from_text(&format!("{}\nnonsense line\n", ac.to_text()));
        assert_eq!(back, ac);
    }
}

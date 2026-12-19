//! Settings that outlive a session, in a file a person can read and edit.
//!
//! These are preferences about the application rather than anything belonging
//! to a plan: who you are, which palette to paint, how dates read. They are
//! deliberately kept out of the `.aprj` file, since a plan sent to someone else
//! should not carry the author's palette or their name over the top of theirs.
//!
//! The file, its folder and every section the Alterion applications share
//! (who you are, the theme, the account, the licence, updates, fonts) are the
//! shell's, in `alterion_shell::settings`. What is Open Project's own is here:
//! how dates read, what the chart shows, the sync server, the AI assistant,
//! and the keyboard bindings.

use std::ops::{Deref, DerefMut};

use alterion_shell::settings::{CoreSettings, Values};
pub use alterion_shell::settings::{config_root, is_skipped};

/// Options > Advanced (display and editing) and Options > Language: how the
/// application behaves rather than what a plan holds, so remembered here
/// and not saved in plans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvancedPrefs {
    /// "Show this number of Recent Projects".
    pub recent_count: usize,
    /// "Show status bar".
    pub show_status_bar: bool,
    /// "Show indicators and option buttons": the table's Indicators column.
    pub show_indicators: bool,
    /// "Allow cell drag and drop": rows move by dragging their ID cell.
    pub drag_and_drop: bool,
    /// "Move selection after enter": Enter in a cell goes on to the row below.
    pub move_after_enter: bool,
    /// "Ask to update automatic links": opening a master asks before its
    /// linked inserted projects are read again, rather than just doing it.
    pub ask_update_links: bool,
    /// "Edit directly in cell": off, a double click opens the task's
    /// information instead of a text box in the cell.
    pub edit_in_cell: bool,
    /// Options > Language, "Editing language": which installed dictionaries
    /// spelling reads, by language code (`en`, `de`, `es`). Empty reads
    /// every one installed.
    pub editing_language: String,
}

impl Default for AdvancedPrefs {
    fn default() -> Self {
        AdvancedPrefs {
            recent_count: 12,
            show_status_bar: true,
            show_indicators: true,
            drag_and_drop: true,
            // Off, as this application always was; Project ships it on.
            move_after_enter: false,
            ask_update_links: false,
            edit_in_cell: true,
            editing_language: String::new(),
        }
    }
}

impl AdvancedPrefs {
    /// The longest the recent list may be made.
    pub const MOST_RECENT: usize = 50;
}

/// Everything remembered between sessions: the shared settings, and the
/// scheduler's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub core: CoreSettings,
    pub date_format: usize,
    pub show_timeline: bool,
    pub show_outline_number: bool,
    pub show_critical: bool,
    /// Which rules are drawn behind the rows. Off means the pane relies on the
    /// row banding alone, which some planners prefer for a printed look.
    pub grid_rows: bool,
    pub grid_columns: bool,
    /// The vertical rule marking today in the chart.
    pub grid_status_date: bool,
    /// Bars drawn to whole days rather than to the hour, so a half day of work
    /// still reads as a day wide.
    pub round_bars: bool,
    /// Dependency arrows between bars.
    pub show_links: bool,
    /// The task name written beside its bar.
    pub bar_text: bool,
    /// Whether annotation shapes are drawn over the chart. A per view choice
    /// in Project too, kept with the planner rather than in the plan.
    pub show_drawings: bool,
    /// Where the sync server lives. A different address from the provider:
    /// one signs people in, the other keeps plans, and a deployment can put
    /// them on different machines.
    pub collaborate_server: String,
    /// Whether an AI assistant may connect at all, through the local endpoint
    /// that `alterion-mcp` reaches. Off refuses every connection before
    /// anything is asked or read.
    pub ai_access: bool,
    /// Whether the planner chose "Always allow", so a connection is let in
    /// without asking. Never set except by that choice, and Forget in Options
    /// clears it.
    pub ai_always_allow: bool,
    /// Only the bindings the user has changed. Defaults are left out so a later
    /// release can improve one and have it reach anyone who never touched it.
    pub keys: crate::keymap::Keymap,
    /// Options > Save: save a plan that has a file every this many minutes
    /// while it has unsaved changes. Zero is off, as Project ships.
    pub autosave_minutes: u32,
    pub advanced: AdvancedPrefs,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            core: CoreSettings::default(),
            date_format: 0,
            show_timeline: true,
            show_outline_number: false,
            // Marking the critical path everywhere by default turns the whole
            // plan red, which says nothing about which parts matter.
            show_critical: false,
            grid_rows: true,
            grid_columns: true,
            grid_status_date: true,
            round_bars: false,
            show_links: true,
            bar_text: true,
            show_drawings: true,
            collaborate_server: String::new(),
            // On, so connecting an assistant works the first time it is tried;
            // nothing is read until the planner says yes in the window, and
            // that question is not skipped until they choose Always allow.
            ai_access: true,
            ai_always_allow: false,
            keys: crate::keymap::Keymap::default(),
            autosave_minutes: 0,
            advanced: AdvancedPrefs::default(),
        }
    }
}

impl Deref for Settings {
    type Target = CoreSettings;

    fn deref(&self) -> &CoreSettings {
        &self.core
    }
}

impl DerefMut for Settings {
    fn deref_mut(&mut self) -> &mut CoreSettings {
        &mut self.core
    }
}

impl Settings {
    /// Render the file, comments and all.
    ///
    /// The comments are the point: this is a file people are invited to edit,
    /// so it says what each section is for rather than being a bare dump.
    pub fn to_text(&self) -> String {
        let own = format!(
            "date_format = {}\n\
             \n\
             [view]\n\
             timeline = {}\n\
             outline_numbers = {}\n\
             critical_path = {}\n\
             \n\
             [gridlines]\n\
             grid_rows = {}\n\
             grid_columns = {}\n\
             grid_status_date = {}\n\
             \n\
             [layout]\n\
             round_bars = {}\n\
             show_links = {}\n\
             bar_text = {}\n\
             show_drawings = {}\n\
             \n\
             [collaborate]\n\
             # The sync server that keeps the plans. Its own address, since it\n\
             # need not live on the same machine as the provider.\n\
             collaborate_server = {}\n\
             \n\
             [assistant]\n\
             # Whether an AI assistant (through alterion-mcp) may connect at all.\n\
             ai_access = {}\n\
             # Let it in without asking. Set by choosing Always allow; set it\n\
             # back to false, or press Forget in Options, to be asked again.\n\
             ai_always_allow = {}\n\
             \n\
             [save]\n\
             # Save a plan that has a file every this many minutes while it has\n\
             # unsaved changes. 0 turns auto-save off.\n\
             autosave_minutes = {}\n\
             \n\
             [advanced]\n\
             recent_count = {}\n\
             status_bar = {}\n\
             indicators = {}\n\
             drag_and_drop = {}\n\
             move_after_enter = {}\n\
             ask_update_links = {}\n\
             edit_in_cell = {}\n\
             # A language code such as en, de or es; empty uses every\n\
             # dictionary installed.\n\
             editing_language = {}\n",
            self.date_format,
            self.show_timeline,
            self.show_outline_number,
            self.show_critical,
            self.grid_rows,
            self.grid_columns,
            self.grid_status_date,
            self.round_bars,
            self.show_links,
            self.bar_text,
            self.show_drawings,
            self.collaborate_server,
            self.ai_access,
            self.ai_always_allow,
            self.autosave_minutes,
            self.advanced.recent_count,
            self.advanced.show_status_bar,
            self.advanced.show_indicators,
            self.advanced.drag_and_drop,
            self.advanced.move_after_enter,
            self.advanced.ask_update_links,
            self.advanced.edit_in_cell,
            self.advanced.editing_language,
        );
        self.core.to_text(&own, &self.keyboard_section())
    }

    /// The keyboard section, listing only what has been changed.
    ///
    /// An action written with nothing after the equals sign is one the user
    /// deliberately unbound, which is different from one they never touched.
    fn keyboard_section(&self) -> String {
        let mut out = String::from(
            "\n[keyboard]\n\
             # Only bindings you have changed. Delete a line to go back to the\n\
             # default. An empty value means the command has no shortcut.\n\
             # Written as Ctrl+S, Alt+Shift+Right, F2.\n",
        );
        for (action, binding) in self.keys.customised() {
            out.push_str(&format!(
                "{} = {}\n",
                action.key(),
                binding.map(String::as_str).unwrap_or("")
            ));
        }
        out
    }

    /// Read the file, keeping the defaults for anything absent or unreadable.
    ///
    /// A malformed line is skipped rather than failing the parse. Refusing to
    /// start over one bad line in a preferences file would be a poor trade.
    pub fn from_text(text: &str) -> Self {
        let values = Values::parse(text);
        let mut settings = Settings { core: CoreSettings::read(&values), ..Settings::default() };
        // Before the settings were shared, whether to offer signing in was
        // `collaborate`, under [collaborate]. A file written then still says
        // so, and only says so: `sign_in` wins once it is there.
        if values.text("sign_in").is_none() {
            settings.core.sign_in = values.flag("collaborate", settings.core.sign_in);
        }
        if let Some(value) = values.text("date_format").and_then(|v| v.parse().ok()) {
            settings.date_format = value;
        }
        // Anything named after an action is a binding; everything else has
        // already been taken above or below.
        for (key, value) in values.iter() {
            settings.keys.set_from_config(key, value);
        }
        settings.show_timeline = values.flag("timeline", settings.show_timeline);
        settings.show_outline_number = values.flag("outline_numbers", settings.show_outline_number);
        settings.show_critical = values.flag("critical_path", settings.show_critical);
        settings.grid_rows = values.flag("grid_rows", settings.grid_rows);
        settings.grid_columns = values.flag("grid_columns", settings.grid_columns);
        settings.grid_status_date = values.flag("grid_status_date", settings.grid_status_date);
        settings.round_bars = values.flag("round_bars", settings.round_bars);
        settings.show_links = values.flag("show_links", settings.show_links);
        settings.bar_text = values.flag("bar_text", settings.bar_text);
        settings.show_drawings = values.flag("show_drawings", settings.show_drawings);
        if let Some(value) = values.text("collaborate_server").filter(|v| !v.trim().is_empty()) {
            settings.collaborate_server = value;
        }
        settings.ai_access = values.flag("ai_access", settings.ai_access);
        settings.ai_always_allow = values.flag("ai_always_allow", settings.ai_always_allow);
        if let Some(value) = values.text("autosave_minutes").and_then(|v| v.trim().parse().ok()) {
            settings.autosave_minutes = value;
        }
        let advanced = &mut settings.advanced;
        if let Some(value) = values.text("recent_count").and_then(|v| v.trim().parse::<usize>().ok()) {
            advanced.recent_count = value.min(AdvancedPrefs::MOST_RECENT);
        }
        advanced.show_status_bar = values.flag("status_bar", advanced.show_status_bar);
        advanced.show_indicators = values.flag("indicators", advanced.show_indicators);
        advanced.drag_and_drop = values.flag("drag_and_drop", advanced.drag_and_drop);
        advanced.move_after_enter = values.flag("move_after_enter", advanced.move_after_enter);
        advanced.ask_update_links = values.flag("ask_update_links", advanced.ask_update_links);
        advanced.edit_in_cell = values.flag("edit_in_cell", advanced.edit_in_cell);
        if let Some(value) = values.text("editing_language") {
            advanced.editing_language = value.trim().to_string();
        }
        settings
    }

    /// Read the settings, or the defaults if there are none yet.
    ///
    /// A first run writes the defaults out rather than waiting for something to
    /// change. The file is meant to be editable by hand, and a file that does
    /// not exist until you happen to change a setting is not discoverable.
    pub fn load() -> Self {
        match alterion_shell::settings::read_file() {
            Some(text) => Settings::from_text(&text),
            None => {
                let settings = Settings::default();
                settings.save();
                settings
            }
        }
    }

    /// Write the settings out.
    ///
    /// Quiet on failure: this is called whenever a preference changes, and a
    /// dialog about an unwritable config directory in the middle of choosing a
    /// theme would be worse than the setting not sticking.
    pub fn save(&self) {
        alterion_shell::settings::write_file(&self.to_text());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alterion_shell::theme::ThemeChoice;

    #[test]
    fn settings_survive_a_round_trip() {
        let settings = Settings {
            core: CoreSettings {
                user_name: "Chace Berry".into(),
                user_initials: "CB".into(),
                company: "Alterion".into(),
                theme: ThemeChoice::Light,
                idp_issuer: "https://auth.example.test".into(),
                idp_client_id: "a-client".into(),
                idp_account_url: "https://auth.example.test/account".into(),
                sign_in: true,
                licence_acknowledged: "1.0.0-beta".into(),
                licence_acknowledged_at: "2026-08-18T09:14:00Z".into(),
                last_version: "1.0.0-beta".into(),
                patch_notes: false,
                support_page: false,
                update_check: false,
                skip_version: "1.0.2".into(),
                recent_fonts: vec!["Noto Sans".into(), "DejaVu Serif".into()],
            },
            date_format: 3,
            show_timeline: false,
            show_outline_number: true,
            show_critical: true,
            // Each set away from its default, so the round trip has to carry
            // the value rather than land on it by luck.
            grid_rows: false,
            grid_columns: false,
            grid_status_date: false,
            round_bars: true,
            show_links: false,
            bar_text: false,
            show_drawings: false,
            collaborate_server: "https://sync.example.test".into(),
            ai_access: false,
            ai_always_allow: true,
            keys: {
                let mut keys = crate::keymap::Keymap::default();
                keys.bind(crate::keymap::Action::SetBaseline, "Ctrl+B");
                keys.clear(crate::keymap::Action::Print);
                keys
            },
            autosave_minutes: 10,
            advanced: AdvancedPrefs {
                recent_count: 4,
                show_status_bar: false,
                show_indicators: false,
                drag_and_drop: false,
                move_after_enter: true,
                ask_update_links: true,
                edit_in_cell: false,
                editing_language: "de".into(),
            },
        };
        assert_eq!(Settings::from_text(&settings.to_text()), settings);
    }

    #[test]
    fn an_absent_file_reads_as_the_defaults() {
        assert_eq!(Settings::from_text(""), Settings::default());
    }

    /// Typed into the file by hand, the list is tidied on the way in: blanks
    /// dropped, each family once, no more than the list shows.
    #[test]
    fn recent_fonts_read_back_tidy() {
        let read = Settings::from_text("recent_fonts = Noto Sans, , noto sans, Cantarell, A, B, C, D");
        assert_eq!(read.recent_fonts, ["Noto Sans", "Cantarell", "A", "B", "C"]);
        assert!(Settings::from_text("recent_fonts =").recent_fonts.is_empty());
    }

    #[test]
    fn a_malformed_line_is_skipped_rather_than_failing_the_file() {
        // Refusing to start over one bad line in a preferences file would be a
        // poor trade for the user.
        let text = "[general]\nthis line has no equals sign\nuser_name = Ada\n";
        assert_eq!(Settings::from_text(text).user_name, "Ada");
    }

    #[test]
    fn a_key_from_a_newer_build_is_ignored_rather_than_fatal() {
        let text = "[general]\nuser_name = Ada\nsomething_new = 42\n";
        let settings = Settings::from_text(text);
        assert_eq!(settings.user_name, "Ada");
        assert_eq!(settings.theme, ThemeChoice::default());
    }

    #[test]
    fn a_name_with_spaces_and_symbols_comes_back_whole() {
        let text = "user_name = Ada Lovelace-King\ncompany = Bits & Bobs, Ltd\n";
        let settings = Settings::from_text(text);
        assert_eq!(settings.user_name, "Ada Lovelace-King");
        assert_eq!(settings.company, "Bits & Bobs, Ltd");
    }

    #[test]
    fn the_theme_reads_back_whatever_case_it_was_written_in() {
        for text in ["theme = light", "theme = Light", "theme = LIGHT"] {
            assert_eq!(Settings::from_text(text).theme, ThemeChoice::Light);
        }
    }

    #[test]
    fn an_unrecognised_theme_falls_back_to_following_the_desktop() {
        assert_eq!(Settings::from_text("theme = puce").theme, ThemeChoice::System);
    }

    #[test]
    fn silencing_one_popup_leaves_the_other_alone() {
        // Two keys rather than one, because "stop telling me what changed" and
        // "stop asking me for money" are different requests.
        let quiet_notes = Settings::from_text("patch_notes = false");
        assert!(!quiet_notes.patch_notes);
        assert!(quiet_notes.support_page);

        let quiet_support = Settings::from_text("support_page = false");
        assert!(quiet_support.patch_notes);
        assert!(!quiet_support.support_page);
    }

    #[test]
    fn deleting_the_acknowledgement_asks_for_the_licence_again() {
        // The record is the only thing suppressing it, so a settings file
        // without one has to read as never acknowledged.
        assert!(Settings::from_text("").licence_acknowledged.is_empty());
        assert_eq!(
            Settings::from_text("acknowledged = 1.0.0-beta").licence_acknowledged,
            "1.0.0-beta"
        );
    }

    #[test]
    fn the_account_page_is_left_to_the_issuer_until_a_deployment_names_one() {
        // Empty is the answer, not a field waiting to be filled in: nearly
        // every provider keeps its account page under its own issuer, and
        // deriving it means nobody has to know that.
        assert!(Settings::default().idp_account_url.is_empty());
        assert_eq!(
            Settings::from_text("idp_account_url = https://id.example.test/profile")
                .idp_account_url,
            "https://id.example.test/profile"
        );
    }

    #[test]
    fn update_checks_are_on_until_they_are_turned_off() {
        assert!(Settings::default().update_check);
        assert!(!Settings::from_text("update_check = false").update_check);
    }

    #[test]
    fn a_file_from_before_the_shared_settings_still_offers_signing_in() {
        // `collaborate` was the key for it, under [collaborate]. Somebody who
        // turned it on then must not find it off after updating.
        assert!(Settings::from_text("[collaborate]\ncollaborate = true\n").sign_in);
        assert!(!Settings::from_text("collaborate = false\n").sign_in);
        // Once the shared key is written, it is the answer.
        assert!(!Settings::from_text("collaborate = true\nsign_in = false\n").sign_in);
    }

    /// The bridge reads the ticket from this application's configuration
    /// folder, worked out by `alterion-mcp-base` without the shell. The two
    /// answers must never drift apart, or an assistant would be told the
    /// application is not running while it is.
    #[test]
    fn the_bridge_looks_for_the_ticket_in_this_configuration_folder() {
        crate::named();
        let var = |name: &str| std::env::var_os(name).map(std::path::PathBuf::from);
        assert_eq!(
            config_root(),
            alterion_shell::mcp::apps::PROJECT.config_dir_with(
                cfg!(windows),
                var,
                alterion_shell::settings::home_dir()
            )
        );
    }
}

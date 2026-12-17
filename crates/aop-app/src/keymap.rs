//! The scheduler's commands and their default keys.
//!
//! The machinery (the editable table, the stored form `Ctrl+S`, matching a key
//! press, writing the table to the config file and handing it to gpui) is the
//! shell's [`alterion_shell::keymap`]. What lives here is the list of things a
//! key can be pointed at, and the binding each starts with.

use alterion_shell::keymap::Command;
pub use alterion_shell::keymap::{CONTEXT, shortcut_for};
use gpui::{App, KeyBinding};

/// Something the keyboard can be pointed at.
///
/// Everything the application can do from a key press is here, including the
/// things that have no binding by default: the settings list is generated from
/// this, and an action missing from it is an action nobody can bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    // File
    New,
    Open,
    Save,
    SaveAs,
    Print,
    Export,
    CloseProject,
    // Edit
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    EditCell,
    Find,
    Replace,
    PasteSpecial,
    InsertHyperlink,
    GoTo,
    // Task
    InsertTask,
    InsertMilestone,
    InsertSummary,
    Indent,
    Outdent,
    MoveUp,
    MoveDown,
    Link,
    Unlink,
    TaskInformation,
    ToggleActive,
    ManuallySchedule,
    AutoSchedule,
    RespectLinks,
    UpdateTasks,
    // Project
    ProjectInformation,
    AssignResources,
    SetBaseline,
    ScrollToTask,
    // View
    ZoomIn,
    ZoomOut,
    ToggleTimeline,
    ToggleCriticalPath,
    ToggleOutlineNumber,
    ExpandAll,
    CollapseAll,
    ShowSubtasks,
    HideSubtasks,
    MaximiseTable,
    MaximiseChart,
    // Navigation
    SelectUp,
    SelectDown,
}

impl Action {
    pub const ALL: [Action; 51] = [
        Action::New,
        Action::Open,
        Action::Save,
        Action::SaveAs,
        Action::Print,
        Action::Export,
        Action::CloseProject,
        Action::Undo,
        Action::Redo,
        Action::Cut,
        Action::Copy,
        Action::Paste,
        Action::Delete,
        Action::EditCell,
        Action::Find,
        Action::Replace,
        Action::PasteSpecial,
        Action::InsertHyperlink,
        Action::GoTo,
        Action::InsertTask,
        Action::InsertMilestone,
        Action::InsertSummary,
        Action::Indent,
        Action::Outdent,
        Action::MoveUp,
        Action::MoveDown,
        Action::Link,
        Action::Unlink,
        Action::TaskInformation,
        Action::ToggleActive,
        Action::ManuallySchedule,
        Action::AutoSchedule,
        Action::RespectLinks,
        Action::UpdateTasks,
        Action::ProjectInformation,
        Action::AssignResources,
        Action::SetBaseline,
        Action::ScrollToTask,
        Action::ZoomIn,
        Action::ZoomOut,
        Action::ToggleTimeline,
        Action::ToggleCriticalPath,
        Action::ToggleOutlineNumber,
        Action::ExpandAll,
        Action::CollapseAll,
        Action::ShowSubtasks,
        Action::HideSubtasks,
        Action::MaximiseTable,
        Action::MaximiseChart,
        Action::SelectUp,
        Action::SelectDown,
    ];

    /// Which part of the settings list the action belongs under.
    pub fn group(self) -> &'static str {
        match self {
            Action::New
            | Action::Open
            | Action::Save
            | Action::SaveAs
            | Action::Print
            | Action::Export
            | Action::CloseProject => "File",
            Action::Undo
            | Action::Redo
            | Action::Cut
            | Action::Copy
            | Action::Paste
            | Action::Delete
            | Action::EditCell
            | Action::Find
            | Action::Replace
            | Action::PasteSpecial
            | Action::InsertHyperlink
            | Action::GoTo => "Edit",
            Action::InsertTask
            | Action::InsertMilestone
            | Action::InsertSummary
            | Action::Indent
            | Action::Outdent
            | Action::MoveUp
            | Action::MoveDown
            | Action::Link
            | Action::Unlink
            | Action::TaskInformation
            | Action::ToggleActive
            | Action::ManuallySchedule
            | Action::AutoSchedule
            | Action::RespectLinks
            | Action::UpdateTasks => "Task",
            Action::ProjectInformation
            | Action::AssignResources
            | Action::SetBaseline
            | Action::ScrollToTask => "Project",
            Action::ZoomIn
            | Action::ZoomOut
            | Action::ToggleTimeline
            | Action::ToggleCriticalPath
            | Action::ToggleOutlineNumber
            | Action::ExpandAll
            | Action::CollapseAll
            | Action::ShowSubtasks
            | Action::HideSubtasks
            | Action::MaximiseTable
            | Action::MaximiseChart => "View",
            Action::SelectUp | Action::SelectDown => "Navigation",
        }
    }

    /// The groups, in the order the settings list shows them.
    pub const GROUPS: [&'static str; 6] =
        ["File", "Edit", "Task", "Project", "View", "Navigation"];

    pub fn label(self) -> &'static str {
        match self {
            Action::New => "New project",
            Action::Open => "Open",
            Action::Save => "Save",
            Action::SaveAs => "Save As",
            Action::Print => "Print",
            Action::Export => "Export",
            Action::CloseProject => "Close project",
            Action::Undo => "Undo",
            Action::Redo => "Redo",
            Action::Cut => "Cut",
            Action::Copy => "Copy",
            Action::Paste => "Paste",
            Action::Delete => "Delete task",
            Action::EditCell => "Edit the selected cell",
            Action::Find => "Find",
            Action::Replace => "Replace",
            Action::PasteSpecial => "Paste Special",
            Action::InsertHyperlink => "Insert hyperlink",
            Action::GoTo => "Go To",
            Action::InsertTask => "Insert task",
            Action::InsertMilestone => "Insert milestone",
            Action::InsertSummary => "Insert summary task",
            Action::Indent => "Indent",
            Action::Outdent => "Outdent",
            Action::MoveUp => "Move up",
            Action::MoveDown => "Move down",
            Action::Link => "Link tasks",
            Action::Unlink => "Unlink tasks",
            Action::TaskInformation => "Task Information",
            Action::ToggleActive => "Activate or deactivate",
            Action::ManuallySchedule => "Manually schedule",
            Action::AutoSchedule => "Auto schedule",
            Action::RespectLinks => "Respect links",
            Action::UpdateTasks => "Update Tasks",
            Action::ProjectInformation => "Project Information",
            Action::AssignResources => "Assign Resources",
            Action::SetBaseline => "Set baseline",
            Action::ScrollToTask => "Scroll to task",
            Action::ZoomIn => "Zoom in",
            Action::ZoomOut => "Zoom out",
            Action::ToggleTimeline => "Show or hide the timeline",
            Action::ToggleCriticalPath => "Show or hide the critical path",
            Action::ToggleOutlineNumber => "Show or hide outline numbers",
            Action::ExpandAll => "Expand all",
            Action::CollapseAll => "Collapse all",
            Action::ShowSubtasks => "Show subtasks",
            Action::HideSubtasks => "Hide subtasks",
            Action::MaximiseTable => "Maximise the table",
            Action::MaximiseChart => "Maximise the chart",
            Action::SelectUp => "Select the row above",
            Action::SelectDown => "Select the row below",
        }
    }

    /// The name used in the config file. Stable: renaming one loses the user's
    /// binding for it, so these do not follow the label.
    pub fn key(self) -> &'static str {
        match self {
            Action::New => "new",
            Action::Open => "open",
            Action::Save => "save",
            Action::SaveAs => "save_as",
            Action::Print => "print",
            Action::Export => "export",
            Action::CloseProject => "close_project",
            Action::Undo => "undo",
            Action::Redo => "redo",
            Action::Cut => "cut",
            Action::Copy => "copy",
            Action::Paste => "paste",
            Action::Delete => "delete",
            Action::EditCell => "edit_cell",
            Action::Find => "find",
            Action::Replace => "replace",
            Action::PasteSpecial => "paste_special",
            Action::InsertHyperlink => "insert_hyperlink",
            Action::GoTo => "go_to",
            Action::InsertTask => "insert_task",
            Action::InsertMilestone => "insert_milestone",
            Action::InsertSummary => "insert_summary",
            Action::Indent => "indent",
            Action::Outdent => "outdent",
            Action::MoveUp => "move_up",
            Action::MoveDown => "move_down",
            Action::Link => "link",
            Action::Unlink => "unlink",
            Action::TaskInformation => "task_information",
            Action::ToggleActive => "toggle_active",
            Action::ManuallySchedule => "manually_schedule",
            Action::AutoSchedule => "auto_schedule",
            Action::RespectLinks => "respect_links",
            Action::UpdateTasks => "update_tasks",
            Action::ProjectInformation => "project_information",
            Action::AssignResources => "assign_resources",
            Action::SetBaseline => "set_baseline",
            Action::ScrollToTask => "scroll_to_task",
            Action::ZoomIn => "zoom_in",
            Action::ZoomOut => "zoom_out",
            Action::ToggleTimeline => "toggle_timeline",
            Action::ToggleCriticalPath => "toggle_critical_path",
            Action::ToggleOutlineNumber => "toggle_outline_number",
            Action::ExpandAll => "expand_all",
            Action::CollapseAll => "collapse_all",
            Action::ShowSubtasks => "show_subtasks",
            Action::HideSubtasks => "hide_subtasks",
            Action::MaximiseTable => "maximise_table",
            Action::MaximiseChart => "maximise_chart",
            Action::SelectUp => "select_up",
            Action::SelectDown => "select_down",
        }
    }

    /// What the action is bound to out of the box, if anything.
    ///
    /// Several actions deliberately start unbound. A default for everything
    /// would mean inventing chords nobody expects, and colliding with the ones
    /// people do.
    pub fn default_binding(self) -> Option<&'static str> {
        Some(match self {
            Action::New => "Ctrl+N",
            Action::Open => "Ctrl+O",
            Action::Save => "Ctrl+S",
            Action::Undo => "Ctrl+Z",
            Action::Redo => "Ctrl+Y",
            Action::Cut => "Ctrl+X",
            Action::Copy => "Ctrl+C",
            Action::Paste => "Ctrl+V",
            Action::Delete => "Delete",
            Action::EditCell => "F2",
            Action::Find => "Ctrl+F",
            Action::Replace => "Ctrl+H",
            // Project's own keys for these three.
            Action::PasteSpecial => "Ctrl+Alt+V",
            Action::InsertHyperlink => "Ctrl+K",
            Action::GoTo => "F5",
            Action::InsertTask => "Insert",
            Action::Indent => "Alt+Shift+Right",
            Action::Outdent => "Alt+Shift+Left",
            Action::MoveUp => "Alt+Shift+Up",
            Action::MoveDown => "Alt+Shift+Down",
            // Project's outline keys: Alt+Shift+Minus hides the selected
            // summaries' subtasks, Alt+Shift+Plus shows them, and
            // Alt+Shift+Asterisk shows every subtask in the plan.
            Action::HideSubtasks => "Alt+Shift+Minus",
            Action::ShowSubtasks => "Alt+Shift+Plus",
            Action::ExpandAll => "Alt+Shift+Asterisk",
            Action::SelectUp => "Up",
            Action::SelectDown => "Down",
            _ => return None,
        })
    }
}

impl Command for Action {
    const ALL: &'static [Action] = &Action::ALL;

    fn key(self) -> &'static str {
        Action::key(self)
    }

    fn default_binding(self) -> Option<&'static str> {
        Action::default_binding(self)
    }
}

/// Run one keymap action. The single gpui action every shortcut dispatches,
/// carrying which one it was, so the keymap stays data and rebinding is a
/// matter of reinstalling the bindings rather than of new types.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = aop, no_json)]
pub struct Run(pub Action);

/// Which key press runs which action.
pub type Keymap = alterion_shell::keymap::Keymap<Action>;

/// Register every binding in the map with gpui, replacing whatever was there.
///
/// Called at start up and again whenever the keyboard page changes a binding.
/// `extra` is the fixed bindings that are not part of the keymap (the text
/// inputs' editing keys, Escape), which are cleared with everything else and
/// so have to be put back each time.
pub fn install(map: &Keymap, extra: impl FnOnce() -> Vec<KeyBinding>, cx: &mut App) {
    alterion_shell::keymap::install(map, extra, |action| Box::new(Run(action)), cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_has_a_stable_key_and_survives_a_round_trip() {
        for action in Action::ALL {
            assert_eq!(Action::from_key(action.key()), Some(action));
        }
    }

    #[test]
    fn no_two_actions_share_a_config_key() {
        let mut keys: Vec<&str> = Action::ALL.iter().map(|a| a.key()).collect();
        keys.sort_unstable();
        let before = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), before, "a shared key would overwrite a binding");
    }

    #[test]
    fn no_two_actions_start_on_the_same_key_press() {
        let mut seen: Vec<String> = Action::ALL
            .iter()
            .filter_map(|a| a.default_binding().map(str::to_string))
            .collect();
        seen.sort();
        let before = seen.len();
        seen.dedup();
        assert_eq!(before, seen.len(), "one of them would never run");
    }

    #[test]
    fn every_default_binding_can_be_spelled_for_gpui() {
        for action in Action::ALL {
            if let Some(binding) = action.default_binding() {
                let spelled = alterion_shell::keymap::to_gpui(binding).unwrap_or_else(|| panic!("{binding}"));
                // And gpui reads the spelling back as a keystroke.
                let spelled: &'static str = spelled.replace("secondary-", "ctrl-").leak();
                gpui::Keystroke::parse(spelled)
                    .unwrap_or_else(|_| panic!("{spelled}"));
            }
        }
        assert_eq!(alterion_shell::keymap::to_gpui("Ctrl+Shift+S").as_deref(), Some("secondary-shift-s"));
        assert_eq!(alterion_shell::keymap::to_gpui("Alt+Shift+Right").as_deref(), Some("alt-shift-right"));
        assert_eq!(alterion_shell::keymap::to_gpui("PageDown").as_deref(), Some("pagedown"));
    }

    #[test]
    fn the_defaults_are_what_the_map_reports_before_anything_changes() {
        let map = Keymap::default();
        assert_eq!(map.binding(Action::Save).as_deref(), Some("Ctrl+S"));
        assert_eq!(map.action_for("Ctrl+S"), Some(Action::Save));
        assert!(map.binding(Action::SetBaseline).is_none(), "unbound by default");
    }

    #[test]
    fn binding_a_key_press_takes_it_off_whatever_had_it() {
        // Two actions on one key means one of them silently never runs.
        let mut map = Keymap::default();
        let displaced = map.bind(Action::SetBaseline, "Ctrl+S");

        assert_eq!(displaced, Some(Action::Save));
        assert_eq!(map.action_for("Ctrl+S"), Some(Action::SetBaseline));
        assert!(map.binding(Action::Save).is_none(), "Save gave the key up");
    }

    #[test]
    fn rebinding_an_action_to_the_key_it_already_has_displaces_nothing() {
        let mut map = Keymap::default();
        assert_eq!(map.bind(Action::Save, "Ctrl+S"), None);
        assert_eq!(map.action_for("Ctrl+S"), Some(Action::Save));
    }

    #[test]
    fn an_action_can_be_left_with_no_binding() {
        let mut map = Keymap::default();
        map.clear(Action::Save);
        assert!(map.binding(Action::Save).is_none());
        assert_eq!(map.action_for("Ctrl+S"), None);
    }

    #[test]
    fn resetting_puts_the_default_back() {
        let mut map = Keymap::default();
        map.bind(Action::Save, "Ctrl+Shift+S");
        assert!(map.is_customised(Action::Save));
        map.reset(Action::Save);
        assert!(!map.is_customised(Action::Save));
        assert_eq!(map.binding(Action::Save).as_deref(), Some("Ctrl+S"));
    }

    #[test]
    fn only_the_changed_bindings_are_written_out() {
        // So that changing a default in a later release still reaches anyone
        // who never touched that one.
        let mut map = Keymap::default();
        map.bind(Action::SetBaseline, "Ctrl+B");
        let written: Vec<_> = map.customised().collect();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].0, Action::SetBaseline);
    }

    #[test]
    fn an_empty_value_in_the_file_means_deliberately_unbound() {
        let mut map = Keymap::default();
        map.set_from_config("save", "");
        assert!(map.binding(Action::Save).is_none());
        assert!(map.is_customised(Action::Save));
    }

    #[test]
    fn an_unknown_action_in_the_file_is_ignored() {
        let mut map = Keymap::default();
        map.set_from_config("summon_the_moon", "Ctrl+M");
        assert_eq!(map, Keymap::default());
    }
}

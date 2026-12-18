//! The command vocabulary: what a change log entry says the planner did.
//!
//! Every entry in a plan's change log is a short script of commands, and the
//! same script is what a collaboration server stores and what every other copy
//! of the plan replays. The vocabulary lives here, beside the model, so that
//! anything holding a plan can read and write it: the desktop application
//! records and replays it against its own state, and a server that keeps the
//! plan replays it headlessly with [`replay`].
//!
//! The vocabulary is split in two.
//!
//! * [`Cmd`] holds every command that can change the plan, and the selection
//!   commands the plan edits are relative to. These are named here once.
//! * `Cmd::Local` carries the commands an application keeps for itself: what
//!   view is on screen, which columns are shown, how the rows are filtered.
//!   They change what is drawn and never the plan, which is the contract that
//!   lets a copy that draws nothing skip them. An application supplies its own
//!   type for them through [`LocalCommand`]; anything that does not, a server
//!   for instance, reads them as [`RawCall`] and checks the name against
//!   [`VIEW_COMMANDS`].
//!
//! The variants, the script names and the text renderer are all generated
//! from the single `commands!` table below, so none of them can be updated
//! without the others.

mod arg;
pub mod replay;
pub mod script;

pub use arg::{parse_date, parse_date_at, typed_finish, typed_start, ResourceField, Row, RowError, ScriptArg};

use chrono::NaiveDateTime;

use crate::{Field, LinkType, TaskMode};

/// The version stamped into a script's header.
///
/// Bumped only when an old script would be read wrongly rather than merely
/// incompletely, because a reader that refuses a file it could have understood
/// is worse than one that skips a line it cannot.
pub const FORMAT_VERSION: u32 = 1;

/// The names of the commands an application keeps for itself and that never
/// change the plan.
///
/// A copy that reads local commands as [`RawCall`] uses this list to tell a
/// view setting it may skip from a command it has never heard of, which it
/// must not skip: an unknown name could be a newer build's edit, and replaying
/// past it would leave this copy with a plan the others do not have. The
/// desktop application holds its own local vocabulary to this list in a test.
pub const VIEW_COMMANDS: &[&str] = &[
    "set_view",
    "set_zoom",
    "zoom_to_fit",
    "set_filter",
    "group_by",
    "sort_by",
    "show_column",
    "hide_column",
    "reset_columns",
    "set_view_option",
];

/// An application's own commands: the ones outside the shared vocabulary.
pub trait LocalCommand: Sized + Clone + std::fmt::Debug + PartialEq {
    /// Every name this vocabulary answers to.
    fn names() -> &'static [&'static str];
    /// Rebuild a command from a parsed call, or `None` when the name is not
    /// one of these. The message in an error is about the call alone.
    fn from_call(name: &str, args: &[String]) -> Option<Result<Self, String>>;
    /// One line of script text, semicolon and all.
    fn to_script(&self) -> String;
    fn fn_name(&self) -> &str;
}

/// A call outside the shared vocabulary, kept as it was written.
///
/// What a copy without a vocabulary of its own reads local commands as. It
/// accepts any name, so it is the replayer that decides what an unfamiliar
/// one means (see [`VIEW_COMMANDS`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawCall {
    pub name: String,
    pub args: Vec<String>,
}

impl RawCall {
    /// Whether this is one of the view settings every copy may skip.
    pub fn is_view_only(&self) -> bool {
        VIEW_COMMANDS.contains(&self.name.as_str())
    }
}

impl LocalCommand for RawCall {
    fn names() -> &'static [&'static str] {
        VIEW_COMMANDS
    }

    fn from_call(name: &str, args: &[String]) -> Option<Result<Self, String>> {
        Some(Ok(RawCall { name: name.to_string(), args: args.to_vec() }))
    }

    fn to_script(&self) -> String {
        format!("{}({});", self.name, self.args.join(", "))
    }

    fn fn_name(&self) -> &str {
        &self.name
    }
}

/// Build `Cmd` and everything that has to agree with it from one list.
///
/// Each row gives the variant and its arguments, and the name it is called by
/// in a script. From that come the enum, `fn_name`, `to_script` and the
/// parser's side of the round trip. What carrying a command out means is not
/// here: that depends on what is holding the plan, and lives with it.
macro_rules! commands {
    ($(
        $(#[$about:meta])*
        $variant:ident { $($field:ident : $ty:ty),* $(,)? } = $name:literal
    );* $(;)?) => {
        /// Everything a change log entry can say.
        ///
        /// Note what is not here: `open`, `save`, `save_as`, `import`,
        /// `export` and `print`. A command changes the plan that is in memory
        /// and nothing else, which is what makes running somebody else's
        /// script a reversible thing rather than a leap of faith.
        #[derive(Debug, Clone, PartialEq)]
        pub enum Cmd<L = RawCall> {
            $(
                $(#[$about])*
                $variant { $($field: $ty),* },
            )*
            /// One of the application's own commands, which never change the
            /// plan.
            Local(L),
        }

        impl<L: LocalCommand> Cmd<L> {
            /// Every name of the shared vocabulary, in table order.
            pub const NAMES: &'static [&'static str] = &[$($name),*];

            /// Render as one line of script text, semicolon and all.
            pub fn to_script(&self) -> String {
                match self {
                    $(
                        Cmd::$variant { $($field),* } => {
                            let args: Vec<String> = vec![$(ScriptArg::render($field)),*];
                            format!("{}({});", $name, args.join(", "))
                        }
                    )*
                    Cmd::Local(local) => local.to_script(),
                }
            }

            /// The name this command is called by in a script.
            pub fn fn_name(&self) -> &str {
                match self {
                    $(Cmd::$variant { .. } => $name,)*
                    Cmd::Local(local) => local.fn_name(),
                }
            }

            /// Rebuild a command from a parsed call. The parser owns line
            /// numbers, so the message here is about the call alone.
            pub fn from_call(name: &str, args: &[String]) -> Result<Cmd<L>, String> {
                match name {
                    $(
                        $name => {
                            const ARGS: &[&str] = &[$(stringify!($field)),*];
                            if args.len() != ARGS.len() {
                                return Err(arity_message($name, ARGS, args.len()));
                            }
                            // Each argument is found by its field's place in
                            // `ARGS` rather than taken off a shared iterator,
                            // which a command with no arguments would leave
                            // unused.
                            Ok(Cmd::$variant {
                                $($field: {
                                    let at = ARGS.iter().position(|arg| *arg == stringify!($field)).unwrap_or(0);
                                    <$ty as ScriptArg>::parse(args[at].as_str()).map_err(|why| {
                                        format!("{}: {why}", stringify!($field))
                                    })?
                                }),*
                            })
                        }
                    )*
                    other => match L::from_call(other, args) {
                        Some(local) => local.map(Cmd::Local),
                        None => Err(match closest_name::<L>(other) {
                            Some(name) => format!("there is no command called {other}; did you mean {name}?"),
                            None => format!("there is no command called {other}"),
                        }),
                    },
                }
            }
        }
    };
}

impl<L: LocalCommand> Cmd<L> {
    /// Every name a script may call: the shared vocabulary, then the local one.
    pub fn names() -> Vec<&'static str> {
        Self::NAMES.iter().chain(L::names()).copied().collect()
    }
}

impl<L> From<crate::patch::Patch> for Cmd<L> {
    fn from(change: crate::patch::Patch) -> Self {
        Cmd::Patch { change }
    }
}

/// The command somebody probably meant by a name that is not one: the same
/// name without its underscores (`selectrow`), or the one a few letters typed
/// so far begin.
fn closest_name<L: LocalCommand>(typed: &str) -> Option<&'static str> {
    let squash = |name: &str| name.replace('_', "").to_lowercase();
    let typed_squashed = squash(typed);
    let names = Cmd::<L>::names();
    names
        .iter()
        .copied()
        .find(|name| squash(name) == typed_squashed)
        .or_else(|| {
            (typed.len() >= 3)
                .then(|| names.iter().copied().find(|name| name.starts_with(&typed.to_lowercase())))
                .flatten()
        })
}

/// Say what a call should have looked like rather than just that it was wrong.
fn arity_message(name: &str, expected: &[&str], given: usize) -> String {
    if expected.is_empty() {
        return format!("{name}() takes no arguments, but {given} were given");
    }
    format!(
        "{name}({}) takes {} argument(s), but {given} were given",
        expected.join(", "),
        expected.len()
    )
}

commands! {
    // ---- selection ------------------------------------------------------

    /// Select one row on its own, dropping whatever else was selected.
    SelectRow { row: Row } = "select_row";
    /// Select a run of rows, ends included.
    SelectRows { from: Row, to: Row } = "select_rows";
    /// Add or remove one row without disturbing the rest, which is the only
    /// way a script can describe a selection with a gap in it.
    ToggleRow { row: Row } = "toggle_row";
    /// Select every row in the plan.
    SelectAll {} = "select_all";
    /// Select nothing.
    ClearSelection {} = "clear_selection";

    // ---- outline and structure ------------------------------------------

    /// Insert a blank task below the selection.
    InsertTask {} = "insert_task";
    /// Insert a zero length marker below the selection.
    InsertMilestone {} = "insert_milestone";
    /// Insert a summary row with the selection nested under it.
    InsertSummary {} = "insert_summary";
    /// Add a named task at the bottom and leave it selected.
    AppendTask { name: String } = "append_task";
    /// Delete every selected row and its children.
    DeleteTasks {} = "delete_tasks";
    /// Push the selection one level deeper in the outline.
    Indent {} = "indent";
    /// Pull the selection one level back out.
    Outdent {} = "outdent";
    /// Move the selected block up past its previous sibling.
    MoveUp {} = "move_up";
    /// Move the selected block down past its next sibling.
    MoveDown {} = "move_down";
    /// Copy the selection to the clipboard the plan keeps for itself.
    CopyTasks {} = "copy_tasks";
    /// Copy the selection and delete it.
    CutTasks {} = "cut_tasks";
    /// Paste the clipboard in above the selection.
    PasteTasks {} = "paste_tasks";
    /// Open every summary row.
    ExpandAll {} = "expand_all";
    /// Close every summary row.
    CollapseAll {} = "collapse_all";

    // ---- links ----------------------------------------------------------

    /// Chain the selection finish to start, in the order it was selected.
    Link {} = "link";
    /// Take every link off the selected tasks, in both directions.
    Unlink {} = "unlink";
    /// Link one named row to another, replacing any link already between
    /// them. Lag is in working minutes, negative for a lead.
    SetLink { row: Row, predecessor: Row, kind: LinkType, lag_minutes: i64 } = "set_link";
    /// Take one named link off, leaving the rest alone.
    RemoveLink { row: Row, predecessor: Row } = "remove_link";

    // ---- fields ---------------------------------------------------------

    /// Type a value into one cell, exactly as if it had been typed in the grid.
    SetField { row: Row, field: Field, value: String } = "set_field";
    /// Mark the selection a percentage done. Summary rows roll up and are left.
    SetPercentComplete { percent: u8 } = "set_percent_complete";
    /// Put the selection under the scheduler's control, or take it out.
    SetTaskMode { mode: TaskMode } = "set_task_mode";
    /// Flip the selection between active and ignored by the scheduler.
    ToggleActive {} = "toggle_active";
    /// Drop constraints and pinned dates so the selection follows its links.
    RespectLinks {} = "respect_links";
    /// Copy the top selected row's value down the rest of the selection.
    FillDown { field: Field } = "fill_down";

    // ---- resources ------------------------------------------------------

    /// Add somebody to the resource sheet.
    AddResource { name: String } = "add_resource";
    /// Take somebody off the resource sheet and off every task they were on.
    DeleteResource { resource_row: Row } = "delete_resource";
    /// Book a named person onto a task. Units are a percentage, so 100 is
    /// full time and 50 is half.
    AssignResource { row: Row, name: String, units_percent: f64 } = "assign_resource";
    /// Change how much of somebody a task books, leaving the booking in place.
    SetAssignmentUnits { row: Row, name: String, units_percent: f64 } = "set_assignment_units";
    /// Take a named person off a task.
    UnassignResource { row: Row, name: String } = "unassign_resource";
    /// Type a value into one cell of the resource sheet.
    SetResourceField { resource_row: Row, field: ResourceField, value: String } = "set_resource_field";

    // ---- the plan as a whole ---------------------------------------------

    /// Record today's dates as the baseline to measure against.
    SetBaseline {} = "set_baseline";
    /// Throw the baseline away.
    ClearBaseline {} = "clear_baseline";
    /// Move the date the whole plan is scheduled from.
    SetProjectStart { date: NaiveDateTime } = "set_project_start";
    /// Push overbooked work later until nobody is asked for more hours than
    /// they have.
    Level {} = "level";
    /// Take back the delays levelling put in.
    ClearLeveling {} = "clear_leveling";
    /// Step back one change.
    Undo {} = "undo";
    /// Put back the change the last undo took away.
    Redo {} = "redo";
    /// Leave a message in the status bar, so a long script can say how far
    /// it has got.
    Note { message: String } = "note";
    /// What an edit no named command describes left different, as a patch
    /// (see [`crate::patch`]).
    Patch { change: crate::patch::Patch } = "patch";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shared_command_reads_back_as_itself() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 8, 17).unwrap().and_hms_opt(8, 0, 0).unwrap();
        let mut before = crate::Project::blank(date);
        before.push_task("Pour", crate::MINUTES_PER_DAY);
        let mut after = before.clone();
        after.tasks[0].priority = 900;
        let commands: Vec<Cmd> = vec![
            Cmd::SelectRows { from: Row(3), to: Row(7) },
            Cmd::AppendTask { name: "Draft the \"brief\"".into() },
            Cmd::SetLink { row: Row(5), predecessor: Row(3), kind: LinkType::SS, lag_minutes: -480 },
            Cmd::SetField { row: Row(2), field: Field::Duration, value: "5 days".into() },
            Cmd::SetTaskMode { mode: TaskMode::Auto },
            Cmd::AssignResource { row: Row(2), name: "Ada".into(), units_percent: 50.0 },
            Cmd::SetResourceField { resource_row: Row(1), field: ResourceField::Rate, value: "75".into() },
            Cmd::SetProjectStart { date },
            Cmd::Patch { change: crate::patch::Patch::between(&mut before, &mut after) },
            Cmd::Local(RawCall { name: "set_zoom".into(), args: vec!["Weeks".into()] }),
        ];
        let text = commands.iter().map(Cmd::to_script).collect::<Vec<_>>().join("\n");
        let read: Vec<Cmd> = script::parse(&text).expect("it wrote it");
        assert_eq!(read, commands);
    }

    #[test]
    fn a_name_nobody_knows_is_kept_as_a_raw_call_that_is_not_a_view_setting() {
        let read: Vec<Cmd> = script::parse("summon_the_moon(1);").expect("raw calls read anything");
        match &read[0] {
            Cmd::Local(call) => assert!(!call.is_view_only()),
            other => panic!("read as {other:?}"),
        }
    }
}

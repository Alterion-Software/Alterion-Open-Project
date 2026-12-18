//! Macros: recording what a planner did and doing it again.
//!
//! A macro here is a short script of commands from a fixed vocabulary. It is
//! not a scripting language: there are no variables, no arithmetic and no way
//! to reach the disk, the network or the process. That is a deliberate ceiling
//! rather than an unfinished floor. A plan file arrives by email as often as it
//! arrives from a colleague's hands, and a plan that can carry a macro has to
//! be a plan that is safe to open. Everything a macro can do is something the
//! planner could have done from the ribbon, and Undo takes all of it back.
//!
//! The pieces:
//!
//! * [`Cmd`] is the vocabulary, the replay engine and the recording format at
//!   once, generated from one table in `cmd.rs`.
//! * [`script`] turns a `Vec<Cmd>` into the text that gets stored, and back.
//! * [`run`] carries a script out against the plan as one step.
//!
//! The change log calls in here for every edit, written down as the command
//! that made it. The recorder (View > Macros) keeps the same commands while it
//! is on and stores them in the plan as a script, which `run` plays back.

pub mod cmd;
pub mod script;
// The Macro Security dialog, owned by the window and help work.
pub(crate) mod manager;
pub(crate) mod security;

use cmd::{Apply, Cmd};

use aop_core::Field;

use crate::state::ColumnKey;
use cmd::ScriptArg;

/// The version stamped into a script's header.
///
/// Bumped only when an old script would be read wrongly rather than merely
/// incompletely, because a reader that refuses a file it could have understood
/// is worse than one that skips a line it cannot.
pub const FORMAT_VERSION: u32 = 1;

/// Run a script against the plan, as a single step.
///
/// The whole run is one snapshot and one schedule, however many commands it
/// holds. Letting each command take its own would clone the entire project
/// per command and push the planner's real history off the undo stack, and
/// would run the critical path pass to the same wasted count.
///
/// A command that fails stops the run. What ran before it stays: the planner
/// can read how far it got from the count and undo the lot in one keystroke.
///
/// The whole run is one entry in the change log, naming the macro. The
/// commands inside it are not written down one by one: they were recorded when
/// somebody first did them by hand, and a log that counted them again would
/// say the work happened twice.
pub fn run(state: &mut crate::state::AppState, script: &str) -> Result<usize, MacroError> {
    // Macro Security has the first word: a plan's macros run only when the
    // Trust Center setting and the plan's standing allow it.
    security::may_run(state, script)?;
    let header = script::read_header(script);
    // A script from a newer build may use a command this one would read
    // differently, which is the only reason the format is ever bumped.
    if let Some(format) = header.format.filter(|&format| format > FORMAT_VERSION) {
        return Err(MacroError::NewerFormat { format });
    }
    let commands = script::parse(script)?;
    let name = header.name;
    let outcome = state.unrecorded(|state| {
        state.as_one_step(|state| {
            let mut done = 0usize;
            for command in &commands {
                match command.apply(state) {
                    Ok(()) => done += 1,
                    Err(error) => return Err((done, error)),
                }
            }
            Ok(done)
        })
    });

    // What actually ran, which is not always what was asked for. A run that
    // stopped part way leaves its earlier commands in the plan, so the entry
    // holds those and only those: the log has to replay to the plan that is
    // there, not to the one the script hoped for.
    let done = match &outcome {
        Ok(done) => *done,
        Err((done, _)) => *done,
    };
    if done > 0 {
        state.write_change(
            commands[..done]
                .iter()
                .map(Cmd::to_script)
                .collect::<Vec<String>>()
                .join("\n"),
            describe_run(name.as_deref(), done, commands.len()),
        );
    }

    outcome.map_err(|(done, error)| {
        // Saying where it stopped is the difference between a usable message
        // and one that just says something went wrong.
        MacroError::Stopped {
            after: done,
            reason: Box::new(error),
        }
    })
}

/// What the change log says about a run.
///
/// A run that stopped part way says so, because an entry that named the macro
/// alone would read as if the whole thing had been carried out.
fn describe_run(name: Option<&str>, done: usize, asked: usize) -> String {
    let named = match name {
        Some(name) if !name.trim().is_empty() => format!("the macro {}", name.trim()),
        _ => "a macro".to_string(),
    };
    if done == asked {
        format!("Ran {named}")
    } else {
        format!("Ran {done} of the {asked} commands in {named}")
    }
}

/// Everything that can go wrong reading or running a macro.
///
/// One type rather than a parse error and a run error, because the planner sees
/// one thing go wrong and wants one message about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacroError {
    /// A run stopped part way. `after` is how many commands had already been
    /// carried out, so the planner can be told where it got to.
    Stopped {
        after: usize,
        reason: Box<MacroError>,
    },
    /// The script text stopped making sense on this line.
    Syntax { line: usize, message: String },
    /// The script says it was written in a later format than this build reads.
    NewerFormat { format: u32 },
    /// Rows are numbered from 1 the way the ID column shows them.
    RowsCountFromOne,
    NoSuchRow {
        row: u32,
        rows: usize,
    },
    NoSuchResource {
        name: String,
    },
    NothingSelected,
    NeedsTwoRows,
    ClipboardEmpty,
    NothingToUndo,
    NothingToRedo,
    SelfLink {
        row: u32,
    },
    /// The scheduler would not accept the link, so it was rolled back.
    LinkRefused {
        predecessor: u32,
        successor: u32,
    },
    /// The state undid the change itself and explained why.
    Refused {
        what: String,
        why: String,
    },
    /// The field exists but no cell writes it.
    FieldNotWritable {
        field: Field,
    },
    FieldNotFillable {
        field: Field,
    },
    ValueNotUnderstood {
        field: Field,
        value: String,
    },
    PercentOutOfRange {
        percent: u8,
    },
    CannotGroupBy {
        field: Field,
    },
    ColumnAlreadyShown {
        field: ColumnKey,
    },
    ColumnNotShown {
        field: ColumnKey,
    },
    /// The table always shows something.
    LastColumn,
}

impl MacroError {
    pub(crate) fn syntax(line: usize, message: impl Into<String>) -> MacroError {
        MacroError::Syntax {
            line,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for MacroError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MacroError::Stopped { after, reason } => {
                let done = if *after == 1 {
                    "1 command ran".to_string()
                } else {
                    format!("{after} commands ran")
                };
                write!(
                    f,
                    "The macro stopped part way: {done} before it did. {reason}\n\n\
                     Undo puts the whole run back in one step."
                )
            }
            MacroError::Syntax { line, message } => write!(f, "Line {line}: {message}"),
            MacroError::NewerFormat { format } => write!(
                f,
                "This macro was written in format {format}, by a newer version of Alterion Open \
                 Project than this one; update to run it"
            ),
            MacroError::RowsCountFromOne => {
                write!(f, "Rows are numbered from 1, the way the ID column shows them")
            }
            MacroError::NoSuchRow { row, rows } => {
                write!(f, "There is no row {row}; the plan has {rows} row(s)")
            }
            MacroError::NoSuchResource { name } => write!(f, "There is no resource called {name}"),
            MacroError::NothingSelected => write!(f, "Nothing is selected"),
            MacroError::NeedsTwoRows => write!(f, "This needs two or more rows selected"),
            MacroError::ClipboardEmpty => write!(f, "There is nothing to paste"),
            MacroError::NothingToUndo => write!(f, "There is nothing left to undo"),
            MacroError::NothingToRedo => write!(f, "There is nothing to redo"),
            MacroError::SelfLink { row } => write!(f, "Row {row} cannot wait on itself"),
            MacroError::LinkRefused {
                predecessor,
                successor,
            } => write!(
                f,
                "Linking row {predecessor} to row {successor} would make a loop"
            ),
            MacroError::Refused { what, why } => write!(f, "{what}: {why}"),
            MacroError::FieldNotWritable { field } => {
                write!(f, "{} is worked out rather than typed in", field.label())
            }
            MacroError::FieldNotFillable { field } => {
                write!(f, "{} cannot be filled down", field.label())
            }
            MacroError::ValueNotUnderstood { field, value } => {
                write!(f, "{value} is not a {}", field.label())
            }
            MacroError::PercentOutOfRange { percent } => {
                write!(f, "{percent}% is more than complete")
            }
            MacroError::CannotGroupBy { field } => {
                write!(f, "Rows cannot be grouped by {}", field.label())
            }
            MacroError::ColumnAlreadyShown { field } => {
                write!(f, "The {} column is already shown", field.render())
            }
            MacroError::ColumnNotShown { field } => {
                write!(f, "The {} column is not shown", field.render())
            }
            MacroError::LastColumn => write!(f, "The table has to show at least one column"),
        }
    }
}

impl std::error::Error for MacroError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::cmd::{Apply, Row, ViewCmd, ViewOption};
    use crate::state::AppState;

    #[test]
    fn a_recorded_macro_is_kept_in_the_plan_and_plays_back() {
        let mut state = plan_of(&["Phase", "Design", "Build"]);
        state.start_recording();
        assert!(state.is_recording());
        state.select(1);
        state.indent_selected();
        state.stop_recording();
        state.write_unscripted();
        assert!(!state.is_recording());
        assert_eq!(state.macro_names(), vec!["Macro1".to_string()]);

        let mut other = plan_of(&["Phase", "Design", "Build"]);
        other.project.macros = state.project.macros.clone();
        other.run_macro(0);
        assert_eq!(other.project.tasks[1].outline_level, 1, "the indent came across");
        assert!(other.dialog.is_none());
    }

    #[test]
    fn a_misspelt_command_is_answered_with_the_one_it_was_probably() {
        let error = script::parse("selectrow(1);").expect_err("not a command");
        assert!(error.to_string().contains("did you mean select_row?"), "{error}");
        let error = script::parse("summon_the_moon();").expect_err("not a command");
        assert!(!error.to_string().contains("did you mean"), "{error}");
    }

    /// The log entries a shared plan is replayed from, one script each, in
    /// the shapes the desktop writes them: selection and edit in one entry,
    /// view settings, and a patch for an edit no command names.
    fn log_of_a_working_session() -> Vec<String> {
        let mut entries: Vec<String> = [
            "append_task(\"Design\");",
            "append_task(\"Build\");",
            "append_task(\"Test\");",
            "append_task(\"Ship\");",
            "select_rows(1, 4);\nlink();",
            "set_field(2, Duration, \"3 days\");",
            "set_field(1, Name, \"Design the thing\");",
            "set_field(4, Predecessors, \"2FS+1d\");",
            "add_resource(\"Ada\");",
            "add_resource(\"Grace\");",
            "assign_resource(2, \"Ada\", 50);",
            "assign_resource(3, \"Grace\", 100);",
            "set_assignment_units(3, \"Grace\", 75);",
            "unassign_resource(2, \"Ada\");",
            "select_row(3);\nset_percent_complete(40);",
            "set_link(3, 1, SS, 480);",
            "remove_link(4, 3);",
            "set_zoom(Weeks);",
            "select_row(1);\ninsert_task();",
            "set_field(2, Name, \"Scope\");",
            "select_row(5);\nmove_up();",
            "select_row(3);\nindent();",
            "select_row(4);\nset_task_mode(Manual);",
            "set_project_start(\"2026-03-09 08:00\");",
            "set_field(5, Start, \"2026-03-20\");",
            "select_rows(2, 3);\ntoggle_active();\ntoggle_active();",
            "select_row(4);\nrespect_links();",
            "clear_selection();\ninsert_milestone();",
            "select_row(2);\ninsert_summary();",
            "collapse_all();",
            "expand_all();",
            "select_row(6);\ndelete_tasks();",
            "set_baseline();",
        ]
        .iter()
        .map(|entry| entry.to_string())
        .collect();

        // An edit no command names, travelling as what it left different.
        let mut before = AppState::new().project;
        let mut session_plan = before.clone();
        aop_core::command::replay::replay_entries(&mut session_plan, entries.iter().map(String::as_str));
        before = session_plan.clone();
        let mut after = session_plan;
        after.tasks[0].priority = 900;
        after.tasks[1].notes = "Agreed on site".into();
        entries.push(
            Cmd::Patch { change: aop_core::patch::Patch::between(&mut before, &mut after) }.to_script(),
        );
        entries.push("select_row(1);\nunlink();".into());
        entries
    }

    #[test]
    fn a_server_replaying_the_log_without_a_screen_has_the_plan_this_copy_has() {
        let entries = log_of_a_working_session();

        // This copy, replaying the entries the way it replays a collaborator's.
        let mut desktop = AppState::new();
        let start = desktop.project.clone();
        for entry in &entries {
            let commands = script::parse(entry).expect("every entry reads");
            desktop.unrecorded(|state| {
                state.as_one_step(|state| {
                    for command in &commands {
                        if command.apply(state).is_err() {
                            break;
                        }
                    }
                })
            });
            desktop.reschedule();
        }

        // A copy with nothing on screen, as a server keeps it.
        let mut server = start;
        let (done, error) =
            aop_core::command::replay::replay_entries(&mut server, entries.iter().map(String::as_str));
        assert_eq!(error, None);
        assert_eq!(done, entries.len());

        assert_eq!(server.tasks.len(), desktop.project.tasks.len());
        for (theirs, ours) in server.tasks.iter().zip(&desktop.project.tasks) {
            assert_eq!(theirs, ours, "task {} ({}) differs", ours.id, ours.name);
        }
        assert_eq!(server.links, desktop.project.links);
        assert_eq!(
            serde_json::to_value(&server.resources).expect("resources serialise"),
            serde_json::to_value(&desktop.project.resources).expect("resources serialise"),
        );
        assert_eq!(server.start_date, desktop.project.start_date);

        // And the session did what it says, so the comparison is of a plan
        // that was worked on rather than of two copies that both gave up.
        let plan = &desktop.project;
        assert!(plan.tasks.iter().any(|t| t.name == "Scope"));
        assert!(plan.tasks.iter().any(|t| t.notes == "Agreed on site"));
        assert!(plan.tasks.iter().any(|t| t.duration_minutes == 0), "the milestone");
        assert_eq!(plan.resources.len(), 2);
        assert!(!plan.links.is_empty());
    }

    fn plan_of(names: &[&str]) -> AppState {
        let mut state = AppState::new();
        for name in names {
            state.append_task(name);
        }
        state.reschedule();
        state
    }

    #[test]
    fn a_recording_writes_a_body_that_reads_back_as_what_was_recorded() {
        let recorded = vec![
            Cmd::SelectRows {
                from: Row(3),
                to: Row(7),
            },
            Cmd::Indent {},
            Cmd::SetPercentComplete { percent: 50 },
        ];
        let body = script::to_script(
            "Indent_And_Half_Done",
            "Indents tasks 3 to 7 and marks them half complete.",
            &recorded,
        );
        assert_eq!(script::parse(&body).expect("it wrote it"), recorded);
        let header = script::read_header(&body);
        assert_eq!(header.name.as_deref(), Some("Indent_And_Half_Done"));
        assert_eq!(header.format, Some(FORMAT_VERSION));
    }

    #[test]
    fn running_a_macro_does_what_the_script_says() {
        let mut state = plan_of(&["Phase", "Design", "Build", "Ship"]);
        let body = script::to_script(
            "Indent_The_Middle",
            "Nests the middle two rows under the first.",
            &[
                Cmd::SelectRows {
                    from: Row(2),
                    to: Row(3),
                },
                Cmd::Indent {},
                Cmd::SetPercentComplete { percent: 50 },
            ],
        );

        run(&mut state, &body).expect("every line should run");

        assert_eq!(state.project.tasks[1].outline_level, 1);
        assert_eq!(state.project.tasks[2].outline_level, 1);
        assert_eq!(state.project.tasks[1].percent_complete, 50);
        // Row 4 was never selected, so it is untouched.
        assert_eq!(state.project.tasks[3].outline_level, 0);
        assert_eq!(state.project.tasks[3].percent_complete, 0);
    }

    #[test]
    fn a_script_from_a_newer_build_is_refused_before_anything_runs() {
        let mut state = plan_of(&["Phase", "Design"]);
        let body = format!("// format: {}\nselect_row(2);\nindent();\n", FORMAT_VERSION + 1);
        let error = run(&mut state, &body).expect_err("too new");
        assert_eq!(error, MacroError::NewerFormat { format: FORMAT_VERSION + 1 });
        assert_eq!(state.project.tasks[1].outline_level, 0);
    }

    #[test]
    fn a_replayed_script_is_one_entry_naming_the_macro() {
        // Every command in a macro was recorded when somebody first did it by
        // hand. Writing them down again on replay would say the plan was
        // edited twice as often as it was.
        let mut state = plan_of(&["Phase", "Design", "Build"]);
        state.user_name = "Ada".to_string();
        let before = state.project.history.len();
        let body = script::to_script(
            "Indent_The_Middle",
            "Nests the middle rows.",
            &[
                Cmd::SelectRows {
                    from: Row(2),
                    to: Row(3),
                },
                Cmd::Indent {},
            ],
        );

        let done = run(&mut state, &body).expect("both lines run");

        assert_eq!(done, 2);
        let log = state.project.history.changes();
        assert_eq!(
            log.len(),
            before + 1,
            "a replay is one entry, not one for every command it carried out"
        );
        let entry = log.last().expect("the run recorded one");
        assert_eq!(entry.summary, "Ran the macro Indent_The_Middle");
        assert_eq!(entry.author, "Ada");
        assert_eq!(
            entry.command_count(),
            2,
            "and it keeps what it ran, so the entry replays"
        );
    }

    #[test]
    fn a_run_that_stops_part_way_records_only_what_ran() {
        // What is in the plan is the first command, so that is what the entry
        // has to hold: a log that replayed to a plan nobody ever had is worse
        // than one that is short.
        let mut state = plan_of(&["Phase", "Design"]);
        let before = state.project.history.len();

        let error = run(&mut state, "select_row(1);\nselect_row(9);\n")
            .expect_err("there is no row 9");
        assert!(matches!(error, MacroError::Stopped { after: 1, .. }), "{error}");

        let entry = state
            .project
            .history
            .changes()
            .last()
            .expect("one command ran, so there is an entry");
        assert_eq!(state.project.history.len(), before + 1);
        assert_eq!(entry.command_count(), 1);
        assert_eq!(entry.summary, "Ran 1 of the 2 commands in a macro");
    }

    #[test]
    fn a_script_with_a_typo_anywhere_in_it_changes_nothing() {
        // Everything is read before anything runs, so the plan is not left
        // halfway through a macro that was never going to finish.
        let mut state = plan_of(&["Phase", "Design", "Build"]);
        let before = state.project.tasks[1].outline_level;
        let error = run(&mut state, "select_rows(2, 3);\nindent();\nsummon_the_moon();\n")
            .expect_err("the third line is wrong");
        assert!(matches!(error, MacroError::Syntax { line: 3, .. }), "{error}");
        assert_eq!(state.project.tasks[1].outline_level, before);
    }

    #[test]
    fn everything_a_macro_did_comes_back_with_one_undo_per_command() {
        let mut state = plan_of(&["Phase", "Design", "Build"]);
        let levels: Vec<u16> = state
            .project
            .tasks
            .iter()
            .map(|task| task.outline_level)
            .collect();

        Cmd::SelectRows {
            from: Row(2),
            to: Row(3),
        }
        .apply(&mut state)
        .expect("rows 2 and 3 exist");
        Cmd::Indent {}.apply(&mut state).expect("both can indent");

        Cmd::Undo {}.apply(&mut state).expect("indent checkpointed");
        let after: Vec<u16> = state
            .project
            .tasks
            .iter()
            .map(|task| task.outline_level)
            .collect();
        assert_eq!(after, levels, "one undo should take the whole command back");
    }

    #[test]
    fn a_row_a_planner_can_see_is_the_row_the_macro_changes() {
        // Row 3 on screen is `tasks[2]`. Getting this wrong once would put the
        // whole vocabulary one out.
        let mut state = plan_of(&["One", "Two", "Three", "Four"]);
        Cmd::SelectRow { row: Row(3) }
            .apply(&mut state)
            .expect("row 3 exists");
        assert_eq!(state.selection, vec![2]);
        assert_eq!(state.project.tasks[2].name, "Three");
        assert_eq!(Field::Id.value(&state.project, 2, "%Y-%m-%d"), "3");
    }

    #[test]
    fn row_zero_is_a_mistake_rather_than_the_first_row() {
        let mut state = plan_of(&["One", "Two"]);
        let error = Cmd::SelectRow { row: Row(0) }
            .apply(&mut state)
            .expect_err("there is no row 0");
        assert_eq!(error, MacroError::RowsCountFromOne);
    }

    #[test]
    fn a_command_that_needs_a_selection_says_so_rather_than_doing_nothing() {
        let mut state = plan_of(&["One", "Two"]);
        state.selection.clear();
        assert_eq!(
            Cmd::Indent {}.apply(&mut state),
            Err(MacroError::NothingSelected)
        );
    }

    #[test]
    fn linking_a_row_to_itself_is_refused_before_the_scheduler_sees_it() {
        let mut state = plan_of(&["One", "Two"]);
        let error = Cmd::SetLink {
            row: Row(1),
            predecessor: Row(1),
            kind: aop_core::LinkType::FS,
            lag_minutes: 0,
        }
        .apply(&mut state)
        .expect_err("a task cannot wait on itself");
        assert_eq!(error, MacroError::SelfLink { row: 1 });
    }

    #[test]
    fn a_link_that_would_make_a_loop_comes_back_as_an_error_not_a_dialog() {
        let mut state = plan_of(&["One", "Two"]);
        Cmd::SetLink {
            row: Row(2),
            predecessor: Row(1),
            kind: aop_core::LinkType::FS,
            lag_minutes: 0,
        }
        .apply(&mut state)
        .expect("one then two is fine");

        let error = Cmd::SetLink {
            row: Row(1),
            predecessor: Row(2),
            kind: aop_core::LinkType::FS,
            lag_minutes: 0,
        }
        .apply(&mut state)
        .expect_err("that closes the loop");

        // A script has nobody to click OK, so the message box must not be left
        // standing where the next command would trip over it.
        assert!(state.dialog.is_none(), "a macro left a dialog on screen");
        assert!(matches!(
            error,
            MacroError::Refused { .. } | MacroError::LinkRefused { .. }
        ));
    }

    #[test]
    fn a_field_the_grid_cannot_type_into_is_refused_by_name() {
        let mut state = plan_of(&["One"]);
        let error = Cmd::SetField {
            row: Row(1),
            field: Field::TotalSlack,
            value: "3 days".to_string(),
        }
        .apply(&mut state)
        .expect_err("slack is worked out");
        assert_eq!(
            error,
            MacroError::FieldNotWritable {
                field: Field::TotalSlack
            }
        );
    }

    #[test]
    fn a_value_the_cell_would_throw_away_is_refused_rather_than_ignored() {
        let mut state = plan_of(&["One"]);
        let error = Cmd::SetField {
            row: Row(1),
            field: Field::Duration,
            value: "a fortnight".to_string(),
        }
        .apply(&mut state)
        .expect_err("that is not a duration");
        assert!(matches!(error, MacroError::ValueNotUnderstood { .. }), "{error}");
    }

    #[test]
    fn a_field_that_can_be_typed_into_is_typed_into() {
        let mut state = plan_of(&["One"]);
        Cmd::SetField {
            row: Row(1),
            field: Field::Name,
            value: "Renamed".to_string(),
        }
        .apply(&mut state)
        .expect("names are typed in");
        assert_eq!(state.project.tasks[0].name, "Renamed");
    }

    #[test]
    fn booking_somebody_who_is_not_on_the_sheet_is_an_error() {
        let mut state = plan_of(&["One"]);
        let error = Cmd::AssignResource {
            row: Row(1),
            name: "Nobody".to_string(),
            units_percent: 100.0,
        }
        .apply(&mut state)
        .expect_err("nobody by that name");
        assert!(matches!(error, MacroError::NoSuchResource { .. }), "{error}");
    }

    #[test]
    fn units_are_written_as_a_percentage_and_stored_as_a_fraction() {
        let mut state = plan_of(&["One"]);
        Cmd::AddResource {
            name: "Ada".to_string(),
        }
        .apply(&mut state)
        .expect("a new resource");
        Cmd::AssignResource {
            row: Row(1),
            name: "Ada".to_string(),
            units_percent: 50.0,
        }
        .apply(&mut state)
        .expect("Ada is on the sheet");

        let units = state.project.tasks[0].assignments[0].units;
        assert!((units - 0.5).abs() < f64::EPSILON, "{units} should be 0.5");
    }

    #[test]
    fn a_field_nothing_can_be_grouped_by_is_refused() {
        let mut state = plan_of(&["One"]);
        let error = ViewCmd::GroupBy {
            field: Some(Field::Notes),
        }
        .apply(&mut state)
        .expect_err("no banding by notes");
        assert_eq!(error, MacroError::CannotGroupBy { field: Field::Notes });
    }

    #[test]
    fn group_by_none_takes_the_banding_off_again() {
        let mut state = plan_of(&["One"]);
        ViewCmd::GroupBy {
            field: Some(Field::Duration),
        }
        .apply(&mut state)
        .expect("duration bands");
        assert!(state.group_by.is_some());
        ViewCmd::GroupBy { field: None }
            .apply(&mut state)
            .expect("and off again");
        assert!(state.group_by.is_none());
    }

    #[test]
    fn a_column_is_inserted_at_the_position_the_planner_counted_to() {
        let mut state = plan_of(&["One"]);
        let cost = ColumnKey::Core(Field::Cost);
        ViewCmd::ShowColumn { field: cost, at: Row(1) }.apply(&mut state).expect("first position");
        assert_eq!(state.columns[0].key, cost);

        let error = ViewCmd::ShowColumn { field: cost, at: Row(1) }
            .apply(&mut state)
            .expect_err("it is already there");
        assert_eq!(error, MacroError::ColumnAlreadyShown { field: cost });

        ViewCmd::HideColumn { field: cost }.apply(&mut state).expect("and off again");
        assert!(!state.columns.iter().any(|c| c.key == cost));
    }

    #[test]
    fn a_task_field_column_does_not_stand_in_for_indicators() {
        // A column of a field `Field` does not list used to carry Indicators
        // as a placeholder, so with one on screen the real Indicators column
        // was refused as already shown, and hiding the task field hid
        // Indicators on replay.
        let mut state = plan_of(&["One"]);
        let indicators = ColumnKey::Core(Field::Indicators);
        let priority = ColumnKey::Task(crate::taskfields::TaskField::Priority);
        state.columns.retain(|c| c.key != indicators);
        state.insert_column(1, priority);
        state.insert_column(1, indicators);
        assert!(state.columns.iter().any(|c| c.key == indicators));
        assert!(state.columns.iter().any(|c| c.key == priority));

        ViewCmd::HideColumn { field: priority }.apply(&mut state).expect("the task field goes");
        assert!(state.columns.iter().any(|c| c.key == indicators), "and Indicators stays");
    }

    #[test]
    fn every_column_key_has_a_script_name_of_its_own() {
        let keys = Field::ALL
            .into_iter()
            .map(ColumnKey::Core)
            .chain(crate::taskfields::TaskField::every().into_iter().map(ColumnKey::Task));
        for key in keys {
            assert_eq!(ColumnKey::parse(&key.render()), Ok(key), "{}", key.render());
        }
    }

    #[test]
    fn a_view_setting_is_a_view_setting_and_leaves_the_plan_alone() {
        // A fresh plan has nothing behind it, which is what makes the last
        // assertion mean anything.
        let mut state = AppState::new();
        ViewCmd::SetViewOption {
            option: ViewOption::CriticalPath,
            on: true,
        }
        .apply(&mut state)
        .expect("a flag");
        assert!(state.show_critical);
        assert!(!state.can_undo(), "a view setting is not an undo step");
        assert!(!state.dirty, "a view setting does not make the plan unsaved");
    }
}

//! Carrying commands out against a plan with nothing on screen.
//!
//! The desktop application carries a command out against its whole state:
//! the plan, the selection, the open cell, the status bar. A copy of the plan
//! that draws nothing, a server keeping the plan current for its web views,
//! needs the part of that which changes the plan and nothing else. That is
//! what [`Session`] is: a plan and a selection, and the plan edits of the
//! vocabulary written against the model the way the application writes them.
//!
//! The two have to agree, or the server and the desktop hold different plans
//! after the same log. The desktop application's tests replay the same
//! commands through both and compare the plans, so a change to one that the
//! other does not follow fails there rather than in somebody's project.
//!
//! Not every command is here. A few depend on settings that belong to one
//! person's copy (how levelling is tuned, what is on the clipboard, what an
//! undo goes back to), so no other copy can know what they did. Those answer
//! [`ReplayError::Unsupported`], and the caller has to get a whole plan from a
//! copy that did run them rather than guess.

use crate::model::{Link, Project, TaskMode};
use crate::{ConstraintType, Field};

use super::script::{self, ScriptError};
use super::{Cmd, LocalCommand, RawCall, RowError};

/// Why a command could not be carried out here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayError {
    /// The entry's text is not a script this build reads.
    Script(ScriptError),
    /// A command whose effect depends on something only the copy that ran it
    /// knows. Nothing after it can be replayed honestly either.
    Unsupported(String),
    /// The command was understood and did not apply to this plan, the way it
    /// would not have applied on the desktop: a row that is not there, a
    /// selection that is empty. What ran before it in the entry stays, as it
    /// does on the desktop.
    Refused { command: String, why: String },
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReplayError::Script(error) => write!(f, "the entry could not be read: {error}"),
            ReplayError::Unsupported(name) => write!(f, "{name} can only be replayed by the copy that ran it"),
            ReplayError::Refused { command, why } => write!(f, "{command} did not apply: {why}"),
        }
    }
}

impl std::error::Error for ReplayError {}

/// A plan and a selection: everything a command needs that is not on screen.
pub struct Session<'a> {
    pub project: &'a mut Project,
    /// Selected rows, in the order they were selected, as the desktop keeps
    /// them. The first is the primary row.
    pub selection: Vec<usize>,
}

impl<'a> Session<'a> {
    pub fn new(project: &'a mut Project) -> Self {
        Session { project, selection: Vec::new() }
    }

    /// Carry out one log entry's script. Gives back how many commands ran.
    ///
    /// Commands run in order and the first that fails stops the entry, with
    /// the ones before it kept, which is what the desktop does with an entry
    /// it replays.
    pub fn run_script(&mut self, text: &str) -> Result<usize, ReplayError> {
        let commands: Vec<Cmd<RawCall>> = script::parse(text).map_err(ReplayError::Script)?;
        let mut done = 0;
        for command in &commands {
            self.apply(command)?;
            done += 1;
        }
        Ok(done)
    }

    /// Carry out one command.
    pub fn apply<L: LocalCommand + ViewOnly>(&mut self, command: &Cmd<L>) -> Result<(), ReplayError> {
        let name = command.fn_name().to_string();
        let refused = |why: String| ReplayError::Refused { command: name.clone(), why };
        let row_refused = |error: RowError| match error {
            RowError::CountsFromOne => refused("rows are numbered from 1".into()),
            RowError::NoSuchRow { row, rows } => refused(format!("there is no row {row}; the plan has {rows}")),
        };
        let len = self.project.tasks.len();
        match command {
            // ---- selection ------------------------------------------------
            Cmd::SelectRow { row } => {
                let index = row.index(len).map_err(row_refused)?;
                self.select(index);
            }
            Cmd::SelectRows { from, to } => {
                let first = from.index(len).map_err(row_refused)?;
                let last = to.index(len).map_err(row_refused)?;
                self.select(first);
                self.extend_selection(last);
            }
            Cmd::ToggleRow { row } => {
                let index = row.index(len).map_err(row_refused)?;
                match self.selection.iter().position(|&i| i == index) {
                    Some(at) => {
                        self.selection.remove(at);
                    }
                    None => self.selection.push(index),
                }
            }
            Cmd::SelectAll {} => self.selection = (0..len).collect(),
            Cmd::ClearSelection {} => self.selection.clear(),

            // ---- outline and structure ------------------------------------
            Cmd::InsertTask {} => {
                let at = self.below_primary();
                let id = self.project.insert_task(at, "");
                if let Some(task) = self.project.task_mut(id) {
                    task.mode = TaskMode::Auto;
                }
                self.adopt_new_task(at);
                self.select(at);
            }
            Cmd::AppendTask { name } => {
                let at = len;
                let id = self.project.insert_task(at, name.as_str());
                if let Some(task) = self.project.task_mut(id) {
                    task.estimated = false;
                }
                self.adopt_new_task(at);
                self.select(at);
            }
            Cmd::InsertMilestone {} => {
                let at = self.below_primary();
                let id = self.project.insert_task(at, "New milestone");
                if let Some(task) = self.project.task_mut(id) {
                    task.duration_minutes = 0;
                    task.estimated = false;
                }
                self.adopt_new_task(at);
                self.select(at);
            }
            Cmd::InsertSummary {} => {
                let at = self.selection.first().copied().unwrap_or(len);
                let rows = self.ordered_selection();
                let id = self.project.insert_task(at, "New summary task");
                let options = self.project.options.clone();
                if let Some(task) = self.project.task_mut(id) {
                    task.estimated = false;
                    crate::schedule::apply_new_task_defaults(&options, task);
                }
                let shifted: Vec<usize> =
                    if rows.is_empty() { vec![at + 1] } else { rows.iter().map(|&r| r + 1).collect() };
                if shifted.iter().all(|&r| r < self.project.tasks.len()) {
                    for &row in &shifted {
                        self.project.indent(row);
                    }
                }
                self.select(at);
            }
            Cmd::DeleteTasks {} => {
                self.require_selection(&name)?;
                let mut rows = self.ordered_selection();
                rows.reverse();
                for row in rows {
                    crate::schedule::autolink_out_of_chain(self.project, row);
                    self.project.delete_task(row);
                }
                self.clamp_selection();
            }
            Cmd::Indent {} => {
                self.require_selection(&name)?;
                for row in self.ordered_selection() {
                    self.project.indent(row);
                }
            }
            Cmd::Outdent {} => {
                self.require_selection(&name)?;
                for row in self.ordered_selection() {
                    self.project.outdent(row);
                }
            }
            Cmd::MoveUp {} => {
                self.require_selection(&name)?;
                self.move_selected(-1);
            }
            Cmd::MoveDown {} => {
                self.require_selection(&name)?;
                self.move_selected(1);
            }
            Cmd::ExpandAll {} => self.project.tasks.iter_mut().for_each(|task| task.collapsed = false),
            Cmd::CollapseAll {} => self.project.tasks.iter_mut().for_each(|task| task.collapsed = true),
            // What is on a clipboard is only on the copy that copied it.
            Cmd::CopyTasks {} | Cmd::CutTasks {} | Cmd::PasteTasks {} => return Err(ReplayError::Unsupported(name)),

            // ---- links ------------------------------------------------------
            Cmd::Link {} => {
                if self.selection.len() < 2 {
                    return Err(refused("it needs two or more rows selected".into()));
                }
                let ids: Vec<_> =
                    self.selection.iter().filter_map(|&i| self.project.tasks.get(i).map(|t| t.id)).collect();
                for pair in ids.windows(2) {
                    self.project.add_link(Link::finish_to_start(pair[0], pair[1]));
                }
            }
            Cmd::Unlink {} => {
                self.require_selection(&name)?;
                let ids: Vec<_> = self
                    .ordered_selection()
                    .iter()
                    .filter_map(|&i| self.project.tasks.get(i).map(|t| t.id))
                    .collect();
                for id in ids {
                    self.project.unlink_all(id);
                }
            }
            Cmd::SetLink { row, predecessor, kind, lag_minutes } => {
                let successor_index = row.index(len).map_err(row_refused)?;
                let predecessor_index = predecessor.index(len).map_err(row_refused)?;
                if successor_index == predecessor_index {
                    return Err(refused(format!("row {} cannot be linked to itself", row.0)));
                }
                let predecessor_id = self.project.tasks[predecessor_index].id;
                let successor_id = self.project.tasks[successor_index].id;
                self.project.unlink(predecessor_id, successor_id);
                self.project.links.push(Link {
                    predecessor: predecessor_id,
                    successor: successor_id,
                    kind: *kind,
                    lag_minutes: *lag_minutes,
                    ..Default::default()
                });
            }
            Cmd::RemoveLink { row, predecessor } => {
                let successor_index = row.index(len).map_err(row_refused)?;
                let predecessor_index = predecessor.index(len).map_err(row_refused)?;
                let predecessor_id = self.project.tasks[predecessor_index].id;
                let successor_id = self.project.tasks[successor_index].id;
                self.project.unlink(predecessor_id, successor_id);
            }

            // ---- fields -----------------------------------------------------
            Cmd::SetField { row, field, value } => {
                let index = row.index(len).map_err(row_refused)?;
                self.set_field(index, *field, value).map_err(refused)?;
            }
            Cmd::SetPercentComplete { percent } => {
                self.require_selection(&name)?;
                if *percent > 100 {
                    return Err(refused(format!("{percent}% is more than done")));
                }
                for row in self.ordered_selection() {
                    if self.project.is_summary(row) {
                        continue;
                    }
                    if let Some(task) = self.project.tasks.get_mut(row) {
                        task.percent_complete = *percent;
                    }
                }
            }
            Cmd::SetTaskMode { mode } => {
                self.require_selection(&name)?;
                for row in self.ordered_selection() {
                    if let Some(task) = self.project.tasks.get_mut(row) {
                        let start = task.scheduled.start;
                        task.mode = *mode;
                        task.manual_start = match mode {
                            TaskMode::Manual => Some(start),
                            TaskMode::Auto => None,
                        };
                    }
                }
            }
            Cmd::ToggleActive {} => {
                self.require_selection(&name)?;
                for row in self.ordered_selection() {
                    if let Some(task) = self.project.tasks.get_mut(row) {
                        task.active = !task.active;
                    }
                }
            }
            Cmd::RespectLinks {} => {
                self.require_selection(&name)?;
                for row in self.ordered_selection() {
                    if let Some(task) = self.project.tasks.get_mut(row) {
                        task.mode = TaskMode::Auto;
                        task.constraint = ConstraintType::AsSoonAsPossible;
                        task.constraint_date = None;
                        task.manual_start = None;
                    }
                }
            }
            // Which cell the fill starts from is the desktop's last click.
            Cmd::FillDown { .. } => return Err(ReplayError::Unsupported(name)),

            // ---- resources --------------------------------------------------
            Cmd::AddResource { name: person } => {
                let id = self.project.add_resource(person.as_str());
                let options = self.project.options.clone();
                if let Some(resource) = self.project.resources.iter_mut().find(|r| r.id == id) {
                    crate::schedule::apply_new_resource_defaults(&options, resource);
                }
            }
            Cmd::DeleteResource { resource_row } => {
                let index = resource_row.index(self.project.resources.len()).map_err(row_refused)?;
                let id = self.project.resources[index].id;
                self.project.delete_resource(id);
            }
            Cmd::AssignResource { row, name: person, units_percent } => {
                let index = row.index(len).map_err(row_refused)?;
                let resource = self.resource_named(person).ok_or_else(|| refused(format!("there is no resource called {person}")))?;
                let units = *units_percent / 100.0;
                let task = &mut self.project.tasks[index];
                match task.assignments.iter_mut().find(|a| a.resource == resource) {
                    Some(existing) => existing.units = units,
                    None => task.assignments.push(crate::Assignment { resource, units, ..Default::default() }),
                }
            }
            Cmd::SetAssignmentUnits { row, name: person, units_percent } => {
                let index = row.index(len).map_err(row_refused)?;
                let resource = self.resource_named(person).ok_or_else(|| refused(format!("there is no resource called {person}")))?;
                if let Some(existing) = self.project.tasks[index].assignments.iter_mut().find(|a| a.resource == resource) {
                    existing.units = *units_percent / 100.0;
                }
            }
            Cmd::UnassignResource { row, name: person } => {
                let index = row.index(len).map_err(row_refused)?;
                let resource = self.resource_named(person).ok_or_else(|| refused(format!("there is no resource called {person}")))?;
                self.project.tasks[index].assignments.retain(|a| a.resource != resource);
            }
            // The resource sheet's cell editing reads the desktop's display
            // settings for rates and units.
            Cmd::SetResourceField { .. } => return Err(ReplayError::Unsupported(name)),

            // ---- the plan as a whole ------------------------------------------
            Cmd::SetBaseline {} => self.project.set_baseline(),
            Cmd::ClearBaseline {} => self.project.clear_baseline(),
            Cmd::SetProjectStart { date } => self.project.start_date = *date,
            // Levelling is tuned per copy, and an undo goes back to whatever
            // that copy last did.
            Cmd::Level {} | Cmd::Undo {} | Cmd::Redo {} => return Err(ReplayError::Unsupported(name)),
            Cmd::ClearLeveling {} => {
                crate::leveling::clear_leveling(self.project);
            }
            Cmd::Note { .. } => {}
            Cmd::Patch { change } => change.apply(self.project).map_err(|why| refused(why.to_string()))?,
            Cmd::Local(local) => {
                if !local.is_view_only() {
                    return Err(ReplayError::Unsupported(name));
                }
            }
        }
        Ok(())
    }

    // ---- the desktop's selection rules, without a screen -------------------

    fn select(&mut self, index: usize) {
        self.selection = vec![index];
    }

    fn extend_selection(&mut self, index: usize) {
        let Some(&anchor) = self.selection.first() else {
            self.select(index);
            return;
        };
        let (lo, hi) = if anchor <= index { (anchor, index) } else { (index, anchor) };
        let mut range: Vec<usize> = (lo..=hi).collect();
        if anchor > index {
            range.reverse();
        }
        self.selection = range;
    }

    fn ordered_selection(&self) -> Vec<usize> {
        let mut rows = self.selection.clone();
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    fn clamp_selection(&mut self) {
        let limit = self.project.tasks.len();
        self.selection.retain(|&i| i < limit);
    }

    fn require_selection(&self, name: &str) -> Result<(), ReplayError> {
        if self.selection.is_empty() {
            return Err(ReplayError::Refused { command: name.to_string(), why: "nothing is selected".into() });
        }
        Ok(())
    }

    /// Where an inserted row goes: below the primary row, or at the end.
    fn below_primary(&self) -> usize {
        let len = self.project.tasks.len();
        self.selection.first().map(|row| (row + 1).min(len)).unwrap_or(len)
    }

    /// The plan's defaults for a new task and its place in the autolink chain.
    /// The Created date is not stamped: the desktop sends it in the same entry
    /// as a patch, so every copy gets the planner's moment rather than its own.
    fn adopt_new_task(&mut self, row: usize) {
        let options = self.project.options.clone();
        if let Some(task) = self.project.tasks.get_mut(row) {
            crate::schedule::apply_new_task_defaults(&options, task);
        }
        crate::schedule::autolink_into_chain(self.project, row);
    }

    fn move_selected(&mut self, delta: isize) {
        let Some(&row) = self.selection.first() else { return };
        let span = self.project.descendants(row).end - row;
        let target = if delta < 0 {
            row.checked_sub(1)
        } else {
            let after = row + span;
            (after < self.project.tasks.len()).then(|| self.project.descendants(after).end)
        };
        let Some(target) = target else { return };
        let single = span == 1;
        if single {
            crate::schedule::autolink_out_of_chain(self.project, row);
        }
        self.project.move_task(row, target);
        let landed = if delta < 0 { target } else { target - span };
        if single {
            crate::schedule::autolink_into_chain(self.project, landed);
        }
        self.select(landed);
    }

    fn resource_named(&self, name: &str) -> Option<crate::ResourceId> {
        let wanted = name.trim().to_lowercase();
        self.project.resources.iter().find(|r| r.name.trim().to_lowercase() == wanted).map(|r| r.id)
    }

    /// A value typed into a cell of the task table, as the grid commits it.
    fn set_field(&mut self, row: usize, field: Field, value: &str) -> Result<(), String> {
        let value = value.trim();
        match field {
            Field::Name => self.project.tasks[row].name = value.to_string(),
            Field::Duration => {
                let units = self.project.duration_units();
                let (minutes, estimated) = crate::parse_duration_with(value, crate::DurationUnit::Days, units)
                    .ok_or_else(|| format!("{value} is not a duration"))?;
                let task = &mut self.project.tasks[row];
                task.duration_minutes = minutes;
                task.estimated = estimated;
            }
            Field::Start => {
                let date = super::parse_date(value).ok_or_else(|| format!("{value} is not a date"))?;
                let task = &mut self.project.tasks[row];
                task.constraint = ConstraintType::StartNoEarlierThan;
                task.constraint_date = Some(date);
                if task.mode == TaskMode::Manual {
                    task.manual_start = Some(date);
                }
            }
            Field::Finish => {
                let date = super::parse_date(value).ok_or_else(|| format!("{value} is not a date"))?;
                let pinned = if self.project.tasks[row].is_milestone() {
                    self.project
                        .calendar
                        .next_working_instant(date.date().and_hms_opt(0, 0, 0).unwrap_or(date))
                } else {
                    date.date().and_hms_opt(17, 0, 0).unwrap_or(date)
                };
                let task = &mut self.project.tasks[row];
                task.constraint = ConstraintType::FinishNoEarlierThan;
                task.constraint_date = Some(pinned);
            }
            Field::Predecessors => {
                let id = self.project.tasks[row].id;
                self.project.set_predecessor_text(id, value);
            }
            Field::Successors => {
                let id = self.project.tasks[row].id;
                self.project.set_successor_text(id, value);
            }
            Field::ResourceNames => self.project.set_resource_text(row, value),
            other => return Err(format!("no cell writes {other:?}")),
        }
        Ok(())
    }
}

/// Whether a local command is a view setting a copy with no screen may skip.
pub trait ViewOnly {
    fn is_view_only(&self) -> bool;
}

impl ViewOnly for RawCall {
    fn is_view_only(&self) -> bool {
        RawCall::is_view_only(self)
    }
}

/// Schedule a plan the way the desktop does after an edit: not at all when it
/// is set to manual calculation.
pub fn reschedule(project: &mut Project) -> Result<(), crate::ScheduleError> {
    if project.options.manual_calculation {
        return Ok(());
    }
    crate::schedule::schedule(project).map(|_| ())
}

/// Replay log entries onto a plan, scheduling after each, in one session so a
/// selection made in one entry carries into the next as it does on the
/// desktop. Stops at the first entry that cannot be replayed honestly
/// ([`ReplayError::Unsupported`] or an unreadable script) and says how many
/// entries went in before it; a refused command ends only its own entry.
pub fn replay_entries<'s>(
    project: &mut Project,
    scripts: impl IntoIterator<Item = &'s str>,
) -> (usize, Option<ReplayError>) {
    let mut session = Session::new(project);
    let mut done = 0;
    for text in scripts {
        match session.run_script(text) {
            Ok(_) | Err(ReplayError::Refused { .. }) => {}
            Err(error) => return (done, Some(error)),
        }
        let _ = reschedule(session.project);
        done += 1;
    }
    (done, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MINUTES_PER_DAY;

    fn plan() -> Project {
        let start = chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap();
        let mut project = Project::blank(start);
        for name in ["Design", "Build", "Test"] {
            project.push_task(name, MINUTES_PER_DAY);
        }
        project
    }

    #[test]
    fn a_selection_made_in_one_entry_carries_into_the_next() {
        let mut project = plan();
        let (done, error) = replay_entries(&mut project, ["select_rows(1, 3);", "link();", "indent();"]);
        assert_eq!((done, error), (3, None));
        assert_eq!(project.links.len(), 2);
    }

    #[test]
    fn a_view_setting_changes_nothing_and_an_unknown_command_stops_the_replay() {
        let mut project = plan();
        let before = project.clone();
        let (done, error) = replay_entries(&mut project, ["set_zoom(Weeks);", "summon_the_moon();", "append_task(\"x\");"]);
        assert_eq!(done, 1);
        assert_eq!(error, Some(ReplayError::Unsupported("summon_the_moon".into())));
        assert_eq!(project.tasks.len(), before.tasks.len());
    }

    #[test]
    fn a_refused_command_ends_its_own_entry_only() {
        let mut project = plan();
        let (done, error) = replay_entries(&mut project, ["select_row(9);\nappend_task(\"lost\");", "append_task(\"kept\");"]);
        assert_eq!((done, error), (2, None));
        assert_eq!(project.tasks.last().map(|t| t.name.as_str()), Some("kept"));
        assert_eq!(project.tasks.len(), 4);
    }

    #[test]
    fn a_patch_entry_replays_exactly() {
        let mut before = plan();
        let mut after = before.clone();
        after.tasks[1].name = "Build it".into();
        after.tasks[1].priority = 700;
        let entry = Cmd::<RawCall>::Patch { change: crate::patch::Patch::between(&mut before, &mut after) }.to_script();
        let mut copy = plan();
        let (done, error) = replay_entries(&mut copy, [entry.as_str()]);
        assert_eq!((done, error), (1, None));
        assert_eq!(copy.tasks[1].name, "Build it");
        assert_eq!(copy.tasks[1].priority, 700);
    }
}

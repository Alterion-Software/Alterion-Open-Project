//! Noticing what the planner did, to tell the assistant.
//!
//! The plan has no event bus, and adding one would mean every edit path
//! remembering to announce itself, which is exactly the kind of list that
//! goes stale. Instead this compares: what the plan looked like at the last
//! look, against now, on the timer that already runs. The change log says
//! that something was edited and by whom; comparing the tasks says which.
//!
//! The comparison is only made when the log has moved, so a quiet plan costs
//! two integer comparisons a tick. The assistant's own edits are never
//! reported back to it: the look is taken again straight after each of its
//! calls, so they are already part of "before" when the next look comes.

use std::path::PathBuf;

use aop_core::{Link, Task, TaskId};
use serde_json::{Value, json};

use crate::state::AppState;

/// One thing to tell the assistant: its kind and its details.
pub type Noticed = (&'static str, Value);

/// The plan as it was at the last look.
pub struct Watch {
    entries: usize,
    /// The first entry, by number and moment, which tells one plan's log from
    /// another's: two plans number their entries alike, but did not start on
    /// the same minute.
    first_entry: Option<(u64, chrono::NaiveDateTime)>,
    last_entry: Option<u64>,
    file: Option<PathBuf>,
    dirty: bool,
    selection: Vec<TaskId>,
    tasks: Vec<Task>,
    links: Vec<Link>,
    resources: usize,
}

impl Watch {
    /// Look now.
    pub fn of(state: &AppState) -> Watch {
        let history = &state.project.history;
        Watch {
            entries: history.len(),
            first_entry: first_of(state),
            last_entry: history.changes().last().map(|change| change.id),
            file: state.file_path.clone(),
            dirty: state.dirty,
            selection: selected(state),
            tasks: state.project.tasks.clone(),
            links: state.project.links.clone(),
            resources: state.project.resources.len(),
        }
    }

    /// What changed since the last look, and look again.
    pub fn notice(&mut self, state: &AppState) -> Vec<Noticed> {
        let mut noticed = Vec::new();
        let history = &state.project.history;
        let last_entry = history.changes().last().map(|change| change.id);
        // A Save As changes the file and nothing else; an open changes the
        // file and the tasks with it.
        let reopened = state.file_path != self.file && !state.dirty && state.project.tasks != self.tasks;
        let replaced = history.len() < self.entries
            || (self.first_entry.is_some() && first_of(state) != self.first_entry)
            || self.last_entry.is_some_and(|id| !history.changes().iter().any(|change| change.id == id))
            || reopened;

        if replaced {
            // A different plan altogether: opened, imported or started new.
            // Comparing its tasks with the last plan's would describe nothing
            // the planner did.
            noticed.push(match &state.file_path {
                Some(path) => ("file_opened", json!({"file": path.display().to_string(), "name": state.project.name, "tasks": state.project.tasks.len()})),
                None => ("project_replaced", json!({"name": state.project.name, "tasks": state.project.tasks.len()})),
            });
            *self = Watch::of(state);
            return noticed;
        }

        let edited = history.len() != self.entries || last_entry != self.last_entry;
        if edited {
            let fresh: Vec<Value> = history
                .changes()
                .iter()
                .skip_while(|change| self.last_entry.is_some_and(|seen| change.id != seen))
                .skip(usize::from(self.last_entry.is_some()))
                .map(|change| json!({"author": change.author, "summary": change.summary}))
                .collect();
            noticed.push(("edit", json!({"entries": fresh})));
            noticed.extend(self.task_changes(state));
            let links_changed = self.links != state.project.links;
            let resources_changed = self.resources != state.project.resources.len();
            if links_changed || resources_changed {
                noticed.push(("plan_changed", json!({"links_changed": links_changed, "resources_changed": resources_changed})));
            }
        }

        if !state.dirty && (self.dirty || state.file_path != self.file)
            && let Some(path) = &state.file_path
        {
            noticed.push(("file_saved", json!({"file": path.display().to_string()})));
        }

        let selection = selected(state);
        if selection != self.selection {
            let tasks: Vec<Value> = state
                .selection
                .iter()
                .filter_map(|&row| state.project.tasks.get(row).map(|t| json!({"uid": t.id, "row": row + 1, "name": t.name})))
                .collect();
            noticed.push(("selection_changed", json!({"tasks": tasks})));
        }

        if edited {
            *self = Watch::of(state);
        } else {
            // The copy of the tasks is the expensive part of a look, and on a
            // tick with no edit it has not changed, so it is not taken again.
            self.file = state.file_path.clone();
            self.dirty = state.dirty;
            self.selection = selection;
        }
        noticed
    }

    /// Tasks added, removed and changed, by uid. A task whose dates moved only
    /// because something it depends on moved is counted rather than listed:
    /// one edit early in a plan can move hundreds of dates, and the assistant
    /// can read them when it wants them.
    fn task_changes(&self, state: &AppState) -> Vec<Noticed> {
        let project = &state.project;
        let mut noticed = Vec::new();
        let mut moved = 0usize;
        let now: std::collections::HashSet<TaskId> = project.tasks.iter().map(|task| task.id).collect();
        let before: std::collections::HashMap<TaskId, &Task> = self.tasks.iter().map(|old| (old.id, old)).collect();
        for (row, task) in project.tasks.iter().enumerate() {
            match before.get(&task.id) {
                None => noticed.push(("task_added", json!({"uid": task.id, "row": row + 1, "name": task.name}))),
                Some(old) if *old != task => {
                    let fields = differences(old, task);
                    if fields.is_empty() {
                        moved += 1;
                    } else {
                        noticed.push(("task_changed", json!({"uid": task.id, "row": row + 1, "name": task.name, "fields": fields})));
                    }
                }
                Some(_) => {}
            }
        }
        for old in &self.tasks {
            if !now.contains(&old.id) {
                noticed.push(("task_removed", json!({"uid": old.id, "name": old.name})));
            }
        }
        if moved > 0 {
            noticed.push(("rescheduled", json!({"tasks": moved})));
        }
        noticed
    }
}

fn first_of(state: &AppState) -> Option<(u64, chrono::NaiveDateTime)> {
    state.project.history.changes().first().map(|change| (change.id, change.at))
}

fn selected(state: &AppState) -> Vec<TaskId> {
    state.selection.iter().filter_map(|&row| state.project.tasks.get(row).map(|t| t.id)).collect()
}

/// Which of a task's own fields differ, by the names the tools use. Dates the
/// scheduler worked out are not the task's own and are left out.
fn differences(old: &Task, new: &Task) -> Vec<&'static str> {
    let mut fields = Vec::new();
    let mut check = |name: &'static str, differs: bool| {
        if differs {
            fields.push(name);
        }
    };
    check("name", old.name != new.name);
    check("duration", old.duration_minutes != new.duration_minutes);
    check("outline_level", old.outline_level != new.outline_level);
    check("mode", old.mode != new.mode);
    check("constraint", old.constraint != new.constraint || old.constraint_date != new.constraint_date);
    check("deadline", old.deadline != new.deadline);
    check("percent_complete", old.percent_complete != new.percent_complete);
    check("notes", old.notes != new.notes);
    check("resources", old.assignments != new.assignments);
    check("active", old.active != new.active);
    check("priority", old.priority != new.priority);
    check("baseline", old.baselines != new.baselines);
    let named = !fields.is_empty();
    let mut own = old.clone();
    own.scheduled = new.scheduled;
    if !named && own != *new {
        fields.push("other");
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(noticed: &[Noticed]) -> Vec<&'static str> {
        noticed.iter().map(|(kind, _)| *kind).collect()
    }

    #[test]
    fn a_planners_edit_is_noticed_task_by_task() {
        let mut state = AppState::new();
        state.new_from_template("blank");
        let mut watch = Watch::of(&state);
        assert!(watch.notice(&state).is_empty(), "nothing happened");

        state.append_task("Survey");
        let noticed = watch.notice(&state);
        assert!(kinds(&noticed).contains(&"edit"), "{noticed:?}");
        assert!(kinds(&noticed).contains(&"task_added"), "{noticed:?}");

        state.commit_cell(0, crate::state::Column::Duration, "4d");
        let noticed = watch.notice(&state);
        let changed = noticed.iter().find(|(kind, _)| *kind == "task_changed").expect("a change");
        assert_eq!(changed.1["fields"], json!(["duration"]));

        state.select(0);
        assert_eq!(kinds(&watch.notice(&state)), ["selection_changed"]);
        assert!(watch.notice(&state).is_empty(), "each thing is told once");
    }

    #[test]
    fn the_assistants_own_edits_are_not_told_back() {
        let mut state = AppState::new();
        state.new_from_template("blank");
        let mut stale = Watch::of(&state);
        crate::mcp::tools::run(&mut state, "create_tasks", &json!({"tasks": [{"name": "A"}]})).expect("created");
        // Had the look not been taken again, the call would be reported back,
        // credited to the assistant.
        let missed = stale.notice(&state);
        assert_eq!(missed[0].1["entries"][0]["author"], crate::mcp::AUTHOR);
        // What the timer does after every call.
        let mut fresh = Watch::of(&state);
        assert!(fresh.notice(&state).is_empty());
    }

    #[test]
    fn a_new_plan_is_one_event_not_a_list_of_removals() {
        let mut state = AppState::new();
        state.new_from_template("blank");
        state.append_task("Survey");
        let mut watch = Watch::of(&state);
        state.new_from_template("blank");
        assert_eq!(kinds(&watch.notice(&state)), ["project_replaced"]);
    }
}

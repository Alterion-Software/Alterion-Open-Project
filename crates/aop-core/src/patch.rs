//! A change to a plan written down as what it changed, for the edits no named
//! command describes.
//!
//! The change log and the collaboration journal both carry commands, which
//! is what keeps them short and readable: `set_field(3, Duration, "2d")`
//! says what the planner did. Many dialogs do something no such command
//! names (a task type, a baseline into slot 4, a lookup table), and those
//! still have to reach the log and the other copies of the plan, or the log
//! is missing work and the copies drift apart. A patch is the fallback: the
//! pieces of the plan the edit left different, whole, found again by task id
//! rather than by row so a patch means the same thing on a copy whose rows
//! have moved.
//!
//! The pieces are packed with MessagePack, as a saved plan is, because the
//! plan has maps keyed by things other than text (custom field slots), which
//! JSON cannot carry, and written as hex so a patch is plain text inside a
//! script.

use serde::{Deserialize, Serialize};

use crate::model::{Project, TaskId};

/// What one edit left different.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Patch {
    pieces: Vec<Piece>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Piece {
    /// The whole plan apart from its tasks and its log: settings,
    /// definitions, calendars, resources, links. Small beside the tasks, and
    /// kept whole so an edit to any of it needs no list of fields here that
    /// the model could outgrow.
    Plan(Vec<u8>),
    /// One task, whole, found by its id.
    Task(TaskId, Vec<u8>),
    /// Every task, for an edit that added, removed or reordered rows.
    Tasks(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchError {
    /// The text is not a patch this build can read.
    Unreadable(String),
    /// A task the patch changes is not in this plan.
    NoSuchTask(TaskId),
}

impl std::fmt::Display for PatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PatchError::Unreadable(why) => write!(f, "the change could not be read: {why}"),
            PatchError::NoSuchTask(id) => write!(f, "the change is to task {id}, which is not in this plan"),
        }
    }
}

impl std::error::Error for PatchError {}

fn pack<T: Serialize>(value: &T) -> Vec<u8> {
    // A plan in memory always packs: everything in it was built to be saved.
    rmp_serde::to_vec_named(value).unwrap_or_default()
}

fn unpack<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, PatchError> {
    rmp_serde::from_slice(bytes).map_err(|e| PatchError::Unreadable(e.to_string()))
}

/// The plan without its tasks and log, packed, with both put back after.
fn pack_plan(project: &mut Project) -> Vec<u8> {
    let tasks = std::mem::take(&mut project.tasks);
    let history = std::mem::take(&mut project.history);
    let packed = pack(&*project);
    project.tasks = tasks;
    project.history = history;
    packed
}

impl Patch {
    /// What turns `before` into `after`. Both are lent mutably only so their
    /// tasks can be set aside while the rest is packed; they come back as
    /// they went in.
    pub fn between(before: &mut Project, after: &mut Project) -> Patch {
        let mut pieces = Vec::new();
        let plan = pack_plan(after);
        if pack_plan(before) != plan {
            pieces.push(Piece::Plan(plan));
        }
        let same_rows = before.tasks.len() == after.tasks.len()
            && before.tasks.iter().zip(&after.tasks).all(|(b, a)| b.id == a.id);
        if same_rows {
            for (b, a) in before.tasks.iter().zip(&after.tasks) {
                if b != a {
                    pieces.push(Piece::Task(a.id, pack(a)));
                }
            }
        } else {
            pieces.push(Piece::Tasks(pack(&after.tasks)));
        }
        Patch { pieces }
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// Make the same change to `project`. Nothing is changed unless all of
    /// it can be.
    pub fn apply(&self, project: &mut Project) -> Result<(), PatchError> {
        let mut plan: Option<Project> = None;
        let mut tasks: Option<Vec<crate::model::Task>> = None;
        let mut changed = Vec::new();
        for piece in &self.pieces {
            match piece {
                Piece::Plan(bytes) => plan = Some(unpack(bytes)?),
                Piece::Tasks(bytes) => tasks = Some(unpack(bytes)?),
                Piece::Task(id, bytes) => {
                    let row = project.index_of(*id).ok_or(PatchError::NoSuchTask(*id))?;
                    changed.push((row, unpack(bytes)?));
                }
            }
        }
        if let Some(mut plan) = plan {
            plan.tasks = std::mem::take(&mut project.tasks);
            plan.history = std::mem::take(&mut project.history);
            *project = plan;
        }
        if let Some(tasks) = tasks {
            project.tasks = tasks;
        }
        for (row, task) in changed {
            project.tasks[row] = task;
        }
        Ok(())
    }

    /// The patch as text: hex of the packed pieces.
    pub fn to_text(&self) -> String {
        pack(self).iter().map(|byte| format!("{byte:02x}")).collect()
    }

    pub fn from_text(text: &str) -> Result<Patch, PatchError> {
        let text = text.trim();
        if !text.len().is_multiple_of(2) || !text.is_ascii() {
            return Err(PatchError::Unreadable("not hex".into()));
        }
        let bytes = (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16))
            .collect::<Result<Vec<u8>, _>>()
            .map_err(|e| PatchError::Unreadable(e.to_string()))?;
        unpack(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom::{CustomKind, Slot};
    use crate::model::TaskType;
    use chrono::NaiveDate;

    fn plan() -> Project {
        let mut project = Project::blank(NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(8, 0, 0).unwrap());
        for name in ["Design", "Build", "Test"] {
            project.push_task(name, crate::MINUTES_PER_DAY);
        }
        project
    }

    #[test]
    fn a_patch_carries_a_task_edit_and_a_plan_edit_to_another_copy() {
        let mut before = plan();
        let mut after = before.clone();
        after.tasks[1].task_type = TaskType::FixedWork;
        after.tasks[1].custom.insert(Slot::new(CustomKind::Text, 3), "North wing".into());
        after.wbs_mask.prefix = "AOP".into();

        let patch = Patch::between(&mut before, &mut after);
        let text = patch.to_text();
        let read = Patch::from_text(&text).expect("the text reads back");
        assert_eq!(read, patch);

        let mut copy = before.clone();
        read.apply(&mut copy).expect("the copy has the task");
        assert_eq!(copy.tasks, after.tasks);
        assert_eq!(copy.wbs_mask, after.wbs_mask);
    }

    #[test]
    fn nothing_changed_is_an_empty_patch() {
        let mut before = plan();
        let mut after = before.clone();
        assert!(Patch::between(&mut before, &mut after).is_empty());
    }

    #[test]
    fn rows_added_or_moved_travel_as_the_whole_list() {
        let mut before = plan();
        let mut after = before.clone();
        after.tasks.swap(0, 2);
        after.push_task("Ship", 0);
        let patch = Patch::between(&mut before, &mut after);
        let mut copy = before.clone();
        patch.apply(&mut copy).expect("applies");
        assert_eq!(copy.tasks, after.tasks);
    }

    #[test]
    fn a_task_the_copy_does_not_have_is_refused_and_nothing_changes() {
        let mut before = plan();
        let mut after = before.clone();
        after.tasks[0].priority = 900;
        let patch = Patch::between(&mut before, &mut after);
        let mut other = plan();
        other.tasks.remove(0);
        let untouched = other.tasks.clone();
        assert!(matches!(patch.apply(&mut other), Err(PatchError::NoSuchTask(_))));
        assert_eq!(other.tasks, untouched);
        assert!(Patch::from_text("zz").is_err());
    }
}

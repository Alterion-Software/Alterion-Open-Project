//! Inserting one plan inside another, the way Project's Subproject command does.
//!
//! A programme is rarely one file. Each workstream is planned by whoever runs
//! it, and the programme plan is those files brought together under a single
//! outline. Inserting a plan puts its whole outline under a new summary row
//! named after the file, one level deeper than that row, so the host reads as
//! phases whose contents happen to have been planned somewhere else.
//!
//! Two numbering schemes exist in every plan and both are re-issued on the way
//! in. Task identifiers are handed out from 1 by whichever plan created the
//! task, so two plans that were never meant to meet almost always both hold
//! tasks 1, 2 and 3. Carrying those numbers across would not fail loudly:
//! links, assignments and external references are all stored as numbers, so a
//! link meant for the incoming task 3 would quietly attach itself to the host's
//! task 3 and the result would schedule perfectly while describing work nobody
//! agreed to. Every incoming task therefore takes a fresh identifier from the
//! host, and everything that pointed at the old one is rewritten to match.
//!
//! Resources go the other way. A person is known by their name rather than by a
//! number, so an Ana Reyes arriving from another file is the Ana Reyes the host
//! already has, booked onto the host's record of her at the host's rates.
//! Duplicating her would split her workload across two rows and hide every
//! overallocation she is in.
//!
//! # Copied and linked
//!
//! `insert` copies: later edits to the source file do not appear here, and
//! edits made here are never written back to it. That is the safer default
//! because a copy is openable everywhere and surprises nobody whose file it
//! came from.
//!
//! `insert_linked` is Project's "Link to project". The summary row keeps a
//! [`SubprojectLink`] naming the file and which of its tasks each row is, so
//! the master can do what Project does with an inserted project:
//!
//! - re-read the file ([`refresh_linked`], what Project does on opening the
//!   master and on expanding the inserted project), keeping each row's number
//!   so links from the rest of the master to it survive;
//! - write the rows back on saving the master ([`save_linked`]), unless the
//!   insertion is read only;
//! - keep cross-project links: a link from a master row into the inserted
//!   rows is written into the source file as an outside dependency, the way
//!   Project writes an external predecessor, so whoever opens the source on
//!   its own still sees the date it waits for. Reading the file back drops
//!   those placeholders, because the master holds the link itself.
//!
//! Only this application's own files can be written back. A plan inserted
//! from a Project file or a spreadsheet is linked read only.

use std::collections::HashMap;
use std::path::Path;

use crate::model::{ExternalDependency, ExternalId, Project, Resource, ResourceId, Task, TaskId};

/// What an insertion added, so the caller can select the new rows and say what
/// happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inserted {
    /// The row the new summary landed on.
    pub summary_row: usize,
    /// Rows brought in beneath it, not counting the summary itself.
    pub task_count: usize,
    /// Links that came with them.
    pub link_count: usize,
}

#[derive(Debug)]
pub enum SubprojectError {
    /// The file could not be read as a plan at all.
    CannotOpen { name: String, detail: String },
    /// It read as a plan, but there is nothing in it to insert.
    NothingToInsert { name: String },
    /// The row is not a linked inserted project.
    NotLinked,
    /// The insertion is read only, so the file is never written.
    ReadOnly { name: String },
    /// The file could not be written.
    CannotSave { name: String, detail: String },
}

impl std::fmt::Display for SubprojectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SubprojectError::NotLinked => write!(f, "That row is not a linked inserted project."),
            SubprojectError::ReadOnly { name } => {
                write!(f, "{name} is inserted read only, so changes made here are not saved to it.")
            }
            SubprojectError::CannotSave { name, detail } => {
                write!(f, "{name} could not be saved: {detail}")
            }
            SubprojectError::CannotOpen { name, detail } => write!(
                f,
                "{name} could not be opened as a plan, so nothing was inserted: {detail}"
            ),
            SubprojectError::NothingToInsert { name } => write!(
                f,
                "{name} has no tasks in it, so there is nothing to insert."
            ),
        }
    }
}

impl std::error::Error for SubprojectError {}

/// Insert the plan held in `source` at row `at`.
///
/// Reads whatever the application can open, so a workstream planned in Project
/// or handed over as a spreadsheet inserts exactly like one of ours.
pub fn insert(project: &mut Project, source: &Path, at: usize) -> Result<Inserted, SubprojectError> {
    let incoming =
        crate::persist::open_any(source).map_err(|detail| SubprojectError::CannotOpen {
            name: file_label(source),
            detail,
        })?;

    // An empty plan would leave behind a bare row named after a file, which
    // reads exactly like an insertion that worked.
    if incoming.tasks.is_empty() {
        return Err(SubprojectError::NothingToInsert {
            name: file_label(source),
        });
    }

    let inserted = insert_plan(project, incoming, &plan_name(source), at);
    if let Some(summary) = project.tasks.get_mut(inserted.summary_row) {
        summary.notes = source_note(source);
        summary.subproject = Some(SubprojectLink {
            path: source.display().to_string(),
            linked: false,
            read_only: false,
            tasks: Vec::new(),
        });
    }
    Ok(inserted)
}

/// Insert the plan held in `source` at row `at` as a linked inserted
/// project, Project's Insert Project with "Link to project" ticked.
///
/// The rows are the same as `insert` gives; the summary also remembers the
/// file and which of its tasks each row is, so the master can refresh them
/// and, unless `read_only`, save changes back. A file this application cannot
/// write is linked read only whatever was asked.
pub fn insert_linked(
    project: &mut Project,
    source: &Path,
    at: usize,
    read_only: bool,
) -> Result<Inserted, SubprojectError> {
    let incoming = crate::persist::open_any(source).map_err(|detail| SubprojectError::CannotOpen {
        name: file_label(source),
        detail,
    })?;
    if incoming.tasks.is_empty() {
        return Err(SubprojectError::NothingToInsert {
            name: file_label(source),
        });
    }

    let (inserted, ids) = insert_mapped(project, incoming, &plan_name(source), at);
    if let Some(summary) = project.tasks.get_mut(inserted.summary_row) {
        summary.notes = linked_note(source);
        summary.subproject = Some(SubprojectLink {
            path: source.display().to_string(),
            linked: true,
            read_only: read_only || !is_native(source),
            tasks: pairs(&ids),
        });
    }
    Ok(inserted)
}

/// The note a linked inserted project's summary carries.
pub fn linked_note(path: &Path) -> String {
    format!(
        "Inserted from {}.\n\
         Linked to that file: opening this plan reads it again, and saving \
         this plan saves changes made here back to it unless it is read only.",
        path.display()
    )
}

/// The `source` of an outside dependency this module writes into an
/// inserted project's file to stand for a link from the master.
pub const GHOST_SOURCE: &str = "Master project link";

/// What re-reading a linked inserted project did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refreshed {
    /// Rows now under the summary.
    pub task_count: usize,
    /// Links inside the inserted plan.
    pub link_count: usize,
    /// Links between the inserted rows and the rest of the master that were
    /// put back.
    pub kept_cross_links: usize,
    /// Links to the rest of the master whose task is no longer in the file.
    pub lost_cross_links: usize,
}

/// Read a linked inserted project's file again and replace its rows.
///
/// Each row keeps the number it had here, by the task it is in the file, so
/// links between it and the rest of the master survive the re-read. A link
/// to a task the file no longer has cannot, and is counted as lost.
pub fn refresh_linked(project: &mut Project, row: usize) -> Result<Refreshed, SubprojectError> {
    let link = linked_at(project, row)?;
    let path = Path::new(&link.path);
    let incoming = crate::persist::open_any(path).map_err(|detail| SubprojectError::CannotOpen {
        name: file_label(path),
        detail,
    })?;

    let reuse: HashMap<TaskId, TaskId> = link.tasks.iter().copied().collect();
    let to_file: HashMap<TaskId, TaskId> = link.tasks.iter().map(|&(file, here)| (here, file)).collect();
    let range = project.descendants(row);
    let old: std::collections::HashSet<TaskId> = project.tasks[range.clone()].iter().map(|t| t.id).collect();

    // Links with exactly one end among the old rows reach the rest of the
    // master. They are put back once the rows are read again; links with
    // both ends inside come back from the file itself.
    let crossing: Vec<(crate::model::Link, TaskId)> = project
        .links
        .iter()
        .filter(|l| old.contains(&l.predecessor) != old.contains(&l.successor))
        .filter_map(|l| {
            let inside = if old.contains(&l.successor) { l.successor } else { l.predecessor };
            to_file.get(&inside).map(|&file| (*l, file))
        })
        .collect();
    project.links.retain(|l| !old.contains(&l.predecessor) && !old.contains(&l.successor));
    project.tasks.drain(range);

    let depth = project.tasks[row].outline_level.saturating_add(1);
    let (rows, ids, link_count) = bring_in(project, incoming, depth, &reuse);
    let task_count = rows.len();
    project.tasks.splice(row + 1..row + 1, rows);

    let now: std::collections::HashSet<TaskId> = ids.values().copied().collect();
    project
        .drawings
        .retain(|d| d.anchored_task().is_none_or(|task| !old.contains(&task) || now.contains(&task)));

    let (mut kept, mut lost) = (0, 0);
    for (link, file) in crossing {
        match ids.get(&file) {
            Some(_) if project.add_link(link) => kept += 1,
            Some(_) => {}
            None => lost += 1,
        }
    }

    if let Some(summary) = project.tasks[row].subproject.as_mut() {
        summary.tasks = pairs(&ids);
    }
    Ok(Refreshed {
        task_count,
        link_count,
        kept_cross_links: kept,
        lost_cross_links: lost,
    })
}

/// Re-read every linked inserted project in the plan, as Project does when
/// a master opens. Each answer comes with the file it is about.
pub fn refresh_all(project: &mut Project) -> Vec<(String, Result<Refreshed, SubprojectError>)> {
    let linked: Vec<(TaskId, String)> = project
        .tasks
        .iter()
        .filter_map(|t| t.subproject.as_ref().filter(|l| l.linked).map(|l| (t.id, l.path.clone())))
        .collect();
    // Rows are found again for each one, because refreshing one inserted
    // project can change how many rows sit above the next.
    let mut done = Vec::with_capacity(linked.len());
    for (id, path) in linked {
        if let Some(row) = project.index_of(id) {
            let outcome = refresh_linked(project, row);
            done.push((path, outcome));
        }
    }
    done
}

/// Expand or collapse an inserted project. Expanding a linked one reads its
/// file again first, which is when Project loads an inserted project's tasks.
pub fn set_expanded(project: &mut Project, row: usize, expanded: bool) -> Result<Option<Refreshed>, SubprojectError> {
    let refreshed = match project.tasks.get(row).and_then(|t| t.subproject.as_ref()) {
        Some(link) if expanded && link.linked => Some(refresh_linked(project, row)?),
        _ => None,
    };
    if let Some(task) = project.tasks.get_mut(row) {
        task.collapsed = !expanded;
    }
    Ok(refreshed)
}

/// Save a linked inserted project's rows back to its file, as saving the
/// master does in Project. `master` names the master plan, and is written
/// into the placeholders that stand for links from it.
pub fn write_back(project: &Project, row: usize, master: &str) -> Result<std::path::PathBuf, SubprojectError> {
    let link = linked_at(project, row)?;
    let path = Path::new(&link.path);
    if link.read_only || !is_native(path) {
        return Err(SubprojectError::ReadOnly { name: file_label(path) });
    }
    // What the file holds beyond its tasks (its calendars, fields, options
    // and its own resources) is the file owner's, so it is read and kept.
    let base = crate::persist::open(path).map_err(|e| SubprojectError::CannotOpen {
        name: file_label(path),
        detail: e.to_string(),
    })?;
    let plan = extract(project, row, base, &link, master);
    crate::persist::save(path, &plan).map_err(|e| SubprojectError::CannotSave {
        name: file_label(path),
        detail: e.to_string(),
    })
}

/// Save every linked, writable inserted project, as saving the master does.
pub fn save_linked(project: &Project, master: &str) -> Vec<(String, Result<std::path::PathBuf, SubprojectError>)> {
    project
        .tasks
        .iter()
        .enumerate()
        .filter_map(|(row, t)| t.subproject.as_ref().filter(|l| l.linked && !l.read_only).map(|l| (row, l.path.clone())))
        .map(|(row, path)| (path, write_back(project, row, master)))
        .collect()
}

/// The inserted plan as its own file should hold it: the rows under `row`,
/// renumbered back to the file's numbers, over `base`, which is the file as
/// it is on disk.
pub fn extract(project: &Project, row: usize, mut base: Project, link: &SubprojectLink, master: &str) -> Project {
    let range = project.descendants(row);
    let depth = project.tasks[row].outline_level.saturating_add(1);
    let to_file: HashMap<TaskId, TaskId> = link.tasks.iter().map(|&(file, here)| (here, file)).collect();

    // Placeholders from the last save are written again from the links as
    // they stand now, so a link removed in the master stops being waited for.
    base.external.retain(|e| e.source != GHOST_SOURCE);

    let mut ids: HashMap<TaskId, TaskId> = HashMap::new();
    let mut tasks: Vec<Task> = Vec::with_capacity(range.len());
    for task in &project.tasks[range] {
        let mut task = task.clone();
        let there = to_file.get(&task.id).copied().unwrap_or_else(|| base.allocate_task_id());
        ids.insert(task.id, there);
        task.id = there;
        task.outline_level = task.outline_level.saturating_sub(depth);

        let mut resources: HashMap<ResourceId, ResourceId> = HashMap::new();
        task.assignments = std::mem::take(&mut task.assignments)
            .into_iter()
            .filter_map(|mut booking| {
                let person = project.resource(booking.resource)?;
                let id = resource_in(&mut base, person);
                resources.insert(booking.resource, id);
                booking.resource = id;
                Some(booking)
            })
            .collect();
        task.assignment_notes = std::mem::take(&mut task.assignment_notes)
            .into_iter()
            .filter_map(|(old, note)| resources.get(&old).map(|&id| (id, note)))
            .collect();
        task.external_predecessors = std::mem::take(&mut task.external_predecessors)
            .into_iter()
            .filter_map(|old| project.external.iter().find(|e| e.id == old))
            .map(|entry| external_in(&mut base, entry))
            .collect();
        tasks.push(task);
    }

    let mut links = Vec::new();
    for link in &project.links {
        match (ids.get(&link.predecessor), ids.get(&link.successor)) {
            (Some(&predecessor), Some(&successor)) => links.push(crate::model::Link {
                predecessor,
                successor,
                ..*link
            }),
            (None, Some(&successor)) => {
                let Some(ghost) = ghost_for(project, link, master) else { continue };
                let mut ghost = ghost;
                ghost.id = base.allocate_external_id();
                if let Some(task) = tasks.iter_mut().find(|t| t.id == successor) {
                    task.external_predecessors.push(ghost.id);
                }
                base.external.push(ghost);
            }
            // A link out of the inserted rows to the rest of the master puts
            // no date on the file's own tasks, so the file needs nothing.
            _ => {}
        }
    }

    base.tasks = tasks;
    base.links = links;
    base
}

/// The outside dependency that stands for `link` in the inserted project's
/// file: the date the master's predecessor lets the successor start. Only
/// start-driving links can be said that way; a finish-to-finish or
/// start-to-finish link drives the successor's finish, which an outside
/// dependency cannot express, so those stay in the master alone.
fn ghost_for(project: &Project, link: &crate::model::Link, master: &str) -> Option<ExternalDependency> {
    use crate::model::LinkType;
    use crate::parity::LagFormat;

    let from = project.task(link.predecessor)?;
    let at = match link.kind {
        LinkType::FS => from.scheduled.finish,
        LinkType::SS => from.scheduled.start,
        _ => return None,
    };
    let lag = match link.lag_format {
        LagFormat::Working => link.lag_minutes,
        LagFormat::Elapsed => {
            return Some(ghost(from, link, master, at + chrono::Duration::minutes(link.lag_minutes)));
        }
        LagFormat::PercentOfPredecessor => {
            (from.scheduled.duration_minutes as f64 * link.lag_minutes as f64 / 100.0).round() as i64
        }
    };
    // A lead runs back in clock time, which on a working day is the same
    // thing; a lag runs forward over the master's working time.
    let available = if lag >= 0 {
        project.calendar.add_minutes(at, lag)
    } else {
        at + chrono::Duration::minutes(lag)
    };
    Some(ghost(from, link, master, available))
}

fn ghost(from: &Task, link: &crate::model::Link, master: &str, available: chrono::NaiveDateTime) -> ExternalDependency {
    ExternalDependency {
        id: 0,
        reference: format!("{master}#{}", link.predecessor),
        label: from.name.clone(),
        source: GHOST_SOURCE.to_string(),
        available,
        notes: format!(
            "Written by {master}, which links {} to this plan. Change the link there; this entry is rewritten each time it saves.",
            from.name
        ),
    }
}

/// `base`'s number for `person`, by name, adding them when `base` has never
/// heard of them.
fn resource_in(base: &mut Project, person: &Resource) -> ResourceId {
    let name = person.name.trim();
    if let Some(held) = base.resources.iter().find(|r| r.name.trim().eq_ignore_ascii_case(name)) {
        return held.id;
    }
    let mut copy = person.clone();
    copy.id = base.allocate_resource_id();
    let id = copy.id;
    base.resources.push(copy);
    id
}

/// `base`'s number for an outside dependency, matched as `merge_externals`
/// matches them, adding it when `base` lacks it.
fn external_in(base: &mut Project, entry: &ExternalDependency) -> ExternalId {
    let reference = entry.reference.trim();
    if !reference.is_empty()
        && let Some(held) = base.external.iter().find(|e| {
            e.reference.trim().eq_ignore_ascii_case(reference) && e.source.trim().eq_ignore_ascii_case(entry.source.trim())
        })
    {
        return held.id;
    }
    let mut copy = entry.clone();
    copy.id = base.allocate_external_id();
    let id = copy.id;
    base.external.push(copy);
    id
}

/// The link on the summary at `row`, when it is a linked inserted project.
fn linked_at(project: &Project, row: usize) -> Result<SubprojectLink, SubprojectError> {
    project
        .tasks
        .get(row)
        .and_then(|t| t.subproject.clone())
        .filter(|link| link.linked)
        .ok_or(SubprojectError::NotLinked)
}

/// Whether this application can write the file back: only its own format.
fn is_native(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(crate::persist::FILE_EXTENSION))
}

/// The number map as it is stored, in the file's order so the saved form
/// does not change from one save to the next.
fn pairs(ids: &HashMap<TaskId, TaskId>) -> Vec<(TaskId, TaskId)> {
    let mut pairs: Vec<(TaskId, TaskId)> = ids.iter().map(|(&file, &here)| (file, here)).collect();
    pairs.sort_unstable();
    pairs
}

/// Insert a plan already in hand, under a summary row called `name`.
///
/// This is where the renumbering happens, and it is kept separate from the
/// reading of files so it can be exercised against two plans that deliberately
/// share their identifiers.
pub fn insert_plan(project: &mut Project, incoming: Project, name: &str, at: usize) -> Inserted {
    insert_mapped(project, incoming, name, at).0
}

/// `insert_plan`, also handing back which host number each incoming task
/// was given, keyed by the number it had in its own file. A linked insertion
/// keeps that map so it can refresh and save the rows later.
fn insert_mapped(project: &mut Project, incoming: Project, name: &str, at: usize) -> (Inserted, HashMap<TaskId, TaskId>) {
    let at = at.min(project.tasks.len());

    // The summary takes the level of the row it displaces, matching what
    // inserting a plain task does. Appending takes the level of the last row.
    let level = project
        .tasks
        .get(at)
        .or_else(|| project.tasks.last())
        .map_or(0, |task| task.outline_level);

    let summary_id = project.allocate_task_id();
    let mut summary = Task::new(summary_id, name, 0);
    summary.outline_level = level;

    let (rows, ids, link_count) = bring_in(project, incoming, level.saturating_add(1), &HashMap::new());
    let task_count = rows.len();
    project.tasks.splice(at..at, std::iter::once(summary).chain(rows));

    (
        Inserted {
            summary_row: at,
            task_count,
            link_count,
        },
        ids,
    )
}

/// Turn another plan's tasks into rows of this one, `depth` levels down,
/// without placing them yet.
///
/// Every task takes a host number: the one in `reuse` for its old number
/// when there is one (a refresh keeps the numbers the rows already had, so
/// links and references to them survive), and a fresh one otherwise. Links
/// inside the incoming plan are added to the host; the rows are returned for
/// the caller to splice in, with the map from old number to new and how many
/// links came along.
fn bring_in(
    project: &mut Project,
    incoming: Project,
    depth: u16,
    reuse: &HashMap<TaskId, TaskId>,
) -> (Vec<Task>, HashMap<TaskId, TaskId>, usize) {
    let resources = merge_resources(project, &incoming.resources);
    // A placeholder this application wrote into the file to stand for a link
    // from the master is not a real outside dependency: the master holds the
    // link itself, so bringing the placeholder back would count it twice.
    let real_externals: Vec<ExternalDependency> =
        incoming.external.iter().filter(|e| e.source != GHOST_SOURCE).cloned().collect();
    let externals = merge_externals(project, &real_externals);

    // The host's meaning for a slot wins. It is the plan being added to, and
    // one column cannot carry two names. Slots it has never used are free, so
    // the incoming plan's name and lookup list are worth keeping there.
    for (slot, field) in incoming.custom_fields {
        project.custom_fields.entry(slot).or_insert(field);
    }

    let mut ids: HashMap<TaskId, TaskId> = HashMap::with_capacity(incoming.tasks.len());
    let mut rows: Vec<Task> = Vec::with_capacity(incoming.tasks.len());

    for mut task in incoming.tasks {
        let fresh = match reuse.get(&task.id) {
            Some(&kept) => kept,
            None => project.allocate_task_id(),
        };
        ids.insert(task.id, fresh);
        task.id = fresh;
        task.outline_level = task.outline_level.saturating_add(depth);

        let assignments = std::mem::take(&mut task.assignments);
        task.assignments = assignments
            .into_iter()
            .filter_map(|mut booking| {
                // A booking naming a resource that came with no record names
                // nobody. Leaving the number as it stands would book whoever
                // the host happens to hold under that number.
                resources.get(&booking.resource).map(|&id| {
                    booking.resource = id;
                    booking
                })
            })
            .collect();
        // Assignment notes are kept by resource number, so they follow the
        // bookings onto the host's numbers or go with a booking that went.
        let notes = std::mem::take(&mut task.assignment_notes);
        task.assignment_notes = notes
            .into_iter()
            .filter_map(|(old, note)| resources.get(&old).map(|&id| (id, note)))
            .collect();

        let waiting_on = std::mem::take(&mut task.external_predecessors);
        task.external_predecessors = waiting_on
            .into_iter()
            .filter_map(|old| externals.get(&old).copied())
            .collect();

        rows.push(task);
    }

    let mut link_count = 0;
    for link in incoming.links {
        // Both ends have to be rows that actually arrived. An end that is not
        // in the map is dropped rather than kept as it stands, because the
        // number it holds belongs to a host task now.
        let (Some(&predecessor), Some(&successor)) =
            (ids.get(&link.predecessor), ids.get(&link.successor))
        else {
            continue;
        };
        let mut moved = link;
        moved.predecessor = predecessor;
        moved.successor = successor;
        if project.add_link(moved) {
            link_count += 1;
        }
    }

    (rows, ids, link_count)
}

/// Where an inserted plan came from, so the summary row can say so.
pub fn source_note(path: &Path) -> String {
    format!(
        "Inserted from {}.\n\
         This is a copy taken at the time it was inserted, so later changes to \
         that file do not appear here.",
        path.display()
    )
}

/// What to call the file when telling someone about it: its own name, or the
/// whole path when there is no name to show.
fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// The name the summary row takes: the file's name without its extension,
/// since that is what the planner filed the workstream under.
fn plan_name(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().trim().to_string())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "Subproject".to_string())
}

/// Give every incoming resource a host resource to stand for it, adding only
/// the ones the host has never heard of.
///
/// Matching is on the name because that is the only thing about a person two
/// plans can be expected to agree on: the numbers were handed out separately.
/// Two different people with one name do merge, which is the same trade the
/// Resource Names cell already makes, and is far cheaper to notice and undo
/// than a workload silently split in half.
fn merge_resources(
    project: &mut Project,
    incoming: &[Resource],
) -> HashMap<ResourceId, ResourceId> {
    let mut map = HashMap::with_capacity(incoming.len());
    for resource in incoming {
        let name = resource.name.trim();
        let held = project
            .resources
            .iter()
            .find(|existing| existing.name.trim().eq_ignore_ascii_case(name))
            .map(|existing| existing.id);

        let id = match held {
            // The host's record wins: its rates and calendar are the ones the
            // plan being added to has been costed against.
            Some(id) => id,
            None => {
                let mut copy = resource.clone();
                copy.id = project.allocate_resource_id();
                let id = copy.id;
                project.resources.push(copy);
                id
            }
        };
        map.insert(resource.id, id);
    }
    map
}

/// Bring across what the incoming plan waits on outside itself.
///
/// One purchase order referenced by two plans is still one purchase order, so a
/// reference the host already holds is reused rather than listed twice. A blank
/// reference identifies nothing and so never counts as a match.
fn merge_externals(
    project: &mut Project,
    incoming: &[ExternalDependency],
) -> HashMap<ExternalId, ExternalId> {
    let mut map = HashMap::with_capacity(incoming.len());
    for entry in incoming {
        let reference = entry.reference.trim();
        let held = if reference.is_empty() {
            None
        } else {
            project
                .external
                .iter()
                .find(|existing| {
                    existing.reference.trim().eq_ignore_ascii_case(reference)
                        && existing.source.trim().eq_ignore_ascii_case(entry.source.trim())
                })
                .map(|existing| existing.id)
        };

        let id = match held {
            Some(id) => id,
            None => {
                let mut copy = entry.clone();
                copy.id = project.allocate_external_id();
                let id = copy.id;
                project.external.push(copy);
                id
            }
        };
        map.insert(entry.id, id);
    }
    map
}

/// Where an inserted project's rows came from, kept on its summary task.
///
/// `insert` copies a plan in and only notes the file; `insert_linked`
/// remembers which task of the file each row is, so the master can refresh
/// and save the inserted plan as Project does.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SubprojectLink {
    /// Which task of the file each row is: its number in the file, then its
    /// number here. Empty for a copy, which never goes back to the file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<(TaskId, TaskId)>,
    /// The inserted plan's file, as it was picked.
    pub path: String,
    /// Project's "Link to project": changes flow both ways. Off means the
    /// rows are a copy that only remembers where it came from.
    #[serde(default)]
    pub linked: bool,
    /// Project's "Read only": the master may show the rows but not change
    /// the file.
    #[serde(default)]
    pub read_only: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom::{CustomField, CustomKind, Slot};
    use crate::model::{Assignment, Link, LinkType};
    use chrono::NaiveDate;
    use std::collections::HashSet;

    fn at_eight(y: i32, m: u32, d: u32) -> chrono::NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap()
    }

    /// A plan whose task identifiers start at 1, which is what every plan does
    /// and is exactly why they collide.
    fn plan(rows: &[(u16, &str)]) -> Project {
        let mut project = Project::blank(at_eight(2026, 8, 17));
        project.tasks.clear();
        for &(level, name) in rows {
            let id = project.allocate_task_id();
            let mut task = Task::new(id, name, 480);
            task.outline_level = level;
            project.tasks.push(task);
        }
        project
    }

    fn host() -> Project {
        plan(&[(0, "Host A"), (0, "Host B"), (0, "Host C")])
    }

    fn wing() -> Project {
        plan(&[(0, "Wing A"), (0, "Wing B"), (0, "Wing C")])
    }

    fn id_of(project: &Project, name: &str) -> TaskId {
        project
            .tasks
            .iter()
            .find(|task| task.name == name)
            .map(|task| task.id)
            .unwrap_or_else(|| panic!("no row called {name}"))
    }

    fn names(project: &Project) -> Vec<&str> {
        project.tasks.iter().map(|task| task.name.as_str()).collect()
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("aop-subproject-tests");
        alterion_fs::create_dir_all(&dir).expect("a writable temporary directory");
        dir.join(name)
    }

    #[test]
    fn the_inserted_plan_becomes_a_summary_row_named_after_the_plan() {
        let mut project = host();
        let report = insert_plan(&mut project, wing(), "East Wing", 3);

        assert_eq!(report.summary_row, 3);
        assert_eq!(report.task_count, 3, "the summary is not one of its own rows");
        assert_eq!(project.tasks[3].name, "East Wing");
        assert!(
            project.is_summary(3),
            "it carries the plan's rows, so it reads as a summary"
        );
        assert_eq!(project.descendants(3).len(), 3);
    }

    #[test]
    fn identifiers_are_reallocated_so_two_plans_using_the_same_ids_do_not_merge() {
        // Both plans hand out identifiers from 1, so both hold tasks 1, 2 and
        // 3 before anything happens. Keeping those numbers would make three
        // pairs of unrelated tasks indistinguishable to every link, booking
        // and reference in the file.
        let mut project = host();
        let incoming = wing();
        assert_eq!(
            project.tasks.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(
            incoming.tasks.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![1, 2, 3],
            "the collision is the normal case, not a contrived one"
        );

        insert_plan(&mut project, incoming, "East Wing", 3);

        let all: Vec<TaskId> = project.tasks.iter().map(|task| task.id).collect();
        let distinct: HashSet<TaskId> = all.iter().copied().collect();
        assert_eq!(all.len(), 7, "three host rows, a summary and three more");
        assert_eq!(distinct.len(), all.len(), "and no two rows share a number");

        for (row, name) in [(0, "Host A"), (1, "Host B"), (2, "Host C")] {
            assert_eq!(
                project.tasks[row].id,
                row as TaskId + 1,
                "{name} keeps the number it always had"
            );
        }
        for name in ["Wing A", "Wing B", "Wing C"] {
            assert!(
                id_of(&project, name) > 3,
                "{name} was given a number the host was not already using"
            );
        }
        assert_eq!(
            project.task(1).map(|t| t.name.as_str()),
            Some("Host A"),
            "task 1 is still the host's task 1"
        );
    }

    #[test]
    fn links_inside_the_inserted_plan_are_remapped_and_still_join_the_same_two_rows() {
        let mut project = host();
        project.add_link(Link::finish_to_start(1, 2));

        let mut incoming = wing();
        // Wing A to Wing C, under numbers the host is also using.
        incoming.links.push(Link {
            predecessor: 1,
            successor: 3,
            kind: LinkType::SS,
            lag_minutes: 480,
            ..Default::default()
        });

        let report = insert_plan(&mut project, incoming, "East Wing", 3);
        assert_eq!(report.link_count, 1);
        assert_eq!(project.links.len(), 2, "the host's own link is untouched");

        let carried = project
            .links
            .iter()
            .find(|link| link.kind == LinkType::SS)
            .expect("the inserted link survived");
        assert_eq!(carried.lag_minutes, 480, "with its lag intact");

        // Resolved through the whole plan rather than compared to a number:
        // a number the host is also using would find the host's row first, and
        // that is precisely the mistake being tested for.
        let row_named = |id: TaskId| {
            project
                .index_of(id)
                .map(|row| project.tasks[row].name.clone())
                .unwrap_or_default()
        };
        assert_eq!(row_named(carried.predecessor), "Wing A");
        assert_eq!(row_named(carried.successor), "Wing C");

        assert!(
            project.links.contains(&Link::finish_to_start(1, 2)),
            "Host A still runs into Host B"
        );
    }

    #[test]
    fn no_link_from_the_inserted_plan_lands_on_a_task_of_the_host() {
        // This is the failure the renumbering exists to prevent, and it is a
        // silent one: the plan would schedule without complaint while joining
        // rows nobody joined.
        let mut project = host();
        let mut incoming = wing();
        incoming.links.push(Link::finish_to_start(1, 2));
        incoming.links.push(Link::finish_to_start(2, 3));

        insert_plan(&mut project, incoming, "East Wing", 0);

        let host_ids: HashSet<TaskId> = HashSet::from([1, 2, 3]);
        for link in &project.links {
            assert!(
                !host_ids.contains(&link.predecessor) && !host_ids.contains(&link.successor),
                "a link from the inserted plan reached a host task: {link:?}"
            );
        }
        assert!(
            project.successors_of(1).is_empty(),
            "Host A gained nothing from a plan that never mentioned it"
        );
        assert_eq!(project.links.len(), 2, "and both incoming links survived");
    }

    #[test]
    fn everything_from_the_inserted_plan_sits_one_level_deeper_than_its_summary() {
        let mut project = host();
        let incoming = plan(&[(0, "Phase"), (1, "Cut"), (1, "Fit")]);

        let report = insert_plan(&mut project, incoming, "East Wing", 3);
        let levels: Vec<u16> = project.tasks[report.summary_row..]
            .iter()
            .map(|task| task.outline_level)
            .collect();

        assert_eq!(levels, vec![0, 1, 2, 2], "the whole shape moved down one");
        assert!(project.is_summary(report.summary_row));
        assert!(project.is_summary(report.summary_row + 1), "and Phase still is");
    }

    #[test]
    fn the_summary_takes_the_outline_level_of_the_row_it_displaces() {
        let mut project = plan(&[(0, "Programme"), (1, "Host A"), (1, "Host B")]);

        let report = insert_plan(&mut project, wing(), "East Wing", 2);

        assert_eq!(
            project.tasks[report.summary_row].outline_level, 1,
            "it goes in beside the row it pushed down, not above it"
        );
        assert_eq!(project.tasks[report.summary_row + 1].outline_level, 2);
        assert_eq!(
            project.parent_index(report.summary_row),
            Some(0),
            "so it belongs to the programme it was dropped into"
        );
    }

    #[test]
    fn existing_rows_are_pushed_down_rather_than_overwritten() {
        let mut project = host();
        insert_plan(&mut project, wing(), "East Wing", 1);

        assert_eq!(
            names(&project),
            vec![
                "Host A",
                "East Wing",
                "Wing A",
                "Wing B",
                "Wing C",
                "Host B",
                "Host C"
            ]
        );
    }

    #[test]
    fn an_insertion_point_past_the_end_is_clamped_rather_than_panicking() {
        let mut project = host();
        let report = insert_plan(&mut project, wing(), "East Wing", 999);
        assert_eq!(report.summary_row, 3, "it lands at the end");
        assert_eq!(names(&project).last(), Some(&"Wing C"));

        let mut empty = Project::blank(at_eight(2026, 8, 17));
        empty.tasks.clear();
        let report = insert_plan(&mut empty, wing(), "East Wing", 7);
        assert_eq!(report.summary_row, 0);
        assert_eq!(empty.tasks[0].outline_level, 0, "there is nothing to sit under");
    }

    #[test]
    fn a_resource_of_the_same_name_is_the_same_person_and_is_not_duplicated() {
        let mut project = host();
        let ana = project.add_resource("Ana Reyes");
        if let Some(resource) = project.resources.iter_mut().find(|r| r.id == ana) {
            resource.standard_rate = 95.0;
        }

        let mut incoming = wing();
        // Numbered from 1 in its own plan, spelled differently, and priced
        // differently as well.
        let their_ana = incoming.add_resource("ana reyes");
        if let Some(resource) = incoming.resources.iter_mut().find(|r| r.id == their_ana) {
            resource.standard_rate = 40.0;
        }
        let rig = incoming.add_resource("Rig");
        incoming.tasks[0].assignments = vec![
            Assignment {
                resource: their_ana,
                units: 0.5,
                ..Default::default()
            },
            Assignment {
                resource: rig,
                units: 1.0,
                ..Default::default()
            },
        ];

        insert_plan(&mut project, incoming, "East Wing", 3);

        assert_eq!(project.resources.len(), 2, "Ana was not listed twice");
        assert_eq!(
            project.resource(ana).map(|r| r.standard_rate),
            Some(95.0),
            "and the host's rate for her stands"
        );

        let row = project
            .tasks
            .iter()
            .find(|task| task.name == "Wing A")
            .expect("the booked row came across");
        assert_eq!(row.assignments[0].resource, ana, "booked onto the host's Ana");
        assert_eq!(row.assignments[0].units, 0.5, "at the units she was given");
        assert_ne!(row.assignments[1].resource, ana);
        assert_eq!(
            project.resource(row.assignments[1].resource).map(|r| r.name.as_str()),
            Some("Rig"),
            "and the rig the host had never heard of came with her"
        );
    }

    #[test]
    fn the_host_keeps_its_own_name_for_a_slot_but_the_values_still_come_across() {
        let text1 = Slot::new(CustomKind::Text, 1);
        let text2 = Slot::new(CustomKind::Text, 2);

        let mut project = host();
        let mut theirs = CustomField::new(text1);
        theirs.title = "Department".into();
        project.custom_fields.insert(text1, theirs);

        let mut incoming = wing();
        let mut clashing = CustomField::new(text1);
        clashing.title = "Risk".into();
        incoming.custom_fields.insert(text1, clashing);
        let mut spare = CustomField::new(text2);
        spare.title = "Owner".into();
        incoming.custom_fields.insert(text2, spare);
        incoming.set_custom_value(0, text1, "High");
        incoming.set_custom_value(0, text2, "Sam");

        let report = insert_plan(&mut project, incoming, "East Wing", 3);

        assert_eq!(
            project.custom_fields.get(&text1).map(|f| f.title()),
            Some("Department".to_string()),
            "one column cannot carry two names, and the host's is the one in use"
        );
        assert_eq!(
            project.custom_fields.get(&text2).map(|f| f.title()),
            Some("Owner".to_string()),
            "a slot the host never used is free to take the incoming name"
        );

        let row = report.summary_row + 1;
        assert_eq!(project.custom_value(row, text1), "High");
        assert_eq!(project.custom_value(row, text2), "Sam");
    }

    #[test]
    fn external_dependencies_come_across_without_taking_over_the_hosts_own() {
        use crate::model::ExternalDependency;

        let mut project = host();
        project.external.push(ExternalDependency {
            id: 1,
            reference: "PO-12".into(),
            label: "Steel".into(),
            source: "Purchasing".into(),
            available: at_eight(2026, 9, 1),
            notes: String::new(),
        });
        project.tasks[0].external_predecessors = vec![1];

        let mut incoming = wing();
        // Numbered 1 in its own plan, exactly like the host's.
        incoming.external.push(ExternalDependency {
            id: 1,
            reference: "PO-88".into(),
            label: "Glazing".into(),
            source: "Purchasing".into(),
            available: at_eight(2026, 10, 1),
            notes: String::new(),
        });
        incoming.tasks[0].external_predecessors = vec![1];

        let report = insert_plan(&mut project, incoming, "East Wing", 3);

        assert_eq!(project.external.len(), 2, "two different orders, two entries");
        let ids: HashSet<ExternalId> = project.external.iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), 2, "and they do not share a number");

        assert_eq!(
            project.externals_of(0).iter().map(|e| e.reference.as_str()).collect::<Vec<_>>(),
            vec!["PO-12"],
            "Host A still waits on the order it always waited on"
        );
        assert_eq!(
            project
                .externals_of(report.summary_row + 1)
                .iter()
                .map(|e| e.reference.as_str())
                .collect::<Vec<_>>(),
            vec!["PO-88"],
            "and Wing A waits on its own"
        );
    }

    #[test]
    fn a_plan_on_disk_is_inserted_whole_and_says_where_it_came_from() {
        let path = scratch("East Wing.aprj");
        let mut saved = wing();
        saved.links.push(Link::finish_to_start(1, 2));
        crate::persist::save(&path, &saved).expect("a plan can be written to a scratch directory");

        let mut project = host();
        let report = insert(&mut project, &path, 3).expect("and read back in");

        assert_eq!(report.task_count, 3);
        assert_eq!(report.link_count, 1);
        assert_eq!(
            project.tasks[report.summary_row].name, "East Wing",
            "the row is named after the file, without the extension"
        );
        let note = &project.tasks[report.summary_row].notes;
        assert!(note.contains("East Wing.aprj"), "the note says which file");
        assert!(
            note.contains("copy"),
            "and that it is a copy, since nothing will refresh it"
        );

        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_reported_in_words_rather_than_panicking() {
        let mut project = host();
        let missing = scratch("no-such-plan.aprj");
        let _ = alterion_fs::remove_file(&missing);

        let error = insert(&mut project, &missing, 1).expect_err("there is no such file");
        let said = error.to_string();
        assert!(said.contains("no-such-plan.aprj"), "it names the file: {said}");
        assert!(said.contains("nothing was inserted"), "and says so: {said}");
        assert_eq!(names(&project), vec!["Host A", "Host B", "Host C"]);
    }

    #[test]
    fn a_plan_with_no_tasks_is_refused_rather_than_leaving_a_bare_row() {
        let path = scratch("Nothing Yet.aprj");
        let mut blank = Project::blank(at_eight(2026, 8, 17));
        blank.tasks.clear();
        crate::persist::save(&path, &blank).expect("a plan can be written to a scratch directory");

        let mut project = host();
        let error = insert(&mut project, &path, 1).expect_err("there was nothing in it");
        assert!(error.to_string().contains("no tasks"), "{error}");
        assert_eq!(
            project.tasks.len(),
            3,
            "an empty summary would read like an insertion that worked"
        );

        let _ = alterion_fs::remove_file(&path);
    }

    /// Save `plan` to a scratch file named `name` and link it into the host
    /// at the end, as Insert Project with "Link to project" does.
    fn linked_host(name: &str, saved: &Project, read_only: bool) -> (Project, std::path::PathBuf, usize) {
        let path = scratch(name);
        crate::persist::save(&path, saved).expect("a plan can be written to a scratch directory");
        let mut project = host();
        let report = insert_linked(&mut project, &path, 3, read_only).expect("and linked in");
        (project, path, report.summary_row)
    }

    #[test]
    fn a_copied_insertion_remembers_its_file_but_is_not_linked() {
        let path = scratch("Copied Wing.aprj");
        crate::persist::save(&path, &wing()).unwrap();
        let mut project = host();
        let report = insert(&mut project, &path, 3).unwrap();
        let link = project.tasks[report.summary_row].subproject.clone().expect("the file is remembered");
        assert!(!link.linked);
        assert!(link.tasks.is_empty(), "a copy never goes back, so it needs no map");
        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn a_linked_insertion_remembers_which_task_of_the_file_each_row_is() {
        let (project, path, row) = linked_host("Linked Map.aprj", &wing(), false);
        let link = project.tasks[row].subproject.clone().expect("linked");
        assert!(link.linked && !link.read_only);
        assert_eq!(link.tasks.len(), 3);
        for (file, here) in &link.tasks {
            let name = &project.task(*here).unwrap().name;
            assert_eq!(name, &wing().tasks[(*file - 1) as usize].name);
        }
        assert!(project.tasks[row].notes.contains("Linked"));
        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn a_plan_this_application_cannot_write_is_linked_read_only() {
        let path = scratch("Linked Foreign.xml");
        crate::mspdi_write::save(&path, &wing()).unwrap();
        let mut project = host();
        let report = insert_linked(&mut project, &path, 3, false).expect("a Project XML file inserts");
        assert!(project.tasks[report.summary_row].subproject.as_ref().unwrap().read_only);
        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn refreshing_reads_the_file_again_and_keeps_links_from_the_master() {
        let (mut project, path, row) = linked_host("Linked Refresh.aprj", &wing(), false);
        let wing_b = id_of(&project, "Wing B");
        project.add_link(Link::finish_to_start(1, wing_b));

        // Someone edits the file on its own: renames a task and adds one.
        let mut edited = crate::persist::open(&path).unwrap();
        edited.tasks[1].name = "Wing B revised".into();
        let id = edited.allocate_task_id();
        edited.tasks.push(Task::new(id, "Wing D", 480));
        crate::persist::save(&path, &edited).unwrap();

        let refreshed = refresh_linked(&mut project, row).unwrap();
        assert_eq!(refreshed.task_count, 4);
        assert_eq!(refreshed.kept_cross_links, 1);
        assert_eq!(refreshed.lost_cross_links, 0);
        assert_eq!(project.task(wing_b).map(|t| t.name.as_str()), Some("Wing B revised"), "same row number");
        assert!(project.links.contains(&Link::finish_to_start(1, wing_b)), "Host A still drives it");
        assert_eq!(project.descendants(row).len(), 4);
        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn a_link_to_a_task_the_file_no_longer_has_is_counted_as_lost() {
        let (mut project, path, row) = linked_host("Linked Lost.aprj", &wing(), false);
        let wing_c = id_of(&project, "Wing C");
        project.add_link(Link::finish_to_start(wing_c, 1));

        let mut edited = crate::persist::open(&path).unwrap();
        edited.tasks.pop();
        crate::persist::save(&path, &edited).unwrap();

        let refreshed = refresh_linked(&mut project, row).unwrap();
        assert_eq!(refreshed.lost_cross_links, 1);
        assert!(project.predecessors_of(1).is_empty());
        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn saving_writes_the_rows_back_under_the_files_own_numbers() {
        let mut saved = wing();
        saved.add_resource("Ana Reyes");
        let (mut project, path, row) = linked_host("Linked Save.aprj", &saved, false);
        let wing_a = id_of(&project, "Wing A");
        let row_a = project.index_of(wing_a).unwrap();
        project.tasks[row_a].name = "Wing A, edited in the master".into();

        let results = save_linked(&project, "Programme.aprj");
        assert_eq!(results.len(), 1);
        results[0].1.as_ref().expect("written");

        let back = crate::persist::open(&path).unwrap();
        assert_eq!(back.tasks.len(), 3);
        assert_eq!(back.tasks[0].id, 1, "the file's own number");
        assert_eq!(back.tasks[0].name, "Wing A, edited in the master");
        assert_eq!(back.tasks[0].outline_level, 0, "at the file's own depth");
        assert_eq!(back.resources.len(), 1, "the file's resources are its own");
        assert!(project.tasks[row].subproject.as_ref().is_some_and(|l| l.linked));
        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn a_link_from_the_master_reaches_the_file_as_an_outside_dependency() {
        let (mut project, path, row) = linked_host("Linked Ghost.aprj", &wing(), false);
        let wing_a = id_of(&project, "Wing A");
        project.add_link(Link::finish_to_start(2, wing_a));
        let host_b_finish = at_eight(2026, 9, 4);
        project.tasks[1].scheduled.finish = host_b_finish;

        write_back(&project, row, "Programme.aprj").unwrap();
        let back = crate::persist::open(&path).unwrap();
        assert_eq!(back.external.len(), 1);
        let ghost = &back.external[0];
        assert_eq!(ghost.source, GHOST_SOURCE);
        assert_eq!(ghost.label, "Host B");
        assert_eq!(ghost.available, host_b_finish);
        assert_eq!(back.tasks[0].external_predecessors, vec![ghost.id], "Wing A waits for it");

        // Saving again rewrites the placeholder rather than adding another,
        // and reading the file back does not bring it into the master.
        write_back(&project, row, "Programme.aprj").unwrap();
        assert_eq!(crate::persist::open(&path).unwrap().external.len(), 1);
        refresh_linked(&mut project, row).unwrap();
        assert!(project.external.is_empty(), "the master holds the link itself");
        assert!(project.links.contains(&Link::finish_to_start(2, wing_a)));
        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn a_read_only_insertion_is_never_written() {
        let (project, path, row) = linked_host("Linked Read Only.aprj", &wing(), true);
        let error = write_back(&project, row, "Programme.aprj").expect_err("read only");
        assert!(matches!(error, SubprojectError::ReadOnly { .. }));
        assert!(save_linked(&project, "Programme.aprj").is_empty());
        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn expanding_a_linked_insertion_reads_it_and_collapsing_does_not() {
        let (mut project, path, row) = linked_host("Linked Expand.aprj", &wing(), false);
        assert!(set_expanded(&mut project, row, false).unwrap().is_none());
        assert!(project.tasks[row].collapsed);
        assert!(set_expanded(&mut project, row, true).unwrap().is_some());
        assert!(!project.tasks[row].collapsed);
        assert_eq!(
            refresh_linked(&mut host(), 0).map(|_| ()).map_err(|e| e.to_string()),
            Err(SubprojectError::NotLinked.to_string())
        );
        let _ = alterion_fs::remove_file(&path);
    }
}

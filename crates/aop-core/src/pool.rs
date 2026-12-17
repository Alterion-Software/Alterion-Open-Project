//! Sharing resources between plans: Project's Share Resources and its
//! resource pool.
//!
//! A sharer plan names the pool file it takes its resources from, and which
//! side wins when the two disagree about a resource. A plan that names no
//! pool uses its own resources, as every plan has until now.
//!
//! Project's rules, which this follows:
//!
//! - A resource is the same resource in both files when it has the same name.
//!   The identifiers were handed out separately in each file, so they agree
//!   on nothing.
//! - Sharing copies every pool resource into the sharer and every sharer
//!   resource the pool lacks into the pool, so both lists end up the same.
//! - When both files hold a resource and its details differ (rates, maximum
//!   units, calendar, anything but its number), "Pool takes precedence" puts
//!   the pool's details into the sharer and "Sharer takes precedence" puts the
//!   sharer's into the pool. The same rule covers the base calendar the
//!   resource works to.
//! - The pool keeps a copy of every sharer's assignments, so the pool can show
//!   each person's load across every plan that books them. Update Resource
//!   Pool writes the sharer's current assignments there; Refresh Resource
//!   Pool brings the pool's resource details back without writing anything.
//! - Going back to "Use own resources" keeps every resource in the sharer,
//!   so no assignment is left naming nobody, and takes the sharer's
//!   assignments out of the pool.
//!
//! The pool records its sharers in the same `PoolLink` a sharer uses to name
//! its pool: a sharer's link names a pool file, and a pool's link names none
//! and lists its sharers instead. One field on the plan, so a plan cannot be
//! both, which Project does not allow either.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};

use crate::model::{Project, Resource, ResourceId};

/// The pool a plan shares its resources with, or, in the pool itself, the
/// plans that share its resources.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoolLink {
    /// The pool plan's file, as it was picked. Empty in the pool itself.
    #[serde(default)]
    pub path: String,
    /// Project's "Pool takes precedence". Off means "Sharer takes
    /// precedence": this plan's own resource details win a conflict.
    #[serde(default)]
    pub pool_wins: bool,
    /// In a pool, the plans sharing its resources and what each has booked.
    /// Empty in a sharer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sharers: Vec<Sharer>,
}

impl PoolLink {
    /// Whether this link is a pool's list of sharers rather than a sharer's
    /// pointer to its pool.
    pub fn is_pool(&self) -> bool {
        self.path.is_empty()
    }
}

/// One plan sharing a pool, as the pool remembers it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sharer {
    /// The sharer's file, as it named itself when it joined.
    pub path: String,
    /// Its assignments of pool resources, as of its last update.
    #[serde(default)]
    pub bookings: Vec<Booking>,
}

/// One assignment a sharer holds, copied into the pool so the pool can add
/// up a person's load across plans.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Booking {
    /// The pool's own number for the resource.
    pub resource: ResourceId,
    /// The task it is on, by name, for anyone reading the pool's list.
    pub task: String,
    pub start: NaiveDateTime,
    pub finish: NaiveDateTime,
    /// Work on the assignment, in minutes.
    pub work_minutes: i64,
    /// Units, 1.0 being one full-time resource.
    pub units: f64,
}

/// What one synchronisation changed, so the caller can say so.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Merge {
    /// Resources the sharer had and the pool did not.
    pub added_to_pool: usize,
    /// Resources the pool had and the sharer did not.
    pub added_to_sharer: usize,
    /// Resources both held with different details, settled by precedence.
    pub conflicts: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolError {
    /// The plan asked to share is itself a pool with sharers of its own.
    SharerIsPool,
    /// The plan picked as the pool is sharing another pool's resources.
    PoolIsSharer { pool: String },
    /// The plan picked as the pool is the plan doing the sharing.
    SameFile,
    /// The sharer has not been saved, so the pool would have no file to
    /// record against its assignments.
    Unsaved,
    /// The plan shares no pool, so there is nothing to update or refresh.
    NotSharing,
}

impl std::fmt::Display for PoolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PoolError::SharerIsPool => write!(
                f,
                "This plan is the resource pool for other plans, so it cannot take its resources from another pool."
            ),
            PoolError::PoolIsSharer { pool } => write!(
                f,
                "{pool} shares the resources of another pool, so it cannot be a pool itself. Pick that pool instead."
            ),
            PoolError::SameFile => write!(f, "A plan cannot be its own resource pool."),
            PoolError::Unsaved => write!(
                f,
                "Save this plan first. The pool records each sharer's assignments against its file."
            ),
            PoolError::NotSharing => write!(f, "This plan uses its own resources, so there is no pool to update."),
        }
    }
}

impl std::error::Error for PoolError {}

/// The pool file this plan shares, when it is a sharer.
pub fn pool_of(project: &Project) -> Option<&PoolLink> {
    project.pool.as_ref().filter(|link| !link.is_pool())
}

/// The plans sharing this one's resources, when it is a pool.
pub fn sharers_of(project: &Project) -> &[Sharer] {
    match &project.pool {
        Some(link) if link.is_pool() => &link.sharers,
        _ => &[],
    }
}

/// Make `sharer` share the resources of `pool`, Project's "Use resources
/// from" in Share Resources.
///
/// Both plans change: the sharer gains the pool's resources and the link,
/// and the pool gains the sharer's resources and its assignments. The caller
/// saves the pool.
pub fn share(
    sharer: &mut Project,
    sharer_path: &str,
    pool: &mut Project,
    pool_path: &str,
    pool_wins: bool,
) -> Result<Merge, PoolError> {
    if sharer_path.trim().is_empty() {
        return Err(PoolError::Unsaved);
    }
    if same_file(sharer_path, pool_path) {
        return Err(PoolError::SameFile);
    }
    if !sharers_of(sharer).is_empty() {
        return Err(PoolError::SharerIsPool);
    }
    if pool_of(pool).is_some() {
        return Err(PoolError::PoolIsSharer { pool: file_label(pool_path) });
    }

    let merge = synchronise(sharer, pool, pool_wins);
    sharer.pool = Some(PoolLink { path: pool_path.to_string(), pool_wins, sharers: Vec::new() });
    record(pool, sharer_path, bookings_of(sharer, pool));
    Ok(merge)
}

/// Project's Update Resource Pool: write this sharer's assignments, and its
/// resource details where the sharer takes precedence, into the pool. The
/// caller saves the pool.
pub fn update(sharer: &mut Project, sharer_path: &str, pool: &mut Project) -> Result<Merge, PoolError> {
    let pool_wins = pool_of(sharer).ok_or(PoolError::NotSharing)?.pool_wins;
    if sharer_path.trim().is_empty() {
        return Err(PoolError::Unsaved);
    }
    let merge = synchronise(sharer, pool, pool_wins);
    record(pool, sharer_path, bookings_of(sharer, pool));
    Ok(merge)
}

/// Project's Refresh Resource Pool: bring the pool's resources into this
/// sharer. Nothing is written to the pool, which is the difference from
/// Update, so the pool is only read.
pub fn refresh(sharer: &mut Project, pool: &Project) -> Result<Merge, PoolError> {
    let pool_wins = pool_of(sharer).ok_or(PoolError::NotSharing)?.pool_wins;
    // The same merge Update makes, against a copy that is then dropped: a
    // sharer that takes precedence keeps its own details, and nothing it
    // holds goes anywhere until it updates.
    let mut copy = pool.clone();
    let merge = synchronise(sharer, &mut copy, pool_wins);
    Ok(Merge { added_to_pool: 0, ..merge })
}

/// Project's "Use own resources": the sharer stops sharing. Every resource
/// stays in the sharer, so no assignment is left naming nobody. When the
/// pool is at hand its record of the sharer goes too; the caller saves it.
pub fn stop_sharing(sharer: &mut Project, sharer_path: &str, pool: Option<&mut Project>) {
    sharer.pool = None;
    if let Some(pool) = pool {
        forget(pool, sharer_path);
    }
}

/// Take one sharer off a pool's list, Project's Break Link in the pool's
/// Share Resources. Its assignments stop counting towards the pool's load.
/// Returns whether it was there.
pub fn forget(pool: &mut Project, sharer_path: &str) -> bool {
    let Some(link) = pool.pool.as_mut().filter(|link| link.is_pool()) else {
        return false;
    };
    let before = link.sharers.len();
    link.sharers.retain(|entry| !same_file(&entry.path, sharer_path));
    let removed = link.sharers.len() != before;
    if link.sharers.is_empty() {
        pool.pool = None;
    }
    removed
}

/// A sharer's assignments, as the pool would record them: each against the
/// pool's resource of the same name. Summary rows carry no assignments of
/// their own in this model's reading, so only work rows are counted.
pub fn bookings_of(sharer: &Project, pool: &Project) -> Vec<Booking> {
    let mut bookings = Vec::new();
    for (index, task) in sharer.tasks.iter().enumerate() {
        if sharer.is_summary(index) || !task.active {
            continue;
        }
        for assignment in &task.assignments {
            let Some(theirs) = sharer.resource(assignment.resource) else { continue };
            let Some(ours) = find_named(&pool.resources, &theirs.name) else { continue };
            let work = assignment
                .work_minutes
                .unwrap_or_else(|| (task.scheduled.duration_minutes as f64 * assignment.units).round() as i64);
            bookings.push(Booking {
                resource: pool.resources[ours].id,
                task: task.name.clone(),
                start: task.scheduled.start,
                finish: task.scheduled.finish,
                work_minutes: work,
                units: assignment.units,
            });
        }
    }
    bookings
}

/// Bookings other plans hold on the pool's resource called `name`, leaving
/// out the plan at `except` (the one asking, whose own bookings it already
/// has). Each comes with the sharer that holds it.
pub fn booked_elsewhere<'a>(pool: &'a Project, name: &str, except: &str) -> Vec<(&'a Sharer, &'a Booking)> {
    let Some(at) = find_named(&pool.resources, name) else { return Vec::new() };
    let id = pool.resources[at].id;
    sharers_of(pool)
        .iter()
        .filter(|entry| !same_file(&entry.path, except))
        .flat_map(|entry| entry.bookings.iter().filter(move |b| b.resource == id).map(move |b| (entry, b)))
        .collect()
}

/// A pool resource booked past its maximum units once every sharer's
/// assignments are added together.
#[derive(Debug, Clone, PartialEq)]
pub struct Overbooked {
    pub resource: String,
    /// When the peak begins.
    pub from: NaiveDateTime,
    /// The units booked at the peak.
    pub units: f64,
    /// The resource's maximum units.
    pub max_units: f64,
    /// How many plans contribute to the peak.
    pub plans: usize,
}

/// Every pool resource that the sharers together book past its maximum,
/// with the worst moment for each. This is the overallocation only the pool
/// can see: each sharer on its own may book the person within limits.
pub fn overbooked(pool: &Project) -> Vec<Overbooked> {
    let mut found = Vec::new();
    for resource in &pool.resources {
        if resource.kind != crate::model::ResourceKind::Work {
            continue;
        }
        // Units go up at each start and down at each finish; walking the
        // moments in order gives the load between them. Finishes sort before
        // starts at the same moment, because one task ending as the next
        // begins is a handover, not an overlap.
        let mut moments: Vec<(NaiveDateTime, bool, f64, usize)> = Vec::new();
        for (plan, entry) in sharers_of(pool).iter().enumerate() {
            for booking in entry.bookings.iter().filter(|b| b.resource == resource.id && b.finish > b.start) {
                moments.push((booking.start, true, booking.units, plan));
                moments.push((booking.finish, false, booking.units, plan));
            }
        }
        moments.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));

        let mut load = 0.0;
        let mut live: HashMap<usize, usize> = HashMap::new();
        let mut worst: Option<Overbooked> = None;
        for (when, starts, units, plan) in moments {
            if starts {
                load += units;
                *live.entry(plan).or_default() += 1;
            } else {
                load -= units;
                if let Some(count) = live.get_mut(&plan) {
                    *count -= 1;
                    if *count == 0 {
                        live.remove(&plan);
                    }
                }
            }
            // A thousandth of a unit is rounding, not overallocation.
            if starts && load > resource.max_units + 1e-3 && worst.as_ref().is_none_or(|w| load > w.units + 1e-9) {
                worst = Some(Overbooked {
                    resource: resource.name.clone(),
                    from: when,
                    units: load,
                    max_units: resource.max_units,
                    plans: live.len(),
                });
            }
        }
        found.extend(worst);
    }
    found
}

/// Settle the two resource lists against each other by name, adding what
/// either side lacks and resolving differences by precedence.
fn synchronise(sharer: &mut Project, pool: &mut Project, pool_wins: bool) -> Merge {
    let mut merge = Merge::default();

    for index in 0..sharer.resources.len() {
        let name = sharer.resources[index].name.clone();
        match find_named(&pool.resources, &name) {
            None => {
                let mut copy = sharer.resources[index].clone();
                copy.id = pool.allocate_resource_id();
                carry_calendar(sharer, pool, &copy.base_calendar, false);
                pool.resources.push(copy);
                merge.added_to_pool += 1;
            }
            Some(at) => {
                if same_details(&sharer.resources[index], &pool.resources[at]) {
                    continue;
                }
                merge.conflicts += 1;
                if pool_wins {
                    let winner = pool.resources[at].clone();
                    carry_calendar(pool, sharer, &winner.base_calendar, true);
                    adopt(&mut sharer.resources[index], &winner);
                } else {
                    let winner = sharer.resources[index].clone();
                    carry_calendar(sharer, pool, &winner.base_calendar, true);
                    adopt(&mut pool.resources[at], &winner);
                }
            }
        }
    }

    for index in 0..pool.resources.len() {
        if find_named(&sharer.resources, &pool.resources[index].name).is_some() {
            continue;
        }
        let mut copy = pool.resources[index].clone();
        copy.id = sharer.allocate_resource_id();
        carry_calendar(pool, sharer, &copy.base_calendar, false);
        sharer.resources.push(copy);
        merge.added_to_sharer += 1;
    }

    merge
}

/// Put a sharer's bookings on the pool's list, replacing what it had there.
fn record(pool: &mut Project, sharer_path: &str, bookings: Vec<Booking>) {
    let link = match &mut pool.pool {
        Some(link) if link.is_pool() => link,
        slot => slot.insert(PoolLink { path: String::new(), pool_wins: false, sharers: Vec::new() }),
    };
    match link.sharers.iter_mut().find(|entry| same_file(&entry.path, sharer_path)) {
        Some(entry) => entry.bookings = bookings,
        None => link.sharers.push(Sharer { path: sharer_path.to_string(), bookings }),
    }
}

/// Take on another resource's details while keeping this file's number for
/// it, which everything in this file that books the resource refers to.
fn adopt(into: &mut Resource, from: &Resource) {
    let id = into.id;
    *into = from.clone();
    into.id = id;
}

/// Whether two resources differ in anything but their number.
fn same_details(a: &Resource, b: &Resource) -> bool {
    let mut b = b.clone();
    b.id = a.id;
    // Resource has no equality of its own; its saved form is the complete
    // statement of what it holds, so comparing that compares everything.
    serde_json::to_value(a).ok() == serde_json::to_value(&b).ok()
}

/// Bring the base calendar called `name` from `from` into `to`, so a
/// resource that arrives keeps the working time it was costed against.
/// `overwrite` replaces a calendar of the same name `to` already has, which
/// is what precedence means for calendars.
fn carry_calendar(from: &Project, to: &mut Project, name: &str, overwrite: bool) {
    if name.trim().is_empty() {
        return;
    }
    let Some(calendar) = from.calendar_named(name).cloned() else { return };
    match to.calendar_named_mut(name) {
        Some(held) if overwrite => *held = calendar,
        Some(_) => {}
        None => to.calendars.push(calendar),
    }
}

/// The row of the resource called `name`, matched the way Project matches
/// pool resources: by name, ignoring case and surrounding spaces.
fn find_named(resources: &[Resource], name: &str) -> Option<usize> {
    let name = name.trim();
    resources.iter().position(|r| r.name.trim().eq_ignore_ascii_case(name))
}

/// Whether two recorded paths name one file. Written the same way they are
/// the same; otherwise the file system is asked, so `./pool.aprj` and the
/// full path agree.
fn same_file(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (alterion_fs::canonicalize(a), alterion_fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn file_label(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Assignment, Task};
    use chrono::NaiveDate;

    fn at(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    fn plan(people: &[(&str, f64)]) -> Project {
        let mut project = Project::blank(at(2026, 8, 17, 8));
        project.tasks.clear();
        for &(name, rate) in people {
            let id = project.add_resource(name);
            if let Some(r) = project.resources.iter_mut().find(|r| r.id == id) {
                r.standard_rate = rate;
            }
        }
        project
    }

    fn rate(project: &Project, name: &str) -> f64 {
        project.resources[find_named(&project.resources, name).expect("resource present")].standard_rate
    }

    /// A one-row plan booking `who` at `units` over a scheduled span.
    fn booking_plan(who: &str, units: f64, start: NaiveDateTime, finish: NaiveDateTime) -> Project {
        let mut project = plan(&[(who, 50.0)]);
        let id = project.resources[0].id;
        let task_id = project.allocate_task_id();
        let mut task = Task::new(task_id, "Install", 480);
        task.assignments.push(Assignment { resource: id, units, ..Default::default() });
        task.scheduled.start = start;
        task.scheduled.finish = finish;
        task.scheduled.duration_minutes = 480;
        project.tasks.push(task);
        project
    }

    #[test]
    fn sharing_makes_both_lists_the_same_by_name() {
        let mut sharer = plan(&[("Ana Reyes", 90.0), ("Crane", 200.0)]);
        let mut pool = plan(&[("ana reyes", 90.0), ("Sam Ito", 70.0)]);

        let merge = share(&mut sharer, "/plans/wing.aprj", &mut pool, "/plans/pool.aprj", true).unwrap();

        assert_eq!(merge, Merge { added_to_pool: 1, added_to_sharer: 1, conflicts: 1 });
        for project in [&sharer, &pool] {
            assert_eq!(project.resources.len(), 3, "Ana once, Crane and Sam");
        }
        assert_eq!(pool_of(&sharer).map(|l| l.path.as_str()), Some("/plans/pool.aprj"));
        assert_eq!(sharers_of(&pool).len(), 1);
        assert_eq!(sharers_of(&pool)[0].path, "/plans/wing.aprj");
    }

    #[test]
    fn pool_takes_precedence_puts_the_pools_details_into_the_sharer() {
        let mut sharer = plan(&[("Ana Reyes", 40.0)]);
        let mut pool = plan(&[("Ana Reyes", 95.0)]);
        share(&mut sharer, "/s.aprj", &mut pool, "/p.aprj", true).unwrap();
        assert_eq!(rate(&sharer, "Ana Reyes"), 95.0);
        assert_eq!(rate(&pool, "Ana Reyes"), 95.0, "the pool is untouched");
    }

    #[test]
    fn sharer_takes_precedence_puts_the_sharers_details_into_the_pool() {
        let mut sharer = plan(&[("Ana Reyes", 40.0)]);
        let mut pool = plan(&[("Ana Reyes", 95.0)]);
        share(&mut sharer, "/s.aprj", &mut pool, "/p.aprj", false).unwrap();
        assert_eq!(rate(&pool, "Ana Reyes"), 40.0);
        assert_eq!(rate(&sharer, "Ana Reyes"), 40.0, "the sharer is untouched");
    }

    #[test]
    fn each_file_keeps_its_own_number_for_a_shared_resource() {
        // The pool numbers Ana 2 and the sharer numbers her 1. Every booking
        // in the sharer says 1, so adopting the pool's number would move them
        // all onto whoever the sharer holds as 2.
        let mut sharer = plan(&[("Ana Reyes", 40.0)]);
        let mut pool = plan(&[("Sam Ito", 70.0), ("Ana Reyes", 95.0)]);
        let theirs = sharer.resources[0].id;
        let ours = pool.resources[1].id;
        assert_ne!(theirs, ours);

        share(&mut sharer, "/s.aprj", &mut pool, "/p.aprj", true).unwrap();
        let ana_in_sharer = &sharer.resources[find_named(&sharer.resources, "Ana Reyes").unwrap()];
        let ana_in_pool = &pool.resources[find_named(&pool.resources, "Ana Reyes").unwrap()];
        assert_eq!(ana_in_sharer.id, theirs);
        assert_eq!(ana_in_pool.id, ours);
    }

    #[test]
    fn precedence_carries_the_base_calendar_a_resource_works_to() {
        use crate::calendar::WorkCalendar;
        let mut sharer = plan(&[("Ana Reyes", 40.0)]);
        let mut pool = plan(&[("Ana Reyes", 40.0)]);
        let mut nights = WorkCalendar::standard();
        nights.name = "Nights".into();
        pool.calendars.push(nights.clone());
        pool.resources[0].base_calendar = "Nights".into();

        share(&mut sharer, "/s.aprj", &mut pool, "/p.aprj", true).unwrap();
        assert_eq!(sharer.resources[0].base_calendar, "Nights");
        assert!(sharer.calendar_named("Nights").is_some(), "the calendar came with her");
    }

    #[test]
    fn the_pool_records_the_sharers_assignments_against_its_own_resource() {
        let mut sharer = booking_plan("Ana Reyes", 0.5, at(2026, 9, 1, 8), at(2026, 9, 1, 17));
        let mut pool = plan(&[("Sam Ito", 70.0), ("Ana Reyes", 50.0)]);
        share(&mut sharer, "/s.aprj", &mut pool, "/p.aprj", true).unwrap();

        let bookings = &sharers_of(&pool)[0].bookings;
        assert_eq!(bookings.len(), 1);
        assert_eq!(bookings[0].resource, pool.resources[1].id, "the pool's Ana, not the sharer's number");
        assert_eq!(bookings[0].units, 0.5);
        assert_eq!(bookings[0].work_minutes, 240, "duration times units");
    }

    #[test]
    fn update_replaces_the_sharers_bookings_rather_than_adding_to_them() {
        let mut sharer = booking_plan("Ana Reyes", 1.0, at(2026, 9, 1, 8), at(2026, 9, 1, 17));
        let mut pool = plan(&[]);
        share(&mut sharer, "/s.aprj", &mut pool, "/p.aprj", true).unwrap();
        sharer.tasks[0].assignments[0].units = 0.25;
        update(&mut sharer, "/s.aprj", &mut pool).unwrap();

        assert_eq!(sharers_of(&pool).len(), 1, "one sharer, still");
        assert_eq!(sharers_of(&pool)[0].bookings.len(), 1);
        assert_eq!(sharers_of(&pool)[0].bookings[0].units, 0.25);
    }

    #[test]
    fn refresh_reads_the_pool_without_writing_to_it() {
        let mut sharer = plan(&[("Ana Reyes", 40.0)]);
        let mut pool = plan(&[]);
        share(&mut sharer, "/s.aprj", &mut pool, "/p.aprj", true).unwrap();

        // The pool raises her rate and gains a person; the sharer adds one.
        let at_pool = find_named(&pool.resources, "Ana Reyes").unwrap();
        pool.resources[at_pool].standard_rate = 120.0;
        pool.add_resource("Sam Ito");
        sharer.add_resource("Crane");
        let before = pool.resources.len();

        let merge = refresh(&mut sharer, &pool).unwrap();
        assert_eq!(rate(&sharer, "Ana Reyes"), 120.0);
        assert!(find_named(&sharer.resources, "Sam Ito").is_some());
        assert_eq!(merge.added_to_pool, 0, "nothing goes to the pool on a refresh");
        assert_eq!(pool.resources.len(), before);
    }

    #[test]
    fn refresh_under_sharer_precedence_keeps_the_sharers_details() {
        let mut sharer = plan(&[("Ana Reyes", 40.0)]);
        let mut pool = plan(&[]);
        share(&mut sharer, "/s.aprj", &mut pool, "/p.aprj", false).unwrap();
        pool.resources[0].standard_rate = 120.0;
        refresh(&mut sharer, &pool).unwrap();
        assert_eq!(rate(&sharer, "Ana Reyes"), 40.0);
    }

    #[test]
    fn using_own_resources_again_keeps_every_resource_and_leaves_the_pool() {
        let mut sharer = booking_plan("Ana Reyes", 1.0, at(2026, 9, 1, 8), at(2026, 9, 1, 17));
        let mut pool = plan(&[("Sam Ito", 70.0)]);
        share(&mut sharer, "/s.aprj", &mut pool, "/p.aprj", true).unwrap();
        let held = sharer.resources.len();

        stop_sharing(&mut sharer, "/s.aprj", Some(&mut pool));
        assert!(sharer.pool.is_none());
        assert_eq!(sharer.resources.len(), held, "nothing the plan may book is taken away");
        assert!(pool.pool.is_none(), "a pool with no sharers is an ordinary plan again");
    }

    #[test]
    fn a_pool_cannot_share_another_pool_and_a_sharer_cannot_be_a_pool() {
        let mut first = plan(&[]);
        let mut pool = plan(&[]);
        share(&mut first, "/a.aprj", &mut pool, "/p.aprj", true).unwrap();

        let mut other = plan(&[]);
        assert_eq!(share(&mut pool, "/p.aprj", &mut other, "/o.aprj", true), Err(PoolError::SharerIsPool));
        let mut second = plan(&[]);
        assert!(matches!(
            share(&mut second, "/b.aprj", &mut first, "/a.aprj", true),
            Err(PoolError::PoolIsSharer { .. })
        ));
        assert_eq!(share(&mut second, "/b.aprj", &mut other, "/b.aprj", true), Err(PoolError::SameFile));
        assert_eq!(share(&mut second, "", &mut other, "/o.aprj", true), Err(PoolError::Unsaved));
    }

    #[test]
    fn update_and_refresh_need_a_pool() {
        let mut sharer = plan(&[]);
        let mut pool = plan(&[]);
        assert_eq!(update(&mut sharer, "/s.aprj", &mut pool), Err(PoolError::NotSharing));
        assert_eq!(refresh(&mut sharer, &pool), Err(PoolError::NotSharing));
    }

    #[test]
    fn the_pool_sees_an_overallocation_no_single_sharer_can() {
        // Each plan books Ana full time on the same day. Each is within her
        // maximum on its own; together she is booked twice over.
        let day = (at(2026, 9, 1, 8), at(2026, 9, 1, 17));
        let mut one = booking_plan("Ana Reyes", 1.0, day.0, day.1);
        let mut two = booking_plan("Ana Reyes", 1.0, day.0, day.1);
        let mut pool = plan(&[]);
        share(&mut one, "/one.aprj", &mut pool, "/p.aprj", true).unwrap();
        share(&mut two, "/two.aprj", &mut pool, "/p.aprj", true).unwrap();

        let found = overbooked(&pool);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].resource, "Ana Reyes");
        assert_eq!(found[0].units, 2.0);
        assert_eq!(found[0].plans, 2);
        assert_eq!(found[0].from, day.0);

        let elsewhere = booked_elsewhere(&pool, "ana reyes", "/one.aprj");
        assert_eq!(elsewhere.len(), 1);
        assert_eq!(elsewhere[0].0.path, "/two.aprj");
    }

    #[test]
    fn one_job_ending_as_the_next_begins_is_not_an_overallocation() {
        let mut one = booking_plan("Ana Reyes", 1.0, at(2026, 9, 1, 8), at(2026, 9, 1, 17));
        let mut two = booking_plan("Ana Reyes", 1.0, at(2026, 9, 1, 17), at(2026, 9, 2, 17));
        let mut pool = plan(&[]);
        share(&mut one, "/one.aprj", &mut pool, "/p.aprj", true).unwrap();
        share(&mut two, "/two.aprj", &mut pool, "/p.aprj", true).unwrap();
        assert!(overbooked(&pool).is_empty());
    }

    #[test]
    fn breaking_a_link_from_the_pool_drops_that_sharers_load() {
        let mut one = booking_plan("Ana Reyes", 1.0, at(2026, 9, 1, 8), at(2026, 9, 1, 17));
        let mut two = booking_plan("Ana Reyes", 1.0, at(2026, 9, 1, 8), at(2026, 9, 1, 17));
        let mut pool = plan(&[]);
        share(&mut one, "/one.aprj", &mut pool, "/p.aprj", true).unwrap();
        share(&mut two, "/two.aprj", &mut pool, "/p.aprj", true).unwrap();

        assert!(forget(&mut pool, "/two.aprj"));
        assert!(overbooked(&pool).is_empty());
        assert!(!forget(&mut pool, "/two.aprj"), "it is gone already");
    }

    #[test]
    fn a_link_saved_before_sharers_existed_still_reads() {
        let old = r#"{"path":"/p.aprj","pool_wins":true}"#;
        let link: PoolLink = serde_json::from_str(old).unwrap();
        assert!(!link.is_pool());
        assert!(link.sharers.is_empty());
    }
}

//! Mapping a Microsoft Project `.mpp` onto a plan.
//!
//! The file itself is read by `alterion-mpp-parser`, a separate crate that
//! knows the on-disk format and nothing about scheduling. This module is only
//! the translation: outline levels, link kinds, constraints and bookings into
//! the shapes the scheduler works with.

use std::collections::HashMap;
use std::path::Path;

use alterion_mpp_parser as mpp;

use chrono::NaiveTime;

use crate::calendar::WorkCalendar;
use crate::custom::{CustomKind, CustomValues, Slot};
use crate::model::{
    Assignment, Baseline, ConstraintType, Link, LinkType, Project, Resource, Task, TaskId,
};
use crate::mspdi::ImportError;
use crate::parity::{AccrueAt, Hyperlink, RateTable};

/// Read an `.mpp` and map it onto a plan.
pub fn open(path: &Path) -> Result<Project, ImportError> {
    // Touch the file first, so a missing or unreadable path reports as the
    // plain filesystem problem it is rather than as a parsing failure.
    alterion_fs::metadata(path)?;

    open_bytes(&alterion_fs::read(path)?, path)
}

/// Read an `.mpp` already in memory; `path` names the plan when the file
/// has no title.
pub fn open_bytes(bytes: &[u8], path: &Path) -> Result<Project, ImportError> {
    let plan = mpp::read_bytes(bytes).map_err(|e| ImportError::Mpp(e.to_string()))?;
    let extras = crate::mpp_extras::extract(bytes);
    Ok(assemble_with(plan, path, extras.as_ref()))
}

fn link_from(kind: mpp::LinkKind) -> LinkType {
    match kind {
        mpp::LinkKind::FinishToStart => LinkType::FS,
        mpp::LinkKind::StartToStart => LinkType::SS,
        mpp::LinkKind::FinishToFinish => LinkType::FF,
        mpp::LinkKind::StartToFinish => LinkType::SF,
    }
}

fn constraint_from(kind: mpp::Constraint) -> ConstraintType {
    match kind {
        mpp::Constraint::AsSoonAsPossible => ConstraintType::AsSoonAsPossible,
        mpp::Constraint::AsLateAsPossible => ConstraintType::AsLateAsPossible,
        mpp::Constraint::MustStartOn => ConstraintType::MustStartOn,
        mpp::Constraint::MustFinishOn => ConstraintType::MustFinishOn,
        mpp::Constraint::StartNoEarlierThan => ConstraintType::StartNoEarlierThan,
        mpp::Constraint::StartNoLaterThan => ConstraintType::StartNoLaterThan,
        mpp::Constraint::FinishNoEarlierThan => ConstraintType::FinishNoEarlierThan,
        mpp::Constraint::FinishNoLaterThan => ConstraintType::FinishNoLaterThan,
    }
}

fn accrual_from(accrual: mpp::Accrual) -> AccrueAt {
    match accrual {
        mpp::Accrual::Start => AccrueAt::Start,
        mpp::Accrual::End => AccrueAt::End,
        mpp::Accrual::Prorated => AccrueAt::Prorated,
    }
}

fn kind_from(kind: mpp::CustomKind) -> CustomKind {
    match kind {
        mpp::CustomKind::Text => CustomKind::Text,
        mpp::CustomKind::Number => CustomKind::Number,
        mpp::CustomKind::Flag => CustomKind::Flag,
        mpp::CustomKind::Date => CustomKind::Date,
        mpp::CustomKind::Duration => CustomKind::Duration,
        mpp::CustomKind::Cost => CustomKind::Cost,
        mpp::CustomKind::Start => CustomKind::Start,
        mpp::CustomKind::Finish => CustomKind::Finish,
    }
}

/// A spare field's value as this model keeps it: the text someone would have
/// typed into the cell, which is also how the MSPDI reader stores it.
fn custom_text(value: &mpp::CustomValue) -> String {
    match value {
        mpp::CustomValue::Text(text) => text.clone(),
        mpp::CustomValue::Number(number) | mpp::CustomValue::Cost(number) => format!("{number}"),
        mpp::CustomValue::Flag(on) => if *on { "Yes" } else { "No" }.into(),
        mpp::CustomValue::Duration(minutes) => crate::duration::format_duration(*minutes),
        mpp::CustomValue::Date(at) if at.time() == NaiveTime::MIN => at.format("%Y-%m-%d").to_string(),
        mpp::CustomValue::Date(at) => at.format("%Y-%m-%d %H:%M").to_string(),
    }
}

fn custom_values(values: &[(mpp::CustomField, mpp::CustomValue)]) -> CustomValues {
    values
        .iter()
        .map(|(field, value)| (Slot::new(kind_from(field.kind), field.number), custom_text(value)))
        .collect()
}

fn hyperlink_from(link: &mpp::Hyperlink) -> Hyperlink {
    Hyperlink {
        text: link.text.clone(),
        address: link.address.clone(),
        sub_address: link.sub_address.clone(),
    }
}

/// A baseline as this model keeps one. Project always saves both dates, so a
/// baseline without them is not one this model can hold.
fn baseline_from(saved: &mpp::Baseline) -> Option<Baseline> {
    Some(Baseline {
        start: saved.start?,
        finish: saved.finish?,
        duration_minutes: saved.duration_minutes.unwrap_or(0),
        work_minutes: saved.work_minutes.unwrap_or(0),
        cost: saved.cost.unwrap_or(0.0),
    })
}

#[cfg(test)]
fn assemble(plan: mpp::Plan, path: &Path) -> Project {
    assemble_with(plan, path, None)
}

/// Map the file's tables onto a plan, then put back what a plan saved here
/// carried in its extra stream (`mpp_extras`).
fn assemble_with(plan: mpp::Plan, path: &Path, extras: Option<&serde_json::Value>) -> Project {
    let start = plan.properties.start.unwrap_or_else(|| {
        chrono::NaiveDate::from_ymd_opt(2026, 1, 5)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap()
    });

    let mut project = Project::blank(start);
    project.name = plan
        .properties
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| {
            path.file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "Imported Project".into())
        });
    project.author = plan.properties.author.clone().unwrap_or_default();
    project.company = plan.properties.company.clone().unwrap_or_default();
    project.calendar = WorkCalendar::standard();

    let rows = plan.ordered_tasks();
    let mut uid_to_id: HashMap<u32, TaskId> = HashMap::new();

    for row in &rows {
        let id = project.allocate_task_id();
        uid_to_id.insert(row.uid, id);

        // A milestone with a duration is Project's Mark as Milestone: the
        // task keeps its length and is drawn as a milestone.
        let duration = row.duration_minutes.unwrap_or(0).max(0);

        let mut task = Task::new(id, row.name.clone().unwrap_or_default(), duration);
        task.marked_milestone = row.is_milestone && duration > 0;
        task.active = !row.is_inactive;
        task.hide_bar = row.hide_bar;
        task.rollup = row.is_rollup;
        task.fixed_cost = row.fixed_cost.unwrap_or(0.0);
        task.fixed_cost_accrual = row.fixed_cost_accrual.map(accrual_from).unwrap_or_default();
        task.actual_cost = row.actual_cost.unwrap_or(0.0);
        task.actual_work_minutes = row.actual_work_minutes.unwrap_or(0).max(0);
        task.actual_start = row.actual_start;
        task.actual_finish = row.actual_finish;
        task.created = row.created;
        task.contact = row.contact.clone().unwrap_or_default();
        task.hyperlink = row.hyperlink.as_ref().map(hyperlink_from);
        for (slot, saved) in task.baselines.iter_mut().zip(&row.baselines) {
            *slot = saved.as_ref().and_then(baseline_from);
        }
        task.custom = custom_values(&row.custom);
        // The file counts the outline from one; this model counts from zero.
        task.outline_level = row
            .outline_level
            .unwrap_or(1)
            .saturating_sub(1)
            .min(u16::MAX as u32) as u16;
        task.percent_complete = row.percent_complete.unwrap_or(0).min(100);
        task.notes = row.notes.clone().unwrap_or_default();
        task.constraint = row
            .constraint
            .map(constraint_from)
            .unwrap_or(ConstraintType::AsSoonAsPossible);
        task.constraint_date = if task.constraint.needs_date() {
            row.constraint_date
        } else {
            None
        };
        task.deadline = row.deadline;
        project.tasks.push(task);
    }

    // Links second, so every identifier already has a task to point at.
    for row in &rows {
        let Some(&successor) = uid_to_id.get(&row.uid) else {
            continue;
        };
        for relation in &row.predecessors {
            let Some(&predecessor) = uid_to_id.get(&relation.uid) else {
                continue;
            };
            project.add_link(Link {
                predecessor,
                successor,
                kind: link_from(relation.kind),
                lag_minutes: relation.lag_minutes,
                ..Default::default()
            });
        }
    }

    let mut resource_ids: HashMap<u32, u32> = HashMap::new();
    for row in &plan.resources {
        let Some(name) = row.name.as_ref().filter(|n| !n.trim().is_empty()) else {
            continue;
        };
        let id = project.allocate_resource_id();
        resource_ids.insert(row.uid, id);
        let mut resource = Resource::new(id, name.clone());
        if let Some(initials) = row.initials.as_ref().filter(|i| !i.trim().is_empty()) {
            resource.initials = initials.clone();
        }
        resource.group = row.group.clone().unwrap_or_default();
        resource.standard_rate = row.standard_rate.unwrap_or(0.0);
        resource.overtime_rate = row.overtime_rate.unwrap_or(0.0);
        resource.cost_per_use = row.cost_per_use.unwrap_or(0.0);
        resource.accrue_at = row.accrue_at.map(accrual_from).unwrap_or_default();
        resource.material_label = row.material_label.clone().unwrap_or_default();
        resource.generic = row.is_generic;
        resource.hyperlink = row.hyperlink.as_ref().map(hyperlink_from);
        resource.custom = custom_values(&row.custom);
        project.resources.push(resource);
    }

    for booking in &plan.bookings {
        let (Some(&task_id), Some(&resource_id)) = (
            uid_to_id.get(&booking.task_uid),
            resource_ids.get(&booking.resource_uid),
        ) else {
            continue;
        };
        let units = booking.units.filter(|u| *u > 0.0).unwrap_or(1.0);
        if let Some(task) = project.task_mut(task_id)
            && task.assignments.iter().all(|a| a.resource != resource_id)
        {
            // Work is kept only where it says something the duration and
            // units do not: `None` already means exactly that product, and
            // pinning a number that merely repeats it would stop the work
            // following a later change of duration.
            let derived = (task.duration_minutes as f64 * units).round() as i64;
            let work_minutes = booking.work_minutes.filter(|work| (work - derived).abs() > 1);
            task.assignments.push(Assignment {
                resource: resource_id,
                units,
                work_minutes,
                actual_work_minutes: booking.actual_work_minutes.unwrap_or(0).max(0),
                actual_cost: booking.actual_cost.unwrap_or(0.0),
                rate_table: booking
                    .rate_table
                    .and_then(|index| RateTable::ALL.get(index as usize).copied())
                    .unwrap_or_default(),
                ..Default::default()
            });
            if let Some(notes) = booking.notes.as_ref().filter(|n| !n.trim().is_empty()) {
                task.assignment_notes.insert(resource_id, notes.clone());
            }
        }
    }

    project.start_date = project.calendar.next_working_instant(project.start_date);
    if let Some(extras) = extras {
        crate::mpp_extras::apply(&mut project, extras, &uid_to_id, &resource_ids);
    }
    project
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_not_a_project_is_refused() {
        let dir = std::env::temp_dir().join("aop-mpp-test");
        alterion_fs::create_dir_all(&dir).unwrap();
        let path = dir.join("not-a-plan.mpp");
        alterion_fs::write(&path, b"this is plainly not a compound document").unwrap();

        let error = open(&path).unwrap_err();
        assert!(
            error.to_string().contains("Microsoft Project"),
            "the message should say what is wrong: {error}"
        );
        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn a_missing_file_reports_as_a_file_problem() {
        let error = open(Path::new("/nonexistent/plan.mpp")).unwrap_err();
        assert!(matches!(error, ImportError::Io(_)));
    }

    #[test]
    fn every_link_kind_and_constraint_has_a_home() {
        assert_eq!(link_from(mpp::LinkKind::FinishToStart), LinkType::FS);
        assert_eq!(link_from(mpp::LinkKind::StartToStart), LinkType::SS);
        assert_eq!(link_from(mpp::LinkKind::FinishToFinish), LinkType::FF);
        assert_eq!(link_from(mpp::LinkKind::StartToFinish), LinkType::SF);

        assert_eq!(
            constraint_from(mpp::Constraint::StartNoEarlierThan),
            ConstraintType::StartNoEarlierThan
        );
        assert_eq!(
            constraint_from(mpp::Constraint::MustFinishOn),
            ConstraintType::MustFinishOn
        );
    }

    #[test]
    fn an_empty_plan_still_produces_a_usable_project() {
        let plan = mpp::Plan::default();
        let project = assemble(plan, Path::new("/tmp/Refit.mpp"));
        // With no title in the file, the file's own name is used.
        assert_eq!(project.name, "Refit");
        assert!(project.tasks.is_empty());
    }

    #[test]
    fn the_outline_is_rebased_from_one_to_zero() {
        let plan = mpp::Plan {
            tasks: vec![
                mpp::Task {
                    uid: 1,
                    id: Some(1),
                    name: Some("Phase".into()),
                    outline_level: Some(1),
                    ..Default::default()
                },
                mpp::Task {
                    uid: 2,
                    id: Some(2),
                    name: Some("Child".into()),
                    outline_level: Some(2),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let project = assemble(plan, Path::new("/tmp/x.mpp"));
        assert_eq!(project.tasks[0].outline_level, 0);
        assert_eq!(project.tasks[1].outline_level, 1);
    }
}

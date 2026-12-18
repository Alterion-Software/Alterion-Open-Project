//! Saving a plan as a Microsoft Project `.mpp`.
//!
//! The file itself is written by `alterion-mpp-parser`, which knows the
//! on-disk format and nothing about scheduling. This module is the reverse of
//! `mpp`: it maps the plan onto the crate's model. Work, costs, rates,
//! baselines and the spare fields' values go into the file; what the crate
//! does not carry (hyperlinks, the names and lookup lists of spare fields,
//! formatting, views) goes into a stream of its own (`mpp_extras`), which
//! Project ignores and this application reads back.

use std::path::Path;

use alterion_mpp_parser as mpp;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime, Timelike};

use crate::calendar::{CalendarException, DayShifts, WorkCalendar};
use crate::custom::{CustomKind, CustomValues};
use crate::model::{Baseline, ConstraintType, LagFormat, LinkType, Project, Task, TaskMode};
use crate::parity::AccrueAt;

/// Write a plan to `path` as an `.mpp`.
///
/// The path is used exactly as given. A template (`.mpt`) is the same
/// compound file as a plan, so saving one is this call with that extension.
pub fn save(project: &Project, path: &Path) -> Result<(), mpp::MppError> {
    alterion_fs::write(path, to_bytes(project)?).map_err(mpp::MppError::from)
}

/// The `.mpp` as bytes: Project's tables, plus the stream of views,
/// formatting, field definitions and hyperlinks (`mpp_extras`) that Project
/// skips and this application reads back.
pub fn to_bytes(project: &Project) -> Result<Vec<u8>, mpp::MppError> {
    let bytes = mpp::to_bytes(&plan(project))?;
    let extras = crate::mpp_extras::extras(project, uid);
    crate::mpp_extras::embed(bytes, &extras).map_err(mpp::MppError::from)
}

fn accrual(accrue: AccrueAt) -> mpp::Accrual {
    match accrue {
        AccrueAt::Start => mpp::Accrual::Start,
        AccrueAt::End => mpp::Accrual::End,
        AccrueAt::Prorated => mpp::Accrual::Prorated,
    }
}

fn kind(kind: CustomKind) -> mpp::CustomKind {
    match kind {
        CustomKind::Text => mpp::CustomKind::Text,
        CustomKind::Number => mpp::CustomKind::Number,
        CustomKind::Flag => mpp::CustomKind::Flag,
        CustomKind::Date => mpp::CustomKind::Date,
        CustomKind::Duration => mpp::CustomKind::Duration,
        CustomKind::Cost => mpp::CustomKind::Cost,
        CustomKind::Start => mpp::CustomKind::Start,
        CustomKind::Finish => mpp::CustomKind::Finish,
    }
}

/// A spare field's text as the value the file holds. Text that does not read
/// as the field's own type is left out rather than guessed at: a number
/// field holding "n/a" has no number to write.
fn custom_value(of: CustomKind, text: &str) -> Option<mpp::CustomValue> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let number = || {
        text.chars()
            .filter(|c| c.is_ascii_digit() || matches!(c, '.' | '-'))
            .collect::<String>()
            .parse::<f64>()
            .ok()
    };
    Some(match of {
        CustomKind::Text => mpp::CustomValue::Text(text.to_string()),
        CustomKind::Number => mpp::CustomValue::Number(number()?),
        CustomKind::Cost => mpp::CustomValue::Cost(number()?),
        CustomKind::Flag => match text.to_ascii_lowercase().as_str() {
            "yes" | "true" | "1" => mpp::CustomValue::Flag(true),
            "no" | "false" | "0" => mpp::CustomValue::Flag(false),
            _ => return None,
        },
        CustomKind::Duration => {
            mpp::CustomValue::Duration(crate::duration::parse_duration(text)?.0)
        }
        CustomKind::Date | CustomKind::Start | CustomKind::Finish => {
            mpp::CustomValue::Date(custom_date(text)?)
        }
    })
}

/// A date typed into a spare field, with or without a time.
fn custom_date(text: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M")
        .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S"))
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .ok()
                .map(|d| d.and_time(NaiveTime::MIN))
        })
}

fn custom(values: &CustomValues) -> Vec<(mpp::CustomField, mpp::CustomValue)> {
    values
        .iter()
        .filter_map(|(slot, text)| {
            let field = mpp::CustomField { kind: kind(slot.kind), number: slot.number };
            Some((field, custom_value(slot.kind, text)?))
        })
        .collect()
}

fn baseline(saved: &Baseline) -> mpp::Baseline {
    mpp::Baseline {
        start: Some(saved.start),
        finish: Some(saved.finish),
        duration_minutes: Some(saved.duration_minutes),
        work_minutes: Some(saved.work_minutes),
        cost: Some(saved.cost),
    }
}

/// Project reserves identifier zero for its own rows, so every identifier
/// from the plan is moved up by one.
fn uid(id: u32) -> u32 {
    id + 1
}

fn link_kind(kind: LinkType) -> mpp::LinkKind {
    match kind {
        LinkType::FS => mpp::LinkKind::FinishToStart,
        LinkType::SS => mpp::LinkKind::StartToStart,
        LinkType::FF => mpp::LinkKind::FinishToFinish,
        LinkType::SF => mpp::LinkKind::StartToFinish,
    }
}

fn constraint(kind: ConstraintType) -> mpp::Constraint {
    match kind {
        ConstraintType::AsSoonAsPossible => mpp::Constraint::AsSoonAsPossible,
        ConstraintType::AsLateAsPossible => mpp::Constraint::AsLateAsPossible,
        ConstraintType::MustStartOn => mpp::Constraint::MustStartOn,
        ConstraintType::MustFinishOn => mpp::Constraint::MustFinishOn,
        ConstraintType::StartNoEarlierThan => mpp::Constraint::StartNoEarlierThan,
        ConstraintType::StartNoLaterThan => mpp::Constraint::StartNoLaterThan,
        ConstraintType::FinishNoEarlierThan => mpp::Constraint::FinishNoEarlierThan,
        ConstraintType::FinishNoLaterThan => mpp::Constraint::FinishNoLaterThan,
    }
}

fn text(value: &str) -> Option<String> {
    (!value.trim().is_empty()).then(|| value.to_string())
}

fn minutes(time: chrono::NaiveTime) -> u32 {
    time.hour() * 60 + time.minute()
}

fn shifts(day: &DayShifts) -> Vec<mpp::Shift> {
    day.shifts
        .iter()
        .map(|s| mpp::Shift {
            start_minutes: minutes(s.start),
            end_minutes: minutes(s.end),
        })
        .collect()
}

fn day(shifts_of_day: &DayShifts) -> mpp::CalendarDay {
    if shifts_of_day.is_working() {
        mpp::CalendarDay::Working(shifts(shifts_of_day))
    } else {
        mpp::CalendarDay::NonWorking
    }
}

fn exception(e: &CalendarException) -> mpp::CalendarException {
    mpp::CalendarException {
        name: text(&e.name),
        from: e.from,
        to: e.to,
        shifts: shifts(&e.shifts),
    }
}

/// A base calendar. The plan's week runs from Monday and Project's from
/// Sunday, so the days are rotated.
fn base_calendar(uid: u32, calendar: &WorkCalendar) -> mpp::Calendar {
    let mut days: [mpp::CalendarDay; 7] = Default::default();
    for (monday_first, shifts_of_day) in calendar.week.iter().take(7).enumerate() {
        days[(monday_first + 1) % 7] = day(shifts_of_day);
    }
    mpp::Calendar {
        uid,
        name: text(&calendar.name),
        days,
        exceptions: calendar.exceptions.iter().map(exception).collect(),
        ..Default::default()
    }
}

/// Whether the next row is indented under this one.
fn is_summary(tasks: &[Task], index: usize) -> bool {
    tasks
        .get(index + 1)
        .is_some_and(|next| next.outline_level > tasks[index].outline_level)
}

/// Map a plan onto the `.mpp` model.
pub fn plan(project: &Project) -> mpp::Plan {
    let mut calendars = vec![base_calendar(1, &project.calendar)];
    for library in &project.calendars {
        let next = calendars.len() as u32 + 1;
        calendars.push(base_calendar(next, library));
    }
    let base_uid_named = |calendars: &[mpp::Calendar], name: &str| {
        calendars
            .iter()
            .find(|c| c.base_uid.is_none() && c.name.as_deref() == Some(name))
            .map(|c| c.uid)
            .unwrap_or(1)
    };

    let mut resources = Vec::new();
    for resource in &project.resources {
        // A resource gets a calendar of its own only when it differs from
        // the project's: another base calendar, or leave of its own.
        let calendar_uid = (!resource.base_calendar.is_empty()
            || !resource.calendar_exceptions.is_empty())
        .then(|| {
            let calendar_uid = calendars.len() as u32 + 1;
            calendars.push(mpp::Calendar {
                uid: calendar_uid,
                name: text(&resource.name),
                base_uid: Some(base_uid_named(&calendars, &resource.base_calendar)),
                resource_uid: Some(uid(resource.id)),
                exceptions: resource.calendar_exceptions.iter().map(exception).collect(),
                ..Default::default()
            });
            calendar_uid
        });
        resources.push(mpp::Resource {
            uid: uid(resource.id),
            name: text(&resource.name),
            initials: text(&resource.initials),
            group: text(&resource.group),
            standard_rate: Some(resource.standard_rate),
            max_units: Some(resource.max_units),
            calendar_uid,
            overtime_rate: Some(resource.overtime_rate),
            cost_per_use: Some(resource.cost_per_use),
            accrue_at: Some(accrual(resource.accrue_at)),
            material_label: text(&resource.material_label),
            is_generic: resource.generic,
            custom: custom(&resource.custom),
            // Totals Project works out for itself on opening; this model
            // keeps them per task, not per resource.
            ..Default::default()
        });
    }

    let tasks = project
        .tasks
        .iter()
        .enumerate()
        .map(|(index, task)| {
            let summary = is_summary(&project.tasks, index);
            let predecessors = project
                .links
                .iter()
                .filter(|l| l.successor == task.id)
                .map(|l| mpp::Predecessor {
                    uid: uid(l.predecessor),
                    kind: link_kind(l.kind),
                    lag_minutes: lag_minutes(project, l.predecessor, l.lag_minutes, l.lag_format),
                })
                .collect();
            mpp::Task {
                uid: uid(task.id),
                id: Some(index as u32 + 1),
                name: Some(task.name.clone()),
                notes: text(&task.notes),
                outline_level: Some(task.outline_level as u32 + 1),
                is_summary: summary,
                is_milestone: task.marked_milestone || (!summary && task.duration_minutes == 0),
                start: Some(task.scheduled.start),
                finish: Some(task.scheduled.finish),
                duration_minutes: Some(task.duration_minutes),
                percent_complete: Some(task.percent_complete),
                constraint: Some(constraint(task.constraint)),
                constraint_date: task.constraint_date.filter(|_| task.constraint.needs_date()),
                deadline: task.deadline,
                predecessors,
                is_manual: task.mode == TaskMode::Manual,
                is_inactive: !task.active,
                hide_bar: task.hide_bar,
                is_rollup: task.rollup,
                work_minutes: Some(task.scheduled.work_minutes),
                actual_work_minutes: Some(task.actual_work_minutes),
                cost: Some(task.scheduled.cost),
                actual_cost: Some(task.actual_cost),
                fixed_cost: Some(task.fixed_cost),
                fixed_cost_accrual: Some(accrual(task.fixed_cost_accrual)),
                actual_start: task.actual_start,
                actual_finish: task.actual_finish,
                created: task.created,
                contact: text(&task.contact),
                baselines: std::array::from_fn(|slot| task.baselines[slot].as_ref().map(baseline)),
                custom: custom(&task.custom),
                ..Default::default()
            }
        })
        .collect();

    let bookings = project
        .tasks
        .iter()
        .flat_map(|task| {
            task.assignments.iter().map(|a| mpp::Booking {
                task_uid: uid(task.id),
                resource_uid: uid(a.resource),
                units: Some(a.units),
                work_minutes: a.work_minutes,
                actual_work_minutes: Some(a.actual_work_minutes),
                actual_cost: Some(a.actual_cost),
                rate_table: Some(a.rate_table.index() as u16),
                notes: task.assignment_notes.get(&a.resource).and_then(|n| text(n)),
                // Project works an assignment's cost out from its work and
                // rates on opening; this model does not keep one.
                cost: None,
            })
        })
        .collect();

    mpp::Plan {
        properties: mpp::Properties {
            title: text(&project.name),
            author: text(&project.author),
            company: text(&project.company),
            start: Some(project.start_date),
            finish: Some(project.finish_date),
            minutes_per_day: Some(crate::MINUTES_PER_DAY),
            minutes_per_week: Some(crate::MINUTES_PER_WEEK),
            calendar_name: text(&project.calendar.name),
        },
        tasks,
        resources,
        bookings,
        calendars,
        ..Default::default()
    }
}

/// A link's lag in working minutes, which is all the file holds.
///
/// An elapsed lag is written as the same number of minutes, which Project
/// will read as working time. A percentage is turned into minutes of the
/// predecessor's duration.
fn lag_minutes(project: &Project, predecessor: u32, lag: i64, format: LagFormat) -> i64 {
    match format {
        LagFormat::Working | LagFormat::Elapsed => lag,
        LagFormat::PercentOfPredecessor => {
            let duration = project
                .tasks
                .iter()
                .find(|t| t.id == predecessor)
                .map(|t| t.duration_minutes)
                .unwrap_or(0);
            duration * lag / 100
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Assignment, Link, Resource};
    use crate::calendar::Shift;

    fn at(y: i32, m: u32, d: u32, h: u32) -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, 0, 0)
            .unwrap()
    }

    fn sample() -> Project {
        let mut project = Project::blank(at(2026, 3, 2, 8));
        project.name = "Harbour wall".into();
        project.author = "Planner".into();
        project.company = "Example Works".into();

        let lead = project.allocate_resource_id();
        let mut person = Resource::new(lead, "Site Lead");
        person.group = "Crew".into();
        project.resources.push(person);
        let diver = project.allocate_resource_id();
        let mut person = Resource::new(diver, "Diver");
        person.calendar_exceptions.push(CalendarException {
            name: "Leave".into(),
            from: chrono::NaiveDate::from_ymd_opt(2026, 3, 9).unwrap(),
            to: chrono::NaiveDate::from_ymd_opt(2026, 3, 13).unwrap(),
            shifts: DayShifts::nonworking(),
            recurrence: None,
        });
        project.resources.push(person);

        project.calendar.exceptions.push(CalendarException {
            name: "Holiday".into(),
            from: chrono::NaiveDate::from_ymd_opt(2026, 4, 3).unwrap(),
            to: chrono::NaiveDate::from_ymd_opt(2026, 4, 3).unwrap(),
            shifts: DayShifts::nonworking(),
            recurrence: None,
        });
        project.calendar.week[5] = DayShifts {
            shifts: vec![Shift::new(8, 0, 12, 0)],
        };

        let phase = project.allocate_task_id();
        project.tasks.push(Task::new(phase, "Survey", 0));

        let dive = project.allocate_task_id();
        let mut task = Task::new(dive, "Dive survey", 5 * 480);
        task.outline_level = 1;
        task.percent_complete = 60;
        task.notes = "Tide tables first.\nTwo divers {always}.".into();
        task.constraint = ConstraintType::StartNoEarlierThan;
        task.constraint_date = Some(at(2026, 3, 3, 8));
        task.assignments.push(Assignment {
            resource: diver,
            units: 0.5,
            ..Default::default()
        });
        task.assignments.push(Assignment {
            resource: lead,
            units: 1.0,
            ..Default::default()
        });
        project.tasks.push(task);

        let sign_off = project.allocate_task_id();
        let mut task = Task::new(sign_off, "Sign-off", 0);
        task.outline_level = 1;
        task.deadline = Some(at(2026, 3, 20, 17));
        project.tasks.push(task);

        let build = project.allocate_task_id();
        let mut task = Task::new(build, "Rebuild", 20 * 480);
        task.mode = TaskMode::Manual;
        project.tasks.push(task);

        project.add_link(Link::finish_to_start(dive, sign_off));
        project.add_link(Link {
            predecessor: sign_off,
            successor: build,
            kind: LinkType::SS,
            lag_minutes: 960,
            ..Default::default()
        });
        project.add_link(Link {
            predecessor: dive,
            successor: build,
            kind: LinkType::FF,
            lag_minutes: -480,
            ..Default::default()
        });
        project
    }

    #[test]
    fn a_plan_survives_a_trip_through_an_mpp() {
        let mut original = sample();
        crate::schedule(&mut original).expect("the sample schedules");

        let dir = std::env::temp_dir().join("aop-mpp-write-test");
        alterion_fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Harbour.mpp");
        save(&original, &path).expect("the plan saves");
        let read = crate::mpp::open(&path).expect("the saved file opens");
        let _ = alterion_fs::remove_file(&path);

        assert_eq!(read.name, original.name);
        assert_eq!(read.author, original.author);
        assert_eq!(read.company, original.company);
        assert_eq!(read.start_date, original.start_date);

        assert_eq!(read.tasks.len(), original.tasks.len());
        for (want, got) in original.tasks.iter().zip(&read.tasks) {
            assert_eq!(got.name, want.name);
            assert_eq!(got.outline_level, want.outline_level, "{}", want.name);
            assert_eq!(got.duration_minutes, want.duration_minutes, "{}", want.name);
            assert_eq!(got.percent_complete, want.percent_complete, "{}", want.name);
            assert_eq!(got.notes, want.notes, "{}", want.name);
            assert_eq!(got.constraint, want.constraint, "{}", want.name);
            assert_eq!(got.constraint_date, want.constraint_date, "{}", want.name);
            assert_eq!(got.deadline, want.deadline, "{}", want.name);
        }

        let name_of = |project: &Project, id: u32| {
            project.tasks.iter().find(|t| t.id == id).map(|t| t.name.clone())
        };
        let links = |project: &Project| {
            let mut all: Vec<_> = project
                .links
                .iter()
                .map(|l| {
                    (
                        name_of(project, l.predecessor),
                        name_of(project, l.successor),
                        l.kind,
                        l.lag_minutes,
                    )
                })
                .collect();
            all.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
            all
        };
        assert_eq!(links(&read), links(&original));

        assert_eq!(read.resources.len(), original.resources.len());
        for (want, got) in original.resources.iter().zip(&read.resources) {
            assert_eq!(got.name, want.name);
            assert_eq!(got.initials, want.initials);
            assert_eq!(got.group, want.group);
        }
        let bookings = |project: &Project| {
            let mut all: Vec<(String, String, String)> = project
                .tasks
                .iter()
                .flat_map(|t| {
                    t.assignments.iter().map(|a| {
                        let who = project
                            .resources
                            .iter()
                            .find(|r| r.id == a.resource)
                            .map(|r| r.name.clone())
                            .unwrap_or_default();
                        (t.name.clone(), who, format!("{:.2}", a.units))
                    })
                })
                .collect();
            all.sort();
            all
        };
        assert_eq!(bookings(&read), bookings(&original));
    }

    #[test]
    fn costs_baselines_and_spare_fields_survive_a_trip_through_an_mpp() {
        use crate::custom::Slot;
        use crate::parity::RateTable;

        let mut original = sample();
        let dive = 1;
        {
            let task = &mut original.tasks[dive];
            task.fixed_cost = 250.0;
            task.fixed_cost_accrual = AccrueAt::End;
            task.actual_cost = 640.0;
            task.actual_work_minutes = 600;
            task.actual_start = Some(at(2026, 3, 3, 8));
            task.created = Some(at(2026, 2, 20, 9));
            task.contact = "Harbour master".into();
            task.hide_bar = true;
            task.rollup = true;
            task.baselines[0] = Some(Baseline {
                start: at(2026, 3, 3, 8),
                finish: at(2026, 3, 9, 17),
                duration_minutes: 5 * 480,
                work_minutes: 60 * 60,
                cost: 2_400.5,
            });
            task.baselines[3] = Some(Baseline {
                start: at(2026, 3, 10, 8),
                finish: at(2026, 3, 16, 17),
                duration_minutes: 5 * 480,
                work_minutes: 0,
                cost: 0.0,
            });
            for (slot, value) in [
                (Slot::new(CustomKind::Text, 3), "Civil"),
                (Slot::new(CustomKind::Text, 30), "Last slot"),
                (Slot::new(CustomKind::Number, 7), "42.5"),
                (Slot::new(CustomKind::Flag, 10), "Yes"),
                (Slot::new(CustomKind::Cost, 2), "1250.75"),
                (Slot::new(CustomKind::Duration, 4), "3 days"),
                (Slot::new(CustomKind::Date, 1), "2026-10-01"),
                (Slot::new(CustomKind::Finish, 7), "2026-03-20 17:00"),
            ] {
                task.custom.insert(slot, value.into());
            }
            task.assignments[0].rate_table = RateTable::C;
            task.assignments[0].actual_cost = 125.0;
            task.assignments[0].work_minutes = Some(17 * 60);
            let diver = task.assignments[0].resource;
            task.assignment_notes.insert(diver, "Bring the spare regulator.".into());
        }
        // A task marked as a milestone keeps its length.
        original.tasks[3].marked_milestone = true;
        original.tasks[3].active = false;
        {
            let person = &mut original.resources[0];
            person.standard_rate = 65.5;
            person.overtime_rate = 90.0;
            person.cost_per_use = 120.0;
            person.accrue_at = AccrueAt::Start;
            person.material_label = "dives".into();
            person.generic = true;
            person.custom.insert(Slot::new(CustomKind::Number, 20), "7".into());
        }
        crate::schedule(&mut original).expect("the sample schedules");

        let dir = std::env::temp_dir().join("aop-mpp-write-costs");
        alterion_fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Harbour.mpp");
        save(&original, &path).expect("the plan saves");
        let read = crate::mpp::open(&path).expect("the saved file opens");
        let _ = alterion_fs::remove_file(&path);

        let (want, got) = (&original.tasks[dive], &read.tasks[dive]);
        assert_eq!(got.fixed_cost, want.fixed_cost);
        assert_eq!(got.fixed_cost_accrual, want.fixed_cost_accrual);
        assert_eq!(got.actual_cost, want.actual_cost);
        assert_eq!(got.actual_work_minutes, want.actual_work_minutes);
        assert_eq!(got.actual_start, want.actual_start);
        assert_eq!(got.created, want.created);
        assert_eq!(got.contact, want.contact);
        assert!(got.hide_bar && got.rollup);
        assert_eq!(got.baselines, want.baselines);
        assert_eq!(got.custom, want.custom);
        assert_eq!(got.assignments[0].rate_table, RateTable::C);
        assert_eq!(got.assignments[0].actual_cost, 125.0);
        assert_eq!(got.assignments[0].work_minutes, Some(17 * 60));
        assert_eq!(got.assignment_notes, want.assignment_notes);

        let rebuild = &read.tasks[3];
        assert!(rebuild.marked_milestone);
        assert_eq!(rebuild.duration_minutes, original.tasks[3].duration_minutes);
        assert!(!rebuild.active);
        assert!(read.tasks[0].active);

        let (want, got) = (&original.resources[0], &read.resources[0]);
        assert_eq!(got.standard_rate, want.standard_rate);
        assert_eq!(got.overtime_rate, want.overtime_rate);
        assert_eq!(got.cost_per_use, want.cost_per_use);
        assert_eq!(got.accrue_at, want.accrue_at);
        assert_eq!(got.material_label, want.material_label);
        assert!(got.generic);
        assert_eq!(got.custom, want.custom);
    }

    #[test]
    fn a_template_path_is_written_as_given() {
        // A template is the same compound file under its own extension; the
        // writer must not rename it to .mpp.
        let dir = std::env::temp_dir().join("aop-mpp-write-template");
        alterion_fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Harbour.mpt");
        let _ = alterion_fs::remove_file(&path);
        save(&sample(), &path).expect("the template saves");
        assert!(path.exists());
        assert!(!path.with_extension("mpp").exists());
        assert_eq!(crate::mpp::open(&path).expect("it opens").tasks.len(), sample().tasks.len());
        let _ = alterion_fs::remove_file(&path);
    }

    #[test]
    fn spare_field_text_that_is_not_its_type_is_left_out() {
        assert!(custom_value(CustomKind::Number, "n/a").is_none());
        assert!(custom_value(CustomKind::Flag, "maybe").is_none());
        assert!(custom_value(CustomKind::Date, "next week").is_none());
        assert!(custom_value(CustomKind::Text, "  ").is_none());
        assert_eq!(custom_value(CustomKind::Flag, "No"), Some(mpp::CustomValue::Flag(false)));
        assert_eq!(custom_value(CustomKind::Cost, "$1,250.50"), Some(mpp::CustomValue::Cost(1250.5)));
    }

    #[test]
    fn calendars_and_scheduling_reach_the_file() {
        let mut original = sample();
        crate::schedule(&mut original).expect("the sample schedules");
        let written = plan(&original);
        let read = mpp::read_bytes(&mpp::to_bytes(&written).expect("writes")).expect("reads");

        // The project calendar, rotated to Project's Sunday first week.
        let standard = &read.calendars[0];
        assert_eq!(standard.name.as_deref(), Some("Standard"));
        assert_eq!(standard.days[0], mpp::CalendarDay::NonWorking);
        assert_eq!(
            standard.days[1],
            mpp::CalendarDay::Working(vec![
                mpp::Shift { start_minutes: 480, end_minutes: 720 },
                mpp::Shift { start_minutes: 780, end_minutes: 1020 },
            ])
        );
        assert_eq!(
            standard.days[6],
            mpp::CalendarDay::Working(vec![mpp::Shift { start_minutes: 480, end_minutes: 720 }])
        );
        assert_eq!(standard.exceptions[0].name.as_deref(), Some("Holiday"));
        assert_eq!(read.calendars, written.calendars);

        // The diver's leave is a resource calendar on top of the project's.
        let diver = read.resources.iter().find(|r| r.name.as_deref() == Some("Diver")).unwrap();
        let own = read.calendars.iter().find(|c| Some(c.uid) == diver.calendar_uid).unwrap();
        assert_eq!(own.base_uid, Some(1));
        assert_eq!(own.exceptions[0].name.as_deref(), Some("Leave"));

        let rows = read.ordered_tasks();
        assert!(rows[0].is_summary, "the phase is a summary");
        assert!(rows[2].is_milestone, "the zero length task is a milestone");
        assert!(rows[3].is_manual, "the manual task keeps its mode");
        assert!(!rows[1].is_manual);
        for (row, task) in rows.iter().zip(&original.tasks) {
            assert_eq!(row.start, Some(task.scheduled.start), "{}", task.name);
            assert_eq!(row.finish, Some(task.scheduled.finish), "{}", task.name);
        }
    }
}

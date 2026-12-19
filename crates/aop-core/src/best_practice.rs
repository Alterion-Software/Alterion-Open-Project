//! Best Practice Analyzer: the checks Microsoft's add-in of that name runs
//! over a plan, each a rule of good scheduling practice with the rows that
//! break it.
//!
//! Every rule is advice, not an error: a plan can break any of them on
//! purpose. So each finding names the row and says what is wrong in the
//! plan's terms, and the window lets the planner go to it.

use crate::model::{ConstraintType, Project, TaskMode};

/// How much a rule matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The schedule is wrong or cannot be met as it stands.
    High,
    /// The schedule will not respond to change as it should.
    Medium,
    /// Worth a look.
    Low,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::High => "High",
            Severity::Medium => "Medium",
            Severity::Low => "Low",
        }
    }
}

/// One rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    NegativeSlack,
    SummaryHasResources,
    SummaryHasLinks,
    NoPredecessor,
    NoSuccessor,
    HardConstraint,
    ManuallyScheduled,
    NegativeLag,
    LongDuration,
    NoResources,
    OverallocatedResource,
    NoBaseline,
}

impl Rule {
    pub const ALL: [Rule; 12] = [
        Rule::NegativeSlack,
        Rule::SummaryHasResources,
        Rule::SummaryHasLinks,
        Rule::NoPredecessor,
        Rule::NoSuccessor,
        Rule::HardConstraint,
        Rule::ManuallyScheduled,
        Rule::NegativeLag,
        Rule::LongDuration,
        Rule::NoResources,
        Rule::OverallocatedResource,
        Rule::NoBaseline,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Rule::NegativeSlack => "Tasks with negative slack",
            Rule::SummaryHasResources => "Summary tasks with resources",
            Rule::SummaryHasLinks => "Summary tasks with links",
            Rule::NoPredecessor => "Tasks with no predecessor",
            Rule::NoSuccessor => "Tasks with no successor",
            Rule::HardConstraint => "Tasks with date constraints",
            Rule::ManuallyScheduled => "Manually scheduled tasks",
            Rule::NegativeLag => "Links with a lead (negative lag)",
            Rule::LongDuration => "Tasks longer than two months",
            Rule::NoResources => "Tasks with no resources",
            Rule::OverallocatedResource => "Overallocated resources",
            Rule::NoBaseline => "No baseline on a plan in progress",
        }
    }

    /// Why the rule exists, in a sentence.
    pub fn why(self) -> &'static str {
        match self {
            Rule::NegativeSlack => "A constraint or deadline cannot be met: the schedule as it stands is late.",
            Rule::SummaryHasResources => {
                "Work on a summary is counted again on top of its subtasks; assign resources to the subtasks."
            }
            Rule::SummaryHasLinks => "Link the subtasks that depend on each other, not the summaries over them.",
            Rule::NoPredecessor => "A task with nothing driving its start does not move when the plan changes.",
            Rule::NoSuccessor => "A task nothing depends on can slip without the finish date showing it.",
            Rule::HardConstraint => "A fixed date stops the task responding to its links.",
            Rule::ManuallyScheduled => "A manually scheduled task keeps its dates whatever its links say.",
            Rule::NegativeLag => "A lead overlaps tasks on a promise; it is hard to track and easy to forget.",
            Rule::LongDuration => "A task too long to track: break it into pieces that report progress.",
            Rule::NoResources => "Nobody is down to do it, so its cost and workload are missing.",
            Rule::OverallocatedResource => "Somebody is booked for more than they have; the dates will not hold.",
            Rule::NoBaseline => "Progress is being recorded with nothing to compare it against.",
        }
    }

    pub fn severity(self) -> Severity {
        match self {
            Rule::NegativeSlack | Rule::SummaryHasResources | Rule::OverallocatedResource => Severity::High,
            Rule::SummaryHasLinks
            | Rule::NoPredecessor
            | Rule::NoSuccessor
            | Rule::HardConstraint
            | Rule::ManuallyScheduled
            | Rule::NoBaseline => Severity::Medium,
            Rule::NegativeLag | Rule::LongDuration | Rule::NoResources => Severity::Low,
        }
    }
}

/// Where a finding points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A task, by row.
    Task(usize),
    /// A resource, by position in the sheet.
    Resource(usize),
    /// The plan as a whole.
    Project,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub rule: Rule,
    pub target: Target,
    pub detail: String,
}

/// A task is too long past this many working minutes: two months of days.
const LONG: i64 = 2 * crate::MINUTES_PER_MONTH;

/// Every finding, worst rules first, then in row order.
pub fn analyze(project: &Project) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut add = |rule: Rule, target: Target, detail: String| out.push(Finding { rule, target, detail });
    let name = |index: usize| {
        let task = &project.tasks[index];
        format!("{} {}", task.id, task.name)
    };
    let leaves: Vec<usize> = (0..project.tasks.len())
        .filter(|&i| project.tasks[i].active && !project.is_summary(i))
        .collect();

    for (index, task) in project.tasks.iter().enumerate() {
        if !task.active {
            continue;
        }
        if task.scheduled.total_slack_minutes < 0 && !task.is_complete() {
            let days = -task.scheduled.total_slack_minutes as f64 / crate::MINUTES_PER_DAY as f64;
            add(Rule::NegativeSlack, Target::Task(index), format!("{}: {days:.1} days late", name(index)));
        }
        if project.is_summary(index) {
            if !task.assignments.is_empty() {
                add(Rule::SummaryHasResources, Target::Task(index), name(index));
            }
            if !project.predecessors_of(task.id).is_empty() || !project.successors_of(task.id).is_empty() {
                add(Rule::SummaryHasLinks, Target::Task(index), name(index));
            }
            continue;
        }
        if !matches!(task.constraint, ConstraintType::AsSoonAsPossible | ConstraintType::AsLateAsPossible) {
            add(Rule::HardConstraint, Target::Task(index), format!("{}: {}", name(index), task.constraint.label()));
        }
        if task.mode == TaskMode::Manual {
            add(Rule::ManuallyScheduled, Target::Task(index), name(index));
        }
        if task.scheduled.duration_minutes > LONG {
            let days = task.scheduled.duration_minutes as f64 / crate::MINUTES_PER_DAY as f64;
            add(Rule::LongDuration, Target::Task(index), format!("{}: {days:.0} days", name(index)));
        }
        if task.assignments.is_empty() && !task.is_milestone() && task.fixed_cost == 0.0 {
            add(Rule::NoResources, Target::Task(index), name(index));
        }
    }

    // The ends of the network: one start and one finish are the plan's own,
    // so a plan with a single loose end at each side is fine.
    let loose_starts: Vec<usize> =
        leaves.iter().copied().filter(|&i| project.predecessors_of(project.tasks[i].id).is_empty()).collect();
    let loose_ends: Vec<usize> =
        leaves.iter().copied().filter(|&i| project.successors_of(project.tasks[i].id).is_empty()).collect();
    if loose_starts.len() > 1 {
        for &index in &loose_starts[1..] {
            add(Rule::NoPredecessor, Target::Task(index), name(index));
        }
    }
    if loose_ends.len() > 1 {
        for &index in &loose_ends[..loose_ends.len() - 1] {
            add(Rule::NoSuccessor, Target::Task(index), name(index));
        }
    }

    for link in &project.links {
        if link.lag_minutes < 0 {
            let row = project.tasks.iter().position(|t| t.id == link.successor);
            if let Some(row) = row {
                add(
                    Rule::NegativeLag,
                    Target::Task(row),
                    format!("{} after {}", name(row), link.predecessor),
                );
            }
        }
    }

    let over = crate::availability::overallocations(project, crate::availability::LevelBasis::Day);
    for (position, resource) in project.resources.iter().enumerate() {
        let periods = over.iter().filter(|p| p.resource == resource.id).count();
        if periods > 0 {
            add(
                Rule::OverallocatedResource,
                Target::Resource(position),
                format!("{}: {periods} overbooked stretch{}", resource.name, if periods == 1 { "" } else { "es" }),
            );
        }
    }

    let in_progress = project.tasks.iter().any(|t| t.percent_complete > 0);
    if in_progress && !project.has_baseline() {
        add(Rule::NoBaseline, Target::Project, "Set a baseline (Project > Set Baseline)".into());
    }

    out.sort_by_key(|f| (f.rule.severity(), Rule::ALL.iter().position(|r| *r == f.rule)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Assignment, Link, Resource, Task};
    use chrono::NaiveDate;

    #[test]
    fn the_analyzer_finds_what_breaks_each_rule() {
        let start = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap();
        let mut project = Project::blank(start);
        let ana = project.allocate_resource_id();
        project.resources.push(Resource::new(ana, "Ana"));
        let mut add = |name: &str, minutes: i64, level: u16| {
            let id = project.allocate_task_id();
            let mut task = Task::new(id, name, minutes);
            task.outline_level = level;
            project.tasks.push(task);
            id
        };
        let phase = add("Phase", 0, 0);
        let a = add("Dig", 480, 1);
        let b = add("Pour", 60 * 480, 1);
        let c = add("Loose", 480, 1);
        let _ = phase;
        project.tasks[0].assignments.push(Assignment::new(ana, 1.0));
        project.tasks[1].assignments.push(Assignment::new(ana, 1.0));
        project.tasks[2].assignments.push(Assignment::new(ana, 1.0));
        project.tasks[3].mode = TaskMode::Manual;
        project.links.push(Link { predecessor: a, successor: b, lag_minutes: -480, ..Link::default() });
        project.tasks[1].percent_complete = 10;
        crate::schedule::schedule(&mut project).unwrap();

        let found = analyze(&project);
        let has = |rule: Rule, target: Target| found.iter().any(|f| f.rule == rule && f.target == target);
        assert!(has(Rule::SummaryHasResources, Target::Task(0)));
        assert!(has(Rule::LongDuration, Target::Task(2)));
        assert!(has(Rule::ManuallyScheduled, Target::Task(3)));
        assert!(has(Rule::NoResources, Target::Task(3)));
        assert!(has(Rule::NegativeLag, Target::Task(2)));
        assert!(has(Rule::NoBaseline, Target::Project));
        assert!(has(Rule::OverallocatedResource, Target::Resource(0)), "{found:?}");
        assert!(has(Rule::NoPredecessor, Target::Task(3)), "Loose starts on its own");
        assert!(!has(Rule::NoPredecessor, Target::Task(1)), "the plan's first task needs none");
        assert!(found.windows(2).all(|w| w[0].rule.severity() <= w[1].rule.severity()), "worst first");
        let _ = c;
    }
}

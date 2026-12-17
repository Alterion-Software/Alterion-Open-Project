//! Filters the way Microsoft Project has them: the built-in task filters,
//! filters the planner defines from field, test and value rows, and the
//! columns' AutoFilters, each of which can either hide the rows that fail it
//! (apply) or only mark the rows that pass (highlight); the built-in groups;
//! and the resource side's own filters and groups.
//!
//! Judging a row is all here. Which filter is in force is the caller's: the
//! desktop application keeps it with the view, a server takes it with the
//! request.

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};

use crate::filter::FilterDef;
use crate::grouping::GroupBy;
use crate::{Field, Project, ResourceId};

/// The simple four-way task filter of the macro vocabulary. A filter from
/// More Filters replaces it while one is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TaskFilter {
    #[default]
    All,
    Critical,
    Milestones,
    Incomplete,
}

impl TaskFilter {
    pub fn label(self) -> &'static str {
        match self {
            TaskFilter::All => "All Tasks",
            TaskFilter::Critical => "Critical",
            TaskFilter::Milestones => "Milestones",
            TaskFilter::Incomplete => "Incomplete",
        }
    }

    /// Whether a task passes, judged on its own.
    pub fn passes(self, project: &Project, index: usize) -> bool {
        let Some(task) = project.tasks.get(index) else {
            return false;
        };
        match self {
            TaskFilter::All => true,
            TaskFilter::Critical => task.scheduled.critical,
            TaskFilter::Milestones => task.is_milestone(),
            TaskFilter::Incomplete => task.percent_complete < 100,
        }
    }
}

/// Project's built-in task filters, the ones planners reach for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BuiltIn {
    AllTasks,
    ActiveTasks,
    CompletedTasks,
    Critical,
    DateRange,
    InProgressTasks,
    IncompleteTasks,
    LateTasks,
    Milestones,
    SummaryTasks,
    TaskRange,
    TasksWithDeadlines,
    TasksWithEstimatedDurations,
    UsingResource,
    CostGreaterThan,
    CostOverbudget,
    CreatedAfter,
    InactiveTasks,
    ManuallyScheduledTasks,
    ShouldStartBy,
    ShouldStartFinishBy,
    SlippedLateProgress,
    SlippingTasks,
    TasksWithAttachments,
    TasksWithFixedDates,
    TasksWithOvertime,
    TopLevelTasks,
    UnstartedTasks,
    UsingResourceInDateRange,
    WorkOverbudget,
}

impl BuiltIn {
    /// In the order Project's Filter menu lists them, which is by name.
    pub const ALL: [BuiltIn; 30] = [
        BuiltIn::AllTasks,
        BuiltIn::ActiveTasks,
        BuiltIn::CompletedTasks,
        BuiltIn::CostGreaterThan,
        BuiltIn::CostOverbudget,
        BuiltIn::CreatedAfter,
        BuiltIn::Critical,
        BuiltIn::DateRange,
        BuiltIn::InactiveTasks,
        BuiltIn::InProgressTasks,
        BuiltIn::IncompleteTasks,
        BuiltIn::LateTasks,
        BuiltIn::ManuallyScheduledTasks,
        BuiltIn::Milestones,
        BuiltIn::ShouldStartBy,
        BuiltIn::ShouldStartFinishBy,
        BuiltIn::SlippedLateProgress,
        BuiltIn::SlippingTasks,
        BuiltIn::SummaryTasks,
        BuiltIn::TaskRange,
        BuiltIn::TasksWithAttachments,
        BuiltIn::TasksWithDeadlines,
        BuiltIn::TasksWithEstimatedDurations,
        BuiltIn::TasksWithFixedDates,
        BuiltIn::TasksWithOvertime,
        BuiltIn::TopLevelTasks,
        BuiltIn::UnstartedTasks,
        BuiltIn::UsingResourceInDateRange,
        BuiltIn::UsingResource,
        BuiltIn::WorkOverbudget,
    ];

    /// The name, with Project's trailing dots on the ones that ask a
    /// question before they apply.
    pub fn label(self) -> &'static str {
        match self {
            BuiltIn::AllTasks => "All Tasks",
            BuiltIn::ActiveTasks => "Active Tasks",
            BuiltIn::CompletedTasks => "Completed Tasks",
            BuiltIn::Critical => "Critical",
            BuiltIn::DateRange => "Date Range...",
            BuiltIn::InProgressTasks => "In Progress Tasks",
            BuiltIn::IncompleteTasks => "Incomplete Tasks",
            BuiltIn::LateTasks => "Late Tasks",
            BuiltIn::Milestones => "Milestones",
            BuiltIn::SummaryTasks => "Summary Tasks",
            BuiltIn::TaskRange => "Task Range...",
            BuiltIn::TasksWithDeadlines => "Tasks With Deadlines",
            BuiltIn::TasksWithEstimatedDurations => "Tasks With Estimated Durations",
            BuiltIn::UsingResource => "Using Resource...",
            BuiltIn::CostGreaterThan => "Cost Greater Than...",
            BuiltIn::CostOverbudget => "Cost Overbudget",
            BuiltIn::CreatedAfter => "Created After...",
            BuiltIn::InactiveTasks => "Inactive Tasks",
            BuiltIn::ManuallyScheduledTasks => "Manually Scheduled Tasks",
            BuiltIn::ShouldStartBy => "Should Start By...",
            BuiltIn::ShouldStartFinishBy => "Should Start/Finish By...",
            BuiltIn::SlippedLateProgress => "Slipped/Late Progress",
            BuiltIn::SlippingTasks => "Slipping Tasks",
            BuiltIn::TasksWithAttachments => "Tasks With Attachments",
            BuiltIn::TasksWithFixedDates => "Tasks With Fixed Dates",
            BuiltIn::TasksWithOvertime => "Tasks/Assignments With Overtime",
            BuiltIn::TopLevelTasks => "Top Level Tasks",
            BuiltIn::UnstartedTasks => "Unstarted Tasks",
            BuiltIn::UsingResourceInDateRange => "Using Resource in Date Range...",
            BuiltIn::WorkOverbudget => "Work Overbudget",
        }
    }

    pub fn asks(self) -> bool {
        self.label().ends_with("...")
    }

    /// Whether the filter asks for two dates, one date, or an amount, so the
    /// dialog knows which questions to put.
    pub fn asks_dates(self) -> bool {
        matches!(self, BuiltIn::DateRange | BuiltIn::ShouldStartFinishBy | BuiltIn::UsingResourceInDateRange)
    }

    pub fn asks_date(self) -> bool {
        matches!(self, BuiltIn::CreatedAfter | BuiltIn::ShouldStartBy)
    }

    pub fn asks_resource(self) -> bool {
        matches!(self, BuiltIn::UsingResource | BuiltIn::UsingResourceInDateRange)
    }
}

/// What an interactive filter was told: Date Range's two dates, Task
/// Range's two IDs, Using Resource's resource.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Params {
    pub from: Option<NaiveDateTime>,
    pub to: Option<NaiveDateTime>,
    pub first_id: usize,
    pub last_id: usize,
    pub resource: Option<ResourceId>,
    /// Cost Greater Than's amount.
    pub amount: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FilterKind {
    BuiltIn(BuiltIn, Params),
    Custom(FilterDef),
    /// The column headings' AutoFilter: for each filtered column, the values
    /// ticked in its list. A row passes when every filtered column holds one
    /// of its ticked values, as Project combines AutoFilters.
    Auto(Vec<(Field, Vec<String>)>),
}

impl FilterKind {
    pub fn name(&self) -> String {
        match self {
            FilterKind::BuiltIn(b, _) => b.label().trim_end_matches("...").to_string(),
            FilterKind::Custom(def) => def.name.clone(),
            FilterKind::Auto(_) => "AutoFilter".to_string(),
        }
    }

    pub fn shows_summaries(&self) -> bool {
        match self {
            FilterKind::Auto(_) => true,
            // Judged on the row itself: a top level summary passes because it
            // is at the top, not because something under it does.
            FilterKind::BuiltIn(BuiltIn::SummaryTasks | BuiltIn::TopLevelTasks, _) => false,
            FilterKind::BuiltIn(..) => true,
            FilterKind::Custom(def) => def.show_summary_rows,
        }
    }

    /// Whether the task on row `index` passes, judged on its own.
    pub fn passes(&self, project: &Project, index: usize, date_format: &str) -> bool {
        let Some(task) = project.tasks.get(index) else {
            return false;
        };
        let done = task.percent_complete >= 100;
        match self {
            FilterKind::Custom(def) => def.passes(project, index, date_format),
            FilterKind::Auto(columns) => columns
                .iter()
                .all(|(field, values)| values.contains(&field.value(project, index, date_format))),
            FilterKind::BuiltIn(which, params) => match which {
                BuiltIn::AllTasks => true,
                BuiltIn::ActiveTasks => task.active,
                BuiltIn::CompletedTasks => done,
                BuiltIn::Critical => task.scheduled.critical,
                BuiltIn::DateRange => {
                    // Project's Date Range: tasks that start or finish
                    // between the two dates, or run across them.
                    let from = params.from.unwrap_or(NaiveDateTime::MIN);
                    let to = params.to.unwrap_or(NaiveDateTime::MAX);
                    task.scheduled.start <= to && task.scheduled.finish >= from
                }
                BuiltIn::InProgressTasks => task.percent_complete > 0 && !done,
                BuiltIn::IncompleteTasks => !done,
                BuiltIn::LateTasks => {
                    let past_baseline = task.baselines[0].as_ref().is_some_and(|b| task.scheduled.finish > b.finish);
                    let past_status =
                        project.status_date.is_some_and(|status| task.scheduled.finish <= status);
                    !done && (past_baseline || past_status)
                }
                BuiltIn::Milestones => task.is_milestone(),
                BuiltIn::SummaryTasks => project.is_summary(index),
                BuiltIn::TaskRange => {
                    let id = index + 1;
                    id >= params.first_id && id <= params.last_id.max(params.first_id)
                }
                BuiltIn::TasksWithDeadlines => task.deadline.is_some(),
                BuiltIn::TasksWithEstimatedDurations => task.estimated,
                BuiltIn::UsingResource => {
                    params.resource.is_some_and(|id| task.assignments.iter().any(|a| a.resource == id))
                }
                BuiltIn::CostGreaterThan => task.scheduled.cost > params.amount,
                // Project's tests, field for field: Cost against Baseline
                // Cost, Created against the date, and so on.
                BuiltIn::CostOverbudget => task.baselines[0].is_some_and(|b| task.scheduled.cost > b.cost),
                BuiltIn::CreatedAfter => {
                    task.created.is_some_and(|created| params.from.is_some_and(|from| created > from))
                }
                BuiltIn::InactiveTasks => !task.active,
                BuiltIn::ManuallyScheduledTasks => task.mode == crate::TaskMode::Manual,
                BuiltIn::ShouldStartBy => {
                    task.actual_start.is_none() && params.from.is_some_and(|by| task.scheduled.start <= by)
                }
                BuiltIn::ShouldStartFinishBy => {
                    let late_start =
                        task.actual_start.is_none() && params.from.is_some_and(|by| task.scheduled.start <= by);
                    let late_finish =
                        task.actual_finish.is_none() && params.to.is_some_and(|by| task.scheduled.finish <= by);
                    late_start || late_finish
                }
                BuiltIn::SlippedLateProgress => {
                    let slipped = task.baselines[0].is_some_and(|b| task.scheduled.finish > b.finish);
                    let behind = crate::earned_value::task_earned_value(project, index)
                        .is_some_and(|ev| ev.planned_value > ev.earned_value);
                    !done && (slipped || behind)
                }
                BuiltIn::SlippingTasks => {
                    !done && task.baselines[0].is_some_and(|b| task.scheduled.finish > b.finish)
                }
                BuiltIn::TasksWithAttachments => !task.notes.trim().is_empty() || task.hyperlink.is_some(),
                BuiltIn::TasksWithFixedDates => {
                    task.constraint != crate::ConstraintType::AsSoonAsPossible || task.actual_start.is_some()
                }
                BuiltIn::TasksWithOvertime => crate::fields::overtime_work(task) > 0,
                BuiltIn::TopLevelTasks => task.outline_level == 0,
                BuiltIn::UnstartedTasks => task.actual_start.is_none() && task.percent_complete == 0,
                BuiltIn::UsingResourceInDateRange => {
                    let from = params.from.unwrap_or(NaiveDateTime::MIN);
                    let to = params.to.unwrap_or(NaiveDateTime::MAX);
                    params.resource.is_some_and(|id| task.assignments.iter().any(|a| a.resource == id))
                        && task.scheduled.start <= to
                        && task.scheduled.finish >= from
                }
                BuiltIn::WorkOverbudget => task.baselines[0]
                    .is_some_and(|b| task.reported_actual_work_minutes() > b.work_minutes),
            },
        }
    }
}

/// A filter in force: what it is, and whether it hides or only marks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveFilter {
    pub kind: FilterKind,
    pub highlight: bool,
}

/// The built-in groups, by Project's names, and the field each bands by.
/// `built_in_group` gives the full definition, direction and second field
/// included, for the ones that need more than the field.
pub const BUILT_IN_GROUPS: [(&str, Option<Field>); 13] = [
    ("No Group", None),
    ("Auto Scheduled v. Manually Scheduled", Some(Field::TaskMode)),
    ("Complete and Incomplete Tasks", Some(Field::PercentComplete)),
    ("Constraint Type", Some(Field::ConstraintType)),
    ("Critical", Some(Field::Critical)),
    ("Duration", Some(Field::Duration)),
    ("Duration then Priority", Some(Field::Duration)),
    ("Milestones", Some(Field::Milestone)),
    ("Priority", Some(Field::TaskPriority)),
    ("Resource", Some(Field::ResourceNames)),
    ("Start", Some(Field::Start)),
    ("Finish", Some(Field::Finish)),
    ("Status", Some(Field::Status)),
];

/// The built-in group at `index` of `BUILT_IN_GROUPS`, as Project defines
/// it: Priority runs from the highest down, and Duration then Priority splits
/// each duration band by priority.
pub fn built_in_group(index: usize) -> Option<(&'static str, Option<GroupBy>)> {
    let (name, field) = BUILT_IN_GROUPS.get(index).copied()?;
    let spec = field.map(|field| {
        let mut spec = GroupBy::new(field);
        match name {
            "Priority" => spec.ascending = false,
            "Duration then Priority" => spec.then_by = Some(Field::TaskPriority),
            _ => {}
        }
        spec
    });
    Some((name, spec))
}

// ------------------------------------------------------------ resource side


/// Project's built-in resource filters, for the Resource Sheet and the other
/// resource views to apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ResourceFilter {
    #[default]
    AllResources,
    CostOverbudget,
    Group,
    OverallocatedResources,
    ResourceRange,
    ResourcesCost,
    ResourcesMaterial,
    ResourcesWork,
    ResourcesWithAttachments,
    SlippingAssignments,
}

impl ResourceFilter {
    pub const ALL: [ResourceFilter; 10] = [
        ResourceFilter::AllResources,
        ResourceFilter::CostOverbudget,
        ResourceFilter::Group,
        ResourceFilter::OverallocatedResources,
        ResourceFilter::ResourceRange,
        ResourceFilter::ResourcesCost,
        ResourceFilter::ResourcesMaterial,
        ResourceFilter::ResourcesWork,
        ResourceFilter::ResourcesWithAttachments,
        ResourceFilter::SlippingAssignments,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ResourceFilter::AllResources => "All Resources",
            ResourceFilter::CostOverbudget => "Cost Overbudget",
            ResourceFilter::Group => "Group...",
            ResourceFilter::OverallocatedResources => "Overallocated Resources",
            ResourceFilter::ResourceRange => "Resource Range...",
            ResourceFilter::ResourcesCost => "Resources - Cost",
            ResourceFilter::ResourcesMaterial => "Resources - Material",
            ResourceFilter::ResourcesWork => "Resources - Work",
            ResourceFilter::ResourcesWithAttachments => "Resources With Attachments",
            ResourceFilter::SlippingAssignments => "Slipping Assignments",
        }
    }

    /// Which resources pass, by index into `project.resources`. Group asks
    /// for a group name (`text`), Resource Range for two IDs (`first` and
    /// `last`, counted from 1). Worked out for the whole list at once because
    /// Overallocated Resources needs one pass over every booking.
    pub fn rows(self, project: &Project, text: &str, first: usize, last: usize) -> Vec<usize> {
        let overloaded: std::collections::HashSet<ResourceId> = if self == ResourceFilter::OverallocatedResources {
            crate::availability::overallocations(project, crate::availability::LevelBasis::default())
                .into_iter()
                .map(|period| period.resource)
                .collect()
        } else {
            Default::default()
        };
        // A resource's cost and baseline cost are its assignments' shares of
        // their tasks' figures, as Project rolls them up.
        let assigned = |id: ResourceId| {
            project
                .tasks
                .iter()
                .filter(move |task| task.assignments.iter().any(|a| a.resource == id))
        };
        (0..project.resources.len())
            .filter(|&index| {
                let resource = &project.resources[index];
                match self {
                    ResourceFilter::AllResources => true,
                    ResourceFilter::CostOverbudget => {
                        let (cost, baseline) = assigned(resource.id).fold((0.0, 0.0), |(cost, baseline), task| {
                            let share = 1.0 / task.assignments.len().max(1) as f64;
                            (
                                cost + task.scheduled.cost * share,
                                baseline + task.baselines[0].map_or(0.0, |b| b.cost) * share,
                            )
                        });
                        baseline > 0.0 && cost > baseline
                    }
                    ResourceFilter::Group => resource.group.trim().eq_ignore_ascii_case(text.trim()),
                    ResourceFilter::OverallocatedResources => overloaded.contains(&resource.id),
                    ResourceFilter::ResourceRange => {
                        let id = index + 1;
                        id >= first && id <= last.max(first)
                    }
                    ResourceFilter::ResourcesCost => resource.kind == crate::ResourceKind::Cost,
                    ResourceFilter::ResourcesMaterial => resource.kind == crate::ResourceKind::Material,
                    ResourceFilter::ResourcesWork => resource.kind == crate::ResourceKind::Work,
                    ResourceFilter::ResourcesWithAttachments => {
                        !resource.notes.trim().is_empty() || resource.hyperlink.is_some()
                    }
                    ResourceFilter::SlippingAssignments => assigned(resource.id).any(|task| {
                        task.percent_complete < 100 && task.baselines[0].is_some_and(|b| task.scheduled.finish > b.finish)
                    }),
                }
            })
            .collect()
    }
}

/// Project's built-in resource groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ResourceGroup {
    #[default]
    NoGroup,
    ResourceType,
    StandardRate,
    WorkVersusMaterial,
}

impl ResourceGroup {
    pub const ALL: [ResourceGroup; 4] =
        [ResourceGroup::NoGroup, ResourceGroup::ResourceType, ResourceGroup::StandardRate, ResourceGroup::WorkVersusMaterial];

    pub fn label(self) -> &'static str {
        match self {
            ResourceGroup::NoGroup => "No Group",
            ResourceGroup::ResourceType => "Resource Type",
            ResourceGroup::StandardRate => "Standard Rate",
            ResourceGroup::WorkVersusMaterial => "Work vs. Material Resources",
        }
    }

    /// The bands, in order, each with its heading and its resources by index.
    /// No Group is one band with no heading.
    pub fn bands(self, project: &Project) -> Vec<(String, Vec<usize>)> {
        let kind_order = |kind: crate::ResourceKind| match kind {
            crate::ResourceKind::Work => 0,
            crate::ResourceKind::Material => 1,
            crate::ResourceKind::Cost => 2,
        };
        let mut keyed: Vec<(i64, String, usize)> = project
            .resources
            .iter()
            .enumerate()
            .map(|(index, resource)| match self {
                ResourceGroup::NoGroup => (0, String::new(), index),
                ResourceGroup::ResourceType | ResourceGroup::WorkVersusMaterial => {
                    (kind_order(resource.kind), format!("Type: {}", resource.kind.label()), index)
                }
                // Highest rate first, as Project's Standard Rate group runs.
                ResourceGroup::StandardRate => (
                    -(resource.standard_rate * 100.0).round() as i64,
                    format!("Std. Rate: {}{:.2}", project.currency_symbol, resource.standard_rate),
                    index,
                ),
            })
            .collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0).then(a.2.cmp(&b.2)));
        let mut bands: Vec<(String, Vec<usize>)> = Vec::new();
        for (_, label, index) in keyed {
            match bands.last_mut() {
                Some((last, rows)) if *last == label => rows.push(index),
                _ => bands.push((label, vec![index])),
            }
        }
        bands
    }
}

impl ResourceFilter {
    /// Whether the filter asks a question before it applies, as Group and
    /// Resource Range do, so the menu sends it to More Filters.
    pub fn asks(self) -> bool {
        matches!(self, ResourceFilter::Group | ResourceFilter::ResourceRange)
    }

    /// The name a ribbon caption or a view definition gives it.
    pub fn name(self) -> &'static str {
        self.label().trim_end_matches("...")
    }
}

impl ResourceGroup {
    /// The group a name means, as a view definition stores it.
    pub fn named(name: &str) -> Option<ResourceGroup> {
        ResourceGroup::ALL.into_iter().find(|group| group.label().eq_ignore_ascii_case(name.trim()))
    }
}

/// A resource filter in force, with its question answered: the group name
/// for Group, the first and last ID for Resource Range.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ResourceFilterApplied {
    pub which: ResourceFilter,
    pub text: String,
    pub first: usize,
    pub last: usize,
    /// Mark the resources that pass rather than hiding the rest.
    pub highlight: bool,
}

/// What the resource views are filtered and grouped by.
///
/// The task filter and group live on `AppState`, but `AppState` takes no new
/// fields while the parity work runs in parallel, so the resource side is
/// kept here, on the interface thread, the way the view options are. Like
/// the task filter it is a view setting: not an edit, never logged.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ResourceView {
    pub filter: Option<ResourceFilterApplied>,
    pub group: ResourceGroup,
}

/// One line of a filtered and grouped resource view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ResourceLine {
    /// A group's heading, with the number of resources under it.
    Heading(String, usize),
    /// A resource, by index into `project.resources`.
    Resource(usize),
}

/// The rows a resource view shows, in order: the resources that pass the
/// filter in force (all of them while it only highlights), in the bands of
/// the group in force. A group band with no resource left in it is dropped,
/// as Project drops it.
pub fn resource_lines(project: &Project, view: &ResourceView) -> Vec<ResourceLine> {
    let passing: Option<std::collections::HashSet<usize>> = view
        .filter
        .as_ref()
        .filter(|f| !f.highlight && f.which != ResourceFilter::AllResources)
        .map(|f| f.which.rows(project, &f.text, f.first, f.last).into_iter().collect());
    let keep = |index: &usize| passing.as_ref().is_none_or(|rows| rows.contains(index));
    let mut lines = Vec::new();
    for (heading, rows) in view.group.bands(project) {
        let rows: Vec<usize> = rows.into_iter().filter(keep).collect();
        if rows.is_empty() {
            continue;
        }
        if view.group != ResourceGroup::NoGroup {
            lines.push(ResourceLine::Heading(heading, rows.len()));
        }
        lines.extend(rows.into_iter().map(ResourceLine::Resource));
    }
    lines
}

/// The resources a highlight filter marks, by index. Empty when no filter
/// is highlighting.
pub fn highlighted_resources(project: &Project, view: &ResourceView) -> std::collections::HashSet<usize> {
    view.filter
        .as_ref()
        .filter(|f| f.highlight)
        .map(|f| f.which.rows(project, &f.text, f.first, f.last).into_iter().collect())
        .unwrap_or_default()
}


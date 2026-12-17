// ------------------------------------------------------------ resource side

/// Project's built-in resource filters, for the Resource Sheet and the other
/// resource views to apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceFilter {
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
            aop_core::availability::overallocations(project, aop_core::availability::LevelBasis::default())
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
                    ResourceFilter::ResourcesCost => resource.kind == aop_core::ResourceKind::Cost,
                    ResourceFilter::ResourcesMaterial => resource.kind == aop_core::ResourceKind::Material,
                    ResourceFilter::ResourcesWork => resource.kind == aop_core::ResourceKind::Work,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceGroup {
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
        let kind_order = |kind: aop_core::ResourceKind| match kind {
            aop_core::ResourceKind::Work => 0,
            aop_core::ResourceKind::Material => 1,
            aop_core::ResourceKind::Cost => 2,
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

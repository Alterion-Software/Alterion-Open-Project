//! Filters and groups the way Microsoft Project has them. What a filter
//! passes and how a group bands is `aop_core::view::filter`, re-exported
//! here; what is here is the state that holds which one is in force.
//!
//! The simple four-way `TaskFilter` on the state still exists for the macro
//! vocabulary. A filter from here replaces it while it is set.

use aop_core::filter::FilterDef;
use aop_core::grouping::GroupBy;
use aop_core::Field;

use crate::state::AppState;

pub use aop_core::view::filter::*;

// ------------------------------------------------------------ state glue

impl AppState {
    /// Whether the visible rows are not simply the outline's: a filter from
    /// More Filters is hiding rows, or Sort By has put them in another order.
    /// Both are answered by `aop_core::view::rows::advanced_filter_rows`, so the state asks this
    /// one question before working out the list rather than counting it.
    pub fn advanced_filter_applied(&self) -> bool {
        self.applied_filter.as_ref().is_some_and(|f| !f.highlight) || self.view_sort().is_some()
    }

    /// The sort Sort By put on the task views, when it does anything.
    pub fn view_sort(&self) -> Option<&aop_core::tables::SortSpec> {
        self.project.tables.sort.as_ref().filter(|spec| !spec.is_identity())
    }

    /// The values a column's AutoFilter list offers: every value the field
    /// takes on a task that is not a summary, once each, in the order Sort
    /// By would put them. Capped, as a list of thousands is no list.
    pub fn autofilter_values(&self, field: Field) -> Vec<String> {
        const MOST: usize = 200;
        let format = self.date_pattern();
        let mut seen = std::collections::HashSet::new();
        let mut rows: Vec<usize> = (0..self.project.tasks.len())
            .filter(|&index| !self.project.is_summary(index))
            .filter(|&index| seen.insert(field.value(&self.project, index, format)))
            .collect();
        rows.sort_by(|&a, &b| aop_core::grouping::compare_rows(&self.project, a, b, field, false));
        rows.into_iter().take(MOST).map(|index| field.value(&self.project, index, format)).collect()
    }

    /// The values ticked in a column's AutoFilter, or nothing when the column
    /// is not filtered.
    pub fn autofilter_ticked(&self, field: Field) -> Vec<String> {
        match &self.applied_filter {
            Some(ActiveFilter { kind: FilterKind::Auto(columns), .. }) => {
                columns.iter().find(|(f, _)| *f == field).map(|(_, values)| values.clone()).unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    /// Tick or untick one value in a column's AutoFilter. Ticking the first
    /// value of a column filters it to that value; unticking its last takes
    /// the column's filter away. Another kind of filter in force gives way,
    /// as choosing an AutoFilter replaces the applied filter in Project.
    pub fn toggle_autofilter(&mut self, field: Field, value: &str) {
        let mut columns = match &self.applied_filter {
            Some(ActiveFilter { kind: FilterKind::Auto(columns), .. }) => columns.clone(),
            _ => Vec::new(),
        };
        match columns.iter_mut().find(|(f, _)| *f == field) {
            Some((_, values)) => match values.iter().position(|v| v == value) {
                Some(at) => {
                    values.remove(at);
                }
                None => values.push(value.to_string()),
            },
            None => columns.push((field, vec![value.to_string()])),
        }
        columns.retain(|(_, values)| !values.is_empty());
        self.set_autofilter(columns);
    }

    /// Take one column's AutoFilter away, leaving the others.
    pub fn clear_autofilter(&mut self, field: Field) {
        if let Some(ActiveFilter { kind: FilterKind::Auto(columns), .. }) = &self.applied_filter {
            let columns: Vec<_> = columns.iter().filter(|(f, _)| *f != field).cloned().collect();
            self.set_autofilter(columns);
        }
    }

    fn set_autofilter(&mut self, columns: Vec<(Field, Vec<String>)>) {
        if columns.is_empty() {
            self.clear_filters();
        } else {
            self.apply_filter(FilterKind::Auto(columns), false);
        }
    }

    /// Whether a highlight filter marks the row.
    pub fn is_highlighted(&self, index: usize) -> bool {
        self.applied_filter
            .as_ref()
            .filter(|f| f.highlight)
            .is_some_and(|f| f.kind.passes(&self.project, index, self.date_pattern()))
    }

    /// Put a filter in force, hiding the rows that fail it or, as a
    /// highlight, marking the ones that pass.
    pub fn apply_filter(&mut self, kind: FilterKind, highlight: bool) {
        if matches!(kind, FilterKind::BuiltIn(BuiltIn::AllTasks, _)) {
            self.clear_filters();
            return;
        }
        let name = kind.name();
        self.filter = TaskFilter::All;
        self.applied_filter = Some(ActiveFilter { kind, highlight });
        self.selection.clear();
        self.status = if highlight { format!("Highlight: {name}") } else { format!("Filter: {name}") };
    }

    /// Show every row again, with nothing marked.
    pub fn clear_filters(&mut self) {
        self.applied_filter = None;
        self.set_filter("all");
    }

    /// The name of whatever filter is in force, for the ribbon caption.
    pub fn filter_caption(&self) -> String {
        // A resource view has its own filter, as in Project, so the caption
        // names that one there.
        if crate::views::forms::is_resource_view(self.view) {
            return match resource_view().filter {
                Some(active) if !active.highlight => active.which.name().to_string(),
                _ => ResourceFilter::AllResources.name().to_string(),
            };
        }
        match &self.applied_filter {
            Some(active) if !active.highlight => active.kind.name(),
            _ => self.filter.label().to_string(),
        }
    }

    /// Add a filter definition to the plan, or replace the one with the same
    /// name. Saved with the plan, so it is an edit like any other: undone by
    /// Undo and written in the change log.
    pub fn save_filter_definition(&mut self, def: FilterDef) {
        let name = def.name.clone();
        self.checkpoint_unscripted();
        self.project.save_filter(def);
        self.status = format!("Filter \"{name}\" saved");
    }

    pub fn delete_filter_definition(&mut self, name: &str) {
        if !self.project.filters.iter().any(|f| f.name == name) {
            return;
        }
        self.checkpoint_unscripted();
        self.project.filters.retain(|f| f.name != name);
        if matches!(&self.applied_filter, Some(ActiveFilter { kind: FilterKind::Custom(def), .. }) if def.name == name) {
            self.applied_filter = None;
        }
        self.status = format!("Filter \"{name}\" deleted");
    }

    /// Add a group definition to the plan, or replace the one with the same
    /// name, as an undoable edit.
    pub fn save_group_definition(&mut self, def: aop_core::filter::GroupDef) {
        let name = def.name.clone();
        self.checkpoint_unscripted();
        self.project.save_group(def);
        self.status = format!("Group \"{name}\" saved");
    }

    pub fn delete_group_definition(&mut self, name: &str) {
        if !self.project.groups.iter().any(|g| g.name == name) {
            return;
        }
        self.checkpoint_unscripted();
        self.project.groups.retain(|g| g.name != name);
        self.status = format!("Group \"{name}\" deleted");
    }

    /// Band the rows by a group, or take the bands away.
    pub fn apply_group(&mut self, name: &str, spec: Option<GroupBy>) {
        self.group_by = spec;
        self.selection.clear();
        self.status = match &self.group_by {
            Some(_) => format!("Grouped by {name}"),
            None => "No group".to_string(),
        };
    }
}

// ------------------------------------------------------------ resource side

thread_local! {
    static RESOURCE_VIEW: std::cell::RefCell<ResourceView> = std::cell::RefCell::new(ResourceView::default());
}

/// The resource filter and group as they stand.
pub fn resource_view() -> ResourceView {
    RESOURCE_VIEW.with(|view| view.borrow().clone())
}

/// Change the resource filter or group and redraw the views that read them.
pub fn set_resource_view(state: &gpui::Entity<AppState>, cx: &mut gpui::App, change: impl FnOnce(&mut ResourceView)) {
    change_resource_view(change);
    state.update(cx, |s, cx| {
        let now = resource_view();
        s.status = match (&now.filter, now.group) {
            (Some(f), _) if f.highlight => format!("Highlight: {}", f.which.name()),
            (Some(f), _) => format!("Filter: {}", f.which.name()),
            (None, ResourceGroup::NoGroup) => "Filter: All Resources".to_string(),
            (None, group) => format!("Group: {}", group.label()),
        };
        cx.notify();
    });
}

/// Change the resource filter or group without a redraw, for a caller that
/// is already changing the state (applying a view).
pub fn change_resource_view(change: impl FnOnce(&mut ResourceView)) {
    RESOURCE_VIEW.with(|view| change(&mut view.borrow_mut()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use aop_core::filter::{FilterRow, GroupDef, Test};

    fn plan() -> AppState {
        let mut state = AppState::new();
        for name in ["Design", "Build", "Test"] {
            state.append_task(name);
        }
        state
    }

    #[test]
    fn an_applied_filter_hides_rows_and_a_highlight_only_marks_them() {
        let mut state = plan();
        let def = FilterDef {
            name: "Has u".into(),
            rows: vec![FilterRow { value: "u".into(), ..FilterRow::default() }],
            show_summary_rows: true,
        };
        state.apply_filter(FilterKind::Custom(def.clone()), false);
        let names: Vec<String> = state.visible_rows().iter().map(|&i| state.project.tasks[i].name.clone()).collect();
        assert_eq!(names, vec!["Build".to_string()]);
        assert_eq!(state.visible_row_count(), 1);

        state.apply_filter(FilterKind::Custom(def), true);
        assert_eq!(state.visible_rows().len(), 3);
        let build = state.project.tasks.iter().position(|t| t.name == "Build").unwrap();
        assert!(state.is_highlighted(build));
        assert!(!state.is_highlighted((build + 1) % 3));

        state.clear_filters();
        assert!(state.applied_filter.is_none());
    }

    #[test]
    fn or_rows_widen_and_and_rows_narrow() {
        let state = plan();
        let mut def = FilterDef {
            name: "x".into(),
            rows: vec![
                FilterRow { value: "Design".into(), test: Test::Equals, ..FilterRow::default() },
                FilterRow { and: false, value: "Test".into(), test: Test::Equals, ..FilterRow::default() },
            ],
            show_summary_rows: false,
        };
        let count = |def: &FilterDef| (0..3).filter(|&i| def.passes(&state.project, i, "%Y-%m-%d")).count();
        assert_eq!(count(&def), 2);
        def.rows[1].and = true;
        assert_eq!(count(&def), 0);
    }

    #[test]
    fn definitions_are_saved_in_the_plan_undone_and_logged() {
        let mut state = AppState::new();
        let def = FilterDef { name: "Mine".into(), rows: vec![FilterRow::default()], show_summary_rows: true };
        state.save_filter_definition(def.clone());
        state.write_unscripted();
        state.save_filter_definition(def);
        state.write_unscripted();
        assert_eq!(state.project.filters.len(), 1);
        assert!(state.project.history.recent(1).any(|change| change.summary == "Filter \"Mine\" saved"));

        state.save_group_definition(GroupDef { name: "By start".into(), spec: GroupBy::new(Field::Start) });
        state.write_unscripted();
        assert_eq!(state.project.groups.len(), 1);
        state.undo();
        assert!(state.project.groups.is_empty(), "Undo takes a saved group back");

        state.delete_filter_definition("Mine");
        state.write_unscripted();
        assert!(state.project.filters.is_empty());
        state.undo();
        assert_eq!(state.project.filters.len(), 1, "and a deleted filter");
    }

    /// Three resources of each kind, with a group, a rate and a note apiece,
    /// and two tasks for them to be booked on.
    fn staffed() -> AppState {
        let mut state = plan();
        for name in ["Ana", "Concrete", "Permit"] {
            state.add_resource(name);
        }
        let r = &mut state.project.resources;
        r[0].kind = aop_core::ResourceKind::Work;
        r[0].group = "Crew".into();
        r[0].standard_rate = 40.0;
        r[1].kind = aop_core::ResourceKind::Material;
        r[1].group = "Stock".into();
        r[1].standard_rate = 90.0;
        r[2].kind = aop_core::ResourceKind::Cost;
        r[2].group = "crew".into();
        r[2].notes = "Fee schedule attached.".into();
        state
    }

    fn names(state: &AppState, rows: &[usize]) -> Vec<String> {
        rows.iter().map(|&i| state.project.resources[i].name.clone()).collect()
    }

    #[test]
    fn the_resource_kind_filters_pass_their_own_kind() {
        let state = staffed();
        let p = &state.project;
        assert_eq!(names(&state, &ResourceFilter::ResourcesWork.rows(p, "", 0, 0)), ["Ana"]);
        assert_eq!(names(&state, &ResourceFilter::ResourcesMaterial.rows(p, "", 0, 0)), ["Concrete"]);
        assert_eq!(names(&state, &ResourceFilter::ResourcesCost.rows(p, "", 0, 0)), ["Permit"]);
        assert_eq!(ResourceFilter::AllResources.rows(p, "", 0, 0).len(), 3);
    }

    #[test]
    fn group_range_and_attachment_filters_read_their_answers() {
        let state = staffed();
        let p = &state.project;
        // The group is matched without regard to case, as Project's is.
        assert_eq!(names(&state, &ResourceFilter::Group.rows(p, " CREW ", 0, 0)), ["Ana", "Permit"]);
        assert_eq!(names(&state, &ResourceFilter::ResourceRange.rows(p, "", 2, 3)), ["Concrete", "Permit"]);
        // A last ID before the first is read as the first alone.
        assert_eq!(names(&state, &ResourceFilter::ResourceRange.rows(p, "", 2, 1)), ["Concrete"]);
        assert_eq!(names(&state, &ResourceFilter::ResourcesWithAttachments.rows(p, "", 0, 0)), ["Permit"]);
    }

    #[test]
    fn cost_overbudget_and_slipping_assignments_read_the_baseline() {
        let mut state = staffed();
        state.assign_resource_by_name(0, "Ana", 1.0);
        state.assign_resource_by_name(1, "Concrete", 1.0);
        let p = &mut state.project;
        let late = p.tasks[0].scheduled.finish - chrono::Duration::days(2);
        p.tasks[0].baselines[0] = Some(aop_core::Baseline {
            start: p.tasks[0].scheduled.start,
            finish: late,
            duration_minutes: 0,
            work_minutes: 0,
            cost: p.tasks[0].scheduled.cost - 1.0,
        });
        p.tasks[0].scheduled.cost = p.tasks[0].scheduled.cost.max(1.0);
        p.tasks[1].baselines[0] = Some(aop_core::Baseline {
            start: p.tasks[1].scheduled.start,
            finish: p.tasks[1].scheduled.finish,
            duration_minutes: 0,
            work_minutes: 0,
            cost: p.tasks[1].scheduled.cost + 1000.0,
        });
        let p = &state.project;
        assert_eq!(names(&state, &ResourceFilter::SlippingAssignments.rows(p, "", 0, 0)), ["Ana"]);
        assert_eq!(names(&state, &ResourceFilter::CostOverbudget.rows(p, "", 0, 0)), ["Ana"]);
        // Finished work is not slipping, however late it finished.
        state.project.tasks[0].percent_complete = 100;
        assert!(ResourceFilter::SlippingAssignments.rows(&state.project, "", 0, 0).is_empty());
    }

    #[test]
    fn the_resource_groups_band_by_kind_and_by_rate() {
        let state = staffed();
        let p = &state.project;
        let bands = ResourceGroup::ResourceType.bands(p);
        let headings: Vec<&str> = bands.iter().map(|(h, _)| h.as_str()).collect();
        assert_eq!(headings, ["Type: Work", "Type: Material", "Type: Cost"]);
        // The highest rate first.
        let bands = ResourceGroup::StandardRate.bands(p);
        assert_eq!(names(&state, &bands[0].1), ["Concrete"]);
        assert_eq!(ResourceGroup::NoGroup.bands(p), vec![(String::new(), vec![0, 1, 2])]);
    }

    #[test]
    fn resource_lines_filter_then_band_and_a_highlight_hides_nothing() {
        let state = staffed();
        let p = &state.project;
        let view = ResourceView {
            filter: Some(ResourceFilterApplied {
                which: ResourceFilter::Group,
                text: "crew".into(),
                ..Default::default()
            }),
            group: ResourceGroup::ResourceType,
        };
        assert_eq!(
            resource_lines(p, &view),
            vec![
                ResourceLine::Heading("Type: Work".into(), 1),
                ResourceLine::Resource(0),
                ResourceLine::Heading("Type: Cost".into(), 1),
                ResourceLine::Resource(2),
            ]
        );
        let marking = ResourceView {
            filter: Some(ResourceFilterApplied { highlight: true, ..view.filter.clone().unwrap() }),
            group: ResourceGroup::NoGroup,
        };
        assert_eq!(resource_lines(p, &marking).len(), 3);
        assert_eq!(highlighted_resources(p, &marking), [0, 2].into_iter().collect());
        assert!(highlighted_resources(p, &ResourceView::default()).is_empty());
    }
}

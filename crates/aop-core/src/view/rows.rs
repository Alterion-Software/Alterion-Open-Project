//! The rows a task view shows, in the order it shows them: the outline with
//! its collapsed summaries folded away, the filter in force, Sort By, and the
//! bands of the group in force with their totals.
//!
//! The table and every chart beside it read this one list, so a band or a
//! hidden row can never push one pane out of step with another.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::filter::{ActiveFilter, TaskFilter};
use crate::grouping::{GroupBy, GroupRow};
use crate::tables::SortSpec;
use crate::{Project, TaskId};

/// What decides the rows.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RowRequest {
    /// Format > Show/Hide > Summary Tasks unticked: every subtask is listed
    /// whatever was collapsed, since nothing is left to expand them from.
    pub hide_summaries: bool,
    /// The simple filter of the macro vocabulary.
    pub quick: TaskFilter,
    /// A filter from the Filter menu, More Filters or an AutoFilter. One that
    /// only highlights hides nothing.
    pub filter: Option<ActiveFilter>,
    /// Sort By. An identity sort is no sort.
    pub sort: Option<SortSpec>,
    /// The group in force.
    pub group: Option<GroupBy>,
    /// The summaries shown collapsed, by task id. `None` takes each task's
    /// own `collapsed` flag, as the plan was saved.
    pub collapsed: Option<HashSet<TaskId>>,
    /// The chrono pattern dates are compared in, where a filter compares a
    /// date as text (an AutoFilter's ticked values).
    pub date_pattern: String,
}

impl RowRequest {
    fn sort(&self) -> Option<&SortSpec> {
        self.sort.as_ref().filter(|spec| !spec.is_identity())
    }

    fn hiding_filter(&self) -> Option<&ActiveFilter> {
        self.filter.as_ref().filter(|f| !f.highlight)
    }

    /// Whether the rows are anything but the outline's own.
    pub fn reorders_or_hides(&self) -> bool {
        self.hiding_filter().is_some() || self.sort().is_some()
    }

    fn collapsed(&self, project: &Project, index: usize) -> bool {
        match &self.collapsed {
            Some(set) => set.contains(&project.tasks[index].id),
            None => project.tasks[index].collapsed,
        }
    }
}

/// The outline's visible rows: everything not folded under a collapsed
/// summary.
pub fn outline_rows(project: &Project, request: &RowRequest) -> Vec<usize> {
    if request.collapsed.is_none() {
        return project.visible_indices();
    }
    let mut visible = Vec::with_capacity(project.tasks.len());
    let mut skip_until = 0usize;
    for index in 0..project.tasks.len() {
        if index < skip_until {
            continue;
        }
        visible.push(index);
        if request.collapsed(project, index) && project.is_summary(index) {
            skip_until = project.descendants(index).end;
        }
    }
    visible
}

/// Keep the rows that pass, and a summary when any task under it passes.
fn keep_passing(project: &Project, rows: &[usize], summaries: bool, passes: impl Fn(usize) -> bool) -> Vec<usize> {
    rows.iter()
        .copied()
        .filter(|&index| {
            if summaries && project.is_summary(index) {
                project.descendants(index).any(|child| !project.is_summary(child) && passes(child))
            } else {
                passes(index)
            }
        })
        .collect()
}

/// The rows an applied filter leaves, out of the outline's visible rows, in
/// the order Sort By puts them; nothing when neither is in force.
pub fn advanced_filter_rows(project: &Project, outlined: &[usize], request: &RowRequest) -> Option<Vec<usize>> {
    let active = request.hiding_filter();
    let sort = request.sort();
    if active.is_none() && sort.is_none() {
        return None;
    }
    let rows: Vec<usize> = match active {
        None => outlined.to_vec(),
        Some(active) => {
            let format = request.date_pattern.as_str();
            keep_passing(project, outlined, active.kind.shows_summaries(), |index| active.kind.passes(project, index, format))
        }
    };
    Some(match sort {
        Some(spec) => crate::tables::sorted_rows(project, &rows, spec),
        None => rows,
    })
}

/// Visible rows, honouring collapsed summaries and the filter in force. A
/// summary stays visible when any of its children pass the filter.
pub fn visible_rows(project: &Project, request: &RowRequest) -> Vec<usize> {
    let outlined = if request.hide_summaries {
        (0..project.tasks.len()).filter(|&i| !project.is_summary(i)).collect()
    } else {
        outline_rows(project, request)
    };
    if let Some(rows) = advanced_filter_rows(project, &outlined, request) {
        return rows;
    }
    if request.quick == TaskFilter::All {
        return outlined;
    }
    keep_passing(project, &outlined, true, |index| request.quick.passes(project, index))
}

/// Every row the panes should draw, bands included.
pub fn layout_rows(project: &Project, request: &RowRequest) -> Vec<GroupRow> {
    let Some(spec) = &request.group else {
        return visible_rows(project, request).into_iter().map(GroupRow::Task).collect();
    };

    let grouped = crate::grouping::group(project, spec);
    if request.quick == TaskFilter::All && !request.reorders_or_hides() && !request.hide_summaries {
        return grouped;
    }

    // Grouping runs over the whole plan, so a filter has to be applied
    // afterwards, and the band totals rebuilt from what actually survived.
    let kept: HashSet<usize> = visible_rows(project, request).into_iter().collect();
    let mut out: Vec<GroupRow> = Vec::with_capacity(grouped.len());
    for row in grouped {
        match row {
            GroupRow::Task(index) if kept.contains(&index) => out.push(GroupRow::Task(index)),
            GroupRow::Task(_) => {}
            band @ GroupRow::Band { .. } => {
                // Drop the band above it if nothing came through.
                while matches!(out.last(), Some(GroupRow::Band { .. })) {
                    out.pop();
                }
                out.push(band);
            }
        }
    }
    while matches!(out.last(), Some(GroupRow::Band { .. })) {
        out.pop();
    }
    restate_bands(project, &mut out);
    out
}

/// Recount each band's tasks, work and cost from the rows under it.
pub fn restate_bands(project: &Project, rows: &mut [GroupRow]) {
    let depth_of = |row: &GroupRow| match row {
        GroupRow::Band { depth, .. } => *depth,
        GroupRow::Task(_) => usize::MAX,
    };

    for at in 0..rows.len() {
        let here = depth_of(&rows[at]);
        if here == usize::MAX {
            continue;
        }
        let mut count = 0usize;
        let mut work = 0i64;
        let mut cost = 0.0f64;
        for row in rows.iter().skip(at + 1) {
            match row {
                GroupRow::Task(index) => {
                    count += 1;
                    if let Some(task) = project.tasks.get(*index) {
                        work += task.scheduled.work_minutes;
                        cost += task.scheduled.cost;
                    }
                }
                // A deeper band still sits inside this one, so keep counting.
                GroupRow::Band { depth, .. } if *depth > here => {}
                GroupRow::Band { .. } => break,
            }
        }
        if let GroupRow::Band { count: c, work_minutes: w, cost: k, .. } = &mut rows[at] {
            *c = count;
            *w = work;
            *k = cost;
        }
    }
}

/// One row as a scene lays it out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RowLayout {
    /// A group's band.
    Band { line: usize, y: f64, label: String, count: usize, work_minutes: i64, cost: f64, depth: usize },
    /// A task.
    Task {
        line: usize,
        y: f64,
        /// The task's row in the plan.
        index: usize,
        id: TaskId,
        outline_level: u32,
        summary: bool,
        collapsed: bool,
        milestone: bool,
    },
}

/// The rows with where each sits, `row_h` apart from the top.
pub fn row_layouts(project: &Project, rows: &[GroupRow], request: &RowRequest, row_h: f64) -> Vec<RowLayout> {
    rows.iter()
        .enumerate()
        .map(|(line, row)| {
            let y = line as f64 * row_h;
            match row {
                GroupRow::Band { label, count, work_minutes, cost, depth } => {
                    RowLayout::Band { line, y, label: label.clone(), count: *count, work_minutes: *work_minutes, cost: *cost, depth: *depth }
                }
                &GroupRow::Task(index) => {
                    let task = &project.tasks[index];
                    let summary = project.is_summary(index);
                    RowLayout::Task {
                        line,
                        y,
                        index,
                        id: task.id,
                        outline_level: task.outline_level as u32,
                        summary,
                        collapsed: summary && request.collapsed(project, index),
                        milestone: task.is_milestone(),
                    }
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Task;

    fn outlined() -> Project {
        let mut project = Project::blank(chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap());
        let mut summary = Task::new(1, "Phase", 0);
        summary.outline_level = 0;
        project.tasks.push(summary);
        for (id, name, done) in [(2, "Design", 100u8), (3, "Build", 0)] {
            let mut task = Task::new(id, name, 480);
            task.outline_level = 1;
            task.percent_complete = done;
            project.tasks.push(task);
        }
        project.tasks.push(Task::new(4, "Ship", 0));
        project
    }

    #[test]
    fn a_collapsed_summary_folds_its_rows_away() {
        let project = outlined();
        let mut request = RowRequest::default();
        assert_eq!(visible_rows(&project, &request), vec![0, 1, 2, 3]);
        request.collapsed = Some([1].into_iter().collect());
        assert_eq!(visible_rows(&project, &request), vec![0, 3]);
        request.hide_summaries = true;
        assert_eq!(visible_rows(&project, &request), vec![1, 2, 3]);
    }

    #[test]
    fn a_quick_filter_keeps_a_summary_while_anything_under_it_passes() {
        let project = outlined();
        let request = RowRequest { quick: TaskFilter::Incomplete, ..RowRequest::default() };
        assert_eq!(visible_rows(&project, &request), vec![0, 2, 3]);
    }

    #[test]
    fn rows_carry_their_line_and_outline() {
        let project = outlined();
        let request = RowRequest::default();
        let rows = layout_rows(&project, &request);
        let laid = row_layouts(&project, &rows, &request, 22.0);
        assert!(matches!(laid[0], RowLayout::Task { summary: true, y, .. } if y == 0.0));
        assert!(matches!(laid[2], RowLayout::Task { outline_level: 1, y, .. } if y == 44.0));
    }
}

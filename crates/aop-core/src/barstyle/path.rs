//! Project's Task Path: the selected task's predecessors and successors,
//! all the way back and forward, and which of them drive or are driven.

use serde::{Deserialize, Serialize};

use crate::model::{Link, Project};

/// Which parts of the path the Format tab's Task Path menu highlights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TaskPath {
    #[serde(default)]
    pub predecessors: bool,
    #[serde(default)]
    pub driving_predecessors: bool,
    #[serde(default)]
    pub successors: bool,
    #[serde(default)]
    pub driven_successors: bool,
}

impl TaskPath {
    pub fn is_none(&self) -> bool {
        *self == TaskPath::default()
    }
}

/// What a row is to the selected task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathRole {
    Selected,
    Predecessor,
    DrivingPredecessor,
    Successor,
    DrivenSuccessor,
}

/// The rows a link joins, as leaf or summary rows of the plan.
fn ends(project: &Project, link: &Link) -> Option<(usize, usize)> {
    Some((project.index_of(link.predecessor)?, project.index_of(link.successor)?))
}

/// Whether `link` is what places its successor, rather than a relationship
/// the successor meets anyway. The scheduler's own test, so a Task Path
/// highlight and the critical path agree on what drives what.
pub fn drives(project: &Project, link: &Link) -> bool {
    ends(project, link).is_some_and(|(pred, succ)| crate::schedule::is_driving(project, link, pred, succ))
}

/// Every row's part in the path of the task at `selected`, by row index.
/// Only the parts `show` asks for are marked; the selected row always is.
pub fn task_path(project: &Project, selected: usize, show: &TaskPath) -> Vec<Option<PathRole>> {
    let mut roles = vec![None; project.tasks.len()];
    if selected >= roles.len() {
        return roles;
    }
    // Back through predecessors and forward through successors, each walk
    // once for every link and once for the driving links only. The driving
    // mark wins where both reach a row.
    let walk = |backwards: bool, driving_only: bool| -> Vec<bool> {
        let mut seen = vec![false; project.tasks.len()];
        let mut stack = vec![selected];
        while let Some(at) = stack.pop() {
            let id = project.tasks[at].id;
            for link in &project.links {
                let (near, far) = if backwards { (link.successor, link.predecessor) } else { (link.predecessor, link.successor) };
                if near != id || (driving_only && !drives(project, link)) {
                    continue;
                }
                if let Some(next) = project.index_of(far)
                    && !seen[next]
                    && next != selected
                {
                    seen[next] = true;
                    stack.push(next);
                }
            }
        }
        seen
    };
    let mut mark = |reached: Vec<bool>, role: PathRole| {
        for (row, hit) in reached.into_iter().enumerate() {
            if hit {
                roles[row] = Some(role);
            }
        }
    };
    if show.predecessors {
        mark(walk(true, false), PathRole::Predecessor);
    }
    if show.driving_predecessors {
        mark(walk(true, true), PathRole::DrivingPredecessor);
    }
    if show.successors {
        mark(walk(false, false), PathRole::Successor);
    }
    if show.driven_successors {
        mark(walk(false, true), PathRole::DrivenSuccessor);
    }
    roles[selected] = Some(PathRole::Selected);
    roles
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(d: u32, h: u32) -> chrono::NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 3, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    /// A and B both lead into C; A is two days, B one, so A drives C and B
    /// only meets it. C leads into D.
    fn plan() -> Project {
        let mut p = Project::blank(at(2, 8));
        let a = p.push_task("A", 2 * 480);
        let b = p.push_task("B", 480);
        let c = p.push_task("C", 480);
        let d = p.push_task("D", 480);
        for (pred, succ) in [(a, c), (b, c), (c, d)] {
            p.links.push(Link { predecessor: pred, successor: succ, ..Default::default() });
        }
        crate::schedule::schedule(&mut p).expect("schedules");
        p
    }

    #[test]
    fn the_longer_lead_drives_and_the_shorter_only_meets() {
        let p = plan();
        assert!(drives(&p, &p.links[0]));
        assert!(!drives(&p, &p.links[1]));
        assert!(drives(&p, &p.links[2]));
    }

    #[test]
    fn the_path_reaches_every_way_it_was_asked_to() {
        let p = plan();
        let all = TaskPath { predecessors: true, successors: true, ..TaskPath::default() };
        let roles = task_path(&p, 2, &all);
        assert_eq!(roles, vec![Some(PathRole::Predecessor), Some(PathRole::Predecessor), Some(PathRole::Selected), Some(PathRole::Successor)]);
        let driving = TaskPath { predecessors: true, driving_predecessors: true, ..TaskPath::default() };
        let roles = task_path(&p, 3, &driving);
        assert_eq!(roles[0], Some(PathRole::DrivingPredecessor));
        assert_eq!(roles[1], Some(PathRole::Predecessor));
        assert_eq!(roles[2], Some(PathRole::DrivingPredecessor));
        let driven = TaskPath { driven_successors: true, ..TaskPath::default() };
        let roles = task_path(&p, 1, &driven);
        // B drives nothing, so nothing is driven by it.
        assert_eq!(roles, vec![None, Some(PathRole::Selected), None, None]);
    }
}

//! The Network Diagram: a box per task in columns by how long the chain of
//! predecessors in front of it is, so every link runs left to right, and the
//! links between the boxes.
//!
//! Positions are pixels from the diagram's top left, before any padding the
//! renderer puts around it.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::theme::Token;
use crate::{LinkType, Project, TaskId, format_duration};

/// Space between two columns of boxes, and between two boxes of a column.
pub const COL_GAP: f32 = 56.0;
pub const ROW_GAP: f32 = 26.0;
/// The padding the diagram is drawn inside.
pub const NETWORK_PAD: f32 = 22.0;

/// How the Network Diagram draws its boxes and links: the switches of
/// Project's Format tab for that view and the parts of its Layout dialog
/// that change the picture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkOptions {
    /// Summary tasks as boxes of their own (Format > Summary Tasks).
    pub show_summary: bool,
    /// Straight links rather than Project's default rectilinear ones.
    pub straight_links: bool,
    /// The link type and lag written on each link (Format > Link Labels).
    pub link_labels: bool,
    /// Boxes cut down to the ID and name (Format > Collapse Boxes).
    pub collapsed: bool,
    /// A diagonal through a started box and a cross through a finished one
    /// (Format > Progress Marks).
    pub progress_marks: bool,
}

impl Default for NetworkOptions {
    fn default() -> Self {
        Self { show_summary: false, straight_links: false, link_labels: false, collapsed: false, progress_marks: true }
    }
}

/// The size of a box, by the view and the options: Project's standard box,
/// its Descriptive Network box with every field labelled, or a collapsed box
/// with only the ID and name.
pub fn box_size(descriptive: bool, collapsed: bool) -> (f32, f32) {
    match (collapsed, descriptive) {
        (true, _) => (150.0, 30.0),
        (false, true) => (210.0, 118.0),
        (false, false) => (176.0, 76.0),
    }
}

/// A link between two boxes, by their places in `NetworkLayout::nodes`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NetLink {
    pub from: usize,
    pub to: usize,
    pub kind: LinkType,
    pub lag_minutes: i64,
}

/// Where each box goes, in columns and rows, so the one layout serves every
/// box size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetworkLayout {
    /// Task row, column and row of each box.
    pub nodes: Vec<(usize, usize, usize)>,
    pub links: Vec<NetLink>,
    pub columns: usize,
    pub rows: usize,
    pub options: NetworkOptions,
}

/// Place every box.
pub fn network_layout(project: &Project, options: NetworkOptions) -> NetworkLayout {
    let leaves: Vec<usize> = (0..project.tasks.len()).filter(|&i| !project.is_summary(i)).collect();

    // Column = longest chain of predecessors, so dependencies always run left
    // to right. Relaxing repeatedly is enough for the sizes a plan reaches.
    let mut depth: HashMap<TaskId, usize> = leaves.iter().map(|&i| (project.tasks[i].id, 0usize)).collect();
    for _ in 0..leaves.len().min(200) {
        let mut changed = false;
        for link in &project.links {
            let Some(&pred) = depth.get(&link.predecessor) else {
                continue;
            };
            if let Some(succ) = depth.get_mut(&link.successor)
                && *succ < pred + 1
            {
                *succ = pred + 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // A summary's box stands at the head of its subtasks, as Project places
    // it, in the column of the earliest of them.
    let mut shown: Vec<usize> = leaves.clone();
    if options.show_summary {
        for index in 0..project.tasks.len() {
            if project.is_summary(index) {
                let column = project
                    .descendants(index)
                    .filter_map(|i| depth.get(&project.tasks[i].id).copied())
                    .min()
                    .unwrap_or(0);
                depth.insert(project.tasks[index].id, column);
            }
        }
        shown = (0..project.tasks.len()).collect();
    }

    let mut per_column: HashMap<usize, usize> = HashMap::new();
    let mut placed: HashMap<TaskId, usize> = HashMap::new();
    let mut nodes = Vec::with_capacity(shown.len());
    for &index in &shown {
        let task = &project.tasks[index];
        let column = depth.get(&task.id).copied().unwrap_or(0);
        let row = per_column.entry(column).or_insert(0);
        placed.insert(task.id, nodes.len());
        nodes.push((index, column, *row));
        *row += 1;
    }

    let links = project
        .links
        .iter()
        .filter_map(|link| {
            Some(NetLink {
                from: *placed.get(&link.predecessor)?,
                to: *placed.get(&link.successor)?,
                kind: link.kind,
                lag_minutes: link.lag_minutes,
            })
        })
        .collect();
    let columns = nodes.iter().map(|n| n.1 + 1).max().unwrap_or(0);
    let rows = per_column.values().copied().max().unwrap_or(0);
    NetworkLayout { nodes, links, columns, rows, options }
}

/// What a link's label says: its type, and its lag when it has one.
pub fn link_label(kind: LinkType, lag_minutes: i64) -> String {
    match lag_minutes {
        0 => kind.code().to_string(),
        lag if lag > 0 => format!("{} +{}", kind.code(), format_duration(lag)),
        lag => format!("{} -{}", kind.code(), format_duration(-lag)),
    }
}

/// The box's top left corner at a column and row.
pub fn place(column: usize, row: usize, (node_w, node_h): (f32, f32)) -> (f32, f32) {
    (column as f32 * (node_w + COL_GAP), row as f32 * (node_h + ROW_GAP))
}

/// How big the diagram is, padding aside.
pub fn extent(layout: &NetworkLayout, (node_w, node_h): (f32, f32)) -> (f32, f32) {
    (
        (layout.columns as f32 * (node_w + COL_GAP)).max(400.0) + 40.0,
        (layout.rows as f32 * (node_h + ROW_GAP)).max(300.0) + 40.0,
    )
}

/// A link's line from the right of one box to the left of the next, its
/// arrow head's point, and where its label is written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetRoute {
    pub points: Vec<(f32, f32)>,
    pub head: (f32, f32),
    pub label_at: (f32, f32),
}

/// Route one link: straight, or Project's rectilinear elbow through the
/// middle of the gap.
pub fn route(from: (f32, f32), to: (f32, f32), (node_w, node_h): (f32, f32), straight: bool) -> NetRoute {
    let (sx, sy, ex, ey) = (from.0 + node_w, from.1 + node_h / 2.0, to.0, to.1 + node_h / 2.0);
    let mid = (sx + ex) / 2.0;
    let points = if straight { vec![(sx, sy), (ex, ey)] } else { vec![(sx, sy), (mid, sy), (mid, ey), (ex, ey)] };
    let label_at = if straight { (mid, (sy + ey) / 2.0) } else { (mid, ey) };
    NetRoute { points, head: (ex, ey), label_at }
}

/// How a box is drawn, by Project's Box Styles: a milestone's is round
/// cornered and heavy, a summary's has a heavy top, any other a heavy left
/// edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxKind {
    Plain,
    Summary,
    Milestone,
}

/// One box, ready to draw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetBox {
    pub task: usize,
    pub x: f32,
    pub y: f32,
    pub kind: BoxKind,
    pub critical: bool,
    /// The box's border.
    pub edge: Token,
    pub title: String,
    /// The lines under the title: each a left text and, on a standard box,
    /// a right one.
    pub lines: Vec<(String, Option<String>)>,
    /// Percent complete, for the progress marks; zero when they are off.
    pub progress: u8,
}

/// One link, ready to draw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetLine {
    pub from: usize,
    pub to: usize,
    pub route: NetRoute,
    /// Empty unless Link Labels is on.
    pub label: String,
}

/// The whole diagram.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetworkScene {
    pub options: NetworkOptions,
    pub descriptive: bool,
    pub box_w: f32,
    pub box_h: f32,
    pub width: f32,
    pub height: f32,
    pub padding: f32,
    pub boxes: Vec<NetBox>,
    pub links: Vec<NetLine>,
}

/// Lay the diagram out and write every box.
pub fn network_scene(project: &Project, options: NetworkOptions, descriptive: bool, show_critical: bool, date_pattern: &str) -> NetworkScene {
    let layout = network_layout(project, options);
    let size = box_size(descriptive, options.collapsed);
    let (width, height) = extent(&layout, size);
    let date = |at: chrono::NaiveDateTime| at.format(date_pattern).to_string();
    let names = |index: usize| -> String {
        project.tasks[index]
            .assignments
            .iter()
            .filter_map(|a| project.resource(a.resource).map(|r| r.name.clone()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let boxes = layout
        .nodes
        .iter()
        .filter_map(|&(index, column, row)| {
            let task = project.tasks.get(index)?;
            let (x, y) = place(column, row, size);
            let critical = show_critical && crate::issues::shows_as_critical(project, index);
            let kind = if task.is_milestone() {
                BoxKind::Milestone
            } else if project.is_summary(index) {
                BoxKind::Summary
            } else {
                BoxKind::Plain
            };
            let title = if options.collapsed { format!("{}  {}", index + 1, task.name) } else { task.name.clone() };
            let s = &task.scheduled;
            let lines = if options.collapsed {
                Vec::new()
            } else if descriptive {
                vec![
                    (format!("Start: {}", date(s.start)), None),
                    (format!("Finish: {}", date(s.finish)), None),
                    (format!("Duration: {}", format_duration(s.duration_minutes)), None),
                    (format!("Complete: {}%", task.percent_complete), None),
                    (format!("Resources: {}", names(index)), None),
                    (format!("ID: {}", index + 1), None),
                ]
            } else {
                vec![
                    (format!("Start: {}", date(s.start)), Some(format!("ID: {}", index + 1))),
                    (format!("Finish: {}", date(s.finish)), Some(format!("Dur: {}", format_duration(s.duration_minutes)))),
                    (format!("Res: {}", names(index)), None),
                ]
            };
            Some(NetBox {
                task: index,
                x,
                y,
                kind,
                critical,
                edge: if critical { Token::BarCriticalEdge } else { Token::BarEdge },
                title,
                lines,
                progress: if options.progress_marks { task.percent_complete } else { 0 },
            })
        })
        .collect();
    let links = layout
        .links
        .iter()
        .filter_map(|link| {
            let (from, to) = (layout.nodes.get(link.from)?, layout.nodes.get(link.to)?);
            Some(NetLine {
                from: from.0,
                to: to.0,
                route: route(place(from.1, from.2, size), place(to.1, to.2, size), size, options.straight_links),
                label: if options.link_labels { link_label(link.kind, link.lag_minutes) } else { String::new() },
            })
        })
        .collect();
    NetworkScene { options, descriptive, box_w: size.0, box_h: size.1, width, height, padding: NETWORK_PAD, boxes, links }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Link, Task};

    fn chain() -> Project {
        let mut project = Project::blank(chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap());
        for (id, name) in [(1, "A"), (2, "B"), (3, "C")] {
            project.tasks.push(Task::new(id, name, 480));
        }
        project.links.push(Link { predecessor: 1, successor: 2, ..Link::default() });
        project.links.push(Link { predecessor: 2, successor: 3, lag_minutes: 480, ..Link::default() });
        project
    }

    #[test]
    fn links_run_left_to_right() {
        let layout = network_layout(&chain(), NetworkOptions::default());
        assert_eq!(layout.nodes, vec![(0, 0, 0), (1, 1, 0), (2, 2, 0)]);
        assert_eq!((layout.columns, layout.rows), (3, 1));
    }

    #[test]
    fn an_elbow_turns_in_the_middle_of_the_gap() {
        let size = box_size(false, false);
        let r = route(place(0, 0, size), place(1, 0, size), size, false);
        assert_eq!(r.points, vec![(176.0, 38.0), (204.0, 38.0), (204.0, 38.0), (232.0, 38.0)]);
        assert_eq!(r.head, (232.0, 38.0));
    }

    #[test]
    fn a_scene_writes_each_box_and_labels_lags() {
        let options = NetworkOptions { link_labels: true, ..NetworkOptions::default() };
        let scene = network_scene(&chain(), options, false, false, "%d/%m/%y");
        assert_eq!(scene.boxes.len(), 3);
        assert_eq!(scene.boxes[0].lines[0].1.as_deref(), Some("ID: 1"));
        assert_eq!(scene.links[0].label, "FS");
        assert!(scene.links[1].label.starts_with("FS +"));
    }
}

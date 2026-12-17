//! Where each bar sits, which links cross which rows, and the route an
//! arrow takes from one bar to another.
//!
//! The bar geometry is indexed by task id so an arrow can find both of its
//! ends without a search, and the links are filed by the rows they cross so
//! a pane scrolled to the middle of a long plan asks for a windowful of them
//! rather than walking every link in the plan.

use serde::{Deserialize, Serialize};

use super::scale::ROW_H;
use super::window::RowWindow;
use crate::draw::Placement;
use crate::{Link, LinkType, Project, TaskId};

/// A bar's ends and the y of its middle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarBox {
    pub left: f64,
    pub right: f64,
    pub mid: f64,
}

/// Where each task's bar was drawn, indexed by the task's own id.
///
/// A dense table, not a hash map. Ids come off a counter and are never reused
/// within a plan, so an id already is an index and hashing it buys nothing.
/// On a plan of a hundred and fifty thousand tasks, filling two hash maps was
/// three quarters of the time the whole layout took; filling two vectors is a
/// pass over the rows and no hashing at all.
///
/// The cost is one slot per id ever issued rather than one per task. A plan
/// that has had rows deleted carries the gaps. That is the right trade at
/// this size and it is worth knowing it is being made.
#[derive(Debug, Default, PartialEq)]
pub struct BarBoxes {
    slots: Vec<Option<BarBox>>,
}

impl BarBoxes {
    pub fn with_room_for(bound: usize) -> Self {
        BarBoxes { slots: vec![None; bound] }
    }

    pub fn set(&mut self, id: TaskId, at: BarBox) {
        if let Some(slot) = self.slots.get_mut(id as usize) {
            *slot = Some(at);
        }
    }

    pub fn get(&self, id: TaskId) -> Option<&BarBox> {
        self.slots.get(id as usize).and_then(Option::as_ref)
    }

    /// How many tasks actually have geometry.
    pub fn len(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_some()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Which line each task sits on, indexed the same way.
///
/// `NOT_DRAWN` rather than an `Option`, so the table is a flat run of `u32`
/// and a plan's worth of it stays in cache while the link index is built.
#[derive(Debug, Default, PartialEq)]
pub struct TaskLines {
    slots: Vec<u32>,
}

impl TaskLines {
    const NOT_DRAWN: u32 = u32::MAX;

    pub fn with_room_for(bound: usize) -> Self {
        TaskLines { slots: vec![Self::NOT_DRAWN; bound] }
    }

    pub fn set(&mut self, id: TaskId, line: usize) {
        if let Some(slot) = self.slots.get_mut(id as usize) {
            *slot = line as u32;
        }
    }

    pub fn get(&self, id: TaskId) -> Option<usize> {
        match self.slots.get(id as usize) {
            Some(&line) if line != Self::NOT_DRAWN => Some(line as usize),
            _ => None,
        }
    }
}

/// One past the highest task id the plan has issued.
///
/// The tables are sized from this rather than from the task count, because an
/// id is only an index into them while every id is inside them.
pub fn id_bound(project: &Project) -> usize {
    project.tasks.iter().map(|task| task.id).max().unwrap_or(0) as usize + 1
}

/// How far apart two rows can be before a link between them stops being filed
/// under the higher of the two and is simply looked at every frame instead.
///
/// The index files a link under its top row, so a query has to look back as
/// far as the longest filed link reaches. That is cheap while links are local,
/// which nearly all of them are. One link from the first row of the plan to
/// the last would otherwise make every query walk the whole thing, so links
/// that long are kept in a list of their own and looked at in full.
pub const LONG_LINK: usize = 512;

/// Which links cross which rows.
///
/// Held the way a sparse matrix is. `starts` has one entry per row plus a
/// sentinel, and `starts[line]..starts[line + 1]` is that row's stretch of
/// `filed`; the rows are contiguous, so the whole window is one slice rather
/// than a walk over its rows. Built by counting sort, which is one pass to
/// count and one to place.
#[derive(Debug, Default, PartialEq)]
pub struct LinkIndex {
    starts: Vec<u32>,
    /// `(link, bottom row)`, grouped by top row.
    filed: Vec<(u32, u32)>,
    /// `(link, top row, bottom row)` for the links that reach too far to file.
    long: Vec<(u32, u32, u32)>,
    /// The longest reach among the filed links.
    reach: usize,
}

impl LinkIndex {
    /// File every link that has both ends on a drawn row.
    ///
    /// A link to a task that is filtered out, collapsed into a summary or
    /// simply not in this report is dropped here rather than being rejected
    /// once per frame for the life of the view.
    pub fn build(links: &[Link], lines: &TaskLines, rows: usize) -> Self {
        let mut short: Vec<(u32, u32, u32)> = Vec::new();
        let mut long: Vec<(u32, u32, u32)> = Vec::new();
        let mut reach = 0usize;

        for (index, link) in links.iter().enumerate() {
            let (Some(a), Some(b)) = (lines.get(link.predecessor), lines.get(link.successor)) else {
                continue;
            };
            let (low, high) = if a <= b { (a, b) } else { (b, a) };
            if high - low > LONG_LINK {
                long.push((index as u32, low as u32, high as u32));
            } else {
                reach = reach.max(high - low);
                short.push((index as u32, low as u32, high as u32));
            }
        }

        // Count into `starts[line + 1]` so the prefix sum below leaves each
        // row's own offset in `starts[line]`, with the sentinel at the end.
        let mut starts = vec![0u32; rows + 1];
        for &(_, low, _) in &short {
            starts[low as usize + 1] += 1;
        }
        for line in 1..starts.len() {
            starts[line] += starts[line - 1];
        }

        let mut cursor = starts.clone();
        let mut filed = vec![(0u32, 0u32); short.len()];
        for &(index, low, high) in &short {
            let slot = &mut cursor[low as usize];
            filed[*slot as usize] = (index, high);
            *slot += 1;
        }

        LinkIndex { starts, filed, long, reach }
    }

    /// How many links are filed by row, and how many reach too far to file.
    pub fn counts(&self) -> (usize, usize) {
        (self.filed.len(), self.long.len())
    }

    /// The links whose span touches `window`, in the plan's own order within
    /// each row: the filed links out of one slice, then the few that reach
    /// past `LONG_LINK` rows, asked one by one.
    pub fn crossing(&self, window: RowWindow) -> impl Iterator<Item = usize> + '_ {
        let rows = self.starts.len().saturating_sub(1);
        let from = window.first.saturating_sub(self.reach);
        let to = window.end.min(rows);
        let slice = if from < to {
            &self.filed[self.starts[from] as usize..self.starts[to] as usize]
        } else {
            &self.filed[0..0]
        };
        let first = window.first as u32;

        slice
            .iter()
            .filter(move |(_, high)| *high >= first)
            .map(|(index, _)| *index as usize)
            .chain(
                self.long
                    .iter()
                    .filter(move |(_, low, high)| window.spans(*low as usize, *high as usize))
                    .map(|(index, _, _)| *index as usize),
            )
    }
}

/// The legs that paint an elbow through a list of corners.
///
/// Each leg is a box one pixel across. A stroke straddles the line it is drawn
/// on, so the box is pulled back half a pixel to sit where the stroke sat, and
/// it is stretched half a pixel into each corner it shares with the next leg,
/// so a join leaves no notch. The free ends are left alone: a stroke ends
/// flush at its last point and so does this.
pub fn elbow_runs(corners: &[(f64, f64)]) -> Vec<Placement> {
    corners
        .windows(2)
        .enumerate()
        .map(|(leg, pair)| {
            let ((x1, y1), (x2, y2)) = (pair[0], pair[1]);
            let back = if leg == 0 { 0.0 } else { 0.5 };
            let on = if leg + 2 == corners.len() { 0.0 } else { 0.5 };
            if (y2 - y1).abs() < (x2 - x1).abs() {
                let (from, to) = if x1 <= x2 { (x1 - back, x2 + on) } else { (x2 - on, x1 + back) };
                Placement { x: from, y: y1 - 0.5, w: to - from, h: 1.0 }
            } else {
                let (from, to) = if y1 <= y2 { (y1 - back, y2 + on) } else { (y2 - on, y1 + back) };
                Placement { x: x1 - 0.5, y: from, w: 1.0, h: to - from }
            }
        })
        .collect()
}

/// The x a link leaves its predecessor at and the x it reaches its successor
/// at, by the link's type.
fn link_ends(from: &BarBox, to: &BarBox, kind: LinkType) -> (f64, f64) {
    match kind {
        LinkType::FS => (from.right, to.left),
        LinkType::SS => (from.left, to.left),
        LinkType::FF => (from.right, to.right),
        LinkType::SF => (from.left, to.right),
    }
}

/// The two ends of a straight link, as Project's Layout dialog draws one.
pub fn straight_link(boxes: &BarBoxes, link: &Link) -> Option<((f64, f64), (f64, f64))> {
    let from = boxes.get(link.predecessor)?;
    let to = boxes.get(link.successor)?;
    let (start_x, end_x) = link_ends(from, to, link.kind);
    Some(((start_x, from.mid), (end_x, to.mid)))
}

/// An arrow's route: the corners of its line in order, where its head
/// is, and whether the head points down rather than along the line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArrowRoute {
    pub points: Vec<(f64, f64)>,
    pub head: (f64, f64),
    pub head_down: bool,
}

/// Route an elbow from one bar to another, as corners.
pub fn elbow_route(boxes: &BarBoxes, predecessor: TaskId, successor: TaskId, kind: LinkType) -> Option<ArrowRoute> {
    let from = boxes.get(predecessor)?;
    let to = boxes.get(successor)?;

    let (start_x, end_x) = link_ends(from, to, kind);
    let (y1, y2) = (from.mid, to.mid);
    let stub = 7.0;
    let approach = if matches!(kind, LinkType::FF | LinkType::SF) { -stub } else { stub };

    // The two ends meet at the same instant, which is what a milestone handing
    // straight on to the next task looks like. A plain drop reads far better
    // than an elbow that jogs sideways and back for no reason.
    if (end_x - start_x).abs() < 1.0 {
        return Some(ArrowRoute { points: vec![(start_x, y1), (start_x, y2 - 6.0)], head: (start_x, y2 - 6.0), head_down: true });
    }

    // The straightforward case: the successor sits clear of the predecessor.
    if (approach > 0.0 && end_x >= start_x + stub) || (approach < 0.0 && end_x <= start_x - stub) {
        let corner = end_x - approach;
        return Some(ArrowRoute {
            points: vec![(start_x, y1), (corner, y1), (corner, y2), (end_x, y2)],
            head: (end_x, y2),
            head_down: false,
        });
    }

    // Otherwise the successor starts before the predecessor ends, so the line
    // has to double back. Run it between the two rows rather than through them.
    let between = y1 + ROW_H / 2.0;
    let out = start_x + approach;
    Some(ArrowRoute {
        points: vec![(start_x, y1), (out, y1), (out, between), (end_x, between), (end_x, y2 - 6.0)],
        head: (end_x, y2 - 6.0),
        head_down: true,
    })
}

/// Route an elbow from one bar to another. Returns the legs to paint as one
/// pixel boxes, the arrow head position, and whether the head points down
/// rather than right.
pub fn arrow_path(boxes: &BarBoxes, predecessor: TaskId, successor: TaskId, kind: LinkType) -> Option<(Vec<Placement>, f64, f64, bool)> {
    let route = elbow_route(boxes, predecessor, successor, kind)?;
    Some((elbow_runs(&route.points), route.head.0, route.head.1, route.head_down))
}

/// The arrow head's outline: a small triangle pointing down onto the bar, or
/// along the line into it.
pub fn arrow_head(head: (f64, f64), down: bool) -> [(f64, f64); 3] {
    let (x, y) = head;
    if down {
        [(x - 3.0, y), (x + 3.0, y), (x, y + 5.0)]
    } else {
        [(x - 5.0, y - 3.0), (x, y), (x - 5.0, y + 3.0)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxes(spans: &[(TaskId, f64, f64, usize)]) -> BarBoxes {
        let mut out = BarBoxes::with_room_for(16);
        for &(id, left, right, line) in spans {
            out.set(id, BarBox { left, right, mid: line as f64 * ROW_H + ROW_H / 2.0 });
        }
        out
    }

    #[test]
    fn a_clear_finish_to_start_is_one_elbow_into_the_successor() {
        let b = boxes(&[(1, 0.0, 50.0, 0), (2, 80.0, 120.0, 1)]);
        let route = elbow_route(&b, 1, 2, LinkType::FS).unwrap();
        assert_eq!(route.points, vec![(50.0, 11.0), (73.0, 11.0), (73.0, 33.0), (80.0, 33.0)]);
        assert_eq!(route.head, (80.0, 33.0));
        assert!(!route.head_down);
    }

    #[test]
    fn an_overlapping_successor_is_reached_from_between_the_rows() {
        let b = boxes(&[(1, 0.0, 50.0, 0), (2, 20.0, 120.0, 1)]);
        let route = elbow_route(&b, 1, 2, LinkType::FS).unwrap();
        assert_eq!(route.points[2], (57.0, 22.0));
        assert_eq!(route.head, (20.0, 27.0));
        assert!(route.head_down);
    }

    #[test]
    fn ends_meeting_at_one_instant_drop_straight_down() {
        let b = boxes(&[(1, 0.0, 50.0, 0), (2, 50.0, 90.0, 2)]);
        let route = elbow_route(&b, 1, 2, LinkType::FS).unwrap();
        assert_eq!(route.points.len(), 2);
        assert!(route.head_down);
        let (runs, ..) = arrow_path(&b, 1, 2, LinkType::FS).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].x, 49.5);
    }

    #[test]
    fn the_index_finds_a_link_crossing_a_window_it_starts_above() {
        let links = vec![Link { predecessor: 1, successor: 2, kind: LinkType::FS, lag_minutes: 0, ..Link::default() }];
        let mut lines = TaskLines::with_room_for(4);
        lines.set(1, 0);
        lines.set(2, 9);
        let index = LinkIndex::build(&links, &lines, 10);
        assert_eq!(index.crossing(RowWindow { first: 4, end: 6 }).collect::<Vec<_>>(), vec![0]);
        assert!(index.crossing(RowWindow { first: 10, end: 10 }).next().is_none());
    }
}

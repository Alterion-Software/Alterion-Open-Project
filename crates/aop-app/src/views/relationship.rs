//! The Relationship Diagram: the selected task with its predecessors and
//! successors as boxes.
//!
//! Owned by the interactive views work (Package 4 in `docs/MSP-PARITY.md`),
//! as is the Descriptive Network Diagram, which `views::network` draws with
//! labelled boxes of its own.
//!
//! As in Project, the selected task sits in the middle, every task it
//! depends on to its left and every task depending on it to its right, each
//! link labelled with its type and lag. Clicking a box selects that task, so
//! the diagram walks the chain one step at a time.

use gpui::{Context, PathBuilder, Window, canvas, div, point, prelude::*, px, relative};

use aop_core::{LinkType, Project, format_duration};

use crate::state::{Dialog, Edit, format_date};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

const BOX_W: f32 = 200.0;
const BOX_H: f32 = 66.0;
const GAP_X: f32 = 90.0;
const GAP_Y: f32 = 16.0;
const PAD: f32 = 24.0;

/// One neighbour of the task in the middle: its row and the link to it.
#[derive(Debug, Clone, PartialEq)]
struct Neighbour {
    row: usize,
    kind: LinkType,
    lag_minutes: i64,
}

/// The selected task's predecessors and successors, in plan order.
fn neighbours(project: &Project, row: usize) -> (Vec<Neighbour>, Vec<Neighbour>) {
    let Some(id) = project.tasks.get(row).map(|t| t.id) else {
        return (Vec::new(), Vec::new());
    };
    let row_of = |task| project.tasks.iter().position(|t| t.id == task);
    let mut before: Vec<Neighbour> = project
        .links
        .iter()
        .filter(|l| l.successor == id)
        .filter_map(|l| Some(Neighbour { row: row_of(l.predecessor)?, kind: l.kind, lag_minutes: l.lag_minutes }))
        .collect();
    let mut after: Vec<Neighbour> = project
        .links
        .iter()
        .filter(|l| l.predecessor == id)
        .filter_map(|l| Some(Neighbour { row: row_of(l.successor)?, kind: l.kind, lag_minutes: l.lag_minutes }))
        .collect();
    before.sort_by_key(|n| n.row);
    after.sort_by_key(|n| n.row);
    (before, after)
}

/// The top of box `index` of `count` stacked in a column `height` tall, so
/// each column is centred on the middle box.
fn stack_y(index: usize, count: usize, height: f32) -> f32 {
    let column = count as f32 * BOX_H + count.saturating_sub(1) as f32 * GAP_Y;
    (height - column) / 2.0 + index as f32 * (BOX_H + GAP_Y)
}

/// A link drawn between two boxes: where it leaves, where it arrives, and
/// its label.
type LinkLine = ((f32, f32), (f32, f32), String);

pub struct RelationshipView {
    shared: Shared,
}

impl RelationshipView {
    pub fn new(shared: &Shared, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The diagram follows the selection, which lives in the state.
        cx.observe(&shared.state, |_, _, cx| cx.notify()).detach();
        Self { shared: shared.clone() }
    }
}

impl Render for RelationshipView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let s = self.shared.state.read(cx);
        let Some(row) = s.primary().filter(|row| *row < s.project.tasks.len()) else {
            return crate::views::empty_state("Select a task to see what it depends on and what depends on it.", c)
                .bg(c.surface)
                .into_any_element();
        };
        let project = &s.project;
        let (before, after) = neighbours(project, row);
        let tallest = before.len().max(after.len()).max(1);
        let height = tallest as f32 * (BOX_H + GAP_Y) + 2.0 * PAD;
        let width = 3.0 * BOX_W + 2.0 * GAP_X + 2.0 * PAD;
        let (left_x, mid_x, right_x) = (PAD, PAD + BOX_W + GAP_X, PAD + 2.0 * (BOX_W + GAP_X));
        let mid_y = stack_y(0, 1, height);

        let card = |task_row: usize, x: f32, y: f32, centre: bool| {
            let task = &project.tasks[task_row];
            let critical = aop_core::issues::shows_as_critical(project, task_row);
            let state = self.shared.state.clone();
            div()
                .id(("rel-box", task_row))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(BOX_W))
                .h(px(BOX_H))
                .px(px(8.0))
                .py(px(5.0))
                .border_1()
                .border_l_3()
                .border_color(if critical { c.bar_critical_edge } else { c.bar_edge })
                .rounded(px(3.0))
                .bg(if centre { c.selection } else { c.surface })
                .text_size(px(10.0))
                .line_height(relative(1.45))
                .overflow_hidden()
                .cursor_pointer()
                .on_click(move |event, _, cx| {
                    state.edit(cx, |s| {
                        s.select(task_row);
                        if event.click_count() >= 2 {
                            s.dialog = Some(Dialog::TaskInformation(task_row));
                        }
                    })
                })
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(c.ink).truncate().child(task.name.clone()))
                .child(div().text_color(c.ink_soft).child(format!("ID {}   {}", task_row + 1, format_duration(task.scheduled.duration_minutes))))
                .child(
                    div()
                        .text_color(c.ink_soft)
                        .child(format!("{} to {}", format_date(task.scheduled.start), format_date(task.scheduled.finish))),
                )
        };

        let mut boxes = vec![card(row, mid_x, mid_y, true).into_any_element()];
        // Each link as its two ends and its label.
        let mut lines: Vec<LinkLine> = Vec::new();
        for (i, n) in before.iter().enumerate() {
            let y = stack_y(i, before.len(), height);
            boxes.push(card(n.row, left_x, y, false).into_any_element());
            lines.push(((left_x + BOX_W, y + BOX_H / 2.0), (mid_x, mid_y + BOX_H / 2.0), crate::views::link_label(n.kind, n.lag_minutes)));
        }
        for (i, n) in after.iter().enumerate() {
            let y = stack_y(i, after.len(), height);
            boxes.push(card(n.row, right_x, y, false).into_any_element());
            lines.push(((mid_x + BOX_W, mid_y + BOX_H / 2.0), (right_x, y + BOX_H / 2.0), crate::views::link_label(n.kind, n.lag_minutes)));
        }
        let colour = c.link_arrow;
        let ink = c.ink_soft;
        let links = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                for ((sx, sy), (ex, ey), label) in &lines {
                    let mid = (sx + ex) / 2.0;
                    let mut line = PathBuilder::stroke(px(1.2));
                    line.move_to(point(px(ox + sx), px(oy + sy)));
                    line.line_to(point(px(ox + mid), px(oy + sy)));
                    line.line_to(point(px(ox + mid), px(oy + ey)));
                    line.line_to(point(px(ox + ex), px(oy + ey)));
                    if let Ok(path) = line.build() {
                        window.paint_path(path, colour);
                    }
                    let mut head = PathBuilder::fill();
                    head.move_to(point(px(ox + ex - 6.0), px(oy + ey - 3.5)));
                    head.line_to(point(px(ox + ex - 6.0), px(oy + ey + 3.5)));
                    head.line_to(point(px(ox + ex), px(oy + ey)));
                    head.close();
                    if let Ok(path) = head.build() {
                        window.paint_path(path, colour);
                    }
                    crate::views::paint_label(label.clone(), (ox + mid + 4.0, oy + ey - 4.0), 9.0, ink, 0.0, window, cx);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let note = match (before.is_empty(), after.is_empty()) {
            (true, true) => "This task has no predecessors and no successors.",
            (true, false) => "Nothing comes before this task.",
            (false, true) => "Nothing depends on this task.",
            (false, false) => "Click a box to move along the chain. Double-click it for Task Information.",
        };
        div()
            .id("relationship-pane")
            .size_full()
            .overflow_scroll()
            .bg(c.bg)
            .child(div().px(px(PAD)).pt(px(12.0)).text_size(px(11.0)).text_color(c.ink_soft).child(note))
            .child(div().relative().w(px(width)).h(px(height)).child(links).children(boxes))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_shows_what_it_waits_for_and_what_waits_for_it() {
        let mut state = crate::state::AppState::new();
        let a = state.append_task("Dig");
        let b = state.append_task("Pour");
        let c = state.append_task("Cure");
        let (ida, idb) = (state.project.tasks[a].id, state.project.tasks[b].id);
        state.set_link(b, ida, LinkType::FS, 0);
        state.set_link(c, idb, LinkType::SS, 480);
        let (before, after) = neighbours(&state.project, b);
        assert_eq!(before, vec![Neighbour { row: a, kind: LinkType::FS, lag_minutes: 0 }]);
        assert_eq!(after, vec![Neighbour { row: c, kind: LinkType::SS, lag_minutes: 480 }]);
    }

    #[test]
    fn columns_are_centred_on_the_middle_box() {
        let height = 3.0 * (BOX_H + GAP_Y) + 2.0 * PAD;
        let middle = stack_y(0, 1, height);
        let three: Vec<f32> = (0..3).map(|i| stack_y(i, 3, height)).collect();
        assert!((three[1] - middle).abs() < 0.01);
    }
}

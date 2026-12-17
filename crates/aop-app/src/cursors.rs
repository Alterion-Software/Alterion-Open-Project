//! Other people's pointers, drawn over the table and the chart.
//!
//! Positions travel in plan coordinates and never in pixels. Everybody has a
//! different window, a different zoom and a different scroll offset, so a pixel
//! position drawn on somebody else's screen points at the wrong thing. What
//! goes on the wire is what the pointer is *over*: a row and a column in the
//! table, a row and a distance along the timescale in the chart.
//!
//! ```text
//!   mine                     the wire                    theirs
//!   ----                     --------                    ------
//!   pointer over a cell  ->  Table { row, column }   ->  their column widths
//!   pointer over canvas  ->  Chart { row, minutes }  ->  their zoom and scale
//! ```
//!
//! **Where the overlay lives, and why that is the whole trick.** Each overlay
//! is an absolutely positioned box written in its pane's own content
//! coordinates: the first pixel of the first row is (0, 0). The pane puts the
//! box where its rows are, shifted by the same scroll offsets, so these move
//! with everything else: nothing here reads a scroll offset, and nothing has
//! to be told when one changes.
//!
//! **A pointer on a row that is not on screen is not drawn.** Two ways that
//! happens, and both end the same way. A row scrolled out of the pane is
//! clipped by the pane, because the overlay is inside it. A row this copy is
//! not showing at all, because it is collapsed under a summary or filtered
//! out, has no line to be drawn on and is skipped. Neither invents an edge
//! marker: an arrow pinned to the top of the pane would say somebody is at the
//! top of the pane, and they are not.
//!
//! Nothing here takes a click. No box in the overlay has an id or a listener,
//! so none of them gets a hitbox, and a pointer sitting over a cell never
//! stops that cell being edited.
//!
//! PORT: from dioxus-ref/src/cursors.rs. Called by `grid` over the table body
//! and by `gantt` over the chart body.

use gpui::{
    Div, Hsla, ParentElement as _, PathBuilder, SharedString, StyledImage as _, canvas, div, img,
    point, prelude::*, px,
};

use aop_core::grouping::GroupRow;

use crate::cloud::live::{Cell, Peer, Pointer};
use crate::cloud::{Account, oauth};
use crate::gantt::ROW_H;
use crate::state::AppState;

/// How far from the pointer's tip the label sits.
///
/// Down and to the right, so the label never covers what the pointer is
/// pointing at, which is the only reason the pointer is worth drawing.
const LABEL_OFFSET: (f64, f64) = (13.0, 15.0);

/// A colour for a subject, the same one everywhere and every time.
///
/// Derived rather than assigned, because assigning would mean agreeing: a
/// server handing out colours would have to keep them, reissue them on a
/// reconnect and reconcile two clients that joined at once. A hash of the
/// subject needs none of that and gives the same answer on every machine.
///
/// FNV-1a rather than the standard library's hasher, and that is not a detail.
/// `DefaultHasher` is seeded differently in every process, so the same person
/// would be a different colour in every copy of the application, which is the
/// one thing this must not be.
fn hue_for(subject: &str) -> u16 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in subject.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (hash % 360) as u16
}

/// The colour a peer is drawn in.
///
/// Fixed saturation and lightness so every peer is equally readable and no
/// hash lands on something that disappears into either theme.
pub fn hsla_for(subject: &str) -> Hsla {
    gpui::hsla(hue_for(subject) as f32 / 360.0, 0.62, 0.58, 1.0)
}

/// The ink on a label in a peer's colour.
///
/// Deliberately not a theme colour: the label's fill is the peer's own hue,
/// chosen light enough to carry dark ink in either theme, so the ink is fixed
/// against that fill rather than against the window behind it.
fn label_ink() -> Hsla {
    gpui::rgb(0x0d1717).into()
}

/// Which line of the current layout a plan row falls on.
///
/// `None` when this copy is not showing that row: collapsed under a summary,
/// or filtered out. Bands take a line of their own, so a line number is not a
/// task index and the two must not be used for each other.
fn line_of(rows: &[GroupRow], row: i64) -> Option<usize> {
    let row = usize::try_from(row).ok()?;
    rows.iter()
        .position(|line| matches!(line, GroupRow::Task(index) if *index == row))
}

/// Where a peer's pointer lands in the table, in the rows' own coordinates.
///
/// No heading to step over any more. The column titles and the timescale are
/// in a row of the split above the one that scrolls, so the first pixel of the
/// box these are placed in is the first pixel of the first row.
fn in_table(state: &AppState, rows: &[GroupRow], at: Pointer) -> Option<(f64, f64)> {
    let Pointer::Table { row, column } = at else {
        return None;
    };
    let line = line_of(rows, row)?;
    // Their column, measured with this copy's widths. The two need not agree,
    // which is exactly why the column travels as a number and not as an x.
    let column = usize::from(column).min(state.columns.len().saturating_sub(1));
    let x: f64 = state.columns.iter().take(column).map(|c| c.width).sum();
    Some((x + 7.0, line as f64 * ROW_H + ROW_H / 2.0))
}

/// Where a peer's open cell lands in the table: its box, in the pane's own
/// coordinates.
///
/// Their column number read against this copy's own widths, which is the whole
/// reason a column travels as a number: the two copies need not be showing the
/// same columns at the same sizes, and a rectangle worked out on their screen
/// would land on the wrong cell here.
fn cell_box(state: &AppState, rows: &[GroupRow], at: Cell) -> Option<(f64, f64, f64)> {
    let line = line_of(rows, at.row)?;
    let column = usize::from(at.column);
    let width = state.columns.get(column)?.width;
    let x: f64 = state.columns.iter().take(column).map(|c| c.width).sum();
    Some((x, line as f64 * ROW_H, width))
}

/// Where a peer's pointer lands on the chart, in the pane's own coordinates.
fn in_chart(state: &AppState, rows: &[GroupRow], at: Pointer) -> Option<(f64, f64)> {
    let Pointer::Chart { row, minutes } = at else {
        return None;
    };
    let line = line_of(rows, row)?;
    // The scale comes from the plan, so two copies of the same plan work the
    // same origin out and the minutes mean the same thing on both.
    let x = minutes as f64 / 1440.0 * state.chart_scale().px_per_day;
    Some((x, line as f64 * ROW_H + ROW_H / 2.0))
}

/// One peer and where their pointer lands, in a pane's own coordinates.
type Placed = (Peer, f64, f64);

/// How one pane turns a plan position into its own coordinates.
type Placing = fn(&AppState, &[GroupRow], Pointer) -> Option<(f64, f64)>;

/// One peer's open cell, already placed: x, y and how wide.
type Busy = (Peer, f64, f64, f64);

/// The cells peers have open, in the table's own coordinates.
///
/// Drawn so that two people do not both start typing in one cell without
/// knowing. It is the ephemeral channel doing its job: nothing here is stored,
/// nothing is in the log, and it all goes when they do.
fn editing(state: &AppState) -> Vec<Busy> {
    if state.live.is_none() {
        return Vec::new();
    }
    let rows = state.layout_rows();
    state
        .peers
        .iter()
        .filter_map(|peer| {
            let (x, y, width) = cell_box(state, &rows, peer.editing?)?;
            Some((peer.clone(), x, y, width))
        })
        .collect()
}

/// The peers worth drawing in one pane, already placed.
fn placed(state: &AppState, which: Placing) -> Vec<Placed> {
    if state.live.is_none() {
        return Vec::new();
    }
    let rows = state.layout_rows();
    state
        .peers
        .iter()
        .filter_map(|peer| {
            let at = peer.at?;
            let (x, y) = which(state, &rows, at)?;
            Some((peer.clone(), x, y))
        })
        .collect()
}

/// Other planners' pointers and open cells over the table, in the table
/// body's own coordinates. The caller places this box over its rows, shifted
/// by its scroll offsets, and clips it with them.
pub fn table_cursors(state: &AppState) -> Div {
    let people = placed(state, in_table);
    let busy = editing(state);
    overlay()
        .children(open_cells(busy))
        .children(pointers(people))
}

/// Other planners' pointers over the chart body, in the chart's own
/// coordinates: x is distance along the timescale from the chart's origin,
/// y is the line times the row height.
pub fn chart_cursors(state: &AppState) -> Div {
    overlay().children(pointers(placed(state, in_chart)))
}

/// The box both overlays are drawn in: no size of its own, so it covers
/// nothing and catches nothing, with every child placed absolutely in it.
fn overlay() -> Div {
    div().absolute().top_0().left_0().size_0()
}

/// The cells other people have open, and what they have typed into them.
///
/// Their colour around the cell, so it reads as the same person as the pointer
/// and the label. The uncommitted text sits above the cell rather than in it:
/// putting it in the cell would look like the plan says that, and the plan
/// does not say that until they commit it.
fn open_cells(busy: Vec<Busy>) -> Vec<Div> {
    busy.into_iter()
        .map(|(peer, x, y, width)| {
            let colour = hsla_for(&peer.subject);
            let draft = peer.draft.clone().filter(|d| !d.is_empty());
            div()
                .absolute()
                .left(px(x as f32))
                .top(px(y as f32))
                .w(px(width as f32))
                .h(px(ROW_H as f32))
                .border(px(1.5))
                .border_color(colour)
                .rounded(px(3.0))
                .when_some(draft, |cell, draft| {
                    cell.child(
                        div()
                            .absolute()
                            .left(px(-1.5))
                            .bottom(px(ROW_H as f32))
                            .max_w(px(220.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded_t(px(3.0))
                            .rounded_br(px(3.0))
                            .bg(colour)
                            .text_color(label_ink())
                            .text_size(px(10.5))
                            .line_height(px(15.75))
                            .child(draft),
                    )
                })
        })
        .collect()
}

/// The pointers themselves, wherever they were worked out.
///
/// Nothing at all rather than an empty list is the ordinary case: most of the
/// time there is no live session and nobody to draw.
fn pointers(people: Vec<Placed>) -> Vec<Div> {
    let (dx, dy) = LABEL_OFFSET;
    people
        .into_iter()
        .map(|(peer, x, y)| {
            let colour = hsla_for(&peer.subject);
            // Through `Account` rather than around it, so a face on a label
            // and a face on the account card mean the same thing and pass the
            // same gate.
            let who = Account {
                subject: peer.subject.clone(),
                name: peer.name.clone(),
                email: String::new(),
                picture: peer.picture.clone(),
            };
            div()
                .absolute()
                .left(px(x as f32))
                .top(px(y as f32))
                .child(arrow(colour))
                .child(
                    div()
                        .absolute()
                        .left(px(dx as f32))
                        .top(px(dy as f32))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .pl(px(2.0))
                        .pr(px(7.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(colour)
                        .text_color(label_ink())
                        .text_size(px(10.5))
                        .line_height(px(15.75))
                        .whitespace_nowrap()
                        .child(avatar(&who, colour))
                        .child(
                            div()
                                .max_w(px(132.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(name_of(&who)),
                        ),
                )
        })
        .collect()
}

/// The arrow, filled in the peer's colour and outlined in the surface colour.
///
/// The outline is what makes an arrow readable over a dark bar and a light
/// cell alike, whatever colour the hash picked. Drawn rather than an icon,
/// because an icon is a mask of one colour and this needs two.
fn arrow(colour: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            use crate::theme::ActiveTheme as _;
            let outline = cx.colours().surface;
            const SHAPE: [(f32, f32); 7] = [
                (1.0, 1.0),
                (1.0, 15.0),
                (4.6, 11.6),
                (7.0, 17.0),
                (9.6, 15.8),
                (7.2, 10.7),
                (11.5, 10.4),
            ];
            let at = |(x, y): (f32, f32)| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
            let trace = |mut path: PathBuilder| {
                path.move_to(at(SHAPE[0]));
                for corner in &SHAPE[1..] {
                    path.line_to(at(*corner));
                }
                path.close();
                path.build()
            };
            if let Ok(fill) = trace(PathBuilder::fill()) {
                window.paint_path(fill, colour);
            }
            if let Ok(edge) = trace(PathBuilder::stroke(px(1.2))) {
                window.paint_path(edge, outline);
            }
        },
    )
    .w(px(12.0))
    .h(px(18.0))
}

/// A peer's face, or the letters that stand in for one.
///
/// The letters are also what shows while a face loads and if it never does,
/// which is every face when this copy has no way to fetch one.
fn avatar(who: &Account, colour: Hsla) -> gpui::AnyElement {
    let initials = SharedString::from(who.initials());
    let letters = move || {
        div()
            .flex_none()
            .size(px(15.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::white())
            .text_color(colour)
            .text_size(px(8.0))
            .font_weight(gpui::FontWeight::BOLD)
            .child(initials.clone())
            .into_any_element()
    };
    match face(who) {
        Some(picture) => img(SharedString::from(picture.to_string()))
            .flex_none()
            .size(px(15.0))
            .rounded_full()
            .with_fallback(letters.clone())
            .with_loading(letters)
            .into_any_element(),
        None => letters(),
    }
}

/// What to call somebody whose copy never said.
fn name_of(who: &Account) -> String {
    match who.name.trim() {
        "" => "Someone".to_string(),
        name => name.to_string(),
    }
}

/// The address of a face this copy is willing to load, if there is one.
///
/// One rule for whether a URL may be handed to the webview, and it is the same
/// one the sign in uses. A peer's picture is a string another account chose and
/// a server relayed, so it is checked on the way in from the socket as well;
/// this is the same gate said again at the point of use, because the cost of
/// saying it twice is nothing and the cost of a hole here is arbitrary content
/// in somebody else's window.
fn face(who: &Account) -> Option<&str> {
    who.picture
        .as_deref()
        .filter(|url| oauth::transport_is_safe(url))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_person_is_the_same_colour_everywhere_and_every_run() {
        // The point of hashing rather than assigning. A process seeded hasher
        // would give a different answer in every copy, which would make the
        // colour worse than useless: it would look like it meant something.
        assert_eq!(hue_for("0198f0c2-1111-4222-8333-444455556666"), 247);
        assert_eq!(hue_for(""), 77);
    }

    #[test]
    fn different_people_are_told_apart() {
        let one = hsla_for("0198f0c2-aaaa-4222-8333-444455556666");
        let two = hsla_for("0198f0c2-bbbb-4222-8333-444455556666");
        assert_ne!(one, two);
    }

    fn peer(picture: Option<&str>) -> Account {
        Account {
            subject: "0198f0c2".into(),
            name: "Ada Lovelace".into(),
            email: String::new(),
            picture: picture.map(str::to_string),
        }
    }

    #[test]
    fn a_picture_address_this_copy_will_not_load_renders_as_initials() {
        // The label is the one place a peer could otherwise put content of
        // their choosing into somebody else's window. A refused address is
        // not an error and not a broken image: it is an account with no
        // picture, which is what most accounts are.
        assert_eq!(face(&peer(Some("https://idp.example.test/ada.png"))),
                   Some("https://idp.example.test/ada.png"));
        for refused in [
            "http://idp.example.test/ada.png",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:image/svg+xml,<svg onload=alert(1)>",
            "",
        ] {
            assert_eq!(face(&peer(Some(refused))), None, "{refused} must not be loaded");
        }
        assert_eq!(face(&peer(None)), None);
        // And what stands in for it is the same thing an account with no
        // picture gets, letters and all.
        assert_eq!(peer(Some("javascript:alert(1)")).initials(), "AL");
    }

    #[test]
    fn a_row_this_copy_is_not_showing_has_no_line_to_be_drawn_on() {
        // Collapsed, filtered or grouped away: the answer is nothing, not a
        // guess. Drawing it at a line that belongs to a different task would
        // say somebody is somewhere they are not.
        let rows = vec![
            GroupRow::Band {
                label: "Phase 1".into(),
                count: 2,
                work_minutes: 0,
                cost: 0.0,
                depth: 0,
            },
            GroupRow::Task(4),
            GroupRow::Task(9),
        ];
        assert_eq!(line_of(&rows, 4), Some(1));
        assert_eq!(line_of(&rows, 9), Some(2));
        assert_eq!(line_of(&rows, 5), None);
        assert_eq!(line_of(&rows, -1), None);
    }

    #[test]
    fn a_band_never_stands_in_for_a_task() {
        // Bands take a line each in both panes, so a line number is not a task
        // index and one must never be used as the other.
        let rows = vec![
            GroupRow::Band {
                label: "Phase 1".into(),
                count: 1,
                work_minutes: 0,
                cost: 0.0,
                depth: 0,
            },
            GroupRow::Task(0),
        ];
        assert_eq!(line_of(&rows, 0), Some(1));
    }
}

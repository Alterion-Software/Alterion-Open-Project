//! The Gantt chart: timescale header, bars, progress, baselines, slack and
//! dependency arrows, the planner's own drawings over all of it, and the
//! timeline strip above the workspace.
//!
//! The chart is two `canvas` elements, the timescale and the body, painted
//! with quads, paths and shaped text rather than built from one element per
//! bar. A plan here can have a hundred and fifty thousand rows; what one frame
//! costs is set by what is on screen, never by the size of the plan. Both
//! canvases are slid sideways by the same number (`Shared::chart_scroll`), so
//! a date is at the same pixel in each, and the body is slid down by the
//! number the table beside it uses (`Shared::grid_scroll`), so a bar is always
//! level with its row.
//!
//! Everything about the chart that does not depend on where it is scrolled
//! (the ticks, the shaded days, every bar's geometry, which arrow crosses
//! which row) is worked out once per change to the plan and kept in a
//! `ChartLayout`. A frame windows that against the viewport with a few binary
//! searches, paints the windowful, and records where it painted each bar so a
//! pointer can be hit tested against exactly what was drawn.
//!
//! PORT: from dioxus-ref/src/gantt.rs
//!
//! A split task is drawn as its working pieces (`schedule::task_pieces`)
//! joined by a dotted line, and a piece after the first can be dragged on its
//! own; Split Task arms a click that splits a bar where it lands. A recurring
//! task's summary row shows its occurrences rather than a bracket, and a task
//! within the near-critical slack is marked when the critical path is shown.
//! Manual tasks and deadlines had no mark of their own in the old chart; they
//! get Project's here (bracketed ends, a deadline arrow).

use std::cell::RefCell;
use std::rc::Rc;

use chrono::{Local, NaiveDateTime};
#[cfg(test)]
use chrono::Duration;
use gpui::{
    App, BorderStyle, Bounds, ContentMask, Context, CursorStyle, ElementId, Font, FontStyle,
    FontWeight, Hitbox, HitboxBehavior, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, PathBuilder, Pixels, Point, ScrollDelta, ScrollEvent, SharedString,
    Subscription, TextAlign, TextRun, WeakEntity, Window, canvas, div, point, prelude::*, px,
    size,
};

use aop_core::draw::{
    ChartMap, Drawing, DrawingId, LineStyle, Placement, ShapeKind, place, snap_vertical,
};
use aop_core::barstyle::{
    self as fmt, BarStyleRow, GanttKind, GridLine, Judge, LineSpec, LineType, LinkStyle,
    NonworkingDraw, TierAlign, Timescale,
};
use aop_core::grouping::GroupRow;
use aop_core::{Project, TaskId};
#[cfg(test)]
use aop_core::TaskMode;

use crate::controls::Tooltip;
use crate::state::{AppState, BarDragKind, Dialog, DrawDragKind, Edit, ViewKind, Zoom};
use crate::theme::{ActiveTheme, Colours, Palette, parse_colour};
use crate::viewport::{RowWindow, SpanWindow};
use crate::workspace::Shared;

mod timeline;

pub use timeline::TimelineBand;

pub use aop_core::view::scale::{ROW_H, Scale, bar_edges, chart_range};
use aop_core::view::Estimate;
use aop_core::view::gantt::{
    self as core_gantt, Anchor, BAR_LABEL_REACH, BarInput, ChartLook, GanttLayout, GanttOptions, LEFT_LABEL_CHAR_W,
    MILESTONE_HALF, SegmentDraw, bar_height, end_outline, task_line, tick_window,
};
use aop_core::view::scale::header_for;
#[cfg(test)]
use aop_core::view::scale::rows_range;
use aop_core::view::links::{BarBoxes, arrow_path, straight_link};
#[cfg(test)]
use aop_core::view::links::BarBox;
#[cfg(test)]
use aop_core::view::links::{LONG_LINK, elbow_runs};
#[cfg(test)]
use aop_core::LinkType;
#[cfg(test)]
use aop_core::view::scale::{HEADER_H, TIER_H};

const BAR_H: f64 = aop_core::view::gantt::BAR_H;
const SUMMARY_H: f64 = aop_core::view::gantt::SUMMARY_H;
/// The type size of the timescale and of the labels beside bars.
const LABEL_SIZE: f32 = aop_core::view::gantt::LABEL_SIZE;

/// The timescale the chart is drawn with: the one set in the Timescale
/// dialog while the chart is still at the zoom it was set at, and the zoom
/// level's own otherwise. Zooming replaces a set timescale, as it does in
/// Project, without the planner's settings being thrown away.
pub fn timescale_of(s: &AppState) -> Timescale {
    core_gantt::timescale_for(&s.project, s.zoom.label())
}

/// How tall the headings of the table and the chart are.
///
/// Both panes ask this, so a heading that grows for a third tier grows on
/// both sides and the rows below stay level. One or two tiers keep the
/// heading the chart has always had.
pub fn header_height(s: &AppState) -> f64 {
    header_for(timescale_of(s).shown().len())
}

/// Pixels per day the chart is drawn at.
///
/// Everything that turns a date into a position on the chart has to use
/// this rather than the zoom's own figure, or a timescale set wider or
/// narrower in the Timescale dialog would put a drawing or a pointer at a
/// different date than the bar under it.
pub fn px_per_day(s: &AppState) -> f64 {
    timescale_of(s).px_per_day()
}

/// How wide the main chart is at the current zoom, in pixels.
///
/// The length of the plan is something only the chart knows, and the strip
/// that scrolls it sideways has to know it too, to size its thumb. Worked out
/// the same way the chart's own layout works it out, so the two agree.
pub fn chart_width(state: &AppState) -> f64 {
    let (from, to) = chart_range(&state.project);
    aop_core::view::scale::chart_width(from, to, px_per_day(state))
}

// ---------------------------------------------------------------- layout

/// Everything about the chart that does not depend on how far it is
/// scrolled: `aop_core::view::gantt::GanttLayout`, worked out once and reused
/// until the plan, the zoom, the grouping or the view actually changes.
struct ChartLayout {
    core: GanttLayout,
    /// The view the chart is drawn as (see `drawn_view`), so a change of
    /// view rebuilds the layout even when nothing in the plan has changed.
    view: ViewKind,
}

impl std::ops::Deref for ChartLayout {
    type Target = GanttLayout;

    fn deref(&self) -> &GanttLayout {
        &self.core
    }
}

/// The lines the chart draws.
///
/// `None` is the plan's own visible rows, bands and all, which is what the
/// main view wants. `Some` is exactly those tasks in exactly that order, which
/// is how a report shows one chain rather than a plan.
fn chart_rows(state: &AppState, rows: Option<&[usize]>) -> Vec<GroupRow> {
    match rows {
        Some(rows) => rows.iter().copied().map(GroupRow::Task).collect(),
        None => state.layout_rows(),
    }
}

/// Work the layout out for one set of rows.
fn build_layout(s: &AppState, rows: Vec<GroupRow>, only: Option<&[usize]>) -> ChartLayout {
    // Every chart draws through its view's bar style rows. A chart that is
    // not one of the Gantt views (the critical chain beside its report) is
    // drawn as the Gantt Chart is.
    let view = drawn_view(s);
    let options = GanttOptions {
        timescale: timescale_of(s),
        round_bars: s.round_bars,
        kind: gantt_kind(view).unwrap_or(GanttKind::GanttChart),
        selected: s.selection.first().copied(),
        today: Local::now().naive_local().date(),
    };
    ChartLayout { core: core_gantt::build_layout(&s.project, rows, only, &options), view }
}


/// Drop a label that will not fit in the space available, judged by the
/// chart's own estimate of its width.
pub(crate) fn fit(label: &str, width: f64) -> String {
    aop_core::view::gantt::fit_label(label, width, &aop_core::view::Estimate::CHART)
}

/// What a change to the plan has to touch before the layout is out of date
/// during a drag.
///
/// Every write to the plan's state notifies, and a bar drag writes on every
/// pointer move, so rebuilding the layout on every notification would rebuild
/// a hundred and fifty thousand rows of geometry per pixel of travel. While a
/// drag is running nothing it does changes the layout (it only moves a ghost),
/// so the rebuild waits for the drag to end unless one of these has changed
/// underneath it, which would mean something else edited the plan meanwhile.
#[derive(Clone, Copy, PartialEq, Default)]
struct Fingerprint {
    tasks: usize,
    links: usize,
    drawings: usize,
    zoom: Option<Zoom>,
    round_bars: bool,
    view: Option<ViewKind>,
}

impl Fingerprint {
    fn of(s: &AppState) -> Self {
        Fingerprint {
            tasks: s.project.tasks.len(),
            links: s.project.links.len(),
            drawings: s.project.drawings.len(),
            zoom: Some(s.zoom),
            round_bars: s.round_bars,
            view: Some(drawn_view(s)),
        }
    }

    /// Whether a notification can be let through without rebuilding.
    fn holds_during_drag(self, s: &AppState) -> bool {
        (s.bar_drag.is_some() || s.draw_drag.is_some()) && self == Fingerprint::of(s)
    }
}

// ---------------------------------------------------------------- painting

/// One thing a frame paints, already in window coordinates.
///
/// A frame is worked out with the plan borrowed and painted after the borrow
/// is let go, because painting text needs the app mutably and the plan lives
/// in it. The list in between is all the two halves share.
enum Op {
    Quad(PaintQuad),
    Path(gpui::Path, Hsla),
    Text(TextOp),
}

struct TextOp {
    text: SharedString,
    x: f32,
    top: f32,
    height: f32,
    size: f32,
    colour: Hsla,
    font: Font,
    /// Centre the text in this many pixels from `x` rather than starting it
    /// at `x`.
    centre: Option<f32>,
}

/// Collects a frame in chart coordinates and files it in window coordinates.
///
/// The offset is the canvas's own origin less the scroll, so everything above
/// is written in the chart's terms (a date is an x, a row is a y) and nothing
/// has to know where the pane is or how far it has been scrolled.
struct Painter {
    ox: f64,
    oy: f64,
    ops: Vec<Op>,
    /// What was asked for, in chart coordinates, for the tests that pin how
    /// the chart looks. A path cannot be read back once built, so the calls
    /// are written down as they come.
    #[cfg(test)]
    trace: Vec<(String, Vec<Hsla>)>,
}

impl Painter {
    fn new(ox: f64, oy: f64) -> Self {
        Painter {
            ox,
            oy,
            ops: Vec::new(),
            #[cfg(test)]
            trace: Vec::new(),
        }
    }

    /// Write one call down for the tests. Outside them nothing is written,
    /// and nothing is worked out to be written either.
    #[cfg(test)]
    fn note(&mut self, call: &str, numbers: &[f64], colours: &[Hsla]) {
        let numbers: Vec<String> = numbers.iter().map(|n| format!("{n:.2}")).collect();
        self.trace.push((format!("{call} {}", numbers.join(" ")), colours.to_vec()));
    }


    fn at(&self, x: f64, y: f64) -> Point<Pixels> {
        point(px((self.ox + x) as f32), px((self.oy + y) as f32))
    }

    fn bounds(&self, x: f64, y: f64, w: f64, h: f64) -> Bounds<Pixels> {
        Bounds::new(self.at(x, y), size(px(w.max(0.0) as f32), px(h.max(0.0) as f32)))
    }

    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, colour: Hsla) {
        if w > 0.0 && h > 0.0 {
            #[cfg(test)]
            self.note("rect", &[x, y, w, h], &[colour]);
            self.ops.push(Op::Quad(gpui::fill(self.bounds(x, y, w, h), colour)));
        }
    }

    fn boxed(
        &mut self,
        (x, y, w, h): (f64, f64, f64, f64),
        radius: f64,
        background: Hsla,
        border: f64,
        border_colour: Hsla,
        style: BorderStyle,
    ) {
        #[cfg(test)]
        self.note(if style == BorderStyle::Dashed { "dashed box" } else { "box" }, &[x, y, w, h, radius, border], &[background, border_colour]);
        self.ops.push(Op::Quad(gpui::quad(
            self.bounds(x, y, w, h),
            px(radius as f32),
            background,
            px(border as f32),
            border_colour,
            style,
        )));
    }

    fn polygon(&mut self, points: &[(f64, f64)], colour: Hsla) {
        let Some((&(x, y), rest)) = points.split_first() else {
            return;
        };
        if rest.len() < 2 {
            return;
        }
        #[cfg(test)]
        self.note("polygon", &points.iter().flat_map(|&(x, y)| [x, y]).collect::<Vec<_>>(), &[colour]);
        let mut path = PathBuilder::fill();
        path.move_to(self.at(x, y));
        for &(x, y) in rest {
            path.line_to(self.at(x, y));
        }
        path.close();
        if let Ok(built) = path.build() {
            self.ops.push(Op::Path(built, colour));
        }
    }

    fn stroke(&mut self, points: &[(f64, f64)], width: f64, colour: Hsla, dashes: Option<&[f64]>) {
        let Some((&(x, y), rest)) = points.split_first() else {
            return;
        };
        if rest.is_empty() || width <= 0.0 {
            return;
        }
        #[cfg(test)]
        {
            let mut flat: Vec<f64> = vec![width];
            flat.extend(dashes.unwrap_or_default());
            flat.extend(points.iter().flat_map(|&(x, y)| [x, y]));
            self.note("stroke", &flat, &[colour]);
        }
        let mut path = PathBuilder::stroke(px(width as f32));
        if let Some(dashes) = dashes {
            let dashes: Vec<Pixels> = dashes.iter().map(|d| px(*d as f32)).collect();
            path = path.dash_array(&dashes);
        }
        path.move_to(self.at(x, y));
        for &(x, y) in rest {
            path.line_to(self.at(x, y));
        }
        if let Ok(built) = path.build() {
            self.ops.push(Op::Path(built, colour));
        }
    }

    fn text(
        &mut self,
        text: impl Into<SharedString>,
        (x, top, height): (f64, f64, f64),
        size: f32,
        colour: Hsla,
        font: &Font,
        centre: Option<f64>,
    ) {
        let text = text.into();
        if text.is_empty() {
            return;
        }
        #[cfg(test)]
        self.note(&format!("text {text:?}"), &[x, top, height, size as f64, centre.unwrap_or(-1.0)], &[colour]);
        let at = self.at(x, top);
        self.ops.push(Op::Text(TextOp {
            text,
            x: at.x.into(),
            top: at.y.into(),
            height: height as f32,
            size,
            colour,
            font: font.clone(),
            centre: centre.map(|w| w as f32),
        }));
    }
}

/// Paint a frame's list, clipped to the canvas it belongs to.
fn paint_ops(ops: Vec<Op>, clip: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        for op in ops {
            match op {
                Op::Quad(quad) => window.paint_quad(quad),
                Op::Path(path, colour) => window.paint_path(path, colour),
                Op::Text(text) => {
                    let run = TextRun {
                        len: text.text.len(),
                        font: text.font,
                        color: text.colour,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line =
                        window.text_system().shape_line(text.text, px(text.size), &[run], None);
                    let x = match text.centre {
                        Some(room) => {
                            let width: f32 = line.width().into();
                            text.x + (room - width) / 2.0
                        }
                        None => text.x,
                    };
                    let _ = line.paint(
                        point(px(x), px(text.top)),
                        px(text.height),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
        }
    });
}

fn f(value: Pixels) -> f64 {
    let value: f32 = value.into();
    value as f64
}

/// A plan colour (a bar style, a shape's stroke), which may name a token or
/// give a colour outright, resolved against the palette that is up.
fn plan_colour(palette: Palette, value: &str, fallback: Hsla) -> Hsla {
    palette.resolve(value).unwrap_or(fallback)
}

/// The font everything on the chart is drawn in.
fn chart_font(cx: &App) -> Font {
    gpui::font(cx.theme().font.clone())
}

// ---------------------------------------------------------------- hit testing

/// Which part of a bar the pointer is over.
///
/// Left sets progress, right resizes, the middle moves the whole bar. The
/// body is what is left over: the bar outside its grips, or the whole of it in
/// a report, which has no grips at all.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Zone {
    Body,
    Progress,
    Resize,
    Whole,
    Marker,
    Summary,
}

/// What the pointer is over.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Target {
    /// A bar, which part of it, and how wide it is for a drag to measure by.
    Bar { index: usize, zone: Zone, width: f64 },
    /// A piece of a split task after the first, which drags on its own.
    Piece { index: usize, piece: usize },
    /// One of the things outside the plan that a row waits on.
    External { index: usize, slot: usize },
    Drawing(DrawingId),
}

impl Target {
    /// A number that changes whenever the target does, for keying the
    /// tooltip: a new key is a new tooltip rather than the old one left up.
    fn key(self) -> usize {
        match self {
            Target::Bar { index, .. } | Target::Piece { index, .. } => index.wrapping_mul(4) + 1,
            Target::External { index, slot } => (index.wrapping_mul(64) + slot).wrapping_mul(4) + 2,
            Target::Drawing(id) => (id as usize).wrapping_mul(4) + 3,
        }
    }
}

#[derive(Clone, Copy)]
enum BarShape {
    Bar { left: f64, right: f64, ghost_left: f64, ghost_w: f64, top: f64, width: f64 },
    Marker { x: f64, centre: f64 },
    Summary { left: f64, right: f64, top: f64 },
}

struct HitBar {
    index: usize,
    shape: BarShape,
    /// Where each piece of a split task was drawn, left and right. Empty for
    /// a bar in one piece.
    pieces: Vec<(f64, f64)>,
}

impl HitBar {
    fn hit(&self, x: f64, y: f64, interactive: bool) -> Option<Target> {
        let index = self.index;
        let target = self.hit_shape(x, y, interactive);
        // The middle of a later piece moves that piece; its grips, and the
        // first piece, still do what they do on any bar.
        if interactive
            && let Some(Target::Bar { zone: Zone::Whole, .. }) = target
            && let Some(piece) = self.pieces.iter().skip(1).position(|(from, to)| x >= *from && x <= *to)
        {
            return Some(Target::Piece { index, piece: piece + 1 });
        }
        target
    }

    fn hit_shape(&self, x: f64, y: f64, interactive: bool) -> Option<Target> {
        let index = self.index;
        match self.shape {
            BarShape::Bar { left, right, ghost_left, ghost_w, top, width } => {
                let level = y >= top && y <= top + BAR_H;
                if !level {
                    return None;
                }
                if interactive {
                    // The grips sit on the bar as scheduled, not on the ghost
                    // a drag is pulling about, exactly as they did before.
                    let grip = (width * 0.25).min(7.0);
                    let zone = if x >= left + grip && x <= right - grip {
                        Some(Zone::Whole)
                    } else if x >= right - grip && x <= right {
                        Some(Zone::Resize)
                    } else if x >= left && x <= left + grip {
                        Some(Zone::Progress)
                    } else {
                        None
                    };
                    if let Some(zone) = zone {
                        return Some(Target::Bar { index, zone, width });
                    }
                }
                (x >= ghost_left && x <= ghost_left + ghost_w)
                    .then_some(Target::Bar { index, zone: Zone::Body, width })
            }
            BarShape::Marker { x: at, centre } => ((x - at).abs() + (y - centre).abs()
                <= MILESTONE_HALF)
                .then_some(Target::Bar { index, zone: Zone::Marker, width: 2.0 * MILESTONE_HALF }),
            BarShape::Summary { left, right, top } => {
                let width = (right - left).max(4.0);
                (x >= left && x <= left + width && y >= top && y <= top + SUMMARY_H + 5.0)
                    .then_some(Target::Bar { index, zone: Zone::Summary, width })
            }
        }
    }
}

/// How wide a pointer target a drawn hairline is given.
const LINE_GRAB: f64 = 8.0;

enum ShapeHit {
    Boxed { x: f64, y: f64, w: f64, h: f64 },
    Segment { x1: f64, y1: f64, x2: f64, y2: f64 },
}

impl ShapeHit {
    fn contains(&self, x: f64, y: f64) -> bool {
        match *self {
            ShapeHit::Boxed { x: bx, y: by, w, h } => {
                x >= bx && x <= bx + w && y >= by && y <= by + h
            }
            // An open shape has no interior to click and a hairline is a hard
            // target, so a line answers for a band either side of itself.
            ShapeHit::Segment { x1, y1, x2, y2 } => {
                segment_distance(x, y, (x1, y1), (x2, y2)) <= LINE_GRAB / 2.0
            }
        }
    }
}

fn segment_distance(x: f64, y: f64, (x1, y1): (f64, f64), (x2, y2): (f64, f64)) -> f64 {
    let (dx, dy) = (x2 - x1, y2 - y1);
    let length = dx * dx + dy * dy;
    let t = if length < 1e-9 {
        0.0
    } else {
        (((x - x1) * dx + (y - y1) * dy) / length).clamp(0.0, 1.0)
    };
    (x - (x1 + t * dx)).hypot(y - (y1 + t * dy))
}

struct HitShape {
    id: DrawingId,
    hit: ShapeHit,
}

struct HitExternal {
    line: usize,
    x: f64,
    index: usize,
    slot: usize,
}

/// Where one frame drew everything a pointer can land on.
///
/// Kept in the order it was painted, so asking it front to back gives the
/// same answer the eye does: a shape drawn over the bars is found before the
/// bar under it, and a shape drawn behind them only where there is no bar.
#[derive(Default)]
struct HitMap {
    first: usize,
    /// One slot per drawn line, from `first` on.
    bars: Vec<Option<HitBar>>,
    externals: Vec<HitExternal>,
    behind: Vec<HitShape>,
    over: Vec<HitShape>,
    interactive: bool,
}

impl HitMap {
    fn at(&self, x: f64, y: f64) -> Option<Target> {
        if let Some(shape) = self.over.iter().rev().find(|s| s.hit.contains(x, y)) {
            return Some(Target::Drawing(shape.id));
        }
        if y >= 0.0 {
            let line = (y / ROW_H).floor() as usize;
            if let Some(Some(bar)) = line.checked_sub(self.first).and_then(|i| self.bars.get(i))
                && let Some(target) = bar.hit(x, y, self.interactive)
            {
                return Some(target);
            }
            if let Some(found) =
                self.externals.iter().find(|e| e.line == line && (x - e.x).abs() <= 4.0)
            {
                return Some(Target::External { index: found.index, slot: found.slot });
            }
        }
        self.behind
            .iter()
            .rev()
            .find(|s| s.hit.contains(x, y))
            .map(|shape| Target::Drawing(shape.id))
    }
}

/// What the pointer is doing to the chart, kept between frames.
#[derive(Default)]
struct PointerState {
    /// What it was over at the last move.
    target: Option<Target>,
    /// The row this chart last wrote into `Shared::hovered`, so pointing at
    /// nothing clears only a highlight the chart put there and never one the
    /// table beside it is showing.
    hover_written: Option<usize>,
    /// A piece of a split task being dragged on its own.
    piece_drag: Option<PieceDrag>,
}

/// A piece of a split task following the pointer. Kept on the chart rather
/// than the plan: the move lands as one edit when the pointer is let go.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PieceDrag {
    index: usize,
    piece: usize,
    origin_x: f64,
    delta_x: f64,
}

/// The pointer shape that says what pressing here would do.
fn cursor_for(s: &AppState, under: Option<Target>, piece_drag: bool) -> CursorStyle {
    if s.draw_tool.is_some() || s.splitting {
        return CursorStyle::Crosshair;
    }
    if piece_drag {
        return CursorStyle::ClosedHand;
    }
    if let Some(drag) = s.draw_drag {
        return match drag.kind {
            DrawDragKind::Move(_) => CursorStyle::ClosedHand,
            DrawDragKind::New(_) => CursorStyle::Crosshair,
        };
    }
    if let Some(drag) = s.bar_drag {
        return match drag.kind {
            BarDragKind::Move | BarDragKind::Link => CursorStyle::ClosedHand,
            BarDragKind::Resize => CursorStyle::ResizeLeftRight,
            BarDragKind::Progress => CursorStyle::ResizeColumn,
        };
    }
    match under {
        Some(Target::Bar { zone: Zone::Progress, .. }) => CursorStyle::ResizeColumn,
        Some(Target::Bar { zone: Zone::Resize, .. }) => CursorStyle::ResizeLeftRight,
        Some(Target::Bar { zone: Zone::Whole | Zone::Marker, .. } | Target::Piece { .. }) => CursorStyle::OpenHand,
        Some(Target::Drawing(_)) => CursorStyle::OpenHand,
        _ => CursorStyle::Arrow,
    }
}

// ---------------------------------------------------------------- the chart



/// How far one notch of a wheel scrolls. A wheel that reports lines rather
/// than pixels is counted at twenty pixels a line, and then sped up: the plan
/// is a long list, and one notch moving three rows makes getting down it feel
/// like work.
const WHEEL_LINE: f64 = 20.0;
const WHEEL_SPEED: f64 = 1.8;

/// The chart: timescale and bars.
pub struct GanttChart {
    shared: Shared,
    /// Only these rows, for a report drawing one chain; `None` is every row.
    rows: Option<Vec<usize>>,
    /// Whether bars can be dragged and the chart drawn on. Off for reports.
    interactive: bool,
    layout: Option<Rc<ChartLayout>>,
    /// Set by every change to the plan, cleared by a rebuild.
    stale: bool,
    fingerprint: Fingerprint,
    pointer: Rc<RefCell<PointerState>>,
    _subscriptions: Vec<Subscription>,
}

impl GanttChart {
    pub fn new(
        shared: &Shared,
        rows: Option<Vec<usize>>,
        interactive: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            // The plan: the layout is out of date until proven otherwise.
            cx.observe(&shared.state, |this: &mut Self, _, cx| {
                this.stale = true;
                cx.notify();
            }),
            // Pointing at a row in the table lights it up here too, and the
            // two scrolls move what is on screen. None of these touch the
            // layout, so they only repaint.
            cx.observe(&shared.hovered.0, |_, _, cx| cx.notify()),
            cx.observe(&shared.grid_scroll.0, |_, _, cx| cx.notify()),
            cx.observe(&shared.chart_scroll.0, |_, _, cx| cx.notify()),
        ];
        Self {
            shared: shared.clone(),
            rows,
            interactive,
            layout: None,
            stale: true,
            fingerprint: Fingerprint::default(),
            pointer: Rc::new(RefCell::new(PointerState::default())),
            _subscriptions: subscriptions,
        }
    }

    /// Draw a different chain, for a report whose path has changed.
    pub fn set_rows(&mut self, rows: Option<Vec<usize>>, cx: &mut Context<Self>) {
        if self.rows != rows {
            self.rows = rows;
            self.layout = None;
            cx.notify();
        }
    }

    /// Rebuild the layout if the plan has changed since it was made.
    fn refresh_layout(&mut self, cx: &App) {
        let s = self.shared.state.read(cx);
        // The Details pane is not part of the plan, so a Leveling Gantt put
        // below a view changes what is drawn without the plan changing.
        let same_view = self.layout.as_ref().is_some_and(|layout| layout.view == drawn_view(s));
        if same_view && (!self.stale || self.fingerprint.holds_during_drag(s)) {
            return;
        }
        let lines = chart_rows(s, self.rows.as_deref());
        self.layout = Some(Rc::new(build_layout(s, lines, self.rows.as_deref())));
        self.fingerprint = Fingerprint::of(s);
        self.stale = false;
    }

    /// What the tooltip says about whatever the pointer is over.
    fn tooltip_text(&self, cx: &App) -> Option<String> {
        let target = self.pointer.borrow().target?;
        let s = self.shared.state.read(cx);
        // A tooltip following a bar that is being dragged hides the very
        // thing being looked at.
        if s.bar_drag.is_some() || s.draw_drag.is_some() || self.pointer.borrow().piece_drag.is_some() {
            return None;
        }
        match target {
            Target::Bar { index, .. } | Target::Piece { index, .. } => {
                s.project.tasks.get(index).map(|_| bar_tip(&s.project, index))
            }
            Target::External { index, slot } => s
                .project
                .externals_of(index)
                .get(slot)
                .map(|entry| format!("{}: {}", entry.reference, entry.label)),
            Target::Drawing(_) => None,
        }
    }
}

/// The tooltip a bar carries.
fn bar_tip(project: &Project, index: usize) -> String {
    aop_core::view::tips::bar_tip(project, index, crate::state::date_pattern_in_use())
}

impl Render for GanttChart {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_layout(cx);
        let Some(layout) = self.layout.clone() else {
            return div().into_any_element();
        };
        let c = *cx.colours();
        let interactive = self.interactive;
        let (width, body_h) = (layout.width, layout.body_h);
        let (left, top) = if interactive {
            (
                self.shared.chart_scroll.0.read(cx).left,
                self.shared.grid_scroll.0.read(cx).top,
            )
        } else {
            (0.0, 0.0)
        };

        let tip = self.tooltip_text(cx);
        let key = self.pointer.borrow().target.map_or(0, Target::key);

        let head = {
            let shared = self.shared.clone();
            let layout = layout.clone();
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| paint_head(bounds, &shared, &layout, interactive, window, cx),
            )
            .size_full()
        };

        let body = {
            let context = BodyContext {
                shared: self.shared.clone(),
                layout: layout.clone(),
                interactive,
                pointer: self.pointer.clone(),
                view: cx.entity().downgrade(),
                plan_rows: self.rows.is_none(),
            };
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds, hitbox, window, cx| paint_body(bounds, hitbox, context, window, cx),
            )
            .size_full()
        };

        // Other planners' pointers, in the chart's own coordinates, so the
        // pane carries them along as it scrolls and clips the ones that have
        // gone off it. A report has no peers.
        let cursors = interactive.then(|| {
            div()
                .absolute()
                .left(px(-left as f32))
                .top(px(-top as f32))
                .w(px(width as f32))
                .h(px(body_h as f32))
                .child(crate::cursors::chart_cursors(self.shared.state.read(cx)))
        });

        let mut body_box = div()
            .id(ElementId::named_usize("gantt-body", key))
            // The chart is painted, so a screen reader is told what it is and
            // pointed at the table beside it, which holds the same rows.
            .role(gpui::Role::Image)
            .aria_label("Gantt chart")
            .aria_description("The bars of the tasks in the table beside it, against the timescale.")
            .relative()
            .overflow_hidden()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(body)
            .children(cursors);
        if let Some(tip) = tip {
            body_box = body_box.tooltip(Tooltip::text(tip));
        }

        let root = div()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(c.surface)
            .child(div().h(px(layout.header_h as f32)).flex_none().w_full().overflow_hidden().child(head))
            .child(body_box);
        if interactive {
            root.size_full().into_any_element()
        } else {
            // A report sizes to the chart instead of being a pane the chart is
            // scrolled inside, so the whole chain is on the page at once.
            root.flex_none()
                .w(px(width as f32))
                .h(px((layout.header_h + body_h) as f32))
                .into_any_element()
        }
    }
}

/// Whether a date is a working day on the plan's calendar.
fn working_day(shared: &Shared, at: NaiveDateTime, cx: &App) -> bool {
    shared.state.read(cx).project.calendar.is_working_day(at.date())
}

/// The timescale: one to three tiers of ticks over the chart.
fn paint_head(
    bounds: Bounds<Pixels>,
    shared: &Shared,
    layout: &ChartLayout,
    interactive: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let c = *cx.colours();
    let font = chart_font(cx);
    let view_w = f(bounds.size.width);
    let left = if interactive { shared.chart_scroll.0.read(cx).left } else { 0.0 };
    let scale = Scale { origin: layout.from, px_per_day: layout.px_per_day };
    let span = if interactive {
        SpanWindow { left, right: left + view_w }
    } else {
        SpanWindow { left: f64::NEG_INFINITY, right: f64::INFINITY }
    };

    let mut p = Painter::new(f(bounds.origin.x) - left, f(bounds.origin.y));
    // The heading's own ground, from wherever the pane starts to wherever it
    // ends, so a short plan does not leave the corner bare.
    let header_h = layout.header_h;
    p.rect(left, 0.0, view_w.max(layout.width - left), header_h, c.grid_header);

    // The tiers share the heading's height, which grows with their count
    // (`header_height`), and the table beside it asks for the same height,
    // so the two stay level whatever the count.
    let count = layout.tiers.len().max(1);
    let tier_h = header_h / count as f64;
    let size = LABEL_SIZE;
    let separator = timescale_of(shared.state.read(cx)).separator;
    for (n, tier) in layout.tiers.iter().enumerate() {
        let top = n as f64 * tier_h;
        let lowest = n + 1 == count;
        for tick in &tier.ticks[tick_window(&tier.ticks, &scale, &span)] {
            let x = scale.x(tick.from);
            let w = scale.x(tick.to) - x;
            if tier.tick_lines {
                p.rect(x, top, 1.0, tier_h, if lowest && count > 1 { c.line_soft } else { c.line });
            }
            let label = fit(&tick.label, w);
            // A nonworking day's label is quieter, as the shading under it is.
            let ink = if !lowest || count == 1 {
                c.ink
            } else if working_day(shared, tick.from, cx) {
                c.ink_soft
            } else {
                c.ink_faint
            };
            match tier.align {
                TierAlign::Center => p.text(label, (x, top, tier_h), size, ink, &font, Some(w)),
                TierAlign::Left => p.text(label, (x + 3.0, top, tier_h), size, ink, &font, None),
                TierAlign::Right => {
                    let room = label.chars().count() as f64 * 5.6 + 3.0;
                    p.text(label, (x + w - room, top, tier_h), size, ink, &font, None)
                }
            }
        }
        if separator && !lowest {
            let right = layout.width.min(span.right);
            p.rect(span.left.max(0.0), top + tier_h, right - span.left.max(0.0), 1.0, c.line);
        }
    }
    p.rect(left, header_h - 1.0, view_w, 1.0, c.line);
    paint_ops(p.ops, bounds, window, cx);
}

/// What the body's paint closure is handed.
struct BodyContext {
    shared: Shared,
    layout: Rc<ChartLayout>,
    interactive: bool,
    pointer: Rc<RefCell<PointerState>>,
    view: WeakEntity<GanttChart>,
    /// Whether the rows are the plan's own, so a pointer position names a
    /// task the way the wire names one. A report's lines are not the plan's.
    plan_rows: bool,
}

/// Keep both scrolls inside what there is to scroll and tell the chart's how
/// big the pane is. Returns the scroll to paint at.
fn settle_scroll(shared: &Shared, layout: &ChartLayout, view_w: f64, view_h: f64, cx: &mut App) -> (f64, f64) {
    let max_left = (layout.width - view_w).max(0.0);
    let max_top = crate::viewport::max_top(layout.rows.len(), view_h);

    let top = shared.grid_scroll.0.read(cx).top;
    let clamped_top = top.clamp(0.0, max_top);
    if (clamped_top - top).abs() >= 0.5 {
        shared.grid_scroll.0.update(cx, |pane, cx| {
            pane.top = clamped_top;
            cx.notify();
        });
    }

    let was = *shared.chart_scroll.0.read(cx);
    let left = was.left.clamp(0.0, max_left);
    let moved = (left - was.left).abs() >= 0.5
        || (was.width - view_w).abs() >= 0.5
        || (was.height - view_h).abs() >= 0.5
        || (was.top - clamped_top).abs() >= 0.5;
    if moved {
        shared.chart_scroll.0.update(cx, |pane, cx| {
            pane.left = left;
            pane.top = clamped_top;
            pane.width = view_w;
            pane.height = view_h;
            cx.notify();
        });
    }
    (left, clamped_top)
}

/// Scroll the chart by a distance, both ways at once.
fn scroll_by(shared: &Shared, layout: &ChartLayout, (dx, dy): (f64, f64), (view_w, view_h): (f64, f64), cx: &mut App) {
    if dx != 0.0 {
        let max_left = (layout.width - view_w).max(0.0);
        let was = shared.chart_scroll.0.read(cx).left;
        let next = (was + dx).clamp(0.0, max_left);
        if (next - was).abs() >= 0.5 {
            shared.chart_scroll.0.update(cx, |pane, cx| {
                pane.left = next;
                cx.notify();
            });
        }
    }
    if dy != 0.0 {
        let max_top = crate::viewport::max_top(layout.rows.len(), view_h);
        let was = shared.grid_scroll.0.read(cx).top;
        let next = (was + dy).clamp(0.0, max_top);
        if (next - was).abs() >= 0.5 {
            shared.grid_scroll.0.update(cx, |pane, cx| {
                pane.top = next;
                cx.notify();
            });
            shared.chart_scroll.0.update(cx, |pane, cx| {
                pane.top = next;
                cx.notify();
            });
        }
    }
}

/// The body: everything under the timescale, and every pointer handler.
fn paint_body(
    bounds: Bounds<Pixels>,
    hitbox: Hitbox,
    context: BodyContext,
    window: &mut Window,
    cx: &mut App,
) {
    let BodyContext { shared, layout, interactive, pointer, view, plan_rows } = context;
    let (view_w, view_h) = (f(bounds.size.width), f(bounds.size.height));
    let (left, top) = if interactive {
        settle_scroll(&shared, &layout, view_w, view_h, cx)
    } else {
        (0.0, 0.0)
    };
    let c = *cx.colours();
    let palette = cx.theme().palette;
    let font = chart_font(cx);
    let hovered = *shared.hovered.0.read(cx);

    let to_chart = move |at: Point<Pixels>| -> (f64, f64) {
        (f(at.x - bounds.origin.x) + left, f(at.y - bounds.origin.y) + top)
    };

    let piece_drag = pointer.borrow().piece_drag;
    let frame = Frame { layout: &layout, interactive, left, top, view_w, view_h, hovered, piece_drag };
    let (ops, hits, cursor) = {
        let s = shared.state.read(cx);
        let (painted, hits) = build_body(s, &frame, &c, palette, &font, bounds.origin);
        let ops = painted.ops;
        let under = if hitbox.is_hovered(window) && s.draw_tool.is_none() {
            let (x, y) = to_chart(window.mouse_position());
            hits.at(x, y)
        } else {
            None
        };
        (ops, hits, cursor_for(s, under, piece_drag.is_some()))
    };
    if interactive {
        window.set_cursor_style(cursor, &hitbox);
    }
    paint_ops(ops, bounds, window, cx);

    let hits = Rc::new(hits);
    let state = shared.state.clone();
    let px_per_day = layout.px_per_day;

    let scale = Scale { origin: layout.from, px_per_day: layout.px_per_day };

    // ---- pressing -------------------------------------------------------
    {
        let (hitbox, hits, state, pointer, view) = (hitbox.clone(), hits.clone(), state.clone(), pointer.clone(), view.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if !phase.bubble() || !interactive || !hitbox.is_hovered(window) {
                return;
            }
            let (x, y) = to_chart(event.position);
            let (wx, wy) = (f(event.position.x), f(event.position.y));
            let (armed, splitting) = {
                let s = state.read(cx);
                (s.draw_tool.is_some(), s.splitting)
            };
            match event.button {
                MouseButton::Left if armed => state.edit(cx, |s| s.begin_draw(x, y)),
                // Split Task: the click is where the work stops.
                MouseButton::Left if splitting => match hits.at(x, y) {
                    Some(Target::Bar { index, .. } | Target::Piece { index, .. }) => state.edit(cx, |s| {
                        let at = scale.at_work_x(&s.project.calendar, x);
                        s.select(index);
                        s.split_task_at(index, at);
                    }),
                    _ => state.edit(cx, |s| s.arm_split()),
                },
                MouseButton::Left => match hits.at(x, y) {
                    Some(Target::Piece { index, piece }) if event.click_count < 2 => {
                        pointer.borrow_mut().piece_drag = Some(PieceDrag { index, piece, origin_x: wx, delta_x: 0.0 });
                        state.edit(cx, |s| s.select(index));
                        let _ = view.update(cx, |_, cx| cx.notify());
                    }
                    Some(Target::Piece { index, .. }) => {
                        press(&state, Some(Target::Bar { index, zone: Zone::Body, width: 0.0 }), event, wx, cx)
                    }
                    target => press(&state, target, event, wx, cx),
                },
                MouseButton::Right => {
                    let target = if armed { None } else { hits.at(x, y) };
                    state.edit(cx, |s| match target {
                        // Opening the shape's own settings, the way a right
                        // click on a task opens its menu.
                        Some(Target::Drawing(id)) => {
                            s.cancel_draw_drag();
                            s.selected_drawing = Some(id);
                            s.dialog = Some(Dialog::FormatDrawing(id));
                        }
                        Some(Target::Bar { index, .. } | Target::Piece { index, .. }) => {
                            s.open_task_menu(index, wx, wy)
                        }
                        _ => s.open_chart_menu(wx, wy),
                    });
                }
                _ => {}
            }
        });
    }

    // ---- moving ---------------------------------------------------------
    {
        let (hitbox, hits, state, shared, layout, pointer, view) = (
            hitbox.clone(),
            hits.clone(),
            state.clone(),
            shared.clone(),
            layout.clone(),
            pointer.clone(),
            view.clone(),
        );
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if !phase.bubble() {
                return;
            }
            let (x, y) = to_chart(event.position);
            let inside = bounds.contains(&event.position);
            // A piece of a split task follows the pointer until it is let go.
            let moved_piece = {
                let mut p = pointer.borrow_mut();
                match p.piece_drag.as_mut() {
                    Some(drag) if inside => {
                        drag.delta_x = f(event.position.x) - drag.origin_x;
                        true
                    }
                    Some(_) => {
                        p.piece_drag = None;
                        true
                    }
                    None => false,
                }
            };
            if moved_piece {
                let _ = view.update(cx, |_, cx| cx.notify());
            }
            let (bar, draw, sheet) = {
                let s = state.read(cx);
                (s.bar_drag.is_some(), s.draw_drag.is_some(), s.draw_tool.is_some())
            };
            if interactive && (bar || draw) {
                if inside {
                    let wx = f(event.position.x);
                    state.edit(cx, |s| {
                        if bar {
                            s.update_bar_drag(wx);
                        }
                        if draw {
                            s.update_draw_drag(x, y);
                        }
                    });
                } else {
                    // Leaving the pane lets go of whatever was being dragged,
                    // rather than leaving it running with nothing to finish it.
                    state.edit(cx, |s| {
                        s.cancel_bar_drag();
                        s.cancel_draw_drag();
                    });
                }
            }

            // Pointing at something is reading, not editing, so it works in
            // a report too: the row it belongs to lights up beside it.
            let target = if hitbox.is_hovered(window) && !sheet && !draw {
                hits.at(x, y)
            } else {
                None
            };
            track_hover(&pointer, &shared, &state, &view, target, interactive, cx);

            // Where this planner's pointer is, for the others in a live
            // session. Minutes rather than pixels, so it means the same thing
            // to somebody reading it at a different zoom. Worked out from the
            // layout's own rows rather than by asking the plan to lay itself
            // out again on every move.
            if interactive && plan_rows && inside {
                let at = (y >= 0.0)
                    .then(|| layout.rows.get((y / ROW_H).floor() as usize))
                    .flatten()
                    .and_then(|row| match row {
                        &GroupRow::Task(index) => Some(crate::cloud::live::Pointer::Chart {
                            row: index as i64,
                            minutes: (x / px_per_day * 1440.0).round() as i64,
                        }),
                        GroupRow::Band { .. } => None,
                    });
                if *shared.pointing.0.read(cx) != at {
                    // Nothing renders from this, so it is written without a
                    // notify; the timer that talks to the session reads it.
                    shared.pointing.0.update(cx, |pointing, _| *pointing = at);
                }
            }
        });
    }

    // ---- letting go -----------------------------------------------------
    {
        let (state, pointer, view) = (state.clone(), pointer.clone(), view.clone());
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if !phase.bubble() || !interactive || event.button != MouseButton::Left {
                return;
            }
            let piece = pointer.borrow_mut().piece_drag.take();
            if let Some(drag) = piece {
                // Measured in working time on the task's own calendar, from
                // where the piece began to where it was dropped.
                state.edit(cx, |s| {
                    let pieces = aop_core::schedule::task_pieces(&s.project, drag.index);
                    let Some(&(from, _)) = pieces.get(drag.piece) else {
                        return;
                    };
                    let x = scale.x_work(&s.project.calendar, from) + drag.delta_x;
                    let to = scale.at_work_x(&s.project.calendar, x);
                    let calendar = aop_core::effective_calendar(&s.project, drag.index);
                    let minutes = if to >= from {
                        calendar.work_minutes_between(from, to)
                    } else {
                        -calendar.work_minutes_between(to, from)
                    };
                    s.move_segment(drag.index, drag.piece, minutes);
                });
                let _ = view.update(cx, |_, cx| cx.notify());
                return;
            }
            let (bar, draw) = {
                let s = state.read(cx);
                (s.bar_drag.is_some(), s.draw_drag.is_some())
            };
            // A click quick enough to finish before anything moved still has
            // to end the drag, or it would be left running.
            if bar || draw {
                state.edit(cx, |s| {
                    if bar {
                        s.finish_bar_drag(px_per_day);
                    }
                    if draw {
                        s.finish_draw_drag();
                    }
                });
            }
        });
    }

    // ---- the wheel ------------------------------------------------------
    {
        let (hitbox, shared, layout) = (hitbox.clone(), shared.clone(), layout.clone());
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if !phase.bubble() || !interactive || !hitbox.should_handle_scroll(window) {
                return;
            }
            let (mut dx, mut dy) = match event.delta {
                ScrollDelta::Pixels(delta) => (f(delta.x), f(delta.y)),
                ScrollDelta::Lines(delta) => (
                    delta.x as f64 * WHEEL_LINE * WHEEL_SPEED,
                    delta.y as f64 * WHEEL_LINE * WHEEL_SPEED,
                ),
            };
            // A mouse with one wheel scrolls sideways with shift held.
            if event.modifiers.shift && dx == 0.0 {
                (dx, dy) = (dy, 0.0);
            }
            // A positive delta moves the content down, which is scrolling up.
            scroll_by(&shared, &layout, (-dx, -dy), (view_w, view_h), cx);
            cx.stop_propagation();
        });
    }
}

/// A left press on the chart.
fn press(
    state: &gpui::Entity<AppState>,
    target: Option<Target>,
    event: &MouseDownEvent,
    wx: f64,
    cx: &mut App,
) {
    let double = event.click_count >= 2;
    match target {
        Some(Target::Drawing(id)) => state.edit(cx, |s| {
            if double {
                // The shape's own settings, the way double clicking a task
                // opens its information.
                s.cancel_draw_drag();
                s.dialog = Some(Dialog::FormatDrawing(id));
            } else {
                s.begin_drawing_move(id);
            }
        }),
        Some(Target::Bar { index, zone, width }) => state.edit(cx, |s| {
            if double {
                s.cancel_bar_drag();
                s.dialog = Some(Dialog::TaskInformation(index));
                return;
            }
            let whole = if event.modifiers.shift { BarDragKind::Link } else { BarDragKind::Move };
            match zone {
                Zone::Progress => s.begin_bar_drag(index, BarDragKind::Progress, wx, width),
                Zone::Resize => s.begin_bar_drag(index, BarDragKind::Resize, wx, width),
                Zone::Whole | Zone::Marker => s.begin_bar_drag(index, whole, wx, width),
                Zone::Body | Zone::Summary => s.select(index),
            }
        }),
        // A press on bare canvas lets go of any selected shape.
        _ => {
            if state.read(cx).selected_drawing.is_some() {
                state.edit(cx, |s| s.selected_drawing = None);
            }
        }
    }
}

/// Note what the pointer is over, and tell whoever needs to know.
fn track_hover(
    pointer: &Rc<RefCell<PointerState>>,
    shared: &Shared,
    state: &gpui::Entity<AppState>,
    view: &WeakEntity<GanttChart>,
    target: Option<Target>,
    interactive: bool,
    cx: &mut App,
) {
    let previous = {
        let mut p = pointer.borrow_mut();
        if p.target == target {
            return;
        }
        p.target = target;
        p.hover_written
    };
    let bar = match target {
        Some(Target::Bar { index, .. } | Target::Piece { index, .. }) => Some(index),
        _ => None,
    };
    if bar != previous {
        let shown = *shared.hovered.0.read(cx);
        // Only clear a highlight this chart put there.
        if bar.is_some() || shown == previous {
            shared.hovered.0.update(cx, |hovered, cx| {
                *hovered = bar;
                cx.notify();
            });
        }
        pointer.borrow_mut().hover_written = bar;
    }
    // A link being dragged out needs to know which bar it would land on.
    if interactive
        && let Some(index) = bar
        && state.read(cx).bar_drag.is_some_and(|d| d.kind == BarDragKind::Link)
    {
        state.edit(cx, |s| s.set_bar_hover(index));
    }
    // The cursor and the tooltip both follow the target.
    let _ = view.update(cx, |_, cx| cx.notify());
}

/// What one frame of the body is drawn from, beyond the plan itself.
struct Frame<'a> {
    layout: &'a ChartLayout,
    interactive: bool,
    left: f64,
    top: f64,
    view_w: f64,
    view_h: f64,
    hovered: Option<usize>,
    piece_drag: Option<PieceDrag>,
}

/// Work out one frame of the body: what to paint, and where it went.
fn build_body(
    s: &AppState,
    frame: &Frame,
    c: &Colours,
    palette: Palette,
    font: &Font,
    origin: Point<Pixels>,
) -> (Painter, HitMap) {
    let layout = frame.layout;
    let project = &s.project;
    let calendar = &project.calendar;
    let scale = Scale { origin: layout.from, px_per_day: layout.px_per_day };
    let rows_len = layout.rows.len();

    // Only the rows inside the viewport are drawn, and only the stretch of
    // timescale it shows. A report is never scrolled, so there is no viewport
    // to window against: it draws every row and the whole timescale, or the
    // chain would print with pieces of itself missing.
    let (window, span) = if frame.interactive {
        let first = ((frame.top.max(0.0) / ROW_H).floor() as usize).min(rows_len);
        let end = (((frame.top + frame.view_h) / ROW_H).ceil() as usize + 1).clamp(first, rows_len);
        (
            RowWindow { first, end },
            SpanWindow { left: frame.left, right: frame.left + frame.view_w },
        )
    } else {
        (
            RowWindow { first: 0, end: rows_len },
            SpanWindow { left: f64::NEG_INFINITY, right: f64::INFINITY },
        )
    };

    let mut p = Painter::new(f(origin.x) - frame.left, f(origin.y) - frame.top);
    let mut hits = HitMap {
        first: window.first,
        bars: (window.first..window.end).map(|_| None).collect(),
        interactive: frame.interactive,
        ..HitMap::default()
    };

    // Furniture that runs the width of the chart is cut to the stretch on
    // screen, and furniture that runs its height to the rows on screen: a
    // box as tall as a hundred and fifty thousand rows is three million
    // pixels of paint for forty rows' worth of view.
    let wide_left = span.left.max(0.0);
    let wide_w = (span.right.min(layout.width) - wide_left).max(0.0);
    let band_top = window.first as f64 * ROW_H;
    let band_h = (window.end - window.first) as f64 * ROW_H;

    // ---- shaded days, banded rows, gridlines -----------------------------
    //
    // All held in order, so the stretch of each that is on screen is a pair
    // of binary searches.
    let library = &project.bar_style_rows;
    let shade = plan_colour(palette, &layout.nonworking_colour, c.nonworking);
    let shade_days = |p: &mut Painter| {
        let day = scale.px_per_day;
        let from = layout.nonworking.partition_point(|x| x + day < span.left);
        let to = layout.nonworking.partition_point(|x| *x <= span.right);
        for &x in &layout.nonworking[from..to.max(from)] {
            p.rect(x, band_top, day, band_h, shade);
        }
    };
    if layout.nonworking_draw == NonworkingDraw::Behind {
        shade_days(&mut p);
    }

    let from = layout.band_lines.partition_point(|line| *line < window.first);
    let to = layout.band_lines.partition_point(|line| *line < window.end);
    for &line in &layout.band_lines[from..to.max(from)] {
        p.rect(wide_left, line as f64 * ROW_H, wide_w, ROW_H, c.grid_header);
    }

    let gridlines = &library.gridlines;
    if s.grid_rows {
        let spec = gridlines.spec(GridLine::GanttRows);
        for line in window.first..(window.end + 1).min(rows_len + 1) {
            let (kind, colour) = spec.at(line);
            rule(&mut p, (wide_left, line as f64 * ROW_H, wide_w, 1.0), kind, plan_colour(palette, colour, c.grid_line));
        }
    }
    // The columns of each tier, from the date's own pixel rightwards, the way
    // the timescale places its cell borders, so the rule under a tick and
    // the rule beside its label are the same rule. The bottom tier's are the
    // Format tab's column lines; the upper tiers' are off until the
    // Gridlines dialog turns them on.
    let tier_lines = [GridLine::TopTierColumns, GridLine::MiddleTierColumns, GridLine::BottomTierColumns];
    let first_tier = tier_lines.len() - layout.tiers.len().min(tier_lines.len());
    for (tier, line) in layout.tiers.iter().zip(&tier_lines[first_tier..]) {
        let lowest = *line == GridLine::BottomTierColumns || layout.tiers.len() == 1;
        let line = if lowest { GridLine::BottomTierColumns } else { *line };
        if line == GridLine::BottomTierColumns && !s.grid_columns {
            continue;
        }
        let spec = gridlines.spec(line);
        let shown = tick_window(&tier.ticks, &scale, &span);
        let first = shown.start;
        for (n, tick) in tier.ticks[shown].iter().enumerate() {
            let (kind, colour) = spec.at(first + n);
            rule(&mut p, (scale.x(tick.from), band_top, 1.0, band_h), kind, plan_colour(palette, colour, c.grid_line));
        }
    }

    // ---- annotations drawn under the plan ------------------------------
    //
    // The placement maths lives in the core so screen and print cannot
    // drift. The map borrows the layout's bar geometry, so a shape pinned to
    // a bar lands on exactly the bar that was drawn.
    let map = ChartView { scale, boxes: &layout.boxes };
    // A shape being slid follows the pointer without the plan being touched:
    // the move lands as one undo step on release rather than one per frame.
    let placed = |d: &Drawing| {
        let (dx, dy) = match s.draw_drag {
            Some(drag) if drag.kind == DrawDragKind::Move(d.id) => drag.delta(),
            _ => (0.0, 0.0),
        };
        place(d, &map)
            .map(|at| Placement { x: at.x + dx, y: at.y + dy, ..at })
            .filter(|at| shape_shows(*at, &span, &window))
    };
    let drawings = |p: &mut Painter, hits: &mut Vec<HitShape>, behind: bool| {
        if !s.show_drawings {
            return;
        }
        for d in project.drawings.iter().filter(|d| d.behind_bars == behind) {
            let Some(at) = placed(d) else {
                continue;
            };
            draw_shape(p, d, at, s.selected_drawing == Some(d.id), c, palette, font);
            // A locked shape lets the pointer through to the bars underneath,
            // which is the point of locking one. A report is locked all over.
            if frame.interactive && !d.locked {
                hits.push(HitShape { id: d.id, hit: shape_hit(d, at) });
            }
        }
    };
    drawings(&mut p, &mut hits.behind, true);

    // ---- dependency arrows -------------------------------------------
    //
    // The index gives back the arrows that cross the window and nothing
    // else.
    let link_style = library.layout.link_style;
    if s.show_links && link_style != LinkStyle::Hidden {
        for link in layout.links.crossing(window).filter_map(|i| project.links.get(i)) {
            // The Layout dialog's straight links run end to end, with the
            // head turned the way the line arrives.
            if link_style == LinkStyle::Straight {
                if let Some((from, to)) = straight_link(&layout.boxes, link) {
                    p.stroke(&[from, to], 1.0, c.link_arrow, None);
                    arrow_tip(&mut p, from, to, c.link_arrow, 1.0);
                }
                continue;
            }
            let Some((runs, head_x, head_y, downward)) =
                arrow_path(&layout.boxes, link.predecessor, link.successor, link.kind)
            else {
                continue;
            };
            for run in runs {
                p.rect(run.x, run.y, run.w, run.h, c.link_arrow);
            }
            if downward {
                p.polygon(
                    &[(head_x - 3.0, head_y), (head_x + 3.0, head_y), (head_x, head_y + 5.0)],
                    c.link_arrow,
                );
            } else {
                p.polygon(
                    &[(head_x - 5.0, head_y - 3.0), (head_x, head_y), (head_x - 5.0, head_y + 3.0)],
                    c.link_arrow,
                );
            }
        }
    }

    // ---- bars ----------------------------------------------------------
    //
    // Sliced, not filtered. The rows are held in the order they are drawn
    // in, so the rows on screen are a range of the plan rather than a
    // property of it. What is left to test is the other axis: a row can be
    // on screen while its bar is a year off to the side.
    let styles = &project.bar_styles;
    // The critical colouring is a view option, off by default, and a report
    // of the critical path that drew it in the ordinary bar colour would be
    // telling the reader nothing.
    let show_critical = s.show_critical || !frame.interactive;
    let judge = Judge::of(project, show_critical);
    let show = &library.show;
    let bar_h = bar_height(library);
    let drag = s.bar_drag;
    let lines = || {
        layout.rows[window.lines()]
            .iter()
            .enumerate()
            .map(|(offset, row)| (window.first + offset, row))
            .filter_map(task_line)
    };
    for (line, index) in lines() {
        let Some(task) = project.tasks.get(index) else {
            continue;
        };
        let Some(geometry) = layout.boxes.get(task.id) else {
            continue;
        };
        let (left, right) = (geometry.left, geometry.right);
        let deadline_x = task.deadline.map(|at| scale.x_work(calendar, at));
        // The trailing label reaches past the bar's own end.
        let shows = span.overlaps(left, right + BAR_LABEL_REACH)
            || deadline_x.is_some_and(|x| span.overlaps(x - 5.0, x + 5.0));
        // Project's Hide Task Bar: the row stays, its bar does not.
        if !shows || task.hide_bar {
            continue;
        }

        let summary = project.is_summary(index);
        let y = line as f64 * ROW_H;
        let centre = y + ROW_H / 2.0;
        let bar_w = (right - left).max(2.0);

        // A live drag previews by shifting the bar as the pointer moves.
        let (ghost_dx, ghost_w, ghost_pct) = match drag {
            Some(d) if d.row == index => match d.kind {
                BarDragKind::Move => (d.delta_x, bar_w, task.percent_complete),
                BarDragKind::Resize => (0.0, (bar_w + d.delta_x).max(2.0), task.percent_complete),
                BarDragKind::Progress => (0.0, bar_w, d.preview_percent()),
                BarDragKind::Link => (0.0, bar_w, task.percent_complete),
            },
            _ => (0.0, bar_w, task.percent_complete),
        };
        let dragging_this = drag.is_some_and(|d| d.row == index);
        let hovered = frame.hovered == Some(index);

        // The Format tab's Baseline picker chooses which of the eleven is
        // drawn.
        if s.show_baseline
            && let Some(base) = task.baselines.get(show.baseline as usize).copied().flatten()
        {
            let from = scale.x_work(calendar, base.start);
            let to = scale.x_work(calendar, base.finish);
            p.rect(from, y + ROW_H - 5.0, (to - from).max(2.0), 3.0, plan_colour(palette, &styles.baseline, c.baseline));
        }

        if s.show_slack && !summary && task.scheduled.total_slack_minutes > 0 {
            let slack_x = scale.x_work(calendar, task.scheduled.late_finish);
            if slack_x > right {
                p.stroke(&[(right, centre), (slack_x, centre)], 1.0, c.slack, Some(&[3.0, 2.0]));
            }
        }

        // Slippage, as Project's check box draws it: a thin line from where
        // the baseline had the task starting to where it starts now.
        if show.slippage
            && let Some(base) = task.baselines.get(show.baseline as usize).copied().flatten()
        {
            let from = scale.x_work(calendar, base.start);
            if (from - left).abs() >= 1.0 {
                p.rect(from.min(left), centre - 0.5, (from - left).abs(), 1.0, c.ink_soft);
            }
        }

        // A band across the whole row, so a milestone, which has no bar edge
        // to outline, still says it is the one being pointed at.
        if hovered {
            p.rect(wide_left, y, wide_w, ROW_H, c.selection);
        }

        // The Task Path colours and Late Tasks recolour the bar itself, as
        // they do in Project; the path wins, being what was asked about.
        let accent = core_gantt::bar_accent(layout, project, index, &judge);

        let slot = line - window.first;
        let bar = BarInput {
            index,
            line,
            left,
            right,
            ghost_dx,
            ghost_w,
            ghost_pct,
            accent,
            live: dragging_this || hovered,
            dragging: dragging_this,
            piece_drag: frame.piece_drag.filter(|d| d.index == index).map(|d| (d.piece, d.delta_x)),
            bar_h,
        };
        let context = StyleContext { s, judge: &judge, scale: &scale, span: &span, c, palette, look: layout.look };
        let (hit, labels) = draw_styled(&mut p, &context, &layout.styled, &bar);
        hits.bars[slot] = Some(hit);

        // The deadline, as the chart has always marked it: an arrow pointing
        // down at the date, turning to the colour of a miss once the finish
        // has gone past it. The other views have a Deadline row for it.
        if layout.look == ChartLook::Chart
            && let (Some(x), Some(at)) = (deadline_x, task.deadline)
        {
            let colour = if task.scheduled.finish > at { c.danger } else { c.warn };
            p.rect(x - 0.75, y + 2.0, 1.5, 6.0, colour);
            p.polygon(&[(x - 4.0, y + 7.0), (x + 4.0, y + 7.0), (x, y + 12.0)], colour);
        }

        // The text goes on last, so no bar of the task is drawn over it. It
        // takes the row's Text Styles (colour, bold, italic, size, family),
        // as Project's bar text follows the category's style.
        let style = s.text_styles.style_for(&s.project, index);
        let face = styled_font(font, &style);
        let ink = (!style.colour.trim().is_empty()).then(|| palette.resolve(&style.colour)).flatten();
        let scale_to = (style.size_pt > 0.0).then(|| style.size_pt * 4.0 / 3.0 * 0.85);
        for label in labels {
            let size = scale_to.map_or(label.size, |size| size.clamp(6.0, 18.0));
            p.text(label.text, label.at, size, ink.unwrap_or(label.colour), &face, label.centre);
        }
    }

    // ---- what the plan is waiting on ------------------------------------
    //
    // Something outside the plan gets its own mark on the row that waits
    // for it, at the date it lands: a pin through the row, because it is a
    // date nothing in the plan can move.
    for (line, index) in lines() {
        let y = line as f64 * ROW_H;
        for (slot, entry) in project.externals_of(index).into_iter().enumerate() {
            let x = scale.x_work(calendar, entry.available);
            if !span.overlaps(x - 4.0, x + 4.0) {
                continue;
            }
            let mid = y + ROW_H / 2.0;
            p.rect(x - 0.75, y + 1.0, 1.5, ROW_H - 2.0, c.contextual);
            p.polygon(&[(x - 4.0, mid - 5.0), (x + 4.0, mid - 5.0), (x, mid + 1.0)], c.contextual);
            hits.externals.push(HitExternal { line, x, index, slot });
        }
    }

    // ---- annotations drawn over the plan --------------------------------
    drawings(&mut p, &mut hits.over, false);

    // ---- nonworking time in front of the bars ---------------------------
    if layout.nonworking_draw == NonworkingDraw::InFront {
        shade_days(&mut p);
    }

    // ---- the date lines -----------------------------------------------
    let down = |p: &mut Painter, x: f64, spec: &LineSpec, width: f64, fallback: Hsla| {
        if let Some(dashes) = line_dashes(spec.kind) {
            let colour = plan_colour(palette, &spec.colour, fallback);
            p.stroke(&[(x, band_top), (x, band_top + band_h)], width, colour, dashes);
        }
    };
    if let Some(x) = layout.today_x {
        down(&mut p, x, &gridlines.spec(GridLine::CurrentDate), 1.0, c.today);
    }
    // The status date line was the Tracking Gantt's alone; once the
    // Gridlines dialog has set it, it is drawn on every Gantt view, as
    // Project draws it. A hidden one is simply never given an x to draw at.
    let status_set = gridlines.lines.contains_key(&GridLine::StatusDate);
    if (layout.view == ViewKind::TrackingGantt || status_set)
        && s.grid_status_date
        && let Some(at) = project.status_date
    {
        down(&mut p, scale.x(at), &gridlines.spec(GridLine::StatusDate), 1.4, c.contextual);
    }
    down(&mut p, scale.x(project.start_date), &gridlines.spec(GridLine::ProjectStart), 1.0, c.contextual);
    down(&mut p, scale.x(project.finish_date), &gridlines.spec(GridLine::ProjectFinish), 1.0, c.contextual);

    // ---- progress lines ------------------------------------------------
    //
    // Each runs down the rows on screen, bending to every task's progress
    // point, so it costs a windowful of rows like everything else here.
    let progress = &library.progress;
    for (at, current) in fmt::progress_dates(progress, project) {
        let (kind, colour) =
            if current { (progress.current_kind, &progress.current_colour) } else { (progress.other_kind, &progress.other_colour) };
        let Some(dashes) = line_dashes(kind) else {
            continue;
        };
        let colour = plan_colour(palette, colour, if current { c.danger } else { c.warn });
        let x = scale.x_work(calendar, at);
        let mut points = vec![(x, band_top)];
        for (line, index) in lines() {
            if let Some(point) = fmt::progress_point(project, index, at, progress.relation) {
                points.push((scale.x_work(calendar, point), line as f64 * ROW_H + ROW_H / 2.0));
            }
        }
        points.push((x, band_top + band_h));
        p.stroke(&points, 1.4, colour, dashes);
        if progress.show_date {
            let label = at.format(s.date_pattern()).to_string();
            p.text(label, (x + 3.0, frame.top.max(0.0), 14.0), LABEL_SIZE - 1.0, colour, font, None);
        }
    }

    // ---- the shape being pulled out ------------------------------------
    //
    // Deliberately not the shape itself: a dashed outline says "this is
    // where it will go" without pretending the shape exists before the
    // pointer is let go.
    if let Some(drag) = s.draw_drag
        && let DrawDragKind::New(kind) = drag.kind
        && let Some((x, y, dx, dy)) = drag.band()
    {
        let (dx, dy) = if kind == ShapeKind::Line { snap_vertical(dx, dy) } else { (dx, dy) };
        if matches!(kind, ShapeKind::Line | ShapeKind::Arrow) {
            p.stroke(&[(x, y), (x + dx, y + dy)], 1.5, c.accent_bright, Some(&[4.0, 3.0]));
        } else {
            let band = Placement { x, y, w: dx, h: dy }.normalised();
            p.boxed(
                (band.x - 0.5, band.y - 0.5, band.w + 1.0, band.h + 1.0),
                0.0,
                gpui::transparent_black(),
                1.0,
                c.accent_bright,
                BorderStyle::Dashed,
            );
        }
    }

    (p, hits)
}


// ---------------------------------------------------------------- formatting

/// The view the chart is drawing.
///
/// Usually the view on screen. Under a view that has no chart of its own
/// (Resource Usage, say), the only chart on screen is the Leveling Gantt in
/// the Details pane, and it has to be drawn as the Leveling Gantt rather than
/// as whatever the view above it is. Everything in the chart that depends on
/// the view reads it through here.
pub fn drawn_view(s: &AppState) -> ViewKind {
    let below = crate::views::forms::details().lower == Some(crate::views::forms::Lower::LevelingGantt);
    if below && !s.view.has_chart() {
        ViewKind::LevelingGantt
    } else {
        s.view
    }
}

/// The bar style set a view draws with, for the Gantt views.
pub fn gantt_kind(view: ViewKind) -> Option<GanttKind> {
    Some(match view {
        ViewKind::GanttChart => GanttKind::GanttChart,
        ViewKind::TrackingGantt => GanttKind::TrackingGantt,
        ViewKind::DetailGantt => GanttKind::DetailGantt,
        ViewKind::LevelingGantt => GanttKind::LevelingGantt,
        ViewKind::MultipleBaselinesGantt => GanttKind::MultipleBaselines,
        ViewKind::BarRollup => GanttKind::BarRollup,
        ViewKind::MilestoneRollup => GanttKind::MilestoneRollup,
        _ => return None,
    })
}

/// The dash pattern for a line type: `None` when the line is not drawn at
/// all, `Some(None)` when it is solid.
fn line_dashes(kind: LineType) -> Option<Option<&'static [f64]>> {
    (kind != LineType::None).then(|| kind.dashes())
}

/// A gridline one pixel thick along a box, solid as a fill and otherwise
/// stroked along its middle with the type's dashes.
fn rule(p: &mut Painter, (x, y, w, h): (f64, f64, f64, f64), kind: LineType, colour: Hsla) {
    match line_dashes(kind) {
        None => {}
        Some(None) => p.rect(x, y, w, h, colour),
        Some(dashes) => {
            let points = if w >= h { [(x, y + h / 2.0), (x + w, y + h / 2.0)] } else { [(x + w / 2.0, y), (x + w / 2.0, y + h)] };
            p.stroke(&points, 1.0, colour, dashes);
        }
    }
}

/// What a frame draws styled bars against.
#[derive(Clone, Copy)]
struct StyleContext<'a> {
    s: &'a AppState,
    judge: &'a Judge,
    scale: &'a Scale,
    span: &'a SpanWindow,
    c: &'a Colours,
    palette: Palette,
    look: ChartLook,
}

impl<'a> StyleContext<'a> {
    fn core(&self) -> core_gantt::StyleContext<'a> {
        core_gantt::StyleContext {
            project: &self.s.project,
            judge: self.judge,
            scale: self.scale,
            span: self.span,
            look: self.look,
            bar_text: self.s.bar_text,
            date_pattern: self.s.date_pattern(),
            measure: &Estimate::CHART,
        }
    }
}

/// The chart's font with a Text Styles family, weight and slant laid over it.
fn styled_font(base: &Font, style: &aop_core::textstyle::TextStyle) -> Font {
    let mut font = base.clone();
    if !style.family.trim().is_empty() {
        font.family = SharedString::from(style.family.trim().to_string());
    }
    if style.bold {
        font.weight = gpui::FontWeight::BOLD;
    }
    if style.italic {
        font.style = gpui::FontStyle::Italic;
    }
    font
}

/// A piece of text a styled bar wants written, kept until every row of the
/// task is drawn so no bar of it covers the text.
struct BarLabel {
    text: String,
    at: (f64, f64, f64),
    size: f32,
    colour: Hsla,
    centre: Option<f64>,
}

impl BarLabel {
    /// Where the chart writes a label the layout anchored. The painter
    /// writes from the left, so text that ends at its x is moved back by the
    /// chart's estimate of its width.
    fn of(label: &core_gantt::BarLabel, c: &Colours) -> Self {
        let x = match label.anchor {
            Anchor::End => label.x - label.text.chars().count() as f64 * LEFT_LABEL_CHAR_W,
            Anchor::Start | Anchor::Centre => label.x,
        };
        BarLabel {
            text: label.text.clone(),
            at: (x, label.y, label.h),
            size: label.size,
            colour: crate::paint::token(c, label.ink),
            centre: if label.anchor == Anchor::Centre { label.room } else { None },
        }
    }
}

/// Draw one task with bar style rows, as Project draws any Gantt view.
/// Where every row goes, its ends and the text around it is
/// `aop_core::view::gantt::styled_bar`; this paints what it laid out.
/// Returns where the task can be pointed at, which is its own span whatever
/// the styles drew, and the text the rows put around the bar, for the caller
/// to write last.
fn draw_styled(p: &mut Painter, context: &StyleContext, rows: &[BarStyleRow], bar: &BarInput) -> (HitBar, Vec<BarLabel>) {
    let StyleContext { s, c, palette, look, .. } = *context;
    let chart = look == ChartLook::Chart;
    let project = &s.project;
    let laid = core_gantt::styled_bar(&context.core(), rows, bar);
    let y = bar.line as f64 * ROW_H;
    let centre = y + ROW_H / 2.0;

    for segment in &laid.segments {
        let colour = crate::paint::paint(c, palette, &segment.colour);
        // The chart fades only the fill of the bar being dragged; Project's
        // views fade whatever is under the pointer.
        let fill = if segment.faded { colour.opacity(0.85) } else { colour };
        let colour = if chart { colour } else { fill };
        match &segment.draw {
            SegmentDraw::Bracket { left, right, y, occurrences } => bracket(p, (*left, *right, *y), occurrences.as_deref(), colour),
            SegmentDraw::ChartBar { x1, x2, top, h, pieces } => chart_bar(p, c, (*x1, *x2, *top, *h), pieces, fill, bar.live),
            SegmentDraw::ChartProgress { x1, x2, centre, pieces, percent } => {
                chart_progress(p, (*x1, *x2, *centre), pieces, *percent, colour)
            }
            SegmentDraw::Band { runs, top, h, f0, f1, join } => {
                if let Some((from, to, at)) = join {
                    p.stroke(&[(*from, *at), (*to, *at)], 1.0, colour, Some(&[2.0, 2.0]));
                }
                for &(a, b) in runs {
                    if f0 == f1 {
                        let ly = top + f0 * h;
                        let dashes: Option<&[f64]> = if segment.pattern == fmt::Pattern::Dashed { Some(&[3.0, 2.0]) } else { None };
                        p.stroke(&[(a, ly), (b, ly)], 1.0, colour, dashes);
                    } else {
                        fill_pattern(p, (a, top + f0 * h, b - a, (f1 - f0) * h), segment.pattern, colour);
                    }
                }
            }
            SegmentDraw::Nothing => {}
        }
        for end in &segment.ends {
            // The chart's edges brighten under the pointer, and a manual
            // task's brackets are part of its edge.
            let end_colour = if end.live_accent { c.accent_bright } else { plan_colour(palette, &end.colour, colour) };
            if end.chart_bracket {
                chart_bracket_end(p, end.x, (segment.top, segment.h), end.shape == fmt::EndShape::BracketLeft, end_colour);
            } else if end.chart_diamond {
                // The chart's milestone is the same diamond at any bar
                // height, as it always was.
                let (x, d) = (end.x, MILESTONE_HALF);
                p.polygon(&[(x, segment.centre - d), (x + d, segment.centre), (x, segment.centre + d), (x - d, segment.centre)], end_colour);
            } else {
                draw_end(p, end.shape, end.kind, (end.x, segment.top, segment.h), end_colour);
            }
        }
    }
    let labels = laid.labels.iter().map(|label| BarLabel::of(label, c)).collect();

    // Lines between the bar rows, when the row holds more than one and the
    // Gridlines dialog asks for them.
    let spec = project.bar_style_rows.gridlines.spec(GridLine::BarRows);
    for lane in 1..laid.lanes {
        let (kind, colour) = spec.at(lane);
        let at = (bar.left.min(bar.right), y + 1.0 + lane as f64 * laid.lane_h, (bar.right - bar.left).abs().max(1.0), 1.0);
        rule(p, at, kind, plan_colour(palette, colour, c.grid_line));
    }

    let shape = if laid.marker {
        BarShape::Marker { x: bar.left, centre }
    } else if laid.summary {
        BarShape::Summary { left: bar.left, right: bar.right, top: y + (ROW_H - SUMMARY_H) / 2.0 }
    } else {
        BarShape::Bar {
            left: bar.left,
            right: bar.right,
            ghost_left: bar.left + bar.ghost_dx,
            ghost_w: bar.ghost_w,
            // The hit test reaches the chart's own bar height down from
            // here, so a taller or shorter bar is hit across its middle.
            top: y + (ROW_H - BAR_H) / 2.0,
            width: (bar.right - bar.left).max(2.0),
        }
    };
    (HitBar { index: bar.index, shape, pieces: laid.pieces }, labels)
}

/// The chart's own bar: a box with rounded corners and an edge, which
/// brightens and thickens under the pointer, or the pieces of a split task
/// in such boxes along a dotted line in the edge colour.
fn chart_bar(p: &mut Painter, c: &Colours, (x1, x2, top, h): (f64, f64, f64, f64), shown: &[(f64, f64)], fill: Hsla, live: bool) {
    // A border is drawn inside the box it is on, while the stroke it stands
    // in for straddled the bar's own edge, so the box is grown by the width
    // of the border and moved back by half of it.
    let (edge, edge_colour) = if live { (1.4, c.accent_bright) } else { (0.6, c.bar_edge) };
    let piece = |p: &mut Painter, x: f64, w: f64| {
        p.boxed((x - edge / 2.0, top - edge / 2.0, w + edge, h + edge), 1.5, fill, edge, edge_colour, BorderStyle::Solid);
    };
    match (shown.first(), shown.last()) {
        (Some(first), Some(last)) => {
            let middle = top + h / 2.0;
            p.stroke(&[(first.0, middle), (last.0 + last.1, middle)], 1.0, edge_colour, Some(&[2.0, 2.0]));
            for &(x, w) in shown {
                piece(p, x, w);
            }
        }
        _ => piece(p, x1, (x2 - x1).max(2.0)),
    }
}

/// The chart's progress: a strip three pixels tall through the middle of
/// the bar, shared out along the pieces of a split task.
fn chart_progress(p: &mut Painter, (x1, x2, centre): (f64, f64, f64), shown: &[(f64, f64)], percent: u8, colour: Hsla) {
    if shown.is_empty() {
        if x2 - x1 > 0.5 {
            p.rect(x1, centre - 1.5, x2 - x1, 3.0, colour);
        }
        return;
    }
    let mut left = shown.iter().map(|(_, w)| w).sum::<f64>() * percent as f64 / 100.0;
    for &(x, w) in shown {
        let done = left.min(w);
        if done > 0.5 {
            p.rect(x, centre - 1.5, done, 3.0, colour);
        }
        left -= done;
    }
}

/// One end of the chart's manual-task brackets: a post a little taller than
/// the bar with a short tick in from each end of it.
fn chart_bracket_end(p: &mut Painter, x: f64, (top, h): (f64, f64), opening: bool, colour: Hsla) {
    p.rect(x - 0.75, top - 2.0, 1.5, h + 4.0, colour);
    let tick = if opening { x } else { x - 3.0 };
    p.rect(tick, top - 2.0, 3.0, 1.0, colour);
    p.rect(tick, top + h + 1.0, 3.0, 1.0, colour);
}

/// The summary bracket: the chart's summary bar, or for a recurring task
/// a mark for each occurrence along a faint line, as Project rolls the series
/// up rather than drawing one bracket over the whole span.
fn bracket(p: &mut Painter, (left, right, y): (f64, f64, f64), occurrences: Option<&[(f64, f64)]>, colour: Hsla) {
    let Some(occurrences) = occurrences else {
        summary_bar(p, left, right, y + (ROW_H - SUMMARY_H) / 2.0, colour);
        return;
    };
    let top = y + (ROW_H - BAR_H) / 2.0;
    p.rect(left, y + ROW_H / 2.0 - 0.5, (right - left).max(1.0), 1.0, colour.opacity(0.5));
    for &(from, to) in occurrences {
        p.rect(from, top, (to - from).max(2.0), BAR_H, colour);
    }
}

/// Fill a box with one of Project's bar patterns.
fn fill_pattern(p: &mut Painter, (x, y, w, h): (f64, f64, f64, f64), pattern: fmt::Pattern, colour: Hsla) {
    use fmt::Pattern as P;
    let frame = |p: &mut Painter, style: BorderStyle| {
        p.boxed((x, y, w, h), 0.0, gpui::transparent_black(), 1.0, colour, style);
    };
    // A diagonal family of strokes, `step` apart, cut to the box.
    let diagonals = |p: &mut Painter, rising: bool| {
        let step = 4.0;
        let mut k = x - h;
        while k < x + w {
            let (mut a, mut b) = ((k, y + h), (k + h, y));
            if !rising {
                a = (k, y);
                b = (k + h, y + h);
            }
            // Cut where the stroke leaves the box on either side.
            let clip = |(px_, py_): (f64, f64), (qx, qy): (f64, f64)| -> (f64, f64) {
                if px_ < x {
                    let t = (x - px_) / (qx - px_);
                    (x, py_ + (qy - py_) * t)
                } else if px_ > x + w {
                    let t = (px_ - (x + w)) / (px_ - qx);
                    (x + w, py_ + (qy - py_) * t)
                } else {
                    (px_, py_)
                }
            };
            let (a2, b2) = (clip(a, b), clip(b, a));
            if b2.0 > a2.0 {
                p.stroke(&[a2, b2], 1.0, colour, None);
            }
            k += step;
        }
    };
    match pattern {
        P::Solid => p.rect(x, y, w, h, colour),
        P::Hollow => frame(p, BorderStyle::Solid),
        P::Dashed => frame(p, BorderStyle::Dashed),
        P::Light => p.rect(x, y, w, h, colour.opacity(0.35)),
        P::Medium => p.rect(x, y, w, h, colour.opacity(0.65)),
        P::Lines => {
            frame(p, BorderStyle::Solid);
            let mut at = x + 2.0;
            while at < x + w {
                p.rect(at, y, 1.0, h, colour);
                at += 3.0;
            }
        }
        P::Dots => {
            frame(p, BorderStyle::Solid);
            let mut row = y + 2.0;
            while row < y + h - 1.0 {
                let mut at = x + 2.0;
                while at < x + w - 1.0 {
                    p.rect(at, row, 1.0, 1.0, colour);
                    at += 3.0;
                }
                row += 3.0;
            }
        }
        P::Hatch => {
            frame(p, BorderStyle::Solid);
            diagonals(p, true);
        }
        P::CrossHatch => {
            frame(p, BorderStyle::Solid);
            diagonals(p, true);
            diagonals(p, false);
        }
    }
}

/// Draw an end shape, filled, framed or dashed.
fn draw_end(p: &mut Painter, shape: fmt::EndShape, kind: fmt::EndKind, (x, top, h): (f64, f64, f64), colour: Hsla) {
    let outline = end_outline(shape, x, top, h);
    if outline.is_empty() {
        return;
    }
    match kind {
        fmt::EndKind::Solid => p.polygon(&outline, colour),
        fmt::EndKind::Framed | fmt::EndKind::Dashed => {
            let mut closed = outline.clone();
            closed.push(outline[0]);
            let dashes: Option<&[f64]> = if kind == fmt::EndKind::Dashed { Some(&[2.0, 1.5]) } else { None };
            p.stroke(&closed, 1.0, colour, dashes);
        }
    }
}

/// Project draws a summary as a flat spanning bar with a downward spike at
/// each end, so the rolled-up range reads at a glance.
fn summary_bar(p: &mut Painter, left: f64, right: f64, top: f64, fill: Hsla) {
    let ((x, y, w, h), opening, closing) = core_gantt::summary_outline(left, right, top);
    p.rect(x, y, w, h, fill);
    p.polygon(&opening, fill);
    p.polygon(&closing, fill);
}

// ---------------------------------------------------------------- drawings

/// The chart, as the placement maths in `aop_core::draw` wants to see it.
///
/// Borrowing the layout's bar geometry rather than rebuilding it means a shape
/// pinned to a bar lands on exactly the bar that was drawn, snapping and all.
struct ChartView<'a> {
    scale: Scale,
    boxes: &'a BarBoxes,
}

impl ChartMap for ChartView<'_> {
    fn px_per_day(&self) -> f64 {
        self.scale.px_per_day
    }

    fn row_h(&self) -> f64 {
        ROW_H
    }

    fn x_at(&self, at: NaiveDateTime) -> f64 {
        self.scale.x(at)
    }

    fn bar(&self, task: TaskId) -> Option<(f64, f64, f64)> {
        self.boxes.get(task).map(|b| (b.left, b.right, b.mid - ROW_H / 2.0))
    }
}

/// Whether a placed shape falls inside what the pane is showing.
///
/// The same two-way test the bars get: on a drawn row, and within the stretch
/// of timescale on screen.
fn shape_shows(at: Placement, span: &SpanWindow, window: &RowWindow) -> bool {
    let b = at.normalised();
    span.overlaps(b.x, b.x + b.w)
        && b.y + b.h >= window.first as f64 * ROW_H
        && b.y <= window.end as f64 * ROW_H
}

/// How far a selection outline stands off the shape it is around.
const SELECT_PAD: f64 = 3.0;

/// A line style as the lengths of its dashes.
///
/// `aop_core` keeps the pattern as a dash array, because that is what anything
/// printing the plan will want, and a path is broken up the same way.
fn dash_lengths(style: LineStyle) -> Option<Vec<f64>> {
    let pattern = style.dasharray()?;
    let lengths: Vec<f64> = pattern
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter_map(|n| n.parse::<f64>().ok())
        .filter(|n| *n > 0.0)
        .collect();
    (!lengths.is_empty()).then_some(lengths)
}

/// The points round an ellipse, closed.
fn ellipse(b: Placement) -> Vec<(f64, f64)> {
    const STEPS: usize = 48;
    let (cx, cy, rx, ry) = (b.x + b.w / 2.0, b.y + b.h / 2.0, b.w / 2.0, b.h / 2.0);
    (0..=STEPS)
        .map(|step| {
            let angle = step as f64 / STEPS as f64 * std::f64::consts::TAU;
            (cx + rx * angle.cos(), cy + ry * angle.sin())
        })
        .collect()
}

/// What a pointer has to land on to take hold of a shape.
fn shape_hit(d: &Drawing, at: Placement) -> ShapeHit {
    match d.kind {
        ShapeKind::Line | ShapeKind::Arrow => {
            let (x2, y2) = at.end();
            ShapeHit::Segment { x1: at.x, y1: at.y, x2, y2 }
        }
        // An unfilled box is still a box: without the whole of it answering,
        // the planner would have to hit the one pixel of its outline.
        _ => {
            let outer = at.normalised();
            let half = d.style.width() / 2.0;
            ShapeHit::Boxed {
                x: outer.x - half,
                y: outer.y - half,
                w: outer.w + 2.0 * half,
                h: outer.h + 2.0 * half,
            }
        }
    }
}

/// One annotation, drawn where `place` put it.
fn draw_shape(
    p: &mut Painter,
    d: &Drawing,
    at: Placement,
    selected: bool,
    c: &Colours,
    palette: Palette,
    font: &Font,
) {
    let outer = at.normalised();
    let (end_x, end_y) = at.end();
    // A shape's own colours ride with the plan and may name a token or give a
    // colour outright, and `aop_core` has no idea which palette is up, so they
    // are resolved here rather than there.
    let stroke = plan_colour(palette, d.style.stroke(), c.ink);
    let stroke_w = d.style.width();
    // An unset fill means unfilled.
    let fill = match palette.literal(d.style.fill()).trim() {
        "none" | "transparent" | "" => None,
        colour => parse_colour(colour),
    };
    let dashes = dash_lengths(d.style.line_style);
    let edge = if d.style.line_style == LineStyle::Solid {
        BorderStyle::Solid
    } else {
        BorderStyle::Dashed
    };
    let half = stroke_w / 2.0;

    match d.kind {
        ShapeKind::Line | ShapeKind::Arrow => {
            p.stroke(&[(at.x, at.y), (end_x, end_y)], stroke_w, stroke, dashes.as_deref());
            if d.kind == ShapeKind::Arrow {
                arrow_tip(p, (at.x, at.y), (end_x, end_y), stroke, stroke_w);
            }
        }
        ShapeKind::Rectangle | ShapeKind::TextBox => {
            // A border is drawn inside the box it is on, while the stroke it
            // stands in for straddled the shape's own edge, so the box is
            // grown by a whole stroke and moved back by half of one.
            p.boxed(
                (outer.x - half, outer.y - half, outer.w + stroke_w, outer.h + stroke_w),
                0.0,
                fill.unwrap_or(gpui::transparent_black()),
                stroke_w,
                stroke,
                edge,
            );
            if d.kind == ShapeKind::TextBox {
                let ink = plan_colour(palette, d.style.ink(), c.ink);
                let mut face = font.clone();
                if d.style.bold {
                    face.weight = FontWeight::SEMIBOLD;
                }
                if d.style.italic {
                    face.style = FontStyle::Italic;
                }
                // Points, as the old sheet sized them: a point is four thirds
                // of a pixel.
                let size = (d.style.font_size() * 4.0 / 3.0) as f32;
                // One line: a caption is a label on the chart, not a page.
                let caption = d.text.replace(['\n', '\r'], " ");
                p.text(caption, (outer.x + 4.0, outer.y, outer.h), size, ink, &face, None);
            }
        }
        ShapeKind::Oval => {
            let points = ellipse(outer);
            if let Some(fill) = fill {
                p.polygon(&points[..points.len() - 1], fill);
            }
            p.stroke(&points, stroke_w, stroke, dashes.as_deref());
        }
    }

    if selected {
        p.boxed(
            (
                outer.x - SELECT_PAD - 0.5,
                outer.y - SELECT_PAD - 0.5,
                outer.w + 2.0 * SELECT_PAD + 1.0,
                outer.h + 2.0 * SELECT_PAD + 1.0,
            ),
            0.0,
            gpui::transparent_black(),
            1.0,
            c.accent_bright,
            BorderStyle::Dashed,
        );
    }
}

/// The head of an arrow, at the end it was drawn towards.
fn arrow_tip(p: &mut Painter, (x1, y1): (f64, f64), (x2, y2): (f64, f64), stroke: Hsla, stroke_w: f64) {
    let (dx, dy) = (x2 - x1, y2 - y1);
    let length = dx.hypot(dy);
    if length < 0.001 {
        return;
    }
    let (ux, uy) = (dx / length, dy / length);
    // The head grows with the stroke, so a heavy line does not end in a pin.
    let size = (stroke_w * 4.0).clamp(7.0, 16.0);
    let (base_x, base_y) = (x2 - ux * size, y2 - uy * size);
    // The perpendicular, for the two back corners.
    let (px_, py_) = (-uy * size * 0.45, ux * size * 0.45);
    p.polygon(&[(x2, y2), (base_x + px_, base_y + py_), (base_x - px_, base_y - py_)], stroke);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;
    use aop_core::{MINUTES_PER_DAY, WorkCalendar};
    use chrono::NaiveDate;

    #[test]
    fn bar_text_takes_the_text_style_font() {
        let base = gpui::font("Test");
        let plain = styled_font(&base, &aop_core::textstyle::TextStyle::default());
        assert_eq!(plain, base, "an unset style changes nothing");
        let style = aop_core::textstyle::TextStyle { bold: true, italic: true, family: "Serif".into(), ..Default::default() };
        let face = styled_font(&base, &style);
        assert_eq!(face.weight, gpui::FontWeight::BOLD);
        assert_eq!(face.style, gpui::FontStyle::Italic);
        assert_eq!(face.family.as_ref(), "Serif");
    }

    /// The render body used to build its own scale from the whole plan while
    /// the layout positioned bars from the range it actually chose. For a
    /// report those are different dates, so every bar landed thousands of
    /// pixels off the canvas.
    #[test]
    fn a_bar_is_placed_at_the_same_origin_the_layout_used() {
        let mut state = AppState::new();
        for name in ["A", "B", "C", "D"] {
            state.append_task(name);
        }
        state.reschedule();

        let picked: Vec<usize> = vec![2, 3];
        let lines = chart_rows(&state, Some(&picked));
        let layout = build_layout(&state, lines, Some(&picked));

        let scale = Scale { origin: layout.from, px_per_day: 26.0 };
        for &index in &picked {
            let task = &state.project.tasks[index];
            let drawn = scale.x_work(&state.project.calendar, task.scheduled.start);
            let geometry =
                layout.boxes.get(task.id).map(|b| b.left).expect("every reported row has geometry");
            assert!((drawn - geometry).abs() < 0.001, "{} draws at {drawn} but its geometry says {geometry}", task.name);
            assert!(drawn >= 0.0, "{} would be off the left of the canvas", task.name);
        }
    }

    /// The index has to give the same answer a walk over every link gives: an
    /// arrow that goes missing here is an arrow missing from the chart, and
    /// nothing on screen would say why.
    #[test]
    fn the_link_index_answers_what_the_walk_answered() {
        let mut state = AppState::new();
        let count = LONG_LINK * 3;
        for index in 0..count {
            state.append_task(&format!("T{index}"));
        }
        let ids: Vec<TaskId> = state.project.tasks.iter().map(|t| t.id).collect();

        let mut pairs: Vec<(usize, usize)> = Vec::new();
        for from in (0..count - 1).step_by(7) {
            pairs.push((from, from + 1));
        }
        for from in (0..count / 2).step_by(101) {
            pairs.push((from, from + count / 2));
        }
        for from in (10..count).step_by(313) {
            pairs.push((from, from - 10));
        }
        for &(a, b) in &pairs {
            state.project.links.push(aop_core::Link::finish_to_start(ids[a], ids[b]));
        }
        state.reschedule();

        let rows = chart_rows(&state, None);
        let rows_len = rows.len();
        let layout = build_layout(&state, rows, None);
        assert_eq!(layout.rows.len(), count, "every task is a row");
        assert!(layout.links.counts().1 > 0, "the long list has to be under test too");
        assert!(layout.links.counts().0 > 0, "so does the filed one");

        // Which line each task is drawn on, worked out here the plain way.
        let line_of: std::collections::HashMap<TaskId, usize> = layout
            .rows
            .iter()
            .enumerate()
            .filter_map(|(line, row)| match row {
                GroupRow::Task(index) => Some((state.project.tasks[*index].id, line)),
                GroupRow::Band { .. } => None,
            })
            .collect();
        for top in [0.0, 137.0, 4000.0, 19_000.0, 90_000.0] {
            let shown = crate::viewport::lines_in_view(top, 700.0, rows_len);
            let window = RowWindow { first: shown.start, end: shown.end };
            let mut expected: Vec<usize> = state
                .project
                .links
                .iter()
                .enumerate()
                .filter(|(_, link)| {
                    match (line_of.get(&link.predecessor), line_of.get(&link.successor)) {
                        (Some(&a), Some(&b)) => window.spans(a, b),
                        _ => false,
                    }
                })
                .map(|(index, _)| index)
                .collect();
            let mut got: Vec<usize> = layout.links.crossing(window).collect();
            expected.sort_unstable();
            got.sort_unstable();
            assert_eq!(got, expected, "at scroll {top}");
            if window.end > window.first {
                assert!(!got.is_empty(), "at scroll {top} the window should cross links");
            }
        }
    }

    /// Scrolling must not cost a pass over the plan: what comes back is a
    /// windowful whatever the plan's size.
    #[test]
    fn a_window_costs_a_windowful_of_arrows() {
        let mut state = AppState::new();
        let count = 4_000;
        for index in 0..count {
            state.append_task(&format!("T{index}"));
        }
        let ids: Vec<TaskId> = state.project.tasks.iter().map(|t| t.id).collect();
        for from in 0..count - 1 {
            state.project.links.push(aop_core::Link::finish_to_start(ids[from], ids[from + 1]));
        }
        state.reschedule();

        let rows = chart_rows(&state, None);
        let rows_len = rows.len();
        let layout = build_layout(&state, rows, None);

        let shown = crate::viewport::lines_in_view(20_000.0, 700.0, rows_len);
        let window = RowWindow { first: shown.start, end: shown.end };
        let drawn = layout.links.crossing(window).count();
        let on_screen = window.end - window.first;
        assert!(drawn <= on_screen + 2, "{drawn} arrows for {on_screen} rows");
        assert!(drawn > 0, "the window is over linked rows, so it should have arrows");
    }

    #[test]
    fn a_report_is_scaled_to_the_rows_it_draws_not_the_whole_plan() {
        let mut state = AppState::new();
        for name in ["Early", "Middle", "Late"] {
            state.append_task(name);
        }
        state.select(2);
        state.commit_cell(2, crate::state::Column::Duration, "200 days");
        state.reschedule();

        let whole = chart_range(&state.project);
        let pair = rows_range(&state.project, &[0, 1]).expect("two real rows");
        assert!(pair.1 < whole.1, "{pair:?} against {whole:?}");
        assert!(pair.0 <= pair.1, "a range cannot run backwards: {pair:?}");
        assert_eq!(rows_range(&state.project, &[]), None);
    }

    #[test]
    fn an_unformatted_plan_draws_at_its_zoom_with_the_charts_own_bars() {
        let mut state = AppState::new();
        for zoom in Zoom::ORDER {
            state.zoom = zoom;
            assert_eq!(px_per_day(&state), zoom.px_per_day());
            // Years is a single tier, as in Project; every other zoom two.
            assert_eq!(timescale_of(&state).shown().len(), if zoom == Zoom::Years { 1 } else { 2 });
        }
        state.zoom = Zoom::Days;
        let layout = build_layout(&state, chart_rows(&state, None), None);
        assert_eq!(layout.look, ChartLook::Chart, "the Gantt Chart keeps its own look");
        assert!(layout.styled.iter().any(|r| r.middle == fmt::MiddleShape::Bracket), "drawn through its built-in rows");
        assert!(layout.path.is_empty());
        state.view = ViewKind::DetailGantt;
        let layout = build_layout(&state, chart_rows(&state, None), None);
        assert_eq!(layout.look, ChartLook::Project);
        assert!(layout.styled.iter().any(|r| r.name == "Slack"));
    }

    #[test]
    fn a_timescale_holds_at_its_zoom_and_gives_way_to_another() {
        let mut state = AppState::new();
        state.zoom = Zoom::Days;
        let mut scale = Timescale::preset("Days");
        scale.tiers = 3;
        scale.size = 200;
        state.project.bar_style_rows.timescale = Some(scale);
        assert_eq!(px_per_day(&state), 52.0);
        assert_eq!(build_layout(&state, chart_rows(&state, None), None).tiers.len(), 3);
        state.zoom = Zoom::Weeks;
        assert_eq!(px_per_day(&state), Zoom::Weeks.px_per_day());
    }

    /// A third tier makes the heading taller instead of squeezing the other
    /// two, and the chart's heading is the height the table asks for, so the
    /// rows below stay level.
    #[test]
    fn the_heading_grows_with_the_tiers_and_both_panes_agree() {
        let mut state = AppState::new();
        state.zoom = Zoom::Days;
        assert_eq!(header_height(&state), HEADER_H, "two tiers keep the heading the chart always had");
        let mut scale = Timescale::preset("Days");
        scale.tiers = 1;
        state.project.bar_style_rows.timescale = Some(scale.clone());
        assert_eq!(header_height(&state), HEADER_H, "one tier is no shorter");
        scale.tiers = 3;
        state.project.bar_style_rows.timescale = Some(scale);
        let tall = header_height(&state);
        assert_eq!(tall, 3.0 * TIER_H);
        assert!(tall > HEADER_H, "{tall}");
        assert_eq!(build_layout(&state, chart_rows(&state, None), None).header_h, tall);
    }

    /// The Leveling Gantt in the Details pane under a view with no chart of
    /// its own is drawn as the Leveling Gantt, not as the plain Gantt Chart,
    /// and taking it away puts the chart back.
    #[test]
    fn the_leveling_gantt_below_a_view_is_drawn_as_the_leveling_gantt() {
        use crate::views::forms::{self, Details, Lower};
        let mut state = AppState::new();
        state.view = ViewKind::ResourceUsage;
        let before = forms::details();
        forms::restore_details(Details { lower: Some(Lower::LevelingGantt), ..before });
        assert_eq!(drawn_view(&state), ViewKind::LevelingGantt);
        let layout = build_layout(&state, chart_rows(&state, None), None);
        assert_eq!(layout.view, ViewKind::LevelingGantt);
        assert!(layout.styled.iter().any(|row| row.name == "Preleveled Task"));
        // A chart view keeps its own drawing whatever is below it.
        state.view = ViewKind::TrackingGantt;
        assert_eq!(drawn_view(&state), ViewKind::TrackingGantt);
        forms::restore_details(Details { lower: None, ..before });
        state.view = ViewKind::ResourceUsage;
        assert_eq!(drawn_view(&state), ViewKind::ResourceUsage);
        assert_ne!(Fingerprint::of(&state).view, Some(ViewKind::LevelingGantt));
        forms::restore_details(before);
    }

    #[test]
    fn hours_are_drawn_at_their_clock_times() {
        let origin = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap();
        let calendar = WorkCalendar::standard();
        let scale = Scale { origin, px_per_day: 864.0 };
        let eight = origin.and_hms_opt(8, 0, 0).unwrap();
        assert_eq!(scale.x_work(&calendar, eight), 288.0);
        let day = Scale { origin, px_per_day: 26.0 };
        assert_eq!(day.x_work(&calendar, eight), 0.0);
    }

    #[test]
    fn with_no_rows_of_its_own_the_chart_draws_the_plans_layout() {
        let mut state = AppState::new();
        state.project.tasks.clear();
        state.project.links.clear();
        for name in ["Phase", "Child A", "Child B", "Standalone"] {
            state.project.push_task(name, MINUTES_PER_DAY);
        }
        state.project.tasks[1].outline_level = 1;
        state.project.tasks[2].outline_level = 1;
        state.reschedule();
        assert_eq!(chart_rows(&state, None), state.layout_rows());
    }

    #[test]
    fn the_rows_a_report_asks_for_are_the_rows_it_gets() {
        let state = AppState::new();
        assert_eq!(
            chart_rows(&state, Some(&[3, 0, 1])),
            vec![GroupRow::Task(3), GroupRow::Task(0), GroupRow::Task(1)]
        );
        assert!(chart_rows(&state, Some(&[])).is_empty());
    }

    /// What is hit has to be what was drawn: a press on the middle of a bar
    /// takes hold of the whole bar, on its ends a grip, and beside it nothing.
    #[test]
    fn a_press_finds_the_part_of_the_bar_it_landed_on() {
        let bar = HitBar {
            index: 4,
            shape: BarShape::Bar {
                left: 100.0,
                right: 200.0,
                ghost_left: 100.0,
                ghost_w: 100.0,
                top: 5.5,
                width: 100.0,
            },
            pieces: Vec::new(),
        };
        let zone = |x: f64| match bar.hit(x, 10.0, true) {
            Some(Target::Bar { zone, .. }) => Some(zone),
            _ => None,
        };
        assert_eq!(zone(150.0), Some(Zone::Whole));
        assert_eq!(zone(102.0), Some(Zone::Progress));
        assert_eq!(zone(198.0), Some(Zone::Resize));
        assert_eq!(zone(250.0), None);
        // Above the bar is not on it, however far along.
        assert_eq!(bar.hit(150.0, 1.0, true), None);
        // A report has no grips, only the bar to point at.
        assert!(matches!(bar.hit(102.0, 10.0, false), Some(Target::Bar { zone: Zone::Body, .. })));
    }

    #[test]
    fn the_middle_of_a_later_piece_takes_hold_of_that_piece_alone() {
        let bar = HitBar {
            index: 2,
            shape: BarShape::Bar { left: 100.0, right: 200.0, ghost_left: 100.0, ghost_w: 100.0, top: 5.5, width: 100.0 },
            pieces: vec![(100.0, 140.0), (160.0, 200.0)],
        };
        assert_eq!(bar.hit(175.0, 10.0, true), Some(Target::Piece { index: 2, piece: 1 }));
        assert!(matches!(bar.hit(120.0, 10.0, true), Some(Target::Bar { zone: Zone::Whole, .. })));
        assert!(matches!(bar.hit(198.0, 10.0, true), Some(Target::Bar { zone: Zone::Resize, .. })));
        assert!(matches!(bar.hit(175.0, 10.0, false), Some(Target::Bar { zone: Zone::Body, .. })));
    }

    #[test]
    fn a_click_on_a_bar_lands_on_the_working_time_it_was_drawn_at() {
        let calendar = WorkCalendar::standard();
        let monday = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let scale = Scale { origin: monday, px_per_day: 20.0 };
        let noon_ish = monday.and_hms_opt(10, 30, 0).unwrap();
        let x = scale.x_work(&calendar, noon_ish);
        assert_eq!(scale.at_work_x(&calendar, x), noon_ish);
    }

    #[test]
    fn a_line_is_hit_near_itself_and_not_across_its_box() {
        let line = ShapeHit::Segment { x1: 0.0, y1: 0.0, x2: 100.0, y2: 100.0 };
        assert!(line.contains(50.0, 52.0));
        assert!(!line.contains(90.0, 10.0), "the corner of its box is not the line");
    }

    fn at(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    #[test]
    fn a_bar_edge_lands_on_the_day_column_it_belongs_to() {
        let calendar = WorkCalendar::standard();
        let scale = Scale { origin: NaiveDate::from_ymd_opt(2026, 8, 17).unwrap(), px_per_day: 26.0 };
        assert_eq!(scale.x_work(&calendar, at(2026, 8, 17, 8)), 0.0);
        assert_eq!(scale.x_work(&calendar, at(2026, 8, 17, 17)), 26.0);
        assert_eq!(scale.x_work(&calendar, at(2026, 8, 18, 8)), 26.0);
    }

    #[test]
    fn an_elbow_leg_sits_where_its_stroke_sat() {
        let legs = elbow_runs(&[(10.0, 20.0), (40.0, 20.0), (40.0, 60.0)]);
        assert_eq!(legs.len(), 2);
        assert_eq!((legs[0].x, legs[0].y, legs[0].h), (10.0, 19.5, 1.0));
        assert_eq!((legs[1].x, legs[1].w), (39.5, 1.0));
        assert_eq!(legs[0].x + legs[0].w, 40.5);
        assert_eq!(legs[1].y, 19.5);
        assert_eq!(legs[1].y + legs[1].h, 60.0);
    }

    #[test]
    fn an_arrow_still_ends_where_it_used_to() {
        let mut boxes = BarBoxes::with_room_for(3);
        boxes.set(1, BarBox { left: 0.0, right: 40.0, mid: 11.0 });
        boxes.set(2, BarBox { left: 90.0, right: 130.0, mid: 33.0 });
        let (legs, head_x, head_y, downward) =
            arrow_path(&boxes, 1, 2, LinkType::FS).expect("both bars are drawn");
        assert_eq!((head_x, head_y, downward), (90.0, 33.0, false));
        assert_eq!(legs.len(), 3);
        assert_eq!(legs[0].y, 10.5);
        assert_eq!(legs[1].x, 82.5);
        assert_eq!(legs[2].y, 32.5);
        assert_eq!(boxes.len(), 2);
    }

    /// A small plan with one of everything the chart's bars have to show:
    /// a summary over a normal task with a resource and a missed deadline, a
    /// critical task, a milestone, a task half done and marked near critical,
    /// an inactive task and a manually scheduled one, all baselined, with
    /// the baseline and slack shown.
    fn plan_with_one_of_everything() -> AppState {
        let mut state = AppState::new();
        state.project.tasks.clear();
        state.project.links.clear();
        let ann = state.project.add_resource("Ann");
        for (name, days) in [("Phase", 1), ("Normal", 2), ("Long", 5), ("Gate", 0), ("Half", 2), ("Off", 2), ("Typed", 1), ("Split", 2)] {
            state.project.push_task(name, days * MINUTES_PER_DAY);
        }
        for task in &mut state.project.tasks[1..] {
            task.outline_level = 1;
        }
        let tasks = &mut state.project.tasks;
        tasks[1].assignments.push(aop_core::model::Assignment::new(ann, 1.0));
        tasks[4].percent_complete = 50;
        tasks[5].active = false;
        tasks[6].mode = TaskMode::Manual;
        tasks[7].percent_complete = 25;
        tasks[7].segments = vec![
            aop_core::parity::TaskSegment { gap_before_minutes: 0, duration_minutes: MINUTES_PER_DAY },
            aop_core::parity::TaskSegment { gap_before_minutes: MINUTES_PER_DAY, duration_minutes: MINUTES_PER_DAY },
        ];
        state.project.bar_styles.milestone = "#123456".into();
        // A Monday, so the chart starts on the plan's first day.
        state.project.start_date = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap();
        state.reschedule();
        let start = state.project.tasks[1].scheduled.start;
        state.project.tasks[1].deadline = Some(start + Duration::hours(9));
        state.project.set_baseline();
        // The scheduler's verdicts, set outright so the picture does not
        // hang on how much slack each task happens to have.
        for (index, task) in state.project.tasks.iter_mut().enumerate() {
            task.scheduled.critical = index == 2;
            task.scheduled.near_critical = index == 4;
        }
        state.show_baseline = true;
        state.show_slack = true;
        state.grid_rows = false;
        state.grid_columns = false;
        state.show_links = false;
        // The date lines depend on the day the test runs; the bars do not.
        let none = fmt::LineSpec { kind: LineType::None, ..GridLine::CurrentDate.default_spec() };
        state.project.bar_style_rows.gridlines.lines.insert(GridLine::CurrentDate, none);
        state.zoom = Zoom::Days;
        state
    }

    /// What the body paints for the plan, each colour named by what it is,
    /// with the shaded days left out.
    fn bar_trace(state: &AppState, hovered: Option<usize>) -> Vec<String> {
        let palette = Palette::Light;
        let c = Colours::of(palette);
        let styles = &state.project.bar_styles;
        let named = [
            ("task", plan_colour(palette, &styles.task, c.bar)),
            ("critical", plan_colour(palette, &styles.critical, c.bar_critical)),
            ("summary", plan_colour(palette, &styles.summary, c.bar_summary)),
            ("milestone", plan_colour(palette, &styles.milestone, c.bar_summary)),
            ("progress", plan_colour(palette, &styles.progress, c.bar_progress)),
            ("baseline", plan_colour(palette, &styles.baseline, c.baseline)),
            ("edge", c.bar_edge),
            ("accent", c.accent_bright),
            ("warn", c.warn),
            ("danger", c.danger),
            ("inactive", c.bar_inactive),
            ("ink_soft", c.ink_soft),
            ("slack", c.slack),
            ("on_bar", c.on_bar),
            ("transparent", gpui::transparent_black()),
            ("hover", c.selection),
        ];
        let name = |colour: &Hsla| named.iter().find(|(_, c)| c == colour).map_or("?", |(n, _)| n);
        let layout = build_layout(state, chart_rows(state, None), None);
        let frame = Frame {
            layout: &layout,
            interactive: false,
            left: 0.0,
            top: 0.0,
            view_w: 2000.0,
            view_h: 400.0,
            hovered,
            piece_drag: None,
        };
        let font = gpui::font("Test");
        let shade = plan_colour(palette, &layout.nonworking_colour, c.nonworking);
        let mut p = build_body(state, &frame, &c, palette, &font, point(px(0.0), px(0.0))).0.trace;
        p.retain(|(_, colours)| !colours.contains(&shade));
        p.into_iter()
            .map(|(call, colours)| {
                let names: Vec<&str> = colours.iter().map(name).collect();
                format!("{call} | {}", names.join(" "))
            })
            .collect()
    }

    /// What the Gantt Chart drew before it was drawn through bar style rows,
    /// call for call, written down from the chart's own drawing while it was
    /// still there and compared with the rows drawn the chart's way. Sorted,
    /// because what matters is what is painted, and the order of the calls
    /// for one task is the order they always had.
    const THE_CHARTS_OWN_LOOK: [&str; 37] = [
            "box -0.30 115.20 52.60 11.60 1.50 0.60 | inactive edge",
            "box -0.30 137.20 26.60 11.60 1.50 0.60 | task edge",
            "box -0.30 159.20 26.60 11.60 1.50 0.60 | task edge",
            "box -0.30 27.20 52.60 11.60 1.50 0.60 | task edge",
            "box -0.30 49.20 130.60 11.60 1.50 0.60 | critical edge",
            "box -0.30 93.20 52.60 11.60 1.50 0.60 | warn edge",
            "box 51.70 159.20 26.60 11.60 1.50 0.60 | task edge",
            "polygon 0.00 13.50 5.00 13.50 0.00 18.50 | summary",
            "polygon 0.00 71.50 5.50 77.00 0.00 82.50 -5.50 77.00 | milestone",
            "polygon 125.00 13.50 130.00 13.50 130.00 18.50 | summary",
            "polygon 22.00 29.00 30.00 29.00 26.00 34.00 | danger",
            "rect -0.75 135.50 1.50 15.00 | edge",
            "rect 0.00 105.00 52.00 3.00 | baseline",
            "rect 0.00 127.00 52.00 3.00 | baseline",
            "rect 0.00 135.50 3.00 1.00 | edge",
            "rect 0.00 149.00 26.00 3.00 | baseline",
            "rect 0.00 149.50 3.00 1.00 | edge",
            "rect 0.00 163.50 13.00 3.00 | progress",
            "rect 0.00 17.00 130.00 3.00 | baseline",
            "rect 0.00 171.00 78.00 3.00 | baseline",
            "rect 0.00 39.00 52.00 3.00 | baseline",
            "rect 0.00 61.00 130.00 3.00 | baseline",
            "rect 0.00 8.50 130.00 5.00 | summary",
            "rect 0.00 83.00 2.00 3.00 | baseline",
            "rect 0.00 97.50 26.00 3.00 | progress",
            "rect 23.00 135.50 3.00 1.00 | edge",
            "rect 23.00 149.50 3.00 1.00 | edge",
            "rect 25.25 135.50 1.50 15.00 | edge",
            "rect 25.25 24.00 1.50 6.00 | danger",
            "stroke 1.00 2.00 2.00 0.00 165.00 78.00 165.00 | edge",
            "stroke 1.00 3.00 2.00 0.00 77.00 130.00 77.00 | slack",
            "stroke 1.00 3.00 2.00 26.00 143.00 130.00 143.00 | slack",
            "stroke 1.00 3.00 2.00 52.00 121.00 130.00 121.00 | slack",
            "stroke 1.00 3.00 2.00 52.00 33.00 130.00 33.00 | slack",
            "stroke 1.00 3.00 2.00 52.00 99.00 130.00 99.00 | slack",
            "stroke 1.00 3.00 2.00 78.00 165.00 130.00 165.00 | slack",
            "text \"Ann\" 58.00 22.50 22.00 10.00 -1.00 | ink_soft",
    ];

    /// A plan nobody has formatted looks exactly as it always did: the
    /// Gantt Chart's built-in rows, drawn the chart's way, paint what the
    /// chart's own drawing painted, bar for bar, colour for colour.
    #[test]
    fn the_gantt_charts_rows_draw_what_its_own_drawing_drew() {
        let state = plan_with_one_of_everything();
        assert!(state.project.bar_style_rows.rows_for(GanttKind::GanttChart).is_none(), "nothing is formatted");
        let mut drawn = bar_trace(&state, None);
        drawn.sort();
        let mut expected: Vec<String> = THE_CHARTS_OWN_LOOK.iter().map(|line| line.to_string()).collect();
        expected.sort();
        assert_eq!(drawn, expected);
    }

    /// The Tracking Gantt has always been drawn as the Gantt Chart is, its
    /// baseline under each bar included.
    #[test]
    fn the_tracking_gantt_draws_as_the_gantt_chart_does() {
        let mut state = plan_with_one_of_everything();
        let chart = bar_trace(&state, None);
        state.view = ViewKind::TrackingGantt;
        assert_eq!(bar_trace(&state, None), chart);
        assert!(chart.iter().any(|line| line.ends_with("| baseline")), "the baseline is drawn under the bars");
        state.show_baseline = false;
        assert!(!bar_trace(&state, None).iter().any(|line| line.ends_with("| baseline")));
    }

    /// The chart's look holds while the plan is pointed at and with Round
    /// Bars on: the bar under the pointer has the bright edge, a split task
    /// keeps its dotted line, and a rounded bar fills whole days.
    #[test]
    fn a_bar_pointed_at_or_rounded_keeps_the_charts_look() {
        let mut state = plan_with_one_of_everything();
        state.round_bars = true;
        let drawn = bar_trace(&state, Some(7));
        let line_of_split = 7.0 * ROW_H;
        let pieces: Vec<&String> =
            drawn.iter().filter(|line| line.starts_with("box") && line.contains(&format!(" {:.2} ", line_of_split + (ROW_H - BAR_H) / 2.0 - 0.7))).collect();
        assert_eq!(pieces.len(), 2, "two pieces with the thick edge: {drawn:#?}");
        assert!(pieces.iter().all(|line| line.ends_with("| task accent") && line.contains(" 1.50 1.40 ")));
        assert!(drawn.iter().any(|line| line.starts_with("stroke 1.00 2.00 2.00") && line.ends_with("| accent")), "the dotted line takes the edge colour");
        assert!(drawn.contains(&"rect 0.00 154.00 600.00 22.00 | hover".to_string()), "the row is lit: {drawn:#?}");
    }

    /// Format > Bar Styles reaches the Gantt Chart: rows of its own replace
    /// the built-in ones, and a plan without them is saved without them.
    #[test]
    fn rows_given_to_the_gantt_chart_are_the_rows_it_draws() {
        let mut state = plan_with_one_of_everything();
        assert!(state.project.bar_style_rows.is_empty() || state.project.bar_style_rows.rows.is_empty());
        state.edit_bar_rows(GanttKind::GanttChart, |rows| {
            for row in rows.iter_mut() {
                row.colour = "#ff0000".into();
            }
        });
        let red = parse_colour("#ff0000").unwrap();
        let layout = build_layout(&state, chart_rows(&state, None), None);
        assert!(layout.styled.iter().all(|row| row.colour == "#ff0000"));
        let palette = Palette::Light;
        let c = Colours::of(palette);
        let frame = Frame { layout: &layout, interactive: false, left: 0.0, top: 0.0, view_w: 2000.0, view_h: 400.0, hovered: None, piece_drag: None };
        let painted = build_body(&state, &frame, &c, palette, &gpui::font("Test"), point(px(0.0), px(0.0))).0.trace;
        assert!(painted.iter().any(|(call, colours)| call.starts_with("box") && colours.first() == Some(&red)));
    }
}

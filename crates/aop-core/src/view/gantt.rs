//! The Gantt chart, laid out: the rows, every bar of every task as its bar
//! style rows draw it, the arrows between them, the timescale over them and
//! the lines down them.
//!
//! Two levels. [`build_layout`] works out everything that does not depend on
//! where the chart is scrolled (ticks, shaded days, each bar's box, which
//! arrow crosses which row) once per change to the plan, and [`styled_bar`]
//! works out one task's bars, ends and labels against a window of it; the
//! desktop chart calls both every frame for what is on screen. [`scene`]
//! calls them for the whole chart at once and hands back plain data for a
//! renderer that draws everything, such as a web page.
//!
//! Units are pixels at the zoom asked for: x is `days * px_per_day` from the
//! chart's first day, y is `line * ROW_H` from the top of the body.

use std::ops::Range;

use chrono::{Duration, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};

use super::Measure;
use super::links::{ArrowRoute, BarBox, BarBoxes, LinkIndex, TaskLines, elbow_route, id_bound, straight_link};
use super::rows::{RowLayout, RowRequest, row_layouts};
use super::scale::{ROW_H, Scale, bar_edges, calendar_options, chart_range, chart_width, header_for, rows_range};
use super::theme::{Paint, Token};
use super::window::{RowWindow, SpanWindow};
use crate::barstyle::{
    self as fmt, BarStyleRow, DateField, EndKind, EndShape, GanttKind, GridLine, Judge, LineType, LinkStyle,
    MiddleShape, NonworkingDraw, PathRole, Pattern, Tick, TierAlign, Timescale,
};
use crate::grouping::GroupRow;
use crate::{LinkType, Project, TaskId};

/// The chart's bar, when the Layout options leave the height alone.
pub const BAR_H: f64 = 11.0;
/// The summary bar's band.
pub const SUMMARY_H: f64 = 5.0;
/// The type size of the timescale and of the labels beside bars.
pub const LABEL_SIZE: f32 = 10.0;
/// Half the chart's milestone diamond.
pub const MILESTONE_HALF: f64 = 5.5;
/// How far past a bar's end its trailing label can reach, so a bar just off
/// the left of the window still has its label drawn.
pub const BAR_LABEL_REACH: f64 = 260.0;
/// The x a left label's text is written back from, per character, by the
/// chart's estimate. A renderer that right-aligns the text at the label's x
/// does not need it.
pub const LEFT_LABEL_CHAR_W: f64 = 5.6;

/// A label when it fits in `width`, nothing when it does not.
///
/// Measured at the chart's label size whatever size the label is drawn at,
/// which is how the chart has always judged it: a label that only just fits
/// is dropped rather than drawn touching both edges.
pub fn fit_label(label: &str, width: f64, measure: &dyn Measure) -> String {
    if width > measure.width(label, LABEL_SIZE, false) as f64 {
        label.to_string()
    } else {
        String::new()
    }
}

/// The bar height the Layout options ask for, in pixels: Project's points
/// taken as pixels, kept inside the row.
pub fn bar_height(library: &fmt::BarStyleLibrary) -> f64 {
    match library.layout.bar_height {
        0 => BAR_H,
        points => (points as f64).clamp(4.0, ROW_H - 4.0),
    }
}

/// The timescale a chart is drawn with: the one set in the Timescale dialog
/// while the chart is still at the zoom it was set at, the zoom level's own
/// otherwise. Zooming replaces a set timescale, as in Project, without the
/// planner's settings being thrown away.
pub fn timescale_for(project: &Project, zoom: &str) -> Timescale {
    match &project.bar_style_rows.timescale {
        Some(set) if set.zoom == zoom => set.clone(),
        _ => Timescale::preset(zoom),
    }
}

/// How a view's bars are finished.
///
/// The Gantt Chart and Tracking Gantt are drawn through bar style rows like
/// every other Gantt view, but their bars have always had a look Project's
/// rows cannot say: a bar with rounded corners and an edge that brightens
/// under the pointer, progress as a three pixel strip through its middle,
/// manual brackets drawn as ticks around the bar, a split drawn in the edge
/// colour, and the deadline arrow. For these two views the rows are drawn
/// that way (`Chart`), and every other view draws its rows as Project does
/// (`Project`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartLook {
    Chart,
    Project,
}

impl ChartLook {
    pub fn of(kind: GanttKind) -> Self {
        if matches!(kind, GanttKind::GanttChart | GanttKind::TrackingGantt) { ChartLook::Chart } else { ChartLook::Project }
    }
}

/// The paint a Task Path role puts on a bar: the predecessors in the warning
/// colour and the successors in the bright accent, the driving ones at full
/// strength and the rest faded, as Project shades them.
pub fn path_paint(role: PathRole) -> Option<Paint> {
    match role {
        PathRole::Selected => None,
        PathRole::Predecessor => Some(Paint::Faded { token: Token::Warn, alpha: 0.5 }),
        PathRole::DrivingPredecessor => Some(Paint::Token(Token::Warn)),
        PathRole::Successor => Some(Paint::Faded { token: Token::AccentBright, alpha: 0.5 }),
        PathRole::DrivenSuccessor => Some(Paint::Token(Token::AccentBright)),
    }
}

/// One tier of the timescale.
#[derive(Debug, Clone, PartialEq)]
pub struct TierLayout {
    pub ticks: Vec<Tick>,
    pub align: TierAlign,
    pub tick_lines: bool,
}

/// What the chart is laid out with besides the plan and its rows.
#[derive(Debug, Clone, PartialEq)]
pub struct GanttOptions {
    /// The timescale in force: the Timescale dialog's while the chart is at
    /// the zoom it was set at, the zoom's own preset otherwise.
    pub timescale: Timescale,
    /// Round Bars: snap bar ends out to whole days.
    pub round_bars: bool,
    /// The bar style set the chart draws with.
    pub kind: GanttKind,
    /// The selected task, for the Task Path colours.
    pub selected: Option<usize>,
    /// Today, for the current date line.
    pub today: NaiveDate,
}

/// Everything about the chart that does not depend on how far it is
/// scrolled.
#[derive(Debug)]
pub struct GanttLayout {
    pub rows: Vec<GroupRow>,
    pub from: NaiveDate,
    pub px_per_day: f64,
    pub width: f64,
    pub body_h: f64,
    /// The heading's height, from the number of tiers.
    pub header_h: f64,
    /// The timescale's tiers, top first.
    pub tiers: Vec<TierLayout>,
    /// The x of each nonworking day, a day wide, left to right.
    pub nonworking: Vec<f64>,
    pub nonworking_draw: NonworkingDraw,
    pub nonworking_colour: String,
    pub today_x: Option<f64>,
    pub boxes: BarBoxes,
    pub band_lines: Vec<usize>,
    pub links: LinkIndex,
    /// The bar style set drawn with.
    pub kind: GanttKind,
    /// The bar style rows the chart draws with: the planner's for the view,
    /// or the built-in ones.
    pub styled: Vec<BarStyleRow>,
    pub look: ChartLook,
    /// Each row's part in the selected task's path, by row index; empty
    /// when no path is shown.
    pub path: Vec<Option<PathRole>>,
}

impl GanttLayout {
    pub fn scale(&self) -> Scale {
        Scale { origin: self.from, px_per_day: self.px_per_day }
    }
}

/// The line a task sits on, or nothing when that line belongs to a band.
pub fn task_line((line, row): (usize, &GroupRow)) -> Option<(usize, usize)> {
    match row {
        &GroupRow::Task(index) => Some((line, index)),
        GroupRow::Band { .. } => None,
    }
}

/// Work the layout out for one set of rows.
///
/// `only` is a report's own subset of tasks: the chart is then scaled to
/// those rows rather than to the whole plan, and shows no task path.
pub fn build_layout(project: &Project, rows: Vec<GroupRow>, only: Option<&[usize]>, options: &GanttOptions) -> GanttLayout {
    let (from, to) = only.and_then(|rows| rows_range(project, rows)).unwrap_or_else(|| chart_range(project));
    let timescale = &options.timescale;
    let scale = Scale { origin: from, px_per_day: timescale.px_per_day() };

    let width = chart_width(from, to, scale.px_per_day);
    let body_h = (rows.len().max(1) as f64 * ROW_H) + 40.0;

    let (week_start, fiscal) = calendar_options(project);
    let tiers: Vec<TierLayout> = timescale
        .shown()
        .into_iter()
        .map(|tier| TierLayout {
            ticks: fmt::tier_ticks(tier, from, to, week_start, fiscal),
            align: tier.align,
            tick_lines: tier.tick_lines,
        })
        .collect();
    let header_h = header_for(tiers.len());

    // Non-working days are shaded, but only when a day is wide enough to
    // see, and against the calendar the Timescale dialog names.
    let shading = project
        .calendar_named(&timescale.calendar)
        .filter(|_| !timescale.calendar.is_empty())
        .unwrap_or(&project.calendar);
    let mut nonworking: Vec<f64> = Vec::new();
    if scale.px_per_day >= 4.0 && timescale.nonworking != NonworkingDraw::DoNotDraw {
        let mut cursor = from;
        while cursor < to {
            if !shading.is_working_day(cursor) {
                nonworking.push(scale.x_date(cursor));
            }
            cursor += Duration::days(1);
        }
    }

    let today = options.today;
    let today_x = (today >= from && today < to).then(|| scale.x_date(today));

    // Bar geometry, keyed by task so the arrows can find their endpoints.
    let bound = id_bound(project);
    let mut boxes = BarBoxes::with_room_for(bound);
    let mut lines = TaskLines::with_room_for(bound);
    for (line, index) in rows.iter().enumerate().filter_map(task_line) {
        let Some(task) = project.tasks.get(index) else {
            continue;
        };
        lines.set(task.id, line);
        let Some((left, right)) = bar_edges(project, &scale, options.round_bars, index) else {
            continue;
        };
        boxes.set(task.id, BarBox { left, right, mid: line as f64 * ROW_H + ROW_H / 2.0 });
    }

    let band_lines: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter_map(|(line, row)| matches!(row, GroupRow::Band { .. }).then_some(line))
        .collect();

    let links = LinkIndex::build(&project.links, &lines, rows.len());

    let library = &project.bar_style_rows;
    let styled = library.effective_rows(options.kind, &fmt::BaseColours::of(&project.bar_styles));
    let look = ChartLook::of(options.kind);
    let shown = &library.show.task_path;
    let path = match options.selected {
        Some(selected) if !shown.is_none() && only.is_none() => fmt::task_path(project, selected, shown),
        _ => Vec::new(),
    };

    GanttLayout {
        rows,
        from,
        px_per_day: scale.px_per_day,
        width,
        body_h,
        header_h,
        tiers,
        nonworking,
        nonworking_draw: timescale.nonworking,
        nonworking_colour: timescale.nonworking_colour.clone(),
        today_x,
        boxes,
        band_lines,
        links,
        kind: options.kind,
        styled,
        look,
        path,
    }
}

/// The stretch of a run of ticks that falls inside `span`, by two binary
/// searches.
pub fn tick_window(ticks: &[Tick], scale: &Scale, span: &SpanWindow) -> Range<usize> {
    let left = |tick: &Tick| scale.x(tick.from);
    let right = |tick: &Tick| scale.x(tick.to);
    let from = ticks.partition_point(|tick| right(tick) < span.left);
    let to = ticks.partition_point(|tick| left(tick) <= span.right);
    from..to.max(from)
}

/// The colour that replaces a task's own: its part in the Task Path, or
/// Late Tasks; the path wins, being what was asked about.
pub fn bar_accent(layout: &GanttLayout, project: &Project, index: usize, judge: &Judge) -> Option<Paint> {
    let summary = project.is_summary(index);
    layout
        .path
        .get(index)
        .copied()
        .flatten()
        .and_then(path_paint)
        .or_else(|| (project.bar_style_rows.show.late_tasks && !summary && fmt::is_late(project, index, judge.status)).then_some(Paint::Token(Token::Ink)))
}

// ---------------------------------------------------------------- styled bars

/// One task's bar as the styled drawing needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct BarInput {
    pub index: usize,
    pub line: usize,
    pub left: f64,
    pub right: f64,
    /// How far a drag has moved the bar, how wide it has stretched it, and
    /// the percentage a progress drag is showing. A bar at rest has no
    /// movement, its own width and its own percentage.
    pub ghost_dx: f64,
    pub ghost_w: f64,
    pub ghost_pct: u8,
    /// A Task Path or Late Tasks colour that replaces the task's own.
    pub accent: Option<Paint>,
    /// Pointed at or being dragged.
    pub live: bool,
    /// Being dragged.
    pub dragging: bool,
    /// One piece of a split task being dragged on its own: which piece, and
    /// how far.
    pub piece_drag: Option<(usize, f64)>,
    pub bar_h: f64,
}

impl BarInput {
    /// A bar at rest.
    pub fn at_rest(project: &Project, index: usize, line: usize, (left, right): (f64, f64), accent: Option<Paint>, bar_h: f64) -> Self {
        BarInput {
            index,
            line,
            left,
            right,
            ghost_dx: 0.0,
            ghost_w: (right - left).max(2.0),
            ghost_pct: project.tasks.get(index).map_or(0, |t| t.percent_complete),
            accent,
            live: false,
            dragging: false,
            piece_drag: None,
            bar_h,
        }
    }
}

/// What a frame draws styled bars against.
#[derive(Clone, Copy)]
pub struct StyleContext<'a> {
    pub project: &'a Project,
    pub judge: &'a Judge,
    pub scale: &'a Scale,
    pub span: &'a SpanWindow,
    pub look: ChartLook,
    /// The Layout dialog's bar text box: off, no text is written by any bar.
    pub bar_text: bool,
    /// The date pattern the bar text is written in when the Layout dialog
    /// sets none.
    pub date_pattern: &'a str,
    pub measure: &'a dyn Measure,
}

/// How one bar style row is drawn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SegmentDraw {
    /// The summary bracket from `left` to `right` on the row at `y`: the
    /// chart's summary bar, or for a recurring task a faint line with a
    /// mark for each occurrence, `(from, to)`, `BAR_H` tall centred in the
    /// row.
    Bracket { left: f64, right: f64, y: f64, occurrences: Option<Vec<(f64, f64)>> },
    /// The chart's own bar: a box with rounded corners (1.5) and an edge,
    /// in `bar-edge` at 0.6 or `accent-bright` at 1.4 when live; a split
    /// task's pieces `(x, w)` along a dotted line in the edge colour.
    ChartBar { x1: f64, x2: f64, top: f64, h: f64, pieces: Vec<(f64, f64)> },
    /// The chart's progress: a strip three pixels tall through the middle,
    /// shared out along the pieces of a split task.
    ChartProgress { x1: f64, x2: f64, centre: f64, pieces: Vec<(f64, f64)>, percent: u8 },
    /// Project's bar: each run `(a, b)` filled with the row's pattern from
    /// `top + f0 * h` to `top + f1 * h` (a line when `f0 == f1`), and for a
    /// split task a dotted line `(from, to, y)` joining the pieces.
    Band { runs: Vec<(f64, f64)>, top: f64, h: f64, f0: f64, f1: f64, join: Option<(f64, f64, f64)> },
    /// Nothing in the middle; only the ends.
    Nothing,
}

/// One end of a bar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentEnd {
    pub shape: EndShape,
    pub kind: EndKind,
    pub x: f64,
    /// The plan's colour for the end; empty means the segment's colour.
    pub colour: String,
    /// Drawn the chart's way: a manual bracket as a post with ticks
    /// (`chart_bracket`), a milestone as the chart's fixed diamond.
    pub chart_bracket: bool,
    pub chart_diamond: bool,
    /// The end takes `accent-bright`, as a live bar's brackets do.
    pub live_accent: bool,
}

/// One bar style row of one task, placed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    /// The task the row is for: the bar's own, or a rolled-up subtask.
    pub task: usize,
    pub own: bool,
    /// The bar row's colour: the accent where the row stands for the task,
    /// the row's own otherwise.
    pub colour: Paint,
    /// Faded to 0.85 opacity: the bar being dragged on the chart, the bar
    /// under the pointer in Project's views. On the chart only the fill of
    /// the chart's own bar fades.
    pub faded: bool,
    pub top: f64,
    pub h: f64,
    pub centre: f64,
    pub pattern: Pattern,
    pub draw: SegmentDraw,
    pub ends: Vec<SegmentEnd>,
}

/// Where a label is anchored at its x.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    /// The text starts at x.
    Start,
    /// The text ends at x.
    End,
    /// The text is centred in `x .. x + room`.
    Centre,
}

/// A piece of text a bar wants written, after every bar of the task is
/// drawn so none of them covers it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarLabel {
    pub text: String,
    /// The text's x, by `anchor`, and the box it is centred in vertically:
    /// from `y`, `h` tall.
    pub x: f64,
    pub y: f64,
    pub h: f64,
    pub size: f32,
    pub ink: Token,
    pub anchor: Anchor,
    /// The width it is centred across, for `Anchor::Centre`.
    pub room: Option<f64>,
}

/// One task, every bar style row of it placed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StyledBar {
    pub index: usize,
    pub line: usize,
    pub segments: Vec<Segment>,
    pub labels: Vec<BarLabel>,
    /// How many bar rows the task's row is cut into, and how tall each is.
    /// More than one draws a rule between them (`GridLine::BarRows`).
    pub lanes: usize,
    pub lane_h: f64,
    /// The pieces of a split task, `(from, to)` where they were laid out,
    /// before any drag.
    pub pieces: Vec<(f64, f64)>,
    pub summary: bool,
    pub marker: bool,
}

/// Lay one task out with bar style rows, as Project draws any Gantt view:
/// every row whose Show For conditions hold, from its From date to its To
/// date, on its bar row, with its ends and pattern, and the text the rows
/// put around the bar.
pub fn styled_bar(context: &StyleContext, rows: &[BarStyleRow], bar: &BarInput) -> StyledBar {
    use DateField as D;
    let StyleContext { project, judge, scale, span, look, .. } = *context;
    let chart = look == ChartLook::Chart;
    let library = &project.bar_style_rows;
    let index = bar.index;
    let calendar = &project.calendar;
    let y = bar.line as f64 * ROW_H;
    let centre = y + ROW_H / 2.0;
    let pattern = library.layout.date_format.as_str();
    let date_pattern = if pattern.is_empty() { context.date_pattern } else { pattern };

    let mut drawn = fmt::styles_for(library, rows, project, index, judge)
        .into_iter()
        .map(|row| (index, row.into_owned()))
        .collect::<Vec<_>>();
    // A summary carries its rolled-up subtasks: those marked Rolled Up, or
    // every one under the Layout dialog's Always Roll Up, drawn with the rows
    // written for rolled-up tasks.
    let summary = project.is_summary(index);
    if summary {
        let always = library.layout.always_roll_up;
        for child in project.descendants(index) {
            let task = &project.tasks[child];
            if project.is_summary(child) || !(task.rollup || always) {
                continue;
            }
            for row in rows.iter().filter(|r| r.show_for.iter().any(|c| c == "Rolled Up")) {
                let holds = row.show_for.iter().all(|c| c == "Rolled Up" || fmt::condition_holds(project, child, judge, c));
                if holds {
                    drawn.push((child, row.clone()));
                }
            }
        }
    }

    let lanes = drawn.iter().map(|(_, r)| r.bar_row()).max().unwrap_or(1).max(1) as f64;
    let lane_h = if lanes > 1.0 { (ROW_H - 2.0) / lanes } else { ROW_H };
    let h = if lanes > 1.0 { (lane_h - 1.0).max(2.0) } else { bar.bar_h };

    // A split task, or one that stopped and resumed, is drawn as its working
    // pieces with a dotted line through the idle time; each piece moves with
    // the drag, and a piece being dragged on its own takes the ones after it
    // along.
    let task = &project.tasks[index];
    let split = !summary && !library.layout.hide_splits && (task.segments.len() > 1 || task.actual_start.is_some());
    let pieces: Vec<(f64, f64)> = if split {
        crate::schedule::task_pieces(project, index)
            .into_iter()
            .map(|(from, to)| (scale.x_work(calendar, from), scale.x_work(calendar, to)))
            .collect()
    } else {
        Vec::new()
    };
    let pieces = if pieces.len() > 1 { pieces } else { Vec::new() };
    let bar_w = (bar.right - bar.left).max(2.0);
    let shown: Vec<(f64, f64)> = pieces
        .iter()
        .enumerate()
        .map(|(n, &(from, to))| {
            let moved = bar.piece_drag.filter(|(piece, _)| n >= *piece).map_or(0.0, |(_, dx)| dx);
            let stretch = if n + 1 == pieces.len() { bar.ghost_w - bar_w } else { 0.0 };
            (from + bar.ghost_dx + moved, (to - from + stretch).max(2.0))
        })
        .collect();

    let mut segments = Vec::new();
    let mut labels = Vec::new();
    for (at, row) in &drawn {
        let at = *at;
        let (Some(from), Some(to)) = (fmt::date_of(project, at, row.from), fmt::date_of(project, at, row.to)) else {
            continue;
        };
        let own = at == index;
        // The task's own start and finish are where its bar was laid out,
        // which is where Round Bars snapped them.
        let mut x1 = if own && row.from == D::Start { bar.left } else { scale.x_work(calendar, from) };
        let mut x2 = match row.to {
            D::Finish if own => bar.right,
            D::Start if own => bar.left,
            _ => scale.x_work(calendar, to),
        };
        // A bar being dragged takes the ends that follow the task with it.
        if own {
            if row.from.follows_task() {
                x1 += bar.ghost_dx;
            }
            if row.to.follows_task() {
                x2 += bar.ghost_dx;
            }
            if row.to == D::Finish {
                x2 += bar.ghost_w - bar_w;
            }
            if row.to == D::CompleteThrough {
                x2 = bar.left + bar.ghost_dx + bar.ghost_w * bar.ghost_pct as f64 / 100.0;
            }
        }
        if !span.overlaps(x1.min(x2) - 12.0, x1.max(x2) + BAR_LABEL_REACH) {
            continue;
        }
        let lane = (row.bar_row() - 1) as f64;
        let top = if lanes > 1.0 { y + 1.0 + lane * lane_h + (lane_h - h) / 2.0 } else { y + (ROW_H - h) / 2.0 };
        // A Task Path or Late Tasks highlight recolours the bar that stands
        // for the task itself, and leaves its progress, its slack and its
        // summary bracket alone.
        let stands_for_task = own && row.from == D::Start && matches!(row.to, D::Finish | D::Start) && row.middle != MiddleShape::Bracket;
        let colour = match &bar.accent {
            Some(accent) if stands_for_task => accent.clone(),
            _ => Paint::plan(&row.colour, Token::Bar),
        };
        let faded = own && if chart { bar.dragging } else { bar.live };
        let is_bar = chart && own && row.middle == MiddleShape::Full && row.pattern == Pattern::Solid && row.from == D::Start && row.to == D::Finish;
        let is_progress = chart && own && row.middle == MiddleShape::ThinMiddle && row.to == D::CompleteThrough;

        let draw = if row.middle == MiddleShape::Bracket {
            let recurring = project.is_summary(at) && project.tasks[at].recurrence.is_some();
            let occurrences = recurring.then(|| {
                project
                    .descendants(at)
                    .filter_map(|child| {
                        let occurrence = &project.tasks[child].scheduled;
                        let from = scale.x_work(calendar, occurrence.start);
                        let to = scale.x_work(calendar, occurrence.finish);
                        span.overlaps(from, to).then_some((from, to))
                    })
                    .collect()
            });
            SegmentDraw::Bracket { left: x1, right: x2, y, occurrences }
        } else if is_bar {
            SegmentDraw::ChartBar { x1, x2, top, h, pieces: shown.clone() }
        } else if is_progress {
            SegmentDraw::ChartProgress { x1, x2, centre, pieces: shown.clone(), percent: bar.ghost_pct }
        } else if let Some((f0, f1)) = row.middle.band()
            && x2 > x1
        {
            let (runs, join) = if own && !shown.is_empty() && row.from == D::Start && row.to == D::Finish {
                let join = match (shown.first(), shown.last()) {
                    (Some(first), Some(last)) => Some((first.0, last.0 + last.1, top + h / 2.0)),
                    _ => None,
                };
                (shown.iter().map(|&(a, w)| (a, a + w)).collect(), join)
            } else {
                (vec![(x1, x2)], None)
            };
            // Only the stretch on screen is filled: a pattern along a bar a
            // year long is drawn for the part that can be seen.
            let runs = runs
                .into_iter()
                .map(|(a, b): (f64, f64)| (a.max(span.left - 4.0), b.min(span.right + 4.0)))
                .filter(|(a, b)| b > a)
                .collect();
            SegmentDraw::Band { runs, top, h, f0, f1, join }
        } else {
            SegmentDraw::Nothing
        };

        let ends = [(&row.start, x1), (&row.end, x2)]
            .into_iter()
            .map(|(end, x)| {
                let bracket = matches!(end.shape, EndShape::BracketLeft | EndShape::BracketRight);
                SegmentEnd {
                    shape: end.shape,
                    kind: end.kind,
                    x,
                    colour: end.colour.clone(),
                    chart_bracket: chart && end.kind == EndKind::Solid && bracket,
                    chart_diamond: chart && end.shape == EndShape::Diamond && end.kind == EndKind::Solid && !bracket,
                    live_accent: chart && own && bar.live && bracket,
                }
            })
            .collect();
        segments.push(Segment { task: at, own, colour, faded, top, h, centre, pattern: row.pattern, draw, ends });

        // The text around the bar, each slot a field of the task the bar is
        // for. Inside text is only written when it fits.
        if !context.bar_text {
            continue;
        }
        let text = |field: Option<crate::Field>| field.map(|f| f.value(project, at, date_pattern)).unwrap_or_default();
        let soft = |text: String, (x, y, h): (f64, f64, f64), size: f32, anchor: Anchor, room: Option<f64>| BarLabel {
            text,
            x,
            y,
            h,
            size,
            ink: Token::InkSoft,
            anchor,
            room,
        };
        let reach = h / 2.0 + 4.0;
        let right_at = if chart && own { (bar.right + 6.0, y + 0.5, ROW_H) } else { (x2 + reach, y, ROW_H) };
        labels.push(soft(text(row.text.right), right_at, LABEL_SIZE, Anchor::Start, None));
        labels.push(soft(text(row.text.left), (x1 - reach, y, ROW_H), LABEL_SIZE, Anchor::End, None));
        let inside = text(row.text.inside);
        let room = (x2 - x1).max(0.0);
        labels.push(BarLabel {
            text: fit_label(&inside, x2 - x1, context.measure),
            x: x1,
            y: top,
            h,
            size: LABEL_SIZE - 1.0,
            ink: Token::OnBar,
            anchor: Anchor::Centre,
            room: Some(room),
        });
        labels.push(soft(text(row.text.top), (x1, y - 4.0, 10.0), LABEL_SIZE - 2.0, Anchor::Centre, Some(room)));
        labels.push(soft(text(row.text.bottom), (x1, y + ROW_H - 7.0, 10.0), LABEL_SIZE - 2.0, Anchor::Centre, Some(room)));
    }
    labels.retain(|label| !label.text.is_empty());

    StyledBar {
        index,
        line: bar.line,
        segments,
        labels,
        lanes: lanes as usize,
        lane_h,
        pieces,
        summary,
        marker: project.is_marker(index),
    }
}

/// The outline of an end shape centred on `x`, for a bar `h` tall whose top
/// is `top`.
pub fn end_outline(shape: EndShape, x: f64, top: f64, h: f64) -> Vec<(f64, f64)> {
    use EndShape as E;
    // End shapes stand a little taller than a thin bar, so they stay legible.
    let hh = (h / 2.0).max(4.0);
    let cy = top + h / 2.0;
    let hw = hh * 0.7;
    match shape {
        E::None => Vec::new(),
        E::HouseUp => vec![(x - hw, cy + hh), (x + hw, cy + hh), (x + hw, cy), (x, cy - hh), (x - hw, cy)],
        E::HouseDown => vec![(x - hw, cy - hh), (x + hw, cy - hh), (x + hw, cy), (x, cy + hh), (x - hw, cy)],
        E::Diamond => vec![(x, cy - hh), (x + hh, cy), (x, cy + hh), (x - hh, cy)],
        E::Circle => (0..16)
            .map(|n| {
                let angle = n as f64 / 16.0 * std::f64::consts::TAU;
                (x + hw * angle.cos(), cy + hw * angle.sin())
            })
            .collect(),
        E::ArrowUp => vec![(x, cy - hh), (x + hw, cy), (x + 1.0, cy), (x + 1.0, cy + hh), (x - 1.0, cy + hh), (x - 1.0, cy), (x - hw, cy)],
        E::ArrowDown => vec![(x, cy + hh), (x + hw, cy), (x + 1.0, cy), (x + 1.0, cy - hh), (x - 1.0, cy - hh), (x - 1.0, cy), (x - hw, cy)],
        E::ArrowRight => vec![(x + hh, cy), (x, cy - hw), (x, cy - 1.0), (x - hh, cy - 1.0), (x - hh, cy + 1.0), (x, cy + 1.0), (x, cy + hw)],
        E::ArrowLeft => vec![(x - hh, cy), (x, cy - hw), (x, cy - 1.0), (x + hh, cy - 1.0), (x + hh, cy + 1.0), (x, cy + 1.0), (x, cy + hw)],
        E::CaretUp => vec![(x - hw, cy + hh * 0.4), (x, cy - hh * 0.8), (x + hw, cy + hh * 0.4)],
        E::CaretDown => vec![(x - hw, cy - hh * 0.4), (x, cy + hh * 0.8), (x + hw, cy - hh * 0.4)],
        E::Line => vec![(x - 0.75, cy - hh), (x + 0.75, cy - hh), (x + 0.75, cy + hh), (x - 0.75, cy + hh)],
        E::Square => vec![(x - hw, cy - hw), (x + hw, cy - hw), (x + hw, cy + hw), (x - hw, cy + hw)],
        E::Star => (0..10)
            .map(|n| {
                let angle = n as f64 / 10.0 * std::f64::consts::TAU - std::f64::consts::FRAC_PI_2;
                let r = if n % 2 == 0 { hh } else { hh * 0.45 };
                (x + r * angle.cos(), cy + r * angle.sin())
            })
            .collect(),
        E::BracketLeft => vec![(x, cy - hh), (x + 3.0, cy - hh), (x + 3.0, cy - hh + 1.0), (x + 1.5, cy - hh + 1.0), (x + 1.5, cy + hh - 1.0), (x + 3.0, cy + hh - 1.0), (x + 3.0, cy + hh), (x, cy + hh)],
        E::BracketRight => vec![(x, cy - hh), (x - 3.0, cy - hh), (x - 3.0, cy - hh + 1.0), (x - 1.5, cy - hh + 1.0), (x - 1.5, cy + hh - 1.0), (x - 3.0, cy + hh - 1.0), (x - 3.0, cy + hh), (x, cy + hh)],
    }
}

/// A triangle, as three corners.
pub type Triangle = [(f64, f64); 3];

/// The summary bar as Project draws it: a flat bar `SUMMARY_H` tall with a
/// downward spike at each end. Returns the bar `(x, y, w, h)` and the two
/// spikes.
pub fn summary_outline(left: f64, right: f64, top: f64) -> ((f64, f64, f64, f64), Triangle, Triangle) {
    let width = (right - left).max(4.0);
    let right = left + width;
    let cap = (width / 2.0).min(5.0);
    let foot = top + SUMMARY_H + 5.0;
    let under = top + SUMMARY_H;
    (
        (left, top, width, SUMMARY_H),
        [(left, under), (left + cap, under), (left, foot)],
        [(right - cap, under), (right, under), (right, foot)],
    )
}

// ---------------------------------------------------------------- marks

/// What else a task's row shows besides its styled bars.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BarMarks {
    /// The baseline the Format tab picks, `(x, w)`, three pixels tall, five
    /// up from the bottom of the row.
    pub baseline: Option<(f64, f64)>,
    /// Total slack: a dashed (3, 2) line from the bar's end to its late
    /// finish, through the row's middle.
    pub slack: Option<(f64, f64)>,
    /// Slippage: a one pixel line from the baseline start to the start now.
    pub slippage: Option<(f64, f64)>,
    /// The deadline arrow's x, and whether the finish has missed it.
    pub deadline: Option<(f64, bool)>,
}

/// Which of the row's marks are shown.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MarksShown {
    pub baseline: bool,
    pub slack: bool,
}

/// Work out a task's row marks against its laid out bar.
pub fn bar_marks(project: &Project, scale: &Scale, index: usize, (left, right): (f64, f64), shown: MarksShown, look: ChartLook) -> BarMarks {
    let Some(task) = project.tasks.get(index) else {
        return BarMarks::default();
    };
    let calendar = &project.calendar;
    let show = &project.bar_style_rows.show;
    let base = task.baselines.get(show.baseline as usize).copied().flatten();
    let baseline = base.filter(|_| shown.baseline).map(|base| {
        let from = scale.x_work(calendar, base.start);
        let to = scale.x_work(calendar, base.finish);
        (from, (to - from).max(2.0))
    });
    let slack = (shown.slack && !project.is_summary(index) && task.scheduled.total_slack_minutes > 0)
        .then(|| scale.x_work(calendar, task.scheduled.late_finish))
        .filter(|x| *x > right)
        .map(|x| (right, x));
    let slippage = base
        .filter(|_| show.slippage)
        .map(|base| scale.x_work(calendar, base.start))
        .filter(|from| (from - left).abs() >= 1.0)
        .map(|from| (from.min(left), (from - left).abs()));
    let deadline = (look == ChartLook::Chart)
        .then_some(task.deadline)
        .flatten()
        .map(|at| (scale.x_work(calendar, at), task.scheduled.finish > at));
    BarMarks { baseline, slack, slippage, deadline }
}

// ---------------------------------------------------------------- the scene

/// One cell of a timescale tier.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneTick {
    pub x0: f64,
    pub x1: f64,
    /// The cell's label when it fits the cell, empty when it does not.
    pub label: String,
    /// On the lowest of more than one tier, a nonworking day's label is
    /// drawn quieter (`ink-faint` rather than `ink-soft`).
    pub working: bool,
}

/// One tier of the timescale, top first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneTier {
    pub align: TierAlign,
    pub tick_lines: bool,
    pub ticks: Vec<SceneTick>,
}

/// A line down the chart at a date.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DateLine {
    /// "today", "status", "project_start" or "project_finish".
    pub what: String,
    pub x: f64,
    pub line: LineType,
    pub paint: Paint,
    pub width: f64,
}

/// A progress line, bending to each task's progress point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressLine {
    pub points: Vec<(f64, f64)>,
    pub line: LineType,
    pub paint: Paint,
    /// The date written at its head, empty when the settings leave it off.
    pub label: String,
}

/// A dependency arrow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneLink {
    pub predecessor: TaskId,
    pub successor: TaskId,
    pub kind: LinkType,
    /// Both ends on the critical path.
    pub critical: bool,
    /// Drawn as a straight line end to end (the Layout dialog's straight
    /// links) rather than an elbow.
    pub straight: bool,
    pub route: ArrowRoute,
}

/// Shaded nonworking time: a column `day_w` wide at each x.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Nonworking {
    pub draw: NonworkingDraw,
    pub paint: Paint,
    pub day_w: f64,
    pub days: Vec<f64>,
}

/// The whole Gantt chart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GanttScene {
    pub kind: GanttKind,
    pub look: ChartLook,
    /// The chart's first day: x zero.
    pub from: NaiveDate,
    pub px_per_day: f64,
    pub row_h: f64,
    pub width: f64,
    pub body_h: f64,
    pub header_h: f64,
    pub rows: Vec<RowLayout>,
    pub tiers: Vec<SceneTier>,
    /// A `line` rule under every tier but the lowest.
    pub separator: bool,
    pub nonworking: Nonworking,
    pub bars: Vec<StyledBar>,
    pub marks: Vec<(usize, BarMarks)>,
    pub links: Vec<SceneLink>,
    pub date_lines: Vec<DateLine>,
    pub progress_lines: Vec<ProgressLine>,
    /// The rule between the rows, when shown, and the column rule of each
    /// tier (`GridLine` names the line; the plan's spec gives type and
    /// colour).
    pub row_lines: Option<(LineType, String)>,
}

/// What the scene is drawn with besides the plan.
#[derive(Debug, Clone, PartialEq)]
pub struct GanttRequest {
    pub options: GanttOptions,
    pub rows: RowRequest,
    pub show_critical: bool,
    pub show_links: bool,
    pub marks: MarksShown,
    pub bar_text: bool,
    pub grid_rows: bool,
    pub status_line: bool,
    /// The pattern dates are written in.
    pub date_pattern: String,
}

/// Lay the whole chart out.
pub fn scene(project: &Project, request: &GanttRequest, measure: &dyn Measure) -> GanttScene {
    let rows = super::rows::layout_rows(project, &request.rows);
    let layout = build_layout(project, rows, None, &request.options);
    let scale = layout.scale();
    let library = &project.bar_style_rows;
    let span = SpanWindow::ALL;
    let window = RowWindow::all(layout.rows.len());
    let judge = Judge::of(project, request.show_critical);

    let tiers = layout
        .tiers
        .iter()
        .enumerate()
        .map(|(n, tier)| {
            let lowest = n + 1 == layout.tiers.len();
            SceneTier {
                align: tier.align,
                tick_lines: tier.tick_lines,
                ticks: tier
                    .ticks
                    .iter()
                    .map(|tick| {
                        let (x0, x1) = (scale.x(tick.from), scale.x(tick.to));
                        SceneTick {
                            x0,
                            x1,
                            label: fit_label(&tick.label, x1 - x0, measure),
                            working: !lowest || layout.tiers.len() == 1 || project.calendar.is_working_day(tick.from.date()),
                        }
                    })
                    .collect(),
            }
        })
        .collect();

    let bar_h = bar_height(library);
    let context = StyleContext {
        project,
        judge: &judge,
        scale: &scale,
        span: &span,
        look: layout.look,
        bar_text: request.bar_text,
        date_pattern: &request.date_pattern,
        measure,
    };
    let mut bars = Vec::new();
    let mut marks = Vec::new();
    for (line, index) in layout.rows.iter().enumerate().filter_map(task_line) {
        let Some(task) = project.tasks.get(index) else {
            continue;
        };
        let Some(b) = layout.boxes.get(task.id) else {
            continue;
        };
        if task.hide_bar {
            continue;
        }
        let accent = bar_accent(&layout, project, index, &judge);
        let input = BarInput::at_rest(project, index, line, (b.left, b.right), accent, bar_h);
        bars.push(styled_bar(&context, &layout.styled, &input));
        marks.push((index, bar_marks(project, &scale, index, (b.left, b.right), request.marks, layout.look)));
    }

    let critical = |id: TaskId| project.tasks.iter().find(|t| t.id == id).is_some_and(|t| t.scheduled.critical);
    let link_style = library.layout.link_style;
    let links = if request.show_links && link_style != LinkStyle::Hidden {
        layout
            .links
            .crossing(window)
            .filter_map(|i| project.links.get(i))
            .filter_map(|link| {
                let straight = link_style == LinkStyle::Straight;
                let route = if straight {
                    let (from, to) = straight_link(&layout.boxes, link)?;
                    ArrowRoute { points: vec![from, to], head: to, head_down: false }
                } else {
                    elbow_route(&layout.boxes, link.predecessor, link.successor, link.kind)?
                };
                Some(SceneLink {
                    predecessor: link.predecessor,
                    successor: link.successor,
                    kind: link.kind,
                    critical: request.show_critical && critical(link.predecessor) && critical(link.successor),
                    straight,
                    route,
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    let gridlines = &library.gridlines;
    let body = (0.0, layout.rows.len() as f64 * ROW_H);
    let mut date_lines = Vec::new();
    let mut line = |what: &str, x: f64, spec: fmt::LineSpec, width: f64, fallback: Token| {
        if spec.kind != LineType::None {
            date_lines.push(DateLine { what: what.to_string(), x, line: spec.kind, paint: Paint::plan(&spec.colour, fallback), width });
        }
    };
    if let Some(x) = layout.today_x {
        line("today", x, gridlines.spec(GridLine::CurrentDate), 1.0, Token::Today);
    }
    let status_set = gridlines.lines.contains_key(&GridLine::StatusDate);
    if (layout.kind == GanttKind::TrackingGantt || status_set)
        && request.status_line
        && let Some(at) = project.status_date
    {
        line("status", scale.x(at), gridlines.spec(GridLine::StatusDate), 1.4, Token::Contextual);
    }
    line("project_start", scale.x(project.start_date), gridlines.spec(GridLine::ProjectStart), 1.0, Token::Contextual);
    line("project_finish", scale.x(project.finish_date), gridlines.spec(GridLine::ProjectFinish), 1.0, Token::Contextual);

    let progress = &library.progress;
    let progress_lines = fmt::progress_dates(progress, project)
        .into_iter()
        .filter_map(|(at, current)| {
            let (kind, colour) = if current { (progress.current_kind, &progress.current_colour) } else { (progress.other_kind, &progress.other_colour) };
            if kind == LineType::None {
                return None;
            }
            let x = scale.x_work(&project.calendar, at);
            let mut points = vec![(x, body.0)];
            for (line, index) in layout.rows.iter().enumerate().filter_map(task_line) {
                if let Some(point) = fmt::progress_point(project, index, at, progress.relation) {
                    points.push((scale.x_work(&project.calendar, point), line as f64 * ROW_H + ROW_H / 2.0));
                }
            }
            points.push((x, body.1));
            Some(ProgressLine {
                points,
                line: kind,
                paint: Paint::plan(colour, if current { Token::Danger } else { Token::Warn }),
                label: if progress.show_date { at.format(&request.date_pattern).to_string() } else { String::new() },
            })
        })
        .collect();

    let row_lines = request.grid_rows.then(|| {
        let spec = gridlines.spec(GridLine::GanttRows);
        let (kind, colour) = spec.at(0);
        (kind, colour.to_string())
    });

    GanttScene {
        kind: layout.kind,
        look: layout.look,
        from: layout.from,
        px_per_day: layout.px_per_day,
        row_h: ROW_H,
        width: layout.width,
        body_h: layout.body_h,
        header_h: layout.header_h,
        rows: row_layouts(project, &layout.rows, &request.rows, ROW_H),
        tiers,
        separator: request.options.timescale.separator,
        nonworking: Nonworking {
            draw: layout.nonworking_draw,
            paint: Paint::plan(&layout.nonworking_colour, Token::Nonworking),
            day_w: layout.px_per_day,
            days: layout.nonworking.clone(),
        },
        bars,
        marks,
        links,
        date_lines,
        progress_lines,
        row_lines,
    }
}

/// The instant a progress date or an x reads as, for callers that turn a
/// scene's x back into a date.
pub fn date_at(scene: &GanttScene, x: f64) -> NaiveDateTime {
    Scale { origin: scene.from, px_per_day: scene.px_per_day }.at_x(x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Estimate;
    use crate::{Link, Task};

    fn plan() -> Project {
        let mut project = Project::blank(NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap());
        project.tasks.push(Task::new(1, "Design", 2 * 480));
        project.tasks.push(Task::new(2, "Build", 3 * 480));
        project.tasks.push(Task::new(3, "Go live", 0));
        project.links.push(Link { predecessor: 1, successor: 2, ..Link::default() });
        project.links.push(Link { predecessor: 2, successor: 3, ..Link::default() });
        crate::schedule(&mut project).unwrap();
        project
    }

    fn request() -> GanttRequest {
        GanttRequest {
            options: GanttOptions {
                timescale: Timescale::preset("Days"),
                round_bars: false,
                kind: GanttKind::GanttChart,
                selected: None,
                today: NaiveDate::from_ymd_opt(2026, 3, 3).unwrap(),
            },
            rows: RowRequest::default(),
            show_critical: true,
            show_links: true,
            marks: MarksShown::default(),
            bar_text: true,
            grid_rows: false,
            status_line: false,
            date_pattern: "%d/%m/%y".into(),
        }
    }

    #[test]
    fn bars_sit_on_their_lines_from_working_day_to_working_day() {
        let project = plan();
        let scene = scene(&project, &request(), &Estimate::CHART);
        assert_eq!(scene.from, NaiveDate::from_ymd_opt(2026, 3, 2).unwrap());
        assert_eq!(scene.px_per_day, 26.0);
        let design = &scene.bars[0];
        let bar = design.segments.iter().find_map(|s| match &s.draw {
            SegmentDraw::ChartBar { x1, x2, top, h, .. } => Some((*x1, *x2, *top, *h)),
            _ => None,
        });
        assert_eq!(bar, Some((0.0, 52.0, 5.5, 11.0)), "two days from Monday, centred in a 22 pixel row");
        assert_eq!(scene.bars[1].line, 1);
        assert!(scene.bars[2].marker);
    }

    #[test]
    fn links_route_from_bar_to_bar_and_carry_the_critical_flag() {
        let project = plan();
        let scene = scene(&project, &request(), &Estimate::CHART);
        assert_eq!(scene.links.len(), 2);
        let first = &scene.links[0];
        assert_eq!(first.route.points.first(), Some(&(52.0, 11.0)));
        assert_eq!(first.route.head, (52.0, 27.0), "back to back: a straight drop into the next row");
        assert!(first.critical);
    }

    #[test]
    fn the_timescale_has_the_presets_tiers_and_weekends_are_shaded() {
        let project = plan();
        let scene = scene(&project, &request(), &Estimate::CHART);
        assert_eq!(scene.tiers.len(), 2);
        assert_eq!(scene.tiers[1].ticks[0].x0, 0.0);
        assert_eq!(scene.tiers[1].ticks[0].x1, 26.0);
        assert_eq!(scene.nonworking.days[0], 5.0 * 26.0, "Saturday is the sixth day");
        assert!(scene.date_lines.iter().any(|l| l.what == "today" && l.x == 26.0));
        let json = serde_json::to_value(&scene).unwrap();
        assert!(json["bars"][0]["segments"][0]["colour"].is_string() || json["bars"][0]["segments"][0]["colour"].is_object());
    }

    #[test]
    fn a_label_fits_or_is_dropped() {
        assert_eq!(fit_label("Mar", 30.0, &Estimate::CHART), "Mar");
        assert_eq!(fit_label("March", 30.0, &Estimate::CHART), "");
    }
}

//! The internal windows the workspace is divided into: the table beside the
//! chart, or one view on its own, and below either the Details pane when it
//! is open (`views::forms`: a form, or the Leveling Gantt under a view that
//! is not the table and chart), with a splitter between that is dragged up
//! and down.
//!
//! PORT: from `SplitPanes`, `SoloGrid`, `PaneTab`, `Splitter`, `thumb`,
//! `wheel` and `settle` in dioxus-ref/src/main.rs, which had grown to a third
//! of that file.
//!
//! ```text
//!   +- Entry Table  12 rows  [#] -+- Gantt Chart ---------------- [#] -+   tabs
//!   | heading                     || timescale                          |
//!   | rows    (grid::TaskGrid)    || bars    (gantt::GanttChart)      |#|  bar down the
//!   |                             ||                                  |#|  right, over
//!   | rail                        || rail                               |  both panes
//!   +-----------------------------++------------------------------------+
//!                                 ^ splitter
//! ```
//!
//! **One vertical position.** Neither pane scrolls itself up and down: both
//! place their rows from `Shared::grid_scroll`, and the wheel over either, the
//! bar down the right, and the keyboard all write that one number. Their rows
//! cannot come apart, because there is nothing to keep in step. Each pane owns
//! its sideways position, and draws its own strip along the bottom for it.

use std::cell::Cell as StdCell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, CursorStyle, DispatchPhase, Entity, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels,
    SharedString, Subscription, WeakEntity, Window, canvas, div, prelude::*, px,
};

use crate::controls::{Choice, Select, Tooltip};
use crate::state::{AppState, Edit, PaneFocus, TaskFilter, ViewKind};
use crate::theme::{ActiveTheme, Colours};
use crate::views::forms::{self, Lower};
use crate::viewport::{self, RAIL_H};
use crate::workspace::Shared;

/// How wide the splitter is.
pub const SPLITTER_W: f32 = 5.0;

/// Where a scrollbar thumb sits, as shares of its track: where it starts and
/// how much of the track it takes. `None` when everything already fits.
///
/// Of the content, not of the scrollable remainder: the thumb then stands for
/// the piece of the plan on screen, which is what it is for.
pub(crate) fn thumb_span(at: f64, port: f64, content: f64) -> Option<(f64, f64)> {
    if content <= port + 1.0 || port <= 1.0 {
        return None;
    }
    let share = (port / content).clamp(0.04, 1.0);
    let from = (at / content).clamp(0.0, 1.0 - share);
    Some((from, share))
}

/// Move the chart sideways to `left`, held inside the plan. Written only when
/// it moves, because every write redraws the chart.
pub(crate) fn chart_scroll_to(shared: &Shared, left: f64, cx: &mut gpui::App) {
    let reach = crate::gantt::chart_width(shared.state.read(cx));
    shared.chart_scroll.0.update(cx, |pane, cx| {
        let next = left.clamp(0.0, (reach - pane.width).max(0.0));
        if (next - pane.left).abs() >= 0.5 {
            pane.left = next;
            cx.notify();
        }
    });
}

/// The panes under the ribbon.
pub struct Panes {
    shared: Shared,
    grid: Entity<crate::grid::TaskGrid>,
    chart: Entity<crate::gantt::GanttChart>,
    single: Entity<crate::views::ViewHost>,
    /// The critical path view's chart: just the chain, rebuilt when the chain
    /// changes, because a chart is told its rows when it is made.
    chain: Option<(Vec<usize>, Entity<crate::gantt::GanttChart>)>,
    /// The splitter being dragged: where the pointer started and how wide the
    /// table was then. Tracked from where it started rather than from the grip,
    /// so a pointer faster than the grip cannot drop it.
    splitter_drag: Option<(f32, f64)>,
    /// The bar down the right being dragged: where the pointer started and
    /// where the panes were scrolled to then.
    bar_drag: Option<(f32, f64)>,
    /// The chart's sideways strip being dragged: where the pointer started
    /// and how far along the chart was then.
    chart_drag: Option<(f32, f64)>,
    /// The chart's strip on screen, from its last paint.
    chart_strip: Rc<StdCell<Option<Bounds<Pixels>>>>,
    /// The bar's track on screen, from its last paint.
    bar: Rc<StdCell<Option<Bounds<Pixels>>>>,
    /// The form in the Details pane, apart from the one a form view fills
    /// the frame with, because both can be on screen in turn with their own
    /// drafts.
    lower_form: Entity<forms::FormsView>,
    /// A view chosen for the Details pane, drawn by a host of its own.
    lower_view: Option<(ViewKind, Entity<crate::views::ViewHost>)>,
    /// The bar between the view and the Details pane being dragged: where
    /// the pointer started and the top view's share of the height then.
    share_drag: Option<(f32, f32)>,
    /// The panes on screen, from their last paint, to turn a drag of the
    /// Details splitter into a share of the height.
    column: Rc<StdCell<Option<Bounds<Pixels>>>>,
    _observers: Vec<Subscription>,
}

impl Panes {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observers = vec![
            // The ribbon and the macro language set the view directly, so a
            // combination (Task Entry, Resource Allocation) is turned into
            // its top view and Details pane here, whatever set it.
            cx.observe(&shared.state, |_, state, cx| {
                forms::settle(&state, cx);
                cx.notify();
            }),
            cx.observe(&shared.grid_scroll.0, |_, _, cx| cx.notify()),
            cx.observe(&shared.chart_scroll.0, |_, _, cx| cx.notify()),
        ];
        Self {
            shared: shared.clone(),
            grid: cx.new(|cx| crate::grid::TaskGrid::new(shared, window, cx)),
            chart: cx.new(|cx| crate::gantt::GanttChart::new(shared, None, true, window, cx)),
            single: cx.new(|cx| crate::views::ViewHost::new(shared, window, cx)),
            chain: None,
            splitter_drag: None,
            bar_drag: None,
            chart_drag: None,
            chart_strip: Rc::new(StdCell::new(None)),
            bar: Rc::new(StdCell::new(None)),
            lower_form: cx.new(|cx| forms::FormsView::below(shared, window, cx)),
            lower_view: None,
            share_drag: None,
            column: Rc::new(StdCell::new(None)),
            _observers: observers,
        }
    }

    fn state(&self) -> &Entity<AppState> {
        &self.shared.state
    }

    /// The chart of just the critical chain, made again when the chain moves.
    fn chain_chart(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<crate::gantt::GanttChart> {
        let chain: Vec<usize> = aop_core::critical_path(&self.state().read(cx).project)
            .into_iter()
            .map(|step| step.index)
            .collect();
        if let Some((seen, chart)) = &mut self.chain {
            // The same chart, told its new rows, keeps its scroll position and
            // its subscriptions rather than starting over.
            if *seen != chain {
                chart.update(cx, |chart, cx| chart.set_rows(Some(chain.clone()), cx));
                *seen = chain;
            }
            return chart.clone();
        }
        let shared = self.shared.clone();
        let rows = chain.clone();
        let chart = cx.new(|cx| crate::gantt::GanttChart::new(&shared, Some(rows), false, window, cx));
        self.chain = Some((chain, chart.clone()));
        chart
    }

    fn drag_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some((from_x, from_left)) = self.chart_drag {
            // One pixel of thumb is worth content-over-port pixels of chart.
            let reach = crate::gantt::chart_width(self.state().read(cx));
            let port = self.shared.chart_scroll.0.read(cx).width;
            if port > 1.0 && reach > port {
                let moved = (f32::from(event.position.x) - from_x) as f64;
                chart_scroll_to(&self.shared, from_left + moved * reach / port, cx);
            }
        }
        if let Some((from_x, from_width)) = self.splitter_drag {
            let moved = (f32::from(event.position.x) - from_x) as f64;
            self.state().edit(cx, |s| s.set_table_width(from_width + moved));
        }
        if let Some((from_y, from_top)) = self.bar_drag {
            let rows = self.state().read(cx).layout_row_count();
            let content = viewport::content_height(rows);
            let track = self.bar.get().map_or(0.0, |b| f64::from(f32::from(b.size.height)));
            if track > 1.0 {
                // The thumb stands for the panes as a share of the plan, so
                // one pixel of thumb is worth content-over-track pixels.
                let moved = (f32::from(event.position.y) - from_y) as f64;
                viewport::scroll_to(&self.shared.grid_scroll, from_top + moved * content / track, rows, cx);
            }
        }
        if let Some((from_y, from_share)) = self.share_drag {
            let height = self.column.get().map_or(0.0, |b| f32::from(b.size.height));
            if height > 1.0 {
                forms::set_share(from_share + (f32::from(event.position.y) - from_y) / height);
                cx.notify();
            }
        }
    }

    fn drag_ended(&mut self, cx: &mut Context<Self>) {
        self.splitter_drag = None;
        self.bar_drag = None;
        self.chart_drag = None;
        self.share_drag = None;
        cx.notify();
    }

    /// Listeners on the whole window while a drag lasts.
    fn drag_sheet(panes: WeakEntity<Self>) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moving = panes.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = moving.update(cx, |this, cx| this.drag_moved(event, cx));
                    }
                });
                let ending = panes.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = ending.update(cx, |this, cx| this.drag_ended(cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    /// The bar down the right, over both panes, because they fill the split
    /// and there is no column left to give it.
    fn down_bar(&self, rows: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let scroll = *self.shared.grid_scroll.0.read(cx);
        let content = viewport::content_height(rows);
        let span = thumb_span(scroll.top, scroll.height, content);
        let bar = self.bar.clone();
        let panes = cx.entity().downgrade();
        let grid_scroll = self.shared.grid_scroll.clone();
        let held = self.bar_drag.is_some();
        let top = scroll.top;
        let page = scroll.height * 0.9;
        // Below the headings of the two panes, which grow with the tiers.
        let header_h = crate::gantt::header_height(self.state().read(cx));
        div()
            .id("down-bar")
            .absolute()
            .right_0()
            .top(px(header_h as f32))
            .bottom(px(RAIL_H as f32))
            .w(px(RAIL_H as f32))
            .bg(c.surface_2)
            .border_l_1()
            .border_color(c.line)
            .when(span.is_none(), |bar| bar.invisible())
            .child(
                canvas(move |bounds, _, _| bar.set(Some(bounds)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .on_scroll({
                let grid_scroll = grid_scroll.clone();
                move |event, _, cx| {
                    let (_, down) = viewport::wheel_travel(event);
                    viewport::scroll_rows(&grid_scroll, down, rows, cx);
                }
            })
            // A click beside the thumb pages towards it.
            .on_mouse_down(MouseButton::Left, {
                let bar = self.bar.clone();
                move |event, _, cx| {
                    let Some(bounds) = bar.get() else { return };
                    let Some((from, share)) = span else { return };
                    let track = f64::from(f32::from(bounds.size.height));
                    let at = f64::from(f32::from(event.position.y - bounds.origin.y)) / track.max(1.0);
                    let by = if at < from { -page } else if at > from + share { page } else { 0.0 };
                    viewport::scroll_rows(&grid_scroll, by, rows, cx);
                }
            })
            .when_some(span, |bar, (from, share)| {
                bar.child(
                    div()
                        .id("down-thumb")
                        .absolute()
                        .right(px(2.0))
                        .w(px(7.0))
                        .min_h(px(24.0))
                        .top(gpui::relative(from as f32))
                        .h(gpui::relative(share as f32))
                        .rounded(px(5.0))
                        .bg(c.ink_faint)
                        .opacity(if held { 0.8 } else { 0.5 })
                        .hover(|thumb| thumb.opacity(0.8))
                        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                            cx.stop_propagation();
                            let y = f32::from(event.position.y);
                            let _ = panes.update(cx, |this, cx| {
                                this.bar_drag = Some((y, top));
                                cx.notify();
                            });
                        }),
                )
            })
    }

    /// The strip along the bottom of the chart that scrolls it sideways.
    fn chart_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let scroll = *self.shared.chart_scroll.0.read(cx);
        let reach = crate::gantt::chart_width(self.state().read(cx));
        let span = thumb_span(scroll.left, scroll.width, reach);
        let panes = cx.entity().downgrade();
        let held = self.chart_drag.is_some();
        let left = scroll.left;
        let page = scroll.width * 0.9;
        let shared = self.shared.clone();
        let wheel = self.shared.clone();
        let strip = self.chart_strip.clone();
        let track = self.chart_strip.clone();
        div()
            .id("chart-rail")
            .flex_none()
            .h(px(RAIL_H as f32))
            .w_full()
            .relative()
            .bg(c.surface_2)
            .border_t_1()
            .border_color(c.line)
            .on_scroll(move |event, _, cx| {
                let (across, down) = viewport::wheel_travel(event);
                let by = if across != 0.0 { across } else { down };
                let at = wheel.chart_scroll.0.read(cx).left;
                chart_scroll_to(&wheel, at + by, cx);
            })
            .child(
                canvas(move |bounds, _, _| strip.set(Some(bounds)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            // A click beside the thumb pages towards it.
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                let (Some((from, share)), Some(bounds)) = (span, track.get()) else {
                    return;
                };
                let along = f64::from(f32::from(event.position.x - bounds.origin.x))
                    / f64::from(f32::from(bounds.size.width)).max(1.0);
                let by = if along < from { -page } else if along > from + share { page } else { 0.0 };
                chart_scroll_to(&shared, left + by, cx);
            })
            .when_some(span, |rail, (from, share)| {
                rail.child(
                    div()
                        .id("chart-rail-thumb")
                        .absolute()
                        .bottom(px(2.0))
                        .h(px(7.0))
                        .min_w(px(24.0))
                        .left(gpui::relative(from as f32))
                        .w(gpui::relative(share as f32))
                        .rounded(px(5.0))
                        .bg(c.ink_faint)
                        .opacity(if held { 0.8 } else { 0.5 })
                        .hover(|thumb| thumb.opacity(0.8))
                        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                            cx.stop_propagation();
                            let x = f32::from(event.position.x);
                            let _ = panes.update(cx, |this, cx| {
                                this.chart_drag = Some((x, left));
                                cx.notify();
                            });
                        }),
                )
            })
    }

    fn splitter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let panes = cx.entity().downgrade();
        let state = self.state().clone();
        let held = self.splitter_drag.is_some();
        div()
            .id("splitter")
            .relative()
            .flex_none()
            .w(px(SPLITTER_W))
            .h_full()
            .bg(if held { c.accent } else { c.line })
            .hover(move |grip| grip.bg(c.accent))
            .cursor(CursorStyle::ResizeLeftRight)
            // A grip five pixels wide is a hard thing to land on; the area
            // that takes the press reaches four pixels either side of it.
            .child(div().absolute().top_0().bottom_0().left(px(-4.0)).right(px(-4.0)))
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                cx.stop_propagation();
                let x = f32::from(event.position.x);
                let width = state.read(cx).table_view_width();
                let _ = panes.update(cx, |this, cx| {
                    this.splitter_drag = Some((x, width));
                    cx.notify();
                });
            })
    }
}

/// One internal window's title tab.
struct PaneTab {
    id: &'static str,
    name: SharedString,
    subtitle: String,
    maximised: bool,
    /// Which half this pane fills when it takes over, so the button can show it.
    fills: &'static str,
    /// Whether there is anything to maximise into. A single-pane view has not.
    splittable: bool,
    on_toggle: Option<Toggle>,
}

/// What a pane tab's maximise button does.
type Toggle = Rc<dyn Fn(&mut gpui::App)>;

impl PaneTab {
    fn render(self, c: Colours, cx: &gpui::App) -> gpui::Div {
        // The glyph shows the layout the click produces: this pane filling the
        // frame, or the split coming back.
        let glyph = if self.maximised { "layout-split" } else { self.fills };
        let hint = if self.maximised { "Restore the split" } else { "Fill the frame with this pane" };
        div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .h(px(25.0))
            .px(px(10.0))
            .min_w(px(120.0))
            .bg(c.surface_3)
            .border_1()
            .border_b_0()
            .border_color(c.line)
            .rounded_t(px(6.0))
            .text_size(px(11.0))
            .text_color(c.accent_bright)
            .overflow_hidden()
            .child(div().flex_none().size(px(7.0)).rounded_full().bg(c.accent).opacity(0.75))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(self.name))
            .when(!self.subtitle.is_empty(), |tab| {
                tab.child(
                    div()
                        .flex_none()
                        .pr(px(4.0))
                        .whitespace_nowrap()
                        .text_size(px(10.0))
                        .text_color(c.ink_faint)
                        .child(self.subtitle),
                )
            })
            .when_some(self.on_toggle.filter(|_| self.splittable), |tab, toggle| {
                tab.child(
                    div()
                        .id(self.id)
                        .flex_none()
                        .w(px(20.0))
                        .h(px(19.0))
                        .ml(px(4.0))
                        .mr(px(-2.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.0))
                        .text_color(c.ink_faint)
                        .hover(move |button| button.bg(c.hover).text_color(c.ink))
                        .tooltip(Tooltip::text(hint))
                        .on_click(move |_, _, cx| toggle(cx))
                        .child(crate::icons::icon(glyph, 13.0, cx).text_color(c.ink_soft)),
                )
            })
    }
}

/// The bordered box an internal window's body sits in.
fn frame(c: Colours) -> gpui::Div {
    div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .border_1()
        .border_color(c.line)
        .rounded_tr(px(6.0))
        .bg(c.surface)
        .overflow_hidden()
}

impl Panes {
    /// The tabs and body of one view: the whole frame, or the top half of it
    /// when the Details pane is open, or for the Leveling Gantt the bottom.
    fn layout(&mut self, view: ViewKind, window: &mut Window, cx: &mut Context<Self>) -> (Vec<gpui::AnyElement>, gpui::AnyElement) {
        let c = *cx.colours();
        let (focus, grid_width, rows, filter_note, resources) = {
            let s = self.state().read(cx);
            let count = s.visible_row_count();
            let note = if s.filter == TaskFilter::All {
                format!("{count} rows")
            } else {
                format!("{count} rows \u{00b7} {}", s.filter.label())
            };
            (
                s.pane_focus,
                s.table_view_width(),
                s.layout_row_count(),
                note,
                s.project.resources.len(),
            )
        };

        let toggle = |pane: PaneFocus, state: Entity<AppState>| -> Option<Toggle> {
            Some(Rc::new(move |cx: &mut gpui::App| state.edit(cx, |s| s.toggle_pane(pane))))
        };

        let frame = frame(c);

        match view {
            // The table and the chart are two internal windows sharing one
            // scroll, so their rows stay aligned however far down you go. The
            // critical path is two windows for the same reason: the report says
            // which tasks are on the chain, the chart says when, and either on
            // its own is half the answer.
            // The Gantt variants are the same two windows; telling them
            // apart is the chart's business (`ViewKind::is_gantt_variant`).
            ViewKind::GanttChart
            | ViewKind::TrackingGantt
            | ViewKind::CriticalPath
            | ViewKind::DetailGantt
            | ViewKind::LevelingGantt
            | ViewKind::MultipleBaselinesGantt
            | ViewKind::BarRollup
            | ViewKind::MilestoneRollup => {
                let critical = view == ViewKind::CriticalPath;
                let (left, left_name, left_sub, right, right_name): (gpui::AnyElement, &'static str, String, _, SharedString) =
                    if critical {
                        let chart = self.chain_chart(window, cx);
                        let steps = self.chain.as_ref().map_or(0, |(chain, _)| chain.len());
                        (
                            self.single.clone().into_any_element(),
                            "Critical Path",
                            format!("{steps} on the chain"),
                            chart,
                            "Chart".into(),
                        )
                    } else {
                        (
                            self.grid.clone().into_any_element(),
                            "Entry Table",
                            filter_note,
                            self.chart.clone(),
                            view.label().into(),
                        )
                    };
                let show_left = focus != PaneFocus::ChartOnly;
                let show_right = focus != PaneFocus::TableOnly;
                // The left column is one width all the way down, so its tab,
                // its titles, its cells and its strip are all cut off at the
                // same place. Fixed at the splitter's width while both are
                // showing, filling the frame when the table is alone.
                let size_left = move |pane: gpui::Div| {
                    if focus == PaneFocus::TableOnly {
                        pane.flex_1().min_w_0()
                    } else {
                        pane.flex_grow(0.0).flex_shrink(1.0).w(px(grid_width as f32)).min_w(px(AppState::MIN_PANE as f32))
                    }
                };
                let mut tabs = Vec::new();
                if show_left {
                    tabs.push(
                        size_left(div().flex())
                            .child(
                                PaneTab {
                                    id: "max-left",
                                    name: left_name.into(),
                                    subtitle: left_sub,
                                    maximised: focus == PaneFocus::TableOnly,
                                    fills: "layout-left",
                                    splittable: true,
                                    on_toggle: toggle(PaneFocus::TableOnly, self.state().clone()),
                                }
                                .render(c, cx)
                                .flex_1(),
                            )
                            .into_any_element(),
                    );
                }
                // The right tab goes with the right pane. Leaving it behind is
                // a header for a pane that is not there.
                if show_right {
                    tabs.push(
                        PaneTab {
                            id: "max-right",
                            name: right_name,
                            subtitle: String::new(),
                            maximised: focus == PaneFocus::ChartOnly,
                            fills: "layout-right",
                            splittable: true,
                            on_toggle: toggle(PaneFocus::ChartOnly, self.state().clone()),
                        }
                        .render(c, cx)
                        .flex_1()
                        .into_any_element(),
                    );
                }
                let split = div()
                    .relative()
                    .size_full()
                    .flex()
                    .when(self.splitter_drag.is_some(), |split| split.cursor(CursorStyle::ResizeLeftRight))
                    .when(show_left, |split| {
                        split.child(size_left(div().h_full().overflow_hidden()).child(left))
                    })
                    .when(show_left && show_right, |split| split.child(self.splitter(cx)))
                    .when(show_right, |split| {
                        split.child(
                            div()
                                .flex_1()
                                .min_w(px(AppState::MIN_PANE as f32))
                                .h_full()
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .child(div().flex_1().min_h_0().child(right))
                                // The chart's own strip along the bottom, the
                                // twin of the table's, so the two bodies are
                                // the same height and their last rows level.
                                // A report's chart of one chain is not
                                // scrolled sideways, so it has none.
                                .when(!critical, |pane| pane.child(self.chart_rail(cx))),
                        )
                    })
                    .when(!critical, |split| split.child(self.down_bar(rows, cx)));
                (tabs, frame.child(split).into_any_element())
            }

            // The table on its own. A heading that scrolls away is no better
            // here than it is beside a chart, so it is the same table, with
            // the same bar down the right.
            ViewKind::TaskSheet => {
                let tab = PaneTab {
                    id: "max-solo",
                    name: view.label().into(),
                    subtitle: filter_note,
                    maximised: false,
                    fills: "layout-split",
                    splittable: false,
                    on_toggle: None,
                }
                .render(c, cx)
                .flex_1();
                let solo = div()
                    .relative()
                    .size_full()
                    .child(self.grid.clone())
                    .child(self.down_bar(rows, cx));
                (vec![tab.into_any_element()], frame.child(solo).into_any_element())
            }

            // Every other view is a single internal window.
            _ => {
                let subtitle = match view {
                    ViewKind::ResourceSheet | ViewKind::ResourceUsage | ViewKind::TeamPlanner => {
                        format!("{resources} resources")
                    }
                    _ => filter_note,
                };
                let tab = PaneTab {
                    id: "max-single",
                    name: view.label().into(),
                    subtitle,
                    maximised: false,
                    fills: "layout-split",
                    // A single-pane view has nothing to maximise into.
                    splittable: false,
                    on_toggle: None,
                }
                .render(c, cx)
                .flex_1();
                (vec![tab.into_any_element()], frame.child(self.single.clone()).into_any_element())
            }
        }
    }

    /// The Details pane's own tab: what is below, chosen from Project's
    /// Details list, and a button that gives the view the frame back.
    fn lower_tab(&self, view: ViewKind, lower: Lower, c: Colours, cx: &mut Context<Self>) -> gpui::AnyElement {
        let options: Vec<Choice> = Lower::ALL
            .into_iter()
            .filter(|lower| *lower != Lower::LevelingGantt || forms::gantt_fits_below(view))
            .filter(|lower| lower.shown_view() != Some(view))
            .map(|lower| Choice::new(lower.value(), lower.label()))
            .collect();
        let picking = self.state().clone();
        let closing = self.state().clone();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .child(
                Select::new("details-view", lower.value(), options).width(150.0).on_change(move |value, _, cx| {
                    let lower = Lower::ALL.into_iter().find(|lower| lower.value() == value);
                    forms::choose_lower(&picking, lower, cx);
                }),
            )
            .child(
                div()
                    .id("details-close")
                    .flex_none()
                    .w(px(20.0))
                    .h(px(19.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.0))
                    .hover(move |button| button.bg(c.hover))
                    .tooltip(Tooltip::text("Hide the Details pane"))
                    .on_click(move |_, _, cx| forms::choose_lower(&closing, None, cx))
                    .child(crate::icons::icon("x", 13.0, cx).text_color(c.ink_soft)),
            )
            .into_any_element()
    }

    /// The bar between the view and the Details pane, dragged up and down.
    fn details_splitter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let panes = cx.entity().downgrade();
        let held = self.share_drag.is_some();
        div()
            .id("details-splitter")
            .relative()
            .flex_none()
            .w_full()
            .h(px(SPLITTER_W))
            .my(px(3.0))
            .rounded(px(2.0))
            .bg(if held { c.accent } else { c.line })
            .hover(move |grip| grip.bg(c.accent))
            .cursor(CursorStyle::ResizeUpDown)
            // As with the side splitter, the press is taken a little either
            // side of the grip.
            .child(div().absolute().left_0().right_0().top(px(-4.0)).bottom(px(-4.0)))
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                cx.stop_propagation();
                let y = f32::from(event.position.y);
                let _ = panes.update(cx, |this, cx| {
                    this.share_drag = Some((y, forms::details().share));
                    cx.notify();
                });
            })
    }
}

impl Render for Panes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let view = self.state().read(cx).view;
        let sheet = (self.splitter_drag.is_some()
            || self.bar_drag.is_some()
            || self.chart_drag.is_some()
            || self.share_drag.is_some())
        .then(|| Self::drag_sheet(cx.entity().downgrade()));

        let (tabs, body) = self.layout(view, window, cx);
        let tab_row = |tabs: Vec<gpui::AnyElement>| div().flex().flex_none().gap(px(6.0)).min_w_0().children(tabs);
        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .pt(px(6.0))
            .px(px(6.0))
            .bg(c.bg);

        // A form that fills the frame has nothing below it; anything else
        // can have the Details pane.
        let details = forms::details();
        let lower = details.lower.filter(|_| !matches!(view, ViewKind::TaskForm | ViewKind::ResourceForm));
        let Some(lower) = lower else {
            return root.child(tab_row(tabs)).child(body).children(sheet);
        };

        let (mut lower_tabs, lower_body) = match lower {
            Lower::LevelingGantt => self.layout(ViewKind::LevelingGantt, window, cx),
            other if other.shown_view().is_some() => {
                let kind = other.shown_view().unwrap_or(ViewKind::TaskUsage);
                let host = match &self.lower_view {
                    Some((shown, host)) if *shown == kind => host.clone(),
                    _ => {
                        let shared = self.shared.clone();
                        let host = cx.new(|cx| crate::views::ViewHost::pinned(&shared, kind, window, cx));
                        self.lower_view = Some((kind, host.clone()));
                        host
                    }
                };
                let tab = PaneTab {
                    id: "max-details",
                    name: kind.label().into(),
                    subtitle: String::new(),
                    maximised: false,
                    fills: "layout-split",
                    splittable: false,
                    on_toggle: None,
                }
                .render(c, cx)
                .flex_1();
                (vec![tab.into_any_element()], frame(c).child(host).into_any_element())
            }
            _ => {
                let name = match lower {
                    Lower::ResourceForm => details.resource_form.label(),
                    _ => details.task_form.label(),
                };
                let tab = PaneTab {
                    id: "max-details",
                    name: name.into(),
                    subtitle: String::new(),
                    maximised: false,
                    fills: "layout-split",
                    splittable: false,
                    on_toggle: None,
                }
                .render(c, cx)
                .flex_1();
                (vec![tab.into_any_element()], frame(c).child(self.lower_form.clone()).into_any_element())
            }
        };
        lower_tabs.push(self.lower_tab(view, lower, c, cx));

        let column = self.column.clone();
        root.child(
            canvas(move |bounds, _, _| column.set(Some(bounds)), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .relative()
        .when(self.share_drag.is_some(), |root| root.cursor(CursorStyle::ResizeUpDown))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .min_h_0()
                .min_w_0()
                .h(gpui::relative(details.share))
                .child(tab_row(tabs))
                .child(body),
        )
        .child(self.details_splitter(cx))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(tab_row(lower_tabs))
                .child(lower_body),
        )
        .children(sheet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_to_scroll_draws_no_thumb() {
        assert_eq!(thumb_span(0.0, 500.0, 400.0), None);
        assert_eq!(thumb_span(0.0, 0.0, 400.0), None);
    }

    #[test]
    fn a_thumb_stands_for_the_part_on_screen() {
        let (from, share) = thumb_span(250.0, 250.0, 1000.0).unwrap();
        assert_eq!((from, share), (0.25, 0.25));
        // Scrolled to the end, it reaches the end and no further.
        let (from, share) = thumb_span(750.0, 250.0, 1000.0).unwrap();
        assert!((from + share - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_huge_plan_still_gives_a_thumb_you_can_see() {
        let (_, share) = thumb_span(0.0, 500.0, 150_000.0 * 22.0).unwrap();
        assert_eq!(share, 0.04);
    }
}

//! The Timeline band above the workspace, drawn the way Project draws its
//! Timeline view.
//!
//! Only the tasks the planner put on it (Add to Timeline, `Task::on_timeline`,
//! MSPDI's `DisplayOnTimeline`) are drawn. A plan nobody has added anything
//! to shows the project bar with its dates and a hint saying how to add to it,
//! rather than every task of the plan crushed into one row.
//!
//! ```text
//!  TIMELINE . 3 TASKS   Mon 13/10/25                        Fri 02/08/30
//!  +-------------------------------------------------------------------+
//!  | Design review        :[== Build ======]        <> Go live          |  lanes, as
//!  | [== Design ==]       :     Long task name th...                    |  many as
//!  |                      :[=]                                          |  needed
//!  |  Oct  | Nov  | Dec  |:Jan  | Feb  | Mar  | Apr ...                 |  scale
//!  +-------------------------------------------------------------------+
//!                        ^ today            [ ] the Gantt's visible range
//! ```
//!
//! Bars are packed into lanes so none overlap, each with the room its label
//! takes: inside the bar when it fits, otherwise a callout on the line above
//! the bar, cut short with an ellipsis rather than run into its neighbour.
//! The band grows by a lane per lane up to [`LANES_SHOWN`] and scrolls after
//! that. Under the lanes is the project bar with a date scale whose step
//! (days, weeks, months, quarters, years) follows how much room a day has.
//!
//! The part of the plan the Gantt chart is showing is a highlighted window
//! that can be dragged, which scrolls the chart.
//!
//! The layout (label widths, lanes, ticks) only covers the flagged tasks and
//! is rebuilt only when what it was built from changes: a key over those tasks
//! and the strip's width decides, so a plan of a thousand and more tasks with
//! a dozen on the timeline costs a dozen tasks' layout, once.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use chrono::{Local, NaiveDate};
#[cfg(test)]
use chrono::{Datelike, Duration, NaiveDateTime};
use gpui::{
    App, BorderStyle, Bounds, Context, FontWeight, HitboxBehavior, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollDelta, ScrollEvent, SharedString,
    Subscription, TextRun, Window, canvas, div, prelude::*, px,
};

#[cfg(test)]
use aop_core::WorkCalendar;

use super::{Fingerprint, Painter, chart_font, f, paint_ops};
use crate::state::{AppState, Edit};
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::Shared;

// The layout itself (lanes, labels, the scale) is `aop_core::view::timeline`;
// what is here is the band that paints it and drags the chart's window.
use aop_core::view::timeline::*;


type Layout = TimelineLayout;

/// The tasks on the timeline, the days the strip covers.
fn entries_of(s: &AppState) -> (Vec<Entry>, NaiveDate, NaiveDate) {
    aop_core::view::timeline::entries_of(&s.project, s.show_critical)
}

fn key_of(entries: &[Entry], range: (NaiveDate, NaiveDate), s: &AppState, width: f64) -> u64 {
    aop_core::view::timeline::key_of(entries, range, &s.project, width)
}

fn build(
    s: &AppState,
    entries: Vec<Entry>,
    range: (NaiveDate, NaiveDate),
    key: u64,
    width: f64,
    measure: &mut dyn FnMut(&str) -> f64,
) -> Layout {
    aop_core::view::timeline::build(&s.project, entries, range, key, width, crate::state::date_pattern_in_use(), measure)
}

// ------------------------------------------------------------------ view

/// The Timeline band above the workspace.
pub struct TimelineBand {
    shared: Shared,
    layout: Option<Rc<Layout>>,
    stale: bool,
    fingerprint: Fingerprint,
    /// Where the Gantt chart's x zero is, the first day of its range.
    gantt_origin: NaiveDate,
    /// What each name measures, kept across rebuilds so a change to one task
    /// does not measure every other name again.
    widths: HashMap<String, f64>,
    /// How far the lanes are scrolled, when there are more than fit.
    scroll: Rc<Cell<f64>>,
    /// Where on the Gantt window it was picked up, while it is being dragged.
    drag: Rc<Cell<Option<f64>>>,
    _subscriptions: Vec<Subscription>,
}

impl TimelineBand {
    pub fn new(shared: &Shared, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&shared.state, |this: &mut Self, _, cx| {
                this.stale = true;
                cx.notify();
            }),
            // Scrolling the chart moves its window here; nothing else changes.
            cx.observe(&shared.chart_scroll.0, |_, _, cx| cx.notify()),
        ];
        Self {
            shared: shared.clone(),
            layout: None,
            stale: true,
            fingerprint: Fingerprint::default(),
            gantt_origin: NaiveDate::default(),
            widths: HashMap::new(),
            scroll: Rc::new(Cell::new(0.0)),
            drag: Rc::new(Cell::new(None)),
            _subscriptions: subscriptions,
        }
    }

    /// The layout for `width`, rebuilt only when what it shows has changed.
    fn layout(&mut self, width: f64, window: &mut Window, cx: &mut Context<Self>) -> Rc<Layout> {
        let state = self.shared.state.clone();
        let s = state.read(cx);
        if let Some(layout) = &self.layout
            && (layout.width - width).abs() < 0.5
            && (!self.stale || self.fingerprint.holds_during_drag(s))
        {
            return layout.clone();
        }
        self.stale = false;
        self.fingerprint = Fingerprint::of(s);
        self.gantt_origin = super::chart_range(&s.project).0;
        let (entries, first, last) = entries_of(s);
        let key = key_of(&entries, (first, last), s, width);
        if let Some(layout) = &self.layout
            && layout.key == key
        {
            return layout.clone();
        }

        let mut font = chart_font(cx);
        font.weight = FontWeight::SEMIBOLD;
        if self.widths.len() > 8192 {
            self.widths.clear();
        }
        let widths = &mut self.widths;
        let text_system = window.text_system().clone();
        let mut measure = |text: &str| -> f64 {
            if let Some(&w) = widths.get(text) {
                return w;
            }
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = text_system.shape_line(SharedString::from(text.to_string()), px(LABEL_SIZE), &[run], None);
            let w = f(line.width());
            widths.insert(text.to_string(), w);
            w
        };
        let layout = Rc::new(build(s, entries, (first, last), key, width, &mut measure));
        self.layout = Some(layout.clone());
        layout
    }
}

impl Render for TimelineBand {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let shell = div()
            .id("timeline-band")
            .role(gpui::Role::Group)
            .aria_label("Timeline")
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .overflow_hidden()
            .bg(c.surface)
            .border_b_1()
            .border_color(c.line)
            .px(px(10.0))
            .py(px(4.0));

        if self.shared.state.read(cx).project.tasks.is_empty() {
            return shell
                .child(caption_text("Timeline", &c))
                .child(
                    div()
                        .h(px(40.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.0))
                        .text_color(c.ink_faint)
                        .child("Add tasks to see them on the timeline"),
                )
                .into_any_element();
        }

        // The strip runs the width of the window inside the band's padding
        // and the window's border. The canvas scales to what it is given, so
        // this only has to be close: it decides which names fit.
        let width = (f(window.viewport_size().width) - 22.0).max(100.0);
        let layout = self.layout(width, window, cx);
        let format = self.shared.state.read(cx).project.timeline_format.clone();

        let (gantt, px_per_day) = {
            let pane = self.shared.chart_scroll.0.read(cx);
            ((pane.left, pane.width), super::px_per_day(self.shared.state.read(cx)))
        };
        let gantt_window = window_on_strip(&layout, self.gantt_origin, px_per_day, gantt);
        let origin = self.gantt_origin;

        let lanes_h = if layout.items.is_empty() {
            HINT_H
        } else {
            layout.lanes.min(LANES_SHOWN) as f64 * LANE_H + 2.0
        };
        let full = if layout.items.is_empty() { HINT_H } else { layout.lanes as f64 * LANE_H + 2.0 };
        let scroll = self.scroll.clone();
        scroll.set(scroll.get().clamp(0.0, (full - lanes_h).max(0.0)));

        let head = div()
            .flex()
            .items_center()
            .h(px(18.0))
            .flex_none()
            .w_full()
            .gap(px(10.0))
            .text_size(px(10.0))
            .child(
                div()
                    .text_size(px(9.0))
                    .text_color(c.ink_faint)
                    .child(layout.caption.to_uppercase()),
            )
            .when(format.show_start_finish, |head| head.child(div().text_color(c.ink_soft).child(layout.start.clone())))
            .child(div().flex_1())
            .child(
                div()
                    .id("timeline-format")
                    .px(px(4.0))
                    .rounded(px(3.0))
                    .cursor_pointer()
                    .text_size(px(9.0))
                    .text_color(c.ink_faint)
                    .hover(|d| d.bg(c.surface_2))
                    .on_click({
                        let state = self.shared.state.clone();
                        move |_, _, cx| state.edit(cx, |s| s.dialog = Some(crate::state::Dialog::TimelineFormat))
                    })
                    .child("FORMAT"),
            )
            .when(format.show_start_finish, |head| head.child(div().text_color(c.ink_soft).child(layout.finish.clone())));

        let strip = {
            let shared = self.shared.clone();
            let view = cx.entity().downgrade();
            let drag = self.drag.clone();
            let layout = layout.clone();
            let paint_format = format.clone();
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds, hitbox, window, cx| {
                    let scale = f(bounds.size.width) / layout.width.max(1.0);
                    let at_x = move |position: gpui::Point<Pixels>| (f(position.x) - f(bounds.origin.x)) / scale.max(1e-9);
                    paint_strip(bounds, &layout, &paint_format, gantt_window, (lanes_h, scroll.get()), window, cx);

                    // A press on a task selects it in the plan. Anywhere else
                    // it picks up the chart's window, and dragging that
                    // scrolls the chart; a press outside the window brings it
                    // there first.
                    let at_y = move |position: gpui::Point<Pixels>| f(position.y) - f(bounds.origin.y);
                    let (pick, picker, hit_layout) = (drag.clone(), shared.clone(), layout.clone());
                    let place = Rc::new({
                        let layout = layout.clone();
                        let moved = shared.clone();
                        move |left_x: f64, cx: &mut App| {
                            let left = chart_left_for(&layout, origin, px_per_day, left_x);
                            crate::panes::chart_scroll_to(&moved, left, cx);
                        }
                    });
                    let on_press = place.clone();
                    let pressed = hitbox.clone();
                    let lanes_scroll = scroll.get();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if !phase.bubble() || event.button != MouseButton::Left || !pressed.is_hovered(window) {
                            return;
                        }
                        let (x, y) = (at_x(event.position), at_y(event.position));
                        if y < lanes_h
                            && let Some(index) = item_at(&hit_layout, x, y + lanes_scroll)
                        {
                            pick.set(None);
                            picker.state.edit(cx, |s| s.select(index));
                            cx.stop_propagation();
                            return;
                        }
                        let Some((from, to)) = gantt_window else {
                            return;
                        };
                        let grab = if (from..=to).contains(&x) { x - from } else { (to - from) / 2.0 };
                        pick.set(Some(grab));
                        on_press(x - grab, cx);
                        cx.stop_propagation();
                    });
                    if gantt_window.is_some() {
                        let follow = drag.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if !phase.bubble() {
                                return;
                            }
                            let Some(grab) = follow.get() else {
                                return;
                            };
                            if event.pressed_button != Some(MouseButton::Left) {
                                follow.set(None);
                                return;
                            }
                            place(at_x(event.position) - grab, cx);
                        });
                        let release = drag.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
                            if phase.bubble() {
                                release.set(None);
                            }
                        });
                    }

                    if full <= lanes_h {
                        return;
                    }
                    let scroll = scroll.clone();
                    let view = view.clone();
                    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                        if !phase.bubble() || !hitbox.should_handle_scroll(window) {
                            return;
                        }
                        let dy = match event.delta {
                            ScrollDelta::Pixels(delta) => f(delta.y),
                            ScrollDelta::Lines(delta) => delta.y as f64 * LANE_H,
                        };
                        let next = (scroll.get() - dy).clamp(0.0, full - lanes_h);
                        if (next - scroll.get()).abs() >= 0.5 {
                            scroll.set(next);
                            let _ = view.update(cx, |_, cx| cx.notify());
                        }
                        cx.stop_propagation();
                    });
                },
            )
            .w_full()
            .h(px((lanes_h + SCALE_H) as f32))
            .flex_none()
        };

        shell.child(head).child(div().mt(px(2.0)).w_full().child(strip)).into_any_element()
    }
}

/// The word in the corner of the strip.
fn caption_text(caption: &str, c: &Colours) -> gpui::Div {
    div().text_size(px(9.0)).text_color(c.ink_faint).child(caption.to_uppercase())
}

/// The lanes, the scale, the chart's window and today.
fn paint_strip(
    bounds: Bounds<Pixels>,
    layout: &Layout,
    format: &TimelineFormat,
    gantt_window: Option<(f64, f64)>,
    (lanes_h, scroll): (f64, f64),
    window: &mut Window,
    cx: &mut App,
) {
    let c = *cx.colours();
    let palette = cx.theme().palette;
    let mut font = chart_font(cx);
    let mut bold = font.clone();
    bold.weight = FontWeight::SEMIBOLD;
    if format.text_bold {
        font.weight = FontWeight::SEMIBOLD;
    }
    // Text Styles: a size in points, as the other Text Styles take it.
    let label_size = if format.text_size_pt > 0.0 { (format.text_size_pt * 4.0 / 3.0).clamp(7.0, 14.0) } else { LABEL_SIZE };
    let bar_fill = (!format.bar_colour.trim().is_empty()).then(|| palette.resolve(&format.bar_colour)).flatten();
    let scale = f(bounds.size.width) / layout.width.max(1.0);
    let (ox, oy) = (f(bounds.origin.x), f(bounds.origin.y));
    let total_h = lanes_h + SCALE_H;
    let width = layout.width * scale;
    let whole = bounds;
    let lanes_clip = Bounds::new(bounds.origin, gpui::size(bounds.size.width, px(lanes_h as f32)));
    let scale_clip = Bounds::new(
        gpui::point(bounds.origin.x, bounds.origin.y + px(lanes_h as f32)),
        gpui::size(bounds.size.width, px(SCALE_H as f32)),
    );
    let window_span = gantt_window
        .map(|(from, to)| ((from * scale).max(0.0), (to * scale).min(width)))
        .filter(|(from, to)| to > from);

    // Under everything: the chart's window, so the bars read through it.
    let mut under = Painter::new(ox, oy);
    if let Some((from, to)) = window_span {
        under.rect(from, 0.0, to - from, total_h, tint(c.accent, 0.10));
    }
    paint_ops(under.ops, whole, window, cx);

    // The lanes.
    let mut p = Painter::new(ox, oy - scroll);
    if layout.items.is_empty() {
        p.text(HINT, (0.0, scroll, HINT_H), 11.0, c.ink_faint, &font, Some(width));
    }
    // Where one timeline bar ends and the next begins: a dashed rule and
    // the bar's number.
    for (n, (first_lane, _)) in layout.bars.iter().enumerate().skip(1) {
        let y = *first_lane as f64 * LANE_H;
        p.stroke(&[(0.0, y), (width, y)], 1.0, c.line, None);
        p.text(format!("Bar {}", n + 1), (2.0, y, 10.0), 8.0, c.ink_faint, &font, None);
    }
    for item in &layout.items {
        let top = item.lane as f64 * LANE_H;
        if top + LANE_H < scroll || top > scroll + lanes_h {
            continue;
        }
        let (left, right) = (item.left * scale, item.right * scale);
        let bar_top = top + BAR_TOP;
        if item.callout {
            // A bracket over the span: a line with a tick at each end.
            let y = bar_top + BAR_H / 2.0;
            let ink = if item.critical { c.bar_critical } else { bar_fill.unwrap_or(c.bar) };
            p.stroke(&[(left, bar_top), (left, y), (right.max(left + 1.0), y), (right.max(left + 1.0), bar_top)], 1.5, ink, None);
        } else if item.marker {
            let x = (left + right) / 2.0;
            let (mid, half) = (bar_top + BAR_H / 2.0, BAR_H / 2.0);
            p.polygon(&[(x, mid - half), (x + DIAMOND, mid), (x, mid + half), (x - DIAMOND, mid)], c.bar_summary);
        } else {
            let (fill, edge) = if item.critical {
                (c.bar_critical, c.bar_critical_edge)
            } else {
                (bar_fill.unwrap_or(c.bar), bar_fill.unwrap_or(c.bar_edge))
            };
            p.boxed((left, bar_top, right - left, BAR_H), 3.0, fill, 1.0, edge, BorderStyle::Solid);
        }
        match &item.label {
            Label::None => {}
            Label::Inside { text } => {
                p.text(text.clone(), (left + INSIDE_PAD, bar_top, BAR_H), label_size, c.on_bar, &bold, None);
            }
            Label::Callout { x, text, .. } => {
                let x = x * scale;
                p.text(text.clone(), (x, top, BAR_TOP - 1.0), label_size, c.ink, &font, None);
                // A short stem from the name down to the start of its bar,
                // when the name had to be pulled back from the strip's end.
                if (x - left).abs() > 1.0 {
                    let stem = if item.marker { (left + right) / 2.0 } else { left };
                    p.stroke(&[(stem, top + BAR_TOP - 3.0), (stem, bar_top)], 1.0, c.line, None);
                }
            }
        }
    }
    paint_ops(p.ops, lanes_clip, window, cx);

    // The project bar with the date scale on it.
    let mut s = Painter::new(ox, oy + lanes_h);
    s.boxed((0.0, 2.0, width, SCALE_H - 3.0), 3.0, c.surface_3, 1.0, c.line, BorderStyle::Solid);
    for ScaleTick { x, label } in layout.ticks.iter().filter(|_| format.show_timescale) {
        let x = x * scale;
        if x > 0.5 && x < width - 0.5 {
            s.stroke(&[(x, 2.0), (x, SCALE_H - 1.0)], 1.0, c.line, None);
        }
        s.text(label.clone(), (x + 3.0, 2.0, SCALE_H - 3.0), SCALE_SIZE, c.ink_soft, &font, None);
    }
    paint_ops(s.ops, scale_clip, window, cx);

    // Over everything: the window's edges and today.
    let mut over = Painter::new(ox, oy);
    if let Some((from, to)) = window_span {
        over.boxed((from, 0.0, to - from, total_h), 2.0, gpui::transparent_black(), 1.0, c.accent_line, BorderStyle::Solid);
    }
    let today = Local::now().naive_local();
    let today_x = (today.date() - layout.first_day).num_days() as f64 / layout.total_days * width;
    if format.show_today && (0.0..=width).contains(&today_x) {
        over.stroke(&[(today_x, 0.0), (today_x, total_h)], 1.5, c.today, None);
    }
    paint_ops(over.ops, whole, window, cx);
}

/// A colour at `alpha`.
fn tint(colour: Hsla, alpha: f32) -> Hsla {
    Hsla { a: alpha, ..colour }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Weekday;

    /// A measure that gives every character six pixels.
    fn mono(text: &str) -> f64 {
        text.chars().count() as f64 * 6.0
    }

    fn at(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    /// Whether two spans on one lane keep their distance.
    fn apart(a: (f64, f64), b: (f64, f64)) -> bool {
        a.1 + LANE_GAP <= b.0 || b.1 + LANE_GAP <= a.0
    }

    #[test]
    fn packed_lanes_never_overlap() {
        // A fixed pseudo random run of spans, wide and narrow, all over.
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 10_000) as f64 / 10.0
        };
        let spans: Vec<(f64, f64)> = (0..1500)
            .map(|_| {
                let left = next();
                (left, left + next() / 8.0 + 1.0)
            })
            .collect();
        let (lanes, used) = pack_lanes(&spans);
        assert_eq!(lanes.len(), spans.len());
        assert!(lanes.iter().all(|&lane| lane < used));
        for a in 0..spans.len() {
            for b in a + 1..spans.len() {
                if lanes[a] == lanes[b] {
                    assert!(apart(spans[a], spans[b]), "{:?} and {:?} share lane {}", spans[a], spans[b], lanes[a]);
                }
            }
        }
    }

    #[test]
    fn packing_uses_as_few_lanes_as_the_deepest_overlap() {
        // At 55 three spans are open at once; nowhere are there four.
        let spans = [(0.0, 60.0), (30.0, 100.0), (50.0, 70.0), (110.0, 200.0), (80.0, 105.0)];
        let (lanes, used) = pack_lanes(&spans);
        assert_eq!(used, 3, "{lanes:?}");
        // Back to back with room to spare share a lane.
        let (lanes, used) = pack_lanes(&[(0.0, 100.0), (100.0 + LANE_GAP, 160.0)]);
        assert_eq!((lanes, used), (vec![0, 0], 1));
        // Given out of order, the lanes still come back in the order given.
        let (lanes, _) = pack_lanes(&[(200.0, 300.0), (0.0, 250.0)]);
        assert_eq!(lanes, vec![1, 0]);
    }

    #[test]
    fn a_name_that_fits_its_bar_goes_inside_it() {
        let (label, span) = place_label("Build", (100.0, 200.0), false, 1000.0, &mut mono);
        assert_eq!(label, Label::Inside { text: "Build".into() });
        assert_eq!(span, (100.0, 200.0), "it takes no more room than the bar");
    }

    #[test]
    fn a_name_too_long_for_its_bar_is_a_callout_over_it() {
        let (label, span) = place_label("Design review", (100.0, 120.0), false, 1000.0, &mut mono);
        let Label::Callout { x, width, text } = label else { panic!("a callout, got {label:?}") };
        assert_eq!((x, text.as_str()), (100.0, "Design review"));
        assert_eq!(width, mono("Design review"));
        assert_eq!(span, (100.0, 100.0 + width), "the callout is what the task takes up");
    }

    #[test]
    fn a_milestone_is_always_named_by_a_callout() {
        let (label, _) = place_label("Go", (100.0 - DIAMOND, 100.0 + DIAMOND), true, 1000.0, &mut mono);
        assert!(matches!(label, Label::Callout { .. }), "{label:?}");
    }

    #[test]
    fn a_long_callout_is_cut_short_with_an_ellipsis() {
        let name = "A very long task name that goes on and on past any sensible width";
        let (label, span) = place_label(name, (0.0, 10.0), false, 1000.0, &mut mono);
        let Label::Callout { width, text, .. } = label else { panic!("a callout") };
        assert!(text.ends_with('\u{2026}'), "{text}");
        assert!(width <= CALLOUT_MAX && mono(&text) <= CALLOUT_MAX);
        assert!(span.1 - span.0 <= CALLOUT_MAX);
    }

    #[test]
    fn a_callout_at_the_end_of_the_strip_is_pulled_back_onto_it() {
        let (label, span) = place_label("Handover", (995.0, 999.0), false, 1000.0, &mut mono);
        let Label::Callout { x, width, .. } = label else { panic!("a callout") };
        assert!(x + width <= 1000.0, "{x} + {width}");
        assert!(span.1 <= 1000.0);
    }

    #[test]
    fn ellipsize_keeps_what_fits_and_cuts_what_does_not() {
        assert_eq!(ellipsize("Short", 100.0, &mut mono), "Short");
        let cut = ellipsize("Abcdefghij", 30.0, &mut mono);
        assert_eq!(cut, "Abcd\u{2026}");
        assert_eq!(ellipsize("Abcdefghij", 3.0, &mut mono), "", "nothing at all fits");
    }

    #[test]
    fn labelled_tasks_never_overprint_once_packed() {
        // Twelve tasks crowded into the first fifth of the strip.
        let names = ["Design", "Prototype build", "Review", "Go live", "Training", "Pilot", "Rollout one", "Rollout two",
            "Sign off", "Audit", "Closeout report", "Party"];
        let mut spans = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let left = i as f64 * 15.0;
            let (_, span) = place_label(name, (left, left + 25.0), i % 4 == 3, 1000.0, &mut mono);
            spans.push(span);
        }
        let (lanes, _) = pack_lanes(&spans);
        for a in 0..spans.len() {
            for b in a + 1..spans.len() {
                if lanes[a] == lanes[b] {
                    assert!(apart(spans[a], spans[b]), "{} and {} overprint", names[a], names[b]);
                }
            }
        }
    }

    #[test]
    fn the_scale_steps_up_as_a_day_gets_narrower() {
        assert_eq!(tick_step(80.0).unit, Unit::Day);
        assert_eq!(tick_step(10.0).unit, Unit::Week);
        assert_eq!(tick_step(2.5).unit, Unit::Month);
        assert_eq!(tick_step(0.7).unit, Unit::Quarter);
        assert_eq!(tick_step(0.2), Step { unit: Unit::Year, every: 1 });
        assert_eq!(tick_step(0.1), Step { unit: Unit::Year, every: 2 });
        assert_eq!(tick_step(0.02).every, 10);
    }

    #[test]
    fn ticks_are_never_closer_than_the_step_promises() {
        let (first, last) = (day(2025, 10, 13), day(2030, 8, 2));
        for px_per_day in [120.0, 30.0, 9.0, 3.0, 1.0, 0.5, 0.2, 0.05, 0.01] {
            let step = tick_step(px_per_day);
            let dates = ticks(first, last, step);
            assert!(!dates.is_empty() || step.unit == Unit::Year, "{step:?}");
            for pair in dates.windows(2) {
                let gap = (pair[1] - pair[0]).num_days() as f64 * px_per_day;
                assert!(gap >= MIN_TICK_PX, "{step:?} at {px_per_day}: {gap} between {pair:?}");
            }
            assert!(dates.iter().all(|d| (first..=last).contains(d)));
        }
    }

    #[test]
    fn ticks_fall_on_the_start_of_their_unit() {
        let (first, last) = (day(2025, 10, 13), day(2027, 3, 1));
        let weeks = ticks(first, last, Step { unit: Unit::Week, every: 1 });
        assert!(weeks.iter().all(|d| d.weekday() == Weekday::Mon));
        let months = ticks(first, last, Step { unit: Unit::Month, every: 1 });
        assert_eq!(months.first(), Some(&day(2025, 11, 1)));
        assert!(months.iter().all(|d| d.day() == 1));
        let quarters = ticks(first, last, Step { unit: Unit::Quarter, every: 1 });
        assert_eq!(quarters, vec![day(2026, 1, 1), day(2026, 4, 1), day(2026, 7, 1), day(2026, 10, 1), day(2027, 1, 1)]);
        let years = ticks(day(2025, 10, 13), day(2036, 1, 1), Step { unit: Unit::Year, every: 5 });
        assert_eq!(years, vec![day(2030, 1, 1), day(2035, 1, 1)]);
        assert_eq!(tick_label(day(2026, 4, 1), Unit::Quarter), "Q2 2026");
    }

    #[test]
    fn only_the_tasks_added_to_the_timeline_are_laid_out() {
        let mut state = AppState::new();
        for name in ["One", "Two", "Three"] {
            state.append_task(name);
        }
        state.reschedule();
        let (entries, ..) = entries_of(&state);
        assert!(entries.is_empty(), "nothing is on the timeline until it is added");
        state.project.tasks[1].on_timeline = true;
        let (entries, first, last) = entries_of(&state);
        let key = key_of(&entries, (first, last), &state, 800.0);
        let layout = build(&state, entries, (first, last), key, 800.0, &mut mono);
        assert_eq!(layout.items.iter().map(|i| i.index).collect::<Vec<_>>(), vec![1]);
        assert_eq!(layout.lanes, 1);
        assert_eq!(layout.caption, "Timeline \u{2022} 1 task");
    }

    #[test]
    fn the_charts_window_goes_where_it_was_dragged() {
        let state = AppState::new();
        let (entries, first, last) = entries_of(&state);
        let layout = build(&state, entries, (first, last), 0, 1000.0, &mut mono);
        let origin = first - Duration::days(3);
        let left = chart_left_for(&layout, origin, 20.0, 250.0);
        let (from, _) = window_on_strip(&layout, origin, 20.0, (left, 400.0)).unwrap();
        assert!((from - 250.0).abs() < 1e-6, "{from}");
    }

    #[test]
    fn the_timeline_leaves_no_gap_between_back_to_back_tasks() {
        let calendar = WorkCalendar::standard();
        let first_day = day(2026, 8, 17);
        let ends = timeline_fraction(&calendar, first_day, 19.0, at(2026, 9, 2, 17));
        let starts = timeline_fraction(&calendar, first_day, 19.0, at(2026, 9, 3, 8));
        assert_eq!(ends, starts, "the overnight break must not show as a gap");
    }

    #[test]
    fn the_timeline_still_shows_a_weekend() {
        let calendar = WorkCalendar::standard();
        let first_day = day(2026, 8, 17);
        let one = 1.0 / 19.0;
        let friday = timeline_fraction(&calendar, first_day, 19.0, at(2026, 8, 21, 17));
        let monday = timeline_fraction(&calendar, first_day, 19.0, at(2026, 8, 24, 8));
        assert!((monday - friday - 2.0 * one).abs() < 1e-6);
    }
}

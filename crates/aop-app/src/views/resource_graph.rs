//! The Resource Graph view: one resource's load against its availability over
//! time, period by period on the chart's timescale.
//!
//! Owned by the interactive views work (Package 4 in `docs/MSP-PARITY.md`).
//! Like Project's, it graphs one resource at a time (the one selected on the
//! Resource Sheet, or stepped to with the arrows) and offers the same
//! measures: Peak Units, Work, Cumulative Work, Overallocation, Percent
//! Allocation, Remaining Availability, Cost, Cumulative Cost, Work
//! Availability and Unit Availability. Where the load passes what the
//! resource offers, the part above the line is drawn in the danger colour.
//!
//! Every figure comes from `usage::Phasing`, the same layout the usage views
//! read, so a column here and a cell there agree.

use std::rc::Rc;

use gpui::{
    Bounds, Context, Hsla, ScrollHandle, Subscription, Window, canvas, div, point, prelude::*, px, size,
};

use aop_core::Project;

use crate::controls::{Button, Choice, Select};
use crate::state::{Edit, Zoom};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

// The figures are `aop_core::view::graph`; what is here draws them.
use aop_core::view::graph::{Graph, GraphMeasure as Measure, measure_series, nice_top, reading};
#[cfg(test)]
use aop_core::view::graph::{Columns, Unit, peak_by_column};

fn build_graph(project: &Project, index: usize, zoom: Zoom, basis: aop_core::availability::LevelBasis) -> Option<Graph> {
    aop_core::view::graph::build_graph(project, index, crate::usage::period_for(zoom), basis)
}


const PLOT_TOP: f32 = 14.0;
const PLOT_BOTTOM: f32 = 26.0;
const AXIS_W: f32 = 58.0;

pub struct ResourceGraphView {
    shared: Shared,
    stale: bool,
    graph: Option<Rc<Graph>>,
    /// The resource graphed when none is selected on the sheet.
    resource: usize,
    measure: Measure,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl ResourceGraphView {
    pub fn new(shared: &Shared, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&shared.state, |this, _, cx| {
            this.stale = true;
            cx.notify();
        })];
        Self {
            shared: shared.clone(),
            stale: true,
            graph: None,
            resource: 0,
            measure: Measure::PeakUnits,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.stale && self.graph.is_some() {
            return;
        }
        self.stale = false;
        let s = self.shared.state.read(cx);
        let index = s.selected_resource.unwrap_or(self.resource).min(s.project.resources.len().saturating_sub(1));
        self.resource = index;
        self.graph = build_graph(&s.project, index, s.zoom, s.leveling.basis).map(Rc::new);
    }

    /// Step to the resource before or after, selecting it so the sheet and
    /// the graph agree on whose load is shown.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.shared.state.read(cx).project.resources.len();
        if count == 0 {
            return;
        }
        let next = if forward { (self.resource + 1) % count } else { (self.resource + count - 1) % count };
        self.resource = next;
        self.shared.state.edit(cx, |s| s.selected_resource = Some(next));
    }
}

impl Render for ResourceGraphView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let c = *cx.colours();
        let Some(graph) = self.graph.clone() else {
            return crate::views::empty_state("No resources yet.\nAdd them on the Resource Sheet to graph their load.", c)
                .bg(c.surface)
                .into_any_element();
        };
        let measure = self.measure;
        let (values, limit, unit) = measure_series(&graph.columns, measure);
        let top = nice_top(
            values.iter().chain(limit.iter().flatten()).copied().fold(0.0, f64::max),
        );
        let host = cx.entity().downgrade();
        let choices = Measure::ALL.iter().map(|m| Choice::plain(m.label())).collect();
        let picker = {
            let host = host.clone();
            Select::new("graph-measure", measure.label(), choices).width(180.0).on_change(move |value, _, cx| {
                let picked = Measure::ALL.iter().copied().find(|m| m.label() == value);
                let _ = host.update(cx, |this, cx| {
                    if let Some(picked) = picked {
                        this.measure = picked;
                        cx.notify();
                    }
                });
            })
        };
        let step = |id: &'static str, label: &'static str, forward: bool| {
            let host = host.clone();
            Button::new(id, label).on_click(move |_, _, cx| {
                let _ = host.update(cx, |this, cx| this.step(forward, cx));
            })
        };
        let over_total = limit
            .as_ref()
            .map(|limit| values.iter().zip(limit).filter(|(v, l)| **v > **l + 1e-6).count())
            .unwrap_or(0);
        let side = div()
            .w(px(220.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(12.0))
            .border_r_1()
            .border_color(c.line)
            .text_size(px(12.0))
            .text_color(c.ink)
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_size(px(14.0)).child(graph.name.clone()))
            .child(div().text_color(c.ink_faint).child(format!("Resource {} of {}", graph.index + 1, graph.count)))
            .child(div().flex().gap(px(6.0)).child(step("graph-prev", "Previous", false)).child(step("graph-next", "Next", true)))
            .child(picker)
            .child(
                div()
                    .text_color(c.ink_soft)
                    .text_size(px(11.0))
                    .child(match &limit {
                        Some(_) if over_total > 0 => format!("Over its availability in {over_total} period(s), drawn in red."),
                        Some(_) => "Within its availability throughout.".to_string(),
                        None => String::new(),
                    }),
            );

        let column_w = graph.column_w;
        let count = values.len();
        let width = (count as f32 * column_w).max(200.0);
        let series = Rc::new((values, limit));
        let currency = graph.currency.clone();
        let labels = graph.clone();
        let scroll = self.scroll.clone();
        let bar = c.bar;
        let danger = c.danger;
        let line = c.ink;
        let grid = c.grid_line;
        let ink = c.ink_faint;
        let plot = canvas(
            |_, _, _| {},
            move |bounds: Bounds<gpui::Pixels>, _, window, cx| {
                let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                let h = f32::from(bounds.size.height) - PLOT_TOP - PLOT_BOTTOM;
                if h <= 0.0 {
                    return;
                }
                let y_of = |value: f64| oy + PLOT_TOP + h - (value / top) as f32 * h;
                // Only the columns in sight are drawn.
                let scrolled = -f32::from(scroll.offset().x);
                let seen = f32::from(scroll.bounds().size.width).max(800.0);
                let first = (scrolled / column_w).floor().max(0.0) as usize;
                let last = (((scrolled + seen) / column_w).ceil() as usize + 1).min(count);
                for step in 0..=4 {
                    let y = y_of(top * step as f64 / 4.0);
                    crate::views::hline(ox, ox + width, y, 0.5, grid, window);
                }
                let (values, limit) = &*series;
                for i in first..last {
                    let x = ox + i as f32 * column_w + 4.0;
                    let w = column_w - 8.0;
                    let value = values[i];
                    let cap = limit.as_ref().map(|l| l[i]);
                    let within = cap.map_or(value, |cap| value.min(cap));
                    let paint = |from: f64, to: f64, colour: Hsla, window: &mut Window| {
                        if to > from {
                            let (y1, y2) = (y_of(to), y_of(from));
                            window.paint_quad(gpui::fill(Bounds { origin: point(px(x), px(y1)), size: size(px(w), px(y2 - y1)) }, colour));
                        }
                    };
                    paint(0.0, within, bar, window);
                    if let Some(cap) = cap {
                        paint(cap, value, danger, window);
                        crate::views::hline(x - 4.0, x + w + 4.0, y_of(cap), 1.5, line, window);
                    }
                    if let Some(label) = labels.labels.get(i) {
                        crate::views::paint_label(label.clone(), (x + w / 2.0, oy + PLOT_TOP + h + 16.0), 10.0, ink, 0.5, window, cx);
                    }
                }
            },
        )
        .w(px(width))
        .h_full();
        let axis_ink = c.ink_faint;
        let axis = canvas(
            |_, _, _| {},
            move |bounds: Bounds<gpui::Pixels>, _, window, cx| {
                let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                let h = f32::from(bounds.size.height) - PLOT_TOP - PLOT_BOTTOM;
                for step in 0..=4 {
                    let value = top * step as f64 / 4.0;
                    let y = oy + PLOT_TOP + h - (step as f32 / 4.0) * h + 4.0;
                    crate::views::paint_label(reading(value, unit, &currency), (ox + AXIS_W - 6.0, y), 10.0, axis_ink, 1.0, window, cx);
                }
            },
        )
        .w(px(AXIS_W))
        .flex_none()
        .h_full();
        div()
            .size_full()
            .flex()
            .bg(c.surface)
            .child(side)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(12.0))
                            .py(px(6.0))
                            .text_size(px(12.0))
                            .text_color(c.ink_soft)
                            .child(format!("{}: {}", measure.label(), graph.name)),
                    )
                    .child(
                        div().flex_1().min_h_0().flex().child(axis).child(
                            div()
                                .id("graph-scroll")
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .overflow_x_scroll()
                                .track_scroll(&self.scroll)
                                .child(plot),
                        ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns() -> Columns {
        Columns {
            work: vec![600.0, 2400.0, 3000.0],
            capacity: vec![2400.0, 2400.0, 2400.0],
            cost: vec![10.0, 40.0, 50.0],
            peak: vec![0.5, 1.0, 1.5],
            available_units: vec![1.0, 1.0, 1.0],
        }
    }

    #[test]
    fn peak_units_are_judged_against_the_units_available() {
        let (values, limit, unit) = measure_series(&columns(), Measure::PeakUnits);
        assert_eq!(values, vec![0.5, 1.0, 1.5]);
        assert_eq!(limit, Some(vec![1.0, 1.0, 1.0]));
        assert_eq!(unit, Unit::Units);
    }

    #[test]
    fn percent_allocation_is_work_over_what_the_resource_offers() {
        let (values, limit, _) = measure_series(&columns(), Measure::PercentAllocation);
        assert_eq!(values, vec![25.0, 100.0, 125.0]);
        assert_eq!(limit, Some(vec![100.0; 3]));
    }

    #[test]
    fn cumulative_measures_run_on_and_the_rest_split_on_capacity() {
        assert_eq!(measure_series(&columns(), Measure::CumulativeCost).0, vec![10.0, 50.0, 100.0]);
        assert_eq!(measure_series(&columns(), Measure::Overallocation).0, vec![0.0, 0.0, 600.0]);
        assert_eq!(measure_series(&columns(), Measure::RemainingAvailability).0, vec![1800.0, 0.0, 0.0]);
    }

    #[test]
    fn peak_units_take_the_busiest_day_of_each_column() {
        // Two columns of two days each: 4h and 8h of an 8h day, then 12h and
        // nothing on a day with no working time.
        let peak = peak_by_column(&[240.0, 480.0, 720.0, 0.0], &[480, 480, 480, 0], &[Some(0), Some(0), Some(1), Some(1)], 2);
        assert_eq!(peak, vec![1.0, 1.5]);
    }

    #[test]
    fn the_scale_tops_out_at_a_round_number() {
        assert_eq!(nice_top(1.5), 2.0);
        assert_eq!(nice_top(2100.0), 2500.0);
        assert_eq!(nice_top(0.0), 1.0);
    }
}

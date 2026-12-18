//! The Report tab's dashboards, as Microsoft Project 2013 and later lay them
//! out: Cost Overview, Project Overview, Upcoming Tasks and Work Overview
//! under Dashboards; Overallocated Resources and Resource Overview under
//! Resources; Cash Flow, Cost Overruns, the Earned Value Report, Resource Cost
//! and Task Cost Overview under Costs; Critical Tasks, Late Tasks, the
//! Milestone Report and Slipping Tasks under In Progress. The reports the
//! planner designed under New Report are drawn here too, under Custom.
//!
//! Every figure comes from one `aop_core::reports::ReportBasis`, which lays a
//! plan out in one pass. On a large plan that pass is long enough to stall
//! the window, so it runs on a worker against a copy of the plan and the page
//! shows what it last had until the answer lands. A result for a plan that has
//! changed since it was asked for is dropped rather than shown.

use std::rc::Rc;

use chrono::NaiveDateTime;
use gpui::{
    AnyElement, App, Context, Entity, Hsla, ScrollHandle, Stateful, Subscription, Window, div,
    prelude::*, px, relative,
};

use aop_core::earned_value::{EarnedValue, NO_BASELINE_MESSAGE, Period};
use aop_core::reports::{
    ACTUAL_COST, BuiltElement, CPI, COST_VARIANCE, CashFlow, ChartType, CostOverruns, CumulativeChart, EARNED_VALUE,
    OverallocatedResources, PLANNED_VALUE,
    ReportValue, ResourceLine, SCHEDULE_VARIANCE, SPI,
    SlippingLine, TaskLine, TopLevelLine,
};
use aop_core::format_duration;

use crate::charts::{BarRow, Line, bar_chart, column_chart, line_chart, pie_chart};
use crate::controls::{Choice, MenuOption, Select};
use crate::state::{AppState, Dialog, Edit, ViewKind, Zoom, format_date};
use crate::theme::{ActiveTheme, Colours};
use crate::views::{
    Col, chart_box, chart_note, col, empty_state, figures, legend, legend_entry, narrow, num,
    rep_cell, rep_table, report_head, report_pane, section,
};
use crate::workspace::Shared;

pub use aop_core::view::report::ReportKind;
use aop_core::view::report::{
    Built, Data, build, tick_days, tick_for, tick_hours, tick_money, tick_percent, tick_ratio,
};
pub(crate) use aop_core::view::report::{money, work};

impl AppState {
    /// Show one of the reports.
    pub fn show_report(&mut self, kind: ReportKind) {
        self.report_page = kind;
        self.view = ViewKind::Report;
        let name = match kind {
            ReportKind::Designed(index) => self
                .project
                .report_designs
                .designs
                .get(usize::from(index))
                .map_or_else(|| kind.label().to_string(), |d| d.name.clone()),
            other => other.label().to_string(),
        };
        self.status = format!("Report: {name}");
    }
}

/// The rows of the Report tab's Custom menu: every report designed in this
/// plan, then New Report.
pub fn custom_menu(state: &AppState) -> Vec<MenuOption> {
    let mut rows: Vec<MenuOption> = state
        .project
        .report_designs
        .designs
        .iter()
        .enumerate()
        .filter_map(|(index, design)| {
            let index = u16::try_from(index).ok()?;
            Some(MenuOption::new("report-custom", &design.name, &ReportKind::Designed(index).value()))
        })
        .collect();
    if !rows.is_empty() {
        rows.push(MenuOption::separator());
    }
    rows.push(MenuOption::new("report-custom", "New Report...", "new"));
    rows
}

/// Act on a row of the Custom menu.
pub fn pick_custom(state: &Entity<AppState>, value: &str, cx: &mut App) {
    match ReportKind::from_key(value) {
        Some(kind) => state.edit(cx, |s| s.show_report(kind)),
        None => state.edit(cx, |s| s.dialog = Some(Dialog::NewReport)),
    }
}

/// The timescale the charts are bucketed by: the chart's own zoom, so a
/// report reads at the grain the planner is already looking at.
pub fn period_for(zoom: Zoom) -> Period {
    match zoom {
        Zoom::Hours | Zoom::Days => Period::Day,
        Zoom::Weeks | Zoom::ThirdsOfMonths => Period::Week,
        Zoom::Months => Period::Month,
        Zoom::Quarters | Zoom::HalfYears | Zoom::Years => Period::Quarter,
    }
}

// ------------------------------------------------------------ the page

/// The Report view: the chosen report, built off the interface thread.
pub struct ReportView {
    shared: Shared,
    scroll: ScrollHandle,
    built: Option<Rc<Built>>,
    /// Bumped for every build asked for; an answer carrying an older number
    /// is for a plan that has changed since, and is dropped.
    asked: u64,
    building: bool,
    stale: bool,
    _subscriptions: Vec<Subscription>,
}

impl ReportView {
    pub fn new(shared: &Shared, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&shared.state, |this, _, cx| {
            this.stale = true;
            cx.notify();
        })];
        Self {
            shared: shared.clone(),
            scroll: ScrollHandle::new(),
            built: None,
            asked: 0,
            building: false,
            stale: true,
            _subscriptions: subscriptions,
        }
    }

    /// Ask for the report again when the plan, the report or the timescale
    /// has changed since the last one was asked for.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let (kind, period) = {
            let s = self.shared.state.read(cx);
            (s.report_page, period_for(s.zoom))
        };
        let same = self.built.as_ref().is_some_and(|b| b.kind == kind && b.period == period);
        if !self.stale && (same || self.building) {
            return;
        }
        self.stale = false;
        self.asked += 1;
        self.building = true;
        let asked = self.asked;
        let project = self.shared.state.read(cx).project.clone();
        let page = cx.entity().downgrade();
        crate::cloud::off_thread(
            cx,
            move || build(&project, kind, period),
            move |built, cx| {
                let _ = page.update(cx, |this, cx| {
                    if this.asked != asked {
                        return;
                    }
                    this.building = false;
                    if let Some(built) = built {
                        if this.built.as_ref().is_none_or(|b| b.kind != built.kind) {
                            this.scroll = ScrollHandle::new();
                        }
                        this.built = Some(Rc::new(built));
                    }
                    cx.notify();
                });
            },
        );
    }
}

impl Render for ReportView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.rebuild(cx);
        let c = *cx.colours();
        let state = self.shared.state.clone();
        // The designed reports and New Report come from the Custom menu's own
        // rows, so the picker and the menu list the same things.
        let (kind, empty, custom) = {
            let s = state.read(cx);
            (s.report_page, s.project.tasks.is_empty(), custom_menu(s))
        };
        if empty {
            return empty_state("Nothing to report yet.\nAdd tasks first.", c).bg(c.bg).into_any_element();
        }
        let mut options: Vec<Choice> =
            ReportKind::ALL.iter().map(|k| Choice::new(k.value(), format!("{}: {}", k.menu(), k.label()))).collect();
        options.extend(
            custom
                .into_iter()
                .filter(|row| row.value != "-")
                .map(|row| Choice::new(row.value, format!("Custom: {}", row.label))),
        );
        let picker = Select::new("report-page", kind.value(), options)
            .width(300.0)
            .on_change(move |value, _, cx| pick_custom(&state, value, cx));
        let strip = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_size(px(11.0))
            .text_color(c.ink_soft)
            .child(picker)
            .when(self.building, |d| d.child("Updating..."));

        let mut children = vec![strip.into_any_element()];
        match self.built.clone() {
            Some(built) if built.kind == kind => children.extend(page(&built, &self.scroll, c)),
            _ => children.push(chart_note("Working out the report...", c).into_any_element()),
        }
        report_pane(&self.scroll, children, c)
    }
}

// ------------------------------------------------------------ formatting

/// A designed report's cell as Project writes it.
fn value_text(value: &ReportValue, currency: &str) -> String {
    aop_core::view::report::value_text(value, currency, crate::state::date_pattern_in_use())
}

/// Colours for series and slices in turn, all from the theme so a chart
/// reads in light and dark alike.
fn palette(c: Colours) -> Vec<Hsla> {
    aop_core::view::report::SERIES.iter().map(|token| crate::paint::token(&c, *token)).collect()
}

// ------------------------------------------------------------ tables

const TASK_COLUMNS: [Col; 6] = [
    col("Name"),
    narrow("Start", 120.0),
    narrow("Finish", 120.0),
    narrow("Duration", 90.0),
    narrow("% Complete", 90.0),
    col("Resource Names"),
];
const CRITICAL_COLUMNS: [Col; 6] = [
    col("Name"),
    narrow("Start", 120.0),
    narrow("Finish", 120.0),
    narrow("Baseline Finish", 120.0),
    narrow("Total Slack", 90.0),
    col("Resource Names"),
];
const MILESTONE_COLUMNS: [Col; 3] = [col("Name"), narrow("Finish", 140.0), narrow("Baseline Finish", 140.0)];
const COST_COLUMNS: [Col; 6] = [
    col("Name"),
    num("Actual Cost"),
    num("Remaining Cost"),
    num("Baseline Cost"),
    num("Cost"),
    num("Cost Variance"),
];
const WORK_COLUMNS: [Col; 5] =
    [col("Name"), num("Actual Work"), num("Remaining Work"), num("Baseline Work"), num("Work")];
const RESOURCE_COLUMNS: [Col; 6] =
    [col("Name"), num("Work"), num("Actual Work"), num("Remaining Work"), narrow("Start", 120.0), narrow("Finish", 120.0)];
const RESOURCE_COST_COLUMNS: [Col; 5] =
    [col("Name"), narrow("Type", 90.0), num("Actual Cost"), num("Remaining Cost"), num("Cost")];
const OVERRUN_COLUMNS: [Col; 6] = [
    col("Name"),
    num("Cost Variance"),
    num("Cost"),
    num("Baseline Cost"),
    num("Actual Cost"),
    num("Remaining Cost"),
];
const SLIPPING_COLUMNS: [Col; 7] = [
    col("Name"),
    narrow("Start", 120.0),
    narrow("Finish", 120.0),
    narrow("Baseline Start", 120.0),
    narrow("Baseline Finish", 120.0),
    narrow("Finish Variance", 110.0),
    narrow("% Complete", 90.0),
];
const OVERALLOCATED_COLUMNS: [Col; 6] = [
    col("Name"),
    num("Overallocation"),
    num("Work"),
    num("Remaining Work"),
    narrow("First Overallocated", 140.0),
    narrow("Days Overallocated", 130.0),
];
const CASH_FLOW_COLUMNS: [Col; 4] =
    [narrow("Period", 140.0), num("Cost"), num("Cumulative Cost"), num("Cumulative Baseline Cost")];

/// The height of a designed table's rows and head, the same as the built-in
/// tables'.
const DESIGN_ROW_H: f32 = 28.0;
const DESIGN_HEAD_H: f32 = 26.0;

/// A designed report's table. Its columns are the planner's, so they are not
/// known until the report is, and the built-in tables' `rep_table` takes only
/// a fixed list; this draws the same table over a list made at run time, and
/// culls its rows against the page's scroll the same way, since a designed
/// table can list every task of a large plan.
fn design_table(
    columns: &[(&'static str, Col)],
    count: usize,
    page: &ScrollHandle,
    index_on_page: usize,
    c: Colours,
    mut row: impl FnMut(usize) -> Stateful<gpui::Div>,
) -> gpui::Div {
    let viewport = page.bounds();
    let height = if f32::from(viewport.size.height) > 0.0 {
        f32::from(viewport.size.height)
    } else {
        crate::viewport::ASSUMED_HEIGHT as f32
    };
    let window_top = f32::from(viewport.origin.y) - f32::from(page.offset().y);
    let scrolled_into = page
        .bounds_for_item(index_on_page)
        .map(|table| window_top - f32::from(table.origin.y) - DESIGN_HEAD_H)
        .unwrap_or(0.0)
        .max(0.0);
    const OVERSCAN: usize = 8;
    let first = ((scrolled_into / DESIGN_ROW_H) as usize).saturating_sub(OVERSCAN).min(count);
    let end = (first + (height / DESIGN_ROW_H).ceil() as usize + 2 * OVERSCAN).min(count);
    let head = div()
        .flex()
        .items_center()
        .h(px(DESIGN_HEAD_H))
        .border_b_1()
        .border_color(c.line)
        .text_size(px(9.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c.ink_faint)
        .children(columns.iter().map(|(title, column)| rep_cell(*column, c).child(title.to_uppercase())));
    div()
        .w_full()
        .flex()
        .flex_col()
        .text_size(px(11.5))
        .text_color(c.ink)
        .child(head)
        .child(div().h(px(first as f32 * DESIGN_ROW_H)))
        .children((first..end).map(|i| {
            row(i)
                .flex()
                .items_center()
                .h(px(DESIGN_ROW_H))
                .border_b_1()
                .border_color(c.line_soft)
                .hover(move |st| st.bg(c.hover))
        }))
        .child(div().h(px((count - end) as f32 * DESIGN_ROW_H)))
}

/// A heading the planner wrote, styled as `section` styles the built-in
/// ones.
fn own_section(title: &str, c: Colours) -> gpui::Div {
    div()
        .text_size(px(13.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c.ink)
        .mb(px(8.0))
        .pb(px(6.0))
        .border_b_1()
        .border_color(c.line)
        .child(title.to_string())
}

/// Collects a page's children and knows where each table sits on it, which
/// the culled tables need to read their own scroll position.
struct Page<'a> {
    children: Vec<AnyElement>,
    scroll: &'a ScrollHandle,
    c: Colours,
}

impl Page<'_> {
    fn push(&mut self, element: impl IntoElement) {
        self.children.push(element.into_any_element());
    }

    fn tasks(&mut self, title: &'static str, lines: &[TaskLine], critical: bool, none: &'static str) {
        let c = self.c;
        self.push(section(title, c));
        if lines.is_empty() {
            self.push(chart_note(none, c));
            return;
        }
        let at = self.children.len();
        let columns: &'static [Col] = if critical { &CRITICAL_COLUMNS } else { &TASK_COLUMNS };
        let table = rep_table(columns, lines.len(), self.scroll, at, c, |i| {
            let line = &lines[i];
            let cells: [String; 6] = if critical {
                [
                    line.name.clone(),
                    format_date(line.start),
                    format_date(line.finish),
                    line.baseline_finish.map(format_date).unwrap_or_else(|| "NA".into()),
                    format_duration(line.total_slack_minutes),
                    line.resource_names.clone(),
                ]
            } else {
                [
                    line.name.clone(),
                    format_date(line.start),
                    format_date(line.finish),
                    format_duration(line.duration_minutes),
                    format!("{}%", line.percent_complete),
                    line.resource_names.clone(),
                ]
            };
            div()
                .id(("rep-task", i))
                .children(columns.iter().zip(cells).map(|(column, text)| rep_cell(*column, c).child(text)))
        });
        self.push(table);
    }

    fn milestones(&mut self, title: &'static str, lines: &[TaskLine], none: &'static str) {
        let c = self.c;
        self.push(section(title, c));
        if lines.is_empty() {
            self.push(chart_note(none, c));
            return;
        }
        let at = self.children.len();
        let table = rep_table(&MILESTONE_COLUMNS, lines.len(), self.scroll, at, c, |i| {
            let line = &lines[i];
            div()
                .id(("rep-ms", i))
                .child(rep_cell(MILESTONE_COLUMNS[0], c).child(line.name.clone()))
                .child(rep_cell(MILESTONE_COLUMNS[1], c).child(format_date(line.finish)))
                .child(
                    rep_cell(MILESTONE_COLUMNS[2], c)
                        .child(line.baseline_finish.map(format_date).unwrap_or_else(|| "NA".into())),
                )
        });
        self.push(table);
    }

    fn cost_table(&mut self, title: &'static str, lines: &[TopLevelLine], currency: &str) {
        let c = self.c;
        self.push(section(title, c));
        let at = self.children.len();
        let table = rep_table(&COST_COLUMNS, lines.len(), self.scroll, at, c, |i| {
            let line = &lines[i];
            let f = &line.figures;
            let cells = [
                line.name.clone(),
                money(currency, f.actual_cost),
                money(currency, f.remaining_cost),
                money(currency, f.baseline_cost),
                money(currency, f.cost),
                money(currency, f.cost_variance()),
            ];
            div().id(("rep-cost", i)).children(COST_COLUMNS.iter().zip(cells).map(|(column, text)| rep_cell(*column, c).child(text)))
        });
        self.push(table);
    }

    fn work_table(&mut self, title: &'static str, lines: &[TopLevelLine]) {
        let c = self.c;
        self.push(section(title, c));
        let at = self.children.len();
        let table = rep_table(&WORK_COLUMNS, lines.len(), self.scroll, at, c, |i| {
            let line = &lines[i];
            let f = &line.figures;
            let cells = [
                line.name.clone(),
                work(f.actual_work_minutes),
                work(f.remaining_work_minutes),
                work(f.baseline_work_minutes),
                work(f.work_minutes),
            ];
            div().id(("rep-work", i)).children(WORK_COLUMNS.iter().zip(cells).map(|(column, text)| rep_cell(*column, c).child(text)))
        });
        self.push(table);
    }

    fn resource_table(&mut self, title: &'static str, lines: &[ResourceLine]) {
        let c = self.c;
        self.push(section(title, c));
        if lines.is_empty() {
            self.push(chart_note("No work resources on this plan.", c));
            return;
        }
        let at = self.children.len();
        let table = rep_table(&RESOURCE_COLUMNS, lines.len(), self.scroll, at, c, |i| {
            let line = &lines[i];
            let cells = [
                line.name.clone(),
                work(line.work),
                work(line.actual_work),
                work(line.remaining_work),
                line.start.map(format_date).unwrap_or_default(),
                line.finish.map(format_date).unwrap_or_default(),
            ];
            div().id(("rep-res", i)).children(RESOURCE_COLUMNS.iter().zip(cells).map(|(column, text)| rep_cell(*column, c).child(text)))
        });
        self.push(table);
    }

    fn resource_cost_table(&mut self, title: &'static str, lines: &[ResourceLine], currency: &str) {
        let c = self.c;
        self.push(section(title, c));
        if lines.is_empty() {
            self.push(chart_note("No resource on this plan costs anything yet.", c));
            return;
        }
        let at = self.children.len();
        let table = rep_table(&RESOURCE_COST_COLUMNS, lines.len(), self.scroll, at, c, |i| {
            let line = &lines[i];
            let cells = [
                line.name.clone(),
                line.kind.label().to_string(),
                money(currency, line.actual_cost),
                money(currency, line.remaining_cost),
                money(currency, line.cost),
            ];
            div()
                .id(("rep-rcost", i))
                .children(RESOURCE_COST_COLUMNS.iter().zip(cells).map(|(column, text)| rep_cell(*column, c).child(text)))
        });
        self.push(table);
    }

    /// A cumulative chart with a key, or a note when there is nothing on it.
    fn cumulative(&mut self, title: &'static str, chart: &CumulativeChart, styles: &[(&'static str, gpui::Hsla, bool)], tick: fn(f64) -> String, as_of: NaiveDateTime) {
        let c = self.c;
        self.push(section(title, c));
        if chart.periods.len() < 2 {
            self.push(chart_note("The plan spans a single period at this timescale, so there is no line to draw. Zoom the timescale in to see one.", c));
            return;
        }
        let lines = styles
            .iter()
            .filter_map(|(name, colour, dashed)| {
                chart.series(name).map(|series| Line { values: series.values.clone(), colour: *colour, width: if *dashed { 1.5 } else { 2.5 }, dashed: *dashed })
            })
            .collect();
        let key = styles.iter().map(|(name, colour, dashed)| legend_entry(name, *colour, *dashed)).collect();
        self.push(
            chart_box(c)
                .child(line_chart(chart.periods.clone(), lines, Some((as_of.date(), "status date")), tick, 280.0, c))
                .child(legend(key, c)),
        );
    }

    fn bars(&mut self, title: &'static str, rows: Vec<BarRow>, key: &[(&'static str, gpui::Hsla)], stacked: bool, tick: fn(f64) -> String) {
        let c = self.c;
        self.push(section(title, c));
        if rows.is_empty() {
            self.push(chart_note("Nothing to chart.", c));
            return;
        }
        let colours = key.iter().map(|(_, colour)| *colour).collect();
        let entries = key.iter().map(|(name, colour)| legend_entry(name, *colour, false)).collect();
        self.push(chart_box(c).child(bar_chart(rows, colours, stacked, tick, c)).child(legend(entries, c)));
    }

    /// Vertical columns, for figures that can fall below zero.
    fn columns(&mut self, title: &'static str, rows: Vec<BarRow>, key: &[(&'static str, gpui::Hsla)], tick: fn(f64) -> String) {
        let c = self.c;
        self.push(section(title, c));
        if rows.is_empty() {
            self.push(chart_note("Nothing to chart.", c));
            return;
        }
        let colours = key.iter().map(|(_, colour)| *colour).collect();
        let entries = key.iter().map(|(name, colour)| legend_entry(name, *colour, false)).collect();
        self.push(chart_box(c).child(column_chart(rows, colours, tick, 260.0, c)).child(legend(entries, c)));
    }

    fn overruns(&mut self, title: &'static str, report: &CostOverruns, currency: &str) {
        let c = self.c;
        self.push(section(title, c));
        if report.tasks.is_empty() {
            self.push(chart_note("No task costs more than its baseline cost.", c));
            return;
        }
        let at = self.children.len();
        let lines = &report.tasks;
        let table = rep_table(&OVERRUN_COLUMNS, lines.len(), self.scroll, at, c, |i| {
            let f = &lines[i].figures;
            let cells = [
                lines[i].name.clone(),
                money(currency, f.cost_variance()),
                money(currency, f.cost),
                money(currency, f.baseline_cost),
                money(currency, f.actual_cost),
                money(currency, f.remaining_cost),
            ];
            div().id(("rep-over", i)).children(OVERRUN_COLUMNS.iter().zip(cells).map(|(column, text)| rep_cell(*column, c).child(text)))
        });
        self.push(table);
    }

    fn slipping(&mut self, title: &'static str, lines: &[SlippingLine]) {
        let c = self.c;
        self.push(section(title, c));
        if lines.is_empty() {
            self.push(chart_note("No unfinished task finishes after its baseline finish.", c));
            return;
        }
        let at = self.children.len();
        let table = rep_table(&SLIPPING_COLUMNS, lines.len(), self.scroll, at, c, |i| {
            let s = &lines[i];
            let na = |d: Option<NaiveDateTime>| d.map(format_date).unwrap_or_else(|| "NA".into());
            let cells = [
                s.line.name.clone(),
                format_date(s.line.start),
                format_date(s.line.finish),
                na(s.baseline_start),
                na(s.line.baseline_finish),
                format_duration(s.finish_variance_minutes),
                format!("{}%", s.line.percent_complete),
            ];
            div().id(("rep-slip", i)).children(SLIPPING_COLUMNS.iter().zip(cells).map(|(column, text)| rep_cell(*column, c).child(text)))
        });
        self.push(table);
    }

    fn overallocated(&mut self, title: &'static str, report: &OverallocatedResources) {
        let c = self.c;
        self.push(section(title, c));
        if report.resources.is_empty() {
            self.push(chart_note("Nobody is booked for more than they can give on any day.", c));
            return;
        }
        let at = self.children.len();
        let lines = &report.resources;
        let table = rep_table(&OVERALLOCATED_COLUMNS, lines.len(), self.scroll, at, c, |i| {
            let o = &lines[i];
            let cells = [
                o.line.name.clone(),
                work(o.overallocation_minutes),
                work(o.line.work),
                work(o.line.remaining_work),
                format_date(o.first),
                o.periods.to_string(),
            ];
            div().id(("rep-overalloc", i)).children(OVERALLOCATED_COLUMNS.iter().zip(cells).map(|(column, text)| rep_cell(*column, c).child(text)))
        });
        self.push(table);
    }

    fn cash_flow_table(&mut self, title: &'static str, flow: &CashFlow, currency: &str) {
        let c = self.c;
        self.push(section(title, c));
        let periods = &flow.cumulative.periods;
        if periods.is_empty() {
            self.push(chart_note("Nothing on this plan costs anything yet.", c));
            return;
        }
        let running = flow.cumulative.series("Cumulative Cost").map(|s| s.values.as_slice()).unwrap_or_default();
        let baseline = flow.cumulative.series("Baseline Cost").map(|s| s.values.as_slice()).unwrap_or_default();
        let at = self.children.len();
        let table = rep_table(&CASH_FLOW_COLUMNS, periods.len(), self.scroll, at, c, |i| {
            let cells = [
                periods[i].format("%d %b %Y").to_string(),
                money(currency, flow.per_period.get(i).copied().unwrap_or(0.0)),
                money(currency, running.get(i).copied().unwrap_or(0.0)),
                money(currency, baseline.get(i).copied().unwrap_or(0.0)),
            ];
            div().id(("rep-flow", i)).children(CASH_FLOW_COLUMNS.iter().zip(cells).map(|(column, text)| rep_cell(*column, c).child(text)))
        });
        self.push(table);
    }

    /// One box of a designed report.
    fn designed(&mut self, element: &BuiltElement, first: bool, currency: &str) {
        let c = self.c;
        match element {
            BuiltElement::Text { title, text } => {
                // The first text box is the report's own title, as Project
                // starts every new report with one.
                let head = if first {
                    div().text_size(px(22.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(c.ink).child(title.clone())
                } else {
                    own_section(title, c)
                };
                let body = div()
                    .max_w(px(760.0))
                    .text_size(px(12.0))
                    .line_height(relative(1.6))
                    .text_color(c.ink_soft)
                    .whitespace_normal()
                    .child(text.clone());
                self.push(div().flex().flex_col().gap(px(6.0)).child(head).when(!text.is_empty(), |d| d.child(body)));
            }
            BuiltElement::Table { title, columns, rows } => {
                self.push(own_section(title, c));
                if columns.is_empty() {
                    self.push(chart_note("Pick the fields this table shows in the report designer.", c));
                    return;
                }
                if rows.is_empty() {
                    self.push(chart_note("Nothing passes this table's filter.", c));
                    return;
                }
                let heads: Vec<(&'static str, Col)> = columns
                    .iter()
                    .map(|field| (field.label(), if field.is_numeric() { num(field.label()) } else { col(field.label()) }))
                    .collect();
                let cols: Vec<Col> = heads.iter().map(|(_, column)| *column).collect();
                let at = self.children.len();
                let table = design_table(&heads, rows.len(), self.scroll, at, c, |i| {
                    div()
                        .id(("rep-design", i))
                        .children(cols.iter().zip(&rows[i]).map(|(column, value)| rep_cell(*column, c).child(value_text(value, currency))))
                });
                self.push(table);
            }
            BuiltElement::Chart { .. } => {
                let chart = chart_element(element, c);
                self.push(chart);
            }
        }
    }
}

/// A designed chart with its heading, or a note saying why there is none.
fn chart_element(element: &BuiltElement, c: Colours) -> AnyElement {
    let BuiltElement::Chart { title, chart, series, categories } = element else {
        return div().into_any_element();
    };
    let note = |text: &'static str| div().child(own_section(title, c)).child(chart_note(text, c)).into_any_element();
    if series.is_empty() {
        return note("Pick a measured field, such as Work or Cost, for this chart in the report designer.");
    }
    if categories.is_empty() {
        return note("Nothing passes this chart's filter.");
    }
    let colours = palette(c);
    let tick = tick_for(series[0].unit());
    let rows: Vec<BarRow> = categories
        .iter()
        .take(MAX_BARS)
        .map(|(label, values)| BarRow { label: label.clone(), values: values.clone() })
        .collect();
    let body = match chart {
        ChartType::Bar => bar_chart(rows, colours.clone(), false, tick, c).into_any_element(),
        ChartType::StackedBar => bar_chart(rows, colours.clone(), true, tick, c).into_any_element(),
        ChartType::Column => column_chart(rows, colours.clone(), tick, 260.0, c).into_any_element(),
        ChartType::Pie => {
            let slices = rows.into_iter().map(|row| (row.label, row.values.first().copied().unwrap_or(0.0))).collect();
            pie_chart(slices, colours.clone(), 240.0, c).into_any_element()
        }
    };
    let key: Vec<gpui::Div> = if *chart == ChartType::Pie {
        Vec::new()
    } else {
        series
            .iter()
            .zip(colours.iter().cycle())
            .map(|(field, colour)| legend_entry(field.label(), *colour, false))
            .collect()
    };
    let more = categories.len() > MAX_BARS;
    div()
        .child(own_section(title, c))
        .child(chart_box(c).child(body).child(legend(key, c)))
        .when(more, |d| d.child(chart_note("The chart shows the first 25 rows.", c)))
        .into_any_element()
}

/// Every report shows at most this many bars; the table under it has the rest.
const MAX_BARS: usize = 25;

fn page(built: &Built, scroll: &ScrollHandle, c: Colours) -> Vec<AnyElement> {
    let mut p = Page { children: Vec::new(), scroll, c };
    let cur = built.currency.as_str();
    let t = &built.totals;
    let as_of = format!("As of {}. Charts are bucketed by {}.", format_date(built.as_of), built.period.label().to_lowercase());
    match &built.data {
        Data::Project(o) => {
            p.push(report_head("Project Overview", format!("{}. {as_of}", o.name), c));
            p.push(figures(
                vec![
                    ("Start", format_date(o.start)),
                    ("Finish", format_date(o.finish)),
                    ("% Complete", format!("{}%", o.percent_complete)),
                    ("Milestones due", o.milestones_due.len().to_string()),
                    ("Late tasks", o.late_tasks.len().to_string()),
                ],
                c,
            ));
            let rows = o
                .top_level
                .iter()
                .take(MAX_BARS)
                .map(|line| BarRow { label: line.name.clone(), values: vec![line.percent_complete as f64] })
                .collect();
            p.bars("% Complete", rows, &[("% Complete", c.bar_progress)], false, tick_percent);
            p.milestones("Milestones Due", &o.milestones_due, "No milestones still to come.");
            p.tasks("Late Tasks", &o.late_tasks, false, "No task is late.");
        }
        Data::Cost(o) => {
            p.push(report_head("Cost Overview", as_of, c));
            p.push(figures(
                vec![
                    ("Cost", money(cur, t.cost)),
                    ("Remaining Cost", money(cur, t.remaining_cost)),
                    ("Actual Cost", money(cur, t.actual_cost)),
                    ("Baseline Cost", money(cur, t.baseline_cost)),
                    ("Cost Variance", money(cur, t.cost_variance())),
                    ("Budget Cost", money(cur, built.budget_cost)),
                    ("% Complete", format!("{}%", o.percent_complete)),
                ],
                c,
            ));
            p.cumulative(
                "Cumulative Cost",
                &o.cumulative,
                &[("Cumulative Cost", c.accent_bright, false), ("Actual Cost", c.bar_progress, false), ("Baseline Cost", c.ink_faint, true)],
                tick_money,
                built.as_of,
            );
            let rows = o
                .top_level
                .iter()
                .take(MAX_BARS)
                .map(|l| BarRow { label: l.name.clone(), values: vec![l.figures.actual_cost, l.figures.remaining_cost, l.figures.baseline_cost] })
                .collect();
            p.bars("Cost Status", rows, &[("Actual Cost", c.bar_progress), ("Remaining Cost", c.bar), ("Baseline Cost", c.baseline)], false, tick_money);
            p.cost_table("Cost Status by top-level task", &o.top_level, cur);
        }
        Data::Work(o) => {
            p.push(report_head("Work Overview", as_of, c));
            p.push(figures(
                vec![
                    ("Work", work(t.work_minutes)),
                    ("Remaining Work", work(t.remaining_work_minutes)),
                    ("Actual Work", work(t.actual_work_minutes)),
                    ("Baseline Work", work(t.baseline_work_minutes)),
                    ("Work Variance", work(t.work_variance_minutes())),
                    ("Budget Work", work(built.budget_work)),
                ],
                c,
            ));
            p.cumulative(
                "Work Burndown",
                &o.burndown,
                &[
                    ("Cumulative Work", c.accent_bright, false),
                    ("Cumulative Actual Work", c.bar_progress, false),
                    ("Cumulative Baseline Work", c.ink_faint, true),
                    ("Remaining Cumulative Work", c.warn, false),
                ],
                tick_hours,
                built.as_of,
            );
            let rows = o
                .top_level
                .iter()
                .take(MAX_BARS)
                .map(|l| BarRow { label: l.name.clone(), values: vec![l.figures.actual_work_minutes, l.figures.remaining_work_minutes, l.figures.baseline_work_minutes] })
                .collect();
            p.bars("Work Stats", rows, &[("Actual Work", c.bar_progress), ("Remaining Work", c.bar), ("Baseline Work", c.baseline)], false, tick_hours);
            p.work_table("Work by top-level task", &o.top_level);
            p.resource_table("Resource Stats", &o.resources);
        }
        Data::Upcoming(o) => {
            p.push(report_head("Upcoming Tasks", format!("The week either side of the status date. {as_of}"), c));
            p.tasks("Work Completed This Week", &o.completed_recently, false, "Nothing was worked on in the last week.");
            p.tasks("Tasks Starting Soon", &o.starting_soon, false, "Nothing starts in the coming week.");
            p.tasks("Remaining Tasks", &o.remaining, false, "Nothing is left to do.");
        }
        Data::Resources(o) => {
            p.push(report_head("Resource Overview", as_of, c));
            p.push(figures(
                vec![
                    ("Work", work(o.work_minutes)),
                    ("Remaining Work", work(o.remaining_work_minutes)),
                    ("Actual Work", work(o.actual_work_minutes)),
                    ("Resources", o.resources.len().to_string()),
                ],
                c,
            ));
            let rows = o
                .resources
                .iter()
                .take(MAX_BARS)
                .map(|r| BarRow { label: r.name.clone(), values: vec![r.actual_work, r.remaining_work] })
                .collect();
            p.bars("Resource Stats", rows, &[("Actual Work", c.bar_progress), ("Remaining Work", c.bar)], true, tick_hours);
            p.resource_table("Resource Status", &o.resources);
        }
        Data::ResourceCost(o) => {
            p.push(report_head("Resource Cost Overview", as_of, c));
            p.push(figures(
                vec![
                    ("Cost", money(cur, o.totals.cost)),
                    ("Remaining Cost", money(cur, o.totals.remaining_cost)),
                    ("Actual Cost", money(cur, o.totals.actual_cost)),
                ],
                c,
            ));
            let rows = o
                .by_kind
                .iter()
                .map(|(kind, cost)| BarRow { label: kind.label().to_string(), values: vec![*cost] })
                .collect();
            p.bars("Cost Distribution", rows, &[("Cost", c.accent_bright)], false, tick_money);
            let rows = o
                .resources
                .iter()
                .take(MAX_BARS)
                .map(|r| BarRow { label: r.name.clone(), values: vec![r.actual_cost, r.remaining_cost] })
                .collect();
            p.bars("Cost Status", rows, &[("Actual Cost", c.bar_progress), ("Remaining Cost", c.bar)], true, tick_money);
            p.resource_cost_table("Cost Details", &o.resources, cur);
        }
        Data::TaskCost(o) => {
            p.push(report_head("Task Cost Overview", as_of, c));
            p.push(figures(
                vec![
                    ("Cost", money(cur, o.totals.cost)),
                    ("Remaining Cost", money(cur, o.totals.remaining_cost)),
                    ("Actual Cost", money(cur, o.totals.actual_cost)),
                    ("Fixed Cost", money(cur, o.fixed_cost)),
                    ("Budget Cost", money(cur, built.budget_cost)),
                ],
                c,
            ));
            let rows = o
                .top_level
                .iter()
                .take(MAX_BARS)
                .map(|l| BarRow { label: l.name.clone(), values: vec![l.figures.actual_cost, l.figures.remaining_cost] })
                .collect();
            p.bars("Cost Status", rows, &[("Actual Cost", c.bar_progress), ("Remaining Cost", c.bar)], true, tick_money);
            p.cost_table("Top Level Tasks", &o.top_level, cur);
        }
        Data::Critical(lines) => {
            p.push(report_head("Critical Tasks", format!("Tasks with no slack to give: any delay to one moves the finish. {as_of}"), c));
            p.tasks("Critical Tasks", lines, true, "Nothing is on the critical path.");
        }
        Data::Late(lines) => {
            p.push(report_head("Late Tasks", format!("Unfinished tasks behind where they should be by the status date. {as_of}"), c));
            p.tasks("Late Tasks", lines, false, "No task is late.");
        }
        Data::Milestones(o) => {
            p.push(report_head("Milestone Report", as_of, c));
            p.milestones("Late Milestones", &o.late, "No milestone is late.");
            p.milestones("Upcoming Milestones", &o.upcoming, "No milestones still to come.");
            p.milestones("Completed Milestones", &o.completed, "No milestone is complete yet.");
        }
        Data::CashFlow(o) => {
            p.push(report_head("Cash Flow", format!("What the plan spends in each period and in all, against the baseline. {as_of}"), c));
            p.push(figures(
                vec![
                    ("Cost", money(cur, t.cost)),
                    ("Remaining Cost", money(cur, t.remaining_cost)),
                    ("Actual Cost", money(cur, t.actual_cost)),
                    ("Baseline Cost", money(cur, t.baseline_cost)),
                    ("Cost Variance", money(cur, t.cost_variance())),
                    ("Budget Cost", money(cur, built.budget_cost)),
                ],
                c,
            ));
            // The columns are the most recent periods when there are more
            // than a chart can label; the table below has every one.
            let periods = &o.cumulative.periods;
            let skip = periods.len().saturating_sub(MAX_COLUMNS);
            let rows = periods
                .iter()
                .zip(&o.per_period)
                .skip(skip)
                .map(|(start, cost)| BarRow { label: start.format("%d %b %y").to_string(), values: vec![*cost] })
                .collect();
            p.columns("Cost by Period", rows, &[("Cost", c.accent_bright)], tick_money);
            p.cumulative(
                "Cumulative Cost",
                &o.cumulative,
                &[("Cumulative Cost", c.accent_bright, false), ("Baseline Cost", c.ink_faint, true)],
                tick_money,
                built.as_of,
            );
            p.cash_flow_table("Cash Flow by Period", o, cur);
            p.cost_table("Cost by top-level task", &o.top_level, cur);
        }
        Data::Overruns(o) => {
            p.push(report_head("Cost Overruns", format!("Tasks whose cost has gone past their baseline cost. {as_of}"), c));
            p.push(figures(
                vec![
                    ("Cost Variance", money(cur, t.cost_variance())),
                    ("Cost", money(cur, t.cost)),
                    ("Baseline Cost", money(cur, t.baseline_cost)),
                    ("Tasks over budget", o.tasks.len().to_string()),
                ],
                c,
            ));
            let rows = o
                .top_level
                .iter()
                .take(MAX_BARS)
                .map(|l| BarRow { label: l.name.clone(), values: vec![l.figures.cost_variance()] })
                .collect();
            p.columns("Task Cost Variance", rows, &[("Cost Variance", c.bar_critical)], tick_money);
            p.overruns("Tasks over budget", o, cur);
        }
        Data::EarnedValue(o) => {
            p.push(report_head(
                "Earned Value Report",
                format!("Planned value, earned value and actual cost over time, and what they say about the finish. {as_of}"),
                c,
            ));
            match &o.figures {
                None => p.push(chart_note(NO_BASELINE_MESSAGE, c)),
                Some(ev) => {
                    p.push(figures(earned_value_figures(ev, cur), c));
                    p.cumulative(
                        "Earned Value Over Time",
                        &o.over_time,
                        &[(PLANNED_VALUE, c.ink_faint, true), (EARNED_VALUE, c.accent_bright, false), (ACTUAL_COST, c.warn, false)],
                        tick_money,
                        built.as_of,
                    );
                    p.cumulative(
                        "Variance Over Time",
                        &o.variance,
                        &[(SCHEDULE_VARIANCE, c.accent_bright, false), (COST_VARIANCE, c.warn, false)],
                        tick_money,
                        built.as_of,
                    );
                    p.cumulative(
                        "Indices Over Time",
                        &o.indices,
                        &[(SPI, c.accent_bright, false), (CPI, c.warn, false)],
                        tick_ratio,
                        built.as_of,
                    );
                }
            }
        }
        Data::Slipping(lines) => {
            p.push(report_head(
                "Slipping Tasks",
                format!("Unfinished tasks that now finish later than their baseline finish. {as_of}"),
                c,
            ));
            p.push(figures(vec![("Slipping tasks", lines.len().to_string())], c));
            let mut worst: Vec<&SlippingLine> = lines.iter().collect();
            worst.sort_by_key(|l| std::cmp::Reverse(l.finish_variance_minutes));
            let rows = worst
                .into_iter()
                .take(MAX_BARS)
                .map(|l| BarRow { label: l.line.name.clone(), values: vec![l.finish_variance_minutes as f64] })
                .collect();
            p.bars("Finish Variance", rows, &[("Finish Variance", c.bar_critical)], false, tick_days);
            p.slipping("Slipping Tasks", lines);
        }
        Data::Overallocated(o) => {
            p.push(report_head(
                "Overallocated Resources",
                format!("People and machines booked for more work in a day than they can give. {as_of}"),
                c,
            ));
            let over: f64 = o.resources.iter().map(|r| r.overallocation_minutes).sum();
            p.push(figures(
                vec![("Overallocated resources", o.resources.len().to_string()), ("Overallocation", work(over))],
                c,
            ));
            let rows = o
                .resources
                .iter()
                .take(MAX_BARS)
                .map(|r| BarRow { label: r.line.name.clone(), values: vec![r.line.work, r.overallocation_minutes] })
                .collect();
            p.bars("Overallocation", rows, &[("Work", c.bar), ("Overallocation", c.bar_critical)], false, tick_hours);
            let rows = o
                .resources
                .iter()
                .take(MAX_BARS)
                .map(|r| BarRow { label: r.line.name.clone(), values: vec![r.line.actual_work, r.line.remaining_work] })
                .collect();
            p.bars("Work Status", rows, &[("Actual Work", c.bar_progress), ("Remaining Work", c.bar)], true, tick_hours);
            p.overallocated("Overallocation", o);
        }
        Data::Designed { name, comparison, elements } => {
            if elements.is_empty() {
                p.push(report_head("Custom Report", format!("{name} has nothing on it yet. Add a chart, a table or a text box under New Report."), c));
            }
            // A Comparison report sets its first two charts side by side.
            let pair = comparison
                .then(|| elements.windows(2).position(|w| w.iter().all(|e| matches!(e, BuiltElement::Chart { .. }))))
                .flatten();
            let mut index = 0;
            while index < elements.len() {
                if pair == Some(index) {
                    p.push(
                        div()
                            .flex()
                            .gap(px(14.0))
                            .child(div().flex_1().min_w_0().child(chart_element(&elements[index], c)))
                            .child(div().flex_1().min_w_0().child(chart_element(&elements[index + 1], c))),
                    );
                    index += 2;
                    continue;
                }
                p.designed(&elements[index], index == 0, cur);
                index += 1;
            }
        }
        Data::Gone => {
            p.push(report_head("Custom Report", "This report has been deleted. Pick another above.".to_string(), c));
        }
    }
    p.children
}

/// A column chart labels every column, so it shows at most this many.
const MAX_COLUMNS: usize = 36;

/// The headline figures of the Earned Value Report.
fn earned_value_figures(ev: &EarnedValue, currency: &str) -> Vec<(&'static str, String)> {
    vec![
        ("BAC", money(currency, ev.bac)),
        ("Planned Value (PV)", money(currency, ev.planned_value)),
        ("Earned Value (EV)", money(currency, ev.earned_value)),
        ("Actual Cost (AC)", money(currency, ev.actual_cost)),
        ("Schedule Variance (SV)", money(currency, ev.schedule_variance())),
        ("Cost Variance (CV)", money(currency, ev.cost_variance())),
        ("EAC", money(currency, ev.eac())),
        ("VAC", money(currency, ev.vac())),
        ("SPI", tick_ratio(ev.spi())),
        ("CPI", tick_ratio(ev.cpi())),
        ("TCPI", tick_ratio(ev.tcpi())),
    ]
}

/// What `App` a report button needs: nothing beyond the state, so the ribbon
/// can call this directly.
pub fn open(state: &Entity<AppState>, key: &str, cx: &mut App) {
    if let Some(kind) = ReportKind::from_key(key) {
        state.edit(cx, |s| s.show_report(kind));
    }
}

#[cfg(test)]
mod tests {
    use aop_core::MINUTES_PER_DAY;
    use super::*;

    #[test]
    fn money_is_grouped_by_thousands() {
        assert_eq!(money("$", 1234567.891), "$1,234,567.89");
        assert_eq!(money("$", -12.5), "-$12.50");
        assert_eq!(money("", 0.0), "0.00");
    }

    #[test]
    fn every_report_has_a_key_that_reads_back() {
        for kind in ReportKind::ALL {
            assert_eq!(ReportKind::from_key(kind.key()), Some(kind));
            assert_eq!(ReportKind::from_key(&kind.value()), Some(kind));
        }
        let designed = ReportKind::Designed(3);
        assert_eq!(ReportKind::from_key(&designed.value()), Some(designed));
        assert_eq!(ReportKind::from_key("design:x"), None);
    }

    #[test]
    fn every_menu_project_has_lists_its_reports() {
        let in_menu = |menu: &str| ReportKind::ALL.iter().filter(|k| k.menu() == menu).map(|k| k.label()).collect::<Vec<_>>();
        assert_eq!(in_menu("Dashboards"), ["Cost Overview", "Project Overview", "Upcoming Tasks", "Work Overview"]);
        assert_eq!(in_menu("Resources"), ["Overallocated Resources", "Resource Overview"]);
        assert_eq!(
            in_menu("Costs"),
            ["Cash Flow", "Cost Overruns", "Earned Value Report", "Resource Cost Overview", "Task Cost Overview"]
        );
        assert_eq!(in_menu("In Progress"), ["Critical Tasks", "Late Tasks", "Milestone Report", "Slipping Tasks"]);
    }

    #[test]
    fn a_designed_report_is_built_and_a_deleted_one_says_so() {
        use aop_core::reports::{NewReport, ReportDesign};
        let mut state = AppState::new();
        state.project.report_designs.designs.push(ReportDesign::new("Mine", NewReport::Chart));
        let built = build(&state.project, ReportKind::Designed(0), Period::Week);
        assert!(matches!(&built.data, Data::Designed { name, elements, .. } if name == "Mine" && elements.len() == 2));
        let gone = build(&state.project, ReportKind::Designed(5), Period::Week);
        assert!(matches!(gone.data, Data::Gone));

        state.show_report(ReportKind::Designed(0));
        assert_eq!(state.status, "Report: Mine");
        let menu = custom_menu(&state);
        assert_eq!(menu[0].value, "design:0");
        assert_eq!(menu.last().unwrap().value, "new");
    }

    #[test]
    fn designed_cells_read_as_project_writes_them() {
        assert_eq!(value_text(&ReportValue::Missing, "$"), "NA");
        assert_eq!(value_text(&ReportValue::Percent(66.0), "$"), "66%");
        assert_eq!(value_text(&ReportValue::Units(1.5), "$"), "150%");
        assert_eq!(value_text(&ReportValue::Money(1234.5), "$"), "$1,234.50");
        assert_eq!(tick_days(2.0 * MINUTES_PER_DAY as f64), "2d");
    }

    #[test]
    fn every_report_builds_on_an_empty_plan() {
        let state = AppState::new();
        for kind in ReportKind::ALL {
            let built = build(&state.project, kind, Period::Week);
            assert_eq!(built.kind, kind);
        }
    }

    #[test]
    fn showing_a_report_switches_to_the_report_view() {
        let mut state = AppState::new();
        state.show_report(ReportKind::LateTasks);
        assert_eq!(state.view, ViewKind::Report);
        assert_eq!(state.report_page, ReportKind::LateTasks);
    }
}

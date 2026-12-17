//! One call for a server: a plan and a request in, the scene of the view
//! asked for out, every figure worked out and every label written, ready to
//! serialise.
//!
//! Text is measured with the chart's estimate ([`Estimate::CHART`]); a
//! caller that can measure text itself calls the view's own builder with its
//! own [`Measure`](super::Measure).

use std::collections::HashSet;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::Estimate;
use super::calendar::{CalendarOptions, CalendarScene, calendar_page};
use super::filter::{ActiveFilter, ResourceFilterApplied, TaskFilter};
use super::gantt::{GanttOptions, GanttRequest, GanttScene, MarksShown, timescale_for};
use super::graph::{Graph, build_graph};
use super::network::{NetworkOptions, NetworkScene, network_scene};
use super::report::{Built, ReportKind};
use super::rows::RowRequest;
use super::team::{TeamScene, team_layout};
use super::timeline::{TimelineLayout, build as build_timeline, entries_of, key_of};
use super::usage::{Detail, UsageScene, usage_scene};
use crate::agile::Metrics;
use crate::availability::LevelBasis;
use crate::barstyle::{GanttKind, Timescale};
use crate::earned_value::Period;
use crate::grouping::GroupBy;
use crate::tables::SortSpec;
use crate::{Project, TaskId};

/// The view a scene is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ViewKind {
    #[default]
    Gantt,
    Timeline,
    TaskUsage,
    ResourceUsage,
    ResourceGraph,
    Network,
    Calendar,
    TeamPlanner,
    Report,
    Agile,
}

/// Everything a scene can be asked with. Every field has a default, so a
/// request names only what it changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewRequest {
    pub kind: ViewKind,
    /// The bar style set a Gantt scene draws with.
    pub gantt: GanttKind,
    /// The zoom level, by the Timescale presets' names: Days, Weeks, Months
    /// or Quarters. The plan's own timescale is used while it was set at
    /// this zoom.
    pub zoom: String,
    /// A timescale that replaces the zoom's.
    pub timescale: Option<Timescale>,
    /// Pixels per day for the views that are not drawn under the timescale
    /// (the Team Planner); the timescale's own when not given.
    pub px_per_day: Option<f64>,
    /// The width the Timeline strip is laid out across.
    pub width: f64,
    /// The span the Timeline shows, the plan's when not given.
    pub range: Option<(NaiveDate, NaiveDate)>,
    /// Today, for the current date line; the plan's current date when not
    /// given, so the same request always gives the same scene.
    pub today: Option<NaiveDate>,
    /// The summaries shown collapsed, by id; each task's own flag when not
    /// given.
    pub collapsed: Option<HashSet<TaskId>>,
    pub filter: Option<ActiveFilter>,
    pub quick_filter: TaskFilter,
    pub group: Option<GroupBy>,
    pub sort: Option<SortSpec>,
    pub hide_summaries: bool,
    pub resource_filter: Option<ResourceFilterApplied>,
    /// The selected task, by row, for the Task Path and the calendar's
    /// default month.
    pub selected: Option<usize>,
    pub show_critical: bool,
    pub show_links: bool,
    pub show_baseline: bool,
    pub show_slack: bool,
    pub bar_text: bool,
    pub grid_rows: bool,
    pub status_line: bool,
    pub round_bars: bool,
    /// The chrono pattern dates are written in.
    pub date_pattern: String,
    /// The usage views' detail rows.
    pub details: Vec<Detail>,
    pub leveling_basis: LevelBasis,
    /// The Resource Graph's resource, by row.
    pub resource: usize,
    pub report: ReportKind,
    pub network: NetworkOptions,
    pub descriptive_network: bool,
    pub calendar: CalendarOptions,
    /// The agile charts' iteration length, in days.
    pub iteration_days: i64,
}

impl Default for ViewRequest {
    fn default() -> Self {
        ViewRequest {
            kind: ViewKind::Gantt,
            gantt: GanttKind::GanttChart,
            zoom: "Days".to_string(),
            timescale: None,
            px_per_day: None,
            width: 1000.0,
            range: None,
            today: None,
            collapsed: None,
            filter: None,
            quick_filter: TaskFilter::All,
            group: None,
            sort: None,
            hide_summaries: false,
            resource_filter: None,
            selected: None,
            show_critical: true,
            show_links: true,
            show_baseline: false,
            show_slack: false,
            bar_text: true,
            grid_rows: false,
            status_line: true,
            round_bars: false,
            date_pattern: "%d/%m/%y".to_string(),
            details: vec![Detail::Work],
            leveling_basis: LevelBasis::Day,
            resource: 0,
            report: ReportKind::ProjectOverview,
            network: NetworkOptions::default(),
            descriptive_network: false,
            calendar: CalendarOptions::default(),
            iteration_days: 14,
        }
    }
}

impl ViewRequest {
    /// The timescale in force.
    pub fn timescale(&self, project: &Project) -> Timescale {
        self.timescale.clone().unwrap_or_else(|| timescale_for(project, &self.zoom))
    }

    /// The period the usage views and reports cut time into at this zoom.
    pub fn period(&self) -> Period {
        match self.zoom.as_str() {
            "Weeks" => Period::Week,
            "Months" => Period::Month,
            "Quarters" => Period::Quarter,
            _ => Period::Day,
        }
    }

    /// What decides the rows the task views show.
    pub fn rows(&self) -> RowRequest {
        RowRequest {
            hide_summaries: self.hide_summaries,
            quick: self.quick_filter,
            filter: self.filter.clone(),
            sort: self.sort.clone(),
            group: self.group.clone(),
            collapsed: self.collapsed.clone(),
            date_pattern: self.date_pattern.clone(),
        }
    }

    fn gantt_request(&self, project: &Project) -> GanttRequest {
        GanttRequest {
            options: GanttOptions {
                timescale: self.timescale(project),
                round_bars: self.round_bars,
                kind: self.gantt,
                selected: self.selected,
                today: self.today.unwrap_or(project.current_date.date()),
            },
            rows: self.rows(),
            show_critical: self.show_critical,
            show_links: self.show_links,
            marks: MarksShown { baseline: self.show_baseline, slack: self.show_slack },
            bar_text: self.bar_text,
            grid_rows: self.grid_rows,
            status_line: self.status_line,
            date_pattern: self.date_pattern.clone(),
        }
    }
}

/// The scene of one view.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "view", content = "scene", rename_all = "snake_case")]
pub enum ViewScene {
    Gantt(Box<GanttScene>),
    Timeline(Box<TimelineLayout>),
    Usage(Box<UsageScene>),
    ResourceGraph(Option<Box<Graph>>),
    Network(Box<NetworkScene>),
    Calendar(Box<CalendarScene>),
    TeamPlanner(Box<TeamScene>),
    Report(Box<Built>),
    Agile(Box<Metrics>),
}

/// Lay out the view a request asks for.
pub fn scene(project: &Project, request: &ViewRequest) -> ViewScene {
    let measure = Estimate::CHART;
    match request.kind {
        ViewKind::Gantt => ViewScene::Gantt(Box::new(super::gantt::scene(project, &request.gantt_request(project), &measure))),
        ViewKind::Timeline => {
            let (entries, first, last) = entries_of(project, request.show_critical);
            let range = request.range.unwrap_or((first, last));
            let key = key_of(&entries, range, project, request.width);
            let mut width = super::measure_at(&measure, super::timeline::LABEL_SIZE, false);
            let layout = build_timeline(project, entries, range, key, request.width, &request.date_pattern, &mut width);
            ViewScene::Timeline(Box::new(layout))
        }
        ViewKind::TaskUsage | ViewKind::ResourceUsage => ViewScene::Usage(Box::new(usage_scene(
            project,
            request.period(),
            request.leveling_basis,
            &request.details,
            request.kind == ViewKind::ResourceUsage,
            request.resource_filter.as_ref(),
        ))),
        ViewKind::ResourceGraph => {
            ViewScene::ResourceGraph(build_graph(project, request.resource, request.period(), request.leveling_basis).map(Box::new))
        }
        ViewKind::Network => ViewScene::Network(Box::new(network_scene(
            project,
            request.network,
            request.descriptive_network,
            request.show_critical,
            &request.date_pattern,
        ))),
        ViewKind::Calendar => {
            ViewScene::Calendar(Box::new(calendar_page(project, &request.calendar, request.selected, request.show_critical)))
        }
        ViewKind::TeamPlanner => {
            let px_per_day = request.px_per_day.unwrap_or_else(|| request.timescale(project).px_per_day());
            let overallocated = crate::availability::overallocations(project, request.leveling_basis)
                .into_iter()
                .map(|over| over.resource)
                .collect();
            ViewScene::TeamPlanner(Box::new(team_layout(project, px_per_day, request.show_critical, &overallocated)))
        }
        ViewKind::Report => ViewScene::Report(Box::new(super::report::build(project, request.report, request.period()))),
        ViewKind::Agile => ViewScene::Agile(Box::new(crate::agile::metrics(project, request.iteration_days))),
    }
}

/// Lay out a view from a JSON request, for a server that takes the request
/// as it came. An unreadable request is an error, not a default scene.
pub fn scene_json(project: &Project, request: &str) -> Result<serde_json::Value, serde_json::Error> {
    let request: ViewRequest = serde_json::from_str(request)?;
    serde_json::to_value(scene(project, &request))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Link, Task};

    fn plan() -> Project {
        let mut project = Project::blank(NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap());
        project.resources.push(crate::Resource::new(1, "Ana"));
        let mut design = Task::new(1, "Design", 2 * 480);
        design.on_timeline = true;
        design.assignments.push(crate::Assignment::new(1, 1.0));
        project.tasks.push(design);
        let mut build = Task::new(2, "Build", 3 * 480);
        build.on_timeline = true;
        project.tasks.push(build);
        project.links.push(Link { predecessor: 1, successor: 2, ..Link::default() });
        crate::schedule(&mut project).unwrap();
        project
    }

    #[test]
    fn every_view_answers_a_request_with_defaults() {
        let project = plan();
        for kind in [
            ViewKind::Gantt,
            ViewKind::Timeline,
            ViewKind::TaskUsage,
            ViewKind::ResourceUsage,
            ViewKind::ResourceGraph,
            ViewKind::Network,
            ViewKind::Calendar,
            ViewKind::TeamPlanner,
            ViewKind::Report,
            ViewKind::Agile,
        ] {
            let request = ViewRequest { kind, ..ViewRequest::default() };
            let json = serde_json::to_value(scene(&project, &request)).unwrap();
            assert!(json["view"].is_string(), "{kind:?}");
            assert!(!json["scene"].is_null(), "{kind:?} has something to draw");
        }
    }

    #[test]
    fn a_json_request_names_only_what_it_changes() {
        let project = plan();
        let json = scene_json(&project, r#"{"kind":"gantt","zoom":"Weeks","today":"2026-03-03"}"#).unwrap();
        assert_eq!(json["view"], "gantt");
        assert_eq!(json["scene"]["px_per_day"], 9.0);
        assert_eq!(json["scene"]["bars"].as_array().map(Vec::len), Some(2));
        assert!(scene_json(&project, r#"{"kind":"nonsense"}"#).is_err());
        let timeline = scene_json(&project, r#"{"kind":"timeline","width":400}"#).unwrap();
        assert_eq!(timeline["scene"]["items"][0]["label"]["kind"], "inside");
        assert_eq!(timeline["scene"]["items"][0]["label"]["text"], "Design");
    }

    #[test]
    fn the_same_request_gives_the_same_scene() {
        let project = plan();
        let request = ViewRequest::default();
        let a = serde_json::to_string(&scene(&project, &request)).unwrap();
        let b = serde_json::to_string(&scene(&project, &request)).unwrap();
        assert_eq!(a, b);
    }
}

//! How the Gantt chart is formatted, kept on the plan: Project's Bar Styles
//! rows, Format Bar overrides, the timescale, gridlines, progress lines, the
//! bar layout options and the Format tab's show options.
//!
//! The chart has always drawn from the six colours in `model::BarStyles`.
//! A plan whose library here is empty keeps drawing exactly that way: every
//! part of the library is off, absent or empty by default and is left out of
//! a saved plan at that default, so nothing changes for a plan until somebody
//! formats something.
//!
//! Everything a picture is drawn from but which is a calculation (which rows
//! a bar style applies to, the dates a bar runs between, the timescale's
//! ticks, a task path, the points of a progress line) is worked out here, so
//! it can be pinned by tests and the chart only has to draw it.

mod path;
mod progress;
mod timescale;

use std::collections::BTreeMap;

use chrono::{Duration, NaiveDateTime};
use serde::{Deserialize, Serialize};

use crate::fields::Field;
use crate::model::{Project, TaskId, TaskMode};

pub use path::{PathRole, TaskPath, drives, task_path};
pub use progress::{ProgressLines, ProgressPoint, ProgressRelation, Recurrence as ProgressRecurrence, progress_dates, progress_point, weekday};
pub use timescale::{FiscalYear, LabelFormat, NonworkingDraw, Tick, Tier, TierAlign, TimeUnit, Timescale, tier_ticks};

/// A colour Project offers in its colour lists. The first few name the
/// palette's own chart colours, so a plan coloured with them follows light
/// and dark; the rest are Project's standard colours.
pub const COLOURS: [(&str, &str); 22] = [
    ("Automatic", ""),
    ("Bar", "var(--bar)"),
    ("Critical", "var(--bar-critical)"),
    ("Summary", "var(--bar-summary)"),
    ("Progress", "var(--bar-progress)"),
    ("Baseline", "var(--baseline)"),
    ("Slack", "var(--slack)"),
    ("Black", "#000000"),
    ("Gray", "#808080"),
    ("Silver", "#c0c0c0"),
    ("White", "#ffffff"),
    ("Red", "#ff0000"),
    ("Maroon", "#800000"),
    ("Yellow", "#ffff00"),
    ("Olive", "#808000"),
    ("Lime", "#00ff00"),
    ("Green", "#008000"),
    ("Aqua", "#00ffff"),
    ("Teal", "#008080"),
    ("Blue", "#0000ff"),
    ("Navy", "#000080"),
    ("Purple", "#800080"),
];

// ---------------------------------------------------------------- appearance

/// The shape drawn at the start or end of a bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum EndShape {
    #[default]
    None,
    HouseUp,
    HouseDown,
    Diamond,
    Circle,
    ArrowUp,
    ArrowDown,
    ArrowRight,
    ArrowLeft,
    CaretUp,
    CaretDown,
    Line,
    Square,
    Star,
    BracketLeft,
    BracketRight,
}

impl EndShape {
    pub const ALL: [EndShape; 16] = [
        EndShape::None,
        EndShape::HouseUp,
        EndShape::HouseDown,
        EndShape::Diamond,
        EndShape::Circle,
        EndShape::ArrowUp,
        EndShape::ArrowDown,
        EndShape::ArrowRight,
        EndShape::ArrowLeft,
        EndShape::CaretUp,
        EndShape::CaretDown,
        EndShape::Line,
        EndShape::Square,
        EndShape::Star,
        EndShape::BracketLeft,
        EndShape::BracketRight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EndShape::None => "None",
            EndShape::HouseUp => "House up",
            EndShape::HouseDown => "House down",
            EndShape::Diamond => "Diamond",
            EndShape::Circle => "Circle",
            EndShape::ArrowUp => "Up arrow",
            EndShape::ArrowDown => "Down arrow",
            EndShape::ArrowRight => "Right arrow",
            EndShape::ArrowLeft => "Left arrow",
            EndShape::CaretUp => "Up pointer",
            EndShape::CaretDown => "Down pointer",
            EndShape::Line => "Line",
            EndShape::Square => "Square",
            EndShape::Star => "Star",
            EndShape::BracketLeft => "Left bracket",
            EndShape::BracketRight => "Right bracket",
        }
    }
}

/// How an end shape is filled: Project's Type list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum EndKind {
    #[default]
    Solid,
    Framed,
    Dashed,
}

impl EndKind {
    pub const ALL: [EndKind; 3] = [EndKind::Solid, EndKind::Framed, EndKind::Dashed];

    pub fn label(self) -> &'static str {
        match self {
            EndKind::Solid => "Solid",
            EndKind::Framed => "Framed",
            EndKind::Dashed => "Dashed",
        }
    }
}

/// One end of a bar.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BarEnd {
    #[serde(default)]
    pub shape: EndShape,
    #[serde(default)]
    pub kind: EndKind,
    /// Empty means the bar's own colour.
    #[serde(default)]
    pub colour: String,
}

impl BarEnd {
    pub fn new(shape: EndShape, colour: &str) -> Self {
        BarEnd { shape, kind: EndKind::Solid, colour: colour.to_string() }
    }
}

/// How much of the row's height the middle of a bar takes, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MiddleShape {
    None,
    #[default]
    Full,
    TopHalf,
    BottomHalf,
    ThinMiddle,
    ThinTop,
    ThinBottom,
    LineTop,
    LineMiddle,
    LineBottom,
    /// The Gantt Chart's own summary: a band over the span with a foot
    /// turned down at each end, or, for a recurring task, a mark for each
    /// occurrence. Not one of Project's middles; it is how this chart has
    /// always drawn a summary, kept as a shape so the built-in rows can say
    /// it and a planner can pick it.
    Bracket,
}

impl MiddleShape {
    pub const ALL: [MiddleShape; 11] = [
        MiddleShape::None,
        MiddleShape::Full,
        MiddleShape::TopHalf,
        MiddleShape::BottomHalf,
        MiddleShape::ThinMiddle,
        MiddleShape::ThinTop,
        MiddleShape::ThinBottom,
        MiddleShape::LineTop,
        MiddleShape::LineMiddle,
        MiddleShape::LineBottom,
        MiddleShape::Bracket,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MiddleShape::None => "None",
            MiddleShape::Full => "Full height",
            MiddleShape::TopHalf => "Top half",
            MiddleShape::BottomHalf => "Bottom half",
            MiddleShape::ThinMiddle => "Thin, middle",
            MiddleShape::ThinTop => "Thin, top",
            MiddleShape::ThinBottom => "Thin, bottom",
            MiddleShape::LineTop => "Line, top",
            MiddleShape::LineMiddle => "Line, middle",
            MiddleShape::LineBottom => "Line, bottom",
            MiddleShape::Bracket => "Summary bracket",
        }
    }

    /// The band the middle occupies, as fractions of the bar height from its
    /// top. A line is given no height: it is drawn one pixel thick wherever
    /// its fraction falls.
    pub fn band(self) -> Option<(f64, f64)> {
        match self {
            MiddleShape::None => None,
            MiddleShape::Full => Some((0.0, 1.0)),
            MiddleShape::TopHalf => Some((0.0, 0.5)),
            MiddleShape::BottomHalf => Some((0.5, 1.0)),
            MiddleShape::ThinMiddle => Some((0.36, 0.64)),
            MiddleShape::ThinTop => Some((0.0, 0.3)),
            MiddleShape::ThinBottom => Some((0.7, 1.0)),
            MiddleShape::LineTop => Some((0.0, 0.0)),
            MiddleShape::LineMiddle => Some((0.5, 0.5)),
            MiddleShape::LineBottom => Some((1.0, 1.0)),
            // The bracket sits where the chart puts a summary whatever the
            // bar height, so the drawing places it rather than this band.
            MiddleShape::Bracket => Some((0.0, 1.0)),
        }
    }
}

/// The fill of a bar's middle: Project's Pattern list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Pattern {
    #[default]
    Solid,
    Hollow,
    Light,
    Medium,
    Lines,
    Hatch,
    CrossHatch,
    Dots,
    Dashed,
}

impl Pattern {
    pub const ALL: [Pattern; 9] = [
        Pattern::Solid,
        Pattern::Hollow,
        Pattern::Light,
        Pattern::Medium,
        Pattern::Lines,
        Pattern::Hatch,
        Pattern::CrossHatch,
        Pattern::Dots,
        Pattern::Dashed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Pattern::Solid => "Solid",
            Pattern::Hollow => "Hollow",
            Pattern::Light => "Light shade",
            Pattern::Medium => "Medium shade",
            Pattern::Lines => "Vertical lines",
            Pattern::Hatch => "Diagonal hatch",
            Pattern::CrossHatch => "Cross hatch",
            Pattern::Dots => "Dots",
            Pattern::Dashed => "Dashed outline",
        }
    }
}

/// The text set around and inside a bar, each a field or nothing.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BarText {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Field>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<Field>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<Field>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom: Option<Field>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<Field>,
}

impl BarText {
    pub fn is_empty(&self) -> bool {
        *self == BarText::default()
    }

    /// The five positions in Project's order, with their names.
    pub fn slots(&self) -> [(&'static str, Option<Field>); 5] {
        [
            ("Left", self.left),
            ("Right", self.right),
            ("Top", self.top),
            ("Bottom", self.bottom),
            ("Inside", self.inside),
        ]
    }

    pub fn set(&mut self, slot: &str, field: Option<Field>) {
        match slot {
            "Left" => self.left = field,
            "Right" => self.right = field,
            "Top" => self.top = field,
            "Bottom" => self.bottom = field,
            _ => self.inside = field,
        }
    }
}

// ---------------------------------------------------------------- dates

/// What a bar runs from and to: Project's From and To columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DateField {
    #[default]
    Start,
    Finish,
    ActualStart,
    ActualFinish,
    EarlyStart,
    EarlyFinish,
    LateStart,
    LateFinish,
    /// Baseline 0 is Project's "Baseline", 1 to 10 its "Baseline1" onwards.
    BaselineStart(u8),
    BaselineFinish(u8),
    Deadline,
    ConstraintDate,
    PreleveledStart,
    PreleveledFinish,
    CompleteThrough,
    Stop,
    Resume,
    TotalSlack,
    FreeSlack,
    NegativeSlack,
}

impl DateField {
    /// Every field the From and To lists offer, in Project's order.
    pub fn all() -> Vec<DateField> {
        let mut all = vec![
            DateField::Start,
            DateField::Finish,
            DateField::ActualStart,
            DateField::ActualFinish,
            DateField::EarlyStart,
            DateField::EarlyFinish,
            DateField::LateStart,
            DateField::LateFinish,
        ];
        for n in 0..crate::parity::BASELINE_COUNT as u8 {
            all.push(DateField::BaselineStart(n));
            all.push(DateField::BaselineFinish(n));
        }
        all.extend([
            DateField::Deadline,
            DateField::ConstraintDate,
            DateField::PreleveledStart,
            DateField::PreleveledFinish,
            DateField::CompleteThrough,
            DateField::Stop,
            DateField::Resume,
            DateField::TotalSlack,
            DateField::FreeSlack,
            DateField::NegativeSlack,
        ]);
        all
    }

    pub fn label(self) -> String {
        let baseline = |n: u8| if n == 0 { "Baseline".to_string() } else { format!("Baseline{n}") };
        match self {
            DateField::Start => "Start".into(),
            DateField::Finish => "Finish".into(),
            DateField::ActualStart => "Actual Start".into(),
            DateField::ActualFinish => "Actual Finish".into(),
            DateField::EarlyStart => "Early Start".into(),
            DateField::EarlyFinish => "Early Finish".into(),
            DateField::LateStart => "Late Start".into(),
            DateField::LateFinish => "Late Finish".into(),
            DateField::BaselineStart(n) => format!("{} Start", baseline(n)),
            DateField::BaselineFinish(n) => format!("{} Finish", baseline(n)),
            DateField::Deadline => "Deadline".into(),
            DateField::ConstraintDate => "Constraint Date".into(),
            DateField::PreleveledStart => "Preleveled Start".into(),
            DateField::PreleveledFinish => "Preleveled Finish".into(),
            DateField::CompleteThrough => "Complete Through".into(),
            DateField::Stop => "Stop".into(),
            DateField::Resume => "Resume".into(),
            DateField::TotalSlack => "Total Slack".into(),
            DateField::FreeSlack => "Free Slack".into(),
            DateField::NegativeSlack => "Negative Slack".into(),
        }
    }

    /// Whether the date moves with the task's own start and finish, so a bar
    /// being dragged takes this end along with it.
    pub fn follows_task(self) -> bool {
        matches!(
            self,
            DateField::Start
                | DateField::Finish
                | DateField::EarlyStart
                | DateField::EarlyFinish
                | DateField::CompleteThrough
                | DateField::TotalSlack
                | DateField::FreeSlack
                | DateField::NegativeSlack
        )
    }
}

/// The instant a From or To field names for one task, or nothing when the
/// task has no such date (no baseline saved, not started, never levelled),
/// in which case Project draws no bar for that style.
pub fn date_of(project: &Project, index: usize, field: DateField) -> Option<NaiveDateTime> {
    let task = project.tasks.get(index)?;
    let s = &task.scheduled;
    let calendar = || crate::effective_calendar(project, index);
    let baseline = |n: u8| task.baselines.get(n as usize).copied().flatten();
    // Levelling delays the start by elapsed time, so the start it had before
    // is that much elapsed time earlier, and the finish with it.
    let unlevelled = |at: NaiveDateTime| {
        task.leveling_delay.as_ref().map(|delay| at - Duration::minutes(delay.elapsed_minutes))
    };
    match field {
        DateField::Start | DateField::EarlyStart => Some(s.start),
        DateField::Finish | DateField::EarlyFinish => Some(s.finish),
        DateField::ActualStart => task.actual_start,
        DateField::ActualFinish => task.actual_finish,
        DateField::LateStart => Some(s.late_start),
        DateField::LateFinish => Some(s.late_finish),
        DateField::BaselineStart(n) => baseline(n).map(|b| b.start),
        DateField::BaselineFinish(n) => baseline(n).map(|b| b.finish),
        DateField::Deadline => task.deadline,
        DateField::ConstraintDate => task.constraint_date,
        DateField::PreleveledStart => unlevelled(s.start),
        DateField::PreleveledFinish => unlevelled(s.finish),
        DateField::CompleteThrough => Some(complete_through(project, index)),
        DateField::Stop => task.stop,
        DateField::Resume => task.resume,
        DateField::TotalSlack => Some(if s.total_slack_minutes > 0 { s.late_finish.max(s.finish) } else { s.finish }),
        DateField::FreeSlack => Some(if s.free_slack_minutes > 0 {
            calendar().add_minutes(s.finish, s.free_slack_minutes)
        } else {
            s.finish
        }),
        DateField::NegativeSlack => Some(if s.total_slack_minutes < 0 {
            calendar().sub_minutes(s.start, -s.total_slack_minutes)
        } else {
            s.start
        }),
    }
}

/// Project's Complete Through: the instant the task's done share of its
/// working time reaches, walking its working pieces so a split task's
/// progress skips the gap the way its bar does.
pub fn complete_through(project: &Project, index: usize) -> NaiveDateTime {
    let Some(task) = project.tasks.get(index) else {
        return NaiveDateTime::default();
    };
    if task.percent_complete >= 100 {
        return task.scheduled.finish;
    }
    let calendar = crate::effective_calendar(project, index);
    let mut left = task.completed_minutes();
    let start = task.actual_start.unwrap_or(task.scheduled.start);
    if left <= 0 {
        return start;
    }
    let pieces = crate::schedule::task_pieces(project, index);
    for (from, to) in &pieces {
        let span = calendar.work_minutes_between(*from, *to);
        if left <= span {
            return calendar.add_minutes(*from, left);
        }
        left -= span;
    }
    pieces.last().map_or_else(|| calendar.add_minutes(start, left), |(_, to)| *to)
}

// ---------------------------------------------------------------- conditions

/// What the Show For conditions are judged against besides the task.
#[derive(Debug, Clone, Copy)]
pub struct Judge {
    /// The plan's status date, or the current date when it has none: what
    /// "Late" is measured at.
    pub status: NaiveDateTime,
    /// Whether the chart is showing the critical path, which is what makes
    /// a task "Critical" to the bar styles, as Project's Critical Tasks box
    /// does.
    pub critical_shown: bool,
}

impl Judge {
    pub fn of(project: &Project, critical_shown: bool) -> Self {
        Judge { status: project.status_date.unwrap_or(project.current_date), critical_shown }
    }
}

/// The conditions the Show For column offers, in Project's spelling. Any of
/// them can be negated by writing "Not " before it.
pub const CONDITIONS: [&str; 27] = [
    "Normal",
    "Milestone",
    "Summary",
    "Project Summary",
    "Critical",
    "Noncritical",
    "Near Critical",
    "Marked",
    "Finished",
    "Not Finished",
    "In Progress",
    "Not Started",
    "Started Late",
    "Started Early",
    "Started On Time",
    "Finished Late",
    "Finished Early",
    "Finished On Time",
    "Late",
    "Split",
    "Rolled Up",
    "Active",
    "Manually Scheduled",
    "Recurring",
    "Group By Summary",
    "External Tasks",
    "Deadline",
];

/// Whether one Show For condition holds for a row.
pub fn condition_holds(project: &Project, index: usize, judge: &Judge, condition: &str) -> bool {
    let condition = condition.trim();
    if let Some(rest) = condition.strip_prefix("Not ") {
        return !condition_holds(project, index, judge, rest);
    }
    let Some(task) = project.tasks.get(index) else {
        return false;
    };
    let started = task.actual_start.is_some() || task.percent_complete > 0;
    let finished = task.percent_complete >= 100;
    let summary = project.is_summary(index);
    let baseline = task.baselines[0];
    let began = task.actual_start.unwrap_or(task.scheduled.start);
    let ended = task.actual_finish.unwrap_or(task.scheduled.finish);
    match condition {
        "Normal" => !summary,
        "Milestone" => project.is_marker(index) || task.marked_milestone,
        "Summary" => summary,
        // The project summary is a row of its own, never one of the plan's.
        "Project Summary" | "Group By Summary" => false,
        "Critical" => judge.critical_shown && crate::issues::shows_as_critical(project, index),
        "Noncritical" => !condition_holds(project, index, judge, "Critical"),
        // Not one of Project's conditions: this chart has always marked a
        // task inside the plan's near-critical slack, and only while the
        // critical path is shown, so the built-in rows need a way to say so.
        "Near Critical" => {
            judge.critical_shown && task.scheduled.near_critical && !crate::issues::shows_as_critical(project, index)
        }
        "Marked" => task.marked_milestone,
        "Finished" => finished,
        "In Progress" => started && !finished,
        "Started" => started,
        "Started Late" => started && baseline.is_some_and(|b| began > b.start),
        "Started Early" => started && baseline.is_some_and(|b| began < b.start),
        "Started On Time" => started && baseline.is_some_and(|b| began == b.start),
        "Finished Late" => finished && baseline.is_some_and(|b| ended > b.finish),
        "Finished Early" => finished && baseline.is_some_and(|b| ended < b.finish),
        "Finished On Time" => finished && baseline.is_some_and(|b| ended == b.finish),
        "Late" => is_late(project, index, judge.status),
        "Split" => task.segments.len() > 1,
        "Rolled Up" => task.rollup,
        "Active" => task.active,
        "Manually Scheduled" => task.mode == TaskMode::Manual,
        "Recurring" => task.recurrence.is_some(),
        "External Tasks" => task.subproject.is_some(),
        "Deadline" => task.deadline.is_some(),
        _ => false,
    }
}

/// Project's Late: work that should be done by the status date and is not.
/// The task's progress reaches short of the status date while its schedule
/// says it should have reached it.
pub fn is_late(project: &Project, index: usize, status: NaiveDateTime) -> bool {
    let Some(task) = project.tasks.get(index) else {
        return false;
    };
    if task.percent_complete >= 100 || project.is_summary(index) || task.scheduled.start >= status {
        return false;
    }
    let should_reach = task.scheduled.finish.min(status);
    complete_through(project, index) < should_reach
}

// ---------------------------------------------------------------- rows

/// One row of the Bar Styles dialog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarStyleRow {
    pub name: String,
    /// The conditions the row applies under, as Project's Show For column
    /// spells them: "Normal", "Critical", "Milestone", "Not Finished" and so
    /// on, all of which must hold.
    #[serde(default)]
    pub show_for: Vec<String>,
    /// The colour of the bar's middle, as `#rrggbb` or a palette token
    /// (`var(--bar)`). Empty means the theme's bar colour.
    #[serde(default)]
    pub colour: String,
    /// Which of the four bar rows within a task's row this is drawn on, 1
    /// to 4. Zero reads as 1.
    #[serde(default)]
    pub row: u8,
    #[serde(default)]
    pub from: DateField,
    #[serde(default = "finish_field")]
    pub to: DateField,
    #[serde(default)]
    pub middle: MiddleShape,
    #[serde(default)]
    pub pattern: Pattern,
    #[serde(default)]
    pub start: BarEnd,
    #[serde(default)]
    pub end: BarEnd,
    #[serde(default, skip_serializing_if = "BarText::is_empty")]
    pub text: BarText,
}

fn finish_field() -> DateField {
    DateField::Finish
}

impl Default for BarStyleRow {
    fn default() -> Self {
        BarStyleRow {
            name: String::new(),
            show_for: vec!["Normal".into()],
            colour: String::new(),
            row: 1,
            from: DateField::Start,
            to: DateField::Finish,
            middle: MiddleShape::Full,
            pattern: Pattern::Solid,
            start: BarEnd::default(),
            end: BarEnd::default(),
            text: BarText::default(),
        }
    }
}

impl BarStyleRow {
    fn new(name: &str, show_for: &[&str], from: DateField, to: DateField) -> Self {
        BarStyleRow {
            name: name.to_string(),
            show_for: show_for.iter().map(|c| c.to_string()).collect(),
            from,
            to,
            ..BarStyleRow::default()
        }
    }

    fn middle(mut self, middle: MiddleShape, pattern: Pattern, colour: &str) -> Self {
        self.middle = middle;
        self.pattern = pattern;
        self.colour = colour.to_string();
        self
    }

    fn ends(mut self, start: BarEnd, end: BarEnd) -> Self {
        self.start = start;
        self.end = end;
        self
    }

    fn on_row(mut self, row: u8) -> Self {
        self.row = row;
        self
    }

    fn right_text(mut self, field: Field) -> Self {
        self.text.right = Some(field);
        self
    }

    /// The bar row, 1 to 4.
    pub fn bar_row(&self) -> u8 {
        self.row.clamp(1, 4)
    }

    /// Whether every Show For condition holds for the row at `index`. A row
    /// with no conditions shows for nothing, as an empty Show For cell does
    /// in Project.
    pub fn applies(&self, project: &Project, index: usize, judge: &Judge) -> bool {
        !self.show_for.is_empty() && self.show_for.iter().all(|c| condition_holds(project, index, judge, c))
    }

    /// The Show For cell as Project writes it.
    pub fn show_for_text(&self) -> String {
        self.show_for.join(", ")
    }
}

/// Which Gantt view a set of bar styles belongs to. In Project every view
/// has its own Bar Styles; these are the Gantt views this build draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GanttKind {
    GanttChart,
    TrackingGantt,
    DetailGantt,
    LevelingGantt,
    MultipleBaselines,
    BarRollup,
    MilestoneRollup,
}

impl GanttKind {
    pub fn key(self) -> &'static str {
        match self {
            GanttKind::GanttChart => "Gantt Chart",
            GanttKind::TrackingGantt => "Tracking Gantt",
            GanttKind::DetailGantt => "Detail Gantt",
            GanttKind::LevelingGantt => "Leveling Gantt",
            GanttKind::MultipleBaselines => "Multiple Baselines Gantt",
            GanttKind::BarRollup => "Bar Rollup",
            GanttKind::MilestoneRollup => "Milestone Rollup",
        }
    }

    /// Whether the view rolls subtasks up onto their summary bar.
    pub fn rolls_up(self) -> bool {
        matches!(self, GanttKind::BarRollup | GanttKind::MilestoneRollup)
    }
}

/// The chart's six plan colours, as the built-in rows are coloured from, so a
/// plan that picked a palette starts its rows in that palette.
pub struct BaseColours<'a> {
    pub task: &'a str,
    pub critical: &'a str,
    pub summary: &'a str,
    pub milestone: &'a str,
    pub progress: &'a str,
    pub baseline: &'a str,
}

impl<'a> BaseColours<'a> {
    pub fn of(styles: &'a crate::model::BarStyles) -> Self {
        BaseColours {
            task: &styles.task,
            critical: &styles.critical,
            summary: &styles.summary,
            milestone: &styles.milestone,
            progress: &styles.progress,
            baseline: &styles.baseline,
        }
    }
}

/// The rows Project ships for a view, coloured from the plan's palette.
///
/// The rows follow Project 2021's own lists for these views: their names,
/// Show For conditions, From and To fields and bar rows are Project's; the
/// shapes are drawn as close to Project's as a canvas allows.
pub fn builtin(kind: GanttKind, base: &BaseColours) -> Vec<BarStyleRow> {
    use DateField as D;
    use EndShape as E;
    use MiddleShape as M;
    use Pattern as P;

    let task = || {
        BarStyleRow::new("Task", &["Normal", "Active", "Not Manually Scheduled"], D::Start, D::Finish)
            .middle(M::Full, P::Solid, base.task)
            .right_text(Field::ResourceNames)
    };
    let critical = || {
        BarStyleRow::new("Critical", &["Critical", "Active", "Not Manually Scheduled"], D::Start, D::Finish)
            .middle(M::Full, P::Solid, base.critical)
    };
    let split = || {
        BarStyleRow::new("Split", &["Normal", "Split", "Active", "Not Manually Scheduled"], D::Start, D::Finish)
            .middle(M::LineMiddle, P::Dashed, base.task)
    };
    let progress = || {
        BarStyleRow::new("Progress", &["Normal", "Active", "Not Manually Scheduled"], D::ActualStart, D::CompleteThrough)
            .middle(M::ThinMiddle, P::Solid, base.progress)
    };
    let manual = || {
        BarStyleRow::new("Manual Task", &["Normal", "Active", "Manually Scheduled"], D::Start, D::Finish)
            .middle(M::Full, P::Solid, base.task)
            .ends(BarEnd::new(E::BracketLeft, ""), BarEnd::new(E::BracketRight, ""))
            .right_text(Field::ResourceNames)
    };
    let inactive = || {
        BarStyleRow::new("Inactive Task", &["Normal", "Not Active"], D::Start, D::Finish)
            .middle(M::Full, P::Hollow, base.task)
    };
    let milestone = || {
        BarStyleRow::new("Milestone", &["Milestone", "Active", "Not Group By Summary"], D::Start, D::Start)
            .middle(M::None, P::Solid, base.milestone)
            .ends(BarEnd::new(E::Diamond, base.milestone), BarEnd::default())
            .right_text(Field::Start)
    };
    let summary = || {
        BarStyleRow::new("Summary", &["Summary", "Active", "Not Manually Scheduled"], D::Start, D::Finish)
            .middle(M::ThinTop, P::Solid, base.summary)
            .ends(BarEnd::new(E::HouseDown, base.summary), BarEnd::new(E::HouseDown, base.summary))
    };
    let manual_summary = || {
        BarStyleRow::new("Manual Summary", &["Summary", "Active", "Manually Scheduled"], D::Start, D::Finish)
            .middle(M::ThinTop, P::Hollow, base.summary)
            .ends(BarEnd::new(E::BracketLeft, base.summary), BarEnd::new(E::BracketRight, base.summary))
    };
    let deadline = || {
        BarStyleRow::new("Deadline", &["Normal", "Deadline"], D::Deadline, D::Deadline)
            .middle(M::None, P::Solid, "")
            .ends(BarEnd::new(E::ArrowDown, "#008000"), BarEnd::default())
    };
    let baseline = |n: u8, name: &str, middle: MiddleShape, colour: &str| {
        BarStyleRow::new(name, &["Normal", "Active"], D::BaselineStart(n), D::BaselineFinish(n))
            .middle(middle, P::Solid, colour)
    };
    let baseline_milestone = |n: u8, name: &str, colour: &str| {
        BarStyleRow::new(name, &["Milestone", "Active"], D::BaselineStart(n), D::BaselineStart(n))
            .middle(M::None, P::Solid, colour)
            .ends(BarEnd { shape: E::Diamond, kind: EndKind::Framed, colour: colour.to_string() }, BarEnd::default())
    };

    match kind {
        GanttKind::GanttChart | GanttKind::TrackingGantt => chart_rows(base),
        GanttKind::BarRollup | GanttKind::MilestoneRollup => {
            let mut rows = vec![task(), critical(), split(), progress(), manual(), inactive(), milestone(), summary(), manual_summary(), deadline()];
            if kind.rolls_up() {
                // The rolled-up subtasks drawn over their summary: a bar for
                // each in Bar Rollup, a marker with its date in Milestone
                // Rollup, both named, which is what those views are for.
                let rolled = if kind == GanttKind::BarRollup {
                    BarStyleRow::new("Rolled Up Task", &["Normal", "Rolled Up"], D::Start, D::Finish)
                        .middle(M::Full, P::Solid, base.task)
                } else {
                    BarStyleRow::new("Rolled Up Milestone", &["Milestone", "Rolled Up"], D::Start, D::Start)
                        .middle(M::None, P::Solid, base.milestone)
                        .ends(BarEnd::new(E::Diamond, base.milestone), BarEnd::default())
                };
                let mut rolled = rolled;
                rolled.text.top = Some(Field::Name);
                rows.push(rolled);
            }
            rows
        }
        GanttKind::DetailGantt => vec![
            critical(),
            task(),
            split(),
            progress(),
            manual(),
            milestone(),
            summary(),
            BarStyleRow::new("Slippage", &["Normal", "Active"], D::BaselineStart(0), D::Start)
                .middle(M::LineMiddle, P::Solid, base.baseline),
            BarStyleRow::new("Slack", &["Normal", "Active", "Not Summary"], D::Finish, D::TotalSlack)
                .middle(M::ThinBottom, P::Solid, "var(--slack)"),
            deadline(),
        ],
        GanttKind::LevelingGantt => vec![
            BarStyleRow::new("Preleveled Task", &["Normal", "Active"], D::PreleveledStart, D::PreleveledFinish)
                .middle(M::TopHalf, P::Solid, base.baseline),
            task().middle(M::BottomHalf, P::Solid, base.task),
            critical().middle(M::BottomHalf, P::Solid, base.critical),
            split(),
            progress(),
            BarStyleRow::new("Leveling Delay", &["Normal", "Active"], D::PreleveledStart, D::Start)
                .middle(M::LineBottom, P::Solid, base.critical),
            BarStyleRow::new("Slack", &["Normal", "Active", "Not Summary"], D::Finish, D::FreeSlack)
                .middle(M::ThinBottom, P::Solid, "var(--slack)"),
            milestone(),
            summary(),
            deadline(),
        ],
        GanttKind::MultipleBaselines => vec![
            baseline(0, "Baseline", M::TopHalf, base.baseline),
            baseline(1, "Baseline1", M::Full, "#008080").on_row(2),
            baseline(2, "Baseline2", M::Full, "#808000").on_row(3),
            baseline_milestone(0, "Baseline Milestone", base.baseline),
            baseline_milestone(1, "Baseline1 Milestone", "#008080").on_row(2),
            baseline_milestone(2, "Baseline2 Milestone", "#808000").on_row(3),
            BarStyleRow::new("Baseline Summary", &["Summary"], D::BaselineStart(0), D::BaselineFinish(0))
                .middle(M::ThinTop, P::Solid, base.summary),
            BarStyleRow::new("Baseline1 Summary", &["Summary"], D::BaselineStart(1), D::BaselineFinish(1))
                .middle(M::ThinTop, P::Solid, "#008080")
                .on_row(2),
            BarStyleRow::new("Baseline2 Summary", &["Summary"], D::BaselineStart(2), D::BaselineFinish(2))
                .middle(M::ThinTop, P::Solid, "#808000")
                .on_row(3),
        ],
    }
}

/// The Gantt Chart's and Tracking Gantt's rows: the chart as it has always
/// been drawn, written down as bar styles so Format > Bar Styles applies to
/// these views as it does to the others.
///
/// They are not Project's lists for these views. Project's Tracking Gantt
/// splits each row into a schedule half and a baseline half, and its Gantt
/// Chart draws summaries and progress its own way; a plan opened here has
/// always looked like this instead, and a plan nobody has formatted must
/// not change on opening. The baseline, slack and deadline marks, which the
/// Format tab and the task's own deadline turn on, are drawn over whatever
/// rows a view has, as before.
///
/// The colour rows exclude one another, so a task is critical, near
/// critical or neither, as the chart has always chosen. A task marked as a
/// milestone is drawn as a diamond whatever its length, as Project draws it.
fn chart_rows(base: &BaseColours) -> Vec<BarStyleRow> {
    use DateField as D;
    use EndShape as E;
    use MiddleShape as M;
    use Pattern as P;

    let bar = |name: &str, show_for: &[&str], colour: &str| {
        BarStyleRow::new(name, show_for, D::Start, D::Finish).middle(M::Full, P::Solid, colour)
    };
    // The milestone's end takes the row's colour, so a Task Path or Late
    // Tasks highlight recolours the diamond as it does a bar.
    let diamond = |name: &str, show_for: &[&str], colour: &str| {
        BarStyleRow::new(name, show_for, D::Start, D::Start)
            .middle(M::None, P::Solid, colour)
            .ends(BarEnd::new(E::Diamond, ""), BarEnd::default())
            .right_text(Field::ResourceNames)
    };
    // One colour row applies to any task, so the bar is drawn once and its
    // resources written once.
    vec![
        bar("Task", &["Normal", "Active", "Not Milestone", "Not Critical", "Not Near Critical"], base.task).right_text(Field::ResourceNames),
        bar("Near Critical", &["Normal", "Active", "Not Milestone", "Near Critical"], "var(--warn)").right_text(Field::ResourceNames),
        bar("Critical", &["Normal", "Active", "Not Milestone", "Critical"], base.critical).right_text(Field::ResourceNames),
        bar("Inactive Task", &["Normal", "Not Active", "Not Milestone"], "var(--bar-inactive)").right_text(Field::ResourceNames),
        // Progress runs from the bar's own start, as the chart has always
        // drawn it, so a task given a percentage without an actual start
        // still shows how far along it is.
        BarStyleRow::new("Progress", &["Normal", "Not Milestone"], D::Start, D::CompleteThrough).middle(M::ThinMiddle, P::Solid, base.progress),
        BarStyleRow::new("Manual Task", &["Normal", "Not Milestone", "Manually Scheduled"], D::Start, D::Finish)
            .middle(M::None, P::Solid, "")
            .ends(BarEnd::new(E::BracketLeft, "var(--bar-edge)"), BarEnd::new(E::BracketRight, "var(--bar-edge)")),
        diamond("Milestone", &["Normal", "Milestone", "Not Critical"], base.milestone),
        diamond("Critical Milestone", &["Normal", "Milestone", "Critical"], base.critical),
        BarStyleRow::new("Summary", &["Summary"], D::Start, D::Finish).middle(M::Bracket, P::Solid, base.summary),
    ]
}

// ---------------------------------------------------------------- Format Bar

/// Project's Format Bar: one task's bar drawn its own way, over whatever its
/// bar styles say. Only the parts set here are overridden.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BarFormat {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub middle: Option<MiddleShape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<Pattern>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub colour: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<BarEnd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<BarEnd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<BarText>,
}

impl BarFormat {
    pub fn is_empty(&self) -> bool {
        *self == BarFormat::default()
    }

    /// The row as this override changes it.
    pub fn over(&self, row: &BarStyleRow) -> BarStyleRow {
        let mut row = row.clone();
        if let Some(middle) = self.middle {
            row.middle = middle;
        }
        if let Some(pattern) = self.pattern {
            row.pattern = pattern;
        }
        if !self.colour.is_empty() {
            row.colour = self.colour.clone();
        }
        if let Some(start) = &self.start {
            row.start = start.clone();
        }
        if let Some(end) = &self.end {
            row.end = end.clone();
        }
        if let Some(text) = &self.text {
            row.text = text.clone();
        }
        row
    }
}

// ---------------------------------------------------------------- gridlines

/// How a gridline is drawn: Project's Type list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LineType {
    None,
    #[default]
    Solid,
    Dotted,
    Dashed,
    DenseDots,
}

impl LineType {
    pub const ALL: [LineType; 5] = [LineType::None, LineType::Solid, LineType::Dotted, LineType::Dashed, LineType::DenseDots];

    pub fn label(self) -> &'static str {
        match self {
            LineType::None => "None",
            LineType::Solid => "Solid",
            LineType::Dotted => "Dotted",
            LineType::Dashed => "Dashed",
            LineType::DenseDots => "Dense dots",
        }
    }

    /// The dash pattern a stroke of this type uses, in pixels.
    pub fn dashes(self) -> Option<&'static [f64]> {
        match self {
            LineType::Dotted => Some(&[1.0, 2.0]),
            LineType::Dashed => Some(&[4.0, 3.0]),
            LineType::DenseDots => Some(&[1.0, 1.0]),
            LineType::None | LineType::Solid => None,
        }
    }
}

/// The chart lines the Gridlines dialog sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum GridLine {
    GanttRows,
    BarRows,
    TopTierColumns,
    MiddleTierColumns,
    BottomTierColumns,
    CurrentDate,
    StatusDate,
    ProjectStart,
    ProjectFinish,
}

impl GridLine {
    pub const ALL: [GridLine; 9] = [
        GridLine::GanttRows,
        GridLine::BarRows,
        GridLine::TopTierColumns,
        GridLine::MiddleTierColumns,
        GridLine::BottomTierColumns,
        GridLine::CurrentDate,
        GridLine::StatusDate,
        GridLine::ProjectStart,
        GridLine::ProjectFinish,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GridLine::GanttRows => "Gantt Rows",
            GridLine::BarRows => "Bar Rows",
            GridLine::TopTierColumns => "Top Tier Column",
            GridLine::MiddleTierColumns => "Middle Tier Column",
            GridLine::BottomTierColumns => "Bottom Tier Column",
            GridLine::CurrentDate => "Current Date",
            GridLine::StatusDate => "Status Date",
            GridLine::ProjectStart => "Project Start",
            GridLine::ProjectFinish => "Project Finish",
        }
    }

    /// Whether the line runs across the rows and so can be drawn at an
    /// interval (every second, third, fourth row or column).
    pub fn has_interval(self) -> bool {
        matches!(self, GridLine::GanttRows | GridLine::BarRows | GridLine::BottomTierColumns)
    }

    /// How the chart drew this line before the dialog existed, which is what
    /// a plan that has not set it still gets.
    pub fn default_spec(self) -> LineSpec {
        let normal = |kind| LineSpec { kind, colour: String::new(), interval: 0, interval_kind: LineType::Solid, interval_colour: String::new() };
        match self {
            GridLine::GanttRows | GridLine::BottomTierColumns | GridLine::StatusDate => normal(LineType::Solid),
            GridLine::CurrentDate => normal(LineType::Dashed),
            GridLine::BarRows | GridLine::TopTierColumns | GridLine::MiddleTierColumns | GridLine::ProjectStart | GridLine::ProjectFinish => {
                normal(LineType::None)
            }
        }
    }
}

/// One line of the Gridlines dialog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineSpec {
    #[serde(default)]
    pub kind: LineType,
    /// Empty means the theme's colour for that line.
    #[serde(default)]
    pub colour: String,
    /// Draw every n-th line differently; 0 for none.
    #[serde(default)]
    pub interval: u8,
    #[serde(default)]
    pub interval_kind: LineType,
    #[serde(default)]
    pub interval_colour: String,
}

impl LineSpec {
    /// The type and colour the n-th line (counted from 1) is drawn with.
    pub fn at(&self, n: usize) -> (LineType, &str) {
        if self.interval >= 2 && n > 0 && n.is_multiple_of(self.interval as usize) {
            (self.interval_kind, &self.interval_colour)
        } else {
            (self.kind, &self.colour)
        }
    }
}

/// The lines the planner has set; a line not here is drawn as it always was.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Gridlines {
    #[serde(default)]
    pub lines: BTreeMap<GridLine, LineSpec>,
}

impl Gridlines {
    pub fn is_default(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn spec(&self, line: GridLine) -> LineSpec {
        self.lines.get(&line).cloned().unwrap_or_else(|| line.default_spec())
    }
}

// ---------------------------------------------------------------- layout

/// How dependency arrows are drawn: the three choices of Project's Layout
/// dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LinkStyle {
    #[default]
    Elbow,
    Straight,
    Hidden,
}

/// The Layout dialog's bar options that are kept with the plan.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct GanttLayout {
    #[serde(default)]
    pub link_style: LinkStyle,
    /// Bar height in points, Project's 6 to 24; 0 for the chart's own.
    #[serde(default)]
    pub bar_height: u8,
    /// The chrono pattern dates on bars are written in; empty for the
    /// plan's own date format.
    #[serde(default)]
    pub date_format: String,
    /// Project's Always Roll Up Gantt Bars.
    #[serde(default)]
    pub always_roll_up: bool,
    /// Project's Show Bar Splits, inverted so the default is Project's (on).
    #[serde(default)]
    pub hide_splits: bool,
}

impl GanttLayout {
    pub fn is_default(&self) -> bool {
        *self == GanttLayout::default()
    }

    /// Bar heights Project offers.
    pub const HEIGHTS: [u8; 7] = [6, 8, 10, 12, 14, 18, 24];
}

// ---------------------------------------------------------------- show options

/// The Format tab's Bar Styles check boxes and pickers that are not rows of
/// their own: Late Tasks, Slippage, which baseline is drawn, and the Task
/// Path highlights.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ShowOptions {
    #[serde(default)]
    pub late_tasks: bool,
    #[serde(default)]
    pub slippage: bool,
    /// The baseline the Baseline picker draws, 0 to 10.
    #[serde(default)]
    pub baseline: u8,
    #[serde(default, skip_serializing_if = "TaskPath::is_none")]
    pub task_path: TaskPath,
    /// Format > Show/Hide > Summary Tasks, unticked: the summary rows are
    /// left out of the table and the chart, and every subtask shows.
    #[serde(default)]
    pub hide_summary_tasks: bool,
}

impl ShowOptions {
    pub fn is_default(&self) -> bool {
        *self == ShowOptions::default()
    }
}

// ---------------------------------------------------------------- library

/// Everything the chart is formatted with, stored on the plan.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BarStyleLibrary {
    /// The Gantt Chart's own rows. Empty means its built-in rows.
    #[serde(default)]
    pub rows: Vec<BarStyleRow>,
    /// The other Gantt views' rows, by `GanttKind::key`. A view not here
    /// draws with Project's rows for it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub views: BTreeMap<String, Vec<BarStyleRow>>,
    /// Format Bar overrides, by task.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bars: BTreeMap<TaskId, BarFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timescale: Option<Timescale>,
    #[serde(default, skip_serializing_if = "Gridlines::is_default")]
    pub gridlines: Gridlines,
    #[serde(default, skip_serializing_if = "ProgressLines::is_default")]
    pub progress: ProgressLines,
    #[serde(default, skip_serializing_if = "GanttLayout::is_default")]
    pub layout: GanttLayout,
    #[serde(default, skip_serializing_if = "ShowOptions::is_default")]
    pub show: ShowOptions,
}

impl BarStyleLibrary {
    /// Whether nothing has been defined, so a saved plan need not carry it.
    pub fn is_empty(&self) -> bool {
        *self == BarStyleLibrary::default()
    }

    /// The rows the planner set for a view, if any.
    pub fn rows_for(&self, kind: GanttKind) -> Option<&[BarStyleRow]> {
        let rows = match kind {
            GanttKind::GanttChart => &self.rows,
            other => self.views.get(other.key())?,
        };
        (!rows.is_empty()).then_some(rows.as_slice())
    }

    /// Set a view's rows. An empty list goes back to Project's rows.
    pub fn set_rows(&mut self, kind: GanttKind, rows: Vec<BarStyleRow>) {
        match kind {
            GanttKind::GanttChart => self.rows = rows,
            other if rows.is_empty() => {
                self.views.remove(other.key());
            }
            other => {
                self.views.insert(other.key().to_string(), rows);
            }
        }
    }

    /// The rows a view draws with: the planner's, or Project's.
    pub fn effective_rows(&self, kind: GanttKind, base: &BaseColours) -> Vec<BarStyleRow> {
        self.rows_for(kind).map_or_else(|| builtin(kind, base), <[BarStyleRow]>::to_vec)
    }
}

/// The rows that draw for one task, in the order they are drawn, with the
/// task's Format Bar override laid over each.
pub fn styles_for<'a>(
    library: &BarStyleLibrary,
    rows: &'a [BarStyleRow],
    project: &Project,
    index: usize,
    judge: &Judge,
) -> Vec<std::borrow::Cow<'a, BarStyleRow>> {
    let over = project.tasks.get(index).and_then(|t| library.bars.get(&t.id));
    rows.iter()
        .filter(|row| row.applies(project, index, judge))
        .map(|row| match over {
            Some(format) => std::borrow::Cow::Owned(format.over(row)),
            None => std::borrow::Cow::Borrowed(row),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Baseline;
    use chrono::NaiveDate;

    fn at(d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 3, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    /// A small plan, scheduled: a summary over a task and a milestone.
    pub(super) fn plan() -> Project {
        let mut p = Project::blank(at(2, 8));
        let phase = p.push_task("Phase", 480);
        let work = p.push_task("Work", 5 * 480);
        let done = p.push_task("Done", 0);
        for task in &mut p.tasks[1..] {
            task.outline_level = 1;
        }
        p.links.push(crate::model::Link { predecessor: work, successor: done, ..Default::default() });
        let _ = phase;
        crate::schedule::schedule(&mut p).expect("schedules");
        p
    }

    fn judge(p: &Project) -> Judge {
        Judge::of(p, true)
    }

    #[test]
    fn an_empty_library_is_left_out_and_defaults_to_the_built_in_rows() {
        let library = BarStyleLibrary::default();
        assert!(library.is_empty());
        assert!(library.rows_for(GanttKind::DetailGantt).is_none());
        let styles = crate::model::BarStyles::default();
        let rows = library.effective_rows(GanttKind::DetailGantt, &BaseColours::of(&styles));
        assert!(rows.iter().any(|r| r.name == "Slippage" && r.from == DateField::BaselineStart(0) && r.to == DateField::Start));
        assert!(rows.iter().any(|r| r.name == "Slack" && r.from == DateField::Finish && r.to == DateField::TotalSlack));
    }

    #[test]
    fn show_for_needs_every_condition_and_reads_not() {
        let p = plan();
        let j = judge(&p);
        assert!(condition_holds(&p, 0, &j, "Summary"));
        assert!(!condition_holds(&p, 0, &j, "Normal"));
        assert!(condition_holds(&p, 1, &j, "Normal"));
        assert!(condition_holds(&p, 1, &j, "Not Started"));
        assert!(condition_holds(&p, 1, &j, "Not Finished"));
        assert!(condition_holds(&p, 2, &j, "Milestone"));
        assert!(!condition_holds(&p, 1, &j, "Milestone"));
        assert!(condition_holds(&p, 1, &j, "Not Manually Scheduled"));
        let row = BarStyleRow::new("x", &["Normal", "Not Milestone"], DateField::Start, DateField::Finish);
        assert!(row.applies(&p, 1, &j));
        assert!(!row.applies(&p, 0, &j));
        // An empty Show For shows for nothing.
        let none = BarStyleRow { show_for: Vec::new(), ..row };
        assert!(!none.applies(&p, 1, &j));
    }

    #[test]
    fn critical_follows_the_critical_tasks_switch() {
        let p = plan();
        assert!(p.tasks[1].scheduled.critical);
        assert!(condition_holds(&p, 1, &Judge::of(&p, true), "Critical"));
        assert!(!condition_holds(&p, 1, &Judge::of(&p, false), "Critical"));
        assert!(condition_holds(&p, 1, &Judge::of(&p, false), "Noncritical"));
    }

    #[test]
    fn started_and_finished_late_are_against_baseline_zero() {
        let mut p = plan();
        let base = Baseline { start: at(2, 8), finish: at(6, 17), duration_minutes: 2400, work_minutes: 0, cost: 0.0 };
        p.tasks[1].baselines[0] = Some(base);
        p.tasks[1].actual_start = Some(at(3, 8));
        p.tasks[1].percent_complete = 100;
        p.tasks[1].actual_finish = Some(at(9, 17));
        let j = judge(&p);
        assert!(condition_holds(&p, 1, &j, "Started Late"));
        assert!(condition_holds(&p, 1, &j, "Finished Late"));
        assert!(!condition_holds(&p, 1, &j, "Started On Time"));
        // Without a baseline there is nothing to be late against.
        p.tasks[1].baselines[0] = None;
        assert!(!condition_holds(&p, 1, &j, "Started Late"));
    }

    #[test]
    fn complete_through_walks_the_done_share_of_working_time() {
        let mut p = plan();
        p.tasks[1].percent_complete = 40;
        // Five days of work starting Monday 2 March at 08:00, 40% is two
        // working days, which ends at 17:00 on Tuesday.
        assert_eq!(complete_through(&p, 1), at(3, 17));
        p.tasks[1].percent_complete = 0;
        assert_eq!(complete_through(&p, 1), at(2, 8));
        p.tasks[1].percent_complete = 100;
        assert_eq!(complete_through(&p, 1), p.tasks[1].scheduled.finish);
    }

    #[test]
    fn a_task_short_of_the_status_date_is_late() {
        let mut p = plan();
        p.status_date = Some(at(4, 17));
        p.tasks[1].percent_complete = 20;
        assert!(is_late(&p, 1, at(4, 17)));
        p.tasks[1].percent_complete = 60;
        assert!(!is_late(&p, 1, at(4, 17)));
        // Not due to have started yet.
        assert!(!is_late(&p, 1, at(2, 8)));
    }

    #[test]
    fn dates_a_bar_cannot_have_draw_nothing() {
        let p = plan();
        assert_eq!(date_of(&p, 1, DateField::BaselineStart(0)), None);
        assert_eq!(date_of(&p, 1, DateField::PreleveledStart), None);
        assert_eq!(date_of(&p, 1, DateField::Start), Some(p.tasks[1].scheduled.start));
    }

    #[test]
    fn a_levelled_task_was_its_delay_earlier_before_levelling() {
        let mut p = plan();
        p.tasks[1].leveling_delay = Some(crate::leveling::LevelingDelay {
            elapsed_minutes: 2 * 1440,
            prior_constraint: crate::model::ConstraintType::AsSoonAsPossible,
            prior_constraint_date: None,
            prior_segments: Vec::new(),
            assignment_delays: Vec::new(),
        });
        let start = p.tasks[1].scheduled.start;
        assert_eq!(date_of(&p, 1, DateField::PreleveledStart), Some(start - Duration::days(2)));
    }

    #[test]
    fn a_format_bar_override_changes_only_what_it_sets() {
        let p = plan();
        let mut library = BarStyleLibrary::default();
        library.bars.insert(p.tasks[1].id, BarFormat { colour: "#ff0000".into(), ..BarFormat::default() });
        let rows = vec![BarStyleRow::new("Task", &["Normal"], DateField::Start, DateField::Finish)];
        let drawn = styles_for(&library, &rows, &p, 1, &judge(&p));
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].colour, "#ff0000");
        assert_eq!(drawn[0].middle, MiddleShape::Full);
        assert!(!library.is_empty());
    }

    #[test]
    fn a_library_round_trips_and_an_old_one_reads() {
        let mut library = BarStyleLibrary::default();
        library.set_rows(GanttKind::DetailGantt, vec![BarStyleRow::default()]);
        library.gridlines.lines.insert(GridLine::GanttRows, GridLine::GanttRows.default_spec());
        let text = serde_json::to_string(&library).unwrap();
        let back: BarStyleLibrary = serde_json::from_str(&text).unwrap();
        assert_eq!(back, library);
        // What Package 0 wrote: a name, conditions and a colour.
        let old: BarStyleRow = serde_json::from_str(r##"{"name":"Task","show_for":["Normal"],"colour":"#112233"}"##).unwrap();
        assert_eq!(old.from, DateField::Start);
        assert_eq!(old.to, DateField::Finish);
        assert_eq!(old.bar_row(), 1);
        library.set_rows(GanttKind::DetailGantt, Vec::new());
        assert!(library.rows_for(GanttKind::DetailGantt).is_none());
    }

    #[test]
    fn a_gridline_interval_restyles_every_nth_line() {
        let spec = LineSpec { kind: LineType::Solid, colour: String::new(), interval: 3, interval_kind: LineType::Dashed, interval_colour: "#ff0000".into() };
        assert_eq!(spec.at(1).0, LineType::Solid);
        assert_eq!(spec.at(3), (LineType::Dashed, "#ff0000"));
        assert_eq!(spec.at(6).0, LineType::Dashed);
    }
}

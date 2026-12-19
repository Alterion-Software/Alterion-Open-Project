//! Title bar, Quick Access Toolbar, tab strip and the ribbon itself.
//!
//! Group and command names follow Microsoft Project 2021 so the muscle memory
//! carries over, minus the commands that only make sense against Microsoft's
//! own services. Every button drawn with a caret opens a real menu.
//!
//! PORT: from dioxus-ref/src/ribbon.rs. The window chrome the old title bar
//! carried (drag region, window buttons, refusing a close) lives in `chrome`.

use std::rc::Rc;

use aop_core::draw::ShapeKind;
use aop_core::leveling::LevelScope;
use aop_core::textstyle::Emphasis;
use aop_core::TaskMode;
use gpui::{
    AnyElement, App, BoxShadow, Context, Entity, Focusable, Hsla, MouseButton, Pixels, Point,
    SharedString, Stateful, Window, div, point, prelude::*, px, relative,
};

use alterion_shell::ribbon::{
    Kit, LARGE, RibbonFrame, RibbonHost, RibbonView, SMALL, col, glyph_slot, qat_button, row,
    small_shell, title_bar_with,
};

use crate::controls::{Choice, MenuOption, Select, TextInput, TextInputEvent, Tooltip};
use crate::fontlist::FontBox;
use crate::keymap::Action;
use crate::state::{
    AppState, BackstagePage, Dialog, Edit, PaneFocus, QatCommand, RibbonTab, ViewKind, Zoom,
};
use crate::theme::{ActiveTheme, Colours, text};
use crate::workspace::{Shared, run_action};

/// The plan, as the ribbon's commands are handed it. A newtype so the shell's
/// [`RibbonHost`] can be implemented on it, and a `Deref` so a command reads
/// and edits the plan exactly as it would through the entity itself.
#[derive(Clone)]
pub struct Plan(pub Entity<AppState>);

impl std::ops::Deref for Plan {
    type Target = Entity<AppState>;

    fn deref(&self) -> &Entity<AppState> {
        &self.0
    }
}

impl RibbonHost for Plan {
    type Tab = RibbonTab;

    fn tabs(&self) -> &'static [RibbonTab] {
        #[cfg(target_family = "wasm")]
        return crate::web::ribbon_tabs();
        #[cfg(not(target_family = "wasm"))]
        &RibbonTab::ORDER
    }

    fn label(&self, tab: RibbonTab) -> &'static str {
        tab.label()
    }

    fn current(&self, cx: &App) -> RibbonTab {
        self.0.read(cx).tab
    }

    fn select(&self, tab: RibbonTab, cx: &mut App) {
        self.0.edit(cx, |s| s.tab = tab);
    }

    fn collapsed(&self, cx: &App) -> bool {
        self.0.read(cx).ribbon_collapsed
    }

    fn set_collapsed(&self, collapsed: bool, cx: &mut App) {
        self.0.edit(cx, |s| s.ribbon_collapsed = collapsed);
    }

    fn open_file_menu(&self, cx: &mut App) {
        self.0.edit(cx, |s| s.backstage = Some(BackstagePage::Info));
    }

    fn contextual(&self) -> Option<RibbonTab> {
        Some(RibbonTab::Format)
    }

    // The contextual tools belong to the chart. With the table taking the
    // whole window there is no chart to format, so the banner and its tab go
    // with it, the way Office drops a contextual tab when its object is not in
    // view.
    fn contextual_banner(&self, cx: &App) -> Option<SharedString> {
        let s = self.0.read(cx);
        (!s.view.has_chart() || s.pane_focus != PaneFocus::TableOnly).then(|| s.view.tools_label().into())
    }
}

/// A command that is one `AppState` method, the shape most of the ribbon is.
fn act(f: impl Fn(&mut AppState) + 'static) -> impl Fn(&Plan, &mut Window, &mut App) + 'static {
    move |state: &Plan, _: &mut Window, cx: &mut App| state.edit(cx, |s| f(s))
}

/// A command the keyboard also has, run the way the keyboard runs it, so the
/// button and the shortcut cannot drift apart.
fn run(action: Action) -> impl Fn(&Plan, &mut Window, &mut App) + 'static {
    move |state: &Plan, _: &mut Window, cx: &mut App| run_action(state, action, cx)
}

// ------------------------------------------------------------ view menus

/// The plan's own view definitions that say "Show in menu", for the task or
/// the resource side, each picked by name. A definition that only restyles
/// a built-in view and keeps its name is that view's row already.
fn defined_views(s: &AppState, resources: bool) -> Vec<MenuOption> {
    let rows: Vec<MenuOption> = s
        .project
        .tables
        .views
        .iter()
        .filter(|v| v.show_in_menu && crate::dialogs::tables::view_kind(&v.name).is_none())
        .filter(|v| {
            crate::dialogs::tables::view_kind(&v.screen)
                .is_some_and(|kind| crate::views::forms::is_resource_view(kind) == resources)
        })
        .map(|v| MenuOption::new("other-views", &v.name, &format!("view:{}", v.name)))
        .collect();
    if rows.is_empty() {
        return rows;
    }
    std::iter::once(MenuOption::separator()).chain(rows).collect()
}

/// A view menu with the plan's own views above More Views.
fn with_defined(mut options: Vec<MenuOption>, s: &AppState, resources: bool) -> Vec<MenuOption> {
    let more = options.pop();
    let separator = options.pop();
    options.extend(defined_views(s, resources));
    options.extend(separator);
    options.extend(more);
    options
}

fn task_view_options() -> Vec<MenuOption> {
    vec![
        MenuOption::new("gantt", "Gantt Chart", "GanttChart"),
        MenuOption::new("tracking-gantt", "Tracking Gantt", "TrackingGantt"),
        MenuOption::new("task-usage", "Task Usage", "TaskUsage"),
        MenuOption::new("network", "Network Diagram", "NetworkDiagram"),
        MenuOption::new("calendar", "Calendar", "CalendarView"),
        MenuOption::new("task-sheet", "Task Sheet", "TaskSheet"),
        MenuOption::separator(),
        MenuOption::new("team-planner", "Team Planner", "TeamPlanner"),
        MenuOption::new("resource-sheet", "Resource Sheet", "ResourceSheet"),
        MenuOption::new("resource-usage", "Resource Usage", "ResourceUsage"),
        MenuOption::separator(),
        MenuOption::new("burndown", "Burndown", "Burndown"),
        MenuOption::new("burnup", "Burnup", "Burnup"),
        MenuOption::new("velocity", "Velocity", "Velocity"),
        MenuOption::new("critical-path", "Critical path", "CriticalPath"),
        MenuOption::separator(),
        MenuOption::new("gantt", "Detail Gantt", "DetailGantt"),
        MenuOption::new("level", "Leveling Gantt", "LevelingGantt"),
        MenuOption::new("baseline", "Multiple Baselines Gantt", "MultipleBaselinesGantt"),
        MenuOption::new("summary", "Bar Rollup", "BarRollup"),
        MenuOption::new("milestone", "Milestone Rollup", "MilestoneRollup"),
        MenuOption::new("network", "Descriptive Network Diagram", "DescriptiveNetwork"),
        MenuOption::new("links-between", "Relationship Diagram", "RelationshipDiagram"),
        MenuOption::new("information", "Task Form", "TaskForm"),
        MenuOption::new("details-pane", "Task Entry", "TaskEntry"),
        MenuOption::separator(),
        MenuOption::new("other-views", "More Views...", "more-views"),
    ]
}

/// View > Macros: start or stop the recorder, then the plan's macros, each
/// run by picking it, as Project's Macros list runs the one picked.
fn macro_options(s: &AppState) -> Vec<MenuOption> {
    let mut options = vec![MenuOption::new("macros", "View Macros...", "view")];
    if s.is_recording() {
        options.push(MenuOption::new("clear", "Stop Recording", "stop"));
        options.push(if s.recording_paused {
            MenuOption::new("macros", "Resume Recording", "pause")
        } else {
            MenuOption::new("macros", "Pause Recording", "pause")
        });
    } else {
        options.push(MenuOption::new("macros", "Record New Macro", "record"));
    }
    let names = s.macro_names();
    if !names.is_empty() {
        options.push(MenuOption::separator());
        options.extend(
            names.iter().enumerate().map(|(index, name)| MenuOption::new("macros", &format!("Run {name}"), &index.to_string())),
        );
    }
    options.push(MenuOption::separator());
    options.push(MenuOption::new("settings", "Macro Security...", "security"));
    options
}

fn resource_view_options() -> Vec<MenuOption> {
    vec![
        MenuOption::new("team-planner", "Team Planner", "TeamPlanner"),
        MenuOption::new("resource-sheet", "Resource Sheet", "ResourceSheet"),
        MenuOption::new("resource-usage", "Resource Usage", "ResourceUsage"),
        MenuOption::new("report-costs", "Resource Graph", "ResourceGraph"),
        MenuOption::new("information", "Resource Form", "ResourceForm"),
        MenuOption::new("details-pane", "Resource Allocation", "ResourceAllocation"),
        MenuOption::separator(),
        MenuOption::new("gantt", "Gantt Chart", "GanttChart"),
        MenuOption::separator(),
        MenuOption::new("other-views", "More Views...", "more-views"),
    ]
}

fn view_from(value: &str) -> Option<ViewKind> {
    Some(match value {
        "GanttChart" => ViewKind::GanttChart,
        "TrackingGantt" => ViewKind::TrackingGantt,
        "TaskSheet" => ViewKind::TaskSheet,
        "TaskUsage" => ViewKind::TaskUsage,
        "NetworkDiagram" => ViewKind::NetworkDiagram,
        "CalendarView" => ViewKind::CalendarView,
        "ResourceSheet" => ViewKind::ResourceSheet,
        "ResourceUsage" => ViewKind::ResourceUsage,
        "TeamPlanner" => ViewKind::TeamPlanner,
        "Burndown" => ViewKind::Burndown,
        "Burnup" => ViewKind::Burnup,
        "Velocity" => ViewKind::Velocity,
        "CriticalPath" => ViewKind::CriticalPath,
        "Report" => ViewKind::Report,
        "DetailGantt" => ViewKind::DetailGantt,
        "LevelingGantt" => ViewKind::LevelingGantt,
        "MultipleBaselinesGantt" => ViewKind::MultipleBaselinesGantt,
        "BarRollup" => ViewKind::BarRollup,
        "MilestoneRollup" => ViewKind::MilestoneRollup,
        "ResourceGraph" => ViewKind::ResourceGraph,
        "DescriptiveNetwork" => ViewKind::DescriptiveNetwork,
        "RelationshipDiagram" => ViewKind::RelationshipDiagram,
        "TaskForm" => ViewKind::TaskForm,
        "ResourceForm" => ViewKind::ResourceForm,
        "TaskEntry" => ViewKind::TaskEntry,
        "ResourceAllocation" => ViewKind::ResourceAllocation,
        _ => return None,
    })
}

/// A menu whose every row names a view, which is most of them. More Views
/// is the one row that is not a view.
fn pick_view(state: &Entity<AppState>, value: &str, cx: &mut App) {
    if value == "more-views" {
        state.edit(cx, |s| s.dialog = Some(Dialog::Views));
    } else if let Some(name) = value.strip_prefix("view:") {
        let name = name.to_string();
        state.edit(cx, |s| s.apply_view(&name));
    } else if let Some(kind) = view_from(value) {
        state.edit(cx, |s| s.view = kind);
    }
}

/// The title bar along the top of the window: the Quick Access Toolbar, the
/// document's name, and the window buttons.
pub struct TitleBar {
    shared: Shared,
}

impl TitleBar {
    pub fn new(shared: &Shared, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { shared: shared.clone() }
    }
}

impl Render for TitleBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let state = self.shared.state.clone();
        let (title, can_undo, can_redo, has_selection, qat, cannot_sync, live_on) = {
            let s = state.read(cx);
            (
                s.document_title(),
                s.can_undo(),
                s.can_redo(),
                !s.selection.is_empty(),
                s.qat.clone(),
                // Why sharing cannot be pressed, when it cannot. Read here
                // rather than inside the loop so a toolbar of eight buttons
                // asks once.
                s.sync_blocked(),
                s.live.is_some(),
            )
        };

        // Identified by position rather than by command. Reordering the
        // toolbar in the customise dialog is then a change of what each slot
        // holds, which is what it is, and never a move of one element to
        // another place in the tree.
        let buttons: Vec<AnyElement> = qat
            .iter()
            .copied()
            .enumerate()
            .map(|(slot, command)| {
                let enabled = match command {
                    QatCommand::Undo => can_undo,
                    QatCommand::Redo => can_redo,
                    QatCommand::Link | QatCommand::Unlink | QatCommand::TaskInformation => {
                        has_selection
                    }
                    // Turning it on needs a server and a sign in. Copying the
                    // link while it is already on needs neither, so a running
                    // session is never gated.
                    QatCommand::Collaborate => cannot_sync.is_none() || live_on,
                    _ => true,
                };
                // One button that does two things has to say which one it
                // will do next, or it is a button nobody can predict. It is
                // icon sized, so the tooltip is where its words fit, and the
                // reason it is grey goes in the same place rather than nowhere.
                let tip = match (command, live_on, &cannot_sync) {
                    (QatCommand::Collaborate, true, _) => {
                        "Copy the link to this plan again (live editing is already on)".to_string()
                    }
                    (QatCommand::Collaborate, false, Some(why)) => format!("Collaborate: {why}"),
                    (QatCommand::Collaborate, false, None) => {
                        "Start live editing and copy the link to this plan".to_string()
                    }
                    _ => command.label().to_string(),
                };
                let state = state.clone();
                qat_button(("qat", slot), crate::icons::icon(command.glyph(), 15.0, cx), &c)
                    .tooltip(Tooltip::text(tip))
                    .map(|b| {
                        if enabled {
                            b.on_click(move |_, _, cx| run_qat(&state, command, cx))
                        } else {
                            b.opacity(0.32)
                        }
                    })
                    .into_any_element()
            })
            .collect();

        let customise = {
            let state = state.clone();
            qat_button(
                "qat-customise",
                crate::icons::icon("caret-down", 12.0, cx).text_color(c.ink_soft),
                &c,
            )
            .tooltip(Tooltip::text("Customize Quick Access Toolbar"))
            .on_click(move |_, _, cx| state.edit(cx, |s| s.dialog = Some(Dialog::CustomizeQat)))
        };
        let ai_chip = state.read(cx).ai_connected.then(|| ai_chip(&state, &c).into_any_element());

        let mut quick = buttons;
        quick.push(div().w(px(1.0)).h(px(15.0)).mx(px(4.0)).bg(c.line).into_any_element());
        quick.push(customise.into_any_element());
        title_bar_with(
            title,
            quick,
            ai_chip.into_iter().collect(),
            crate::workspace::guarded_quit(&state),
            window,
            cx,
        )
    }
}

/// The "AI connected" chip: on screen for as long as an assistant may read
/// and edit the plan, so that is never true without the planner being able
/// to see it. A click offers to disconnect.
fn ai_chip(state: &Entity<AppState>, c: &Colours) -> Stateful<gpui::Div> {
    let state = state.clone();
    let (hover, accent) = (c.hover, c.accent);
    div()
        .id("ai-connected")
        .flex_none()
        .mr(px(8.0))
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(accent)
        .text_color(accent)
        .text_size(px(11.0))
        .hover(move |s| s.bg(hover))
        .child("AI connected")
        .tooltip(Tooltip::text("An AI assistant can read and edit this plan. Click to disconnect it."))
        .on_click(move |_, _, cx| state.edit(cx, |s| s.dialog = Some(Dialog::AiSession)))
}

/// Run whatever a Quick Access Toolbar button stands for.
///
/// The commands the keyboard also has go through `run_action`, so a toolbar
/// button, a ribbon button and a shortcut are the same thing.
pub fn run_qat(state: &Entity<AppState>, command: QatCommand, cx: &mut App) {
    match command {
        QatCommand::New => run_action(state, Action::New, cx),
        QatCommand::Open => run_action(state, Action::Open, cx),
        QatCommand::Save => run_action(state, Action::Save, cx),
        QatCommand::Print => run_action(state, Action::Print, cx),
        QatCommand::Export => run_action(state, Action::Export, cx),
        QatCommand::Undo => run_action(state, Action::Undo, cx),
        QatCommand::Redo => run_action(state, Action::Redo, cx),
        QatCommand::Link => run_action(state, Action::Link, cx),
        QatCommand::Unlink => run_action(state, Action::Unlink, cx),
        QatCommand::TaskInformation => run_action(state, Action::TaskInformation, cx),
        QatCommand::AssignResources => run_action(state, Action::AssignResources, cx),
        QatCommand::ProjectInformation => run_action(state, Action::ProjectInformation, cx),
        QatCommand::SetBaseline => run_action(state, Action::SetBaseline, cx),
        QatCommand::ScrollToTask => run_action(state, Action::ScrollToTask, cx),
        QatCommand::ZoomIn => run_action(state, Action::ZoomIn, cx),
        QatCommand::ZoomOut => run_action(state, Action::ZoomOut, cx),
        QatCommand::Cloud => state.edit(cx, |s| s.sync_open = !s.sync_open),
        QatCommand::Collaborate => crate::collaborate::share(state, cx),
    }
}

/// Open one person's details, on the tab that was asked for.
///
/// Falls back to the first resource when nothing is selected, because the
/// button is on a resource tab and doing nothing at all reads as broken.
fn open_resource_information(state: &Entity<AppState>, tab: usize, cx: &mut App) {
    state.edit(cx, |s| {
        let row = s
            .selected_resource
            .or(if s.project.resources.is_empty() { None } else { Some(0) });
        match row {
            Some(row) => {
                s.view = ViewKind::ResourceSheet;
                s.selected_resource = Some(row);
                s.dialog = Some(Dialog::ResourceInformation { row, tab });
            }
            None => {
                s.status =
                    "There are no resources yet. Add one on the Resource Sheet first.".to_string()
            }
        }
    });
}

// ---------------------------------------------------------------- ribbon

const FONT_SIZES: [&str; 8] = ["8", "9", "10", "11", "12", "14", "16", "18"];

/// The tab strip and the ribbon body beneath it.
pub struct Ribbon {
    shared: Shared,
    /// The plan, as the ribbon's commands take it.
    plan: Plan,
    /// The shell's ribbon state: which caret menu is open, and whether the
    /// collapsed ribbon is peeking.
    frame: RibbonFrame,
    /// The colour picker under Background Color (`true`) or Font Color.
    colour: Option<(bool, Point<Pixels>)>,
    /// Where the size box's list drops from, when it is dropped.
    sizes: Option<Point<Pixels>>,
    family: Entity<FontBox>,
    size: Entity<TextInput>,
    /// What the size box last applied, so leaving it without typing anything
    /// does not reapply a size to the selection.
    applied_size: String,
}

impl Ribbon {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let family = {
            let (read, recent, write) = (shared.state.clone(), shared.state.clone(), shared.state.clone());
            let sources = crate::fontlist::Sources {
                current: Box::new(move |cx| read.read(cx).current_row_family()),
                // A plan has no theme to take fonts from.
                theme: Box::new(|_| Vec::new()),
                recent: Box::new(move |cx| recent.read(cx).recent_fonts.clone()),
                pick: Box::new(move |family, cx| {
                    let family = family.to_string();
                    write.edit(cx, |s| {
                        s.remember_font(&family);
                        s.set_row_font(Some(family), None);
                    });
                }),
            };
            cx.new(|cx| FontBox::new((116.0, 24.0), sources, window, cx))
        };
        let size = cx.new(|cx| {
            let mut input = TextInput::new("Size", cx).bare();
            input.set_text("11", cx);
            input
        });
        cx.subscribe_in(&size, window, |this, _, event, window, cx| this.size_event(*event, window, cx))
            .detach();
        let size_focus = size.read(cx).focus_handle(cx);
        // Leaving the box applies what is in it, as the old field did on blur.
        cx.on_blur(&size_focus, window, |this, _, cx| this.apply_size(cx)).detach();
        Self {
            shared: shared.clone(),
            plan: Plan(shared.state.clone()),
            frame: RibbonFrame::default(),
            colour: None,
            sizes: None,
            family,
            size,
            applied_size: "11".into(),
        }
    }

    fn size_event(&mut self, event: TextInputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TextInputEvent::Submit => {
                self.apply_size(cx);
                self.sizes = None;
                cx.notify();
            }
            // Typing narrows the list while it is open.
            TextInputEvent::Changed => cx.notify(),
            TextInputEvent::Cancel => {
                let was = self.applied_size.clone();
                self.size.update(cx, |input, cx| input.set_text(was, cx));
                self.sizes = None;
                // Back to the plan, so the next key is a shortcut again.
                window.blur(cx);
                cx.notify();
            }
            TextInputEvent::Leave(_)
            | TextInputEvent::SubmitBack
            | TextInputEvent::SubmitEverywhere
            | TextInputEvent::Tab { .. } => {}
        }
    }

    /// Apply what the size box holds to the selected rows, if it changed since
    /// it was last applied.
    fn apply_size(&mut self, cx: &mut Context<Self>) {
        let typed = self.size.read(cx).text().trim().to_string();
        if typed == self.applied_size {
            return;
        }
        let Ok(points) = typed.parse::<f32>() else {
            return;
        };
        self.applied_size = typed;
        self.shared.state.edit(cx, |s| s.set_row_font(None, Some(points)));
    }

    /// Put a size picked from the list into its box and apply it.
    fn choose_size(&mut self, value: String, cx: &mut Context<Self>) {
        self.size.update(cx, |input, cx| input.set_text(value, cx));
        self.sizes = None;
        self.apply_size(cx);
        cx.notify();
    }

    // ------------------------------------------------------------ Task tab

    fn task_tab(&self, k: &Kit<Ribbon>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (has_selection, multi, view, pinned, on_timeline) = {
            let s = k.host.read(cx);
            (
                !s.selection.is_empty(),
                s.selection.len() > 1,
                s.view,
                s.selection_is_pinned(),
                s.selection_on_timeline(),
            )
        };
        // The button takes the selection off once all of it is on, so it
        // says so, the way Project's does.
        let timeline_caption = if on_timeline { "Remove from Timeline" } else { "Add to Timeline" };

        vec![
            k.group_with("View", false, vec![k.menu(
                ("task-view", "gantt"), view.label(), LARGE,
                with_defined(task_view_options(), k.host.read(cx), false), |state, value, _, cx| pick_view(state, value, cx), cx,
            )]),
            k.group_with("Clipboard", true, vec![
                k.menu(
                    ("task-paste", "paste"), "Paste", LARGE,
                    crate::dialogs::clipboard_special::paste_menu(),
                    |state, value, _, cx| crate::dialogs::clipboard_special::pick_paste(state, value, cx),
                    cx,
                ),
                col(vec![
                    k.small("task-cut", "cut", "Cut", has_selection, run(Action::Cut), cx),
                    k.small("task-copy", "copy", "Copy", has_selection, run(Action::Copy), cx),
                    k.small("task-painter", "format-painter", "Format Painter", has_selection,
                        act(|s| s.brush_format()), cx),
                ]),
            ]),
            k.group_with("Font", true, vec![self.font_group(k, cx)]),
            k.group_with("Schedule", false, vec![col(vec![
                row(vec![
                    k.menu(
                        ("task-mark", "mark-on-track"), "Mark on Track", SMALL.enabled(has_selection),
                        crate::dialogs::tracking::mark_on_track_menu(),
                        |state, value, _, cx| crate::dialogs::tracking::pick_mark_on_track(state, value, cx),
                        cx,
                    ),
                    k.small("task-respect", "respect-links", "Respect Links", pinned,
                        run(Action::RespectLinks), cx),
                ]),
                row(vec![
                    k.small("task-link", "link", "Link", multi, run(Action::Link), cx),
                    k.small("task-unlink", "unlink", "Unlink", has_selection, run(Action::Unlink), cx),
                    k.small("task-inactivate", "inactivate", "Inactivate", has_selection,
                        run(Action::ToggleActive), cx),
                    k.small("task-split", "layout-split", "Split Task", true,
                        act(|s| s.arm_split()), cx),
                ]),
            ])]),
            k.group_with("Tasks", false, vec![
                k.big("task-manual", "manual-schedule", "Manually Schedule", has_selection,
                    run(Action::ManuallySchedule), cx),
                k.big("task-auto", "auto-schedule", "Auto Schedule", has_selection,
                    run(Action::AutoSchedule), cx),
                col(vec![
                    k.menu(
                        ("task-inspect", "inspect"), "Inspect", SMALL.enabled(has_selection),
                        vec![
                            MenuOption::new("information", "Task Information...", "info"),
                            MenuOption::new("assign-resources", "Assign Resources...", "resources"),
                            MenuOption::new("network", "Show on the network diagram", "network"),
                        ],
                        |state, value, _, cx| match value {
                            "resources" => run_action(state, Action::AssignResources, cx),
                            "network" => state.edit(cx, |s| s.view = ViewKind::NetworkDiagram),
                            _ => run_action(state, Action::TaskInformation, cx),
                        },
                        cx,
                    ),
                    k.menu(
                        ("task-move", "move"), "Move", SMALL.enabled(has_selection),
                        crate::dialogs::tracking::move_menu(),
                        |state, value, _, cx| crate::dialogs::tracking::pick_move(state, value, cx),
                        cx,
                    ),
                    k.menu(
                        ("task-mode", "mode"), "Mode", SMALL.enabled(has_selection),
                        vec![
                            MenuOption::new("auto-schedule", "Auto Scheduled", "auto"),
                            MenuOption::new("manual-schedule", "Manually Scheduled", "manual"),
                            MenuOption::separator(),
                            MenuOption::new("respect-links", "Clear Constraint (As Soon As Possible)", "asap"),
                        ],
                        |state, value, _, cx| match value {
                            "manual" => state.edit(cx, |s| s.set_task_mode(TaskMode::Manual)),
                            "asap" => state.edit(cx, |s| s.clear_constraints()),
                            _ => state.edit(cx, |s| s.set_task_mode(TaskMode::Auto)),
                        },
                        cx,
                    ),
                ]),
            ]),
            k.group_with("Insert", false, vec![
                k.menu(
                    ("task-insert", "task-add"), "Task", LARGE,
                    vec![
                        MenuOption::new("task-add", "Task", "task"),
                        MenuOption::new("summary", "Summary task", "summary"),
                        MenuOption::new("milestone", "Milestone", "milestone"),
                        MenuOption::new("calendar", "Recurring Task...", "recurring"),
                        MenuOption::new("file-input", "Import Outlook Tasks...", "outlook"),
                        MenuOption::separator(),
                        MenuOption::new("links-between", "Hyperlink... (Ctrl+K)", "hyperlink"),
                    ],
                    |state, value, _, cx| match value {
                        "summary" => run_action(state, Action::InsertSummary, cx),
                        "milestone" => run_action(state, Action::InsertMilestone, cx),
                        "recurring" => state.edit(cx, |s| s.open_recurring_task()),
                        "outlook" => state.edit(cx, |s| s.dialog = Some(Dialog::ImportOutlook)),
                        "hyperlink" => run_action(state, Action::InsertHyperlink, cx),
                        _ => run_action(state, Action::InsertTask, cx),
                    },
                    cx,
                ),
                col(vec![
                    k.small("task-summary", "summary", "Summary", true, run(Action::InsertSummary), cx),
                    k.small("task-milestone", "milestone", "Milestone", true,
                        run(Action::InsertMilestone), cx),
                    k.small("task-deliverable", "deliverable", "Deliverable", true,
                        run(Action::InsertMilestone), cx),
                ]),
            ]),
            k.group_with("Properties", false, vec![
                k.big("task-information", "information", "Information", has_selection,
                    run(Action::TaskInformation), cx),
                col(vec![
                    k.small("task-notes", "notes", "Notes", has_selection,
                        act(|s| s.open_task_notes()), cx),
                    k.small("task-details", "details", "Details", true,
                        act(|s| s.toggle_details(false)), cx),
                    k.small("task-timeline", "add-to-timeline", timeline_caption, has_selection,
                        act(|s| s.add_to_timeline()), cx),
                ]),
            ]),
            k.group_with("Editing", false, vec![
                k.big("task-scroll", "scroll-to-task", "Scroll to Task", has_selection,
                    run(Action::ScrollToTask), cx),
                col(vec![
                    k.menu(
                        ("task-find", "find"), "Find", SMALL,
                        vec![
                            MenuOption::new("find", "Find... (Ctrl+F)", "find"),
                            MenuOption::new("find", "Replace... (Ctrl+H)", "replace"),
                            MenuOption::separator(),
                            MenuOption::new("scroll-to-task", "Go to selected task", "goto"),
                            MenuOption::new("critical-tasks", "Go to the critical path", "critical"),
                            MenuOption::new("scroll-to-task", "Go To... (F5)", "go-to"),
                        ],
                        |state, value, _, cx| {
                            if value == "go-to" {
                                run_action(state, Action::GoTo, cx);
                                return;
                            }
                            if value == "find" {
                                run_action(state, Action::Find, cx);
                                return;
                            }
                            if value == "replace" {
                                run_action(state, Action::Replace, cx);
                                return;
                            }
                            if value != "critical" {
                                run_action(state, Action::ScrollToTask, cx);
                                return;
                            }
                            state.edit(cx, |s| {
                                let row = (0..s.project.tasks.len()).find(|&i| {
                                    !s.project.is_summary(i) && s.project.tasks[i].scheduled.critical
                                });
                                match row {
                                    Some(row) => {
                                        s.select(row);
                                        s.note("Jumped to the first critical task");
                                    }
                                    None => s.note("No critical tasks in this plan"),
                                }
                            });
                        },
                        cx,
                    ),
                    k.menu(
                        ("task-clear", "clear"), "Clear", SMALL.enabled(has_selection),
                        crate::dialogs::clipboard_special::clear_menu(),
                        |state, value, _, cx| crate::dialogs::clipboard_special::pick_clear(state, value, cx),
                        cx,
                    ),
                    k.menu(
                        ("task-fill", "fill-down"), "Fill", SMALL.enabled(has_selection),
                        vec![MenuOption::new("fill-down", "Fill down", "down")],
                        |state, _, _, cx| state.edit(cx, |s| s.fill_down()),
                        cx,
                    ),
                ]),
            ]),
        ]
    }

    /// The Font group: the typeable family and size boxes, emphasis, and the
    /// two colour commands.
    fn font_group(&self, k: &Kit<Ribbon>, cx: &mut Context<Self>) -> AnyElement {
        let c = k.c;
        let boxes = row(vec![self.family.clone().into_any_element(), self.size_box(54.0, cx)]);
        let colours = [self.colour_button(true, cx), self.colour_button(false, cx)];
        let emphasis = |id: &'static str, glyph: &'static str, tip: &'static str, mark: Emphasis| {
            k.icon_button(id, glyph, tip, act(move |s| s.toggle_emphasis(mark)), cx)
        };
        let mut marks = vec![
            emphasis("font-bold", "bold", "Bold", Emphasis::Bold),
            emphasis("font-italic", "italic", "Italic", Emphasis::Italic),
            emphasis("font-underline", "underline", "Underline", Emphasis::Underline),
            div().w(px(1.0)).h(px(15.0)).mx(px(4.0)).bg(c.line).into_any_element(),
        ];
        marks.extend(colours);
        col(vec![boxes, row(marks)])
    }

    /// The size box: a typeable field with the list of sizes attached.
    fn size_box(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let input = self.size.clone();
        let open_at = self.sizes;
        let this = cx.entity().downgrade();
        let was_open = open_at.is_some();
        let caret = div()
            .id("combo-size")
            .w(px(18.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .border_l_1()
            .border_color(c.line)
            .hover(move |s| s.bg(c.hover))
            .on_mouse_down(MouseButton::Left, {
                let this = this.clone();
                move |event, _, cx| {
                    let below = point(event.position.x - px(width - 22.0), event.position.y + px(16.0));
                    let _ = this.update(cx, |r, cx| {
                        r.sizes = if was_open { None } else { Some(below) };
                        cx.notify();
                    });
                    cx.stop_propagation();
                }
            })
            .child(crate::icons::icon("caret-down", 12.0, cx).text_color(c.ink_soft));

        let list = open_at.map(|at| {
            let typed = input.read(cx).text().to_string();
            let options: Vec<String> = FONT_SIZES
                .iter()
                .filter(|size| crate::controls::fuzzy_matches(size, &typed))
                .map(|size| size.to_string())
                .collect();
            self.size_list(typed, options, width, at, cx)
        });

        div()
            .w(px(width))
            .flex_none()
            .flex()
            .items_stretch()
            // The box draws the border and the fill now that the field inside
            // it is bare. The same fill as the family box beside it.
            .h(px(24.0))
            .bg(c.surface_3)
            .border_1()
            .border_color(c.line)
            .rounded(px(3.0))
            .child(div().flex_1().min_w_0().h_full().text_size(px(text::BODY)).child(input))
            .child(caret)
            .children(list)
            .into_any_element()
    }

    fn size_list(
        &self,
        typed: String,
        options: Vec<String>,
        width: f32,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = *cx.colours();
        let this = cx.entity().downgrade();
        let dismiss = {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |r, cx| {
                    r.sizes = None;
                    cx.notify();
                });
            }
        };
        let content = if options.is_empty() {
            div()
                .px(px(10.0))
                .py(px(7.0))
                .text_color(c.ink_faint)
                .child("No match")
                .into_any_element()
        } else {
            const ROW: f32 = 26.0;
            let height = (options.len() as f32 * ROW).min(320.0);
            let options = Rc::new(options);
            let count = options.len();
            crate::viewport::virtual_rows("combo-list", count, move |index, _, cx| {
                let c = *cx.colours();
                let value = options[index].clone();
                let chosen = value == typed;
                let this = this.clone();
                div()
                    .id(("combo-row", index))
                    .h(px(ROW))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(9.0))
                    .rounded(px(3.0))
                    .whitespace_nowrap()
                    .text_size(px(text::BODY))
                    .text_color(if chosen { c.accent_bright } else { c.ink })
                    .hover(move |s| s.bg(c.accent_dim).text_color(c.accent_bright))
                    .child(div().w(px(12.0)).flex_none().when(chosen, |slot| {
                        slot.child(crate::icons::icon("check", 12.0, cx).text_color(c.accent))
                    }))
                    .child(value.clone())
                    .on_click(move |_, _, cx| {
                        let value = value.clone();
                        let _ = this.update(cx, |r, cx| r.choose_size(value, cx));
                    })
            })
            .h(px(height))
            .into_any_element()
        };
        crate::floating::popover(
            at,
            div().min_w(px(width.max(120.0))).max_w(px(320.0)).p(px(4.0)).child(content),
            dismiss,
            cx,
        )
        .into_any_element()
    }

    /// A colour command, drawn the way Office draws one: the glyph with a bar
    /// of the current colour beneath it, so the button says what it will
    /// apply.
    ///
    /// The swatch is a separate element rather than part of the icon. Baking
    /// a colour into the artwork would mean redrawing the icon to change it,
    /// and the whole point is that it follows the selection.
    fn colour_button(&self, fill: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let (text_colour, fill_colour) = self.shared.state.read(cx).current_row_colours();
        let current = if fill { fill_colour } else { text_colour };
        let swatch = crate::theme::parse_colour(current.trim())
            .unwrap_or(if fill { gpui::transparent_black() } else { c.ink });
        let (id, glyph, tip) = if fill {
            ("colour-fill", "fill-color", "Background Color")
        } else {
            ("colour-font", "font-color", "Font Color")
        };
        let open_at = self.colour.filter(|(which, _)| *which == fill).map(|(_, at)| at);
        let was_open = open_at.is_some();
        let this = cx.entity().downgrade();

        let button = div()
            .id(id)
            .w(px(22.0))
            .h(px(21.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(1.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .rounded(px(3.0))
            .hover(move |s| s.bg(c.hover).border_color(c.line))
            .active(move |s| s.bg(c.pressed))
            .tooltip(Tooltip::text(tip))
            .on_mouse_down(MouseButton::Left, {
                let this = this.clone();
                move |event, _, cx| {
                    let below = point(event.position.x - px(10.0), event.position.y + px(16.0));
                    let _ = this.update(cx, |r, cx| {
                        r.colour = if was_open { None } else { Some((fill, below)) };
                        cx.notify();
                    });
                    cx.stop_propagation();
                }
            })
            .child(crate::icons::icon(glyph, 15.0, cx))
            .child(
                div()
                    .w(px(15.0))
                    .h(px(3.0))
                    .rounded(px(1.0))
                    .border_1()
                    .border_color(c.line)
                    .bg(swatch),
            );

        let pop = open_at.map(|at| {
            // A short spread rather than every colour there is: a wall of
            // swatches is harder to choose from than a row of obvious ones.
            // These are the values written into the plan, so they are data
            // rather than a palette, and the same in either theme.
            const CHOICES: [(&str, &str); 8] = [
                ("#d9636a", "Red"),
                ("#d9a441", "Amber"),
                ("#5fa855", "Green"),
                ("#4f9ecf", "Blue"),
                ("#8a7fd1", "Violet"),
                ("#7f8c8c", "Grey"),
                ("#d8e7e8", "Pale"),
                ("#20403f", "Deep"),
            ];
            let state = self.shared.state.clone();
            let set = move |value: &'static str, cx: &mut App| {
                state.edit(cx, |s| {
                    if fill {
                        s.set_row_colour(None, Some(value));
                    } else {
                        s.set_row_colour(Some(value), None);
                    }
                });
            };
            let set = Rc::new(set);
            let close = {
                let this = this.clone();
                move |cx: &mut App| {
                    let _ = this.update(cx, |r, cx| {
                        r.colour = None;
                        cx.notify();
                    });
                }
            };
            let close = Rc::new(close);
            let chips = CHOICES.iter().map(|(value, name)| {
                let (set, close) = (set.clone(), close.clone());
                let value: &'static str = value;
                div()
                    .id(SharedString::from(format!("chip-{value}")))
                    .size(px(20.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(c.line)
                    .bg(crate::theme::parse_colour(value).unwrap_or(c.ink))
                    .hover(move |s| s.border_2().border_color(c.accent))
                    .tooltip(Tooltip::text(*name))
                    .on_click(move |_, _, cx| {
                        set(value, cx);
                        close(cx);
                    })
            });
            let clear = {
                let (set, close) = (set.clone(), close.clone());
                div()
                    .id("colour-clear")
                    .w_full()
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .text_center()
                    .whitespace_nowrap()
                    .text_size(px(10.5))
                    .text_color(c.ink_soft)
                    .hover(move |s| s.bg(c.hover).text_color(c.ink))
                    .on_click(move |_, _, cx| {
                        set("", cx);
                        close(cx);
                    })
                    .child("Use the theme's colour")
            };
            let dismiss = close.clone();
            crate::floating::popover(
                at,
                div()
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(div().w(px(95.0)).flex().flex_wrap().gap(px(5.0)).children(chips))
                    .child(clear),
                move |_, cx| dismiss(cx),
                cx,
            )
        });

        div().flex_none().child(button).children(pop).into_any_element()
    }

    // ------------------------------------------------------------ Format tab

    fn format_tab(&self, k: &Kit<Ribbon>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let c = k.c;
        let (critical, slack, outline_number, summary, summaries, baseline, style, timeline, drawings, tool, swatch) = {
            let s = k.host.read(cx);
            (
                s.show_critical,
                s.show_slack,
                s.show_outline_number,
                s.project.show_project_summary,
                !s.hides_summary_tasks(),
                s.show_baseline,
                s.gantt_style,
                s.show_timeline,
                s.show_drawings,
                s.draw_tool,
                s.project.bar_styles.task.clone(),
            )
        };

        let gallery: Vec<AnyElement> = aop_core::BarStyles::PRESETS
            .iter()
            .enumerate()
            .map(|(index, (name, colours))| {
                let on = index == style;
                let paint = |n: usize| crate::theme::parse_colour(colours[n]).unwrap_or(c.bar);
                let bar = |colour: Hsla, width: f32, left: f32| {
                    div().h(px(4.0)).flex_none().rounded(px(2.0)).bg(colour).w(relative(width)).ml(relative(left))
                };
                let state = k.host.clone();
                let mut item = div()
                    .id(("gallery", index))
                    .w(px(60.0))
                    .h(px(46.0))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .justify_center()
                    .px(px(5.0))
                    .py(px(6.0))
                    .overflow_hidden()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(if on { c.accent } else { c.line })
                    .bg(c.surface_2)
                    .tooltip(Tooltip::text(*name))
                    .on_click(move |_, _, cx| state.edit(cx, |s| s.apply_bar_preset(index)))
                    .child(bar(paint(2), 0.88, 0.0))
                    .child(bar(paint(0), 0.46, 0.08))
                    .child(bar(paint(1), 0.38, 0.34))
                    .child(bar(paint(0), 0.30, 0.60));
                if on {
                    item = item.shadow(vec![BoxShadow {
                        color: c.accent_dim,
                        offset: point(px(0.0), px(0.0)),
                        blur_radius: px(0.0),
                        spread_radius: px(2.0),
                        inset: false,
                    }]);
                } else {
                    item = item.hover(move |s| s.border_color(c.accent_line).bg(c.surface_3));
                }
                item.into_any_element()
            })
            .collect();

        // The bar colour it will open on, shown on the button, so the command
        // says what it is about before it is opened.
        let bar_colours = {
            let state = k.host.clone();
            let swatch = crate::theme::parse_colour(&swatch).unwrap_or(c.bar);
            small_shell("format-bar-colours", &c)
                .tooltip(Tooltip::text("Bar Colors..."))
                .on_click(move |_, _, cx| state.edit(cx, |s| s.dialog = Some(Dialog::BarStyles)))
                .child(glyph_slot("fill-color", 15.0, &c, cx))
                .child("Bar Colors...")
                .child(div().ml(px(2.0)).w(px(14.0)).h(px(10.0)).rounded(px(2.0)).border_1().border_color(c.line).bg(swatch))
                .into_any_element()
        };

        // A view that is not a Gantt chart puts its own formatting first,
        // when it has any; the chart's groups follow as they always have.
        let view = k.host.read(cx).view;
        let own = crate::views::view_format::format_menu(view);
        let mut groups = Vec::new();
        if !view.has_chart() && !own.is_empty() {
            groups.push(k.group_with(view.label(), false, vec![k.menu(
                ("format-view", "layout"), "Format", LARGE, own, |state, value, _, cx| crate::views::view_format::pick_format(state, value, cx), cx,
            )]));
        }
        groups.extend(vec![
            k.group_with("Format", false, vec![
                k.big("format-text-styles", "text-styles", "Text Styles", true,
                    act(|s| s.dialog = Some(Dialog::TextStyles)), cx),
                k.menu(
                    ("format-gridlines", "gridlines"), "Gridlines", LARGE,
                    crate::views::gantt_format::gridlines_menu(k.host.read(cx)),
                    |state, value, _, cx| crate::views::gantt_format::pick_gridlines(state, value, cx),
                    cx,
                ),
                k.big("format-layout", "layout", "Layout", true,
                    act(|s| s.dialog = Some(Dialog::Layout)), cx),
            ]),
            k.group_with("Columns", false, vec![
                k.big("format-insert-column", "insert-column", "Insert Column", true,
                    act(|s| s.dialog = Some(Dialog::InsertColumn(s.columns.len()))), cx),
                col(vec![
                    k.menu(
                        ("format-column-settings", "column-settings"), "Column Settings", SMALL,
                        vec![
                            MenuOption::new("insert-column", "Insert a column...", "insert"),
                            MenuOption::new("column-settings", "Reset to the Entry table", "reset"),
                            MenuOption::separator(),
                            MenuOption::new("outline-number", "Show outline numbers", "outline"),
                            MenuOption::new("wbs", "Hide outline numbers", "plain"),
                        ],
                        |state, value, _, cx| match value {
                            "insert" => state.edit(cx, |s| s.dialog = Some(Dialog::InsertColumn(s.columns.len()))),
                            "reset" => state.edit(cx, |s| s.reset_columns()),
                            "outline" => state.edit(cx, |s| s.show_outline_number = true),
                            _ => state.edit(cx, |s| s.show_outline_number = false),
                        },
                        cx,
                    ),
                    k.small("format-custom-fields", "custom-fields", "Custom Fields", true,
                        act(|s| s.dialog = Some(Dialog::CustomFields)), cx),
                ]),
            ]),
        ]);
        // The chart's own groups only on a view with a chart, as Project
        // gives each view its own Format tab. `web_export` reads the `if` and
        // marks these groups with the condition for the page.
        let chart = view.has_chart();
        if chart {
            groups.extend(vec![
            k.group_with("Bar Styles", true, vec![
                k.menu(
                    ("format-bars", "gantt"), "Format", LARGE,
                    crate::views::gantt_format::bar_format_menu(k.host.read(cx)),
                    |state, value, _, cx| crate::views::gantt_format::pick_bar_format(state, value, cx),
                    cx,
                ),
                col(vec![
                    k.check("format-critical", "Critical Tasks", critical, run(Action::ToggleCriticalPath), cx),
                    k.check("format-slack", "Slack", slack, act(|s| s.show_slack = !s.show_slack), cx),
                    k.check("format-baseline", "Baseline", baseline,
                        act(|s| s.show_baseline = !s.show_baseline), cx),
                ]),
            ]),
            k.group_with("Gantt Chart Style", true, vec![
                div().flex().items_center().gap(px(5.0)).py(px(2.0)).children(gallery).into_any_element(),
                col(vec![bar_colours]),
            ]),
            ]);
        }
        groups.push(
            k.group_with("Show/Hide", false, vec![col(vec![
                k.check("format-outline-number", "Outline Number", outline_number,
                    run(Action::ToggleOutlineNumber), cx),
                k.check("format-project-summary", "Project Summary Task", summary,
                    act(|s| s.project.show_project_summary = !s.project.show_project_summary), cx),
                k.check("format-summary-tasks", "Summary Tasks", summaries,
                    act(|s| s.toggle_summary_tasks()), cx),
                k.check("format-timeline", "Timeline", timeline, run(Action::ToggleTimeline), cx),
            ])]),
        );
        if chart {
            groups.push(
            k.group_with("Drawings", false, vec![
                k.menu(
                    ("format-drawing", "drawing"),
                    // The armed tool is named on the button, because a
                    // crosshair pointer over the chart is the only other sign
                    // there is one.
                    tool.map_or("Drawing", |kind| kind.label()),
                    LARGE,
                    vec![
                        // Named literally rather than derived, so the test
                        // that checks every referenced icon exists can see
                        // them.
                        MenuOption::new("shape-line", "Line", ShapeKind::Line.key()),
                        MenuOption::new("shape-arrow", "Arrow", ShapeKind::Arrow.key()),
                        MenuOption::new("shape-rectangle", "Rectangle", ShapeKind::Rectangle.key()),
                        MenuOption::new("shape-oval", "Oval", ShapeKind::Oval.key()),
                        MenuOption::new("shape-text", "Text Box", ShapeKind::TextBox.key()),
                    ],
                    |state, value, _, cx| {
                        if let Some(kind) = ShapeKind::from_key(value) {
                            state.edit(cx, |s| s.arm_draw_tool(kind));
                        }
                    },
                    cx,
                ),
                col(vec![k.check("format-show-drawings", "Show Drawings", drawings,
                    act(|s| s.show_drawings = !s.show_drawings), cx)]),
            ]),
            );
        }
        groups
    }
}

// ------------------------------------------------------------ Resource tab

fn resource_tab(k: &Kit<Ribbon>, cx: &mut App) -> Vec<AnyElement> {
    let (has_selection, overallocated) = {
        let s = k.host.read(cx);
        let over = s.report.as_ref().map(|r| !r.overallocations.is_empty()).unwrap_or(false);
        (!s.selection.is_empty(), over)
    };

    vec![
        k.group_with("View", false, vec![k.menu(
            ("res-view", "team-planner"), "Team Planner", LARGE,
            with_defined(resource_view_options(), k.host.read(cx), true), |state, value, _, cx| pick_view(state, value, cx), cx,
        )]),
        k.group_with("Assignments", false, vec![
            k.big("res-assign", "assign-resources", "Assign Resources", has_selection,
                run(Action::AssignResources), cx),
            col(vec![k.menu(
                ("res-pool", "resource-pool"), "Resource Pool", SMALL,
                crate::dialogs::pool::pool_menu(),
                |state, value, _, cx| crate::dialogs::pool::pick_pool(state, value, cx),
                cx,
            )]),
        ]),
        k.group_with("Insert", false, vec![k.menu(
            ("res-add", "add-resource"), "Add Resources", LARGE,
            vec![
                MenuOption::new("add-resource", "Work resource", "Work"),
                MenuOption::new("deliverable", "Material resource", "Material"),
                MenuOption::new("report-costs", "Cost resource", "Cost"),
            ],
            |state, kind, _, cx| {
                let name = format!("New {kind} Resource");
                state.edit(cx, |s| {
                    s.add_resource(&name);
                    let index = s.project.resources.len().saturating_sub(1);
                    s.commit_resource_cell(index, "kind", kind);
                    s.view = ViewKind::ResourceSheet;
                });
            },
            cx,
        )]),
        k.group_with("Properties", false, vec![
            k.big("res-information", "information", "Information", true,
                |state, _, cx| open_resource_information(state, 0, cx), cx),
            col(vec![
                k.small("res-notes", "notes", "Notes", true,
                    |state, _, cx| open_resource_information(state, 2, cx), cx),
                k.small("res-details", "details", "Details", true,
                    act(|s| s.toggle_details(true)), cx),
            ]),
        ]),
        k.group_with("Level", false, vec![
            col(vec![
                k.small("res-level-options", "level-options", "Leveling Options", true,
                    act(|s| s.dialog = Some(Dialog::LevelingOptions)), cx),
                k.small("res-level-one", "level", "Level Resource", true,
                    act(|s| {
                        let picked = s
                            .selected_resource
                            .and_then(|row| s.project.resources.get(row).map(|r| r.id));
                        match picked {
                            Some(id) => s.level(LevelScope::Resource(id)),
                            None => s.note("Select a resource on the Resource Sheet first."),
                        }
                    }),
                    cx),
                k.small("res-level-all", "level", "Level All", true,
                    act(|s| s.level(LevelScope::EntireProject)), cx),
            ]),
            col(vec![
                k.small("res-clear-leveling", "clear", "Clear Leveling", true,
                    act(|s| s.dialog = Some(Dialog::ClearLeveling)), cx),
                k.small("res-next-over", "next-over", "Next Overallocation", overallocated,
                    act(|s| s.next_overallocation()),
                    cx),
                k.small("res-level-selection", "selected-tasks", "Level Selection", has_selection,
                    act(|s| {
                        let rows = s.selection.clone();
                        if rows.is_empty() {
                            s.note("Select the tasks to level first.");
                        } else {
                            s.level(LevelScope::Selected(rows));
                        }
                    }),
                    cx),
            ]),
        ]),
    ]
}

// -------------------------------------------------------------- Report tab

fn report_tab(k: &Kit<Ribbon>, cx: &mut App) -> Vec<AnyElement> {
    use crate::reporting::ReportKind;
    // Project's View Reports menus, each listing the reports filed under it.
    let reports = |menu: &str| -> Vec<MenuOption> {
        ReportKind::ALL
            .iter()
            .filter(|kind| kind.menu() == menu)
            .map(|kind| MenuOption::new("report-custom", kind.label(), kind.key()))
            .collect()
    };
    let mut dashboards = vec![MenuOption::new("burndown", "Burndown", "Burndown")];
    dashboards.extend(reports("Dashboards"));
    let resources = reports("Resources");
    let mut in_progress = reports("In Progress");
    in_progress.push(MenuOption::separator());
    in_progress.push(MenuOption::new("tracking-gantt", "Tracking Gantt", "TrackingGantt"));
    // A report key opens that report; anything else names a view.
    let open = |state: &Plan, value: &str, _: &mut Window, cx: &mut App| {
        if ReportKind::from_key(value).is_some() {
            crate::reporting::open(state, value, cx);
        } else {
            pick_view(state, value, cx);
        }
    };
    vec![
        k.group_with("View Reports", false, vec![
            k.menu(("rep-dashboards", "dashboard"), "Dashboards", LARGE, dashboards, open, cx),
            k.menu(("rep-resources", "resource-sheet"), "Resources", LARGE, resources, open, cx),
            k.menu(("rep-costs", "cost-resource"), "Costs", LARGE, reports("Costs"), open, cx),
            k.menu(("rep-progress", "report-progress"), "In Progress", LARGE, in_progress, open, cx),
            k.menu(
                ("rep-custom", "report-custom"), "Custom", LARGE,
                crate::reporting::custom_menu(k.host.read(cx)),
                |state, value, _, cx| crate::reporting::pick_custom(state, value, cx),
                cx,
            ),
            k.menu(
                ("rep-other", "report-custom"), "Other", LARGE,
                vec![
                    MenuOption::new("burnup", "Burnup", "Burnup"),
                    MenuOption::new("velocity", "Velocity", "Velocity"),
                    MenuOption::new("critical-path", "Critical path", "CriticalPath"),
                    MenuOption::separator(),
                    MenuOption::new("network", "Network Diagram", "NetworkDiagram"),
                    MenuOption::new("calendar", "Calendar", "CalendarView"),
                    MenuOption::new("project-info", "Project statistics", "info"),
                ],
                |state, value, _, cx| match value {
                    "info" => state.edit(cx, |s| s.dialog = Some(Dialog::ProjectStatistics)),
                    other => pick_view(state, other, cx),
                },
                cx,
            ),
        ]),
        k.group_with("Schedule Risk", false, vec![
            k.big("rep-risk", "report-progress", "Schedule Risk", true,
                act(|s| s.dialog = Some(Dialog::ScheduleRisk)), cx),
            col(vec![
                k.small("rep-pert-entry", "tables", "PERT Entry Sheet", true,
                    act(|s| s.dialog = Some(Dialog::PertEntry)), cx),
                k.small("rep-pert-weights", "custom-fields", "PERT Weights", true,
                    act(|s| s.dialog = Some(Dialog::PertWeights)), cx),
                k.small("rep-pert-calc", "calculate", "Calculate PERT", true,
                    act(|s| s.calculate_pert()), cx),
            ]),
        ]),
        k.group_with("Project", false, vec![
            k.big("rep-compare", "compare", "Compare Projects", true,
                act(|s| s.dialog = Some(Dialog::CompareProjects)), cx),
            k.big("rep-new", "report-custom", "New Report", true,
                act(|s| s.dialog = Some(Dialog::NewReport)), cx),
            k.big("rep-bpa", "information", "Best Practice Analyzer", true,
                act(|s| s.dialog = Some(Dialog::BestPractice)), cx),
        ]),
        k.group_with("Export", false, vec![col(vec![
            k.small("rep-export", "export", "Export", true, run(Action::Export), cx),
            k.small("rep-visual", "file-spreadsheet", "Visual Reports", true, act(|s| {
                s.visual_reports_request = true;
                s.backstage = Some(BackstagePage::Export);
            }), cx),
            k.small("rep-print", "print", "Print", true, run(Action::Print), cx),
            k.small("rep-page-setup", "page-portrait", "Page Setup", true,
                act(|s| s.dialog = Some(Dialog::PageSetup)), cx),
        ])]),
    ]
}

// ------------------------------------------------------------- Project tab

fn project_tab(k: &Kit<Ribbon>, cx: &mut App) -> Vec<AnyElement> {
    let has_baseline = k.host.read(cx).project.has_baseline();

    vec![
        k.group_with("Insert", false, vec![
            k.big("proj-subproject", "subproject", "Subproject", true,
                act(|s| s.dialog = Some(Dialog::InsertSubproject)), cx),
            col(vec![k.small("proj-organizer", "arrange-all", "Organizer", true,
                act(|s| s.dialog = Some(Dialog::Organizer)), cx)]),
        ]),
        k.group_with("Properties", false, vec![
            k.small("proj-external", "link", "External Dependencies", true,
                act(|s| s.dialog = Some(Dialog::ExternalDependencies)), cx),
            k.big("proj-information", "project-info", "Project Information", true,
                run(Action::ProjectInformation), cx),
            col(vec![
                k.small("proj-custom-fields", "custom-fields", "Custom Fields", true,
                    act(|s| s.dialog = Some(Dialog::CustomFields)), cx),
                k.small("proj-links-between", "links-between", "Links Between Projects", true,
                    act(|s| s.dialog = Some(Dialog::LinksBetweenProjects)), cx),
                k.small("proj-change-log", "history", "Change Log", true,
                    act(|s| s.dialog = Some(Dialog::History)), cx),
                k.menu(
                    ("proj-wbs", "wbs"), "WBS", SMALL,
                    vec![
                        MenuOption::new("wbs", "Define Code...", "define"),
                        MenuOption::new("outline-number", "Renumber selected tasks", "renumber-selected"),
                        MenuOption::new("outline-number", "Renumber entire project", "renumber-all"),
                        MenuOption::separator(),
                        MenuOption::new("outline-number", "Show outline numbers", "show"),
                        MenuOption::new("clear", "Hide outline numbers", "hide"),
                    ],
                    |state, value, _, cx| {
                        if value == "define" {
                            state.edit(cx, |s| s.dialog = Some(Dialog::WbsCode));
                            return;
                        }
                        if let Some(scope) = value.strip_prefix("renumber-") {
                            state.edit(cx, |s| s.renumber_wbs(scope == "selected"));
                            return;
                        }
                        let show = value == "show";
                        state.edit(cx, |s| s.show_outline_number = show);
                    },
                    cx,
                ),
            ]),
            k.big("proj-working-time", "working-time", "Change Working Time", true,
                act(|s| s.dialog = Some(Dialog::ChangeWorkingTime)), cx),
        ]),
        k.group_with("Schedule", false, vec![col(vec![
            k.small("proj-calculate", "calculate", "Calculate Project", true,
                act(|s| {
                    s.calculate_project();
                    s.note("Project recalculated");
                }),
                cx),
            k.menu(
                ("proj-baseline", "baseline"), "Set Baseline", SMALL,
                vec![
                    MenuOption::new("baseline", "Set Baseline...", "set"),
                    MenuOption::new("clear", "Clear Baseline...", "clear"),
                    MenuOption::separator(),
                    MenuOption::new("slack", "Show baseline on the chart", "show"),
                ],
                |state, value, _, cx| match value {
                    "clear" => state.edit(cx, |s| s.dialog = Some(Dialog::ClearBaseline)),
                    "show" => state.edit(cx, |s| s.show_baseline = !s.show_baseline),
                    _ => state.edit(cx, |s| s.dialog = Some(Dialog::SetBaseline)),
                },
                cx,
            ),
            k.small("proj-clear-baseline", "clear", "Clear Baseline", has_baseline,
                act(|s| s.dialog = Some(Dialog::ClearBaseline)), cx),
            k.small("proj-move", "move-project", "Move Project", true,
                act(|s| s.dialog = Some(Dialog::MoveProject)), cx),
        ])]),
        k.group_with("Status", false, vec![col(vec![
            k.small("proj-status-date", "status-date", "Status Date", true,
                act(|s| s.dialog = Some(Dialog::StatusDate)), cx),
            k.small("proj-update", "update-project", "Update Project", true,
                act(|s| s.dialog = Some(Dialog::UpdateProject)), cx),
        ])]),
        k.group_with("Proofing", false, vec![k.big(
            "proj-spelling", "spelling", "Spelling", true,
            act(|s| s.spelling_open = !s.spelling_open), cx,
        )]),
    ]
}

// ---------------------------------------------------------------- View tab

fn view_tab(k: &Kit<Ribbon>, cx: &mut App) -> Vec<AnyElement> {
    let (details_shown, zoom, show_timeline, has_selection, filter_caption, group_label, cannot_sync, live_on) = {
        let s = k.host.read(cx);
        (
            s.details_shown(),
            s.zoom,
            s.show_timeline,
            !s.selection.is_empty(),
            s.filter_caption(),
            // A resource view groups by its own resource groups, kept apart
            // from the task grouping, so the caption names whichever applies.
            if crate::views::forms::is_resource_view(s.view) {
                crate::filters::resource_view().group.label().to_string()
            } else {
                s.group_by
                    .as_ref()
                    .map(|spec| spec.field.label().to_string())
                    .unwrap_or_else(|| "None".to_string())
            },
            // Read once for the whole tab: the reason the collaborate
            // commands cannot be used, or nothing when they can.
            s.sync_blocked(),
            s.live.is_some(),
        )
    };
    let c = k.c;
    let (custom_filters, custom_groups): (Vec<String>, Vec<String>) = {
        let library = &k.host.read(cx).project;
        (
            library.filters.iter().map(|f| f.name.clone()).collect(),
            library.groups.iter().map(|g| g.name.clone()).collect(),
        )
    };

    let zoom_select = {
        let state = k.host.clone();
        Select::new(
            "view-zoom",
            zoom.label(),
            Zoom::ORDER.iter().map(|z| Choice::plain(z.label())).collect(),
        )
        .width(98.0)
        .on_change(move |picked, _, cx| {
            let choice = Zoom::from_label(picked).unwrap_or(Zoom::Days);
            state.edit(cx, |s| s.zoom = choice);
        })
    };

    vec![
        k.group_with("Task Views", false, vec![
            k.menu(
                ("view-gantt", "gantt"), "Gantt Chart", LARGE,
                vec![
                    MenuOption::new("gantt", "Gantt Chart", "GanttChart"),
                    MenuOption::new("tracking-gantt", "Tracking Gantt", "TrackingGantt"),
                    MenuOption::separator(),
                    MenuOption::new("gantt", "Detail Gantt", "DetailGantt"),
                    MenuOption::new("level", "Leveling Gantt", "LevelingGantt"),
                    MenuOption::new("baseline", "Multiple Baselines Gantt", "MultipleBaselinesGantt"),
                    MenuOption::new("summary", "Bar Rollup", "BarRollup"),
                    MenuOption::new("milestone", "Milestone Rollup", "MilestoneRollup"),
                ],
                |state, value, _, cx| pick_view(state, value, cx),
                cx,
            ),
            k.menu(
                ("view-task-usage", "task-usage"), "Task Usage", LARGE,
                vec![
                    MenuOption::new("task-usage", "Task Usage", "TaskUsage"),
                    MenuOption::new("task-sheet", "Task Sheet", "TaskSheet"),
                ],
                |state, value, _, cx| pick_view(state, value, cx),
                cx,
            ),
            col(vec![
                k.small("view-network", "network", "Network Diagram", true,
                    act(|s| s.view = ViewKind::NetworkDiagram), cx),
                k.small("view-calendar", "calendar", "Calendar", true,
                    act(|s| s.view = ViewKind::CalendarView), cx),
                k.menu(("view-other-tasks", "other-views"), "Other Views", SMALL,
                    with_defined(task_view_options(), k.host.read(cx), false), |state, value, _, cx| pick_view(state, value, cx), cx),
            ]),
        ]),
        k.group_with("Resource Views", false, vec![
            k.big("view-team-planner", "team-planner", "Team Planner", true,
                act(|s| s.view = ViewKind::TeamPlanner), cx),
            k.big("view-resource-usage", "resource-usage", "Resource Usage", true,
                act(|s| s.view = ViewKind::ResourceUsage), cx),
            col(vec![
                k.small("view-resource-sheet", "resource-sheet", "Resource Sheet", true,
                    act(|s| s.view = ViewKind::ResourceSheet), cx),
                k.menu(("view-other-resources", "other-views"), "Other Views", SMALL,
                    with_defined(resource_view_options(), k.host.read(cx), true), |state, value, _, cx| pick_view(state, value, cx), cx),
            ]),
        ]),
        k.group_with("Data", false, vec![
            col(vec![
                k.menu(
                    ("view-sort", "sort"), "Sort", SMALL,
                    crate::dialogs::sorting::sort_menu(),
                    |state, value, _, cx| crate::dialogs::sorting::pick_sort(state, value, cx),
                    cx,
                ),
                k.menu(
                    ("view-outline", "outline"), "Outline", SMALL,
                    crate::dialogs::sorting::outline_menu(),
                    |state, value, _, cx| crate::dialogs::sorting::pick_outline(state, value, cx),
                    cx,
                ),
                k.menu(
                    ("view-tables", "tables"), "Tables", SMALL,
                    crate::dialogs::tables::tables_menu(),
                    |state, value, _, cx| crate::dialogs::tables::pick_table(state, value, cx),
                    cx,
                ),
            ]),
            col(vec![
                k.menu(
                    ("view-highlight", "highlight"), "Highlight", SMALL,
                    filter_options(&custom_filters, true),
                    |state, value, _, cx| match value {
                        "slack" => state.edit(cx, |s| s.show_slack = !s.show_slack),
                        "critical-path" => run_action(state, Action::ToggleCriticalPath, cx),
                        other => pick_filter(state, other, true, cx),
                    },
                    cx,
                ),
                k.menu(
                    ("view-filter", "filter"), format!("Filter: {filter_caption}"), SMALL,
                    filter_options(&custom_filters, false),
                    |state, value, _, cx| pick_filter(state, value, false, cx),
                    cx,
                ),
                k.menu(
                    ("view-group", "group-by"), format!("Group: {group_label}"), SMALL,
                    group_options(&custom_groups),
                    |state, value, _, cx| pick_group(state, value, cx),
                    cx,
                ),
            ]),
        ]),
        k.group_with("Zoom", false, vec![col(vec![
            row(vec![
                glyph_slot("timescale", 16.0, &c, cx).into_any_element(),
                zoom_select.into_any_element(),
            ]),
            row(vec![
                k.small("view-zoom-in", "zoom-in", "Zoom In", true, run(Action::ZoomIn), cx),
                k.small("view-zoom-out", "zoom-out", "Zoom Out", true, run(Action::ZoomOut), cx),
            ]),
            row(vec![
                k.small("view-entire", "entire-project", "Entire Project", true,
                    act(|s| s.zoom_to_fit()), cx),
                k.small("view-selected", "selected-tasks", "Selected Tasks", has_selection,
                    act(|s| s.zoom_to_selection()), cx),
                k.small("view-timescale", "timescale", "Timescale", true,
                    act(|s| s.dialog = Some(Dialog::Timescale)), cx),
            ]),
        ])]),
        k.group_with("Split View", false, vec![col(vec![
            k.check("view-timeline", "Timeline", show_timeline, run(Action::ToggleTimeline), cx),
            k.check("view-details", "Details", details_shown,
                act(|s| {
                    let resources = matches!(
                        s.view,
                        ViewKind::ResourceSheet
                            | ViewKind::ResourceUsage
                            | ViewKind::TeamPlanner
                            | ViewKind::ResourceGraph
                            | ViewKind::ResourceForm
                    );
                    s.toggle_details(resources);
                }),
                cx),
        ])]),
        // Everything that needs a server is disabled rather than hidden, and
        // the group says which of the three reasons it is. A hidden button
        // teaches nobody that the feature exists; a disabled one that says
        // "not signed in" teaches them what to do next.
        k.group_with("Collaborate", false, {
            let mut items = vec![
                // Not gated: the versions half is this machine's own, and the
                // sync half is where the reason for the rest is spelled out.
                k.big("view-history", "history", "History and Sync", true,
                    act(|s| s.sync_open = !s.sync_open), cx),
                col(vec![
                    k.small("view-sync", "sync", "Sync Now", cannot_sync.is_none(),
                        |state, _, cx| crate::collaborate::sync(state, cx), cx),
                    // Deliberate, and separate from Sync on purpose: this
                    // takes what is on the server and shows what it would do
                    // before it touches the plan, without offering anything
                    // back.
                    k.small("view-pull", "file-input", "Pull Changes", cannot_sync.is_none(),
                        |state, _, cx| crate::collaborate::pull(state, cx), cx),
                    k.small("view-check", "compare", "Check Server", cannot_sync.is_none(),
                        |state, _, cx| crate::collaborate::check(state, cx), cx),
                    // A button rather than a tick box, so it can be disabled
                    // and say why like the two above it. The caption carries
                    // the state that the tick would have.
                    k.small(
                        "view-live",
                        "team-planner",
                        if live_on { "Live Editing: On" } else { "Live Editing: Off" },
                        // Turning it off is always allowed: a socket that is
                        // already open is not waiting on anything.
                        cannot_sync.is_none() || live_on,
                        move |state, _, cx| crate::collaborate::live(state, cx, !live_on),
                        cx,
                    ),
                ]),
            ];
            if let Some(why) = cannot_sync {
                items.push(
                    div()
                        .max_w(px(176.0))
                        .flex()
                        .items_center()
                        .px(px(6.0))
                        .text_size(px(text::TINY))
                        .line_height(relative(1.4))
                        .text_color(c.ink_faint)
                        .child(div().min_w_0().child(why))
                        .into_any_element(),
                );
            }
            items
        }),
        k.group_with("Window", false, vec![col(vec![
            k.small("view-collapse", "hide", "Collapse Ribbon", true,
                act(|s| s.ribbon_collapsed = !s.ribbon_collapsed), cx),
            k.menu(
                ("view-window", "switch-windows"), "Window", SMALL,
                crate::workspace::windows::window_menu(),
                |state, value, window, cx| crate::workspace::windows::pick_window(state, value, window, cx),
                cx,
            ),
            k.menu(
                ("view-macros", "macros"), "Macros", SMALL,
                macro_options(k.host.read(cx)),
                |state, value, _, cx| state.edit(cx, |s| match value {
                    "record" => s.start_recording(),
                    "stop" => s.stop_recording(),
                    "pause" => s.toggle_recording_pause(),
                    "view" => s.dialog = Some(Dialog::Macros),
                    "security" => s.dialog = Some(Dialog::MacroSecurity),
                    other => {
                        if let Ok(index) = other.parse::<usize>() {
                            s.run_macro(index);
                        }
                    }
                }),
                cx,
            ),
        ])]),
    ]
}

/// The Filter and Highlight menus: Project's built-in filters, the ones
/// defined this session, and the commands that manage them. Highlight also
/// keeps the two chart highlights it always had.
fn filter_options(custom: &[String], highlight: bool) -> Vec<MenuOption> {
    use crate::filters::{BuiltIn, ResourceFilter};
    let mut options = Vec::new();
    // A resource view is filtered by Project's resource filters, which the
    // defined (task) filters and the chart highlights do not apply to.
    if crate::views::forms::is_resource_view(crate::views::forms::shown_view()) {
        options.push(MenuOption::new("clear", if highlight { "Clear Highlight" } else { "Clear Filter" }, "clear"));
        options.push(MenuOption::separator());
        for (i, which) in ResourceFilter::ALL.iter().enumerate().skip(1) {
            options.push(MenuOption::new("filter", which.label(), &format!("resource:{i}")));
        }
        options.push(MenuOption::separator());
        options.push(MenuOption::new("filter", if highlight { "More Highlight Filters..." } else { "More Filters..." }, "more"));
        return options;
    }
    if highlight {
        options.push(MenuOption::new("critical-tasks", "Critical path on the chart", "critical-path"));
        options.push(MenuOption::new("slack", "Slack on the chart", "slack"));
        options.push(MenuOption::separator());
        options.push(MenuOption::new("clear", "Clear Highlight", "clear"));
    } else {
        options.push(MenuOption::new("clear", "Clear Filter", "clear"));
    }
    options.push(MenuOption::separator());
    for (i, which) in BuiltIn::ALL.iter().enumerate().skip(1) {
        options.push(MenuOption::new("filter", which.label(), &format!("built:{i}")));
    }
    if !custom.is_empty() {
        options.push(MenuOption::separator());
        for (i, name) in custom.iter().enumerate() {
            options.push(MenuOption::new("filter", name, &format!("custom:{i}")));
        }
    }
    options.push(MenuOption::separator());
    options.push(MenuOption::new("filter", "New Filter...", "new"));
    options.push(MenuOption::new("filter", if highlight { "More Highlight Filters..." } else { "More Filters..." }, "more"));
    options
}

/// Act on a row of the Filter or Highlight menu. A filter that asks a
/// question first opens More Filters, where the question is.
fn pick_filter(state: &Entity<AppState>, value: &str, highlight: bool, cx: &mut App) {
    use crate::filters::{BuiltIn, FilterKind, Params, ResourceFilter, ResourceFilterApplied};
    if crate::views::forms::is_resource_view(state.read(cx).view) {
        match value {
            "clear" => crate::filters::set_resource_view(state, cx, |v| v.filter = None),
            "more" => state.edit(cx, |s| s.dialog = Some(Dialog::Filters)),
            other => match other.strip_prefix("resource:").and_then(|i| i.parse::<usize>().ok()) {
                // Group and Resource Range ask their question in More Filters.
                Some(i) if ResourceFilter::ALL.get(i).is_some_and(|w| w.asks()) => {
                    state.edit(cx, |s| s.dialog = Some(Dialog::Filters))
                }
                Some(i) => {
                    if let Some(which) = ResourceFilter::ALL.get(i).copied() {
                        let applied = ResourceFilterApplied { which, highlight, ..Default::default() };
                        crate::filters::set_resource_view(state, cx, |v| {
                            v.filter = (which != ResourceFilter::AllResources).then_some(applied)
                        });
                    }
                }
                None => {}
            },
        }
        return;
    }
    state.edit(cx, |s| {
        if value == "clear" {
            s.clear_filters();
        } else if value == "new" || value == "more" {
            s.dialog = Some(Dialog::Filters);
        } else if let Some(i) = value.strip_prefix("built:").and_then(|i| i.parse::<usize>().ok()) {
            match BuiltIn::ALL.get(i) {
                Some(which) if which.asks() => s.dialog = Some(Dialog::Filters),
                Some(which) => s.apply_filter(FilterKind::BuiltIn(*which, Params::default()), highlight),
                None => {}
            }
        } else if let Some(i) = value.strip_prefix("custom:").and_then(|i| i.parse::<usize>().ok())
            && let Some(def) = s.project.filters.get(i).cloned()
        {
            s.apply_filter(FilterKind::Custom(def), highlight);
        }
    });
}

fn group_options(custom: &[String]) -> Vec<MenuOption> {
    // A resource view is grouped by Project's resource groups.
    if crate::views::forms::is_resource_view(crate::views::forms::shown_view()) {
        let now = crate::filters::resource_view().group;
        return crate::filters::ResourceGroup::ALL
            .iter()
            .enumerate()
            .map(|(i, group)| MenuOption::new("group-by", group.label(), &format!("resource:{i}")).checked(*group == now))
            .collect();
    }
    let mut options: Vec<MenuOption> = crate::filters::BUILT_IN_GROUPS
        .iter()
        .enumerate()
        .map(|(i, (name, _))| MenuOption::new("group-by", name, &format!("built:{i}")))
        .collect();
    if !custom.is_empty() {
        options.push(MenuOption::separator());
        for (i, name) in custom.iter().enumerate() {
            options.push(MenuOption::new("group-by", name, &format!("custom:{i}")));
        }
    }
    options.push(MenuOption::separator());
    options.push(MenuOption::new("group-by", "More Groups...", "more"));
    options
}

fn pick_group(state: &Entity<AppState>, value: &str, cx: &mut App) {
    if let Some(group) = value
        .strip_prefix("resource:")
        .and_then(|i| i.parse::<usize>().ok())
        .and_then(|i| crate::filters::ResourceGroup::ALL.get(i).copied())
    {
        crate::filters::set_resource_view(state, cx, |v| v.group = group);
        return;
    }
    state.edit(cx, |s| {
        if value == "more" {
            s.dialog = Some(Dialog::Groups);
        } else if let Some((name, spec)) = value
            .strip_prefix("built:")
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(crate::filters::built_in_group)
        {
            s.apply_group(name, spec);
        } else if let Some(group) = value
            .strip_prefix("custom:")
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| s.project.groups.get(i).cloned())
        {
            s.apply_group(&group.name, Some(group.spec));
        }
    });
}

// ---------------------------------------------------------------- Help tab

fn help_tab(k: &Kit<Ribbon>, cx: &mut App) -> Vec<AnyElement> {
    let checking = k.host.read(cx).working.is_some();
    vec![
        k.group_with("Help", false, vec![
            k.big("help-help", "help", "Help", true,
                act(|s| s.backstage = Some(BackstagePage::About)), cx),
            k.big("help-about", "training", "About", true,
                act(|s| s.backstage = Some(BackstagePage::About)), cx),
            k.menu(
                ("help-more", "whats-new"), "More", LARGE,
                crate::workspace::windows::help_menu(),
                |state, value, _, cx| crate::workspace::windows::pick_help(state, value, cx),
                cx,
            ),
        ]),
        // Never gated, which is the point. The server's own check needs no
        // sign in, so this is the one command that still answers when signing
        // in is the thing that is broken.
        k.group_with("Collaborate", false, vec![k.big(
            "help-check", "inspect", "Check Collaborate", !checking,
            |state, _, cx| crate::collaborate::health(state, cx), cx,
        )]),
    ]
}

// ---------------------------------------------------------------- pieces

impl RibbonView for Ribbon {
    type Host = Plan;

    fn host(&self) -> &Plan {
        &self.plan
    }

    fn frame(&mut self) -> &mut RibbonFrame {
        &mut self.frame
    }

    fn frame_ref(&self) -> &RibbonFrame {
        &self.frame
    }

    fn groups(&mut self, tab: RibbonTab, kit: &Kit<Self>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match tab {
            RibbonTab::Task => self.task_tab(kit, cx),
            RibbonTab::Resource => resource_tab(kit, cx),
            RibbonTab::Report => report_tab(kit, cx),
            RibbonTab::Project => project_tab(kit, cx),
            RibbonTab::View => view_tab(kit, cx),
            RibbonTab::Format => self.format_tab(kit, cx),
            RibbonTab::Help => help_tab(kit, cx),
            #[cfg(target_family = "wasm")]
            RibbonTab::Host => crate::web::host_groups(kit, cx),
        }
    }

    fn something_open(&self, cx: &App) -> bool {
        self.colour.is_some() || self.sizes.is_some() || self.family.read(cx).is_open()
    }
}

impl Render for Ribbon {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        alterion_shell::ribbon::render(self, cx)
    }
}

//! The View tab's Window menu and the Help tab's extra commands.
//!
//! Owned by the window and help work (Package 12 in `docs/MSP-PARITY.md`).
//! The ribbon takes both menus' rows from here, so New Window, Switch
//! Windows, Arrange All, Hide and Unhide, What's New and Feedback can be
//! added without the ribbon changing.
//!
//! Project's New Window opens another window onto the same plan, named
//! `Plan:2`, `Plan:3` and so on. Here that window shows the table and the
//! chart over the same `Entity<AppState>`, so an edit made in either is in
//! both, and scrolls on its own, which is what a second window is for. It
//! has no ribbon of its own: the commands stay on the main window, as one
//! ribbon serving every window of a plan does in Project.

use gpui::{
    AnyWindowHandle, App, Bounds, Context, Entity, Global, TitlebarOptions, Window, WindowBounds,
    WindowDecorations, WindowOptions, div, prelude::*, px, size,
};

use crate::controls::MenuOption;
use crate::keymap::Action;
use crate::state::{AppState, BackstagePage, Drafting, Edit, Hovered, OptionsPage, Pointing};
use crate::theme::ActiveTheme;
use crate::viewport::{ChartScroll, GridScroll, PaneScroll};
use crate::workspace::{Shared, run_action};

/// Where feedback goes: the project's issue tracker, opened in the browser.
const FEEDBACK_URL: &str = "https://github.com/Alterion-Software/Alterion-Open-Project/issues/new";

/// The rows of the View tab's Window menu.
pub fn window_menu() -> Vec<MenuOption> {
    vec![
        MenuOption::new("new-window", "New Window", "new"),
        MenuOption::new("switch-windows", "Switch Windows", "switch"),
        MenuOption::new("arrange-all", "Arrange All", "arrange"),
        MenuOption::separator(),
        MenuOption::new("hide", "Hide", "hide"),
        MenuOption::new("new-window", "Unhide", "unhide"),
        MenuOption::separator(),
        MenuOption::new("layout-left", "Table only", "table"),
        MenuOption::new("layout-right", "Chart only", "chart"),
    ]
}

/// Act on a row of the Window menu. Table only and Chart only are toggles,
/// as the panes' own maximise buttons are.
pub fn pick_window(state: &Entity<AppState>, value: &str, cx: &mut App) {
    match value {
        "new" => open_plan_window(state, cx),
        "switch" => switch_windows(cx),
        "arrange" => arrange_all(cx),
        "hide" => hide_active(cx),
        "unhide" => unhide_all(state, cx),
        "table" => run_action(state, Action::MaximiseTable, cx),
        _ => run_action(state, Action::MaximiseChart, cx),
    }
}

/// The windows this module opened, and the ones Hide put away.
#[derive(Default)]
struct Windows {
    opened: Vec<AnyWindowHandle>,
    hidden: Vec<AnyWindowHandle>,
    /// How many plan windows have been opened, for the `:2` in the title.
    /// Not reused when one closes, as Project does not reuse them.
    numbered: usize,
    /// Whether the closing listener is installed. It is installed once.
    watching: bool,
}

impl Global for Windows {}

fn windows(cx: &mut App) -> &mut Windows {
    cx.default_global::<Windows>()
}

/// New Window: another window onto this plan.
fn open_plan_window(state: &Entity<AppState>, cx: &mut App) {
    let number = {
        let registry = windows(cx);
        registry.numbered += 1;
        registry.numbered + 1
    };
    let title = format!("{}:{number}", state.read(cx).project.name);
    if !windows(cx).watching {
        windows(cx).watching = true;
        // The main window going is the plan going, so its other windows go
        // with it; otherwise the process would live on, holding the plan, in
        // windows that have no ribbon to save it from.
        cx.on_window_closed(|cx, closed| {
            let registry = windows(cx);
            registry.hidden.retain(|handle| handle.window_id() != closed);
            if let Some(at) = registry.opened.iter().position(|handle| handle.window_id() == closed) {
                registry.opened.remove(at);
                return;
            }
            for handle in std::mem::take(&mut registry.opened) {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
        })
        .detach();
    }
    let bounds = Bounds::centered(None, size(px(1200.0), px(760.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(640.0), px(400.0))),
        // A plan window has no title bar of its own drawn in the app, so the
        // system draws it, with the name the window goes by.
        titlebar: Some(TitlebarOptions { title: Some(title.clone().into()), ..Default::default() }),
        window_decorations: Some(WindowDecorations::Server),
        app_id: Some("alterion-open-project".into()),
        ..Default::default()
    };
    let plan = state.clone();
    let opening = cx.open_window(options, move |window, cx| cx.new(|cx| PlanWindow::new(plan, title, window, cx)));
    let state = state.clone();
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| match opened {
            Ok(handle) => windows(cx).opened.push(handle.into()),
            Err(why) => state.edit(cx, |s| s.note(format!("A new window could not be opened: {why:#}"))),
        });
    })
    .detach();
}

/// Switch Windows: bring the next window forward, in the order they were
/// opened, so repeating it walks through them all.
fn switch_windows(cx: &mut App) {
    let all = cx.windows();
    if all.len() < 2 {
        return;
    }
    let at = cx
        .active_window()
        .and_then(|active| all.iter().position(|handle| handle.window_id() == active.window_id()))
        .unwrap_or(0);
    let next = all[(at + 1) % all.len()];
    windows(cx).hidden.retain(|handle| handle.window_id() != next.window_id());
    let _ = next.update(cx, |_, window, _| window.activate_window());
}

/// Arrange All: every window of the plan the same size, side by side across
/// the screen, and brought forward. Where each one goes is the window
/// system's to decide, since gpui can size a window but not place it.
fn arrange_all(cx: &mut App) {
    let all = cx.windows();
    let Some(display) = cx.primary_display() else { return };
    let area = display.bounds().size;
    let share = size(area.width / all.len().max(1) as f32, area.height);
    for handle in all {
        let _ = handle.update(cx, |_, window, _| {
            window.resize(share);
            window.activate_window();
        });
    }
}

/// Hide: put the active window away, minimised, until Unhide brings it back.
fn hide_active(cx: &mut App) {
    let Some(active) = cx.active_window() else { return };
    let registry = windows(cx);
    if !registry.hidden.iter().any(|handle| handle.window_id() == active.window_id()) {
        registry.hidden.push(active);
    }
    let _ = active.update(cx, |_, window, _| window.minimize_window());
}

/// Unhide: bring back every window Hide put away.
fn unhide_all(state: &Entity<AppState>, cx: &mut App) {
    let hidden = std::mem::take(&mut windows(cx).hidden);
    if hidden.is_empty() {
        state.edit(cx, |s| s.note("No window is hidden."));
        return;
    }
    for handle in hidden {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }
}

/// A second window onto the plan: the table and the chart, with scrolling
/// of their own.
pub struct PlanWindow {
    title: String,
    state: Entity<AppState>,
    panes: Entity<crate::panes::Panes>,
}

impl PlanWindow {
    fn new(state: Entity<AppState>, title: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Scrolling, hovering and the pointer are each window's own; only
        // the plan is shared.
        let shared = Shared {
            state: state.clone(),
            hovered: Hovered(cx.new(|_| None)),
            pointing: Pointing(cx.new(|_| None)),
            drafting: Drafting(cx.new(|_| None)),
            grid_scroll: GridScroll(cx.new(|_| PaneScroll::default())),
            chart_scroll: ChartScroll(cx.new(|_| PaneScroll::default())),
        };
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        let panes = cx.new(|cx| crate::panes::Panes::new(&shared, window, cx));
        Self { title, state, panes }
    }
}

impl Render for PlanWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let font = cx.theme().font.clone();
        // The title follows the plan's name, as Project's window captions do.
        let name = self.state.read(cx).project.name.clone();
        if let Some((_, number)) = self.title.rsplit_once(':') {
            let wanted = format!("{name}:{number}");
            if wanted != self.title {
                window.set_window_title(&wanted);
                self.title = wanted;
            }
        }
        div().size_full().flex().flex_col().bg(c.bg).text_color(c.ink).font_family(font).child(self.panes.clone())
    }
}

/// The rows of the Help tab's More menu.
pub fn help_menu() -> Vec<MenuOption> {
    vec![
        MenuOption::new("settings", "Keyboard Shortcuts", "keys"),
        MenuOption::new("whats-new", "What's New", "new"),
        MenuOption::new("feedback", "Feedback", "feedback"),
    ]
}

/// Act on a row of the Help tab's More menu.
pub fn pick_help(state: &Entity<AppState>, value: &str, cx: &mut App) {
    match value {
        "new" => state.edit(cx, |s| {
            // The release notes page the first start after an update shows,
            // brought back on request.
            if crate::welcome::notes_for(crate::identity::IDENTITY.version).is_some() {
                s.greetings.insert(0, crate::welcome::Greeting::PatchNotes);
            } else {
                s.note(format!("There are no release notes for version {}.", crate::identity::IDENTITY.version));
            }
        }),
        "feedback" => {
            if crate::cloud::oauth::open_in_browser(FEEDBACK_URL).is_err() {
                state.edit(cx, |s| s.note(format!("The browser could not be opened. Feedback goes to {FEEDBACK_URL}")));
            }
        }
        _ => state.edit(cx, |s| {
            s.options_page = OptionsPage::Keyboard;
            s.backstage = Some(BackstagePage::Options);
        }),
    }
}

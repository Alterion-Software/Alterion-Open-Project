//! The root view: the window's layout, the status bar, the timers that keep
//! the plan in step with the world, and the keyboard.
//!
//! PORT: from `App`, `Workspace`, `StatusBar`, `run_action` and the timers in
//! dioxus-ref/src/main.rs. See `ARCHITECTURE.md` beside this file for how the
//! pieces fit.
//!
//! ```text
//!   Workspace (this file, root view, key context "Workspace")
//!   +- ribbon::TitleBar       chrome::drag_region + chrome::window_buttons
//!   +- ribbon::Ribbon         tab strip and the ribbon body
//!   +- error banner           (here)
//!   +- gantt::TimelineBand    when the timeline is on and the view has a chart
//!   +- panes::Panes           grid | chart, or the single-pane views
//!   +- status bar             (here)
//!   +- overlays, each a view that draws only while its state says so:
//!        backstage, popups, versions, spelling, context menu, dialogs,
//!        welcome (the splash is the separate launcher's now)
//! ```

use std::time::Duration;

use aop_core::{TaskMode, format_work};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, MouseButton, Render, SharedString, Window,
    actions, div, prelude::*, px,
};

use crate::keymap::{self, Action, Run};
use crate::settings::Settings;
use crate::state::{AppState, BackstagePage, Drafting, Edit, Hovered, PaneFocus, Pointing};
use crate::theme::{self, ActiveTheme, metrics, text};
use crate::viewport::{ChartScroll, GridScroll, PaneScroll};

/// The Window and Help menus' rows, owned by the window work.
pub(crate) mod windows;

actions!(aop, [Cancel]);

/// The handles every view is built with.
///
/// The plan's state, and the small pieces of shared transient state that the
/// old build provided as separate signals so that moving a pointer or typing
/// a letter did not redraw the plan. Each is its own entity here for the same
/// reason: a view that observes `hovered` is not woken by a change to the
/// plan, and the reverse.
#[derive(Clone)]
pub struct Shared {
    pub state: Entity<AppState>,
    pub hovered: Hovered,
    pub pointing: Pointing,
    pub drafting: Drafting,
    pub grid_scroll: GridScroll,
    pub chart_scroll: ChartScroll,
}

/// The close button's quit: asks about unsaved work, and closes the window
/// only once that is answered.
pub fn guarded_quit(state: &Entity<AppState>) -> impl Fn(&mut Window, &mut App) + 'static {
    let state = state.clone();
    move |_, cx| state.edit(cx, |s| s.guard(crate::state::PendingAction::Quit))
}

/// The plan's side of the welcome pages: which one is up, and what the
/// planner's answers change.
#[derive(Clone)]
pub struct Greeter(pub Entity<AppState>);

impl crate::welcome::WelcomeHost for Greeter {
    fn greeting(&self, cx: &App) -> Option<crate::welcome::Greeting> {
        self.0.read(cx).greetings.first().copied()
    }

    fn acknowledge_licence(&self, cx: &mut App) {
        self.0.edit(cx, |s| s.acknowledge_licence());
    }

    fn answered(&self, cx: &mut App) {
        self.0.edit(cx, |s| s.greeting_answered());
    }

    fn patch_notes(&self, cx: &App) -> bool {
        self.0.read(cx).patch_notes
    }

    fn set_patch_notes(&self, on: bool, cx: &mut App) {
        self.0.edit(cx, |s| s.patch_notes = on);
    }

    fn support_page(&self, cx: &App) -> bool {
        self.0.read(cx).support_page
    }

    fn set_support_page(&self, on: bool, cx: &mut App) {
        self.0.edit(cx, |s| s.support_page = on);
    }
}

impl Shared {
    fn new(state: Entity<AppState>, cx: &mut App) -> Self {
        Self {
            state,
            hovered: Hovered(cx.new(|_| None)),
            pointing: Pointing(cx.new(|_| None)),
            drafting: Drafting(cx.new(|_| None)),
            grid_scroll: GridScroll(cx.new(|_| PaneScroll::default())),
            chart_scroll: ChartScroll(cx.new(|_| PaneScroll::default())),
        }
    }
}

pub struct Workspace {
    shared: Shared,
    focus: FocusHandle,
    title_bar: Entity<crate::ribbon::TitleBar>,
    ribbon: Entity<crate::ribbon::Ribbon>,
    timeline: Entity<crate::gantt::TimelineBand>,
    panes: Entity<crate::panes::Panes>,
    backstage: Entity<crate::backstage::Backstage>,
    popups: Entity<crate::popups::CellPopups>,
    history: Entity<crate::versions::HistoryAndSync>,
    spelling: Entity<crate::views::SpellingPanel>,
    context_menu: Entity<crate::contextmenu::ContextMenuHost>,
    dialogs: Entity<crate::dialogs::DialogHost>,
    welcome: Entity<crate::welcome::Welcome<Greeter>>,
    /// The preferences as last written, so they are saved only when they
    /// actually differ. Seeded from the file rather than from the state; see
    /// the note where it is compared.
    written: Settings,
    /// The keymap as last handed to gpui, so bindings are reinstalled only
    /// when the keyboard page changed one.
    installed_keys: keymap::Keymap,
    /// Whether the first frame has been reported to the launcher.
    reported_ready: bool,
    /// Something outside asked for this window (a plan handed over by a
    /// later launch), so it should come to the front on the next render.
    come_forward: bool,
    /// The save whose card has its timers running, so each save sets its
    /// own once and not on every frame.
    toast_timed: Option<web_time::Instant>,
    /// Takes the keyboard back when whatever had it has gone.
    focus_home: alterion_shell::keymap::FocusHome,
    /// The AI assistant's side of the timer: the consent question and the
    /// plan as the assistant last saw it.
    assistant: crate::mcp::Assistant,
}

impl Workspace {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shared = Shared::new(state.clone(), cx);

        // Every write to the plan redraws the window, which is what the old
        // build's root signal did. Settings and the keymap ride on the same
        // notification, so a change to either is noticed wherever it came from.
        cx.observe(&state, |this, _, cx| {
            this.after_state_changed(cx);
            cx.notify();
        })
        .detach();
        cx.observe_window_appearance(window, |_, _, cx| cx.notify()).detach();
        // The account page belongs to the provider, so coming back to this
        // window is the moment to read the account's details again.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.account_maybe_changed(cx);
            }
        })
        .detach();
        let closing = state.clone();
        crate::chrome::guard_close(
            move |_, cx| {
                closing.edit(cx, |s| s.guard(crate::state::PendingAction::Quit));
                closing.read(cx).quit_requested
            },
            window,
            cx,
        );

        let keys = state.read(cx).keys.clone();
        keymap::install(&keys, fixed_bindings, cx);

        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        let this = Self {
            title_bar: cx.new(|cx| crate::ribbon::TitleBar::new(&shared, window, cx)),
            ribbon: cx.new(|cx| crate::ribbon::Ribbon::new(&shared, window, cx)),
            timeline: cx.new(|cx| crate::gantt::TimelineBand::new(&shared, window, cx)),
            panes: cx.new(|cx| crate::panes::Panes::new(&shared, window, cx)),
            backstage: cx.new(|cx| crate::backstage::Backstage::new(&shared, window, cx)),
            popups: cx.new(|cx| crate::popups::CellPopups::new(&shared, window, cx)),
            history: cx.new(|cx| crate::versions::HistoryAndSync::new(&shared, window, cx)),
            spelling: cx.new(|cx| crate::views::SpellingPanel::new(&shared, window, cx)),
            context_menu: cx.new(|cx| crate::contextmenu::ContextMenuHost::new(&shared, window, cx)),
            dialogs: cx.new(|cx| crate::dialogs::DialogHost::new(&shared, window, cx)),
            welcome: cx.new(|_| crate::welcome::Welcome::new(Greeter(shared.state.clone()))),
            shared,
            focus,
            written: Settings::load(),
            installed_keys: keys,
            reported_ready: false,
            come_forward: false,
            toast_timed: None,
            focus_home: alterion_shell::keymap::FocusHome::default(),
            assistant: crate::mcp::Assistant::default(),
        };
        this.start_timers(cx);

        // Work left behind by a session that never finished is offered back
        // once, at the start, rather than silently loaded over whatever was
        // opened.
        if let Some(found) = crate::recovery::find_abandoned().into_iter().next() {
            state.edit(cx, |s| s.dialog = Some(crate::state::Dialog::Recover(found)));
        }
        this
    }

    fn state(&self) -> &Entity<AppState> {
        &self.shared.state
    }

    /// Preferences and the keymap, after anything wrote to the plan's state.
    fn after_state_changed(&mut self, cx: &mut Context<Self>) {
        // Preferences are written whenever they actually differ from what is
        // on disk, rather than by each control that changes one remembering
        // to ask. Scattering the call is how a new setting silently fails to
        // persist. Seeded from the file rather than from the state, because
        // start up already changes one preference: the version this copy last
        // ran as is recorded before the first frame.
        let current = self.state().read(cx).settings();
        if current != self.written {
            current.save();
            self.written = current;
        }
        let keys = self.state().read(cx).keys.clone();
        if keys != self.installed_keys {
            keymap::install(&keys, fixed_bindings, cx);
            self.installed_keys = keys;
        }
        // View > Zoom > Entire Project / Selected Tasks need the chart's
        // width, which only the window has.
        if let Some(request) = self.state().read(cx).zoom_request {
            let width = self.shared.chart_scroll.0.read(cx).width;
            let state = self.state().clone();
            let scroll = self.shared.chart_scroll.0.clone();
            cx.defer(move |cx| {
                let target = state.update(cx, |s, cx| {
                    s.zoom_request = None;
                    let target = s.fit_zoom(request, width);
                    cx.notify();
                    target.map(|date| {
                        let (from, _) = aop_core::view::scale::chart_range(&s.project);
                        ((date - from).num_days() as f64 * crate::gantt::px_per_day(s) - 12.0).max(0.0)
                    })
                });
                if let Some(left) = target {
                    scroll.update(cx, |pane, cx| {
                        pane.left = left;
                        cx.notify();
                    });
                }
            });
        }
        // Once the unsaved changes question has been answered, the window
        // closes for real.
        if self.state().read(cx).quit_requested {
            crate::mcp::withdraw();
            cx.quit();
        }
    }

    /// Read the account's details again when this window comes back to the
    /// front, but only when somebody was sent to the provider's account page
    /// or it has been a while. The window gains the focus for a dozen
    /// reasons and none of the others is worth a request.
    fn account_maybe_changed(&mut self, cx: &mut Context<Self>) {
        let due = {
            let read = self.state().read(cx);
            read.session.is_some()
                && (read.account_page_opened
                    || read
                        .account_checked_at
                        .is_none_or(|at| at.elapsed() >= crate::state::ACCOUNT_RECHECK))
        };
        if !due {
            return;
        }
        let state = self.state().clone();
        state.edit(cx, |s| {
            s.account_page_opened = false;
            s.account_checked_at = Some(web_time::Instant::now());
        });
        crate::collaborate::refresh_account(&state, cx);
    }

    /// Every timer the old `App` started with `use_future`, each now a task
    /// that ends when the workspace does.
    fn start_timers(&self, cx: &mut Context<Self>) {
        // Snapshot the plan on a timer so that a crash, a kill, or a power cut
        // costs at most one interval of work. Nothing is written while the
        // plan matches its file.
        every(cx, Duration::from_secs(crate::recovery::INTERVAL_SECONDS), |this, cx| {
            this.state().read(cx).snapshot();
        });

        // Options > Save > Auto save. Checked often and written only when
        // due, so the window is not redrawn on every tick.
        every(cx, Duration::from_secs(20), |this, cx| {
            if this.state().read(cx).autosave_due() {
                this.state().edit(cx, |s| s.autosave());
            }
        });

        // What arrives on the live socket. The socket runs on a thread of its
        // own and the plan may only be written where the interface is, so
        // arrivals are collected here. The write is taken only when something
        // is actually queued, because a write redraws the window.
        every(cx, Duration::from_millis(crate::state::LIVE_POLL_MILLIS), |this, cx| {
            let anything = this
                .state()
                .read(cx)
                .live
                .as_ref()
                .is_some_and(crate::cloud::live::Live::has_incoming);
            if anything {
                this.state().edit(cx, |s| s.poll_live());
            }
        });

        // What goes out: where this planner is, and the work they have done.
        // `announce` takes `&self`, so moving a mouse never redraws the window.
        //
        // Its own timer because the two directions want different things.
        // What arrives should arrive as soon as it is there; what is sent is
        // capped however fast a mouse moves, and the socket does the capping.
        every(cx, Duration::from_millis(crate::state::EPHEMERAL_POLL_MILLIS), |this, cx| {
            // The one line that says this loop is still alive. It is the
            // failure that cost a day: the loop ran once and then stopped,
            // and every symptom of that looked like a fault in what it calls
            // rather than in whether it was called.
            static TURNS: crate::applog::Tally =
                crate::applog::Tally::new("live timer", crate::applog::HEARTBEAT_MILLIS);
            let at = *this.shared.pointing.0.read(cx);
            let draft = this.shared.drafting.0.read(cx).clone();
            TURNS.note(format_args!("pointer {at:?}"));
            let state = this.state().clone();
            let (held, due, unanswered) = {
                let live = state.read(cx);
                if live.live.is_none() {
                    return;
                }
                live.announce(at, draft);
                (live.held_work_due(), live.stream_due(), live.stream_unanswered())
            };
            crate::applog::applog_verbose!(
                "live timer: held {held}, due {due}, unanswered {unanswered}"
            );
            // A batch nobody answered first, because until it is given up on
            // nothing else can be offered at all.
            if unanswered {
                state.edit(cx, |s| s.gave_up_on_batch());
            }
            // Somebody else's work that waited for a cell editor to close goes
            // in before anything is offered against a cursor it has moved.
            if held {
                state.edit(cx, |s| s.apply_held_live());
            }
            if due {
                state.edit(cx, |s| s.stream_changes());
            }
            if state.read(cx).snapshot_wanted() {
                crate::collaborate::send_snapshot(&state, cx);
            }
        });

        // Work a save asked to be sent, when there is no live session to
        // carry it. Its own timer, because the live one gives up as soon as
        // there is no socket, and no socket is the case this exists for.
        every(cx, Duration::from_millis(crate::state::SAVE_SYNC_POLL_MILLIS), |this, cx| {
            if this.state().read(cx).sync_after_save_due() {
                let state = this.state().clone();
                crate::collaborate::sync(&state, cx);
            }
        });

        // The local copy of a plan that came off a server, kept up to date so
        // that closing the window does not lose work with no file behind it.
        every(cx, Duration::from_millis(crate::state::LOCAL_COPY_AFTER_MILLIS / 4), |this, cx| {
            if this.state().read(cx).local_copy_due() {
                this.state().edit(cx, |s| s.write_local_copy());
            }
        });

        // Plans handed over by later launches. The last one only, because
        // they are all a request to open a plan and only one is open at a
        // time.
        every(cx, Duration::from_millis(HANDOFF_POLL_MILLIS), |this, cx| {
            let Some(handed) = crate::handoff::arrivals().pop() else {
                return;
            };
            match handed {
                // Nothing is fetched here. The link names a server, and which
                // server belongs in front of the person before a request goes.
                crate::handoff::Handed::Link(link) => {
                    this.state().edit(cx, |s| s.open_link_asked(&link))
                }
                // Through the guard, not around it: a plan arriving from the
                // file manager may not throw away unsaved work either.
                crate::handoff::Handed::Path(path) => this
                    .state()
                    .edit(cx, |s| s.guard(crate::state::PendingAction::Open(path))),
            }
            this.come_forward = true;
            cx.notify();
        });

        // The AI assistant: its requests are carried out here, on the
        // interface thread, so they edit the plan the planner is looking at.
        every(cx, Duration::from_millis(crate::mcp::POLL_MILLIS), |this, cx| {
            let state = this.state().clone();
            crate::mcp::tick(&state, &mut this.assistant, cx);
        });

        // Look for a newer release once, quietly, and only if that has been
        // asked for. After a moment, so a slow name resolution is not the
        // first thing a start up does. Not in the browser, where the page
        // that served the program is its update.
        #[cfg(not(target_family = "wasm"))]
        cx.spawn(async move |this, cx| {
            crate::updates::sweep_previous();
            cx.background_executor()
                .timer(Duration::from_secs(crate::updates::STARTUP_DELAY_SECONDS))
                .await;
            let _ = this.update(cx, |this, cx| {
                let state = this.state().clone();
                crate::updates::ask_in_background(&state, cx);
            });
        })
        .detach();

    }

    /// Open the plan named on the command line once the first frame has been
    /// drawn.
    fn after_first_frame(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        if self.reported_ready {
            return;
        }
        self.reported_ready = true;
        let state = self.state().clone();
        window.on_next_frame(move |_, cx| {
            crate::applog::applog!("window: first frame drawn");
            // The plan named on the command line is opened after the first
            // paint, not during it, so a large plan's parse is never what
            // keeps the window black.
            if let Some(what) = crate::state::asked_for_on_the_command_line() {
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_millis(350)).await;
                    cx.update(|cx| state.edit(cx, |s| s.open_what_was_asked(what)));
                })
                .detach();
            }
        });
    }

    /// The card saying a file was just written, while it is still wanted.
    /// The first frame that draws a save starts the two timers that end it:
    /// the Save button's tick, and the card itself.
    fn saved_toast(&mut self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let saved = self.state().read(cx).saved.clone()?;
        if saved.has_expired() {
            return None;
        }
        if self.toast_timed != Some(saved.at) {
            self.toast_timed = Some(saved.at);
            alterion_shell::notice::redraw_after(alterion_shell::notice::SAVED_FLASH, cx);
            alterion_shell::notice::redraw_after(alterion_shell::notice::TOAST_LIFETIME, cx);
        }
        let state = self.state().clone();
        let at = saved.at;
        Some(alterion_shell::notice::saved_toast(
            &saved,
            move |_, cx| {
                state.edit(cx, |s| {
                    if s.saved.as_ref().is_some_and(|saved| saved.at == at) {
                        s.saved = None;
                    }
                })
            },
            cx,
        ))
    }

    fn run(&mut self, Run(action): &Run, _window: &mut Window, cx: &mut Context<Self>) {
        if self.something_modal(cx) {
            crate::applog::applog_verbose!("key: {action:?} swallowed, something modal is up");
            return;
        }
        crate::applog::applog_verbose!("key: {action:?}");
        let state = self.state().clone();
        run_action(&state, *action, cx);
    }

    /// Never steal keys while a cell editor, a dialog or a menu is up, or
    /// while a start up page is waiting to be answered: nothing behind one of
    /// those is meant to be reachable, and a shortcut would reach it.
    fn something_modal(&self, cx: &App) -> bool {
        let s = self.state().read(cx);
        s.editing.is_some()
            || s.dialog.is_some()
            || s.backstage.is_some()
            || s.context_menu.is_some()
            || !s.greetings.is_empty()
    }

    /// Escape puts down whatever the chart is holding. It is not a bindable
    /// action because it never means anything else.
    fn cancel(&mut self, _: &Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        // The same guard as every other key: behind a dialog, a menu or a
        // cell editor, Escape belongs to that and not to the chart.
        if self.something_modal(cx) {
            return;
        }
        let holding = {
            let s = self.state().read(cx);
            s.draw_tool.is_some() || s.selected_drawing.is_some()
        };
        // Read first, so an Escape with nothing to put down does not write
        // the plan's state and redraw the window for nothing.
        if !holding {
            return;
        }
        self.state().edit(cx, |s| {
            if s.draw_tool.is_some() {
                s.arm_draw_tool_off();
            } else if s.selected_drawing.is_some() {
                s.selected_drawing = None;
            }
        });
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let s = self.state().read(cx);
        let tasks = s.project.tasks.len();
        let percent = s.project.percent_complete();
        let currency = s.project.currency_symbol.clone();
        let zoom = s.zoom;
        let status = s.status.clone();
        let available = s.update_found.as_ref().map(|found| found.version.clone());
        let (finish, cost, work, critical, overallocated) = match &s.report {
            Ok(report) => (
                crate::state::format_date(report.finish),
                format!("{currency}{:.2}", report.total_cost),
                format_work(report.total_work_minutes),
                report.critical_task_count,
                report.overallocations.len(),
            ),
            Err(_) => ("-".into(), "-".into(), "-".into(), 0, 0),
        };
        let duration = s
            .report
            .as_ref()
            .map(|r| aop_core::format_duration_with(r.duration_minutes, false, s.project.duration_units()))
            .unwrap_or_else(|_| "-".into());

        let chip = |text: String| div().whitespace_nowrap().child(text);
        let zoom_button = |id: &'static str, glyph: &'static str, inward: bool, state: Entity<AppState>| {
            div()
                .id(id)
                .tooltip(crate::controls::Tooltip::text(if inward { "Zoom In" } else { "Zoom Out" }))
                .w(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .hover(move |s| s.bg(c.hover).text_color(c.accent_bright))
                .on_click(move |_, _, cx| {
                        run_action(&state, if inward { Action::ZoomIn } else { Action::ZoomOut }, cx)
                })
                .child(glyph)
        };
        let update_state = self.state().clone();

        div()
            .h(px(metrics::STATUS_BAR_H))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(14.0))
            .px(px(10.0))
            .bg(c.surface_2)
            .border_t_1()
            .border_color(c.line)
            .text_size(px(text::SMALL))
            .text_color(c.ink_soft)
            .child(chip(status))
            .child(chip("New Tasks: Auto Scheduled".into()))
            .child(div().flex_1())
            .child(chip(format!("{tasks} tasks")))
            .child(chip(format!("{critical} critical")))
            .child(chip(format!("Duration {duration}")))
            .child(chip(format!("Finish {finish}")))
            .child(chip(format!("Work {work}")))
            .child(chip(format!("Cost {cost}")))
            .child(chip(format!("{percent}% complete")))
            .when(overallocated > 0, |bar| {
                bar.child(
                    chip(format!("\u{26a0} {overallocated} overallocated"))
                        .text_color(c.warn)
                        .font_weight(gpui::FontWeight::SEMIBOLD),
                )
            })
            // Quiet, and out of the way. A new version is worth knowing about
            // and is not worth a modal in front of somebody's work.
            .when_some(available, |bar, version| {
                bar.child(
                    div()
                        .id("update-chip")
                        .text_color(c.accent_bright)
                        .hover(|s| s.underline())
                        .tooltip(crate::controls::Tooltip::text("A newer version is available"))
                        .on_click(move |_, _, cx| {
                            update_state.edit(cx, |s| {
                                s.dialog = Some(crate::state::Dialog::UpdateAvailable)
                            })
                        })
                        .child(format!("Version {version} available")),
                )
            })
            .child(
                div()
                    .flex()
                    .h(px(19.0))
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .child(zoom_button("zoom-out", "\u{2212}", false, self.state().clone()))
                    .child(
                        div()
                            .min_w(px(62.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_l_1()
                            .border_r_1()
                            .border_color(c.line)
                            .child(zoom.label()),
                    )
                    .child(zoom_button("zoom-in", "+", true, self.state().clone())),
            )
    }
}

/// The bindings that are not part of the keymap: the text inputs' editing
/// keys, and Escape for the workspace. Cleared and reinstalled with the
/// keymap, so they are built by a function rather than once.
fn fixed_bindings() -> Vec<gpui::KeyBinding> {
    let mut bindings = crate::controls::text_input_bindings();
    bindings.push(gpui::KeyBinding::new("escape", Cancel, Some(keymap::CONTEXT)));
    bindings
}

/// How often to look for a link handed over by another launch. Slow enough
/// to cost nothing, quick enough that clicking a link and having the window
/// answer feels like one action.
const HANDOFF_POLL_MILLIS: u64 = 250;

/// Run `tick` on the workspace every `interval` until the workspace is gone.
fn every(
    cx: &mut Context<Workspace>,
    interval: Duration,
    tick: impl Fn(&mut Workspace, &mut Context<Workspace>) + 'static,
) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(interval).await;
            if this.update(cx, |this, cx| tick(this, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = self.state().read(cx).theme;
        theme::sync(choice, window, cx);
        self.after_first_frame(window, cx);
        if std::mem::take(&mut self.come_forward) {
            // Best effort: a window manager is entitled to refuse, and
            // Wayland compositors will mark the window as wanting attention
            // instead. The plan still opens in this window, which is what
            // matters.
            window.activate_window();
        }
        // Every shortcut in this application hangs off the workspace's key
        // context, and a key goes to whatever holds the focus. When whatever
        // held it goes away (a closed dialog, a cell editor put down) nothing
        // does, and nothing holding the focus is indistinguishable from every
        // shortcut being broken. So the workspace takes it back.
        // And not only when nothing holds it: the dialog host and the File
        // menu's fields outlive what they show, so the focus is usually left
        // on one of them, alive and no longer drawn. See `FocusHome`.
        let away = self.something_modal(cx);
        self.focus_home.keep(&self.focus, away, window, cx);

        let c = *cx.colours();
        let font = cx.theme().font.clone();
        let (backstage, dialog, menu, editing, spelling, sync, greeting, show_timeline, view, error) = {
            let s = self.state().read(cx);
            (
                s.backstage.is_some(),
                s.dialog.is_some(),
                s.context_menu.is_some(),
                s.editing.is_some(),
                s.spelling_open,
                s.sync_open,
                !s.greetings.is_empty(),
                s.show_timeline,
                s.view,
                s.schedule_error(),
            )
        };
        let fix_state = self.state().clone();
        let toast = self.saved_toast(cx);

        div()
            .id("workspace")
            .key_context(keymap::CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::run))
            .on_action(cx.listener(Self::cancel))
            .capture_any_mouse_down(|event, window, cx| {
                if event.button == MouseButton::Left && crate::chrome::begin_resize(event.position, window) {
                    cx.stop_propagation();
                }
            })
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(c.bg)
            .text_color(c.ink)
            .font_family(font)
            .text_size(px(text::BODY))
            .border_1()
            .border_color(c.line_soft)
            // The backstage covers the window, so what is under it is not
            // drawn at all. On a plan of a hundred and fifty thousand tasks
            // the chart would otherwise still be laid out and painted in full
            // behind an opaque page, every frame, for nobody. The views keep
            // their own state while they are not drawn, so coming back finds
            // them as they were.
            .when(!backstage, |root| {
                root.child(self.title_bar.clone())
                    .child(self.ribbon.clone())
                    .when_some(error, |root, message| {
                        root.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(8.0))
                                .px(px(12.0))
                                .py(px(6.0))
                                .bg(c.danger_bg)
                                .border_b_1()
                                .border_color(c.danger)
                                .text_size(px(text::SMALL))
                                .text_color(c.danger)
                                .child(crate::icons::icon("warning", 15.0, cx).flex_none())
                                .child(div().flex_1().min_w_0().child(message))
                                .child(
                                    crate::controls::Button::new("fix-issue", "Fix this...")
                                        .danger()
                                        .on_click(move |_, _, cx| {
                                            fix_state.edit(cx, |s| s.dialog = Some(crate::state::Dialog::FixIssue))
                                        }),
                                ),
                        )
                    })
                    .when(show_timeline && view.has_chart(), |root| root.child(self.timeline.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .bg(c.bg)
                            .child(view_bar(view.label(), cx))
                            .child({
                                let own = div().flex_1().min_w_0().flex().child(self.panes.clone());
                                #[cfg(target_family = "wasm")]
                                let own = windows::tabs::around(
                                    own.into_any_element(),
                                    self.state().read(cx).project.name.clone().into(),
                                    cx,
                                );
                                own
                            }),
                    )
                    .when(self.state().read(cx).advanced.show_status_bar, |root| root.child(self.status_bar(cx)))
            })
            .when(backstage, |root| root.child(self.backstage.clone()))
            .when(editing, |root| root.child(self.popups.clone()))
            .when(sync, |root| root.child(self.history.clone()))
            .when(spelling, |root| root.child(self.spelling.clone()))
            .when(menu, |root| root.child(self.context_menu.clone()))
            // Over the File menu, under a dialog: a failure is a dialog, and
            // the card is for what worked.
            .children(toast)
            .when(dialog, |root| root.child(self.dialogs.clone()))
            // Last, so it sits over everything else. On a first run the
            // licence is the only thing on screen and nothing behind it is
            // reachable until it has been answered.
            .when(greeting, |root| root.child(self.welcome.clone()))
            .child(crate::chrome::resize_edges(window))
    }
}

/// The narrow bar down the left of the panes naming the view, as Project
/// writes it.
///
/// The old sheet turned the label on its side with a rotation; gpui lays text
/// out in lines and cannot turn it, so the letters are stacked one above the
/// next instead, in capitals, which reads the same way down the bar.
fn view_bar(label: &str, cx: &App) -> impl IntoElement {
    let c = cx.colours();
    div()
        .w(px(22.0))
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .bg(c.surface_2)
        .border_r_1()
        .border_color(c.line)
        .text_size(px(10.5))
        .line_height(px(12.0))
        .text_color(c.ink_soft)
        .children(label.to_uppercase().chars().map(|letter| {
            // A space is a gap the height of a letter, not nothing.
            div().h(px(12.0)).child(if letter == ' ' { SharedString::default() } else { letter.to_string().into() })
        }))
}

/// Carry out one action, however it was asked for: a key, a ribbon button or
/// a menu row. Public so the ribbon and the context menus run exactly what
/// the keyboard runs.
pub fn run_action(state: &Entity<AppState>, action: Action, cx: &mut App) {
    use crate::state::{Column, Dialog, PendingAction};

    match action {
        Action::New => state.edit(cx, |s| s.backstage = Some(BackstagePage::New)),
        Action::Open => state.edit(cx, |s| s.backstage = Some(BackstagePage::Open)),
        Action::Save => state.edit(cx, |s| {
            if !s.save() {
                s.backstage = Some(BackstagePage::SaveAs);
            }
        }),
        Action::SaveAs => state.edit(cx, |s| s.backstage = Some(BackstagePage::SaveAs)),
        Action::Print => state.edit(cx, |s| s.backstage = Some(BackstagePage::Print)),
        Action::Export => state.edit(cx, |s| s.backstage = Some(BackstagePage::Export)),
        Action::CloseProject => state.edit(cx, |s| s.guard(PendingAction::CloseProject)),

        Action::Undo => state.edit(cx, |s| s.undo()),
        Action::Redo => state.edit(cx, |s| s.redo()),
        Action::Cut => state.edit(cx, |s| s.cut_selected()),
        Action::Copy => state.edit(cx, |s| s.copy_selected()),
        Action::Paste => state.edit(cx, |s| s.paste()),
        Action::Delete => state.edit(cx, |s| s.delete_selected()),
        Action::EditCell => state.edit(cx, |s| {
            if let Some(row) = s.primary() {
                s.editing = Some((row, Column::Name));
            }
        }),
        Action::Find => state.edit(cx, |s| s.dialog = Some(Dialog::FindReplace { replace: false })),
        Action::Replace => state.edit(cx, |s| s.dialog = Some(Dialog::FindReplace { replace: true })),
        Action::PasteSpecial => state.edit(cx, |s| s.dialog = Some(Dialog::PasteSpecial)),
        Action::InsertHyperlink => state.edit(cx, |s| s.dialog = Some(Dialog::Hyperlink)),
        Action::GoTo => state.edit(cx, |s| s.dialog = Some(Dialog::GoTo)),

        Action::InsertTask => state.edit(cx, |s| s.insert_task()),
        Action::InsertMilestone => state.edit(cx, |s| s.insert_milestone()),
        Action::InsertSummary => state.edit(cx, |s| s.insert_summary()),
        Action::Indent => state.edit(cx, |s| s.indent_selected()),
        Action::Outdent => state.edit(cx, |s| s.outdent_selected()),
        Action::MoveUp => state.edit(cx, |s| s.move_selected(-1)),
        Action::MoveDown => state.edit(cx, |s| s.move_selected(1)),
        Action::Link => state.edit(cx, |s| s.link_selected()),
        Action::Unlink => state.edit(cx, |s| s.unlink_selected()),
        Action::TaskInformation => state.edit(cx, |s| {
            if let Some(row) = s.primary() {
                s.dialog = Some(Dialog::TaskInformation(row));
            }
        }),
        Action::ToggleActive => state.edit(cx, |s| s.toggle_active()),
        Action::ManuallySchedule => state.edit(cx, |s| s.set_task_mode(TaskMode::Manual)),
        Action::AutoSchedule => state.edit(cx, |s| s.set_task_mode(TaskMode::Auto)),
        Action::RespectLinks => state.edit(cx, |s| s.respect_links()),
        Action::UpdateTasks => state.edit(cx, |s| s.dialog = Some(Dialog::UpdateTasks)),

        Action::ProjectInformation => {
            state.edit(cx, |s| s.dialog = Some(Dialog::ProjectInformation))
        }
        Action::AssignResources => state.edit(cx, |s| s.dialog = Some(Dialog::AssignResources)),
        Action::SetBaseline => state.edit(cx, |s| s.set_baseline()),
        Action::ScrollToTask => state.edit(cx, |s| s.scroll_to_task()),

        Action::ZoomIn => state.edit(cx, |s| s.zoom = s.zoom.zoom_in()),
        Action::ZoomOut => state.edit(cx, |s| s.zoom = s.zoom.zoom_out()),
        Action::ToggleTimeline => state.edit(cx, |s| s.show_timeline = !s.show_timeline),
        Action::ToggleCriticalPath => state.edit(cx, |s| s.show_critical = !s.show_critical),
        Action::ToggleOutlineNumber => {
            state.edit(cx, |s| s.show_outline_number = !s.show_outline_number)
        }
        Action::ExpandAll => state.edit(cx, |s| s.expand_all(false)),
        Action::CollapseAll => state.edit(cx, |s| s.expand_all(true)),
        Action::ShowSubtasks => state.edit(cx, |s| s.collapse_selected(false)),
        Action::HideSubtasks => state.edit(cx, |s| s.collapse_selected(true)),
        Action::MaximiseTable => state.edit(cx, |s| s.toggle_pane(PaneFocus::TableOnly)),
        Action::MaximiseChart => state.edit(cx, |s| s.toggle_pane(PaneFocus::ChartOnly)),

        Action::SelectDown => state.edit(cx, |s| {
            if let Some(row) = s.primary().map(|row| row + 1)
                && row < s.project.tasks.len()
            {
                s.select(row);
            }
        }),
        Action::SelectUp => state.edit(cx, |s| {
            if let Some(row) = s.primary().and_then(|row| row.checked_sub(1)) {
                s.select(row);
            }
        }),
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Entity, FocusHandle, TestAppContext, Window, div, prelude::*};

    use super::{fixed_bindings, run_action};
    use crate::keymap::{self, Keymap, Run};
    use crate::state::{AppState, Dialog};

    /// The workspace's keyboard plumbing without its timers, sockets and
    /// settings file: the key context every shortcut is bound in, the real
    /// keymap and `run_action`, `FocusHome`, and a dialog host that keeps
    /// its focus handle after its dialog is closed, as the real one does.
    struct Root {
        state: Entity<AppState>,
        focus: FocusHandle,
        dialog_focus: FocusHandle,
        home: alterion_shell::keymap::FocusHome,
    }

    impl Render for Root {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let dialog = self.state.read(cx).dialog.is_some();
            self.home.keep(&self.focus, dialog, window, cx);
            let state = self.state.clone();
            div()
                .key_context(keymap::CONTEXT)
                .track_focus(&self.focus)
                .on_action(move |Run(action): &Run, _, cx| {
                    if state.read(cx).dialog.is_none() {
                        run_action(&state, *action, cx);
                    }
                })
                .size_full()
                .when(dialog, |root| root.child(div().track_focus(&self.dialog_focus).size_full()))
        }
    }

    /// Phase / Child A / Child B / Standalone, with Child B selected.
    fn outlined() -> AppState {
        let mut state = AppState::new();
        state.project.tasks.clear();
        state.project.links.clear();
        for name in ["Phase", "Child A", "Child B", "Standalone"] {
            state.project.push_task(name, aop_core::MINUTES_PER_DAY);
        }
        state.project.tasks[1].outline_level = 1;
        state.project.tasks[2].outline_level = 1;
        state.reschedule();
        state.selection = vec![2];
        state
    }

    fn window(cx: &mut TestAppContext) -> (Entity<Root>, Entity<AppState>, &mut gpui::VisualTestContext) {
        cx.update(|cx| keymap::install(&Keymap::default(), fixed_bindings, cx));
        let state = cx.new(|_| outlined());
        let held = state.clone();
        let (root, cx) = cx.add_window_view(move |window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            cx.observe(&held, |_, _, cx| cx.notify()).detach();
            Root { state: held, focus, dialog_focus: cx.focus_handle(), home: Default::default() }
        });
        cx.run_until_parked();
        (root, state, cx)
    }

    fn levels(state: &Entity<AppState>, cx: &mut gpui::VisualTestContext) -> Vec<u16> {
        state.read_with(cx, |s, _| s.project.tasks.iter().map(|t| t.outline_level).collect())
    }

    #[gpui::test]
    fn project_outline_keys_reach_the_plan(cx: &mut TestAppContext) {
        let (_, state, cx) = window(cx);

        cx.simulate_keystrokes("alt-shift-right");
        assert_eq!(levels(&state, cx), vec![0, 1, 2, 0], "Alt+Shift+Right indents Child B");
        cx.simulate_keystrokes("alt-shift-left");
        assert_eq!(levels(&state, cx), vec![0, 1, 1, 0], "Alt+Shift+Left outdents it again");

        cx.simulate_keystrokes("alt-shift-up");
        let order = |cx: &mut gpui::VisualTestContext| {
            state.read_with(cx, |s, _| s.project.tasks.iter().map(|t| t.name.clone()).collect::<Vec<_>>())
        };
        assert_eq!(order(cx), ["Phase", "Child B", "Child A", "Standalone"], "Alt+Shift+Up moves it up");
        cx.simulate_keystrokes("alt-shift-down");
        assert_eq!(order(cx), ["Phase", "Child A", "Child B", "Standalone"], "Alt+Shift+Down moves it back");

        // Hide and show the summary's subtasks, as each platform reports the
        // keys: Linux folds the Shift into the character (`alt-_`, `alt-+`,
        // `alt-*`), Windows and macOS keep it (`alt-shift--`, `alt-shift-=`).
        let collapsed = |cx: &mut gpui::VisualTestContext| state.read_with(cx, |s, _| s.project.tasks[0].collapsed);
        for (hide, show) in [("alt-_", "alt-+"), ("alt-shift--", "alt-shift-="), ("alt-shift-subtract", "alt-shift-add")] {
            state.update(cx, |s, _| s.selection = vec![0]);
            cx.simulate_keystrokes(hide);
            assert!(collapsed(cx), "{hide} hides the subtasks");
            cx.simulate_keystrokes(show);
            assert!(!collapsed(cx), "{show} shows them");
        }
        state.update(cx, |s, _| s.project.tasks[0].collapsed = true);
        cx.simulate_keystrokes("alt-*");
        assert!(!collapsed(cx), "Alt+Shift+Asterisk shows every subtask");
    }

    #[gpui::test]
    fn the_shortcuts_still_work_after_a_dialog_has_had_the_keyboard(cx: &mut TestAppContext) {
        let (root, state, cx) = window(cx);

        // A dialog opens and takes the keyboard, as the dialog host does.
        state.update(cx, |s, cx| {
            s.dialog = Some(Dialog::Message { title: "Note".into(), body: "Read me".into() });
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.focus(&root.read(cx).dialog_focus.clone(), cx));
        cx.run_until_parked();

        // Closed. The host's handle is still alive and still has the focus.
        state.update(cx, |s, cx| {
            s.dialog = None;
            cx.notify();
        });
        cx.run_until_parked();

        cx.simulate_keystrokes("alt-shift-right");
        assert_eq!(levels(&state, cx), vec![0, 1, 2, 0], "the key reached the plan, not the closed dialog");
    }
}

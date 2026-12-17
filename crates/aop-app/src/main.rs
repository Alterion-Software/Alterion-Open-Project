//! Alterion Open Project: a project scheduler with a critical path engine,
//! a Gantt chart, and a ribbon that follows Microsoft Project's layout.
//!
//! The interface is gpui. See `ARCHITECTURE.md` beside this file.

// Windows gives a program a console unless it is told otherwise, so a release
// build would open a black terminal behind the window. Kept in debug builds,
// where printing to a console is how anything gets diagnosed.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backstage;
mod charts;
mod cloud;
mod collaborate;
mod contextmenu;
mod cursors;
mod dialogs;
mod dictionary;
mod extra_dialogs;
mod filters;
mod filter_dialogs;
mod find_replace;
mod gantt;
mod grid;
mod identity;
mod keymap;
mod macros;
mod mcp;
mod paint;
mod panes;
mod pert_risk;
mod popups;
mod preview;
mod project_options;
mod recovery;
mod reporting;
mod ribbon;
mod settings;
mod state;
mod taskdialogs;
mod taskfields;
mod updates;
mod usage;
mod versions;
mod viewport;
mod views;
#[cfg(target_family = "wasm")]
mod web;
#[cfg(test)]
mod web_export;
mod workspace;

// What every Alterion application shares, under the names this crate has
// always used for them, so `crate::controls::Button` still reads as it did.
use alterion_shell::{
    applog, chrome, controls, floating, fontlist, fonts, handoff, icons, spooler, theme, welcome,
};

use aop_core::APP_NAME;
use gpui::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, point,
    prelude::*, px, size,
};

/// The browser build is started by the page, which calls the exported
/// `start` with its options once the module has loaded; see `web.rs`.
#[cfg(target_family = "wasm")]
fn main() {}

#[cfg(not(target_family = "wasm"))]
fn main() {
    alterion_shell::identity::init(&identity::IDENTITY);

    // The launcher asks for an update check before anything else, as a run of
    // its own with no window. It never reaches the handoff: an argument of
    // `--update` is not a plan to pass to a copy already open.
    if std::env::args().nth(1).as_deref() == Some("--update") {
        std::process::exit(updates::run_for_launcher());
    }

    // A link clicked, or a plan double clicked, while this application is
    // already open belongs in the window that is already open. Two copies of
    // one plan, each with its own change log and its own sync cursor, is the
    // drift the sync protocol has a whole case for detecting, and starting one
    // from the file manager would be making it happen.
    if handoff::claim(handed_argument().as_ref()) == handoff::Claim::HandedOver {
        return;
    }

    // After the handoff, never before it. The log is truncated when it opens,
    // and a launch that only passes its argument along and exits would
    // otherwise cut the log of the session that is still running, from
    // underneath a file handle that copy is still writing through.
    applog::start();
    applog::bridge();

    // Only the copy that won the handoff listens for an assistant, so a
    // launch that passes its file along never replaces the ticket of the copy
    // the assistant should be talking to.
    mcp::start(&settings::Settings::load());

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(|cx: &mut App| {
            fonts::register(cx);
            // A palette before the first render, so nothing reads a theme
            // that is not there; the workspace corrects it to the choice and
            // the desktop on its first frame.
            cx.set_global(theme::Theme::new(theme::Palette::Dark));

            // Started by the launcher, the window waits for its splash to be
            // gone: ready is said as soon as there is something to show, and
            // the window opens when the launcher answers. A launcher that never
            // answers is outwaited, so a crashed splash cannot hide the editor.
            match launcher_handshake() {
                Some(go) => {
                    cx.spawn(async move |cx| {
                        let since = web_time::Instant::now();
                        while !go.exists() && since.elapsed() < GO_TIMEOUT {
                            cx.background_executor().timer(std::time::Duration::from_millis(15)).await;
                        }
                        let _ = alterion_fs::remove_file(&go);
                        cx.update(open_main_window);
                    })
                    .detach();
                }
                None => open_main_window(cx),
            }
            // One window is the whole application, so the window going is
            // the application going. gpui keeps running with no windows
            // unless told otherwise, which would leave a process with no
            // interface holding the handoff socket, so that every later
            // launch handed its plan to nothing. The window only goes once
            // the close guard in `chrome` has let it.
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    mcp::withdraw();
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}

#[cfg(not(target_family = "wasm"))]
/// How long the editor waits for the launcher's splash to close before it
/// opens its window regardless.
const GO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(not(target_family = "wasm"))]
/// When this copy was started by the launcher: say it is ready, and return
/// the file whose appearance means the splash has gone.
fn launcher_handshake() -> Option<std::path::PathBuf> {
    let ready = std::env::var_os("AOP_READY_FILE")?;
    let go = std::env::var_os("AOP_GO_FILE")?;
    // A ready file that cannot be written leaves the launcher to its own
    // timeout, which is slower but not stuck.
    if let Err(why) = alterion_fs::write(&ready, b"ready") {
        applog::applog!("ready file: {why}");
    }
    Some(go.into())
}

/// The application's one window.
fn open_main_window(cx: &mut App) {
    // The same size and floor the old builds asked for. Asking for
    // neither left the window at whatever the compositor felt like
    // handing over, which has been eight hundred by six hundred, four
    // hundred and twenty six by five hundred, and a full screen, on
    // different launches of the same binary.
    let bounds = Bounds::centered(None, size(px(1560.0), px(980.0)), cx);
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(1024.0), px(640.0))),
            // The title bar, window controls and dragging are all
            // drawn in-app; see `chrome`.
            titlebar: Some(TitlebarOptions {
                title: Some(APP_NAME.into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(9.0), px(8.0))),
            }),
            window_decorations: Some(WindowDecorations::Client),
            app_owns_titlebar_drag: true,
            app_id: Some("alterion-open-project".into()),
            ..Default::default()
        },
        |window, cx| {
            let state = cx.new(|_| state::from_command_line());
            #[cfg(target_family = "wasm")]
            web::adopt(&state, cx);
            cx.new(|cx| workspace::Workspace::new(state, window, cx))
        },
    );
    // A window that could not be opened leaves nothing to show, so
    // the reason goes to the log and the process ends, rather than
    // living on invisibly holding the handoff socket that every
    // later launch would then hand its plan to.
    cx.spawn(async move |cx| {
        if let Err(why) = opening.await {
            applog::applog!("window: could not open: {why:#}");
            mcp::withdraw();
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

#[cfg(not(target_family = "wasm"))]
/// The plan this launch was asked to open, if it was asked to open one.
///
/// A relative path is resolved here, in the process that was handed it, since
/// the copy already running has a working directory of its own.
fn handed_argument() -> Option<handoff::Handed> {
    std::env::args()
        .nth(1)
        .as_deref()
        .and_then(handoff::Handed::from_argument)
}

/// Name the application, as `main` does, for a test that reaches into the
/// shell.
#[cfg(test)]
fn named() {
    alterion_shell::identity::init(&identity::IDENTITY);
}

#[cfg(test)]
mod tests {
    /// The files that put this application's own words and pictures on the
    /// screen. The shell checks its own files; these are the rest.
    const SOURCES: [&str; 11] = [
        include_str!("contextmenu.rs"),
        include_str!("ribbon.rs"),
        include_str!("grid.rs"),
        include_str!("gantt.rs"),
        include_str!("views.rs"),
        include_str!("dialogs.rs"),
        include_str!("backstage.rs"),
        include_str!("versions.rs"),
        include_str!("popups.rs"),
        include_str!("state.rs"),
        include_str!("identity.rs"),
    ];

    #[test]
    fn every_icon_the_interface_asks_for_actually_exists() {
        // An unknown name falls back to a plain document, so a missing icon
        // compiles and ships as a wrong picture rather than an error.
        let wrong = alterion_shell::icons::missing(&SOURCES);
        assert!(wrong.is_empty(), "these fall back to a blank document: {wrong:?}");
    }

    #[test]
    fn nothing_new_quietly_starts_depending_on_the_machine() {
        let unlisted = alterion_shell::fonts::undrawn(&SOURCES);
        assert!(
            unlisted.is_empty(),
            "typed in the interface, absent from the bundled font, and not on DRAWN_BY_THE_SYSTEM: {}",
            unlisted.join(", ")
        );
    }
}

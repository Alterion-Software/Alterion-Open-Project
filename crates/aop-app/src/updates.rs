//! Updates, as this application starts them: the check and the install run
//! by the shell (`alterion_shell::updates`), off the interface's thread, with
//! the answer written back into the plan's state.

pub use alterion_shell::updates::*;
use gpui::{App, Entity};

use crate::state::{AppState, Edit};

// -------------------------------------------------------- starting the work
//
// Everything in the shell's half blocks, and none of it may run where the
// interface does. The shape is the one the collaborate machinery uses: gather
// what the work needs, hand it to a thread, take the answer back where the
// state can be written.

/// Look for a newer release, off the interface's thread.
///
/// Silent when update checks are switched off, which is what "honoured
/// everywhere" means: there is no path that asks anyway because the user
/// pressed something.
pub fn ask_in_background(state: &Entity<AppState>, cx: &mut App) {
    if !state.read(cx).update_check || state.read(cx).updating {
        return;
    }
    state.edit(cx, |s| s.updating = true);
    let state = state.clone();
    crate::cloud::off_thread(cx, check, move |outcome, cx| match outcome {
        Some(outcome) => state.edit(cx, |s| s.update_landed(outcome)),
        // A worker that did not come back is not worth a word to anybody. The
        // next check is the next start.
        None => state.edit(cx, |s| s.updating = false),
    });
}

/// Fetch, check and install the release that was found, off the interface's
/// thread.
///
/// Asked for explicitly every time. Nothing here runs because a check found
/// something; it runs because somebody pressed the button that says so.
pub fn install_in_background(state: &Entity<AppState>, cx: &mut App) {
    let Some(found) = state.read(cx).update_found.clone() else {
        return;
    };
    if state.read(cx).update_blocked().is_some() {
        return;
    }
    state.edit(cx, |s| s.updating = true);
    let state = state.clone();
    crate::cloud::off_thread(
        cx,
        move || install(&found),
        move |outcome, cx| match outcome {
            Some(outcome) => state.edit(cx, |s| s.install_landed(outcome)),
            None => {
                state.edit(cx, |writer| {
                    writer.updating = false;
                    writer.update_message = Some(
                        "The update stopped unexpectedly. Nothing has been replaced.".into(),
                    );
                });
            }
        },
    );
}

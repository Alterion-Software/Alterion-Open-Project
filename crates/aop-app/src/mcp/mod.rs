//! The AI assistant: where `alterion-mcp` connects, what the planner is asked,
//! and what the assistant can do to the plan.
//!
//! ```text
//!   alterion-mcp ──loopback, token──> Endpoint (alterion-mcp-base, own threads)
//!                                        │ requests queued, events sent
//!                                        ▼
//!   workspace timer ──> tick: settings, the consent question, the chip,
//!                             the planner's edits as events,
//!                             requests run here, on the interface thread,
//!                             through tools::run and AppState::assistant_step
//! ```
//!
//! Everything app-independent (the socket, the token, consent bookkeeping,
//! the event cursor) lives in `alterion-mcp-base`, which the sibling
//! applications will share. What is here is what only this application knows:
//! its dialog, its title bar chip, its plan, and its tools.

mod args;
pub mod tools;
mod watch;

use std::sync::OnceLock;

use alterion_shell::mcp::apps::{PROJECT, TICKET_FILE};
use alterion_shell::mcp::{Endpoint, EndpointConfig};
pub use alterion_shell::mcp::Decision;
use gpui::{App, Entity};

use crate::state::{AppState, Dialog, Edit};

/// Who the change log credits for the assistant's work.
pub const AUTHOR: &str = "AI assistant";

static ENDPOINT: OnceLock<Endpoint> = OnceLock::new();

/// Start listening for the bridge. Only the copy in charge calls this, after
/// the single instance handoff, so a second launch that hands its file over
/// and exits never replaces the running copy's ticket.
///
/// Quiet on failure, like the handoff: without an endpoint the application
/// works exactly as it did, and an assistant is told it is not running.
#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub fn start(settings: &crate::settings::Settings) {
    let Some(dir) = crate::settings::config_root() else {
        return;
    };
    let mut config = EndpointConfig::new(PROJECT.key);
    config.ticket_path = Some(dir.join(TICKET_FILE));
    config.always_allow = settings.ai_always_allow;
    config.enabled = settings.ai_access;
    match Endpoint::start(config) {
        Ok(endpoint) => {
            crate::applog::applog!("assistant: listening on 127.0.0.1:{}", endpoint.port());
            let _ = ENDPOINT.set(endpoint);
        }
        Err(why) => crate::applog::applog!("assistant: not listening: {why}"),
    }
}

/// Stop advertising the endpoint, as the application closes.
pub fn withdraw() {
    if let Some(endpoint) = ENDPOINT.get() {
        endpoint.withdraw();
    }
}

/// The planner's answer to the consent dialog.
pub fn answer(decision: Decision) {
    if let Some(endpoint) = ENDPOINT.get() {
        endpoint.decide(decision);
    }
}

/// Close the assistant's connection. The next one asks again.
pub fn disconnect() {
    if let Some(endpoint) = ENDPOINT.get() {
        endpoint.disconnect();
    }
}

/// Forget "Always allow" and this session's answer, and disconnect.
pub fn forget() {
    if let Some(endpoint) = ENDPOINT.get() {
        endpoint.forget();
    }
}

/// What the timer remembers between ticks.
#[derive(Default)]
pub struct Assistant {
    /// The plan at the last look, while an assistant is connected.
    watch: Option<watch::Watch>,
    /// Whether the consent dialog was put up and not yet answered.
    asked: bool,
}

/// How often the timer looks. Fast enough that an assistant's edit appears as
/// it is made; a tick with nothing to do takes no lock on the plan and
/// redraws nothing.
pub const POLL_MILLIS: u64 = 40;

/// One turn of the timer.
pub fn tick(state: &Entity<AppState>, assistant: &mut Assistant, cx: &mut App) {
    let Some(endpoint) = ENDPOINT.get() else {
        return;
    };
    let (access, always, connected_shown, dialog_is_consent, dialog_free) = {
        let s = state.read(cx);
        (s.ai_access, s.ai_always_allow, s.ai_connected, matches!(s.dialog, Some(Dialog::AiConsent)), s.dialog.is_none())
    };
    // Options are the source of truth; the endpoint follows them.
    endpoint.set_enabled(access);
    endpoint.set_always(always);

    // The consent question. Put up when a bridge is waiting and nothing else
    // is on screen; anything that takes it down without an answer (Escape, a
    // click outside) is a no, because silence must never be a yes.
    let asking = endpoint.asking();
    if asking && !assistant.asked && dialog_free {
        state.edit(cx, |s| s.dialog = Some(Dialog::AiConsent));
        assistant.asked = true;
    } else if assistant.asked && !dialog_is_consent {
        if asking {
            endpoint.decide(Decision::Deny);
        }
        assistant.asked = false;
    } else if dialog_is_consent && !asking {
        // The bridge went away while the question was up.
        state.edit(cx, |s| s.dialog = None);
        assistant.asked = false;
    }

    let connected = endpoint.connected() > 0;
    if connected != connected_shown {
        state.edit(cx, |s| s.ai_connected = connected);
    }
    if !connected {
        assistant.watch = None;
        // A call admitted just before its connection closed is refused, never
        // left in the queue for whichever assistant connects next.
        for request in endpoint.take_requests() {
            request.answer(Err(alterion_shell::mcp::ToolError::new("disconnected", "The connection closed before the call was carried out.")));
        }
        return;
    }

    // What the planner did since the last look, before any request runs, so
    // their edits are told as theirs and not folded into the assistant's.
    match &mut assistant.watch {
        Some(watch) => {
            for (kind, data) in watch.notice(state.read(cx)) {
                endpoint.publish(kind, data);
            }
        }
        None => assistant.watch = Some(watch::Watch::of(state.read(cx))),
    }

    if !endpoint.has_requests() {
        return;
    }
    for request in endpoint.take_requests() {
        let outcome = state.edit(cx, |s| tools::run(s, &request.tool, &request.args));
        request.answer(outcome);
        // The assistant's own work is now part of "before".
        assistant.watch = Some(watch::Watch::of(state.read(cx)));
    }
}

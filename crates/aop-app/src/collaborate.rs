//! Starting work that needs a network, and taking the answer back.
//!
//! Everything collaborating does blocks: signing in waits for a person in a
//! browser, a sync waits for a server, and a first snapshot of a large plan is
//! a real amount of JSON. None of it may happen where the interface runs, so
//! each of these does the same three things:
//!
//! ```text
//!   1  gather what the work needs, and say what is being waited for
//!   2  hand it to a thread
//!   3  take the answer back where the plan can be written
//! ```
//!
//! The session goes with the work rather than being borrowed by it. There is
//! only ever one, in one place: the server spends a refresh token the moment
//! it is used and treats a second use of a spent one as a stolen token, so two
//! copies renewing at once would revoke the account they share.

use gpui::{App, Entity};

use crate::cloud;
use crate::state::{AppState, Dialog, Edit, Working};

pub fn sign_in(state: &Entity<AppState>, cx: &mut App) {
    let Some((issuer, client_id)) = state.edit(cx, |s| s.start_sign_in()) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::sign_in_async(issuer, client_id),
        move |outcome, cx| match outcome {
            Some(outcome) => state.edit(cx, |s| s.sign_in_landed(outcome)),
            None => state.edit(cx, |s| s.worker_lost("Signing in")),
        },
    );
}

pub fn sign_out(state: &Entity<AppState>, cx: &mut App) {
    let Some(session) = state.edit(cx, |s| s.hand_over(Working::SigningOut)) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::sign_out(session),
        move |outcome, cx| match outcome {
            Some(outcome) => state.edit(cx, |s| s.sign_out_landed(outcome)),
            // The session went with the worker, so signing out is what this
            // amounts to anyway. Saying so beats leaving a button spinning.
            None => state.edit(cx, |s| s.sign_out_landed(Err(
                "Signing out stopped unexpectedly. This machine is signed out; \
                 sign out from your account page as well if it is shared."
                    .into(),
            ))),
        },
    );
}

pub fn sync(state: &Entity<AppState>, cx: &mut App) {
    let Some((session, offer)) = state.edit(cx, |s| s.start_sync()) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::sync(session, offer),
        move |done, cx| match done {
            Some((session, outcome)) => {
                state.edit(cx, |writer| {
                    writer.hand_back_pass(session);
                    writer.sync_landed(outcome);
                });
            }
            None => state.edit(cx, |s| s.worker_lost("The sync")),
        },
    );
}

/// Ask for what is on the server, see what it would do, and decide.
///
/// A pull rather than a sync: nothing here is offered, and that is the
/// difference. It reuses the push with an empty batch, because an empty push
/// is already how a client asks "am I still current?", and the answer to a
/// client that is not carries exactly what it missed. So the preview it opens
/// is [`Dialog::SyncBehind`], which is the same preview and the same rebase
/// used everywhere else.
///
/// **Why this always shows the preview**, when a rebase that arrives on the
/// live socket does not: asking for it is asking to see it. Somebody who has
/// had live editing off, or who has been away, presses this precisely because
/// they want to know what happened before it lands on their plan. A change
/// arriving on a socket was not asked for and interrupting typing to announce
/// it, several times a minute, is worse than not showing it at all.
pub fn pull(state: &Entity<AppState>, cx: &mut App) {
    let Some((session, offer)) = state.edit(cx, |s| s.start_pull()) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::sync(session, offer),
        move |done, cx| match done {
            Some((session, outcome)) => {
                state.edit(cx, |writer| {
                    writer.hand_back_pass(session);
                    writer.sync_landed(outcome);
                });
            }
            None => state.edit(cx, |s| s.worker_lost("The pull")),
        },
    );
}

/// Give the server the fresh whole plan it asked for.
///
/// Housekeeping, so nothing waits on it and nothing is said about it. The
/// server stores commands and cannot fold its own log into a plan, so it asks
/// whoever it is talking to; before edits streamed, that ask was answered by
/// whoever next pressed Sync, and with streaming nobody presses Sync for
/// hours.
pub fn send_snapshot(state: &Entity<AppState>, cx: &mut App) {
    let Some((session, server, project, head, plan)) = state.edit(cx, |s| s.start_snapshot()) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::snapshot(session, server, project, head, plan),
        move |done, cx| match done {
            Some((session, _)) => {
                state.edit(cx, |writer| {
                    writer.working = None;
                    writer.hand_back_pass(session);
                });
            }
            None => state.edit(cx, |s| s.worker_lost("Sending a copy of the plan")),
        },
    );
}

/// Ask the server where this plan has got to, rather than assuming.
pub fn check(state: &Entity<AppState>, cx: &mut App) {
    let (server, project) = {
        let s = state.read(cx);
        match (&s.link, s.sync_blocked()) {
            (Some(link), None) => (s.collaborate_server.trim().to_string(), link.project.clone()),
            _ => return,
        }
    };
    let Some(session) = state.edit(cx, |s| s.hand_over_for(&server, Working::Checking)) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::standing(session, server, project),
        move |done, cx| match done {
            Some((session, outcome)) => {
                state.edit(cx, |writer| {
                    writer.hand_back_pass(session);
                    writer.standing_landed(outcome);
                });
            }
            None => state.edit(cx, |s| s.worker_lost("The check")),
        },
    );
}

/// Put this plan on the server for the first time.
pub fn publish(state: &Entity<AppState>, cx: &mut App) {
    let (server, name, plan) = {
        let s = state.read(cx);
        if s.publish_blocked().is_some() {
            return;
        }
        (
            s.collaborate_server.trim().to_string(),
            s.project.name.clone(),
            s.project.clone(),
        )
    };
    let Some(session) = state.edit(cx, |s| s.hand_over_for(&server, Working::Publishing)) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::publish(session, server, name, plan),
        move |done, cx| match done {
            Some((session, outcome)) => {
                state.edit(cx, |writer| {
                    writer.hand_back_pass(session);
                    writer.publish_landed(outcome);
                });
            }
            None => state.edit(cx, |s| s.worker_lost("Putting this plan on the server")),
        },
    );
}

/// Take a whole plan from the server, for when replaying is no longer possible.
pub fn fresh_copy(state: &Entity<AppState>, cx: &mut App) {
    let (server, project) = {
        let s = state.read(cx);
        match &s.link {
            Some(link) => (s.collaborate_server.trim().to_string(), link.project.clone()),
            None => return,
        }
    };
    let Some(session) = state.edit(cx, |s| s.hand_over_for(&server, Working::Fetching)) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::fetch(session, server, project),
        move |done, cx| match done {
            Some((session, outcome)) => {
                state.edit(cx, |writer| {
                    writer.hand_back_pass(session);
                    writer.fresh_copy_landed(outcome);
                });
            }
            None => state.edit(cx, |s| s.worker_lost("Fetching a fresh copy")),
        },
    );
}

/// Turn live editing on, or off.
///
/// Turning it on needs a token, and asking for one can renew the session, so
/// even this goes through a worker. The socket then runs on a thread of its
/// own; the session never goes near it.
///
/// The same worker also asks the server what it speaks, because a socket is
/// the one place where a mismatched pair looks like a working one: an older
/// server accepts the connection, relays everybody else's edits, and does
/// nothing at all with the work this copy offers it.
pub fn live(state: &Entity<AppState>, cx: &mut App, on: bool) {
    if !on {
        state.edit(cx, |s| s.stop_live(Some("Live editing is off.".into())));
        return;
    }
    if state.read(cx).sync_blocked().is_some() {
        return;
    }
    let (server, project) = {
        let s = state.read(cx);
        let Some(link) = s.link.as_ref() else { return };
        (s.collaborate_server.trim().to_string(), link.project.clone())
    };
    let Some(session) = state.edit(cx, |s| s.hand_over_for(&server, Working::Checking)) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::live_token(session, server, project),
        move |done, cx| match done {
            Some((session, Ok((token, speaks, role)))) => {
                state.edit(cx, |writer| {
                    writer.hand_back_pass(session);
                    // Before the socket opens, so a viewer's first batch is
                    // never offered and refused.
                    writer.learned_role(role.as_deref());
                    writer.start_live(token, speaks);
                });
            }
            Some((session, Err(why))) => {
                state.edit(cx, |writer| {
                    writer.hand_back_pass(session);
                    writer.cloud_message = Some(why);
                });
            }
            None => state.edit(cx, |s| s.worker_lost("Starting live editing")),
        },
    );
}

/// Fetch the plan a link names, and open it.
///
/// The server comes from the link rather than from the settings, and that is
/// the point of the feature: this is how a plan reaches a second machine. It
/// is also why nothing gets here without somebody having read the address on
/// the dialog first.
pub fn open_link(state: &Entity<AppState>, cx: &mut App, share: cloud::share::Share) {
    // A DuneSpan this copy has no token for is asked about before anything
    // else, the local copy included: syncing that copy would need the same
    // token, and opening it only to say so a moment later helps nobody.
    if state.read(cx).key_for(&share.server) == cloud::dunespan::Key::ConnectFirst {
        state.edit(cx, |s| s.open_link_asked(&cloud::share::write(&share.server, &share.project).unwrap_or_default()));
        return;
    }
    // The copy on this machine first. It carries the plan, the change log and
    // anything that never reached the server, and the cursor beside it turns
    // what happened since into a handful of entries rather than a download.
    // That is what the cursor is for, and it is the difference between
    // opening instantly and waiting on a whole plan.
    if state.edit(cx, |s| s.open_local_copy(share.server.clone(), share.project.clone())) {
        pull(state, cx);
        return;
    }
    let Some(session) = state.edit(cx, |s| s.hand_over_for(&share.server, Working::Fetching)) else {
        return;
    };
    let (server, project) = (share.server.clone(), share.project.clone());
    let asked = (server.clone(), project.clone());
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::open(session, server, project),
        move |done, cx| match done {
            Some((session, outcome)) => {
                state.edit(cx, |writer| {
                    writer.hand_back_pass(session);
                    writer.open_link_landed(asked.0, asked.1, outcome);
                });
            }
            None => state.edit(cx, |s| s.worker_lost("Opening the plan from that link")),
        },
    );
}

/// Read the account's details again, quietly.
///
/// Called when this window gets the focus back after somebody was sent to the
/// provider's account page, which is the only moment a change is likely.
/// Nothing waits for it and nothing is said if it fails: the card goes on
/// showing what it already had, which is better than a dialog about a picture.
pub fn refresh_account(state: &Entity<AppState>, cx: &mut App) {
    let Some(session) = state.edit(cx, |s| s.hand_over(Working::ReadingAccount)) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::refresh_account(session),
        move |done, cx| match done {
            // `hand_back` puts the account on the card, so a refreshed name or
            // a new picture lands with the session and there is nothing else
            // to do about it here.
            Some((session, _)) => state.edit(cx, |s| s.hand_back(session)),
            None => state.edit(cx, |s| s.worker_lost("Reading your account details")),
        },
    );
}

/// Start live editing and put the link to this plan on the clipboard.
///
/// One action rather than three, because inviting somebody is one intention:
/// turn it on, find the link, copy the link. Pressed again while a session is
/// already running it copies the link again rather than tearing the session
/// down, since a control that starts something on the first press and stops it
/// on the second, while also being how a link is copied, is one nobody can
/// predict. What it will do next is written on the button.
///
/// **What the link can and cannot do.** It names a server and a plan, and it
/// admits nobody by itself. What lets somebody in is an invitation to their
/// email address, which the owner sends from Options; the link is then how
/// their copy finds the plan the invitation is for. Both halves are needed and
/// neither is enough, so the message says to do the other one.
pub fn share(state: &Entity<AppState>, cx: &mut App) {
    let (link, already, dunespan) = {
        let s = state.read(cx);
        let link = s
            .link
            .as_ref()
            .and_then(|link| cloud::share::write(s.collaborate_server.trim(), &link.project));
        (link, s.live.is_some(), s.on_dunespan())
    };

    let Some(link) = link else {
        // Nothing is started and nothing is copied. A link to a plan that is
        // not on a server is a string that looks like it works.
        state.edit(cx, |s| s.cloud_message = Some(
            "This plan is not on a server yet, so there is no link to it. Put it on the \
             server first, from File and then Options, under Alterion Collaborate."
                .into(),
        ));
        return;
    };

    crate::controls::copy_to_clipboard(&link, cx);
    {
        state.edit(cx, |writer| {
            writer.status = if already {
                "Link copied".into()
            } else {
                "Link copied, and live editing is starting".into()
            };
            // DuneSpan has no invitations: whoever is on the project's team can
            // open the link, and the team is arranged on DuneSpan.
            writer.cloud_message = Some(if dunespan {
                format!(
                    "{link}\n\nThe link is on the clipboard. It opens this plan for anybody on the \
                     project's team on DuneSpan, once their copy is connected to DuneSpan. To let \
                     somebody else in, add them to the project's team on DuneSpan."
                )
            } else {
                format!(
                    "{link}\n\nThe link is on the clipboard. It works straight away for you, on your \
                     other machines, and for anybody already in the plan. For anybody else, invite \
                     their email address first: File, then Options, then Alterion Collaborate, under \
                     Shared with. Their copy claims the invitation the first time they open the link, \
                     so send both and they need do nothing else."
                )
            });
        });
    }

    if !already {
        live(state, cx, true);
    }
}

/// Take somebody else's work, then offer this planner's again.
///
/// The second push is not optional: the whole point of a rebase is that the
/// work sitting here still gets to the server, and leaving it for somebody to
/// press Sync a second time is how it gets forgotten.
pub fn accept_incoming(
    state: &Entity<AppState>,
    cx: &mut App,
    head: i64,
    differences: Vec<aop_core::compare::Difference>,
    changes: Vec<aop_core::history::Change>,
    replayed: usize,
    asked: usize,
) {
    let brought =
        state.edit(cx, |s| s.accept_incoming(head, &differences, changes, replayed, asked));
    if brought.is_clean() {
        sync(state, cx);
    }
}

/// Ask the server who this plan is shared with.
///
/// Read on demand and not kept fresh. Somebody else can be added or removed by
/// the owner on another machine, and there is nothing here that would hear
/// about it, so a list that refreshed itself would only be wrong less
/// obviously.
pub fn sharing(state: &Entity<AppState>, cx: &mut App) {
    let Some((session, server, project)) = state.edit(cx, |s| s.start_sharing(Working::ReadingSharing)
   ) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::sharing(session, server, project),
        move |done, cx| match done {
            Some((session, outcome)) => {
                state.edit(cx, |writer| {
                    writer.hand_back_pass(session);
                    writer.sharing_landed(outcome);
                });
            }
            None => state.edit(cx, |s| s.worker_lost("Reading who this plan is shared with")),
        },
    );
}

/// Make one change to who a plan is shared with, and read the list back.
///
/// One function for the three verbs because they differ only in what is sent:
/// each of them ends by asking the server what the sharing is now, rather than
/// by assuming that what was asked for is what happened.
fn adjust(state: &Entity<AppState>, cx: &mut App, adjust: cloud::work::Adjust, said: String) {
    let Some((session, server, project)) = state.edit(cx, |s| s.start_sharing(Working::ChangingSharing)
   ) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::work::adjust(session, server, project, adjust),
        move |done, cx| match done {
            Some((session, outcome)) => {
                state.edit(cx, |writer| {
                    writer.hand_back_pass(session);
                    writer.sharing_changed(said, outcome);
                });
            }
            None => state.edit(cx, |s| s.worker_lost("Changing who this plan is shared with")),
        },
    );
}

/// Invite an address to this plan.
///
/// Nothing here or on the server looks the address up. Nobody is told whether
/// it belongs to an account, because nobody asked: an invitation is a note
/// left for whoever proves that address is theirs, and until somebody does,
/// this application knows no more about them than what was typed.
pub fn invite(state: &Entity<AppState>, cx: &mut App) {
    let ready = state.read(cx).invite_ready();
    let (email, role) = match ready {
        Ok(ready) => ready,
        Err(why) => {
            state.edit(cx, |s| s.sharing_message = Some(why));
            return;
        }
    };
    let said = format!(
        "Invited {email} as a {role}. They join the plan the first time they open it while \
         signed in with that address."
    );
    adjust(state, cx, cloud::work::Adjust::Invite { email, role }, said);
}

/// Withdraw an invitation that has not been taken up.
pub fn cancel_invite(state: &Entity<AppState>, cx: &mut App, email: String) {
    let said = format!("The invitation to {email} has been withdrawn.");
    adjust(state, cx, cloud::work::Adjust::CancelInvite { email }, said);
}

/// Take somebody out of this plan.
///
/// Nothing is done to the copy on their machine, and nothing could be: they
/// hold a whole plan and there is no reach into it from here. What changes is
/// that their next sync is answered the way any plan that is not theirs is,
/// and their copy already says exactly that.
pub fn remove_member(state: &Entity<AppState>, cx: &mut App, subject: String, who: String) {
    let said = format!(
        "{who} has been taken out of this plan. The copy on their machine is untouched and \
         still theirs to open; it simply stops syncing with this one."
    );
    adjust(state, cx, cloud::work::Adjust::Remove { subject }, said);
}

/// Check the server and the sign in, one question at a time.
///
/// Unauthenticated where it can be, which is the point: the health endpoint
/// still answers when signing in is the thing that is broken.
pub fn health(state: &Entity<AppState>, cx: &mut App) {
    if state.read(cx).working.is_some() {
        return;
    }
    let (server, issuer) = {
        let s = state.read(cx);
        (s.collaborate_server.clone(), s.idp_issuer.clone())
    };
    {
        state.edit(cx, |writer| {
            writer.health.clear();
            writer.working = Some(Working::RunningHealthCheck);
            writer.dialog = Some(Dialog::HealthCheck);
        });
    }
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || async move { cloud::health::run(&server, &issuer).await },
        move |checks, cx| {
            state.edit(cx, |writer| {
                writer.working = None;
                writer.health = checks.unwrap_or_default();
            });
        },
    );
}

/// Check a DuneSpan token and keep it if it works.
///
/// The address and the token are read from the page as they stand when
/// Connect is pressed, checked for the obvious mistakes here, and then tried
/// against DuneSpan's project list on a worker, which is the only check that
/// counts.
pub fn connect_dunespan(state: &Entity<AppState>, cx: &mut App, origin: String, token: String) {
    let Some((origin, token)) = state.edit(cx, |s| s.start_connecting_dunespan(&origin, &token)) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::dunespan::connect(origin, token),
        move |outcome, cx| match outcome {
            Some(outcome) => state.edit(cx, |s| s.dunespan_connected(outcome)),
            None => state.edit(cx, |s| s.worker_lost("Connecting to DuneSpan")),
        },
    );
}

/// Ask DuneSpan which projects this connection can open.
pub fn list_dunespan(state: &Entity<AppState>, cx: &mut App) {
    let Some(connection) = state.edit(cx, |s| s.start_listing_dunespan()) else {
        return;
    };
    let state = state.clone();
    cloud::off_thread_async(
        cx,
        move || cloud::dunespan::projects(connection),
        move |outcome, cx| match outcome {
            Some(outcome) => state.edit(cx, |s| s.dunespan_listed(outcome)),
            None => state.edit(cx, |s| s.worker_lost("Asking DuneSpan for its projects")),
        },
    );
}

/// Open one of DuneSpan's projects, exactly as a link to it would be opened.
///
/// The same path on purpose: the local copy and its cursor, the snapshot and
/// the tail, the link recorded and the role asked for are all what opening a
/// shared plan already does, and a second way of doing them would be a second
/// set of mistakes. The only difference is that nobody has to read a server
/// address off a dialog first, because the person chose this DuneSpan when
/// they connected it. A plan with unsaved changes still gets the question,
/// since opening another replaces it.
pub fn open_from_dunespan(state: &Entity<AppState>, cx: &mut App, project: String) {
    let Some(server) = state.read(cx).dunespan.as_ref().map(|connection| connection.base()) else {
        return;
    };
    let share = cloud::share::Share { server, project };
    let dirty = state.read(cx).dirty;
    state.edit(cx, |s| s.backstage = None);
    if dirty {
        state.edit(cx, |s| s.dialog = Some(Dialog::OpenLink(share)));
    } else {
        open_link(state, cx, share);
    }
}

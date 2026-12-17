//! The blocking half of collaborating, gathered where it can be run on a
//! worker thread.
//!
//! Everything in here talks to a network, and none of it may be called from
//! the thread drawing the interface. The shape is the same in each case: the
//! session goes in, the answer and the session come back out.
//!
//! The session is moved rather than borrowed on purpose. Asking it for a token
//! can renew it, renewing spends the refresh token, and the server treats a
//! second use of a spent one as a stolen token and revokes the whole account.
//! One session, in one place, doing one thing at a time is what makes that
//! impossible rather than unlikely.

use aop_core::Project;
use aop_core::history::Change;

use crate::cloud::collab::{self, Created, Fetched, Pushed, Standing};
use crate::cloud::{Session, SignInError};

/// Everything a push needs, gathered on the interface thread before the work
/// is handed over.
#[derive(Debug, Clone)]
pub struct Offer {
    pub server: String,
    pub project: String,
    /// The server's cursor, not the plan's own change id. The two are
    /// different numbers and confusing them is how a sync asks for the wrong
    /// changes.
    pub after: i64,
    pub changes: Vec<Change>,
    /// The plan as it stands, for the case where the server asks for a fresh
    /// whole copy of it.
    pub plan: Project,
    /// This copy's live socket, when one is open.
    ///
    /// Gathered here with the rest because the server needs it to know which
    /// connection not to send the appended work to. Without it a sync during a
    /// live session is echoed back to the copy that made it, and the entries
    /// have been renumbered by then, so they arrive looking like somebody
    /// else's and are applied twice.
    pub connection: Option<u64>,
}

/// A session, and whatever the work came back with.
///
/// The session is first because it always comes back, whether or not the work
/// did: losing it would sign the planner out over a server that was briefly
/// unreachable.
pub type Handed<T> = (Session, Result<T, String>);

/// What a call to a Collaborate server is made with.
///
/// Two kinds of key open the same protocol. An Alterion server takes the
/// signed in session, which renews itself and so has to travel with the work
/// and come back, exactly as before. A DuneSpan takes the token the person
/// pasted, which never renews and is simply copied: there is no refresh token
/// to spend twice, so there is nothing a second copy could break.
///
/// Which one a server takes is decided once, by [`crate::cloud::dunespan::key_for`],
/// so a token is never sent to a server that did not issue it.
///
/// The session is boxed because it is many times the size of a token, and a
/// pass is moved across a thread and back on every call.
pub enum Pass {
    Account(Box<Session>),
    DuneSpan(String),
}

/// Written out by hand so the token cannot reach a log through a stray `{:?}`.
impl std::fmt::Debug for Pass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Pass::Account(session) => f.debug_tuple("Account").field(session).finish(),
            Pass::DuneSpan(_) => f.write_str("DuneSpan((withheld))"),
        }
    }
}

impl Pass {
    /// A token that will still be good when the call lands.
    async fn token(&mut self) -> Result<String, String> {
        match self {
            Pass::Account(session) => token_for(session).await,
            Pass::DuneSpan(token) => Ok(token.clone()),
        }
    }

    /// Who the server will think this is, for the messages that have to say.
    /// A DuneSpan token carries no address this copy can read.
    fn signs_in_as(&self) -> Option<String> {
        match self {
            Pass::Account(session) => Some(session.account().email.clone()),
            Pass::DuneSpan(_) => None,
        }
    }
}

/// A pass, and whatever the work came back with. The pass is first for the
/// same reason the session is in [`Handed`].
pub type Carried<T> = (Pass, Result<T, String>);

/// Get a token that will still be good when the call lands.
///
/// Renewing here rather than at the call site is the whole reason these
/// functions take the session: `access_token` can go to the network, so it
/// belongs on this side of the thread boundary too.
async fn token_for(session: &mut Session) -> Result<String, String> {
    session
        .access_token_async()
        .await
        .map_err(|error: SignInError| error.to_string())
}

/// Offer this plan's unsent work to the server.
///
/// The one call whose failure is not merely reported. A plan that is no
/// longer on the server, because its owner deleted it or took this account
/// out of it, has to be told apart from a server that is briefly unreachable:
/// one of those is a reason to try again and the other is a reason to stop
/// keeping a copy of a plan nobody can sync. So the error comes back as
/// itself rather than as a sentence about itself.
pub async fn sync(mut pass: Pass, offer: Offer) -> (Pass, Result<Pushed, collab::CollabError>) {
    let token = match pass.token().await {
        Ok(token) => token,
        Err(why) => return (pass, Err(collab::CollabError::Refused(why))),
    };

    let pushed = collab::push(
        &offer.server,
        &token,
        &offer.project,
        offer.after,
        &offer.changes,
        offer.connection,
    ).await;

    // The server asking for a fresh whole plan is housekeeping: it stores
    // commands and has no engine to replay them with, so it cannot fold its
    // own log into a plan and asks whoever pushes next. There is no decision
    // in it for a planner, so it is answered here and not carried back.
    if let Ok(Pushed::Applied {
        head,
        snapshot_wanted: true,
        ..
    }) = &pushed
    {
        let _ = collab::put_snapshot(&offer.server, &token, &offer.project, *head, &offer.plan).await;
    }

    (pass, pushed)
}

/// Put a fresh whole plan on the server, because it asked for one.
///
/// Housekeeping with no decision in it: the server stores commands and has no
/// engine to replay them with, so it cannot fold its own log into a plan and
/// asks whoever it is talking to. Nothing waits on the answer.
pub async fn snapshot(
    mut pass: Pass,
    server: String,
    project: String,
    head: i64,
    plan: Project,
) -> Carried<()> {
    let token = match pass.token().await {
        Ok(token) => token,
        Err(why) => return (pass, Err(why)),
    };
    let outcome = collab::put_snapshot(&server, &token, &project, head, &plan).await
        .map(|_| ())
        .map_err(|error| error.to_string());
    (pass, outcome)
}

/// Fetch a whole plan, for when replaying is no longer possible.
pub async fn fetch(mut pass: Pass, server: String, project: String) -> Carried<Fetched> {
    let token = match pass.token().await {
        Ok(token) => token,
        Err(why) => return (pass, Err(why)),
    };
    let outcome = collab::snapshot(&server, &token, &project).await.map_err(|error| error.to_string());
    (pass, outcome)
}

/// Fetch the plan a link names, claiming an invitation if that is what is in
/// the way.
///
/// A link admits nobody by itself, and it never did: it names a server and a
/// plan, and the server decides. What has changed is that there is now
/// something the server can decide in the opener's favour. So this is two
/// calls where it used to be one:
///
/// ```text
///   GET  snapshot          -> the plan, if this account already has it
///        |
///        +-- not found     -> POST claim, in case an invitation is waiting
///                             for the address this account signs in with
///                  |
///                  +-- joined  -> GET snapshot again, and this time it works
///                  +-- nothing -> say which address would have to be invited
///                  +-- outage  -> say that nobody could check, which is not
///                                 the same as saying no
/// ```
///
/// The claim is made only after the plain fetch has failed. Making it first
/// would put a round trip to the identity provider in front of every link
/// opened by somebody who was already a member, for no gain to anybody.
///
/// The server answers a non-member exactly as it answers a plan that is not
/// there, and that is on purpose: telling them apart would confirm which ids
/// are real to anybody who tried a few. So the message covers both, because
/// both are true as far as anybody here can tell.
pub async fn open(mut pass: Pass, server: String, project: String) -> Carried<Opened> {
    let token = match pass.token().await {
        Ok(token) => token,
        Err(why) => return (pass, Err(why)),
    };
    // The address the invitation would have to name. It is this account's own,
    // read from the sign in rather than asked for, and saying it is the whole
    // difference between "you are not a member" and a message somebody can act
    // on without a second conversation.
    let signs_in_as = pass.signs_in_as();

    let fetched = match (collab::snapshot(&server, &token, &project).await, signs_in_as) {
        (Ok(plan), _) => Ok(plan),
        (
            Err(collab::CollabError::NoSuchProject | collab::CollabError::NotAllowed),
            Some(signs_in_as),
        ) => claim_then_open(&server, &token, &project, &signs_in_as).await,
        // DuneSpan has no invitations to claim: who is in a project is
        // arranged on DuneSpan's own page, so that is where to send somebody.
        (Err(collab::CollabError::NoSuchProject | collab::CollabError::NotAllowed), None) => {
            Err(format!(
                "DuneSpan at {} would not give you that plan. Either it is not there or your \
                 DuneSpan account is not on its team: DuneSpan answers the same way for both. \
                 Ask whoever runs the project to add you on DuneSpan, then try again.",
                crate::cloud::dunespan::origin_of(&server)
            ))
        }
        (Err(other), _) => Err(other.to_string()),
    };
    // What this account may do with the plan, asked once it is known to be
    // theirs. Read only is not something the snapshot says, and finding it
    // out from the first refused push would have a viewer's edits offered and
    // refused on a loop. A server that does not answer is no news.
    let outcome = match fetched {
        Ok(fetched) => Ok(Opened {
            fetched,
            role: collab::about(&server, &token, &project)
                .await
                .ok()
                .map(|standing| standing.role)
                .filter(|role| !role.is_empty()),
        }),
        Err(why) => Err(why),
    };
    (pass, outcome)
}

/// A plan fetched to be opened, and what this account may do with it.
#[derive(Debug, Clone)]
pub struct Opened {
    pub fetched: Fetched,
    /// owner, editor or viewer, when the server said.
    pub role: Option<String>,
}

/// Present this account for a plan it could not open, and try again if that
/// changed anything.
async fn claim_then_open(
    server: &str,
    token: &str,
    project: &str,
    signs_in_as: &str,
) -> Result<Fetched, String> {
    let address = match signs_in_as.trim() {
        "" => "the address this account signs in with".to_string(),
        address => address.to_string(),
    };

    match collab::claim(server, token, project).await {
        Ok(collab::Claimed::Joined(_) | collab::Claimed::Already(_)) => {
            collab::snapshot(server, token, project).await.map_err(|error| error.to_string())
        }
        Ok(collab::Claimed::NoInvitation) => Err(format!(
            "The server would not give you that plan, and there is no invitation waiting \
             for {address}. Either the plan is not there or it has not been shared with \
             you: the server answers the same way for both, on purpose, so that plan ids \
             cannot be guessed at. Ask whoever sent you the link to invite {address}, \
             then open the link again."
        )),
        Ok(collab::Claimed::CouldNotCheck(why)) => Err(format!(
            "The server could not ask your identity provider which address this account \
             uses, so it cannot tell whether you have been invited. This is not a refusal \
             and it is not an answer either: try again in a moment. If it keeps happening, \
             whoever runs the server needs to see this: {why}"
        )),
        Ok(collab::Claimed::NotConfirmed(why)) => Err(format!(
            "The server would not give you that plan, and it will not check for an \
             invitation either: {why}. Nothing about this is to do with the plan or the \
             server address, and there is nothing to change here. Confirm {address} with \
             whoever runs your sign in, then open the link again."
        )),
        Err(error) => Err(error.to_string()),
    }
}

/// Who a plan is shared with.
pub async fn sharing(mut pass: Pass, server: String, project: String) -> Carried<collab::Sharing> {
    let token = match pass.token().await {
        Ok(token) => token,
        Err(why) => return (pass, Err(why)),
    };
    let outcome = collab::sharing(&server, &token, &project).await.map_err(|error| error.to_string());
    (pass, outcome)
}

/// Everything a change to the sharing needs, gathered before the work is
/// handed over.
///
/// One type for four verbs, because the four differ only in which call is made
/// and every one of them ends the same way: read the list back, so that what
/// is on screen is what the server holds rather than what this copy assumed it
/// would now hold.
#[derive(Debug, Clone)]
pub enum Adjust {
    Invite { email: String, role: String },
    CancelInvite { email: String },
    Remove { subject: String },
}

/// Make one change to who a plan is shared with, then read the list back.
///
/// The read is part of the same job rather than a second press. A membership
/// list that shows the change this copy asked for, rather than the change the
/// server made, is one that disagrees with the server the first time two
/// people manage a plan at once.
pub async fn adjust(
    mut pass: Pass,
    server: String,
    project: String,
    adjust: Adjust,
) -> Carried<collab::Sharing> {
    let token = match pass.token().await {
        Ok(token) => token,
        Err(why) => return (pass, Err(why)),
    };

    let made = match &adjust {
        Adjust::Invite { email, role } => collab::invite(&server, &token, &project, email, role).await,
        Adjust::CancelInvite { email } => collab::cancel_invite(&server, &token, &project, email).await,
        Adjust::Remove { subject } => collab::remove_member(&server, &token, &project, subject).await,
    };
    if let Err(error) = made {
        return (pass, Err(error.to_string()));
    }

    let outcome = collab::sharing(&server, &token, &project).await.map_err(|error| error.to_string());
    (pass, outcome)
}

/// Put this plan on the server for the first time.
pub async fn publish(
    mut pass: Pass,
    server: String,
    name: String,
    plan: Project,
) -> Carried<Created> {
    let token = match pass.token().await {
        Ok(token) => token,
        Err(why) => return (pass, Err(why)),
    };
    let outcome = collab::create(&server, &token, &name, &plan).await.map_err(|error| error.to_string());
    (pass, outcome)
}

/// Ask the server where this plan has got to.
///
/// Asked rather than assumed: "nothing has changed here since I last pushed"
/// is a different claim from "the server agrees this is the latest version",
/// and only one of them is worth showing a planner.
pub async fn standing(mut pass: Pass, server: String, project: String) -> Carried<Standing> {
    let token = match pass.token().await {
        Ok(token) => token,
        Err(why) => return (pass, Err(why)),
    };
    let outcome = collab::about(&server, &token, &project).await.map_err(|error| error.to_string());
    (pass, outcome)
}

/// A token to open the live socket with, and what the server says it speaks.
///
/// Its own job because opening the socket happens on yet another thread, and
/// the session must not travel there: it would be two places at once, each
/// able to spend the other's refresh token.
///
/// The two questions are asked together because they are one intention and
/// one wait. Asking what the server speaks is what stops a session against an
/// older server from looking as though it works: such a server takes the
/// socket, relays everybody else's edits, and does nothing with this copy's
/// own. It is asked here, before the socket exists, so nothing has to be
/// undone when the answer is no, and the health endpoint carries no token, so
/// it costs one unauthenticated request on a wait that was happening anyway.
///
/// The role is asked for in the same wait, for the same reason: a viewer's
/// socket is welcome to watch, and the work it would offer is refused every
/// time. Knowing before the socket opens is what keeps this copy from offering
/// it on a loop.
pub async fn live_token(
    mut pass: Pass,
    server: String,
    project: String,
) -> Carried<(String, crate::cloud::health::Speaks, Option<String>)> {
    // The token first, so a session that cannot be renewed fails on the thing
    // that actually stopped it rather than on a health check.
    let token = match pass.token().await {
        Ok(token) => token,
        Err(why) => return (pass, Err(why)),
    };
    let speaks = crate::cloud::health::speaks_streaming(&server).await;
    let role = collab::about(&server, &token, &project)
        .await
        .ok()
        .map(|standing| standing.role)
        .filter(|role| !role.is_empty());
    (pass, Ok((token, speaks, role)))
}

/// Read the account's details again, for when they may have been changed.
///
/// Its own job rather than part of something else, because it is the one call
/// here that nobody is waiting for: it happens after somebody comes back from
/// the provider's account page, and if it fails the card goes on saying what
/// it already said.
pub async fn refresh_account(mut session: Session) -> Handed<crate::cloud::Account> {
    let outcome = session.refresh_account_async().await.map_err(|error| error.to_string());
    (session, outcome)
}

/// Sign out, and forget the session either way.
///
/// Returns only what to say, because there is nothing to hand back: a person
/// who pressed Sign out is signed out whatever the server managed.
pub async fn sign_out(session: Session) -> Result<(), String> {
    crate::cloud::sign_out_async(session).await.map_err(|error| error.to_string())
}

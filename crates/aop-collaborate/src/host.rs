//! What the application serving these handlers decides: who is asking, and
//! what they may do to which plan.
//!
//! On its own this crate is a resource server for the Alterion identity
//! provider, with its own table of who belongs to which plan. Mounted inside
//! another application, the plugin that makes DuneSpan a cloud for the
//! desktop app for one, both answers already exist elsewhere: the host has
//! its own sessions and tokens, and its own idea of who is on a project. So
//! the two questions are asked through this trait, and the standalone server
//! answers them the way it always has, with [`IdpHost`].
//!
//! ```text
//!   request ──▶ Host::authenticate ──▶ Authenticated { subject, name, context }
//!                                            │
//!   project ──▶ Host::role ◀─────────────────┘   owner | editor | viewer | none
//!                     │
//!                     ▼
//!   read: any role    write: owner or editor    none: "not found"
//! ```
//!
//! What a host may not change is the log itself. Every append still goes
//! through [`crate::handlers::changes`], so the push protocol is the same
//! whichever application is holding the database.

use std::any::Any;
use std::sync::Arc;

use actix_web::{HttpRequest, web};
use async_trait::async_trait;
use sea_orm::DatabaseConnection;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::{Authenticated, bearer, bearer_or_query};
use crate::error::SyncError;
use crate::state::AppState;

/// Identity and authorisation, supplied by whatever serves the handlers.
#[async_trait(?Send)]
pub trait Host: Send + Sync + 'static {
    /// Who sent this request, or why nobody did.
    ///
    /// `socket` is true for the websocket handshake only, which is the one
    /// place a token may arrive in the query string (a browser cannot set a
    /// header on a websocket).
    async fn authenticate(&self, req: &HttpRequest, socket: bool) -> Result<Authenticated, SyncError>;

    /// The caller's role on a project: [`crate::entity::role::OWNER`],
    /// `EDITOR` or `VIEWER`, or `None` for somebody who is not on it.
    async fn role(
        &self,
        db: &DatabaseConnection,
        project: Uuid,
        who: &Authenticated,
    ) -> Result<Option<String>, SyncError>;

    /// Changes were committed to a project's log, `head` being the last seq.
    ///
    /// Called after the commit and after the live broadcast, never inside the
    /// transaction, so a host that does slow work here (replaying the log into
    /// a plan) cannot hold the row lock every other push is waiting on.
    fn appended(&self, _project: Uuid, _head: i64) {}

    /// A client stored a whole plan as of `seq`.
    fn snapshot_stored(&self, _project: Uuid, _seq: i64) {}

    /// Whether the host wants a fresh whole plan for this project now,
    /// whatever the length of the log. A host that replays the log itself
    /// says yes when it met a command only the copy that ran it can replay.
    async fn wants_snapshot(&self, _db: &DatabaseConnection, _project: Uuid) -> bool {
        false
    }

    /// Fields the health answer adds, so a client can tell which kind of
    /// server it is talking to.
    fn describe(&self) -> Value {
        json!({})
    }
}

/// The standalone server's answers: a bearer token introspected at the
/// identity provider, and the members table this crate keeps.
pub struct IdpHost;

#[async_trait(?Send)]
impl Host for IdpHost {
    async fn authenticate(&self, req: &HttpRequest, socket: bool) -> Result<Authenticated, SyncError> {
        let state = req
            .app_data::<web::Data<AppState>>()
            .cloned()
            .ok_or_else(|| SyncError::internal("state not mounted"))?;
        let token = if socket { bearer_or_query(req) } else { bearer(req) };
        let token = token.ok_or(SyncError::Unauthenticated)?;
        let idp = state
            .idp
            .as_ref()
            .ok_or_else(|| SyncError::internal("no identity provider configured"))?;
        let who = idp.verify(&token).await?;
        Ok(Authenticated::new(who.subject, who.scope))
    }

    async fn role(
        &self,
        db: &DatabaseConnection,
        project: Uuid,
        who: &Authenticated,
    ) -> Result<Option<String>, SyncError> {
        crate::handlers::held_by(db, project, &who.subject).await
    }

    fn describe(&self) -> Value {
        json!({ "host": "aop-collaborate" })
    }
}

/// The host's own record of a caller, carried on [`Authenticated`] so the
/// role check can read what authentication found without a second lookup.
pub type Context = Arc<dyn Any + Send + Sync>;

/// Give a project a log, if it has none yet: an empty log over `plan` as the
/// snapshot at seq 0, which is how [`crate::handlers::projects::create`]
/// starts one. For a host whose projects exist before anybody syncs them, so
/// the log is opened the first time it is asked for. Gives back the head.
///
/// Safe to race: two requests opening the same project both insert with
/// `ON CONFLICT DO NOTHING`, and whichever lost reads the winner's row.
pub async fn ensure_log(
    db: &DatabaseConnection,
    project: Uuid,
    name: &str,
    owner_subject: &str,
    plan: Value,
) -> Result<i64, SyncError> {
    use sea_orm::sea_query::OnConflict;
    use sea_orm::{ActiveValue::Set, EntityTrait, TransactionTrait};

    use crate::entity::{projects, snapshots};

    if let Some(row) = projects::Entity::find_by_id(project).one(db).await? {
        return Ok(row.head_seq);
    }
    let now = chrono::Utc::now().fixed_offset();
    let txn = db.begin().await?;
    let inserted = projects::Entity::insert(projects::ActiveModel {
        id: Set(project),
        name: Set(name.to_string()),
        owner_subject: Set(owner_subject.to_string()),
        head_seq: Set(0),
        created_at: Set(now),
        updated_at: Set(now),
    })
    .on_conflict(OnConflict::column(projects::Column::Id).do_nothing().to_owned())
    .exec_without_returning(&txn)
    .await?;
    if inserted == 1 {
        snapshots::Entity::insert(snapshots::ActiveModel {
            project_id: Set(project),
            seq: Set(0),
            plan: Set(plan),
            created_at: Set(now),
        })
        .exec_without_returning(&txn)
        .await?;
    }
    txn.commit().await?;
    let row = projects::Entity::find_by_id(project)
        .one(db)
        .await?
        .ok_or(SyncError::NotFound)?;
    Ok(row.head_seq)
}

/// Store a whole plan as of `seq`, replacing one already there. For a host
/// that replaced the plan outright (an import), so a client that has fallen
/// behind starts from it rather than replaying the change that replaced it.
pub async fn store_snapshot(
    db: &DatabaseConnection,
    project: Uuid,
    seq: i64,
    plan: Value,
) -> Result<(), SyncError> {
    use sea_orm::sea_query::OnConflict;
    use sea_orm::{ActiveValue::Set, EntityTrait};

    use crate::entity::snapshots;

    snapshots::Entity::insert(snapshots::ActiveModel {
        project_id: Set(project),
        seq: Set(seq),
        plan: Set(plan),
        created_at: Set(chrono::Utc::now().fixed_offset()),
    })
    .on_conflict(
        OnConflict::columns([snapshots::Column::ProjectId, snapshots::Column::Seq])
            .update_column(snapshots::Column::Plan)
            .to_owned(),
    )
    .exec_without_returning(db)
    .await?;
    Ok(())
}

//! `POST dashboard/events/manage/{id}/collaborators/{cid}/accept/` and
//! `…/reject/` (`ManageEventCollaboratorAcceptAPI`,
//! `ManageEventCollaboratorRejectAPI`): a responder of a pending invite
//! ([`responders`](super::responders)) accepts it, or rejects it with an
//! optional `reason`; the inviter is told.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use serde_json::json;

use super::{audit_change, entity_name, fits, leads, load_invite, show_one, text_or_blank};
use crate::EventsState;
use crate::dash::history::{self, action};
use crate::dash::{load, not_found};

/// The two answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Accept,
    Reject,
}

impl Answer {
    /// The stored status.
    fn status(self) -> &'static str {
        match self {
            Self::Accept => "accepted",
            Self::Reject => "rejected",
        }
    }

    /// The verb of the refusal.
    fn verb(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Reject => "reject",
        }
    }
}

/// Answers invite `cid` of live event `id`.
async fn answer(
    st: &EventsState,
    user: &AuthUser,
    (id, cid): (&str, &str),
    body: Option<&Body>,
    how: Answer,
) -> ApiResult<Response> {
    let core = &st.core;
    let mut tx = core.pool.begin().await?;
    let ev = load(&mut tx, id, true, false).await?.ok_or_else(not_found)?;
    let inv =
        load_invite(&mut tx, &ev.id, cid).await?.ok_or_else(|| ApiError::bad("Collaborator invite not found."))?;
    if inv.row.invite_status.as_deref() != Some("pending") {
        let now = inv.row.invite_status.as_deref().unwrap_or("None");
        return Err(ApiError::bad(format!("Invite is already {now}.")));
    }
    let kind = inv.row.entity_type.clone().unwrap_or_default();
    if !leads(&mut tx, &ev, &kind, &inv.row.entity_id).await?.iter().any(|u| u == user.id()) {
        return Err(ApiError::bad(format!("You are not authorised to {} this invite.", how.verb())));
    }
    let reason = match (how, body) {
        (Answer::Reject, Some(body)) => text_or_blank(body, "reason"),
        _ => inv.row.rejection_reason.clone(),
    };
    fits("reason", reason.as_deref(), 500)?;
    let now = platform::time::now_micros();
    sqlx::query(
        "UPDATE events_connection SET invite_status = ?, rejection_reason = ?, responded_at = ?, updated_by = ?,
                updated_at = ? WHERE id = ?",
    )
    .bind(how.status())
    .bind(&reason)
    .bind(now)
    .bind(user.id())
    .bind(now)
    .bind(&inv.row.id)
    .execute(&mut *tx)
    .await?;
    let name = entity_name(&mut tx, &kind, &inv.row.entity_id).await?;
    let mut details = json!({ "entity_type": kind, "entity_id": inv.row.entity_id, "name": name });
    let mut context = json!({ "event_title": ev.title, "entity_name": name });
    let (logged, notice) = match how {
        Answer::Accept => (action::COLLAB_ACCEPTED, Kind::EventCollabAccepted),
        Answer::Reject => {
            details["reason"] = json!(reason);
            context["reason"] = json!(reason.as_deref().unwrap_or(""));
            (action::COLLAB_REJECTED, Kind::EventCollabRejected)
        }
    };
    history::write(&mut tx, &ev.id, user.id(), logged, None, Some(details)).await?;
    let old = json!({ "invite_status": inv.row.invite_status });
    let new = json!({ "invite_status": how.status(), "rejection_reason": reason });
    audit_change(&mut tx, user.id(), &ev, &inv.row.id, Some(old), Some(new)).await?;
    let mut out = Outbox::new(core);
    let d = Dispatch::new(notice, Audience::User(&inv.created_by), context);
    out.dispatch(&mut tx, &d.about(&ev.id).occurrence(&inv.row.id).by(user.id())).await?;
    out.commit(tx).await?;
    let mut row = inv.row;
    row.invite_status = Some(how.status().into());
    row.rejection_reason = reason;
    row.responded_at = Some(now);
    let text = match how {
        Answer::Accept => "Collaboration accepted.",
        Answer::Reject => "Collaboration invite rejected.",
    };
    Ok(envelope::ok_with(&Message::general(text), &show_one(core, row).await?))
}

/// `POST manage/{id}/collaborators/{cid}/accept/`.
pub async fn accept(
    State(st): State<EventsState>,
    user: AuthUser,
    Path((id, cid)): Path<(String, String)>,
) -> ApiResult<Response> {
    answer(&st, &user, (&id, &cid), None, Answer::Accept).await
}

/// `POST manage/{id}/collaborators/{cid}/reject/`.
pub async fn reject(
    State(st): State<EventsState>,
    user: AuthUser,
    Path((id, cid)): Path<(String, String)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    answer(&st, &user, (&id, &cid), Some(&body), Answer::Reject).await
}

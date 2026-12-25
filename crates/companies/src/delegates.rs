//! Co-admins: `admin-link/` and its sub-routes (Django
//! `CompanyAdminLink*API`, company_views.py:40-268).
//!
//! | Route | Who | Does |
//! |---|---|---|
//! | POST `admin-link/` | the owner | invites a user by `muid` (at most 5 accepted or pending) |
//! | GET `admin-link/list/` | the owner or a co-admin | every link of the company, newest first |
//! | GET `admin-link/invitations/` | anyone | their pending invitations to verified companies |
//! | POST `admin-link/{id}/respond/` | the invitee | accepts (`accept`, default true) or declines |
//! | DELETE `admin-link/{id}/leave/` | a co-admin | gives up their link; the owner is told |
//! | DELETE `admin-link/{id}/` | the owner | revokes a co-admin (told) or cancels an invitation |
//!
//! The cap is counted under a lock on the company row, so invitations at
//! once cannot pass it (W4-COM-13). `accept` must be a boolean (W4-COM-11:
//! Django's `bool()` took the string `"false"` as yes).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok, ok_message};
use platform::form::{Body, Errors, boolean_field};
use platform::time::{drf_datetime, now_micros, py_isoformat_utc};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::actor::{self, Actor};
use crate::{CompaniesState, lifecycle};

/// The owner's refusal (body code 403).
pub const NO_OWN: &str = "Verified company profile not found.";
/// The list's refusal (body code 403).
pub const NO_ACCESS: &str = "Verified company profile not found or access denied.";
/// Most accepted or pending links per company.
pub const CAP: i64 = 5;

/// The owner's actor, or the owner's refusal.
async fn owner(conn: &mut MySqlConnection, user_id: &str, raw: Option<&str>) -> ApiResult<Actor> {
    let wanted = actor::wanted(raw);
    actor::resolve(conn, user_id, wanted.as_deref())
        .await?
        .filter(Actor::owns)
        .ok_or_else(|| ApiError::coded(403, NO_OWN))
}

async fn full_name(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<String> {
    let name: Option<Option<String>> =
        sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?").bind(user_id).fetch_optional(conn).await?;
    Ok(name.flatten().unwrap_or_default())
}

/// `POST admin-link/`.
pub async fn invite(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let a = owner(&mut tx, user.id(), raw.as_deref()).await?;
    let c = lifecycle::lock(&mut tx, &a.company.id)
        .await?
        .filter(|c| c.is("verified"))
        .ok_or_else(|| ApiError::coded(403, NO_OWN))?;
    let muid = body.get("muid").and_then(Value::as_str).filter(|m| !m.is_empty());
    let delegate: Option<String> = match muid {
        Some(m) => {
            sqlx::query_scalar("SELECT id FROM `user` WHERE muid = ? LIMIT 1").bind(m).fetch_optional(&mut *tx).await?
        }
        None => None,
    };
    let delegate = delegate.ok_or_else(|| ApiError::coded(404, "Delegate user not found."))?;
    if delegate == user.id() {
        return Err(ApiError::bad("You are already the owner."));
    }
    let link: Option<(String, String)> = sqlx::query_as(
        "SELECT id, status FROM company_admin_link WHERE company_id = ? AND user_id = ? ORDER BY created_at, id LIMIT 1",
    )
    .bind(&c.id)
    .bind(&delegate)
    .fetch_optional(&mut *tx)
    .await?;
    if link.as_ref().is_some_and(|(_, s)| s.eq_ignore_ascii_case("accepted")) {
        return Err(ApiError::bad("This user is already an accepted delegate."));
    }
    let held: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_admin_link WHERE company_id = ? AND status IN ('Accepted', 'Pending')
            AND user_id <> ?",
    )
    .bind(&c.id)
    .bind(&delegate)
    .fetch_one(&mut *tx)
    .await?;
    if held >= CAP {
        return Err(ApiError::coded(
            429,
            format!("You already have {CAP} accepted/pending delegates. Revoke one before inviting another."),
        ));
    }
    let now = now_micros();
    let id = if let Some((id, _)) = link {
        sqlx::query(
            "UPDATE company_admin_link SET status = 'Pending', invited_by_id = ?, invited_at = ?, responded_at = NULL,
                    revoked_by_id = NULL, revoked_at = NULL, updated_by = ?, updated_at = ? WHERE id = ?",
        )
        .bind(user.id())
        .bind(now)
        .bind(user.id())
        .bind(now)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
        id
    } else {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO company_admin_link (id, company_id, user_id, role, status, invited_by_id, invited_at,
                                             created_by, updated_by, created_at, updated_at)
             VALUES (?, ?, ?, 'co_admin', 'Pending', ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&c.id)
        .bind(&delegate)
        .bind(user.id())
        .bind(now)
        .bind(user.id())
        .bind(user.id())
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        id
    };
    let inviter = full_name(&mut tx, user.id()).await?;
    let occurrence = format!("{id}:{}", py_isoformat_utc(now));
    let d = Dispatch::new(
        Kind::CompanyDelegateInvited,
        Audience::User(&delegate),
        json!({"company_name": c.name, "inviter_name": inviter}),
    )
    .about(&c.id)
    .occurrence(&occurrence)
    .by(user.id());
    let mut out = Outbox::new(&st.core);
    out.dispatch(&mut tx, &d).await?;
    out.commit(tx).await?;
    Ok(ok_message("Delegate invited successfully. Awaiting their acceptance."))
}

#[derive(sqlx::FromRow)]
struct LinkRow {
    id: String,
    user_muid: Option<String>,
    user_name: Option<String>,
    status: String,
    invited_by_name: Option<String>,
    invited_at: NaiveDateTime,
    responded_at: Option<NaiveDateTime>,
    revoked_by_name: Option<String>,
    revoked_at: Option<NaiveDateTime>,
}

/// `GET admin-link/list/`.
pub async fn list(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let wanted = actor::wanted(raw.as_deref());
    let a = actor::resolve(&mut conn, user.id(), wanted.as_deref())
        .await?
        .filter(Actor::manages)
        .ok_or_else(|| ApiError::coded(403, NO_ACCESS))?;
    let rows: Vec<LinkRow> = sqlx::query_as(
        "SELECT l.id, u.muid AS user_muid, u.full_name AS user_name, l.status, iu.full_name AS invited_by_name,
                l.invited_at, l.responded_at, ru.full_name AS revoked_by_name, l.revoked_at
           FROM company_admin_link l
           LEFT JOIN `user` u ON u.id = l.user_id
           LEFT JOIN `user` iu ON iu.id = l.invited_by_id
           LEFT JOIN `user` ru ON ru.id = l.revoked_by_id
          WHERE l.company_id = ? ORDER BY l.created_at DESC, l.id",
    )
    .bind(&a.company.id)
    .fetch_all(&mut *conn)
    .await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "user_muid": r.user_muid,
                "user_name": r.user_name,
                "status": r.status,
                "invited_by_name": r.invited_by_name,
                "invited_at": drf_datetime(r.invited_at),
                "responded_at": r.responded_at.map(drf_datetime),
                "revoked_by_name": r.revoked_by_name,
                "revoked_at": r.revoked_at.map(drf_datetime),
            })
        })
        .collect();
    Ok(ok(&data))
}

#[derive(sqlx::FromRow)]
struct Invitation {
    id: String,
    company_id: String,
    company_name: String,
    company_logo: Option<String>,
    invited_by_name: Option<String>,
    invited_at: NaiveDateTime,
}

/// `GET admin-link/invitations/`.
pub async fn invitations(State(st): State<CompaniesState>, user: AuthUser) -> ApiResult<Response> {
    let rows: Vec<Invitation> = sqlx::query_as(
        "SELECT l.id, c.id AS company_id, c.name AS company_name, c.logo AS company_logo,
                iu.full_name AS invited_by_name, l.invited_at
           FROM company_admin_link l JOIN company c ON c.id = l.company_id
           LEFT JOIN `user` iu ON iu.id = l.invited_by_id
          WHERE l.user_id = ? AND l.status = 'Pending' AND c.status = 'verified'
          ORDER BY l.invited_at DESC, l.id",
    )
    .bind(user.id())
    .fetch_all(&st.core.pool)
    .await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|i| {
            json!({
                "id": i.id,
                "company_id": i.company_id,
                "company_name": i.company_name,
                "company_logo": i.company_logo,
                "invited_by_name": i.invited_by_name,
                "invited_at": drf_datetime(i.invited_at),
            })
        })
        .collect();
    Ok(ok(&data))
}

/// `accept`: true when absent; a boolean in JSON, a boolean text in a form.
///
/// # Errors
/// DRF's boolean error under `accept`.
pub fn accept(body: &Body) -> Result<bool, Errors> {
    let wrong = || {
        let mut e = Errors::default();
        e.add("accept", "Must be a valid boolean.");
        e
    };
    match body.get("accept") {
        None => Ok(true),
        Some(Value::Bool(b)) => Ok(*b),
        Some(v) if body.is_form() => boolean_field(v, false).ok().flatten().ok_or_else(wrong),
        Some(_) => Err(wrong()),
    }
}

/// `POST admin-link/{link_id}/respond/`.
pub async fn respond(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(link_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<String> = sqlx::query_scalar(
        "SELECT id FROM company_admin_link WHERE id = ? AND user_id = ? AND status = 'Pending' FOR UPDATE",
    )
    .bind(&link_id)
    .bind(user.id())
    .fetch_optional(&mut *tx)
    .await?;
    found.ok_or_else(|| ApiError::coded(404, "Pending invitation not found."))?;
    let yes = accept(&body).map_err(Errors::into_message_error)?;
    sqlx::query(
        "UPDATE company_admin_link SET status = ?, responded_at = ?, updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(if yes { "Accepted" } else { "Declined" })
    .bind(now_micros())
    .bind(user.id())
    .bind(now_micros())
    .bind(&link_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ok_message(format!("Invitation {} successfully.", if yes { "accepted" } else { "declined" })))
}

/// Revokes link `id` as `actor` at `now`.
async fn revoke_link(conn: &mut MySqlConnection, id: &str, actor: &str, now: NaiveDateTime) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE company_admin_link SET status = 'Revoked', revoked_by_id = ?, revoked_at = ?, updated_by = ?,
                updated_at = ? WHERE id = ?",
    )
    .bind(actor)
    .bind(now)
    .bind(actor)
    .bind(now)
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

/// `DELETE admin-link/{link_id}/leave/`.
pub async fn leave(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(link_id): Path<String>,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let found: Option<(String, String, String)> = sqlx::query_as(
        "SELECT c.id, c.name, c.company_user_id FROM company_admin_link l JOIN company c ON c.id = l.company_id
          WHERE l.id = ? AND l.user_id = ? AND l.status = 'Accepted' FOR UPDATE",
    )
    .bind(&link_id)
    .bind(user.id())
    .fetch_optional(&mut *tx)
    .await?;
    let (company_id, name, owner) = found.ok_or_else(|| ApiError::coded(404, "Accepted delegate link not found."))?;
    let now = now_micros();
    revoke_link(&mut tx, &link_id, user.id(), now).await?;
    let me = full_name(&mut tx, user.id()).await?;
    let occurrence = format!("{link_id}:{}", py_isoformat_utc(now));
    let d = Dispatch::new(
        Kind::CompanyDelegateLeft,
        Audience::User(&owner),
        json!({"company_name": name, "delegate_name": me}),
    )
    .about(&company_id)
    .occurrence(&occurrence)
    .by(user.id());
    let mut out = Outbox::new(&st.core);
    out.dispatch(&mut tx, &d).await?;
    out.commit(tx).await?;
    Ok(ok_message("You have left as a company delegate successfully."))
}

/// `DELETE admin-link/{link_id}/`.
pub async fn revoke(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(link_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let a = owner(&mut tx, user.id(), raw.as_deref()).await?;
    let found: Option<(String, String)> = sqlx::query_as(
        "SELECT user_id, status FROM company_admin_link
          WHERE id = ? AND company_id = ? AND status IN ('Accepted', 'Pending') FOR UPDATE",
    )
    .bind(&link_id)
    .bind(&a.company.id)
    .fetch_optional(&mut *tx)
    .await?;
    let (delegate, status) =
        found.ok_or_else(|| ApiError::coded(404, "Accepted or pending delegate link not found."))?;
    let now = now_micros();
    revoke_link(&mut tx, &link_id, user.id(), now).await?;
    if !status.eq_ignore_ascii_case("accepted") {
        tx.commit().await?;
        return Ok(ok_message("Invitation cancelled."));
    }
    let occurrence = format!("{link_id}:{}", py_isoformat_utc(now));
    let d =
        Dispatch::new(Kind::CompanyDelegateRevoked, Audience::User(&delegate), json!({"company_name": a.company.name}))
            .about(&a.company.id)
            .occurrence(&occurrence)
            .by(user.id());
    let mut out = Outbox::new(&st.core);
    out.dispatch(&mut tx, &d).await?;
    out.commit(tx).await?;
    Ok(ok_message("Delegate revoked successfully."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_is_strict_in_json() {
        let json_body = crate::test_body;
        assert_eq!(accept(&json_body(json!({}))), Ok(true));
        assert_eq!(accept(&json_body(json!({"accept": false}))), Ok(false));
        let e = accept(&json_body(json!({"accept": "false"}))).unwrap_err();
        assert_eq!(e.0["accept"], json!(["Must be a valid boolean."]));
        assert!(accept(&json_body(json!({"accept": 0}))).is_err());
    }
}

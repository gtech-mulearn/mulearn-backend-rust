//! A project's team (`ProjectMemberAPI`, `AddMemberSerializer`): linked
//! μLearn accounts and external names.
//!
//! - The list of a project the caller may not see is empty (W4-PRJ-11).
//! - The owner adds people; a linked account added gets an in-app
//!   notification, and a member may remove themself (W4-PRJ-6).
//! - The project row is locked first, so two adds of one person cannot
//!   both pass the "already a member" check.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, CharSpec, Errors};
use platform::time::now_micros;
use serde_json::json;
use sqlx::MySqlConnection;

use super::form::text;
use super::render::{self, MEMBERS, MemberRow};
use super::{NOT_FOUND, lock_visible, uuid_path, visible};
use crate::ProjectsState;
use crate::notices::{self, Notice};

/// The serializer's fields.
const KEYS: [&str; 4] = ["muid", "user_id", "external_name", "role"];

const ID: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };
const EXTERNAL: CharSpec = CharSpec::text(100);
const ROLE: CharSpec = CharSpec { max_length: Some(50), allow_null: true, allow_blank: true, trim: true };

/// The title of the notice to a person added.
pub const ADDED_TITLE: &str = "Added to a project";

/// The text of the notice to a person added to `title`.
///
/// ```
/// assert_eq!(projects::projects::added_text("Bus pass"), "You were added to the project \"Bus pass\".");
/// ```
pub fn added_text(title: &str) -> String {
    format!("You were added to the project \"{title}\".")
}

/// Who is added: a linked account (its id) or an external name.
#[derive(Debug, PartialEq, Eq)]
enum Who {
    Linked(String),
    External(String),
}

/// `AddMemberSerializer`: field errors, then exactly one identity, looked
/// up among active accounts (`User.objects`).
async fn who(conn: &mut MySqlConnection, body: &Body) -> ApiResult<(Who, Option<String>)> {
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&KEYS)) {
        return Err(e.into_general_error());
    }
    let mut errors = Errors::default();
    let mut read =
        |key: &str, spec: &CharSpec| text(body, key, spec, false).map_err(|m| errors.add(key, m)).ok().flatten();
    let (muid, user_id, external) = (read("muid", &ID), read("user_id", &ID), read("external_name", &EXTERNAL));
    let role = read("role", &ROLE).filter(|r| !r.is_empty());
    if !errors.is_empty() {
        return Err(errors.into_general_error());
    }
    let invalid = |text: &str| {
        let mut e = Errors::default();
        e.add("non_field_errors", text);
        e.into_general_error()
    };
    let who = match (muid, user_id, external) {
        (None, None, None) => return Err(invalid("one of muid, user_id, or external_name is required")),
        (Some(muid), None, None) => Who::Linked(
            active(conn, "u.muid = ?", &muid).await?.ok_or_else(|| invalid("mulearn user not found for given muid"))?,
        ),
        (None, Some(id), None) => Who::Linked(
            active(conn, "u.id = ?", &id).await?.ok_or_else(|| invalid("mulearn user not found for given user_id"))?,
        ),
        (None, None, Some(name)) => Who::External(name),
        _ => return Err(invalid("only one of muid, user_id, external_name may be set")),
    };
    Ok((who, role))
}

/// The id of the active account matching `term` (its `?` bound to `value`).
async fn active(conn: &mut MySqlConnection, term: &str, value: &str) -> sqlx::Result<Option<String>> {
    let sql = format!("SELECT u.id FROM `user` u WHERE {term} AND {} LIMIT 1", platform::db::ACTIVE);
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(value).fetch_optional(conn).await
}

/// `GET dashboard/projects/{id}/members/`: `{Members: [M]}`.
pub async fn list(State(st): State<ProjectsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let id = uuid_path(&id)?;
    let mut conn = st.core.pool.acquire().await?;
    let rows: Vec<MemberRow> = if visible(&mut conn, id, user.id()).await?.is_some() {
        let sql = format!("{MEMBERS} WHERE m.project_id = ? ORDER BY m.created_at, m.id");
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_all(&mut *conn).await?
    } else {
        Vec::new()
    };
    let members: Vec<_> = render::members(&st, rows).await.into_iter().map(|(_, m)| m).collect();
    Ok(envelope::ok(&json!({"Members": members})))
}

/// `POST dashboard/projects/{id}/members/`: `{Member: M}`.
pub async fn add(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let id = uuid_path(&id)?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let head = lock_visible(&mut tx, id, user.id()).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    if !head.owned_by(user.id()) {
        return Err(ApiError::bad("only the project owner can add members"));
    }
    let (who, role) = who(&mut tx, &body).await?;
    let (linked, external) = match &who {
        Who::Linked(u) => (Some(u.as_str()), None),
        Who::External(name) => (None, Some(name.as_str())),
    };
    if let Some(u) = linked {
        let taken: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM project_members WHERE project_id = ? AND user_id = ?")
                .bind(id)
                .bind(u)
                .fetch_optional(&mut *tx)
                .await?;
        if taken.is_some() {
            return Err(ApiError::bad("user is already a member"));
        }
    }
    let member_id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO project_members (id, project_id, user_id, external_name, role, created_by, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&member_id)
    .bind(id)
    .bind(linked)
    .bind(external)
    .bind(role)
    .bind(user.id())
    .bind(now_micros())
    .execute(&mut *tx)
    .await?;
    let sql = format!("{MEMBERS} WHERE m.id = ?");
    let row: MemberRow = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&member_id).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    if let Some(u) = linked {
        let notice = Notice { to: u.to_owned(), title: ADDED_TITLE.into(), description: added_text(&head.title) };
        notices::send(&st, user.id(), vec![notice]).await;
    }
    let member = render::members(&st, vec![row]).await.pop().map(|(_, m)| m);
    Ok(envelope::ok(&json!({"Member": member})))
}

/// `DELETE dashboard/projects/{id}/members/{member_id}/`: "Member removed".
pub async fn remove(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path((id, member_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let (id, member_id) = (uuid_path(&id)?, uuid_path(&member_id)?);
    let mut tx = st.core.pool.begin().await?;
    let head = lock_visible(&mut tx, id, user.id()).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let member: Option<Option<String>> =
        sqlx::query_scalar("SELECT user_id FROM project_members WHERE id = ? AND project_id = ? FOR UPDATE")
            .bind(member_id)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let leaving = member.as_ref().is_some_and(|u| u.as_deref() == Some(user.id()));
    if !head.owned_by(user.id()) && !leaving {
        return Err(ApiError::bad("only the project owner can remove members"));
    }
    if member.is_none() {
        return Err(ApiError::bad("member not found"));
    }
    sqlx::query("DELETE FROM project_members WHERE id = ?").bind(member_id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok_message("Member removed"))
}

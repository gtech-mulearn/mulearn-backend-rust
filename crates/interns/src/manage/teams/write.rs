//! `POST teams/`, `PATCH` and `DELETE teams/{team_id}/`, `POST
//! teams/{team_id}/activate/` (Django `InternTeamAPI.post`, `.patch`,
//! `.delete`, `InternTeamActivateAPI`; `InternTeamWriteSerializer`).
//!
//! A code is 2–10 letters or digits, stored in upper case, and unique
//! ignoring case across every team. A Lead edits only their own team's
//! description; everything else is for Admins.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::{Body, CharSpec, Errors};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::{NOT_FOUND, one_json};
use crate::InternsState;
use crate::manage::{Scope, invalid};
use crate::membership::{self, Closed};

/// The fields a form sets; `None` = not sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamForm {
    /// The trimmed name.
    pub name: Option<String>,
    /// The upper-case code.
    pub code: Option<String>,
    /// The trimmed description (`Some(None)`: cleared).
    pub description: Option<Option<String>>,
}

/// `CODE_PATTERN`: 2–10 of `A-Z` and `0-9`.
///
/// ```
/// use interns::manage::teams::write::code_ok;
/// assert!(code_ok("AB") && code_ok("WEB2026") && !code_ok("A") && !code_ok("ab") && !code_ok("A-B"));
/// ```
pub fn code_ok(code: &str) -> bool {
    (2..=10).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// `InternTeamWriteSerializer`: `partial` for an edit; `own` is the team
/// edited, left out of the code check.
async fn form(
    conn: &mut MySqlConnection,
    body: &Body,
    partial: bool,
    own: Option<&str>,
) -> ApiResult<Result<TeamForm, Errors>> {
    if let Some(e) = body.unknown_fields(&["name", "code", "description"]) {
        return Ok(Err(e));
    }
    let mut e = Errors::default();
    let name = body.char("name", &CharSpec::text(75), !partial).unwrap_or_else(|m| {
        e.add("name", m);
        None
    });
    let mut code = body.char("code", &CharSpec::text(10), !partial).unwrap_or_else(|m| {
        e.add("code", m);
        None
    });
    if let Some(c) = code.as_mut() {
        *c = c.to_uppercase();
        if !code_ok(c) {
            e.add("code", "Code must be 2-10 letters or digits.");
        } else if let Some(text) = clash(conn, c, own).await? {
            e.add("code", text);
        }
    }
    let spec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };
    let description = match body.get("description") {
        None => None,
        Some(_) => match body.char("description", &spec, false) {
            Ok(d) => Some(d.filter(|d| !d.is_empty())),
            Err(m) => {
                e.add("description", m);
                None
            }
        },
    };
    Ok(if e.is_empty() { Ok(TeamForm { name, code, description }) } else { Err(e) })
}

/// The refusal when another team has `code` (in any case).
async fn clash(conn: &mut MySqlConnection, code: &str, own: Option<&str>) -> sqlx::Result<Option<String>> {
    let other: Option<(String, bool)> =
        sqlx::query_as("SELECT name, is_active FROM intern_teams WHERE code = ? AND id <> ? ORDER BY id LIMIT 1")
            .bind(code)
            .bind(own.unwrap_or(""))
            .fetch_optional(conn)
            .await?;
    Ok(other.map(|(name, active)| {
        if active {
            format!("Code '{code}' is already used by {name}.")
        } else {
            format!("Code '{code}' is already used by {name} (inactive). Activate it instead.")
        }
    }))
}

/// A duplicate key: two writes raced past the code check.
fn duplicate(err: &sqlx::Error) -> bool {
    err.as_database_error().is_some_and(|d| d.kind() == sqlx::error::ErrorKind::UniqueViolation)
}

const TAKEN: &str = "A team with this code already exists.";

/// `POST teams/` (Admins).
pub async fn create(
    State(st): State<InternsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::admin(&st, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let f = form(&mut tx, &body, false, None).await?.map_err(invalid)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = st.now();
    let done = sqlx::query(
        "INSERT INTO intern_teams (id, name, code, description, is_active, deactivated_at, deactivated_by, created_by, \
         created_at, updated_by, updated_at) VALUES (?, ?, ?, ?, 1, NULL, NULL, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&f.name)
    .bind(&f.code)
    .bind(f.description.flatten())
    .bind(&scope.actor)
    .bind(now)
    .bind(&scope.actor)
    .bind(now)
    .execute(&mut *tx)
    .await;
    match done {
        Err(err) if duplicate(&err) => return Err(ApiError::bad(TAKEN)),
        other => other?,
    };
    let team = one_json(&st, &mut tx, &id).await?;
    tx.commit().await?;
    Ok(ok_with(&Message::general("Team created successfully."), &team))
}

/// `PATCH teams/{team_id}/`: Admins any field, a Lead their own team's
/// description.
pub async fn edit(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(team_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<String> = sqlx::query_scalar("SELECT id FROM intern_teams WHERE id = ? FOR UPDATE")
        .bind(&team_id)
        .fetch_optional(&mut *tx)
        .await?;
    found.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    if !scope.admin {
        if body.keys().any(|k| k == "name" || k == "code") {
            return Err(ApiError::bad("Only an admin can change a team's name or code."));
        }
        if !scope.covers(&team_id) {
            return Err(ApiError::bad("You can only edit your own team."));
        }
    }
    let f = form(&mut tx, &body, true, Some(&team_id)).await?.map_err(invalid)?;
    let done = sqlx::query(
        "UPDATE intern_teams SET name = COALESCE(?, name), code = COALESCE(?, code), \
         description = IF(?, ?, description), updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&f.name)
    .bind(&f.code)
    .bind(f.description.is_some())
    .bind(f.description.clone().flatten())
    .bind(&scope.actor)
    .bind(st.now())
    .bind(&team_id)
    .execute(&mut *tx)
    .await;
    match done {
        Err(err) if duplicate(&err) => return Err(ApiError::bad(TAKEN)),
        other => other?,
    };
    let team = one_json(&st, &mut tx, &team_id).await?;
    tx.commit().await?;
    Ok(ok_with(&Message::general("Team updated successfully."), &team))
}

/// The 409 for a team that still has members.
///
/// ```
/// let e = interns::manage::teams::write::has_members(1);
/// let platform::envelope::ApiError::Failure { status, message, response } = e else { panic!() };
/// assert_eq!(status, 409);
/// assert_eq!(message.general[0], "This team still has 1 member. Reassign them before deactivating it.");
/// assert_eq!(*response, serde_json::json!({"member_count": 1}));
/// ```
pub fn has_members(n: i64) -> ApiError {
    let noun = if n == 1 { "member" } else { "members" };
    ApiError::Failure {
        status: 409,
        message: Box::new(Message::general(format!(
            "This team still has {n} {noun}. Reassign them before deactivating it."
        ))),
        response: Box::new(json!({"member_count": n})),
    }
}

/// `DELETE teams/{team_id}/` (Admins).
pub async fn deactivate(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(team_id): Path<String>,
) -> ApiResult<Response> {
    let scope = Scope::admin(&st, &user).await?;
    let by = scope.by(st.now());
    let mut tx = st.core.pool.begin().await?;
    let ended = match membership::close_team(&mut tx, &by, &team_id).await? {
        Closed::Members(n) => return Err(has_members(n)),
        Closed::Done(ended) => ended,
    };
    tx.commit().await?;
    Ok(ok_with(&Message::general("Team deactivated."), &json!({"ended_memberships": ended})))
}

/// `POST teams/{team_id}/activate/` (Admins).
pub async fn activate(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(team_id): Path<String>,
) -> ApiResult<Response> {
    let scope = Scope::admin(&st, &user).await?;
    let mut tx = st.core.pool.begin().await?;
    let active: Option<bool> = sqlx::query_scalar("SELECT is_active FROM intern_teams WHERE id = ? FOR UPDATE")
        .bind(&team_id)
        .fetch_optional(&mut *tx)
        .await?;
    match active {
        None => return Err(ApiError::bad(NOT_FOUND)),
        Some(true) => return Err(ApiError::bad("Team is already active.")),
        Some(false) => {}
    }
    sqlx::query(
        "UPDATE intern_teams SET is_active = 1, deactivated_at = NULL, deactivated_by = NULL, updated_by = ?, \
         updated_at = ? WHERE id = ?",
    )
    .bind(&scope.actor)
    .bind(st.now())
    .bind(&team_id)
    .execute(&mut *tx)
    .await?;
    let team: Value = one_json(&st, &mut tx, &team_id).await?.unwrap_or(Value::Null);
    tx.commit().await?;
    Ok(ok_with(&Message::general("Team activated."), &team))
}

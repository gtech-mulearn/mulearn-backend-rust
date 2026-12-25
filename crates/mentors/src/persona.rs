//! `persona/current/`, `persona/status/`, `persona/switch/` (Django
//! `PersonaCurrentAPI`, mentor_views.py:1231-1268, and persona_views.py).
//!
//! The scopes a mentor may switch into are [`crate::scopes`] (W4-MEN-9).
//! Reading the status writes nothing (W4-MEN-29); a switch records when it
//! happened and an audit row (W4-MEN-26).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::form::{Body, CharSpec, Errors};
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::model::{LEARNER, MENTOR_PERSONA, Tier};
use crate::{MentorsState, access, form, scopes};

/// The stored persona columns (`active_persona`, `active_scope_type`,
/// `active_scope_id`).
#[derive(Debug, Clone, Default, sqlx::FromRow)]
struct Settings {
    persona: Option<String>,
    scope_type: Option<String>,
    scope_id: Option<String>,
}

/// `user_id`'s persona; the defaults when they have no settings row.
async fn stored(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Settings> {
    let row: Option<Settings> = sqlx::query_as(
        "SELECT active_persona AS persona, active_scope_type AS scope_type, active_scope_id AS scope_id \
         FROM user_settings WHERE user_id = ? ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(conn)
    .await?;
    Ok(row.unwrap_or_default())
}

/// The name of the active scope: an organisation's title, a group's name,
/// "Global Mentor"; none for a learner.
async fn scope_name(conn: &mut MySqlConnection, p: &Settings) -> sqlx::Result<Option<String>> {
    if p.persona.as_deref() != Some(MENTOR_PERSONA) {
        return Ok(None);
    }
    let Some(kind) = p.scope_type.as_deref().and_then(Tier::parse) else { return Ok(None) };
    let sql = match kind {
        Tier::Company | Tier::Campus => "SELECT title FROM organization WHERE id = ?",
        Tier::Ig => "SELECT name FROM interest_group WHERE id = ?",
        Tier::Mentor => return Ok(Some("Global Mentor".into())),
    };
    sqlx::query_scalar(sql).bind(&p.scope_id).fetch_optional(conn).await
}

/// The `PersonaStatusSerializer` shape.
async fn status_json(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Value> {
    let p = stored(&mut *conn, user_id).await?;
    let name = scope_name(conn, &p).await?;
    Ok(json!({
        "active_persona": p.persona.clone().filter(|v| !v.is_empty()).unwrap_or_else(|| LEARNER.into()),
        "active_scope_type": p.scope_type,
        "active_scope_id": p.scope_id,
        "active_scope_name": name,
    }))
}

/// GET `persona/current/`: the persona and the scopes the caller may switch
/// into (none while their mentor account is deactivated).
///
/// # Errors
/// A failed query.
pub async fn current(State(st): State<MentorsState>, user: AuthUser) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let p = stored(&mut conn, user.id()).await?;
    let available = if scopes::profile_active(&mut conn, user.id()).await? {
        scopes::of(&mut conn, user.id()).await?
    } else {
        Vec::new()
    };
    let list: Vec<Value> =
        available.into_iter().map(|s| json!({"scope_type": s.scope_type, "scope_id": s.scope_id})).collect();
    Ok(ok(&json!({
        "active_persona": p.persona.unwrap_or_else(|| LEARNER.into()),
        "active_scope_type": p.scope_type,
        "active_scope_id": p.scope_id,
        "available_scopes": list,
    })))
}

/// GET `persona/status/`.
///
/// # Errors
/// 403 without the Mentor role, or a failed query.
pub async fn status(State(st): State<MentorsState>, user: AuthUser) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    Ok(ok(&status_json(&mut conn, user.id()).await?))
}

/// The checked switch request.
struct Switch {
    persona: String,
    scope_type: Option<String>,
    scope_id: Option<String>,
}

/// `PersonaSwitchSerializer`.
fn request(body: &Body) -> Result<Switch, Errors> {
    let mut e = Errors::default();
    let persona = match body.get("persona") {
        None => Err(platform::form::REQUIRED.to_owned()),
        Some(Value::Null) => Err(platform::form::NULL.to_owned()),
        Some(v) => {
            let s = platform::py::to_str(v);
            if s == LEARNER || s == MENTOR_PERSONA { Ok(s) } else { Err(format!("\"{s}\" is not a valid choice.")) }
        }
    };
    let persona = persona.map_err(|m| e.add("persona", m)).ok();
    let mut text = |key: &str, max: usize| {
        let spec = CharSpec { max_length: Some(max), allow_null: true, allow_blank: false, trim: true };
        let v = body.char(key, &spec, false).and_then(|v| v.map(|s| form::safe_text(&s).map(|()| s)).transpose());
        v.map_err(|m| e.add(key, m)).ok().flatten()
    };
    let scope_type = text("scope_type", 50);
    let scope_id = text("scope_id", 100);
    match persona {
        Some(persona) if e.is_empty() => Ok(Switch { persona, scope_type, scope_id }),
        _ => Err(e),
    }
}

/// The scope a mentor switch lands in: the named one, else the newest
/// active grant; refused while the profile is deactivated.
///
/// # Errors
/// Django's 403s, or a failed query.
async fn target(conn: &mut MySqlConnection, me: &str, req: &Switch) -> ApiResult<(Option<String>, Option<String>)> {
    let deactivated: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM user_mentor WHERE user_id = ? AND is_active = 0)")
            .bind(me)
            .fetch_one(&mut *conn)
            .await?;
    if deactivated {
        return Err(ApiError::coded(403, "Your mentor account is deactivated. You cannot switch to a mentor persona."));
    }
    let sql = format!(
        "{} AND (? IS NULL OR (g.scope_type = ? AND g.scope_id <=> ?)) ORDER BY g.granted_at DESC, g.id LIMIT 1",
        scopes::ACTIVE_GRANTS
    );
    let found: Option<(String, Option<String>)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(me)
        .bind(&req.scope_type)
        .bind(&req.scope_type)
        .bind(&req.scope_id)
        .fetch_optional(&mut *conn)
        .await?;
    match found {
        Some((t, id)) => Ok((Some(t), id)),
        None if req.scope_type.is_some() => {
            Err(ApiError::coded(403, "You do not hold an active mentor grant for the requested scope."))
        }
        None => Err(ApiError::coded(403, "You do not have an active mentor role to switch to.")),
    }
}

/// Stores the persona and the switch time (creating the settings row when
/// missing) and returns the settings row's id.
async fn save(conn: &mut MySqlConnection, me: &str, persona: &str, to: &Settings) -> sqlx::Result<String> {
    let now = now_micros();
    let done = sqlx::query(
        "UPDATE user_settings SET active_persona = ?, active_scope_type = ?, active_scope_id = ?, \
         last_persona_switched_at = ?, updated_by = ?, updated_at = ? WHERE user_id = ?",
    )
    .bind(persona)
    .bind(&to.scope_type)
    .bind(&to.scope_id)
    .bind(now)
    .bind(me)
    .bind(now)
    .bind(me)
    .execute(&mut *conn)
    .await?;
    if done.rows_affected() == 0 {
        sqlx::query(
            "INSERT INTO user_settings (id, user_id, is_public, is_userterms_approved, active_persona, active_scope_type, \
             active_scope_id, last_persona_switched_at, created_by, updated_by, created_at, updated_at) \
             SELECT ?, ?, 0, 0, ?, ?, ?, ?, ?, ?, ?, ? FROM DUAL \
             WHERE NOT EXISTS (SELECT 1 FROM user_settings WHERE user_id = ?)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(me)
        .bind(persona)
        .bind(&to.scope_type)
        .bind(&to.scope_id)
        .bind(now)
        .bind(me)
        .bind(me)
        .bind(now)
        .bind(now)
        .bind(me)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query_scalar("SELECT id FROM user_settings WHERE user_id = ? ORDER BY id LIMIT 1")
        .bind(me)
        .fetch_one(conn)
        .await
}

/// POST `persona/switch/`: to learner, or to one of the caller's scopes
/// (the newest grant when none is named).
///
/// # Errors
/// Django's 400 and 403s, or a failed query.
pub async fn switch(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let req = request(&body).map_err(Errors::into_message_error)?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let before = stored(&mut tx, me).await?;
    let (scope_type, scope_id) = if req.persona == LEARNER { (None, None) } else { target(&mut tx, me, &req).await? };
    let to = Settings { persona: Some(req.persona.clone()), scope_type, scope_id };
    let settings = save(&mut tx, me, &req.persona, &to).await?;
    audit::record(
        &mut tx,
        Entry {
            action: Action::PersonaSwitch,
            actor_id: me,
            subject_id: Some(me),
            ig_id: None,
            entity_name: "user_settings",
            entity_id: &settings,
            old_data: Some(
                json!({"persona": before.persona, "scope_type": before.scope_type, "scope_id": before.scope_id}),
            ),
            new_data: Some(json!({"persona": req.persona, "scope_type": to.scope_type, "scope_id": to.scope_id})),
            remarks: Some(format!("Persona switched to {}.", req.persona)),
        },
    )
    .await?;
    tx.commit().await?;
    let mut conn = st.core.pool.acquire().await?;
    Ok(ok(&status_json(&mut conn, me).await?))
}

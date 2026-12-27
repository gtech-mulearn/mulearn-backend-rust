//! Achievement administration on one user: `manual-issue/`, `revoke/`,
//! `audit/{muid}/`, and the paged `issued-log/` of every holding.
//!
//! Every route needs its `achievement.*` action (issue, revoke or view). An admin never issues or revokes
//! for themselves (owner ruling Q13, W2-IGA-47), and an achievement with a
//! VC is granted, not issued, so the user claims it as bulk-issue does
//! (Q10, W2-IGA-35).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::paged::{List, respond};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::py;
use platform::sql::Where;
use platform::time::py_isoformat_utc;
use serde_json::{Value, json};

use crate::AchievementsState;
use crate::board::{NO_USER, user_of};
use crate::issue::{self, Granted, Issue, Revoked, holds, named};
use platform::db::lock_user;

/// Refusal of a body without both keys.
pub const REQUIRED: &str = "muid and achievement_id are required";
/// Refusal of an admin acting on their own achievements.
pub const NOT_SELF: &str = "You cannot issue or revoke your own achievements";
/// Refusal of an unknown achievement id.
pub const NO_ACHIEVEMENT: &str = "Achievement not found";

/// The `muid` and `achievement_id` of a body, both truthy in Python.
///
/// # Errors
/// 400 [`REQUIRED`].
pub fn target(body: &Body) -> ApiResult<(String, String)> {
    match (body.truthy("muid"), body.truthy("achievement_id")) {
        (Some(m), Some(a)) => Ok((py::to_str(m), py::to_str(a))),
        _ => Err(ApiError::bad(REQUIRED)),
    }
}

/// Refuses `target` when it is the caller.
///
/// # Errors
/// 403 [`NOT_SELF`].
pub fn not_self(user: &AuthUser, target: &str) -> ApiResult<()> {
    if user.id() == target { Err(ApiError::Forbidden(NOT_SELF.to_owned())) } else { Ok(()) }
}

/// `POST achievement/manual-issue/`.
pub async fn manual_issue(
    State(st): State<AchievementsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementIssue).await?;
    let (muid, achievement) = target(&Body::parse(&headers, &bytes)?)?;
    let mut tx = st.core.pool.begin().await?;
    let receiver = user_of(&mut tx, &muid).await?;
    not_self(&user, &receiver)?;
    let Some((name, has_vc)) = named(&mut tx, &achievement).await? else {
        return Err(ApiError::bad(NO_ACHIEVEMENT));
    };
    if !lock_user(&mut tx, &receiver).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    let text = if has_vc {
        match issue::grant(&mut tx, &receiver, &achievement, user.id(), "admin_manual").await? {
            Granted::Granted => format!("Eligibility granted for '{name}'"),
            Granted::Held => return Err(ApiError::bad("Achievement already issued")),
            Granted::Pending => return Err(ApiError::bad("Already eligible")),
        }
    } else {
        if holds(&mut tx, &receiver, &achievement).await? {
            return Err(ApiError::bad("Achievement already issued or failed"));
        }
        let by = Some(user.id());
        issue::issue(
            &mut tx,
            Issue { user: &receiver, achievement: &achievement, rule_version: 0, source: "admin_manual", by },
        )
        .await?;
        format!("Achievement '{name}' issued to user")
    };
    tx.commit().await?;
    Ok(envelope::ok_message(text))
}

/// `POST achievement/revoke/`: the holding, else a pending grant.
pub async fn revoke(
    State(st): State<AchievementsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementRevoke).await?;
    let body = Body::parse(&headers, &bytes)?;
    let (muid, achievement) = target(&body)?;
    let reason = body.get("reason").cloned().unwrap_or(Value::Null);
    let mut tx = st.core.pool.begin().await?;
    let holder = user_of(&mut tx, &muid).await?;
    not_self(&user, &holder)?;
    if !lock_user(&mut tx, &holder).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    let text = match issue::revoke(&mut tx, &holder, &achievement, user.id(), &reason).await? {
        Revoked::Holding => "Achievement revoked successfully",
        Revoked::Grant => "Eligibility grant revoked successfully",
        Revoked::Nothing => return Err(ApiError::bad("Achievement not found for user")),
    };
    tx.commit().await?;
    Ok(envelope::ok_message(text))
}

#[derive(sqlx::FromRow)]
struct AuditRow {
    id: String,
    achievement_id: String,
    name: String,
    action: String,
    rule_version: Option<i32>,
    metadata: Option<platform::json_text::JsonText>,
    performed_by: Option<String>,
    created_at: NaiveDateTime,
}

/// `GET achievement/audit/{muid}/`: the user's newest 100 audit rows.
pub async fn audit(
    State(st): State<AchievementsState>,
    user: AuthUser,
    Path(muid): Path<String>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementView).await?;
    let mut conn = st.core.pool.acquire().await?;
    let subject = user_of(&mut conn, &muid).await?;
    let rows: Vec<AuditRow> = sqlx::query_as(
        "SELECT l.id, l.achievement_id, a.name, l.action, l.rule_version, CAST(l.metadata AS CHAR) AS metadata, l.performed_by, l.created_at
         FROM achievement_audit_log l JOIN achievement a ON a.id = l.achievement_id
         WHERE l.user_id = ? ORDER BY l.created_at DESC, l.id LIMIT 100",
    )
    .bind(&subject)
    .fetch_all(&mut *conn)
    .await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "achievement_id": r.achievement_id,
                "achievement_name": r.name,
                "action": r.action,
                "rule_version": r.rule_version,
                "metadata": r.metadata.map(|m| m.0),
                "performed_by": r.performed_by,
                "created_at": py_isoformat_utc(r.created_at),
            })
        })
        .collect();
    Ok(envelope::ok(&data))
}

/// The holdings of `issued-log/`: Django's joins, its search fields with
/// the user's `full_name` in place of the `first_name` that crashed every
/// search (W2-IGA-23), newest first.
const ISSUED: List<'static> = List {
    count_from: "FROM user_achievements_log l JOIN `user` u ON u.id = l.user_id JOIN achievement a ON a.id = l.achievement_id",
    select: "SELECT l.id, u.muid, u.full_name, a.name, l.is_issued, l.created_at, ub.full_name
             FROM user_achievements_log l JOIN `user` u ON u.id = l.user_id JOIN achievement a ON a.id = l.achievement_id
             LEFT JOIN `user` ub ON ub.id = l.updated_by",
    sort: SortMap(&[("created_at", &["l.created_at"])]),
    tiebreak: "l.id",
    default_order: "l.created_at DESC, l.id",
};

/// The searched columns of `issued-log/`.
pub const ISSUED_SEARCH: &[&str] = &["u.muid", "u.full_name", "a.name"];

type IssuedRow = (String, String, Option<String>, String, bool, NaiveDateTime, Option<String>);

/// `GET achievement/issued-log/`.
pub async fn issued_log(
    State(st): State<AchievementsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementView).await?;
    let q = PageQuery::parse(raw.as_deref());
    let mut w = Where::default();
    w.search(ISSUED_SEARCH, q.search.as_deref());
    let page = ISSUED.fetch::<IssuedRow>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data: Vec<Value> = page
        .rows
        .into_iter()
        .map(|(id, muid, user_name, achievement, is_issued, created_at, issued_by)| {
            json!({
                "id": id,
                "muid": muid,
                "user_name": user_name,
                "achievement_name": achievement,
                "is_issued": is_issued,
                "created_at": py_isoformat_utc(created_at),
                "issued_by": issued_by,
            })
        })
        .collect();
    Ok(respond(&data, &page.pagination))
}

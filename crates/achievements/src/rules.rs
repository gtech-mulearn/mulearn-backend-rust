//! Rule administration: `rules/`, `rules/create/`, `rules/{rule_id}/`
//! (GET, PATCH), `rules/{rule_id}/activate/` and `deactivate/`.
//!
//! A rule's type and conditions are checked ([`crate::conditions`]). An
//! achievement has one active rule at a time: create and activate turn the
//! others off in the same transaction, which first locks the achievement's
//! row, so two writes never pick the same version or leave two rules on
//! (W2-IGA-31). The list is ordered (W2-IGA-37).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::permission::Permission;
use platform::py;
use platform::time::{now_micros, py_isoformat_utc};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::AchievementsState;
use crate::admin::NO_ACHIEVEMENT;
use crate::conditions::{check, writable};

/// Refusal of an unknown rule id.
pub const NO_RULE: &str = "Rule not found";

/// One rule as the admin routes show it.
#[derive(sqlx::FromRow)]
pub struct RuleRow {
    id: String,
    achievement_id: String,
    achievement_name: String,
    version: i32,
    rule_type: String,
    conditions: platform::json_text::JsonText,
    is_active: Option<bool>,
    created_at: NaiveDateTime,
}

const SELECT: &str = "SELECT r.id, r.achievement_id, a.name AS achievement_name, r.version, r.rule_type,
                             CAST(r.conditions AS CHAR) AS conditions,
                             r.is_active, r.created_at
                      FROM achievement_rule r JOIN achievement a ON a.id = r.achievement_id";

impl RuleRow {
    /// `{id, achievement_id, achievement_name, version, rule_type, conditions, is_active}`,
    /// with `created_at` when `with_created`.
    fn shown(&self, with_created: bool) -> Value {
        let mut v = json!({
            "id": self.id,
            "achievement_id": self.achievement_id,
            "achievement_name": self.achievement_name,
            "version": self.version,
            "rule_type": self.rule_type,
            "conditions": self.conditions.0,
            "is_active": self.is_active,
        });
        if with_created {
            v["created_at"] = json!(py_isoformat_utc(self.created_at));
        }
        v
    }
}

async fn rule(conn: &mut MySqlConnection, id: &str) -> ApiResult<RuleRow> {
    let sql = format!("{SELECT} WHERE r.id = ?");
    let row: Option<RuleRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await?;
    row.ok_or_else(|| ApiError::bad(NO_RULE))
}

/// Locks `achievement`'s row; false when there is none.
async fn lock_achievement(conn: &mut MySqlConnection, achievement: &str) -> sqlx::Result<bool> {
    let found: Option<String> = sqlx::query_scalar("SELECT id FROM achievement WHERE id = ? FOR UPDATE")
        .bind(achievement)
        .fetch_optional(conn)
        .await?;
    Ok(found.is_some())
}

/// Turns off every rule of `achievement` but `keep`.
async fn others_off(conn: &mut MySqlConnection, achievement: &str, keep: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE achievement_rule SET is_active = 0, updated_at = ? WHERE achievement_id = ? AND id <> ? AND is_active",
    )
    .bind(now_micros())
    .bind(achievement)
    .bind(keep)
    .execute(conn)
    .await
    .map(|_| ())
}

/// `GET achievement/rules/`.
pub async fn list(State(st): State<AchievementsState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let sql = format!("{SELECT} ORDER BY r.created_at, r.id");
    let rows: Vec<RuleRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(&st.core.pool).await?;
    Ok(envelope::ok(&rows.iter().map(|r| r.shown(true)).collect::<Vec<_>>()))
}

/// `GET achievement/rules/{rule_id}/`.
pub async fn one(State(st): State<AchievementsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    Ok(envelope::ok(&rule(&mut *st.core.pool.acquire().await?, &id).await?.shown(true)))
}

/// `POST achievement/rules/create/`: the achievement's next version, the
/// only active one.
pub async fn create(
    State(st): State<AchievementsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    let missing: Vec<&str> =
        ["achievement_id", "rule_type", "conditions"].into_iter().filter(|k| body.get(k).is_none()).collect();
    if !missing.is_empty() {
        return Err(ApiError::bad(format!("Missing required fields: {}", missing.join(", "))));
    }
    let field = |k: &str| body.get(k).cloned().unwrap_or(Value::Null);
    let rule_type = writable(&field("rule_type")).map_err(ApiError::bad)?;
    let conditions = field("conditions");
    check(rule_type, &conditions).map_err(ApiError::bad)?;
    let achievement = py::to_str(&field("achievement_id"));
    let mut tx = st.core.pool.begin().await?;
    if !lock_achievement(&mut tx, &achievement).await? {
        return Err(ApiError::bad(NO_ACHIEVEMENT));
    }
    let top: Option<i32> = sqlx::query_scalar("SELECT MAX(version) FROM achievement_rule WHERE achievement_id = ?")
        .bind(&achievement)
        .fetch_one(&mut *tx)
        .await?;
    let version = top.unwrap_or(0) + 1;
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO achievement_rule (id, achievement_id, version, rule_type, conditions, is_active, created_by,
                                       created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, 1, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&achievement)
    .bind(version)
    .bind(rule_type)
    .bind(platform::json_text::JsonText(conditions.clone()))
    .bind(user.id())
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    others_off(&mut tx, &achievement, &id).await?;
    tx.commit().await?;
    Ok(envelope::ok_with(
        &Message::general(format!("Rule v{version} created successfully")),
        &json!({"rule_id": id, "version": version}),
    ))
}

/// The keys a rule edit may send.
const EDITABLE: [&str; 2] = ["conditions", "rule_type"];

/// `PATCH achievement/rules/{rule_id}/`: the type and the conditions.
pub async fn patch(
    State(st): State<AchievementsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut conn = st.core.pool.acquire().await?;
    let mut row = rule(&mut conn, &id).await?;
    let mut unknown: Vec<&str> = body.keys().filter(|k| !EDITABLE.contains(k)).collect();
    if !unknown.is_empty() {
        unknown.sort_unstable();
        return Err(ApiError::bad(format!(
            "Fields not editable: {}. Only rule_type and conditions can be updated.",
            unknown.join(", ")
        )));
    }
    let (rule_type, conditions) = (body.get("rule_type"), body.get("conditions"));
    if rule_type.is_none() && conditions.is_none() {
        return Err(ApiError::bad("No editable fields provided. Supply at least one of: rule_type, conditions."));
    }
    if let Some(t) = rule_type {
        writable(t).map_err(ApiError::bad)?.clone_into(&mut row.rule_type);
    }
    if let Some(c) = conditions {
        row.conditions = platform::json_text::JsonText(c.clone());
    }
    check(&row.rule_type, &row.conditions.0).map_err(ApiError::bad)?;
    sqlx::query("UPDATE achievement_rule SET rule_type = ?, conditions = ?, updated_at = ? WHERE id = ?")
        .bind(&row.rule_type)
        .bind(&row.conditions)
        .bind(now_micros())
        .bind(&id)
        .execute(&mut *conn)
        .await?;
    Ok(envelope::ok_with(&Message::general(format!("Rule v{} updated successfully", row.version)), &row.shown(false)))
}

/// `POST achievement/rules/{rule_id}/deactivate/`.
pub async fn deactivate(
    State(st): State<AchievementsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let mut conn = st.core.pool.acquire().await?;
    let row = rule(&mut conn, &id).await?;
    sqlx::query("UPDATE achievement_rule SET is_active = 0, updated_at = ? WHERE id = ?")
        .bind(now_micros())
        .bind(&id)
        .execute(&mut *conn)
        .await?;
    Ok(envelope::ok_message(format!("Rule v{} deactivated", row.version)))
}

/// `POST achievement/rules/{rule_id}/activate/`: this rule on, the
/// achievement's others off.
pub async fn activate(
    State(st): State<AchievementsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let mut tx = st.core.pool.begin().await?;
    let row = rule(&mut tx, &id).await?;
    lock_achievement(&mut tx, &row.achievement_id).await?;
    let active: Option<bool> = sqlx::query_scalar("SELECT is_active FROM achievement_rule WHERE id = ? FOR UPDATE")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
    if active == Some(true) {
        return Err(ApiError::bad(format!("Rule v{} is already active", row.version)));
    }
    sqlx::query("UPDATE achievement_rule SET is_active = 1, updated_at = ? WHERE id = ?")
        .bind(now_micros())
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    others_off(&mut tx, &row.achievement_id, &id).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(format!("Rule v{} activated", row.version)))
}

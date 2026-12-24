//! The achievements themselves: `list/` for any user, and `create/`,
//! `update/{id}/` ([`write`]) and `delete/{id}/` for achievement managers.
//!
//! `list/` shows Django's `AchievementSerializer` (`fields = "__all__"`)
//! with `icon_url` built from the configured media base, not the request's
//! host (W2-IGA-40), and is ordered (W2-IGA-37). Its `?user_id=` marks the
//! holdings of the caller, of anyone for an achievement manager, and
//! otherwise only of a public profile, as the public list shows them
//! (W2-IGA-67). An achievement someone
//! holds is not deleted (Q9, W2-IGA-36): Django's cascade erased earned
//! achievements.

pub mod form;
pub mod write;

use std::collections::HashSet;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::in_use::{Use, count, refusal};
use platform::media::MediaStore;
use platform::pagination::query_last;
use platform::permission::{Access, Permission};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::AchievementsState;
use crate::admin::NO_ACHIEVEMENT;
use crate::board::held;
use crate::holders::PUBLIC;

/// One `achievement` row.
#[derive(Debug, sqlx::FromRow)]
pub struct Row {
    /// Id.
    pub id: String,
    /// Unique name.
    pub name: String,
    /// Description.
    pub description: String,
    /// A media path or a full link.
    pub icon: Option<String>,
    /// Whether it carries a verifiable credential.
    pub has_vc: bool,
    /// Tags (a JSON list).
    pub tags: platform::json_text::JsonText,
    /// `type`.
    #[sqlx(rename = "type")]
    pub kind: String,
    /// The VC template.
    pub template_id: Option<String>,
    /// Last change.
    pub updated_at: NaiveDateTime,
    /// Creation.
    pub created_at: NaiveDateTime,
    /// The level it marks.
    pub level_id: Option<String>,
    /// Last editor.
    pub updated_by: String,
    /// Creator.
    pub created_by: String,
}

/// The columns of [`Row`].
pub const COLUMNS: &str = "id, name, description, icon, has_vc, CAST(tags AS CHAR) AS tags, type, template_id, updated_at, created_at, level_id, updated_by, created_by";

/// Django's `MEDIA_URL`.
pub const MEDIA_URL: &str = "/muback-media/";

/// The link of a stored icon: a full `http(s)` link as is, a media path on
/// the configured media host, nothing for no icon.
pub fn icon_url(media: &MediaStore, icon: Option<&str>) -> Option<String> {
    icon.filter(|i| !i.is_empty()).and_then(|i| media.stored_url(Some(i)))
}

/// The public list's icon link: Django's `MEDIA_URL` path with no host.
///
/// ```
/// use achievements::achievement::media_path;
/// assert_eq!(media_path(Some("achievements/icons/a.png")).as_deref(), Some("/muback-media/achievements/icons/a.png"));
/// assert_eq!(media_path(Some("https://cdn.example/a.png")).as_deref(), Some("https://cdn.example/a.png"));
/// assert_eq!(media_path(Some("")), None);
/// assert_eq!(media_path(None), None);
/// ```
pub fn media_path(icon: Option<&str>) -> Option<String> {
    let i = icon.filter(|i| !i.is_empty())?;
    Some(if i.starts_with("http://") || i.starts_with("https://") { i.to_owned() } else { format!("{MEDIA_URL}{i}") })
}

impl Row {
    /// `AchievementSerializer`: the primary key, the two computed fields,
    /// the columns, then the relations.
    pub fn shown(&self, media: &MediaStore, has_achievement: bool) -> Value {
        json!({
            "id": self.id,
            "icon_url": icon_url(media, self.icon.as_deref()),
            "has_achievement": has_achievement,
            "name": self.name,
            "description": self.description,
            "icon": self.icon,
            "has_vc": self.has_vc,
            "tags": self.tags.0,
            "type": self.kind,
            "template_id": self.template_id,
            "updated_at": drf_datetime(self.updated_at),
            "created_at": drf_datetime(self.created_at),
            "level_id": self.level_id,
            "updated_by": self.updated_by,
            "created_by": self.created_by,
        })
    }
}

/// `GET achievement/list/`: every achievement; `?user_id=` marks those the
/// user holds, when the caller may see them ([`sees_holdings`]).
pub async fn list(State(st): State<AchievementsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let holds = match query_last(raw.as_deref(), "user_id") {
        Some(target) if !target.is_empty() && sees_holdings(&st, &mut conn, &user, &target).await? => {
            held(&mut conn, &target).await?
        }
        _ => HashSet::new(),
    };
    let sql = format!("SELECT {COLUMNS} FROM achievement ORDER BY name, id");
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(&mut *conn).await?;
    Ok(envelope::ok(&rows.iter().map(|r| r.shown(&st.core.media, holds.contains(&r.id))).collect::<Vec<_>>()))
}

/// Whether `user` may see what `target` holds: their own holdings, anyone's
/// for an achievement manager, else only a public profile's
/// ([`PUBLIC`]); the others read as an unknown user's (W2-IGA-67).
///
/// # Errors
/// A failed query or permission lookup.
pub async fn sees_holdings(
    st: &AchievementsState,
    conn: &mut MySqlConnection,
    user: &AuthUser,
    target: &str,
) -> ApiResult<bool> {
    if target == user.id()
        || matches!(st.core.permissions.access(user, Permission::AchievementManage).await?, Access::Everywhere)
    {
        return Ok(true);
    }
    let sql = format!("SELECT 1 FROM `user` u WHERE u.id = ? AND {PUBLIC}");
    let shown: Option<i32> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(target).fetch_optional(conn).await?;
    Ok(shown.is_some())
}

/// Locks achievement `id`'s row.
///
/// # Errors
/// 400 [`NO_ACHIEVEMENT`], or a failed query.
pub async fn locked(conn: &mut MySqlConnection, id: &str) -> ApiResult<Row> {
    let sql = format!("SELECT {COLUMNS} FROM achievement WHERE id = ? FOR UPDATE");
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await?;
    row.ok_or_else(|| ApiError::bad(NO_ACHIEVEMENT))
}

/// What keeps an achievement: its holders.
pub const USES: [Use; 1] = [Use { label: "holders", table: "user_achievements_log", column: "achievement_id" }];

/// `DELETE achievement/delete/{id}/`: with its rules, grants and audit rows
/// (the foreign keys cascade), unless someone holds it.
pub async fn delete(
    State(st): State<AchievementsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let mut tx = st.core.pool.begin().await?;
    locked(&mut tx, &id).await?;
    if let Some(text) = refusal("achievement", &count(&mut tx, &USES, &id).await?) {
        return Err(ApiError::bad(text));
    }
    sqlx::query("DELETE FROM achievement WHERE id = ?").bind(&id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok_message("Achievement deleted successfully"))
}

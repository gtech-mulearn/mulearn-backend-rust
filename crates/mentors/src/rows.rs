//! Application and grant rows and the shapes the routes answer with
//! (Django `MentorApplicationListSerializer`, `MentorApplicationProfileSerializer`,
//! `MentorApplicationPublicSerializer`, `MentorScopeGrantSerializer`,
//! `MentorRegisterSerializer.to_representation`, serializers.py:48-150, 567-601).

use chrono::NaiveDateTime;
use platform::json_text::JsonText;
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

/// One application with its user and organisation.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AppRow {
    /// `id`.
    pub id: String,
    /// `user_id`.
    pub user_id: String,
    /// `user.full_name`.
    pub user_full_name: String,
    /// `user.email`.
    pub user_email: String,
    /// `user.muid`.
    pub muid: String,
    /// `reason`.
    pub reason: Option<String>,
    /// `preferred_ig_ids`, as stored.
    pub preferred_ig_ids: Option<JsonText>,
    /// `verification_note`.
    pub verification_note: Option<String>,
    /// `verified_at`.
    pub verified_at: Option<NaiveDateTime>,
    /// `mentor_tier`.
    pub mentor_tier: String,
    /// `org_id`.
    pub org_id: Option<String>,
    /// `organization.title`.
    pub org_name: Option<String>,
    /// `status`.
    pub status: String,
    /// `created_at`.
    pub created_at: NaiveDateTime,
    /// `updated_at`.
    pub updated_at: NaiveDateTime,
}

/// `SELECT … FROM` of [`AppRow`] (aliases `a`, `u`, `o`).
pub const APP_SELECT: &str = "SELECT a.id, a.user_id, u.full_name AS user_full_name, u.email AS user_email, u.muid, \
     a.reason, CAST(a.preferred_ig_ids AS CHAR) AS preferred_ig_ids, a.verification_note, a.verified_at, a.mentor_tier, a.org_id, \
     o.title AS org_name, a.status, a.created_at, a.updated_at \
     FROM mentor_application a JOIN `user` u ON u.id = a.user_id LEFT JOIN organization o ON o.id = a.org_id";

/// The `FROM` of a count over [`APP_SELECT`].
pub const APP_FROM: &str = "FROM mentor_application a JOIN `user` u ON u.id = a.user_id";

/// The stored JSON, or `null`.
fn stored(v: Option<&JsonText>) -> Value {
    v.map_or(Value::Null, |j| j.0.clone())
}

impl AppRow {
    /// The stored interest group ids, as strings.
    pub fn igs(&self) -> Vec<String> {
        crate::igs::stored(self.preferred_ig_ids.as_ref().map(|j| &j.0))
    }

    /// `MentorApplicationListSerializer` (the admin views): `org` is the id.
    pub fn list_json(&self) -> Value {
        json!({
            "id": self.id,
            "user_id": self.user_id,
            "user_full_name": self.user_full_name,
            "user_email": self.user_email,
            "muid": self.muid,
            "reason": self.reason,
            "preferred_ig_ids": stored(self.preferred_ig_ids.as_ref()),
            "verification_note": self.verification_note,
            "verified_at": self.verified_at.map(drf_datetime),
            "mentor_tier": self.mentor_tier,
            "org": self.org_id,
            "org_name": self.org_name,
            "status": self.status,
            "created_at": drf_datetime(self.created_at),
            "updated_at": drf_datetime(self.updated_at),
        })
    }

    /// `MentorApplicationProfileSerializer` (the mentor's own profile):
    /// `org` is the organisation's title.
    pub fn profile_json(&self) -> Value {
        let mut v = self.list_json();
        v["org"] = json!(self.org_name);
        v
    }

    /// `MentorApplicationPublicSerializer`: the profile shape without the
    /// review note.
    pub fn public_json(&self) -> Value {
        let mut v = self.profile_json();
        if let Value::Object(map) = &mut v {
            map.shift_remove("verification_note");
        }
        v
    }
}

/// The application `id`, if it exists.
///
/// # Errors
/// A failed query.
pub async fn app_by_id(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<AppRow>> {
    let sql = format!("{APP_SELECT} WHERE a.id = ?");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await
}

/// Every application of the users `user_ids` (`status` when given), newest
/// change first: `updated_at` descending (`get_applications`), id last.
///
/// # Errors
/// A failed query.
pub async fn apps_of(
    conn: &mut MySqlConnection,
    user_ids: &[String],
    status: Option<&str>,
) -> sqlx::Result<Vec<AppRow>> {
    let sql = format!("{APP_SELECT} WHERE a.user_id IN ({{ids}}) ORDER BY a.updated_at DESC, a.id");
    let mut rows: Vec<AppRow> = platform::sql::fetch_in(&mut *conn, &sql, &[], user_ids).await?;
    if let Some(s) = status {
        rows.retain(|r| r.status == s);
    }
    Ok(rows)
}

/// One grant (`MentorScopeGrantSerializer`).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct GrantRow {
    /// `id`.
    pub id: String,
    /// `scope_type`.
    pub scope_type: String,
    /// `scope_id`.
    pub scope_id: Option<String>,
    /// `is_active`.
    pub is_active: bool,
    /// The granter's name.
    pub granted_by_name: Option<String>,
    /// `granted_at`.
    pub granted_at: NaiveDateTime,
    /// The revoker's name.
    pub revoked_by_name: Option<String>,
    /// `revoked_at`.
    pub revoked_at: Option<NaiveDateTime>,
}

impl GrantRow {
    /// The serializer's fields.
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "scope_type": self.scope_type,
            "scope_id": self.scope_id,
            "is_active": self.is_active,
            "granted_by_name": self.granted_by_name,
            "granted_at": drf_datetime(self.granted_at),
            "revoked_by_name": self.revoked_by_name,
            "revoked_at": self.revoked_at.map(drf_datetime),
        })
    }
}

/// Every grant of application `app_id`, newest first.
///
/// # Errors
/// A failed query.
pub async fn grants_of(conn: &mut MySqlConnection, app_id: &str) -> sqlx::Result<Vec<GrantRow>> {
    sqlx::query_as(
        "SELECT g.id, g.scope_type, g.scope_id, g.is_active = 1 AS is_active, gb.full_name AS granted_by_name, \
         g.granted_at, rb.full_name AS revoked_by_name, g.revoked_at FROM mentor_scope_grant g \
         LEFT JOIN `user` gb ON gb.id = g.granted_by LEFT JOIN `user` rb ON rb.id = g.revoked_by \
         WHERE g.application_id = ? ORDER BY g.granted_at DESC, g.id",
    )
    .bind(app_id)
    .fetch_all(conn)
    .await
}

/// The mentor profile fields shown with an application
/// (`to_representation` reads them from `user_mentor`).
#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct ProfileFields {
    /// `about`.
    pub about: Option<String>,
    /// `expertise`.
    pub expertise: Option<String>,
    /// `hours`.
    pub hours: Option<String>,
}

/// `user_id`'s profile fields; all null without a profile.
///
/// # Errors
/// A failed query.
pub async fn profile_fields(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<ProfileFields> {
    let found = sqlx::query_as(
        "SELECT about, expertise, hours FROM user_mentor WHERE user_id = ? ORDER BY created_at, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(conn)
    .await?;
    Ok(found.unwrap_or_default())
}

/// `MentorRegisterSerializer(application).data`: the application's fields
/// and the profile's.
pub fn register_json(app: &AppRow, profile: &ProfileFields) -> Value {
    json!({
        "id": app.id,
        "reason": app.reason,
        "preferred_ig_ids": stored(app.preferred_ig_ids.as_ref()),
        "mentor_tier": app.mentor_tier,
        "org": app.org_id,
        "about": profile.about,
        "expertise": profile.expertise,
        "hours": profile.hours,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> AppRow {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, 5).unwrap();
        AppRow {
            id: "a".into(),
            user_id: "u".into(),
            user_full_name: "N".into(),
            user_email: "e".into(),
            muid: "m".into(),
            reason: None,
            preferred_ig_ids: Some(JsonText(json!(["i"]))),
            verification_note: Some("n".into()),
            verified_at: None,
            mentor_tier: "COMPANY_MENTOR".into(),
            org_id: Some("o".into()),
            org_name: Some("Org".into()),
            status: "APPROVED".into(),
            created_at: t,
            updated_at: t,
        }
    }

    #[test]
    fn shapes_differ_only_where_django_does() {
        let r = row();
        assert_eq!(r.list_json()["org"], "o");
        assert_eq!(r.profile_json()["org"], "Org");
        assert_eq!(r.profile_json()["verification_note"], "n");
        assert!(r.public_json().get("verification_note").is_none());
        assert_eq!(r.list_json()["created_at"], "2026-01-02T03:04:05Z");
        assert_eq!(r.igs(), ["i"]);
        let reg = register_json(&r, &ProfileFields { about: Some("x".into()), ..Default::default() });
        assert_eq!((reg["org"].as_str(), reg["about"].as_str(), reg["hours"].is_null()), (Some("o"), Some("x"), true));
    }
}

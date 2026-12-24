//! `GET {user_id}/` (Django's `UserDetailsSerializer`) and the body a
//! `PATCH {user_id}/` answers with (`UserDetailsEditSerializer`).
//!
//! Link ids come by link id, the order MySQL read them for Django through
//! the `user_id` index (W2-USR-32: interest groups keep that order once
//! alter 1.99's unique key would let MySQL read them by group id).

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::NaiveDate;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::permission::Permission;
use serde_json::{Map, Value, json};
use sqlx::{FromRow, MySqlPool};

use platform::db::ACTIVE;

use super::NOT_AVAILABLE;
use crate::UsersState;

/// The user columns both answers show.
#[derive(Debug, FromRow)]
pub struct Person {
    id: String,
    full_name: String,
    email: String,
    mobile: Option<String>,
    gender: Option<String>,
    discord_id: Option<String>,
    dob: Option<NaiveDate>,
    district_id: Option<String>,
}

/// The active user `user_id`, if any.
///
/// # Errors
/// A failed query.
pub async fn person(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Option<Person>> {
    let sql = format!(
        "SELECT u.id, u.full_name, u.email, u.mobile, u.gender, u.discord_id, u.dob, u.district_id
           FROM `user` u WHERE u.id = ? AND {ACTIVE}"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_optional(pool).await
}

/// One organisation link with its organisation's place.
#[derive(Debug, FromRow)]
struct OrgLink {
    org_id: String,
    org_type: String,
    department_id: Option<String>,
    graduation_year: Option<String>,
    district: Option<String>,
    state: Option<String>,
    country: Option<String>,
}

impl OrgLink {
    /// Django's `CollegeSerializer` for College and School links,
    /// `OrgSerializer` for the rest.
    fn json(&self) -> Value {
        if matches!(self.org_type.as_str(), "College" | "School") {
            json!({
                "org": self.org_id,
                "org_type": self.org_type,
                "department": self.department_id,
                "graduation_year": self.graduation_year,
                "country": self.country,
                "state": self.state,
                "district": self.district,
            })
        } else {
            json!({"org": self.org_id, "org_type": self.org_type})
        }
    }
}

/// `user_id`'s organisation links, oldest id first.
async fn org_links(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Vec<OrgLink>> {
    sqlx::query_as(
        "SELECT l.org_id, o.org_type, l.department_id, l.graduation_year, d.id AS district, s.id AS state,
                s.country_id AS country
           FROM user_organization_link l JOIN organization o ON o.id = l.org_id
           LEFT JOIN district d ON d.id = o.district_id LEFT JOIN zone z ON z.id = d.zone_id
           LEFT JOIN state s ON s.id = z.state_id
          WHERE l.user_id = ? ORDER BY l.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// The ids of `user_id`'s role links and interest-group links.
async fn link_ids(pool: &MySqlPool, user_id: &str) -> sqlx::Result<(Vec<String>, Vec<String>)> {
    let roles = sqlx::query_scalar("SELECT role_id FROM user_role_link WHERE user_id = ? ORDER BY id")
        .bind(user_id)
        .fetch_all(pool)
        .await?;
    let igs = sqlx::query_scalar("SELECT ig_id FROM user_ig_link WHERE user_id = ? ORDER BY id")
        .bind(user_id)
        .fetch_all(pool)
        .await?;
    Ok((roles, igs))
}

/// The `GET` answer: the user, their role ids, organisation links (`null`
/// when none) and interest-group ids.
///
/// # Errors
/// A failed query.
pub async fn shown(pool: &MySqlPool, p: &Person) -> sqlx::Result<Value> {
    let orgs = org_links(pool, &p.id).await?;
    let (roles, igs) = link_ids(pool, &p.id).await?;
    let organizations = if orgs.is_empty() { Value::Null } else { orgs.iter().map(OrgLink::json).collect() };
    Ok(json!({
        "user_id": p.id,
        "full_name": p.full_name,
        "email": p.email,
        "mobile": p.mobile,
        "gender": p.gender,
        "discord_id": p.discord_id,
        "dob": p.dob.map(|d| d.to_string()),
        "role": roles,
        "organizations": organizations,
        "interest_groups": igs,
        "district": p.district_id,
    }))
}

/// The newest College link's place, department and year, as the edit
/// answer adds them.
#[derive(Debug, FromRow)]
struct College {
    country: Option<String>,
    state: Option<String>,
    district: Option<String>,
    department: Option<String>,
    graduation_year: Option<String>,
}

/// The `PATCH` answer: the user's columns, then (when they have a College
/// link) the newest College's place, department and year, then the ids of
/// every organisation, role and interest-group link.
///
/// # Errors
/// A failed query.
pub async fn edited(pool: &MySqlPool, p: &Person) -> sqlx::Result<Value> {
    let mut out = Map::new();
    for (k, v) in [
        ("id", json!(p.id)),
        ("full_name", json!(p.full_name)),
        ("email", json!(p.email)),
        ("mobile", json!(p.mobile)),
        ("gender", json!(p.gender)),
        ("dob", json!(p.dob.map(|d| d.to_string()))),
        ("discord_id", json!(p.discord_id)),
        ("district", json!(p.district_id)),
    ] {
        out.insert(k.to_owned(), v);
    }
    let college: Option<College> = sqlx::query_as(
        "SELECT IF(d.id IS NULL, NULL, s.country_id) AS country, IF(d.id IS NULL, NULL, s.id) AS state,
                d.id AS district, l.department_id AS department, l.graduation_year
           FROM user_organization_link l JOIN organization o ON o.id = l.org_id
           LEFT JOIN district d ON d.id = o.district_id LEFT JOIN zone z ON z.id = d.zone_id
           LEFT JOIN state s ON s.id = z.state_id
          WHERE l.user_id = ? AND o.org_type = 'College' ORDER BY l.created_at DESC, l.id DESC LIMIT 1",
    )
    .bind(&p.id)
    .fetch_optional(pool)
    .await?;
    if let Some(c) = college {
        for (k, v) in [
            ("country", c.country),
            ("state", c.state),
            ("district", c.district),
            ("department", c.department),
            ("graduation_year", c.graduation_year),
        ] {
            out.insert(k.to_owned(), json!(v));
        }
    }
    let orgs: Vec<String> =
        sqlx::query_scalar("SELECT org_id FROM user_organization_link WHERE user_id = ? ORDER BY id")
            .bind(&p.id)
            .fetch_all(pool)
            .await?;
    let (roles, igs) = link_ids(pool, &p.id).await?;
    out.insert("organizations".to_owned(), json!(orgs));
    out.insert("roles".to_owned(), json!(roles));
    out.insert("interest_groups".to_owned(), json!(igs));
    Ok(Value::Object(out))
}

/// `GET {user_id}/`.
pub async fn read(State(st): State<UsersState>, user: AuthUser, Path(user_id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::UserManage).await?;
    let pool = &st.core.pool;
    let p = person(pool, &user_id).await?.ok_or_else(|| ApiError::bad(NOT_AVAILABLE))?;
    Ok(envelope::ok(&shown(pool, &p).await?))
}

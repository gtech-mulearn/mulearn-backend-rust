//! `organization/` and its alias `organization/list/`: the caller's college
//! (GET) and a new organisation membership (POST), used by signup and by
//! Settings → Organization.
//!
//! POST keeps Django's rules, as the owner ruled (Q2, W2-USR-21): the
//! membership is verified at once; a college replaces the newest college
//! membership and removes older ones; a college or `is_student` adds a
//! verified Student role. Fixed here:
//! - the caller's row is locked first, so two posts cannot both make a
//!   college membership (W2-USR-13);
//! - posting a non-college organisation the caller already belongs to
//!   rewrites that membership instead of adding another, which listed the
//!   user twice in search (W2-USR-13);
//! - a graduation year over 10 characters is a 400, not a 500 (W2-USR-5).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::form::{Body, CharSpec, Errors, REQUIRED, boolean_field, char_field, primary_key_field};
use platform::permission::role;
use platform::time::now_micros;
use platform::{ApiError, ApiResult, envelope};
use serde_json::{Value, json};
use sqlx::{MySqlConnection, MySqlPool};

use crate::UsersState;
use crate::alumni::is_alumni;
use crate::info::NO_USER;

/// Success message of POST, with or without a membership.
pub const LINKED: &str = "organisation linked successfully";

/// `graduation_year` is `VARCHAR(10)`.
pub const YEAR: CharSpec = CharSpec { max_length: Some(10), allow_null: true, allow_blank: false, trim: true };

/// One membership as Django's `GetUserLinkSerializer` shows it.
#[derive(Debug, sqlx::FromRow)]
pub struct Shown {
    /// Organisation id.
    pub org_id: String,
    /// Organisation title.
    pub org_title: String,
    /// Department id.
    pub dept_id: Option<String>,
    /// Department title.
    pub dept_title: Option<String>,
    /// Alumni flag (`NULL` shows as `null`: DRF skips a field whose value is
    /// `None`).
    pub is_alumni: Option<bool>,
}

impl Shown {
    /// The JSON object.
    pub fn json(&self) -> Value {
        json!({
            "org_id": self.org_id,
            "org_title": self.org_title,
            "dept_id": self.dept_id,
            "dept_title": self.dept_title,
            "is_alumni": self.is_alumni,
        })
    }
}

const SHOWN: &str = "SELECT o.id AS org_id, o.title AS org_title, d.id AS dept_id, d.title AS dept_title, l.is_alumni
   FROM user_organization_link l JOIN organization o ON o.id = l.org_id LEFT JOIN department d ON d.id = l.department_id";

async fn shown(conn: &mut MySqlConnection, link_id: &str) -> sqlx::Result<Shown> {
    let sql = format!("{SHOWN} WHERE l.id = ?");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(link_id).fetch_one(conn).await
}

async fn active(pool: &MySqlPool, user_id: &str) -> sqlx::Result<bool> {
    let n: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM `user` WHERE id = ? AND suspended_at IS NULL AND suspended_by IS NULL")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(n.is_some())
}

/// `GET organization/`: the newest college membership, as a list of at most one.
pub async fn college(State(st): State<UsersState>, user: AuthUser) -> ApiResult<Response> {
    if !active(&st.core.pool, user.id()).await? {
        return Err(ApiError::bad(NO_USER));
    }
    let sql =
        format!("{SHOWN} WHERE l.user_id = ? AND o.org_type = 'College' ORDER BY l.created_at DESC, l.id DESC LIMIT 1");
    let rows: Vec<Shown> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user.id()).fetch_all(&st.core.pool).await?;
    Ok(envelope::ok(&rows.iter().map(Shown::json).collect::<Vec<_>>()))
}

/// A checked POST body.
#[derive(Debug, PartialEq)]
pub struct Request {
    /// The organisation, `None` for null.
    pub organization: Option<String>,
    /// The department.
    pub department: Option<String>,
    /// The graduation year.
    pub graduation_year: Option<String>,
    /// `is_student`.
    pub is_student: bool,
}

/// Checks the body as Django's `UserOrgLinkSerializer` (its field order and
/// messages), reading the two keys `FOR SHARE` on `conn`.
///
/// # Errors
/// A failed query; the field errors are the inner `Err`.
pub async fn check(conn: &mut MySqlConnection, body: &Body) -> sqlx::Result<Result<Request, Errors>> {
    let mut errors = Errors::default();
    let mut department = None;
    if let Some(v) = body.get("department") {
        match primary_key_field(&mut *conn, "department", v, true).await? {
            Ok(id) => department = id,
            Err(e) => errors.add("department", e),
        }
    }
    let mut graduation_year = None;
    if let Some(v) = body.get("graduation_year") {
        match char_field(v, &YEAR) {
            Ok(year) => graduation_year = year,
            Err(e) => errors.add("graduation_year", e),
        }
    }
    let mut organization = None;
    match body.get("organization") {
        None => errors.add("organization", REQUIRED),
        Some(v) => match primary_key_field(&mut *conn, "organization", v, true).await? {
            Ok(id) => organization = id,
            Err(e) => errors.add("organization", e),
        },
    }
    // Checked, then ignored: the flag follows the graduation year.
    if let Some(Err(e)) = body.get("is_alumni").map(|v| boolean_field(v, false)) {
        errors.add("is_alumni", e);
    }
    let mut is_student = false;
    match body.get("is_student").map(|v| boolean_field(v, true)) {
        Some(Ok(flag)) => is_student = flag.unwrap_or(false),
        Some(Err(e)) => errors.add("is_student", e),
        None => {}
    }
    Ok(if errors.is_empty() {
        Ok(Request { organization, department, graduation_year, is_student })
    } else {
        Err(errors)
    })
}

/// Writes the membership of `req` for `user_id` (whose row the caller has
/// locked) and the Student role it brings; answers the membership's id.
///
/// # Errors
/// A failed query.
pub async fn write(
    conn: &mut MySqlConnection,
    user_id: &str,
    org: &str,
    req: &Request,
) -> sqlx::Result<(String, bool)> {
    let now = now_micros();
    let org_type: String =
        sqlx::query_scalar("SELECT org_type FROM organization WHERE id = ?").bind(org).fetch_one(&mut *conn).await?;
    let is_college = org_type == "College";
    let link = if is_college {
        let alumni = is_alumni(req.graduation_year.as_deref());
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT l.id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
              WHERE l.user_id = ? AND o.org_type = 'College' ORDER BY l.created_at DESC, l.id DESC",
        )
        .bind(user_id)
        .fetch_all(&mut *conn)
        .await?;
        if let Some((newest, older)) = ids.split_first() {
            sqlx::query(
                "UPDATE user_organization_link SET org_id = ?, department_id = ?, graduation_year = ?, is_alumni = ?,
                        verified = 1, created_by = ? WHERE id = ?",
            )
            .bind(org)
            .bind(&req.department)
            .bind(&req.graduation_year)
            .bind(alumni)
            .bind(user_id)
            .bind(newest)
            .execute(&mut *conn)
            .await?;
            for id in older {
                sqlx::query("DELETE FROM user_organization_link WHERE id = ?").bind(id).execute(&mut *conn).await?;
            }
            newest.clone()
        } else {
            insert(conn, user_id, org, req.department.as_deref(), req.graduation_year.as_deref(), Some(alumni), now)
                .await?
        }
    } else {
        let held: Option<String> = sqlx::query_scalar(
            "SELECT id FROM user_organization_link WHERE user_id = ? AND org_id = ? ORDER BY id LIMIT 1",
        )
        .bind(user_id)
        .bind(org)
        .fetch_optional(&mut *conn)
        .await?;
        match held {
            Some(id) => {
                sqlx::query(
                    "UPDATE user_organization_link SET department_id = NULL, graduation_year = NULL, is_alumni = NULL,
                            verified = 1 WHERE id = ?",
                )
                .bind(&id)
                .execute(&mut *conn)
                .await?;
                id
            }
            None => insert(conn, user_id, org, None, None, None, now).await?,
        }
    };
    let student = is_college || req.is_student;
    let added = student && add_student_role(conn, user_id, now).await?;
    Ok((link, added))
}

async fn insert(
    conn: &mut MySqlConnection,
    user_id: &str,
    org: &str,
    department: Option<&str>,
    year: Option<&str>,
    alumni: Option<bool>,
    now: chrono::NaiveDateTime,
) -> sqlx::Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_organization_link
           (id, user_id, org_id, department_id, graduation_year, verified, is_alumni, created_by, created_at)
         VALUES (?, ?, ?, ?, ?, 1, ?, ?, ?)",
    )
    .bind(&id)
    .bind(user_id)
    .bind(org)
    .bind(department)
    .bind(year)
    .bind(alumni)
    .bind(user_id)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(id)
}

/// Gives the user a verified Student role link unless they have one, verified
/// or not (Django's check). `true` when a link was added.
///
/// # Errors
/// A failed query.
pub async fn add_student_role(
    conn: &mut MySqlConnection,
    user_id: &str,
    now: chrono::NaiveDateTime,
) -> sqlx::Result<bool> {
    let student: String =
        sqlx::query_scalar("SELECT id FROM role WHERE title = ?").bind(role::STUDENT).fetch_one(&mut *conn).await?;
    let held: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM user_role_link WHERE user_id = ? AND role_id = ? LIMIT 1")
            .bind(user_id)
            .bind(&student)
            .fetch_optional(&mut *conn)
            .await?;
    if held.is_some() {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at) VALUES (?, ?, ?, 1, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user_id)
    .bind(&student)
    .bind(user_id)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(true)
}

/// `POST organization/`.
pub async fn link(
    State(st): State<UsersState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, user.id()).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    let req = check(&mut tx, &body).await?.map_err(Errors::into_response_error)?;
    let Some(org) = req.organization.as_deref() else {
        return Ok(envelope::ok_message(LINKED));
    };
    let (link, role_added) = write(&mut tx, user.id(), org, &req).await?;
    let shown = shown(&mut tx, &link).await?;
    tx.commit().await?;
    if role_added {
        st.core.permissions.invalidate(user.id()).await;
    }
    Ok(envelope::ok_with(&envelope::Message::general(LINKED), &json!({"organization_link": shown.json()})))
}

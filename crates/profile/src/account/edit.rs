//! `PATCH ""`: edits name, email, mobile, gender, birth date, district and
//! communities, with DRF's validation order and messages.
//!
//! Fixes over Django:
//! - `communities` must name Community organizations. Django linked any
//!   organization id, verified, so a user could make themselves a verified
//!   member of any college or company.
//! - email and mobile uniqueness also counts suspended accounts, and an
//!   empty mobile is stored as `NULL` ([`platform::user_fields`]).
//! - an `email` naming another inbox is refused with
//!   `email_change_requires_verification`: only the verified change flow
//!   ([`email_verification::change`]) moves an account to a new address, so
//!   an unproven one never inherits the old one's proof (W2-REG-36).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDate;
use email_verification::errors::Code;
use email_verification::proof;
use platform::auth::AuthUser;
use platform::form::{Body, Errors, date_field, primary_key_field};
use platform::sql::query_as_in;
use platform::user_fields;
use platform::{ApiError, ApiResult, envelope};
use serde_json::Value;
use sqlx::MySqlPool;

use crate::ProfileState;

/// Validated changes; `None` = field not sent, `Some(None)` = set to null.
#[derive(Debug, Default, PartialEq)]
#[expect(clippy::option_option, reason = "PATCH needs three states: absent, null, value")]
pub struct Changes {
    full_name: Option<String>,
    email: Option<String>,
    mobile: Option<Option<String>>,
    communities: Option<Vec<String>>,
    gender: Option<Option<String>>,
    dob: Option<Option<NaiveDate>>,
    district: Option<Option<String>>,
}

async fn communities(pool: &MySqlPool, body: &Body, errors: &mut Errors) -> sqlx::Result<Option<Vec<String>>> {
    let items = match body.list("communities") {
        None => return Ok(None),
        Some(Err(m)) => {
            errors.add("communities", m);
            return Ok(None);
        }
        Some(Ok(items)) => items,
    };
    let mut ids: Vec<String> = Vec::new();
    for item in items {
        let Value::String(id) = item else {
            errors.add("communities", "One or more communities are invalid");
            return Ok(None);
        };
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if !ids.is_empty() {
        let sql = "SELECT COUNT(*) FROM organization WHERE org_type = 'Community' AND id IN ({ids})";
        let (found,): (i64,) = query_as_in(sql, &[], &ids).fetch_one(pool).await?;
        if found != ids.len() as i64 {
            errors.add("communities", "One or more communities are invalid");
            return Ok(None);
        }
    }
    Ok(Some(ids))
}

/// Validates every sent field (unknown fields are ignored).
async fn validate(pool: &MySqlPool, user_id: &str, body: &Body) -> Result<Changes, ApiError> {
    let mut errors = Errors::default();
    let mut c = Changes::default();
    if let Some(v) = body.get("full_name") {
        match user_fields::full_name(v) {
            Ok(name) => c.full_name = name,
            Err(m) => errors.add("full_name", m),
        }
    }
    if let Some(v) = body.get("email") {
        c.email = user_fields::email(pool, user_id, v, &mut errors).await?;
    }
    if let Some(v) = body.get("mobile") {
        c.mobile = user_fields::mobile(pool, user_id, v, &mut errors).await?;
    }
    c.communities = communities(pool, body, &mut errors).await?;
    if let Some(v) = body.get("gender") {
        match user_fields::gender(v) {
            Ok(g) => c.gender = Some(g),
            Err(m) => errors.add("gender", m),
        }
    }
    if let Some(v) = body.get("dob") {
        match date_field(v) {
            Ok(d) => c.dob = Some(d),
            Err(m) => errors.add("dob", m),
        }
    }
    if let Some(v) = body.get("district_id") {
        match primary_key_field(pool, "district", v, true).await? {
            Ok(id) => c.district = Some(id),
            Err(m) => errors.add("district_id", m),
        }
    }
    if errors.is_empty() { Ok(c) } else { Err(errors.into_response_error()) }
}

/// Writes `c` under the user's row lock; `false` when the account is gone.
async fn apply(pool: &MySqlPool, user_id: &str, c: Changes) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    if !platform::db::lock_user(&mut tx, user_id).await?.is_active() {
        return Ok(false);
    }
    if let Some(ids) = &c.communities {
        sqlx::query(
            "DELETE l FROM user_organization_link l JOIN organization o ON o.id = l.org_id
             WHERE l.user_id = ? AND o.org_type = 'Community'",
        )
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
        for org in ids {
            sqlx::query(
                "INSERT INTO user_organization_link (id, user_id, org_id, created_by, created_at, verified, is_alumni)
                 VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), 1, 0)",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(user_id)
            .bind(org)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        }
    }
    let mut update = user_fields::UserUpdate::default();
    if let Some(v) = c.full_name {
        update.set("full_name", Some(v));
    }
    if let Some(v) = c.email {
        update.set("email", Some(v));
    }
    if let Some(v) = c.mobile {
        update.set("mobile", v);
    }
    if let Some(v) = c.gender {
        update.set("gender", v);
    }
    if let Some(v) = c.dob {
        update.set("dob", v.map(|d| d.format("%Y-%m-%d").to_string()));
    }
    if let Some(v) = c.district {
        update.set("district_id", v);
    }
    update.run(&mut tx, user_id).await?;
    tx.commit().await?;
    Ok(true)
}

/// `PATCH ""`: partial update; answers with the edited profile.
pub async fn edit_patch(
    State(st): State<ProfileState>,
    user: AuthUser,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &body)?;
    let pool = &st.core.pool;
    let current: Option<String> =
        sqlx::query_scalar(concat!("SELECT u.email FROM `user` u WHERE u.id = ? AND ", platform::active_user!()))
            .bind(user.id())
            .fetch_optional(pool)
            .await?;
    let Some(current) = current else {
        return Err(ApiError::bad("User Not Exists"));
    };
    if proof::asks_change(&current, body.get("email")) {
        return Err(Code::EmailChangeRequiresVerification.into());
    }
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let changes = validate(pool, user.id(), &body).await?;
    match apply(pool, user.id(), changes).await {
        Ok(true) => {}
        Ok(false) => return Err(ApiError::bad("User Not Exists")),
        Err(e) => return Err(user_fields::clash_response(&e).unwrap_or_else(|| ApiError::from(e))),
    }
    st.core.webhooks.general_update("user-name", "update", &[user.id()]);
    let view = super::edit_view(pool, user.id()).await?.ok_or_else(|| ApiError::bad("User Not Exists"))?;
    Ok(envelope::ok(&view))
}

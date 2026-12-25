//! `register/` POST and PATCH, and `status/` (Django
//! `CompanyRegistrationAPI`, `CompanyStatusAPI`, company_views.py:271-380).
//!
//! - POST registers one pending company per user (the user row is locked, so
//!   two requests at once register one; W4-COM-13) and tells the Admins.
//! - PATCH edits the caller's own registration while it is not verified. A
//!   rejected one goes back to review ([`lifecycle::resubmit`]). A rename
//!   gives a new slug only while the company was never public (pending or
//!   rejected): a deactivated company keeps its slug (owner ruling Q7).
//! - `status/` answers the detail of the caller's own company with
//!   `company_id`.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::Outbox;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::{Body, Errors};
use platform::sql::{Arg, execute};
use platform::time::now_micros;
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::form::{self, Clean, Mode};
use crate::lifecycle::{self, Locked};
use crate::{CompaniesState, rows, slug};

/// A second registration.
pub const EXISTS: &str = "A company request already exists for your account.";
/// POST's success.
pub const SUBMITTED: &str = "Company registration submitted successfully.";
/// PATCH without a registration (body code 404).
pub const NONE_FOUND: &str = "No company registration request found for your account.";
/// PATCH of a verified company.
pub const USE_PROFILE: &str =
    "Your company is already verified. Please use the profile endpoint to update your details.";
/// PATCH of a rejected registration.
pub const RESUBMITTED: &str = "Company registration updated and resubmitted successfully.";
/// PATCH of any other registration.
pub const UPDATED: &str = "Company registration updated successfully.";
/// `status/` without a registration (body code 404).
pub const NO_REQUEST: &str = "No company request found for your account.";

/// `POST register/`.
pub async fn create(
    State(st): State<CompaniesState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    sqlx::query("SELECT id FROM `user` WHERE id = ? FOR UPDATE").bind(user.id()).execute(&mut *tx).await?;
    if lifecycle::lock_owned(&mut tx, user.id()).await?.is_some() {
        return Err(ApiError::bad(EXISTS));
    }
    let clean = form::read(&mut tx, &body, Mode::Register, None).await?.map_err(Errors::into_message_error)?;
    let slug = slug::unique(&mut tx, clean.text("name").unwrap_or_default()).await?;
    let mut out = Outbox::new(&st.core);
    let id = lifecycle::register(&mut tx, &mut out, user.id(), &clean, &slug).await?;
    let row = rows::by_id(&mut tx, &id).await?.ok_or(sqlx::Error::RowNotFound)?;
    out.commit(tx).await?;
    Ok(ok_with(&Message::general(SUBMITTED), &row.written()))
}

/// `PATCH register/`.
pub async fn update(
    State(st): State<CompaniesState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let c = lifecycle::lock_owned(&mut tx, user.id()).await?.ok_or_else(|| ApiError::coded(404, NONE_FOUND))?;
    if c.is("verified") {
        return Err(ApiError::bad(USE_PROFILE));
    }
    let clean = form::read(&mut tx, &body, Mode::Update, Some(&c.id)).await?.map_err(Errors::into_message_error)?;
    let renamed = clean.text("name").filter(|n| *n != c.name);
    let new_slug = match renamed {
        Some(name) if c.is("pending") || c.is("rejected") => Some(slug::unique_except(&mut tx, name, &c.id).await?),
        _ => None,
    };
    save(&mut tx, &c, &clean, user.id(), new_slug.as_deref()).await?;
    let mut out = Outbox::new(&st.core);
    let text = if c.is("rejected") {
        lifecycle::resubmit(&mut tx, &mut out, &c, user.id()).await?;
        RESUBMITTED
    } else {
        UPDATED
    };
    let row = rows::by_id(&mut tx, &c.id).await?.ok_or(sqlx::Error::RowNotFound)?;
    out.commit(tx).await?;
    Ok(ok_with(&Message::general(text), &row.written()))
}

/// Writes the clean fields of `c` (and a new slug), stamping the editor;
/// a rename also renames the company's organisation, as Django.
///
/// # Errors
/// A failed write; a name taken meanwhile is the name refusal.
pub async fn save(
    conn: &mut MySqlConnection,
    c: &Locked,
    clean: &Clean,
    actor: &str,
    new_slug: Option<&str>,
) -> ApiResult<()> {
    let (mut terms, mut args) = clean.assignments();
    let now = now_micros();
    terms.extend(["updated_at = ?".to_owned(), "updated_by = ?".to_owned()]);
    args.extend([Arg::Time(now), Arg::Str(actor.to_owned())]);
    if let Some(s) = new_slug {
        terms.push("slug = ?".to_owned());
        args.push(Arg::Str(s.to_owned()));
    }
    args.push(Arg::Str(c.id.clone()));
    execute(conn, format!("UPDATE company SET {} WHERE id = ?", terms.join(", ")), args)
        .await
        .map_err(lifecycle::taken)?;
    if let (Some(name), Some(org)) = (clean.text("name").filter(|n| *n != c.name), &c.org_id) {
        sqlx::query("UPDATE organization SET title = ?, updated_at = ? WHERE id = ?")
            .bind(name)
            .bind(now)
            .bind(org)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// `GET status/`.
pub async fn status(State(st): State<CompaniesState>, user: AuthUser) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let row = rows::owned(&mut conn, user.id()).await?.ok_or_else(|| ApiError::coded(404, NO_REQUEST))?;
    let mut detail = row.detail();
    if let Value::Object(map) = &mut detail {
        map.insert("company_id".into(), Value::String(row.id.clone()));
    }
    Ok(ok(&detail))
}

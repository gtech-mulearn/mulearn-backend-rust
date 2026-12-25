//! `profile/` GET and PATCH (Django `CompanyProfileAPI`,
//! company_views.py:382-428).
//!
//! - GET: the detail of the company the caller acts for ([`actor`]).
//! - PATCH: the owner edits their verified company. The slug stays on a
//!   rename (owner ruling Q7, W4-COM-18: Django gave a new one and old links
//!   broke); the organisation is renamed as in Django. A change of `name`,
//!   `legal_name`, `registration_number` or `tax_id` writes a
//!   `COMPANY_UPDATE` audit row and tells the Admins
//!   (`COMPANY_DETAILS_CHANGED`), with no new review.

use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::{Body, Errors};
use platform::time::py_isoformat_utc;
use serde_json::{Map, Value, json};

use crate::form::{self, Mode};
use crate::lifecycle::{self, ENTITY};
use crate::rows::Row;
use crate::{CompaniesState, actor, register, rows};

/// GET and PATCH without a company (body code 404).
pub const NOT_FOUND: &str = "Company profile not found or access denied.";
/// PATCH's success.
pub const UPDATED: &str = "Company profile updated successfully.";
/// The fields whose change the Admins hear of (owner ruling Q7).
pub const WATCHED: [&str; 4] = ["name", "legal_name", "registration_number", "tax_id"];

/// `GET profile/`.
pub async fn get(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let wanted = actor::wanted(raw.as_deref());
    let a = actor::require(&mut conn, user.id(), wanted.as_deref(), ApiError::coded(404, NOT_FOUND)).await?;
    let row = rows::by_id(&mut conn, &a.company.id).await?.ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    Ok(ok(&row.detail()))
}

/// `PATCH profile/`.
pub async fn update(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let wanted = actor::wanted(raw.as_deref());
    let a = actor::require(&mut tx, user.id(), wanted.as_deref(), ApiError::coded(404, NOT_FOUND)).await?;
    if !a.owns() {
        return Err(ApiError::coded(404, NOT_FOUND));
    }
    let c = lifecycle::lock(&mut tx, &a.company.id).await?.ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    let before = rows::by_id(&mut tx, &c.id).await?.ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    let clean = form::read(&mut tx, &body, Mode::Update, Some(&c.id)).await?.map_err(Errors::into_message_error)?;
    register::save(&mut tx, &c, &clean, user.id(), None).await?;
    let after = rows::by_id(&mut tx, &c.id).await?.ok_or(sqlx::Error::RowNotFound)?;
    let mut out = Outbox::new(&st.core);
    if let Some((old, new)) = changes(&before, &after) {
        let fields: Vec<&str> = old.keys().map(String::as_str).collect();
        let fields = fields.join(", ");
        let entry = Entry {
            action: Action::CompanyUpdate,
            actor_id: user.id(),
            subject_id: Some(&c.company_user_id),
            ig_id: None,
            entity_name: ENTITY,
            entity_id: &c.id,
            old_data: Some(Value::Object(old)),
            new_data: Some(Value::Object(new)),
            remarks: Some(format!("changed {fields}")),
        };
        audit::record(&mut tx, entry).await?;
        let occurrence = py_isoformat_utc(after.updated_at);
        let context = json!({"company_name": after.name, "fields": fields});
        let d = Dispatch::new(Kind::CompanyDetailsChanged, Audience::Admins, context)
            .about(&c.id)
            .occurrence(&occurrence)
            .by(user.id());
        out.dispatch(&mut tx, &d).await?;
    }
    out.commit(tx).await?;
    Ok(ok_with(&Message::general(UPDATED), &after.written()))
}

/// The watched fields that differ, old and new, in [`WATCHED`] order; none
/// when nothing watched changed.
pub fn changes(before: &Row, after: &Row) -> Option<(Map<String, Value>, Map<String, Value>)> {
    let pairs = [
        (Some(&before.name), Some(&after.name)),
        (before.legal_name.as_ref(), after.legal_name.as_ref()),
        (before.registration_number.as_ref(), after.registration_number.as_ref()),
        (before.tax_id.as_ref(), after.tax_id.as_ref()),
    ];
    let mut old = Map::new();
    let mut new = Map::new();
    for (field, (b, a)) in WATCHED.iter().zip(pairs) {
        if b != a {
            old.insert((*field).to_owned(), json!(b));
            new.insert((*field).to_owned(), json!(a));
        }
    }
    (!old.is_empty()).then_some((old, new))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_watched_changes_count() {
        let before = rows::tests::sample();
        let mut after = before.clone();
        after.description = "other".into();
        assert_eq!(changes(&before, &after), None);
        after.tax_id = Some("T-2".into());
        after.name = "Renamed".into();
        let (old, new) = changes(&before, &after).unwrap();
        assert_eq!(old.keys().collect::<Vec<_>>(), ["name", "tax_id"]);
        assert_eq!(new["tax_id"], json!("T-2"));
        assert_eq!(old["name"], json!(before.name));
    }
}

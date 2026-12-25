//! The company's side: `GET`/`POST collaborations/` and
//! `DELETE collaborations/{id}/` (Django
//! `CompanyCollaborationListCreateAPI`, `CompanyCollaborationWithdrawAPI`).
//!
//! A post is open to every campus and group, or, with `target_type` and
//! `target_org_id`, a direct invite (pending) whose leads are told. A
//! company holds at most [`MAX_ACTIVE`] open or pending posts, counted under
//! a lock on its row (W4-COM-13). The title holds at most 200 characters,
//! the rejection reason 500 (W4-COM-19); a direct invite must name an
//! existing College or group, and an event must belong to the company's
//! organisation (W4-COM-16: Django also passed when neither had one).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::write::{Note, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, CharSpec, Errors, char_field};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use platform::time::now_micros;
use serde_json::{Value, json};

use super::{COLLAB_TYPES, Row, SELECT, TARGET_TYPES, Target, known, leads};
use crate::CompaniesState;
use crate::actor::{self, wanted};
use crate::staff::{MANAGERS, managing};

/// Most open or pending posts a company may hold.
pub const MAX_ACTIVE: i64 = 5;
/// `GET` without a company the caller manages (body code 403).
pub const NO_COMPANY: &str = "Verified company profile not found.";
const TITLE: CharSpec = CharSpec { max_length: Some(200), allow_null: false, allow_blank: false, trim: false };
const DESCRIPTION: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: false };

const LIST: List<'static> = List {
    count_from: "FROM company_collaboration k",
    select: SELECT,
    sort: SortMap(&[("created_at", &["k.created_at"]), ("status", &["k.status"])]),
    tiebreak: "k.id",
    default_order: "k.created_at DESC, k.id ASC",
};

/// `GET collaborations/`.
pub async fn list(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let a = managing(&st.core.pool, user.id(), raw, NO_COMPANY).await?;
    let mut w = Where::default();
    w.and("k.company_id = ?", [Arg::Str(a.company.id.clone())]);
    w.search(&["k.title", "k.description"], PageQuery::parse(raw).search.as_deref());
    let page = LIST.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Row::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// Text of a body value as Django stored it (`None` when missing or null).
fn text(body: &Body, key: &str, spec: &CharSpec) -> Result<Option<String>, ApiError> {
    match body.get(key) {
        None => Ok(None),
        Some(v) => char_field(v, spec).map_err(|m| {
            let mut e = Errors::default();
            e.add(key, m);
            e.into_message_error()
        }),
    }
}

/// A body value Django read with `request.data.get(key) or None`.
fn given<'b>(body: &'b Body, key: &str) -> Option<&'b str> {
    body.get(key).and_then(Value::as_str).filter(|v| !v.is_empty())
}

/// `POST collaborations/`.
pub async fn create(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let a = actor::manager(&mut tx, user.id(), wanted(raw.as_deref()).as_deref(), MANAGERS).await?;
    sqlx::query("SELECT id FROM company WHERE id = ? FOR UPDATE").bind(&a.company.id).execute(&mut *tx).await?;
    let active: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_collaboration WHERE company_id = ? AND status IN ('OPEN', 'PENDING')",
    )
    .bind(&a.company.id)
    .fetch_one(&mut *tx)
    .await?;
    if active >= MAX_ACTIVE {
        return Err(ApiError::coded(
            429,
            format!(
                "You already have {MAX_ACTIVE} open/pending collaboration posts. Resolve those before posting more."
            ),
        ));
    }
    let kind = body.get("collab_type").and_then(Value::as_str).filter(|k| COLLAB_TYPES.contains(k));
    let kind = kind.ok_or_else(|| ApiError::bad("Invalid collab_type."))?;
    if body.truthy("title").is_none() {
        return Err(ApiError::bad("title is required."));
    }
    let title = text(&body, "title", &TITLE)?.unwrap_or_default();
    let target_type = given(&body, "target_type");
    if target_type.is_some_and(|t| !TARGET_TYPES.contains(&t)) {
        return Err(ApiError::bad("Invalid target_type."));
    }
    let target_org = given(&body, "target_org_id");
    let target = Target::of(target_type, target_org);
    if let Some(t) = target
        && !known(&mut tx, t).await?
    {
        return Err(ApiError::bad("Invalid target_org_id."));
    }
    let event = given(&body, "event_id");
    if let Some(event) = event {
        let org: Option<Option<String>> = sqlx::query_scalar("SELECT organiser_org_id FROM events WHERE id = ?")
            .bind(event)
            .fetch_optional(&mut *tx)
            .await?;
        let org = org.flatten();
        if org.is_none() || org != a.company.org_id {
            return Err(ApiError::coded(404, "Event not found for this company."));
        }
    }
    let description = text(&body, "description", &DESCRIPTION)?;
    let status = if target.is_some() { "PENDING" } else { "OPEN" };
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO company_collaboration (id, company_id, collab_type, title, description, target_type, target_org_id,
            event_id, status, created_by, updated_by, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&a.company.id)
    .bind(kind)
    .bind(&title)
    .bind(description)
    .bind(target_type)
    .bind(target_org)
    .bind(event)
    .bind(status)
    .bind(user.id())
    .bind(user.id())
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let mut out = Outbox::new();
    if let Some(t) = target {
        let people = leads(&mut tx, t).await?;
        let people: Vec<&str> = people.iter().map(String::as_str).collect();
        let description = format!("{} has proposed a collaboration: {title}.", a.company.name);
        let note = Note {
            title: "New Collaboration Proposal",
            description: &description,
            button: Some("View"),
            url: Some("/dashboard/collaborations/incoming"),
            created_by: user.id(),
        };
        out.personal(&mut tx, &people, &note).await?;
    }
    out.commit(tx, &st.core.django_cache).await?;
    Ok(ok_with(&Message::general("Collaboration posted successfully."), &json!({"id": id, "status": status})))
}

/// `DELETE collaborations/{id}/`.
pub async fn withdraw(State(st): State<CompaniesState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let found: Option<(String, String)> =
        sqlx::query_as("SELECT company_id, status FROM company_collaboration WHERE id = ? FOR UPDATE")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
    let (company, status) = found.ok_or_else(|| ApiError::coded(404, "Collaboration not found."))?;
    let refusal = "You are not authorized to withdraw this collaboration.";
    actor::manager(&mut tx, user.id(), Some(&company), refusal).await?;
    if !["OPEN", "PENDING"].contains(&status.as_str()) {
        return Err(ApiError::bad("Only an open or pending collaboration can be withdrawn."));
    }
    sqlx::query("UPDATE company_collaboration SET status = 'WITHDRAWN', updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(user.id())
        .bind(now_micros())
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(ok_message("Collaboration withdrawn successfully."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: Value) -> Body {
        match v {
            Value::Object(m) => Body::from_json(m),
            _ => Body::default(),
        }
    }

    #[test]
    fn empty_text_is_not_given() {
        let b = body(json!({"target_type": "", "event_id": "e", "target_org_id": 5}));
        assert_eq!(given(&b, "target_type"), None);
        assert_eq!(given(&b, "event_id"), Some("e"));
        assert_eq!(given(&b, "target_org_id"), None);
    }

    #[test]
    fn titles_and_descriptions_are_checked() {
        let b = body(json!({"title": "x".repeat(201), "description": ["no"]}));
        assert!(text(&b, "title", &TITLE).is_err());
        assert!(text(&b, "description", &DESCRIPTION).is_err());
        assert_eq!(text(&b, "missing", &DESCRIPTION).ok(), Some(None));
        assert_eq!(text(&body(json!({"title": " T "})), "title", &TITLE).ok(), Some(Some(" T ".into())));
    }
}

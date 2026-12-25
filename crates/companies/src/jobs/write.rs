//! `jobs/` POST, `jobs/{job_id}/` PATCH and DELETE (Django `CompanyJobAPI.post`,
//! `CompanyJobDetailAPI.patch` and `.delete`, job_views.py:45-251).
//!
//! The owner's and co-admins' postings start as drafts; a mentor's start
//! waiting for approval and the owner is told. A mentor counts at most 5
//! postings waiting or returned, under a lock on the company row
//! (W4-COM-13). A mentor edits only their own draft, waiting or returned
//! posting and can only submit it (a request for `Active` becomes
//! `Pending Approval`, as Django); other status changes and deleting are the
//! owner's and co-admins' (owner ruling Q1).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::{NaiveDateTime, Timelike};
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, Errors};
use platform::sql::{Arg, execute};
use platform::time::{now_micros, py_isoformat_utc};
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::form::{self, CREATE, Clean, UPDATE};
use super::{ACTIVE, Job, NEEDS_REVISION, NOT_FOUND, PENDING, shown, visible, with_actor};
use crate::CompaniesState;
use crate::actor::{self, MANAGERS_ONLY};

/// POST without a company (body code 403).
pub const NO_COMPANY: &str = "Verified company profile not found or access denied.";
/// Most postings a mentor may have waiting or returned.
pub const MENTOR_CAP: i64 = 5;
/// A rejected posting stays as it is (body code 403).
pub const REJECTED_LOCKED: &str = "A rejected job cannot be edited. Create a new posting instead.";
/// PATCH's success when a mentor's edit goes to the owner.
pub const FOR_APPROVAL: &str = "Job submitted for owner approval (only the company owner can publish directly).";

/// The seconds of now (the job timestamps are `datetime`).
fn now_secs() -> NaiveDateTime {
    let now = now_micros();
    now.with_nanosecond(0).unwrap_or(now)
}

/// The `col = ?` terms of the clean fields.
fn terms(sets: &[(&'static str, Arg)]) -> (Vec<String>, Vec<Arg>) {
    sets.iter()
        .map(|(col, arg)| {
            let term = if *col == "deliverables" && matches!(arg, Arg::Str(_)) {
                "deliverables = CAST(? AS JSON)".to_owned()
            } else {
                format!("{col} = ?")
            };
            (term, arg.clone())
        })
        .unzip()
}

/// The `keys` of a rendered job, in that order.
pub fn project(item: &Value, keys: &[&str]) -> Value {
    let mut out = Map::new();
    for k in keys {
        out.insert((*k).to_owned(), item.get(*k).cloned().unwrap_or(Value::Null));
    }
    Value::Object(out)
}

/// `POST jobs/`.
pub async fn create(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let wanted = actor::wanted(raw.as_deref());
    let a = actor::require(&mut tx, user.id(), wanted.as_deref(), ApiError::coded(403, NO_COMPANY)).await?;
    if a.is_mentor() {
        sqlx::query("SELECT id FROM company WHERE id = ? FOR UPDATE").bind(&a.company.id).execute(&mut *tx).await?;
        let waiting: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_jobs WHERE company_id = ? AND created_by = ? AND is_deleted = 0
                AND status IN ('Pending Approval', 'Needs Revision')",
        )
        .bind(&a.company.id)
        .bind(user.id())
        .fetch_one(&mut *tx)
        .await?;
        if waiting >= MENTOR_CAP {
            return Err(ApiError::coded(
                429,
                format!(
                    "You already have {MENTOR_CAP} pending/needs-revision job postings. Resolve those before submitting more."
                ),
            ));
        }
    }
    let clean = form::read(&mut tx, &body, true).await?.map_err(Errors::into_message_error)?;
    let id = uuid::Uuid::new_v4().to_string();
    let status = if a.manages() { "Draft" } else { PENDING };
    let now = now_secs();
    let (mut t, mut args) = terms(&clean.sets);
    t.extend(
        [
            "id = ?",
            "company_id = ?",
            "status = ?",
            "created_by = ?",
            "updated_by = ?",
            "created_at = ?",
            "updated_at = ?",
        ]
        .map(String::from),
    );
    args.extend([
        Arg::Str(id.clone()),
        Arg::Str(a.company.id.clone()),
        Arg::Str(status.to_owned()),
        Arg::Str(user.id().to_owned()),
        Arg::Str(user.id().to_owned()),
        Arg::Time(now),
        Arg::Time(now),
    ]);
    execute(&mut tx, format!("INSERT INTO company_jobs SET {}", t.join(", ")), args).await?;
    add_rules(&mut tx, &id, clean.rules.as_deref().unwrap_or_default(), now).await?;
    let mut out = Outbox::new(&st.core);
    let text = if a.manages() {
        "Job posted successfully."
    } else {
        let title = clean_title(&clean).unwrap_or_default();
        let d =
            Dispatch::new(Kind::JobPendingApproval, Audience::User(&a.company.owner_id), json!({"job_title": title}))
                .about(&id)
                .occurrence("created")
                .by(user.id());
        out.dispatch(&mut tx, &d).await?;
        "Job submitted for approval successfully."
    };
    out.commit(tx).await?;
    let item = shown(&st.core.pool, &id).await?.unwrap_or(Value::Null);
    Ok(ok_with(&Message::general(text), &project(&item, &CREATE)))
}

fn clean_title(c: &Clean) -> Option<String> {
    c.sets.iter().find_map(|(col, arg)| match (col, arg) {
        (&"title", Arg::MaybeStr(t)) => t.clone(),
        (&"title", Arg::Str(t)) => Some(t.clone()),
        _ => None,
    })
}

async fn add_rules(
    conn: &mut MySqlConnection,
    job: &str,
    rules: &[(String, String)],
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    for (kind, value) in rules {
        sqlx::query(
            "INSERT INTO company_job_rules (id, job_id, rule_type, rule_value, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(job)
        .bind(kind)
        .bind(value)
        .bind(now)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// The status a PATCH writes: Django's swaps, then Q1's limits on mentors.
///
/// ```
/// use companies::jobs::write::next_status;
/// assert_eq!(next_status("Needs Revision", Some("Active"), true), Ok(Some("Pending Approval")));
/// assert_eq!(next_status("Draft", Some("Active"), false), Ok(Some("Pending Approval")));
/// assert_eq!(next_status("Draft", Some("Closed"), true), Ok(Some("Closed")));
/// assert!(next_status("Draft", Some("Closed"), false).is_err());
/// assert_eq!(next_status("Draft", None, false), Ok(None));
/// ```
///
/// # Errors
/// [`MANAGERS_ONLY`] for a mentor's status change other than a submission.
pub fn next_status<'a>(
    current: &str,
    requested: Option<&'a str>,
    manages: bool,
) -> Result<Option<&'a str>, &'static str> {
    let Some(mut s) = requested else { return Ok(None) };
    if current.eq_ignore_ascii_case(NEEDS_REVISION) && (s == ACTIVE || s == PENDING) {
        s = PENDING;
    }
    if s == ACTIVE && !manages {
        s = PENDING;
    }
    if manages || s == PENDING || s.eq_ignore_ascii_case(current) { Ok(Some(s)) } else { Err(MANAGERS_ONLY) }
}

/// What a mentor may edit: their own draft, waiting or returned posting.
pub fn mentor_may_edit(job: &Job, user_id: &str) -> bool {
    job.by(user_id) && ["Draft", PENDING, NEEDS_REVISION].iter().any(|s| job.is(s))
}

/// `PATCH jobs/{job_id}/`.
pub async fn update(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(job_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let (job, a) = with_actor(&mut tx, user.id(), &job_id, true, NOT_FOUND).await?;
    if !visible(&a, &job, user.id()) {
        return Err(ApiError::coded(404, NOT_FOUND));
    }
    if job.is("Rejected") {
        return Err(ApiError::coded(403, REJECTED_LOCKED));
    }
    if !a.manages() && !mentor_may_edit(&job, user.id()) {
        return Err(ApiError::coded(403, MANAGERS_ONLY));
    }
    let clean = form::read(&mut tx, &body, false).await?.map_err(Errors::into_message_error)?;
    let status = next_status(&job.status, clean.status.as_deref(), a.manages()).map_err(|m| ApiError::coded(403, m))?;
    let now = now_secs();
    let (mut t, mut args) = terms(&clean.sets);
    if let Some(s) = status {
        t.push("status = ?".into());
        args.push(Arg::Str(s.to_owned()));
    }
    t.extend(["updated_at = ?".to_owned(), "updated_by = ?".to_owned()]);
    args.extend([Arg::Time(now), Arg::Str(user.id().to_owned()), Arg::Str(job.id.clone())]);
    execute(&mut tx, format!("UPDATE company_jobs SET {} WHERE id = ?", t.join(", ")), args).await?;
    if let Some(rules) = &clean.rules {
        replace_rules(&mut tx, &job.id, rules, now).await?;
    }
    let reapproval = status == Some(PENDING) && !a.manages();
    let mut out = Outbox::new(&st.core);
    if reapproval {
        let title = clean_title(&clean).unwrap_or_else(|| job.title.clone());
        let occurrence = format!("edited:{}", py_isoformat_utc(now_micros()));
        let d =
            Dispatch::new(Kind::JobPendingApproval, Audience::User(&a.company.owner_id), json!({"job_title": title}))
                .about(&job.id)
                .occurrence(&occurrence)
                .by(user.id());
        out.dispatch(&mut tx, &d).await?;
    }
    out.commit(tx).await?;
    let item = shown(&st.core.pool, &job.id).await?.unwrap_or(Value::Null);
    let text = if reapproval { FOR_APPROVAL } else { "Job updated successfully." };
    Ok(ok_with(&Message::general(text), &project(&item, &UPDATE)))
}

/// Rules matched by type: a sent type keeps its row with the new value, a
/// new one is added, a type not sent is deleted (Django's update).
async fn replace_rules(
    conn: &mut MySqlConnection,
    job: &str,
    rules: &[(String, String)],
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    let existing: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, rule_type FROM company_job_rules WHERE job_id = ? ORDER BY created_at, id FOR UPDATE",
    )
    .bind(job)
    .fetch_all(&mut *conn)
    .await?;
    let mut added = Vec::new();
    for (kind, value) in rules {
        match existing.iter().find(|(_, t)| t == kind) {
            Some((id, _)) => {
                sqlx::query("UPDATE company_job_rules SET rule_value = ?, updated_at = ? WHERE id = ?")
                    .bind(value)
                    .bind(now)
                    .bind(id)
                    .execute(&mut *conn)
                    .await?;
            }
            None => added.push((kind.clone(), value.clone())),
        }
    }
    let stale: Vec<&str> =
        existing.iter().filter(|(_, t)| !rules.iter().any(|(k, _)| k == t)).map(|(id, _)| id.as_str()).collect();
    if !stale.is_empty() {
        platform::sql::query_in("DELETE FROM company_job_rules WHERE id IN ({ids})", &[], &stale)
            .execute(&mut *conn)
            .await?;
    }
    add_rules(conn, job, &added, now).await
}

/// `DELETE jobs/{job_id}/`: a soft delete, the owner's and co-admins'.
pub async fn delete(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(job_id): Path<String>,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let (job, a) = with_actor(&mut tx, user.id(), &job_id, true, NOT_FOUND).await?;
    if !visible(&a, &job, user.id()) {
        return Err(ApiError::coded(404, NOT_FOUND));
    }
    a.must_manage(MANAGERS_ONLY)?;
    sqlx::query("UPDATE company_jobs SET is_deleted = 1, updated_at = ?, updated_by = ? WHERE id = ?")
        .bind(now_secs())
        .bind(user.id())
        .bind(&job.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(ok_message("Job deleted successfully."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentors_edit_their_unpublished_postings_only() {
        let job = |status: &str, by: &str| Job {
            id: "j".into(),
            company_id: "c".into(),
            created_by: Some(by.into()),
            status: status.into(),
            title: "T".into(),
        };
        assert!(mentor_may_edit(&job("Needs Revision", "m"), "m"));
        assert!(!mentor_may_edit(&job("Active", "m"), "m"));
        assert!(!mentor_may_edit(&job("Draft", "x"), "m"));
        assert_eq!(next_status("Pending Approval", Some("Pending Approval"), false), Ok(Some(PENDING)));
        assert_eq!(next_status("Active", Some("Closed"), true), Ok(Some("Closed")));
    }

    #[test]
    fn deliverables_are_cast_and_projection_keeps_order() {
        let (t, _) = terms(&[("deliverables", Arg::Str("[]".into())), ("title", Arg::Str("x".into()))]);
        assert_eq!(t, ["deliverables = CAST(? AS JSON)", "title = ?"]);
        let (t, _) = terms(&[("deliverables", Arg::MaybeStr(None))]);
        assert_eq!(t, ["deliverables = ?"]);
        let v = project(&json!({"b": 2, "a": 1}), &["a", "c"]);
        assert_eq!(v.as_object().unwrap().keys().collect::<Vec<_>>(), ["a", "c"]);
    }
}

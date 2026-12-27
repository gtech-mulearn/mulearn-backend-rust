//! `PATCH dashboard/task/{id}/review/`: approve, reject or ask for changes.
//!
//! Django's checks, in its order, then:
//! - `expected_updated_at` is compared to the second; a mismatch is `409`
//!   (W2-TSK-8).
//! - An approval re-checks the task: its interest group must be active and
//!   its hashtag still free (W2-TSK-9: Django approved it as it stood).
//! - One `TASK_REVIEW` history row; the submitter is told, unless they
//!   reviewed it.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use notify::write::Outbox;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::permission::Permission;
use platform::time::{now_micros, py_isoformat_utc, whole_second};
use serde_json::json;
use sqlx::MySqlConnection;

use super::input::{self, Review, Verdict};
use super::{NO_REVIEW, coded, with_code};
use crate::TasksState;
use crate::access::TaskRoles;
use crate::changes::{self, Changes, Val};
use crate::notice::{self, Notice};
use crate::row::{Scope, TaskRow, load};
use crate::rules;
use crate::snapshot::{self, Log};

/// An approval's refusal when the task's interest group is not active.
pub const IG_INACTIVE: &str = "This task's interest group is not active, so the task cannot be approved.";

/// What the verdict writes, in Django's `update_fields` order.
fn changes(review: &Review, reviewer: &str, now: NaiveDateTime) -> Changes {
    let mut out = Changes::default();
    out.put("approval_status", Val::Text(Some(review.verdict.status().into())));
    out.put("active", Val::Bool(review.verdict == Verdict::Approve));
    out.put("rejection_reason", Val::Text(review.reason.clone()));
    out.put("reviewed_by_admin_id", Val::Text(Some(reviewer.into())));
    out.put("reviewed_at", Val::Time(Some(now)));
    for (column, value) in &review.overrides.set {
        out.put(column, value.clone());
    }
    out
}

/// The texts of a verdict: response message, note title, note body, history
/// remarks.
fn texts(review: &Review, title: &str) -> (&'static str, &'static str, String, String) {
    let reason = review.reason.as_deref().unwrap_or_default();
    match review.verdict {
        Verdict::Approve => (
            "Task approved and is now live.",
            "Task Approved",
            format!("Your task \"{title}\" has been approved and is now live."),
            "Task approved and activated".into(),
        ),
        Verdict::Reject => {
            ("Task rejected.", "Task Rejected", format!("Your task \"{title}\" was rejected: {reason}"), reason.into())
        }
        Verdict::RequestChanges => (
            "Changes requested.",
            "Task Changes Requested",
            format!("Changes requested for \"{title}\": {reason}"),
            reason.into(),
        ),
    }
}

/// Who may review `task`, and whether it is still reviewable as sent.
fn admissible(task: &TaskRow, review: &Review, reviewer: &str, may: bool) -> ApiResult<()> {
    if !may {
        return Err(ApiError::Forbidden(NO_REVIEW.into()));
    }
    if task.requested_by.as_deref() == Some(reviewer) || task.created_by == reviewer {
        return Err(ApiError::Forbidden("You cannot review your own submitted task.".into()));
    }
    if task.approval_status != "pending" {
        let text = format!("Only pending tasks can be reviewed. Current status: '{}'.", task.approval_status);
        return Err(coded(text, "INVALID_STATUS_TRANSITION"));
    }
    if review.expected.is_some_and(|t| t != whole_second(task.updated_at)) {
        let text = "Task was modified after it was loaded for review. Please refresh and try again.";
        return Err(ApiError::Conflict(Box::new(with_code(text, "TASK_MODIFIED"))));
    }
    Ok(())
}

/// Whether `task`'s interest group, if it has one, is active.
fn ig_live(task: &TaskRow) -> bool {
    task.ig_id.is_none() || task.ig_status.as_deref() == Some("active")
}

/// W2-TSK-9: an approval needs an active interest group and a free hashtag.
async fn approvable(conn: &mut MySqlConnection, task: &TaskRow) -> ApiResult<()> {
    if !ig_live(task) {
        return Err(ApiError::bad(IG_INACTIVE));
    }
    match rules::hashtag_clash(conn, &task.hashtag, Some(&task.id)).await? {
        Some(text) => Err(ApiError::bad(text)),
        None => Ok(()),
    }
}

/// `PATCH dashboard/task/{id}/review/`.
pub async fn review(
    State(st): State<TasksState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let roles = TaskRoles::load(&st.core.permissions, user.id()).await?;
    let admin = st.core.permissions.everywhere(&user, Permission::TaskReview).await?;
    if !admin && roles.clusters().is_empty() {
        return Err(ApiError::Forbidden(NO_REVIEW.into()));
    }
    let body = Body::parse(&headers, &bytes)?;
    if let Some(err) = body.shape_error() {
        return Err(err);
    }
    let review = input::read(&body, admin)?;
    let mut tx = st.core.pool.begin().await?;
    let task =
        load(&mut tx, &id, Scope::Live, true).await?.ok_or_else(|| coded("Task not found.", "TASK_NOT_FOUND"))?;
    let ig_lead = task.is_ig_lead_task(&mut tx).await?;
    let may = admin || (ig_lead && roles.reviews_cluster(task.ig_category.as_deref()));
    admissible(&task, &review, user.id(), may)?;
    if review.verdict == Verdict::Approve {
        approvable(&mut tx, &task).await?;
    }
    let old = snapshot::of(&mut tx, &task, None).await?;
    let now = now_micros();
    changes::update(&mut tx, &task.id, &changes(&review, user.id(), now), user.id(), now).await?;
    let saved = load(&mut tx, &task.id, Scope::Any, false).await?.ok_or(ApiError::NotFound)?;
    let new = snapshot::of(&mut tx, &saved, None).await?;
    let (message, title, description, remarks) = texts(&review, &saved.title);
    let log = Log {
        action: Action::TaskReview,
        task: &saved,
        actor: user.id(),
        subject: None,
        old: Some(old),
        new: Some(new),
        remarks: &remarks,
    };
    snapshot::record(&mut tx, log).await?;
    let mut outbox = Outbox::new();
    let url = format!("/dashboard/ig/tasks/{}/", saved.id);
    let note = Notice { title, description: &description, url: ig_lead.then_some(url.as_str()) };
    notice::submitter(&mut tx, &mut outbox, &saved, user.id(), &note).await?;
    let (reviewer, author): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT (SELECT full_name FROM user WHERE id = ?), (SELECT full_name FROM user WHERE id = ?)")
            .bind(user.id())
            .bind(&saved.created_by)
            .fetch_one(&mut *tx)
            .await?;
    outbox.commit(tx, &st.core.django_cache).await?;
    Ok(envelope::ok_with(
        &Message::general(message),
        &json!({
            "task_id": saved.id,
            "approval_status": saved.approval_status,
            "active": saved.active,
            "rejection_reason": saved.rejection_reason,
            "reviewed_by": user.id(),
            "reviewed_at": py_isoformat_utc(now),
            "created_by": author,
            "created_at": py_isoformat_utc(saved.created_at),
            "updated_by": reviewer,
            "updated_at": py_isoformat_utc(now),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::Changes;
    use crate::row::sample;
    use platform::dateparse::parse_datetime;

    fn review(verdict: Verdict, reason: Option<&str>) -> Review {
        Review { verdict, overrides: Changes::default(), reason: reason.map(Into::into), expected: None }
    }

    fn status(err: &ApiError) -> String {
        format!("{err:?}")
    }

    #[test]
    fn verdicts_write_their_columns_and_overrides_last() {
        let now = parse_datetime("2026-08-14T10:00:00").unwrap_or_default();
        let mut approve = review(Verdict::Approve, None);
        approve.overrides.put("usage_count", Val::Int(Some(3)));
        let c = changes(&approve, "r1", now);
        let cols: Vec<&str> = c.set.iter().map(|(c, _)| *c).collect();
        assert_eq!(
            cols,
            ["approval_status", "active", "rejection_reason", "reviewed_by_admin_id", "reviewed_at", "usage_count"]
        );
        assert_eq!(c.get("active"), Some(&Val::Bool(true)));
        assert_eq!(c.get("rejection_reason"), Some(&Val::Text(None)));
        let c = changes(&review(Verdict::RequestChanges, Some("fix")), "r1", now);
        assert_eq!(c.get("approval_status"), Some(&Val::Text(Some("changes_requested".into()))));
        assert_eq!(c.get("active"), Some(&Val::Bool(false)));
        assert_eq!(c.get("rejection_reason"), Some(&Val::Text(Some("fix".into()))));
    }

    #[test]
    fn texts_follow_django() {
        let (m, t, d, r) = texts(&review(Verdict::Reject, Some("dup")), "T");
        assert_eq!(
            (m, t, d.as_str(), r.as_str()),
            ("Task rejected.", "Task Rejected", "Your task \"T\" was rejected: dup", "dup")
        );
        let (m, _, d, r) = texts(&review(Verdict::Approve, None), "T");
        assert_eq!(
            (m, d.as_str(), r.as_str()),
            (
                "Task approved and is now live.",
                "Your task \"T\" has been approved and is now live.",
                "Task approved and activated"
            )
        );
        let (_, t, d, _) = texts(&review(Verdict::RequestChanges, Some("why")), "T");
        assert_eq!((t, d.as_str()), ("Task Changes Requested", "Changes requested for \"T\": why"));
    }

    #[test]
    fn only_a_live_interest_group_passes() {
        let mut task = sample();
        assert!(ig_live(&task));
        task.ig_status = Some("requested".into());
        assert!(!ig_live(&task));
        task.ig_id = None;
        assert!(ig_live(&task));
    }

    #[test]
    fn admissible_checks_in_order() {
        let mut task = sample();
        task.approval_status = "pending".into();
        task.created_by = "author".into();
        task.requested_by = Some("lead".into());
        let r = review(Verdict::Approve, None);
        assert!(status(&admissible(&task, &r, "x", false).err().unwrap_or(ApiError::NotFound)).contains(NO_REVIEW));
        assert!(status(&admissible(&task, &r, "lead", true).err().unwrap_or(ApiError::NotFound)).contains("own"));
        assert!(status(&admissible(&task, &r, "author", true).err().unwrap_or(ApiError::NotFound)).contains("own"));
        assert!(admissible(&task, &r, "x", true).is_ok());
        let mut stale = review(Verdict::Approve, None);
        stale.expected = Some(task.updated_at + chrono::Duration::seconds(1));
        assert!(matches!(admissible(&task, &stale, "x", true), Err(ApiError::Conflict(_))));
        stale.expected = Some(task.updated_at);
        assert!(admissible(&task, &stale, "x", true).is_ok());
        task.approval_status = "approved".into();
        assert!(status(&admissible(&task, &r, "x", true).err().unwrap_or(ApiError::NotFound)).contains("'approved'"));
    }
}

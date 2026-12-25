//! `StatusActionBase` (`publish`, `unpublish`), `InteractionsBase` and
//! `AdminProblemStatementInteractionDetailAPI`.

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::paged::List;
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};

use super::manage::shown;
use super::rows::counts_for;
use super::scope::Scope;
use super::{INTERACTION_STATUSES, PUBLISHED, conflict, deadline_passed, lock, not_found};
use crate::ProjectsState;

/// What a status action does to a locked row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// `publish`.
    Publish,
    /// `unpublish`.
    Unpublish,
}

/// Why `change` cannot happen to a statement in `status` with `deadline`.
///
/// ```
/// use projects::statements::{Change, refusal};
/// let now = chrono::Utc::now().naive_utc();
/// assert_eq!(refusal(Change::Publish, "Published", None, now), Some("Problem statement is already published."));
/// assert_eq!(refusal(Change::Publish, "Draft", Some(now), now), Some("Cannot publish a problem statement whose deadline has passed."));
/// assert_eq!(refusal(Change::Unpublish, "Draft", None, now), Some("Only a published problem statement can be unpublished."));
/// assert_eq!(refusal(Change::Unpublish, "Published", Some(now), now), None);
/// ```
pub fn refusal(
    change: Change,
    status: &str,
    deadline: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Option<&'static str> {
    match change {
        Change::Publish if status == PUBLISHED => Some("Problem statement is already published."),
        Change::Publish if deadline_passed(deadline, now) => {
            Some("Cannot publish a problem statement whose deadline has passed.")
        }
        Change::Unpublish if status != PUBLISHED => Some("Only a published problem statement can be unpublished."),
        _ => None,
    }
}

async fn act(st: &ProjectsState, user: &AuthUser, id: &str, admin: bool, change: Change) -> ApiResult<Response> {
    let scope = Scope::of(st, user, admin).await?;
    let mut tx = st.core.pool.begin().await?;
    scope.find(&mut tx, id).await?;
    let held = lock(&mut tx, id, scope.owner()).await?.ok_or_else(not_found)?;
    let now = platform::time::now_micros();
    if let Some(text) = refusal(change, &held.status, held.deadline, now) {
        return Err(conflict(text));
    }
    let (status, sql, message) = match change {
        Change::Publish => (
            PUBLISHED,
            "UPDATE problem_statement SET status = 'Published', published_by = ?, published_at = ?, updated_by = ?,
                    updated_at = ? WHERE id = ?",
            "Problem statement published.",
        ),
        Change::Unpublish => (
            "Unpublished",
            "UPDATE problem_statement SET status = 'Unpublished', updated_by = ?, updated_at = ? WHERE id = ?",
            "Problem statement unpublished.",
        ),
    };
    let q = sqlx::query(sql).bind(user.id());
    let q = if change == Change::Publish { q.bind(now).bind(user.id()) } else { q };
    q.bind(now).bind(&held.id).execute(&mut *tx).await?;
    let entry = Entry {
        action: Action::ProblemStatementPublish,
        actor_id: user.id(),
        subject_id: None,
        ig_id: None,
        entity_name: "problem_statement",
        entity_id: &held.id,
        old_data: Some(json!({"status": held.status})),
        new_data: Some(json!({"status": status})),
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    let mut conn = st.core.pool.acquire().await?;
    let shown = shown(st, &mut conn, &held.id).await?;
    Ok(envelope::ok_with(&Message::general(message), &shown))
}

/// `POST …/{id}/publish/`.
pub async fn publish<const ADMIN: bool>(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    act(&st, &user, &id, ADMIN, Change::Publish).await
}

/// `POST …/{id}/unpublish/`.
pub async fn unpublish<const ADMIN: bool>(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    act(&st, &user, &id, ADMIN, Change::Unpublish).await
}

/// One interaction with its user.
#[derive(Debug, sqlx::FromRow)]
struct Interaction {
    user_id: String,
    muid: Option<String>,
    full_name: Option<String>,
    status: String,
    submission_url: Option<String>,
    submitted_at: Option<NaiveDateTime>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

const INTERACTIONS: &str = "SELECT i.user_id, u.muid, u.full_name, CAST(i.status AS CHAR) AS status, i.submission_url,
    i.submitted_at, i.created_at, i.updated_at FROM problem_statement_interaction i JOIN `user` u ON u.id = i.user_id";

const INTERACTION_SORTS: SortMap = SortMap(&[
    ("created_at", &["i.created_at"]),
    ("status", &["i.status"]),
    ("name", &["u.full_name"]),
    ("submitted_at", &["i.submitted_at"]),
]);

/// `?status=`: Trying or Submitted, whatever its case (W4-PRJ-9).
pub fn interaction_status(raw: Option<&str>) -> Option<&'static str> {
    let value = query_last(raw, "status")?.to_lowercase();
    INTERACTION_STATUSES.into_iter().find(|s| s.to_lowercase() == value)
}

/// `GET …/{id}/interactions/`: `{counts, data: [...], pagination}`.
pub async fn interactions<const ADMIN: bool>(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user, ADMIN).await?;
    let mut conn = st.core.pool.acquire().await?;
    let row = scope.find(&mut conn, &id).await?;
    let raw = raw.as_deref();
    let mut w = Where::default();
    w.and("i.problem_statement_id = ?", [Arg::Str(row.id.clone())]);
    if let Some(s) = interaction_status(raw) {
        w.and("i.status = ?", [Arg::Str(s.to_owned())]);
    }
    let search = PageQuery::parse(raw).search;
    w.search(&["u.full_name", "u.muid"], search.as_deref());
    // Django's count joins `user` only for the search, as its rows always do.
    let count_from = if search.is_some() {
        "FROM problem_statement_interaction i JOIN `user` u ON u.id = i.user_id"
    } else {
        "FROM problem_statement_interaction i"
    };
    let list =
        List { count_from, select: INTERACTIONS, sort: INTERACTION_SORTS, tiebreak: "i.id", default_order: "i.id ASC" };
    let page = list.fetch::<Interaction>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let time = |t: Option<NaiveDateTime>| t.map_or(Value::Null, |t| Value::String(drf_datetime(t)));
    let data: Vec<Value> = page
        .rows
        .iter()
        .map(|i| {
            json!({"user_id": i.user_id, "muid": i.muid, "full_name": i.full_name, "status": i.status,
                   "submission_url": i.submission_url, "submitted_at": time(i.submitted_at),
                   "created_at": time(Some(i.created_at)), "updated_at": time(Some(i.updated_at))})
        })
        .collect();
    let counts = counts_for(&mut conn, &row.id).await?;
    Ok(envelope::ok(&json!({"counts": counts, "data": data, "pagination": page.pagination})))
}

/// `DELETE admin/{id}/interactions/{user_id}/`: "Interaction removed.".
pub async fn remove_interaction(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path((id, user_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user, true).await?;
    let mut conn = st.core.pool.acquire().await?;
    let row = scope.find(&mut conn, &id).await?;
    let gone = sqlx::query("DELETE FROM problem_statement_interaction WHERE problem_statement_id = ? AND user_id = ?")
        .bind(&row.id)
        .bind(&user_id)
        .execute(&mut *conn)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::NotFoundText("Interaction not found.".into()));
    }
    Ok(envelope::ok_message("Interaction removed."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interaction_status_ignores_case_and_other_values() {
        assert_eq!(interaction_status(Some("status=trying")), Some("Trying"));
        assert_eq!(interaction_status(Some("status=SUBMITTED")), Some("Submitted"));
        assert_eq!(interaction_status(Some("status=done")), None);
        assert_eq!(interaction_status(None), None);
    }
}

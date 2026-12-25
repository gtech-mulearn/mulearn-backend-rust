//! `manage-interns/leave/` (Django `manage/leave/leave_views.py`,
//! `ManageInternLeaveSerializer`): Admins and Leads read and review leave
//! requests in their scope.
//!
//! Nobody reviews their own request (F-Q2, W4-INT-2). Approving leave that
//! covers today (IST) puts the person's current row ON_LEAVE, unless they
//! are INACTIVE or the request is working from home (F-Q7, W4-INT-20). The
//! answer spells "approved" and "rejected" (F-Q11, W4-INT-19).

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime};
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok, ok_message};
use platform::form::Body;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::Scope;
use super::tasks::flag;
use crate::model::{APPROVED, INACTIVE, ON_LEAVE, PENDING, REJECTED, WFH, self_review_error};
use crate::{InternsState, member, refs};

const FROM: &str = "FROM intern_leave_request l JOIN `user` u ON u.id = l.user_id";
const SELECT: &str = "SELECT l.id, l.user_id, u.full_name, u.muid, l.team_id, l.leave_type, l.start_date, l.end_date, \
     l.reason, l.status, l.review_note, l.reviewed_by, l.reviewed_at, l.created_at \
     FROM intern_leave_request l JOIN `user` u ON u.id = l.user_id";
const CURRENT_MEMBER: &str = "EXISTS (SELECT 1 FROM user_intern_team_link cm WHERE cm.user_id = l.user_id \
     AND cm.team_id = l.team_id AND cm.is_current = 1)";
/// `REVIEW_NOTE_MAX_LENGTH`.
pub const NOTE_MAX: usize = 300;

#[derive(Debug, Clone, sqlx::FromRow)]
struct Row {
    id: String,
    user_id: String,
    full_name: Option<String>,
    muid: String,
    team_id: Option<String>,
    leave_type: String,
    start_date: NaiveDate,
    end_date: NaiveDate,
    reason: String,
    status: String,
    review_note: Option<String>,
    reviewed_by: Option<String>,
    reviewed_at: Option<NaiveDateTime>,
    created_at: NaiveDateTime,
}

async fn render(pool: &MySqlPool, rows: &[Row]) -> sqlx::Result<Vec<Value>> {
    let team_ids: Vec<&str> = rows.iter().filter_map(|l| l.team_id.as_deref()).collect();
    let user_ids: Vec<&str> = rows.iter().filter_map(|l| l.reviewed_by.as_deref()).collect();
    let (teams, users) = tokio::try_join!(refs::teams(pool, &team_ids), refs::users(pool, &user_ids))?;
    Ok(rows
        .iter()
        .map(|l| {
            json!({
                "id": l.id,
                "user": l.user_id,
                "user_name": l.full_name,
                "user_muid": l.muid,
                "team": refs::team_json(&teams, l.team_id.as_deref()),
                "leave_type": l.leave_type,
                "start_date": l.start_date.to_string(),
                "end_date": l.end_date.to_string(),
                "reason": l.reason,
                "status": l.status,
                "review_note": l.review_note,
                "reviewed_by": refs::user_json(&users, l.reviewed_by.as_deref()),
                "reviewed_at": l.reviewed_at.map(drf_datetime),
                "created_at": drf_datetime(l.created_at),
            })
        })
        .collect())
}

/// `GET leave/`: requests in scope, of current members unless
/// `include_former`; an Admin may pick one `team_id`.
pub async fn list(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let raw = raw.as_deref();
    let mut w = Where::default();
    scope.filter(&mut w, "l.team_id");
    if !flag(raw, "include_former") {
        w.and(CURRENT_MEMBER, []);
    }
    if let Some(team) = query_last(raw, "team_id").filter(|t| !t.is_empty() && scope.admin) {
        w.and("l.team_id = ?", [Arg::Str(team)]);
    }
    w.search(&["u.full_name", "u.muid", "l.leave_type", "l.status"], PageQuery::parse(raw).search.as_deref());
    let list = List {
        count_from: FROM,
        select: SELECT,
        sort: SortMap(&[("created_at", &["l.created_at"]), ("status", &["l.status"])]),
        tiebreak: "l.id",
        default_order: "l.created_at DESC, l.id",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data = render(&st.core.pool, &page.rows).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET leave/{id}/`: one request in scope, former members included.
pub async fn one(State(st): State<InternsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let mut w = Where::default();
    w.and("l.id = ?", [Arg::Str(id)]);
    scope.filter(&mut w, "l.team_id");
    let sql = format!("{SELECT} WHERE {} LIMIT 1", w.sql());
    let row = platform::bind_args!(sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql)), w.args())
        .fetch_optional(&st.core.pool)
        .await?
        .ok_or_else(|| ApiError::bad("Leave request not found."))?;
    let mut data = render(&st.core.pool, std::slice::from_ref(&row)).await?;
    Ok(ok(&data.pop().unwrap_or(Value::Null)))
}

/// The review body: the action and the trimmed note.
///
/// ```
/// use interns::manage::leave::review_form;
/// use serde_json::json;
/// assert_eq!(review_form(Some(&json!("approve")), Some(&json!("  ok "))), Ok(("approve".into(), Some("ok".into()))));
/// assert_eq!(review_form(Some(&json!("reject")), Some(&json!("  "))), Ok(("reject".into(), None)));
/// assert_eq!(review_form(Some(&json!("hold")), None).unwrap_err(), "Invalid action. Must be 'approve' or 'reject'.");
/// assert_eq!(review_form(Some(&json!("approve")), Some(&json!(5))).unwrap_err(), "review_note must be text.");
/// assert_eq!(review_form(Some(&json!("approve")), Some(&json!("x".repeat(301)))).unwrap_err(), "review_note cannot exceed 300 characters.");
/// ```
///
/// # Errors
/// Django's messages.
pub fn review_form(action: Option<&Value>, note: Option<&Value>) -> Result<(String, Option<String>), String> {
    let action = action.and_then(Value::as_str).filter(|a| ["approve", "reject"].contains(a));
    let Some(action) = action else { return Err("Invalid action. Must be 'approve' or 'reject'.".into()) };
    let note = match note {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(platform::py::strip(s).to_owned()).filter(|s| !s.is_empty()),
        Some(_) => return Err("review_note must be text.".into()),
    };
    if note.as_ref().is_some_and(|n| n.chars().count() > NOTE_MAX) {
        return Err(format!("review_note cannot exceed {NOTE_MAX} characters."));
    }
    Ok((action.to_owned(), note))
}

/// Whether approving leave of `kind` from `start` to `end` puts a row in
/// `status` ON_LEAVE today.
///
/// ```
/// use interns::manage::leave::goes_on_leave;
/// let d = |n| chrono::NaiveDate::from_ymd_opt(2026, 1, n).unwrap();
/// assert!(goes_on_leave("SICK", (d(1), d(3)), d(3), "ACTIVE"));
/// assert!(!goes_on_leave("SICK", (d(1), d(3)), d(4), "ACTIVE"));
/// assert!(!goes_on_leave("WFH", (d(1), d(3)), d(2), "ACTIVE"));
/// assert!(!goes_on_leave("SICK", (d(1), d(3)), d(2), "INACTIVE"));
/// assert!(!goes_on_leave("SICK", (d(1), d(3)), d(1), "ON_LEAVE"));
/// ```
pub fn goes_on_leave(kind: &str, (start, end): (NaiveDate, NaiveDate), today: NaiveDate, status: &str) -> bool {
    kind != WFH && start <= today && today <= end && status != ON_LEAVE && status != INACTIVE
}

/// `PATCH leave/{id}/review/`: approve or reject a pending request.
pub async fn review(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    let (action, note) = review_form(body.get("action"), body.get("review_note")).map_err(ApiError::bad)?;
    let mut tx = st.core.pool.begin().await?;
    let mut w = Where::default();
    w.and("l.id = ? AND l.status = ?", [Arg::Str(id), Arg::Str(PENDING.to_owned())]);
    scope.filter(&mut w, "l.team_id");
    let sql = format!(
        "SELECT l.id, l.user_id, l.leave_type, l.start_date, l.end_date FROM intern_leave_request l WHERE {} FOR UPDATE",
        w.sql()
    );
    let found: Option<(String, String, String, NaiveDate, NaiveDate)> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_optional(&mut *tx).await?;
    let Some((id, owner, kind, start, end)) = found else {
        return Err(ApiError::bad("Pending leave request not found."));
    };
    if let Some(text) = self_review_error(&owner, &scope.actor, "leave request") {
        return Err(ApiError::bad(text));
    }
    let now = st.now();
    let status = if action == "approve" { APPROVED } else { REJECTED };
    if action == "approve"
        && let Some(link) = member::current_locked(&mut tx, &owner).await?
        && goes_on_leave(&kind, (start, end), st.ist_today(), &link.intern_status)
    {
        sqlx::query(
            "UPDATE user_intern_team_link SET previous_intern_status = intern_status, intern_status = ?, updated_by = ?, \
             updated_at = ? WHERE id = ?",
        )
        .bind(ON_LEAVE)
        .bind(&scope.actor)
        .bind(now)
        .bind(&link.id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE intern_leave_request SET status = ?, reviewed_by = ?, reviewed_at = ?, review_note = ?, updated_by = ?, \
         updated_at = ? WHERE id = ?",
    )
    .bind(status)
    .bind(&scope.actor)
    .bind(now)
    .bind(&note)
    .bind(&scope.actor)
    .bind(now)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    let entry = Entry {
        action: Action::InternLeaveReview,
        actor_id: &scope.actor,
        subject_id: Some(&owner),
        ig_id: None,
        entity_name: "intern_leave_request",
        entity_id: &id,
        old_data: None,
        new_data: Some(json!({"action": action, "review_note": note})),
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    Ok(ok_message(format!("Leave request {} successfully.", status.to_lowercase())))
}

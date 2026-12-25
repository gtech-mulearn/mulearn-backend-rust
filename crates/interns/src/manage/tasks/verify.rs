//! `POST tasks/{id}/verify/`: verify a task in scope and award its karma
//! (`ManageInternTaskVerifyAPI`). Every check runs on the locked row, so
//! two verifies at once cannot both award.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use notify::dispatch::Outbox;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::Body;
use platform::py;
use serde_json::{Value, json};

use super::{NOT_FOUND, locked};
use crate::InternsState;
use crate::karma::{self, Activity, TASK_VERIFIED, TASK_VERIFIED_HASHTAG};
use crate::manage::Scope;
use crate::model::{self_review_error, verify_error};

/// Python's `int(request.data.get('karma_awarded', 0))`, refused below 0.
///
/// ```
/// use interns::manage::tasks::verify::karma_value;
/// use serde_json::json;
/// assert_eq!(karma_value(None), Ok(0));
/// assert_eq!(karma_value(Some(&json!(" 12 "))), Ok(12));
/// assert_eq!(karma_value(Some(&json!(7.9))), Ok(7));
/// assert_eq!(karma_value(Some(&json!(true))), Ok(1));
/// assert_eq!(karma_value(Some(&json!("5.0"))), Err("karma_awarded must be an integer."));
/// assert_eq!(karma_value(Some(&json!(null))), Err("karma_awarded must be an integer."));
/// assert_eq!(karma_value(Some(&json!(-1))), Err("karma_awarded cannot be negative."));
/// ```
///
/// # Errors
/// Django's two messages.
pub fn karma_value(v: Option<&Value>) -> Result<i64, &'static str> {
    const NOT_INT: &str = "karma_awarded must be an integer.";
    let n: i128 = match v {
        None => 0,
        Some(Value::Bool(b)) => i128::from(*b),
        Some(Value::Number(n)) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => i128::from(i),
            #[allow(clippy::cast_possible_truncation)]
            (None, Some(f)) if f.is_finite() => f.trunc() as i128,
            _ => return Err(NOT_INT),
        },
        Some(Value::String(s)) => py::int(s).ok_or(NOT_INT)?,
        Some(_) => return Err(NOT_INT),
    };
    if n < 0 {
        return Err("karma_awarded cannot be negative.");
    }
    Ok(i64::try_from(n).unwrap_or(i64::MAX))
}

/// `POST tasks/{id}/verify/`.
pub async fn verify(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    let karma = karma_value(body.get("karma_awarded")).map_err(ApiError::bad)?;
    let mut tx = st.core.pool.begin().await?;
    let Some(task) = locked(&mut tx, &scope, &id).await? else { return Err(ApiError::bad(NOT_FOUND)) };
    if let Some(text) = self_review_error(&task.assigned_to, &scope.actor, "task") {
        return Err(ApiError::bad(text));
    }
    if task.is_verified == Some(true) {
        return Err(ApiError::bad("Task is already verified."));
    }
    if let Some(text) = verify_error(&task.status, karma) {
        return Err(ApiError::bad(text));
    }
    let now = st.now();
    sqlx::query(
        "UPDATE intern_task SET is_verified = 1, verified_by_id = ?, karma_awarded = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&scope.actor)
    .bind(karma)
    .bind(now)
    .bind(&task.id)
    .execute(&mut *tx)
    .await?;
    let mut out = Outbox::new(&st.core);
    let activity = Activity {
        user_id: &task.assigned_to,
        karma,
        source: TASK_VERIFIED,
        hashtag: task.hashtag.as_deref().unwrap_or(TASK_VERIFIED_HASHTAG),
        actor: &scope.actor,
        team_id: task.team_id.as_deref(),
        task_id: Some(&task.id),
        at: now,
    };
    karma::award(&mut tx, &mut out, activity, &task.title).await?;
    let entry = Entry {
        action: Action::InternTaskUpdate,
        actor_id: &scope.actor,
        subject_id: Some(&task.assigned_to),
        ig_id: None,
        entity_name: "intern_task",
        entity_id: &task.id,
        old_data: Some(json!({"is_verified": false, "karma_awarded": 0})),
        new_data: Some(json!({"is_verified": true, "karma_awarded": karma, "verified_by": scope.actor})),
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    out.commit(tx).await?;
    Ok(ok_message("Task verified successfully."))
}

//! `POST interns/`, `PATCH` and `DELETE interns/{user_id}/` (Django
//! `ManageInternAPI.post`, `.patch`, `.delete`; `OnboardInternSerializer`,
//! `UpdateInternSerializer`, `DeactivateInternSerializer`). The steps are
//! [`crate::membership`]'s; the membership changes are synced after the
//! commit.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, CharSpec, Errors, boolean_field};

use super::{current_json, has_rows, lead_restriction, list::NOT_FOUND, locked_in_scope};
use crate::InternsState;
use crate::form::{choice, date};
use crate::manage::{Scope, invalid};
use crate::manage::{UserKey, active_user};
use crate::membership::{self, Edit, Tenure};
use crate::model::{INACTIVE, ON_LEAVE, STATUSES};

/// `REASON_MAX_LENGTH`.
pub const REASON_MAX: usize = 300;

/// A required `CharField` with no length limit.
const ID: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };

/// What `OnboardInternSerializer` resolved.
struct Onboard {
    user_id: String,
    team_id: String,
    tenure: Tenure,
}

/// `OnboardInternSerializer`: field errors first, then the person and team.
async fn onboard_form(st: &InternsState, body: &Body) -> ApiResult<Result<Onboard, Errors>> {
    if let Some(e) = body.unknown_fields(&["mu_id", "user_id", "team_id", "join_date", "end_date"]) {
        return Ok(Err(e));
    }
    let mut e = Errors::default();
    let mu_id = body.char("mu_id", &ID, false).unwrap_or_else(|m| {
        e.add("mu_id", m);
        None
    });
    let user_id = body.char("user_id", &ID, false).unwrap_or_else(|m| {
        e.add("user_id", m);
        None
    });
    let team_id = body.char("team_id", &ID, true).unwrap_or_else(|m| {
        e.add("team_id", m);
        None
    });
    let join = date(body, "join_date", true).unwrap_or_else(|m| {
        e.add("join_date", m);
        None
    });
    let end = date(body, "end_date", true).unwrap_or_else(|m| {
        e.add("end_date", m);
        None
    });
    let (Some(team_id), Some(join_date), Some(end_date)) = (team_id, join, end) else { return Ok(Err(e)) };
    if !e.is_empty() {
        return Ok(Err(e));
    }
    let pool = &st.core.pool;
    let user = match (mu_id, user_id) {
        (Some(muid), _) => match active_user(pool, UserKey::Muid, &muid).await? {
            Some(id) => id,
            None => return Ok(Err(one("mu_id", "No user found with this mu_id."))),
        },
        (None, Some(id)) => match active_user(pool, UserKey::Id, &id).await? {
            Some(id) => id,
            None => return Ok(Err(one("user_id", "No user found with this user_id."))),
        },
        (None, None) => return Ok(Err(one("user", "Either user_id or mu_id is required."))),
    };
    let team: Option<String> =
        sqlx::query_scalar("SELECT id FROM intern_teams WHERE id = ?").bind(&team_id).fetch_optional(pool).await?;
    let Some(team_id) = team else { return Ok(Err(one("team_id", "Team not found."))) };
    Ok(Ok(Onboard { user_id: user, team_id, tenure: Tenure { join_date, end_date } }))
}

fn one(field: &str, text: &str) -> Errors {
    let mut e = Errors::default();
    e.add(field, text);
    e
}

/// `POST interns/`: onboards a person into a team (a Lead: their own).
pub async fn create(
    State(st): State<InternsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let form = onboard_form(&st, &body).await?.map_err(invalid)?;
    if !scope.covers(&form.team_id) {
        return Err(ApiError::bad("You can only onboard interns into your own team."));
    }
    let by = scope.by(st.now());
    let mut tx = st.core.pool.begin().await?;
    let (_, changed) = membership::onboard(&mut tx, &by, &form.user_id, &form.team_id, form.tenure, false).await?;
    let row = current_json(&mut tx, &form.user_id, st.ist_today()).await?;
    tx.commit().await?;
    changed.sync(&st.core).await;
    Ok(ok_with(&Message::general("Intern onboarded successfully."), &row))
}

/// `UpdateInternSerializer`.
///
/// # Errors
/// DRF's field errors, then the form's own.
pub fn edit_form(body: &Body) -> Result<Edit, Errors> {
    if let Some(e) = body.unknown_fields(&["status", "is_lead", "end_date", "reason"]) {
        return Err(e);
    }
    let mut e = Errors::default();
    let status = body.get("status").map(|v| choice(v, &STATUSES)).transpose().unwrap_or_else(|m| {
        e.add("status", m);
        None
    });
    let is_lead = body.get("is_lead").map(|v| boolean_field(v, false)).transpose().unwrap_or_else(|m| {
        e.add("is_lead", m);
        None
    });
    let end_date = date(body, "end_date", false).unwrap_or_else(|m| {
        e.add("end_date", m);
        None
    });
    let spec = CharSpec { max_length: Some(REASON_MAX), allow_null: true, allow_blank: true, trim: true };
    let reason = body.char("reason", &spec, false).unwrap_or_else(|m| {
        e.add("reason", m);
        None
    });
    if !e.is_empty() {
        return Err(e);
    }
    let is_lead = is_lead.flatten();
    let reason = reason.filter(|r| !r.is_empty());
    if status.is_none() && is_lead.is_none() && end_date.is_none() {
        return Err(one("detail", "Send is_lead and/or end_date."));
    }
    if status.is_some() && reason.is_none() {
        return Err(one("reason", "A reason is required to change an intern's status."));
    }
    if reason.is_some() && status.is_none() {
        return Err(one("reason", "A reason can only be given with a status change."));
    }
    if status.as_deref() == Some(ON_LEAVE) {
        return Err(one("status", "ON_LEAVE can't be set by hand. Approve a leave request instead."));
    }
    if status.as_deref() == Some(INACTIVE) && is_lead == Some(true) {
        return Err(one("is_lead", "An intern being deactivated can't be made a Lead."));
    }
    Ok(Edit { end_date, status: status.map(|s| (s, reason)), is_lead })
}

/// `PATCH interns/{user_id}/`: the end date, the status (with a reason) and
/// the Lead role (Admins) of a current member.
pub async fn edit(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(user_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    if body.keys().any(|k| k == "team_id" || k == "guild") {
        return Err(ApiError::bad("Use interns/reassign/ to change an intern's team."));
    }
    if body.get("role").is_some() {
        return Err(ApiError::bad("Use is_lead to make or remove a Lead."));
    }
    let change = edit_form(&body).map_err(invalid)?;
    if change.is_lead.is_some() && !scope.admin {
        return Err(ApiError::bad("Only an admin can make or remove a Lead."));
    }
    let by = scope.by(st.now());
    let mut tx = st.core.pool.begin().await?;
    let Some(link) = locked_in_scope(&mut tx, &scope, &user_id).await? else {
        if scope.admin && has_rows(&mut tx, &user_id).await? {
            return Err(ApiError::bad("This intern was deactivated. Onboard them to bring them back."));
        }
        return Err(ApiError::bad(NOT_FOUND));
    };
    if let Some(text) = lead_restriction(&mut tx, &scope, &link).await? {
        return Err(ApiError::bad(text));
    }
    let changed = membership::edit(&mut tx, &by, link, &change, scope.admin).await?;
    let row = current_json(&mut tx, &user_id, st.ist_today()).await?;
    tx.commit().await?;
    changed.sync(&st.core).await;
    Ok(ok_with(&Message::general("Intern details updated successfully."), &row))
}

/// `DeactivateInternSerializer`: the trimmed reason.
///
/// # Errors
/// The form's errors.
pub fn reason_form(body: &Body) -> Result<String, Errors> {
    const NEEDED: &str = "A reason is required to deactivate an intern.";
    if let Some(e) = body.unknown_fields(&["reason"]) {
        return Err(e);
    }
    let spec = CharSpec { max_length: Some(REASON_MAX), allow_null: false, allow_blank: false, trim: true };
    match body.char("reason", &spec, true) {
        Ok(Some(reason)) => Ok(reason),
        Ok(None) => Err(one("reason", NEEDED)),
        Err(m) if m == platform::form::REQUIRED || m == platform::form::BLANK => Err(one("reason", NEEDED)),
        Err(m) => Err(one("reason", &m)),
    }
}

/// `DELETE interns/{user_id}/` with `{"reason": ...}`: ends the person's
/// membership and takes both intern roles.
pub async fn delete(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(user_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let reason = reason_form(&body).map_err(invalid)?;
    let by = scope.by(st.now());
    let mut tx = st.core.pool.begin().await?;
    let Some(link) = locked_in_scope(&mut tx, &scope, &user_id).await? else {
        return Err(ApiError::bad(NOT_FOUND));
    };
    if let Some(text) = lead_restriction(&mut tx, &scope, &link).await? {
        return Err(ApiError::bad(text));
    }
    let changed = membership::deactivate(&mut tx, &by, &user_id, &reason).await?;
    tx.commit().await?;
    changed.sync(&st.core).await;
    Ok(ok_message("Intern deactivated successfully."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn body(v: &Value) -> Body {
        Body::from_json(v.as_object().unwrap().clone())
    }

    fn err(r: Result<Edit, Errors>) -> Value {
        Value::Object(r.unwrap_err().0)
    }

    #[test]
    fn edits_need_a_change_and_a_reason_with_a_status() {
        assert_eq!(err(edit_form(&body(&json!({})))), json!({"detail": ["Send is_lead and/or end_date."]}));
        assert_eq!(err(edit_form(&body(&json!({"x": 1, "is_lead": "bad"})))), json!({"x": ["Unknown field."]}));
        assert_eq!(
            err(edit_form(&body(&json!({"status": "AT_RISK", "reason": "  "})))),
            json!({"reason": ["A reason is required to change an intern's status."]})
        );
        assert_eq!(
            err(edit_form(&body(&json!({"is_lead": true, "reason": "x"})))),
            json!({"reason": ["A reason can only be given with a status change."]})
        );
        assert_eq!(
            err(edit_form(&body(&json!({"status": "ON_LEAVE", "reason": "x"})))),
            json!({"status": ["ON_LEAVE can't be set by hand. Approve a leave request instead."]})
        );
        assert_eq!(
            err(edit_form(&body(&json!({"status": "INACTIVE", "reason": "x", "is_lead": true})))),
            json!({"is_lead": ["An intern being deactivated can't be made a Lead."]})
        );
        assert_eq!(
            err(edit_form(&body(&json!({"status": "GONE"})))),
            json!({"status": ["\"GONE\" is not a valid choice."]})
        );
        let ok = edit_form(&body(&json!({"status": "AT_RISK", "reason": " late ", "end_date": "2026-05-01"}))).unwrap();
        assert_eq!(ok.status, Some(("AT_RISK".into(), Some("late".into()))));
        assert_eq!(ok.end_date.unwrap().to_string(), "2026-05-01");
        assert_eq!(edit_form(&body(&json!({"is_lead": "false"}))).unwrap().is_lead, Some(false));
    }

    #[test]
    fn deactivation_needs_a_reason() {
        let needed = json!({"reason": ["A reason is required to deactivate an intern."]});
        assert_eq!(Value::Object(reason_form(&body(&json!({}))).unwrap_err().0), needed);
        assert_eq!(Value::Object(reason_form(&body(&json!({"reason": " "}))).unwrap_err().0), needed);
        let long = Value::Object(reason_form(&body(&json!({"reason": "x".repeat(301)}))).unwrap_err().0);
        assert_eq!(long, json!({"reason": ["Ensure this field has no more than 300 characters."]}));
        assert_eq!(reason_form(&body(&json!({"reason": " done "}))).unwrap(), "done");
        let unknown = Value::Object(reason_form(&body(&json!({"reason": "x", "y": 1}))).unwrap_err().0);
        assert_eq!(unknown, json!({"y": ["Unknown field."]}));
    }
}

//! `POST interns/reassign/` (Django `ManageInternReassignAPI`,
//! `ReassignInternsSerializer`), Admins only: up to 200 interns move to
//! one team in one transaction.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::{Body, CharSpec, Errors, REQUIRED, char_field, list_items};
use serde_json::{Value, json};

use crate::form::date;
use crate::manage::{Scope, invalid};
use crate::membership::{self, Reassigned};
use crate::{InternsState, refs};

/// `MAX_REASSIGN`.
pub const MAX_USERS: usize = 200;

/// The form: distinct ids in the order sent, the team and the end date.
struct Form {
    user_ids: Vec<String>,
    team_id: String,
    end_date: chrono::NaiveDate,
}

/// `ReassignInternsSerializer`'s field rules.
fn fields(body: &Body) -> Result<(Vec<String>, String, chrono::NaiveDate), Errors> {
    if let Some(e) = body.unknown_fields(&["user_ids", "team_id", "end_date"]) {
        return Err(e);
    }
    let mut e = Errors::default();
    let id = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };
    let users = match body.list("user_ids") {
        None => {
            e.add("user_ids", REQUIRED);
            None
        }
        Some(Err(m)) => {
            e.add("user_ids", m);
            None
        }
        Some(Ok(items)) if items.is_empty() => {
            e.add("user_ids", "This list may not be empty.");
            None
        }
        Some(Ok(items)) if items.len() > MAX_USERS => {
            e.add("user_ids", format!("Ensure this field has no more than {MAX_USERS} elements."));
            None
        }
        Some(Ok(items)) => match list_items(&items, |v| char_field(v, &id).map(Option::unwrap_or_default)) {
            Ok(ids) => Some(ids),
            Err(nested) => {
                e.set("user_ids", nested);
                None
            }
        },
    };
    let team = body.char("team_id", &id, true).unwrap_or_else(|m| {
        e.add("team_id", m);
        None
    });
    let end = date(body, "end_date", true).unwrap_or_else(|m| {
        e.add("end_date", m);
        None
    });
    match (users, team, end) {
        (Some(u), Some(t), Some(d)) if e.is_empty() => Ok((u, t, d)),
        _ => Err(e),
    }
}

/// The form, its team checked (`validate`).
async fn form(st: &InternsState, body: &Body) -> ApiResult<Result<Form, Errors>> {
    let (mut user_ids, team_id, end_date) = match fields(body) {
        Ok(f) => f,
        Err(e) => return Ok(Err(e)),
    };
    let team: Option<(String, String, bool)> =
        sqlx::query_as("SELECT name, code, is_active FROM intern_teams WHERE id = ?")
            .bind(&team_id)
            .fetch_optional(&st.core.pool)
            .await?;
    let mut e = Errors::default();
    match team {
        None => e.add("team_id", "Team not found."),
        Some((name, code, false)) => e.add("team_id", format!("{name} ({code}) is inactive. Activate it first.")),
        Some(_) => {}
    }
    if !e.is_empty() {
        return Ok(Err(e));
    }
    let mut seen = std::collections::HashSet::new();
    user_ids.retain(|id| seen.insert(id.clone()));
    Ok(Ok(Form { user_ids, team_id, end_date }))
}

/// The answer's message.
///
/// ```
/// use interns::manage::interns::reassign::message;
/// assert_eq!(message(1, "Web"), "1 intern reassigned to Web.");
/// assert_eq!(message(3, "Web"), "3 interns reassigned to Web.");
/// assert_eq!(message(0, "Web"), "No interns reassigned; all are already in Web.");
/// ```
pub fn message(moved: usize, team: &str) -> String {
    match moved {
        0 => format!("No interns reassigned; all are already in {team}."),
        1 => format!("1 intern reassigned to {team}."),
        n => format!("{n} interns reassigned to {team}."),
    }
}

/// `POST interns/reassign/` with `{user_ids, team_id, end_date}`.
pub async fn reassign(
    State(st): State<InternsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::admin(&st, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let form = form(&st, &body).await?.map_err(invalid)?;
    let by = scope.by(st.now());
    let mut tx = st.core.pool.begin().await?;
    let done = match membership::reassign(&mut tx, &by, &form.user_ids, &form.team_id, form.end_date).await? {
        Reassigned::NotCurrent(ids) => {
            return Err(ApiError::BadRequest {
                message: Box::new(Message::general(
                    "Some users aren't current interns (unknown, or deactivated), so they can't be reassigned. \
                     Onboard deactivated interns into the team instead.",
                )),
                response: Box::new(json!({"not_current_user_ids": ids})),
            });
        }
        Reassigned::Done(done) => done,
    };
    tx.commit().await?;
    st.core.permissions.invalidate_many(&done.moved.iter().map(|l| l.user_id.as_str()).collect::<Vec<_>>()).await;
    let people: Vec<&str> =
        done.already.iter().map(String::as_str).chain(done.moved.iter().map(|l| l.user_id.as_str())).collect();
    let teams: Vec<&str> =
        done.moved.iter().map(|l| l.team_id.as_str()).chain(std::iter::once(form.team_id.as_str())).collect();
    let (people, teams) = (refs::unique(&people), refs::unique(&teams));
    let (users, teams) = tokio::try_join!(refs::users(&st.core.pool, &people), refs::teams(&st.core.pool, &teams))?;
    let muid = |id: &str| users.get(id).map_or(Value::Null, |u| json!(u.muid));
    let leads: Vec<Value> = (done.moved.iter())
        .filter(|l| done.leads.contains(&l.user_id))
        .map(|l| {
            let u = users.get(&l.user_id);
            json!({
                "full_name": u.and_then(|u| u.full_name.clone()),
                "muid": u.map(|u| u.muid.clone()),
                "from_team": teams.get(&l.team_id).map(|t| t.name.clone()),
            })
        })
        .collect();
    let name = teams.get(&form.team_id).map_or("", |t| t.name.as_str());
    let response = json!({
        "moved_count": done.moved.len(),
        "already_in_team": done.already.iter().map(|id| muid(id)).collect::<Vec<_>>(),
        "leads_moved": leads,
    });
    Ok(ok_with(&Message::general(message(done.moved.len(), name)), &response))
}

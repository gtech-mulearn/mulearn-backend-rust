//! `PATCH dashboard/college/change-college/` (`college_view.py::CollegeChangeAPI`):
//! the caller moves their college membership, or adds one, and may change
//! their department.
//!
//! [ADR 0028](../../../docs/adr/0028-college-change-waits-for-campus-approval.md)
//! (W1-B28):
//! - a moved or new membership is unverified until the new campus approves
//!   it; changing only the department keeps the verified state;
//! - a holder of a campus role ([`platform::permission::RoleSet::campus_role`])
//!   cannot move, nor lose a verified membership;
//! - the answer keeps Django's fields and adds `verified`.
//!
//! The user row is locked for the whole change, so two changes at once leave
//! one membership. Extra college memberships are removed, as Django does; the
//! one kept is the one already at the requested college, if any ([`Plan`]).
//! Unexpected faults are the 500 envelope (W1-B22: Django's bare `except`
//! answered 400 "Error processing college request.").

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::bind_args;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors};
use platform::sql::{Arg, marks};
use serde::Serialize;
use sqlx::{MySql, MySqlPool, Transaction};

use crate::CatalogState;

/// The answer to a campus role holder.
pub const CAMPUS_ROLE_MESSAGE: &str = "Your campus role belongs to your current college. Ask an Admin to change it.";

/// One looked-up field of `CollegeChangeSerializer`: read with DRF's rules,
/// then found by id, or the field's error recorded.
struct Lookup {
    key: &'static str,
    spec: CharSpec,
    required: bool,
    sql: &'static str,
    invalid: &'static str,
}

const COLLEGE: Lookup = Lookup {
    key: "org_id",
    spec: CharSpec::text(36),
    required: true,
    sql: "SELECT id, title FROM organization WHERE id = ? AND org_type = 'College' LIMIT 1",
    invalid: "Invalid organization ID provided",
};

const DEPARTMENT: Lookup = Lookup {
    key: "department_id",
    spec: CharSpec { allow_null: true, allow_blank: false, ..CharSpec::text(36) },
    required: false,
    sql: "SELECT id, title FROM department WHERE id = ? LIMIT 1",
    invalid: "Invalid department ID provided",
};

impl Lookup {
    async fn read(&self, pool: &MySqlPool, body: &Body, errors: &mut Errors) -> ApiResult<Option<Named>> {
        let id = match body.char(self.key, &self.spec, self.required) {
            Ok(Some(id)) => id,
            Ok(None) => return Ok(None),
            Err(message) => {
                errors.add(self.key, message);
                return Ok(None);
            }
        };
        let found = sqlx::query_as::<_, Named>(self.sql).bind(&id).fetch_optional(pool).await?;
        if found.is_none() {
            errors.add(self.key, self.invalid);
        }
        Ok(found)
    }
}

/// A row named by its id, with its title.
#[derive(Debug, Clone, sqlx::FromRow)]
struct Named {
    id: String,
    title: String,
}

/// A validated request: the college and, when given, the department.
struct Change {
    college: Named,
    department: Option<Named>,
}

/// One of the caller's college memberships.
#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Membership {
    id: String,
    org_id: String,
    verified: bool,
    department_id: Option<String>,
    department_title: Option<String>,
    graduation_year: Option<String>,
    is_alumni: Option<bool>,
}

impl Membership {
    fn department(&self) -> Option<Named> {
        Some(Named { id: self.department_id.clone()?, title: self.department_title.clone()? })
    }
}

/// `CollegeChangeSerializer.is_valid()`: field rules, then the lookups, with
/// DRF's messages, keyed by field in declared order.
async fn validate(pool: &MySqlPool, body: &Body) -> ApiResult<Change> {
    if let Some(errors) = body.shape_errors() {
        return Err(errors.into_message_error());
    }
    let mut errors = Errors::default();
    let college = COLLEGE.read(pool, body, &mut errors).await?;
    let department = DEPARTMENT.read(pool, body, &mut errors).await?;
    match college {
        Some(college) if errors.is_empty() => Ok(Change { college, department }),
        _ => Err(errors.into_message_error()),
    }
}

/// How the membership changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Updated,
    Created,
}

/// The change made, for the answer.
struct Outcome {
    action: Action,
    verified: bool,
    department: Option<Named>,
}

/// What a request does to the caller's memberships (newest first). Every
/// membership but the kept one is removed.
#[derive(Debug, PartialEq)]
enum Plan<'a> {
    /// A membership already at the college stays, verified state and all: a
    /// verified one if there is one, else the newest.
    Keep(&'a Membership),
    /// A new unverified membership. On a move it carries the graduation year
    /// and alumni flag of the newest membership, as Django's moved row did;
    /// it is a new row, so an approval of the old one cannot land on it.
    Add(Option<&'a Membership>),
}

/// The plan for moving to `college`. A campus role holder may only keep a
/// membership they have, and never lose a verified one elsewhere: the role
/// belongs to that college (ADR 0028).
fn plan<'a>(memberships: &'a [Membership], college: &str, campus_role: bool) -> ApiResult<Plan<'a>> {
    let mut at_college = memberships.iter().filter(|m| m.org_id == college);
    let kept = at_college.clone().find(|m| m.verified).or_else(|| at_college.next());
    if campus_role && (kept.is_none() || memberships.iter().any(|m| m.verified && m.org_id != college)) {
        return Err(ApiError::bad(CAMPUS_ROLE_MESSAGE));
    }
    Ok(kept.map_or_else(|| Plan::Add(memberships.first()), Plan::Keep))
}

/// The caller's college memberships, newest first. Only the link rows are
/// locked: the college and department rows are shared with other users.
async fn memberships(tx: &mut Transaction<'_, MySql>, user_id: &str) -> sqlx::Result<Vec<Membership>> {
    sqlx::query_as(
        "SELECT l.id, l.org_id, l.verified, l.department_id, d.title AS department_title,
                l.graduation_year, l.is_alumni
         FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         LEFT JOIN department d ON d.id = l.department_id
         WHERE l.user_id = ? AND o.org_type = 'College'
         ORDER BY l.created_at DESC, l.id DESC FOR UPDATE OF l",
    )
    .bind(user_id)
    .fetch_all(&mut **tx)
    .await
}

/// Applies [`plan`]. Runs inside `tx`, after the user row is locked.
async fn apply(
    tx: &mut Transaction<'_, MySql>,
    user_id: &str,
    change: &Change,
    campus_role: bool,
) -> ApiResult<Outcome> {
    let memberships = memberships(tx, user_id).await?;
    let plan = plan(&memberships, &change.college.id, campus_role)?;
    let kept = match plan {
        Plan::Keep(m) => Some(m.id.as_str()),
        Plan::Add(_) => None,
    };
    let gone: Vec<Arg> =
        memberships.iter().filter(|m| Some(m.id.as_str()) != kept).map(|m| Arg::Str(m.id.clone())).collect();
    if !gone.is_empty() {
        let sql = format!("DELETE FROM user_organization_link WHERE id IN ({})", marks(gone.len()));
        bind_args!(sqlx::query(sqlx::AssertSqlSafe(sql)), &gone).execute(&mut **tx).await?;
    }
    let given = change.department.as_ref().map(|d| d.id.as_str());
    match plan {
        Plan::Keep(m) => {
            sqlx::query("UPDATE user_organization_link SET department_id = COALESCE(?, department_id) WHERE id = ?")
                .bind(given)
                .bind(&m.id)
                .execute(&mut **tx)
                .await?;
            let department = change.department.clone().or_else(|| m.department());
            Ok(Outcome { action: Action::Updated, verified: m.verified, department })
        }
        Plan::Add(from) => {
            sqlx::query(
                "INSERT INTO user_organization_link
                 (id, user_id, org_id, department_id, graduation_year, verified, is_alumni, created_by, created_at)
                 VALUES (?, ?, ?, ?, ?, 0, ?, ?, UTC_TIMESTAMP())",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(user_id)
            .bind(&change.college.id)
            .bind(given.or_else(|| from.and_then(|m| m.department_id.as_deref())))
            .bind(from.and_then(|m| m.graduation_year.as_deref()))
            .bind(from.map_or(Some(false), |m| m.is_alumni))
            .bind(user_id)
            .execute(&mut **tx)
            .await?;
            let action = if from.is_some() { Action::Updated } else { Action::Created };
            let department = change.department.clone().or_else(|| from.and_then(Membership::department));
            Ok(Outcome { action, verified: false, department })
        }
    }
}

/// Django's message, then a note while the campus has not approved it.
fn message(college: &str, outcome: &Outcome, department_given: bool) -> String {
    let dept = outcome.department.as_ref().map(|d| d.title.as_str());
    let text = match (outcome.action, department_given, dept) {
        (Action::Updated, true, Some(d)) => {
            format!("College updated successfully to {college}. Department updated to {d}")
        }
        (Action::Updated, true, None) => format!("College updated successfully to {college}. Department removed"),
        (Action::Updated, false, Some(d)) => {
            format!("College updated successfully to {college}. Department remains {d}")
        }
        (Action::Updated, false, None) => format!("College updated successfully to {college}"),
        (Action::Created, _, Some(d)) => format!("College linked successfully to {college}. Department set to {d}"),
        (Action::Created, _, None) => format!("College linked successfully to {college}"),
    };
    if outcome.verified { text } else { format!("{text}. It waits for the campus to approve it.") }
}

/// The answer's `response`.
#[derive(Serialize)]
struct Answer<'a> {
    org_id: &'a str,
    org_title: &'a str,
    department_id: Option<&'a str>,
    department_title: Option<&'a str>,
    action: Action,
    verified: bool,
}

/// `PATCH dashboard/college/change-college/`.
pub async fn change(
    State(st): State<CatalogState>,
    user: AuthUser,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let body = Body::parse(&headers, &body)?;
    let change = validate(pool, &body).await?;
    let roles = st.core.permissions.roles(user.id()).await?;

    let mut tx = pool.begin().await?;
    if !platform::db::lock_user(&mut tx, user.id()).await? {
        return Err(ApiError::bad("User not found"));
    }
    let outcome = apply(&mut tx, user.id(), &change, roles.campus_role().is_some()).await?;
    tx.commit().await?;

    let department = outcome.department.as_ref();
    let answer = Answer {
        org_id: &change.college.id,
        org_title: &change.college.title,
        department_id: department.map(|d| d.id.as_str()),
        department_title: department.map(|d| d.title.as_str()),
        action: outcome.action,
        verified: outcome.verified,
    };
    let text = message(&change.college.title, &outcome, change.department.is_some());
    Ok(envelope::ok_with(&Message::general(text), &answer))
}

#[cfg(test)]
mod tests {
    use super::{Action, Membership, Named, Outcome, Plan, message, plan};

    fn link(id: &str, org: &str, verified: bool) -> Membership {
        Membership {
            id: id.into(),
            org_id: org.into(),
            verified,
            department_id: None,
            department_title: None,
            graduation_year: None,
            is_alumni: None,
        }
    }

    #[test]
    fn the_membership_at_the_requested_college_is_kept() {
        let links = [link("new", "B", false), link("old", "A", true)];
        assert_eq!(plan(&links, "A", false).unwrap(), Plan::Keep(&links[1]), "cancelling a transfer keeps A verified");
        assert_eq!(plan(&links, "B", false).unwrap(), Plan::Keep(&links[0]));
        assert_eq!(plan(&links, "C", false).unwrap(), Plan::Add(Some(&links[0])), "a move carries the newest");
        assert_eq!(plan(&[], "C", false).unwrap(), Plan::Add(None));
        let twice = [link("new", "A", false), link("old", "A", true)];
        assert_eq!(plan(&twice, "A", false).unwrap(), Plan::Keep(&twice[1]), "verified before newest");
    }

    #[test]
    fn a_campus_role_never_loses_its_verified_college() {
        let links = [link("new", "B", false), link("old", "A", true)];
        assert!(plan(&links, "A", true).is_ok(), "cancelling a transfer");
        assert!(plan(&links, "B", true).is_err(), "would drop the verified A");
        assert!(plan(&links, "C", true).is_err());
        assert!(plan(&[], "C", true).is_err());
        let pending = [link("p", "B", false)];
        assert!(plan(&pending, "B", true).is_ok(), "a department change only");
        assert!(plan(&pending, "C", true).is_err());
    }

    fn outcome(action: Action, verified: bool, department: Option<&str>) -> Outcome {
        Outcome { action, verified, department: department.map(|t| Named { id: "d".into(), title: t.into() }) }
    }

    #[test]
    fn messages_follow_django_and_say_when_approval_waits() {
        let m = |o: &Outcome, given| message("CET", o, given);
        assert_eq!(
            m(&outcome(Action::Updated, true, Some("CSE")), true),
            "College updated successfully to CET. Department updated to CSE"
        );
        assert_eq!(
            m(&outcome(Action::Updated, true, Some("CSE")), false),
            "College updated successfully to CET. Department remains CSE"
        );
        assert_eq!(m(&outcome(Action::Updated, true, None), false), "College updated successfully to CET");
        assert_eq!(
            m(&outcome(Action::Updated, false, None), false),
            "College updated successfully to CET. It waits for the campus to approve it."
        );
        assert_eq!(
            m(&outcome(Action::Created, false, Some("ME")), true),
            "College linked successfully to CET. Department set to ME. It waits for the campus to approve it."
        );
        assert_eq!(
            m(&outcome(Action::Created, false, None), false),
            "College linked successfully to CET. It waits for the campus to approve it."
        );
    }
}

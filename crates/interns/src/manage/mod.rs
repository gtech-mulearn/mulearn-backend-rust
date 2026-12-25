//! `manage-interns/` (Django `api/dashboard/intern/manage/`): Admins and
//! Intern Leads manage interns, teams, tasks, leave and reviews.
//!
//! Every route takes `intern.manage` (Admins or Intern Lead) unless it says
//! Admins only. The caller's [`Scope`] is computed once per request
//! (W4-INT-25): an Admin sees every team, a Lead only the team they lead now
//! (and nothing when they lead none). Nine method and path pairs Django
//! routed always answered 400 (W4-INT-12) or 500 (W4-INT-11); they answer
//! the platform's 405.

pub mod csv;
pub mod interns;
pub mod leave;
pub mod missing;
pub mod reviews;
pub mod tasks;
pub mod teams;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, patch, post};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message};
use platform::form::Errors;
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use serde_json::Value;

use crate::membership::{ActorRole, By};
use crate::{InternsState, access, member};

/// Who the caller manages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// The caller's user id.
    pub actor: String,
    /// An Admin: every team.
    pub admin: bool,
    /// The team a Lead leads now (`caller_team_id`); `None` for Admins.
    pub team: Option<String>,
}

impl Scope {
    /// The scope of a caller with `intern.manage`.
    ///
    /// # Errors
    /// Django's 403, or a failed query.
    pub async fn of(st: &InternsState, user: &AuthUser) -> ApiResult<Self> {
        access::manage(st, user).await?;
        let admin = access::is_admin(st, user).await?;
        let team = if admin {
            None
        } else {
            let mut conn = st.core.pool.acquire().await?;
            member::lead_team(&mut conn, user.id(), st.ist_today()).await?
        };
        Ok(Self { actor: user.id().to_owned(), admin, team })
    }

    /// The scope of an Admin (`@role_required([ADMIN])`).
    ///
    /// # Errors
    /// Django's 403, or a failed role read.
    pub async fn admin(st: &InternsState, user: &AuthUser) -> ApiResult<Self> {
        st.core.permissions.require(user, Permission::InternAdmin).await?;
        Ok(Self { actor: user.id().to_owned(), admin: true, team: None })
    }

    /// Keeps rows whose `column` is a team the caller manages
    /// (`_lead_filter`).
    ///
    /// ```
    /// use interns::manage::Scope;
    /// let mut w = platform::sql::Where::default();
    /// Scope { actor: "a".into(), admin: false, team: None }.filter(&mut w, "m.team_id");
    /// assert_eq!(w.sql(), "1 = 0");
    /// ```
    pub fn filter(&self, w: &mut Where, column: &str) {
        match (&self.admin, &self.team) {
            (true, _) => {}
            (false, Some(team)) => {
                w.and(format!("{column} = ?"), [Arg::Str(team.clone())]);
            }
            (false, None) => {
                w.and("1 = 0", []);
            }
        }
    }

    /// Whether the caller manages `team_id`.
    ///
    /// ```
    /// use interns::manage::Scope;
    /// let lead = Scope { actor: "a".into(), admin: false, team: Some("t".into()) };
    /// assert!(lead.covers("t") && !lead.covers("u"));
    /// assert!(Scope { actor: "a".into(), admin: true, team: None }.covers("u"));
    /// ```
    pub fn covers(&self, team_id: &str) -> bool {
        self.admin || self.team.as_deref() == Some(team_id)
    }

    /// The caller as a membership actor at `now`.
    pub fn by(&self, now: chrono::NaiveDateTime) -> By<'_> {
        By { actor: &self.actor, role: if self.admin { ActorRole::Admin } else { ActorRole::Lead }, now }
    }
}

/// How a request names a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserKey {
    /// By `user.id`.
    Id,
    /// By μID (the collation folds case, as Django's lookup does).
    Muid,
}

/// The id of the active account `value` names (`User.objects`).
///
/// # Errors
/// A failed query.
pub async fn active_user(pool: &sqlx::MySqlPool, key: UserKey, value: &str) -> sqlx::Result<Option<String>> {
    let column = match key {
        UserKey::Id => "u.id",
        UserKey::Muid => "u.muid",
    };
    let sql =
        format!("SELECT u.id FROM `user` u WHERE {column} = ? AND {} ORDER BY u.id LIMIT 1", platform::active_user!());
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(value).fetch_optional(pool).await
}

/// Django's `error_messages(serializer.errors)` beside the errors:
/// every message as a general line, the errors object as `response`.
///
/// ```
/// let mut e = platform::form::Errors::default();
/// e.add("team_id", "Team not found.");
/// let platform::envelope::ApiError::BadRequest { message, response } = interns::manage::invalid(e) else { panic!() };
/// assert_eq!(message.general, [serde_json::json!("Team not found.")]);
/// assert_eq!(*response, serde_json::json!({"team_id": ["Team not found."]}));
/// ```
pub fn invalid(errors: Errors) -> ApiError {
    let general = errors
        .0
        .values()
        .flat_map(|v| match v {
            Value::Array(items) => items.iter().map(|i| Value::String(text(i))).collect(),
            other => vec![Value::String(text(other))],
        })
        .collect();
    ApiError::BadRequest {
        message: Box::new(Message { general, extra: serde_json::Map::new() }),
        response: Box::new(Value::Object(errors.0)),
    }
}

/// `str(value)` of one error.
fn text(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

/// The routes under `/api/v1/dashboard/manage-interns/`.
pub fn routes() -> Router<InternsState> {
    const M: &str = "/api/v1/dashboard/manage-interns";
    let p = |path: &str| format!("{M}/{path}");
    Router::new()
        .route(&p("interns/"), get(interns::list::list).post(interns::write::create))
        .route(
            &p("interns/{user_id}/"),
            get(interns::list::one).patch(interns::write::edit).delete(interns::write::delete),
        )
        .route(&p("interns/reassign/"), post(interns::reassign::reassign))
        .route(&p("interns/export/"), get(interns::list::export))
        .route(&p("interns/import/template/"), get(interns::import::template))
        .route(
            &p("interns/import/"),
            post(interns::import::import).layer(DefaultBodyLimit::max(crate::sheet::BODY_LIMIT)),
        )
        .route(&p("status/"), get(interns::list::status))
        .route(&p("teams/"), get(teams::list).post(teams::write::create))
        .route(&p("teams/{team_id}/"), get(teams::one).patch(teams::write::edit).delete(teams::write::deactivate))
        .route(&p("teams/{team_id}/activate/"), post(teams::write::activate))
        .route(&p("tasks/"), get(tasks::list).post(tasks::write::create))
        .route(&p("tasks/by-intern/{muid}/"), get(tasks::by_intern))
        .route(&p("tasks/{task_id}/"), get(tasks::one).patch(tasks::write::edit).delete(tasks::write::delete))
        .route(&p("tasks/{task_id}/verify/"), post(tasks::verify::verify))
        .route(&p("leave/"), get(leave::list))
        .route(&p("leave/{leave_id}/"), get(leave::one))
        .route(&p("leave/{leave_id}/review/"), patch(leave::review))
        .route(&p("reviews/timesheets/"), get(reviews::timesheets::list))
        .route(&p("reviews/timesheets/{id}/review/"), get(reviews::timesheets::one).patch(reviews::timesheets::note))
        .route(&p("reviews/monthly/"), get(reviews::monthly::list))
        .route(&p("reviews/monthly/{id}/review/"), get(reviews::monthly::one).patch(reviews::monthly::review))
        .route(&p("reviews/timesheets/missing/"), get(missing::routes::timesheets))
        .route(&p("reviews/timesheets/missing/export/"), get(missing::routes::timesheets_export))
        .route(&p("reviews/monthly/missing/"), get(missing::routes::monthly_missing))
        .route(&p("reviews/monthly/missing/export/"), get(missing::routes::monthly_export))
}

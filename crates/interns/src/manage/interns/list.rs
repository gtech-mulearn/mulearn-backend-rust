//! The reads: `GET interns/`, `GET interns/{user_id}/`, `GET status/` and
//! `GET interns/export/` (Django `ManageInternAPI.get`,
//! `ManageInternStatusAPI`, `ManageInternExportAPI`).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Map, Value, json};

use super::{FROM, Row, roles, select, team, tenure_state};
use crate::InternsState;
use crate::manage::Scope;
use crate::manage::csv::{self, Rows};
use crate::member::{self, HOLDS_MEMBER_ROLE};
use crate::model::STATUSES;

/// Not found, or not the caller's to see.
pub const NOT_FOUND: &str = "Intern not found.";

/// `filtered_interns`: current members the caller manages, with the
/// `team_id` (Admins) and `status` filters.
fn filtered(scope: &Scope, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and(format!("m.is_current = 1 AND {HOLDS_MEMBER_ROLE}"), []);
    scope.filter(&mut w, "m.team_id");
    if let Some(team) = query_last(raw, "team_id").filter(|t| scope.admin && !t.is_empty()) {
        w.and("m.team_id = ?", [Arg::Str(team)]);
    }
    if let Some(status) = query_last(raw, "status").filter(|s| !s.is_empty()) {
        w.and("m.intern_status = ?", [Arg::Str(status)]);
    }
    w
}

/// `GET interns/`: newest first, searchable by name, μID and team name.
pub async fn list(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let mut w = filtered(&scope, raw.as_deref());
    w.search(&["u.full_name", "u.muid", "t.name"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let select = select();
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SortMap(&[
            ("created_at", &["m.created_at"]),
            ("status", &["m.intern_status"]),
            ("full_name", &["u.full_name"]),
        ]),
        tiebreak: "m.id",
        default_order: "m.created_at DESC, m.id",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let today = st.ist_today();
    let data: Vec<Value> = page.rows.iter().map(|r| r.json(today)).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// One ended or current stint of [`one`].
#[derive(Debug, sqlx::FromRow)]
struct Stint {
    id: String,
    team_id: String,
    name: String,
    code: String,
    intern_status: String,
    status_reason: Option<String>,
    exit_reason: Option<String>,
    join_date: NaiveDate,
    end_date: NaiveDate,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
    has_intern: bool,
    has_lead: bool,
}

/// `GET interns/{user_id}/`: the person's current stint (`current_team`,
/// `null` once deactivated) and earlier ones, last changed first. Admins
/// see anyone with a stint; a Lead sees current members of their team.
pub async fn one(State(st): State<InternsState>, user: AuthUser, Path(user_id): Path<String>) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let person: Option<(Option<String>, String)> = sqlx::query_as("SELECT full_name, muid FROM `user` WHERE id = ?")
        .bind(&user_id)
        .fetch_optional(&mut *conn)
        .await?;
    let current = match person {
        Some(_) => member::current(&mut conn, &user_id).await?,
        None => None,
    };
    let found = if scope.admin {
        person.is_some() && super::has_rows(&mut conn, &user_id).await?
    } else {
        current.as_ref().is_some_and(|c| scope.covers(&c.team_id))
    };
    let Some((full_name, muid)) = person.filter(|_| found) else { return Err(ApiError::bad(NOT_FOUND)) };
    let sql = format!(
        "SELECT m.id, m.team_id, t.name, t.code, m.intern_status, m.status_reason, m.exit_reason, m.join_date, m.end_date, \
         m.created_at, m.updated_at, ({}) AS has_intern, ({}) AS has_lead FROM user_intern_team_link m \
         JOIN intern_teams t ON t.id = m.team_id WHERE m.user_id = ? AND (m.is_current = 0 OR m.id = ?) \
         ORDER BY m.updated_at DESC, m.id",
        super::HOLDS_INTERN_ROLE,
        crate::member::HOLDS_LEAD_ROLE
    );
    let current_id = current.as_ref().map_or("", |c| c.id.as_str());
    let stints: Vec<Stint> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&user_id).bind(current_id).fetch_all(&mut *conn).await?;
    let today = st.ist_today();
    let mut current_team = Value::Null;
    let mut previous = Vec::new();
    for s in &stints {
        let team = team(&s.team_id, &s.name, &s.code);
        if s.id == current_id {
            current_team = json!({
                "team": team,
                "status": s.intern_status,
                "status_reason": s.status_reason,
                "is_lead": s.has_lead,
                "roles": roles(s.has_intern, s.has_lead),
                "join_date": s.join_date.to_string(),
                "end_date": s.end_date.to_string(),
                "tenure_state": tenure_state(s.join_date, s.end_date, today),
                "joined_at": drf_datetime(s.created_at),
            });
        } else {
            previous.push(json!({
                "team": team,
                "exit_reason": s.exit_reason,
                "join_date": s.join_date.to_string(),
                "end_date": s.end_date.to_string(),
                "joined_at": drf_datetime(s.created_at),
                "left_at": drf_datetime(s.updated_at),
            }));
        }
    }
    Ok(ok(&json!({
        "user": user_id,
        "full_name": full_name,
        "muid": muid,
        "current_team": current_team,
        "previous_teams": previous,
    })))
}

/// `GET status/`: current members per status, and their total.
pub async fn status(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let mut w = Where::default();
    w.and(format!("m.is_current = 1 AND {HOLDS_MEMBER_ROLE}"), []);
    scope.filter(&mut w, "m.team_id");
    if let Some(team) = query_last(raw.as_deref(), "team_id").filter(|t| scope.admin && !t.is_empty()) {
        w.and("m.team_id = ?", [Arg::Str(team)]);
    }
    let sql = format!(
        "SELECT m.intern_status, CAST(COUNT(*) AS SIGNED) FROM user_intern_team_link m WHERE {} \
         GROUP BY m.intern_status",
        w.sql()
    );
    let counts: Vec<(String, i64)> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_all(&st.core.pool).await?;
    Ok(ok(&status_counts(&counts)))
}

/// The counts per status in Django's order (every status, 0 when none), a
/// status Django does not know after them, then `total_interns`.
///
/// ```
/// let c = interns::manage::interns::list::status_counts(&[("INACTIVE".into(), 2), ("ACTIVE".into(), 3)]);
/// assert_eq!(c.to_string(), r#"{"ACTIVE":3,"AT_RISK":0,"ON_LEAVE":0,"INACTIVE":2,"total_interns":5}"#);
/// ```
pub fn status_counts(counts: &[(String, i64)]) -> Value {
    let mut out: Map<String, Value> = STATUSES.iter().map(|s| ((*s).to_owned(), json!(0))).collect();
    for (status, n) in counts {
        out.insert(status.clone(), json!(n));
    }
    let total: i64 = counts.iter().map(|(_, n)| n).sum();
    out.insert("total_interns".to_owned(), json!(total));
    Value::Object(out)
}

/// The export's columns.
pub const HEADER: [&str; 9] =
    ["Full Name", "MuID", "Team", "Team Code", "Lead", "Status", "Join Date", "End Date", "Created At"];

/// `GET interns/export/`: [`list`]'s rows by team name and full name, as
/// `interns.csv`.
pub async fn export(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let w = filtered(&scope, raw.as_deref());
    let sql = format!("{} WHERE {} ORDER BY t.name, u.full_name, m.id", select(), w.sql());
    let rows: Vec<Row> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_all(&st.core.pool).await?;
    Ok(csv::download("interns", &HEADER, Rows::new(rows.iter().map(Row::cells).collect())))
}

//! Team minutes (Django `minutes/minutes_views.py` `InternGuildMinuteAPI`,
//! `minutes/serializers.py`).
//!
//! Scoped per F-Q4 (W4-INT-4, W4-INT-28): `guild` holds a team's name. An
//! Intern Lead writes only their own team's minutes and a member reads only
//! their team's; Admins read and write every team's. A minute outside the
//! caller's scope is "Guild minute not found.". A bad `?date=` is a 400
//! (W4-INT-16).

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_message, ok_with};
use platform::form::{Body, CharSpec, Errors, NULL, REQUIRED, date_field};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::form::choice;
use crate::timesheets::form::field_error;
use crate::{InternsState, access, member};

/// "Guild minute not found."
pub const NOT_FOUND: &str = "Guild minute not found.";
/// The body keys, in the serializer's order.
pub const FIELDS: [&str; 4] = ["guild", "date", "title", "minutes"];

const SELECT: &str = "SELECT g.id, g.guild, g.date, g.title, g.minutes, u.full_name AS created_by_name, g.created_at, \
     g.updated_at FROM intern_guild_minute g LEFT JOIN `user` u ON u.id = g.created_by";

/// One minute as `InternGuildMinuteSerializer` shows it.
#[derive(Debug, sqlx::FromRow)]
struct Minute {
    id: String,
    guild: String,
    date: NaiveDate,
    title: String,
    minutes: String,
    created_by_name: Option<String>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

impl Minute {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "guild": self.guild,
            "date": self.date.to_string(),
            "title": self.title,
            "minutes": self.minutes,
            "created_by_name": self.created_by_name,
            "created_at": drf_datetime(self.created_at),
            "updated_at": drf_datetime(self.updated_at),
        })
    }
}

/// Whose minutes the caller reaches: every team's (`None`), or the teams
/// with these names (none at all for a caller in no team).
async fn scope(
    conn: &mut MySqlConnection,
    st: &InternsState,
    user: &AuthUser,
    writes: bool,
) -> ApiResult<Option<Vec<String>>> {
    if access::is_admin(st, user).await? {
        let names = if writes { active_names(conn, None).await? } else { return Ok(None) };
        return Ok(Some(names));
    }
    let today = st.ist_today();
    let team = if writes {
        member::lead_team(conn, user.id(), today).await?
    } else {
        member::working_team(conn, user.id(), today).await?
    };
    Ok(Some(match team {
        Some(team) => active_names(conn, Some(&team)).await?,
        None => Vec::new(),
    }))
}

/// The names of the active teams (or of `team` alone, if active).
async fn active_names(conn: &mut MySqlConnection, team: Option<&str>) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT name FROM intern_teams WHERE is_active = 1 AND (? IS NULL OR id = ?) ORDER BY name, id")
        .bind(team)
        .bind(team)
        .fetch_all(conn)
        .await
}

/// `g.guild` among `names`, exactly (a filter term and its values).
fn in_scope(w: &mut Where, names: &[String]) {
    if names.is_empty() {
        w.and("FALSE", []);
    } else {
        let marks = vec!["?"; names.len()].join(", ");
        w.and(format!("g.guild COLLATE utf8mb4_bin IN ({marks})"), names.iter().map(|n| Arg::Str(n.clone())));
    }
}

/// `GET minutes/`: the minutes in scope, newest date first, filtered by
/// `?guild=` and `?date=`, searchable by guild and title.
pub async fn list(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    access::minutes_read(&st, &user).await?;
    let names = scope(&mut *st.core.pool.acquire().await?, &st, &user, false).await?;
    let mut w = Where::default();
    if let Some(names) = &names {
        in_scope(&mut w, names);
    }
    if let Some(guild) = query_last(raw.as_deref(), "guild").filter(|g| !g.is_empty()) {
        w.and("g.guild = ?", [Arg::Str(guild)]);
    }
    if let Some(date) = query_last(raw.as_deref(), "date").filter(|d| !d.is_empty()) {
        let day = platform::dateparse::parse_date(&date)
            .ok_or_else(|| ApiError::bad("date must be a date in YYYY-MM-DD format."))?;
        w.and("g.date = ?", [Arg::Date(day)]);
    }
    w.search(&["g.guild", "g.title"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let list = List {
        count_from: "FROM intern_guild_minute g",
        select: SELECT,
        sort: SortMap(&[("date", &["g.date"]), ("guild", &["g.guild"])]),
        tiebreak: "g.id",
        default_order: "g.date DESC, g.guild, g.id",
    };
    let page = list.fetch::<Minute>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Minute::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// The minute `id` if the caller's scope reaches it.
async fn find(conn: &mut MySqlConnection, id: &str, names: Option<&[String]>, lock: bool) -> ApiResult<Minute> {
    let mut w = Where::default();
    w.and("g.id = ?", [Arg::Str(id.to_owned())]);
    if let Some(names) = names {
        in_scope(&mut w, names);
    }
    let sql = format!("{SELECT} WHERE {}{}", w.sql(), if lock { " FOR UPDATE OF g" } else { "" });
    let row = platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_optional(conn).await?;
    row.ok_or_else(|| ApiError::bad(NOT_FOUND))
}

/// `GET minutes/{id}/`.
pub async fn one(State(st): State<InternsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::minutes_read(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let names = scope(&mut conn, &st, &user, false).await?;
    Ok(ok(&find(&mut conn, &id, names.as_deref(), false).await?.json()))
}

/// A valid body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fields {
    /// The team's name.
    pub guild: String,
    /// The meeting's date.
    pub date: NaiveDate,
    /// Title, at most 200 characters.
    pub title: String,
    /// The minutes.
    pub minutes: String,
}

/// The body's fields, valid; `guild` must be one of `teams`, the names the
/// caller may write for.
///
/// # Errors
/// The unknown keys, else every field's errors.
pub fn read(body: &Body, teams: &[String]) -> Result<Fields, Errors> {
    if let Some(e) = body.unknown_fields(&FIELDS) {
        return Err(e);
    }
    let mut e = Errors::default();
    let names: Vec<&str> = teams.iter().map(String::as_str).collect();
    let guild =
        body.get("guild").map_or(Err(REQUIRED.to_owned()), |v| choice(v, &names)).map_err(|m| e.add("guild", m)).ok();
    let date = match body.get("date") {
        None => Err(REQUIRED.to_owned()),
        Some(Value::Null) => Err(NULL.to_owned()),
        Some(v) => date_field(v),
    }
    .map_err(|m| e.add("date", m))
    .ok()
    .flatten();
    let title = body.char("title", &CharSpec::text(200), true).map_err(|m| e.add("title", m)).ok().flatten();
    let minutes = body
        .char("minutes", &CharSpec { max_length: None, ..CharSpec::text(0) }, true)
        .map_err(|m| e.add("minutes", m))
        .ok()
        .flatten();
    match (guild, date, title, minutes) {
        (Some(guild), Some(date), Some(title), Some(minutes)) if e.is_empty() => {
            Ok(Fields { guild, date, title, minutes })
        }
        _ => Err(e),
    }
}

/// The parsed body for a write, the team row locked so two writes for one
/// team and date cannot both pass the duplicate check.
async fn checked(
    conn: &mut MySqlConnection,
    teams: &[String],
    headers: &HeaderMap,
    bytes: &[u8],
    except: Option<&str>,
) -> ApiResult<Fields> {
    let body = Body::parse(headers, bytes)?;
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let f = read(&body, teams).map_err(Errors::into_response_error)?;
    // A plain `name = ?` seeks the name index and locks only that team's
    // rows; a binary COLLATE here would scan, and lock, every team (W4-INT-31).
    // The duplicate check below still compares names exactly.
    sqlx::query("SELECT id FROM intern_teams WHERE name = ? FOR UPDATE").bind(&f.guild).execute(&mut *conn).await?;
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM intern_guild_minute WHERE guild COLLATE utf8mb4_bin = ? AND date = ? AND id <> ?)",
    )
    .bind(&f.guild)
    .bind(f.date)
    .bind(except.unwrap_or(""))
    .fetch_one(&mut *conn)
    .await?;
    if taken {
        let text = format!("Guild minutes for '{}' on {} already exist.", f.guild, f.date);
        return Err(field_error("date", text).into_response_error());
    }
    Ok(f)
}

/// `POST minutes/`: new minutes for a team in the caller's scope.
pub async fn create(
    State(st): State<InternsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::manage(&st, &user).await?;
    let mut tx = st.core.pool.begin().await?;
    let teams = scope(&mut tx, &st, &user, true).await?.unwrap_or_default();
    let f = checked(&mut tx, &teams, &headers, &bytes, None).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = st.now();
    sqlx::query(
        "INSERT INTO intern_guild_minute (id, guild, date, title, minutes, created_by, created_at, updated_by, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&f.guild)
    .bind(f.date)
    .bind(&f.title)
    .bind(&f.minutes)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ok_with(&Message::general("Guild minutes uploaded successfully."), &json!({"id": id})))
}

/// `PUT minutes/{id}/`: replaces a minute in the caller's scope.
pub async fn update(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::manage(&st, &user).await?;
    let mut tx = st.core.pool.begin().await?;
    let teams = scope(&mut tx, &st, &user, true).await?.unwrap_or_default();
    let minute = find(&mut tx, &id, Some(&teams), true).await?;
    let f = checked(&mut tx, &teams, &headers, &bytes, Some(&minute.id)).await?;
    sqlx::query("UPDATE intern_guild_minute SET guild = ?, date = ?, title = ?, minutes = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(&f.guild)
        .bind(f.date)
        .bind(&f.title)
        .bind(&f.minutes)
        .bind(user.id())
        .bind(st.now())
        .bind(&minute.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(ok_message("Guild minutes updated successfully."))
}

/// `DELETE minutes/{id}/`: deletes a minute in the caller's scope.
pub async fn delete(State(st): State<InternsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::manage(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let teams = scope(&mut conn, &st, &user, true).await?.unwrap_or_default();
    let minute = find(&mut conn, &id, Some(&teams), false).await?;
    sqlx::query("DELETE FROM intern_guild_minute WHERE id = ?").bind(&minute.id).execute(&mut *conn).await?;
    Ok(ok_message("Guild minutes deleted successfully."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: &Value) -> Body {
        Body::from_json(v.as_object().unwrap().clone())
    }

    #[test]
    fn guild_must_be_a_team_in_scope() {
        let teams = vec!["Backend".to_owned()];
        let ok =
            read(&body(&json!({"guild": "Backend", "date": "2026-03-01", "title": " T ", "minutes": "m"})), &teams)
                .unwrap();
        assert_eq!((ok.guild.as_str(), ok.title.as_str()), ("Backend", "T"));
        let e = read(&body(&json!({"guild": "Frontend Guild", "date": "x", "title": "", "minutes": null})), &teams)
            .unwrap_err();
        let e = Value::Object(e.0);
        assert_eq!(e["guild"][0], "\"Frontend Guild\" is not a valid choice.");
        assert_eq!(e["title"][0], "This field may not be blank.");
        assert_eq!(e["minutes"][0], NULL);
        assert!(e["date"][0].as_str().unwrap().starts_with("Date has wrong format."));
        let e = read(&body(&json!({"team": "x"})), &teams).unwrap_err();
        assert_eq!(Value::Object(e.0), json!({"team": ["Unknown field."]}));
    }

    #[test]
    fn an_empty_scope_matches_nothing() {
        let mut w = Where::default();
        in_scope(&mut w, &[]);
        assert_eq!(w.sql(), "FALSE");
        let mut w = Where::default();
        in_scope(&mut w, &["A".into(), "B".into()]);
        assert_eq!((w.sql().as_str(), w.args().len()), ("g.guild COLLATE utf8mb4_bin IN (?, ?)", 2));
    }
}

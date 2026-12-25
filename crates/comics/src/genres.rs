//! Genres (`comic/admin_views.py`): anyone reads the active ones, Admins
//! read every genre and write them.
//!
//! | Route (`muComics/comics/genres/…`) | Methods | Access |
//! |---|---|---|
//! | `` | GET; POST | anyone (Admins: `?is_active=`); Admins |
//! | `{genre_id}/` | GET; PATCH, DELETE | anyone (inactive: Admins); Admins |
//! | `{genre_id}/reinstate/` | POST | `comic.manage` (Admins) |
//!
//! - A login is optional on the first two routes (a refused token is
//!   403/1000); a write without Admins is Django's 403 text.
//! - Names are unique (as the column), trimmed, at most 75 characters;
//!   slugs follow [`crate::slug`] (W4-MUC-8).
//! - Create errors answer `statusCode: 400` (W4-MUC-13; Django sent `""`).
//! - Deleting only deactivates: links stay, and inactive genres leave the
//!   comic rows ([`crate::comic::render`]).

use axum::Router;
use axum::extract::{Path, RawQuery, Request, State};
use axum::response::Response;
use axum::routing::{get, post};
use chrono::NaiveDateTime;
use platform::auth::{AuthUser, MaybeUserStrict};
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors};
use platform::paged::{self, List};
use platform::pagination::{SortMap, query_last};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::json;
use sqlx::MySqlConnection;

use crate::access::Viewer;
use crate::comic::{body, strict};
use crate::slug::{self, Table};
use crate::{ComicsState, PREFIX};

/// Django's answer for a missing (or, to non-Admins, inactive) genre (400).
pub const NOT_FOUND: &str = "Genre not found.";

/// DRF's `UniqueValidator` text for a taken name.
pub const NAME_TAKEN: &str = "genre with this name already exists.";

/// Django's refusal of an `is_active` that is not `true` or `false`.
pub const BAD_IS_ACTIVE: &str = "Invalid value for is_active. Use true or false.";

/// `name`: required, trimmed, at most 75 characters.
pub const NAME: CharSpec = CharSpec::text(75);

const SELECT: &str = "SELECT g.id, g.name, g.slug, g.is_active, g.created_at, g.updated_at FROM genre g";

/// The list's `sort_fields`.
pub const SORT: SortMap = SortMap(&[("name", &["g.name"]), ("created_at", &["g.created_at"])]);

/// A genre row.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Genre {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its slug.
    pub slug: String,
    /// Whether comics show it.
    pub is_active: bool,
    /// When it was made.
    pub created_at: NaiveDateTime,
    /// When it last changed.
    pub updated_at: NaiveDateTime,
}

/// `{id, name, slug, is_active, created_at, updated_at}` (Django `GenreReadSerializer`).
#[derive(Debug, Serialize)]
pub struct GenreOut {
    id: String,
    name: String,
    slug: String,
    is_active: bool,
    created_at: String,
    updated_at: String,
}

impl From<Genre> for GenreOut {
    fn from(g: Genre) -> Self {
        Self {
            created_at: drf_datetime(g.created_at),
            updated_at: drf_datetime(g.updated_at),
            id: g.id,
            name: g.name,
            slug: g.slug,
            is_active: g.is_active,
        }
    }
}

/// The genre routes.
pub(crate) fn routes() -> Router<ComicsState> {
    let at = |rest: &str| format!("{PREFIX}/comics/genres/{rest}");
    Router::new()
        .route(&at(""), get(list).post(create))
        .route(&at("{genre_id}/"), get(one).patch(update).delete(deactivate))
        .route(&at("{genre_id}/reinstate/"), post(reinstate))
}

/// Which genres a list shows: active ones to everyone but Admins, who see
/// every genre or pick one state with `?is_active=true|false`.
///
/// ```
/// use comics::genres::active_filter;
/// assert_eq!(active_filter(false, Some("is_active=false")).unwrap(), Some(true));
/// assert_eq!(active_filter(true, None).unwrap(), None);
/// assert_eq!(active_filter(true, Some("is_active=FALSE")).unwrap(), Some(false));
/// assert!(active_filter(true, Some("is_active=")).is_err());
/// ```
///
/// # Errors
/// 400 for an Admin's `is_active` that is neither.
pub fn active_filter(admin: bool, raw: Option<&str>) -> ApiResult<Option<bool>> {
    if !admin {
        return Ok(Some(true));
    }
    match query_last(raw, "is_active").map(|v| v.to_lowercase()).as_deref() {
        None => Ok(None),
        Some("true") => Ok(Some(true)),
        Some("false") => Ok(Some(false)),
        Some(_) => Err(ApiError::bad(BAD_IS_ACTIVE)),
    }
}

/// Whether a MySQL error `message` is a duplicate entry for the `name` key.
///
/// ```
/// assert!(comics::genres::names_name_key("Duplicate entry 'x' for key 'genre.name'"));
/// assert!(!comics::genres::names_name_key("Duplicate entry 'x' for key 'genre.slug'"));
/// ```
pub fn names_name_key(message: &str) -> bool {
    platform::user_fields::duplicate_key(message) == Some("name")
}

fn name_taken() -> ApiError {
    let mut e = Errors::default();
    e.add("name", NAME_TAKEN);
    e.into_general_error()
}

/// The genre `id`; inactive ones only when `any`.
async fn find(conn: &mut MySqlConnection, id: &str, any: bool) -> sqlx::Result<Option<Genre>> {
    let active = if any { "" } else { " AND g.is_active = 1" };
    let sql = format!("{SELECT} WHERE g.id = ?{active}");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(&mut *conn).await
}

/// The `name` of a write body (strict), checked against the other genres;
/// `None` when an edit does not send it.
async fn read_name(conn: &mut MySqlConnection, body: &Body, edit: Option<&str>) -> ApiResult<Option<String>> {
    strict(body, &["name"])?;
    let name = body.char("name", &NAME, edit.is_none()).map_err(|m| {
        let mut e = Errors::default();
        e.add("name", m);
        e.into_general_error()
    })?;
    let Some(name) = name else { return Ok(None) };
    let (taken,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM genre WHERE name = ? AND id <> ?)")
        .bind(&name)
        .bind(edit.unwrap_or_default())
        .fetch_one(&mut *conn)
        .await?;
    if taken { Err(name_taken()) } else { Ok(Some(name)) }
}

/// Whether the caller holds Admins (no login: no).
async fn is_admin(st: &ComicsState, user: Option<&AuthUser>) -> ApiResult<bool> {
    Ok(Viewer::of(&st.core, user).await?.is_admin())
}

/// `GET comics/genres/`: a page of genres.
///
/// # Errors
/// 400 for an Admin's bad `is_active`; 403/1000 for a refused token.
pub async fn list(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let admin = is_admin(&st, user.as_ref()).await?;
    let mut w = Where::default();
    if let Some(active) = active_filter(admin, raw.as_deref())? {
        w.and("g.is_active = ?", [Arg::Bool(active)]);
    }
    let search = query_last(raw.as_deref(), "search").filter(|s| !s.is_empty());
    w.search(&["g.name"], search.as_deref());
    let list =
        List { count_from: "FROM genre g", select: SELECT, sort: SORT, tiebreak: "g.id", default_order: "g.id ASC" };
    let page = list.fetch::<Genre>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data: Vec<GenreOut> = page.rows.into_iter().map(GenreOut::from).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `POST comics/genres/`: a new active genre, for Admins.
///
/// # Errors
/// 403 for anyone else; 400 for a refused name.
pub async fn create(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    req: Request,
) -> ApiResult<Response> {
    let user = admin_user(&st, user, "Only admins can create genres.").await?;
    let body = body(req).await?;
    let mut conn = st.core.pool.acquire().await?;
    let name = read_name(&mut conn, &body, None).await?.unwrap_or_default();
    let id = uuid::Uuid::new_v4().to_string();
    let now = platform::time::now_micros();
    let mut retried = false;
    let slug = loop {
        let slug = slug::unique(&mut conn, Table::Genre, &name, &id).await?;
        let done = sqlx::query(
            "INSERT INTO genre (id, name, slug, is_active, updated_by, updated_at, created_by, created_at) \
             VALUES (?, ?, ?, 1, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&name)
        .bind(&slug)
        .bind(user.id())
        .bind(now)
        .bind(user.id())
        .bind(now)
        .execute(&mut *conn)
        .await;
        match done {
            Ok(_) => break slug,
            Err(e) if !retried && slug::is_slug_clash(&e) => retried = true,
            Err(e) if e.as_database_error().is_some_and(|d| names_name_key(d.message())) => return Err(name_taken()),
            Err(e) => return Err(e.into()),
        }
    };
    let genre = Genre { id, name, slug, is_active: true, created_at: now, updated_at: now };
    let message = Message::general(format!("Genre \"{}\" created successfully.", genre.name));
    Ok(envelope::ok_with(&message, &GenreOut::from(genre)))
}

/// `GET comics/genres/{genre_id}/`: one genre (inactive ones to Admins only).
///
/// # Errors
/// 400 "Genre not found.".
pub async fn one(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let admin = is_admin(&st, user.as_ref()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let genre = find(&mut conn, &id, admin).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let message = Message::general(format!("Genre \"{}\" retrieved successfully.", genre.name));
    Ok(envelope::ok_with(&message, &GenreOut::from(genre)))
}

/// `PATCH comics/genres/{genre_id}/`: Admins rename a genre.
///
/// # Errors
/// 403 for anyone else; 400 for a missing genre or a refused name.
pub async fn update(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    let user = admin_user(&st, user, "Only admins can update genres.").await?;
    let mut conn = st.core.pool.acquire().await?;
    let mut genre = find(&mut conn, &id, true).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let body = body(req).await?;
    let name = read_name(&mut conn, &body, Some(&genre.id)).await?;
    let now = platform::time::now_micros();
    let mut retried = false;
    loop {
        let slug = match name.as_deref().filter(|n| *n != genre.name) {
            Some(n) => Some(slug::unique(&mut conn, Table::Genre, n, &genre.id).await?),
            None => None,
        };
        let done = sqlx::query(
            "UPDATE genre SET name = COALESCE(?, name), slug = COALESCE(?, slug), updated_by = ?, updated_at = ? \
             WHERE id = ?",
        )
        .bind(name.as_deref())
        .bind(slug.as_deref())
        .bind(user.id())
        .bind(now)
        .bind(&genre.id)
        .execute(&mut *conn)
        .await;
        match done {
            Ok(_) => {
                genre.slug = slug.unwrap_or(genre.slug);
                break;
            }
            Err(e) if !retried && slug::is_slug_clash(&e) => retried = true,
            Err(e) if e.as_database_error().is_some_and(|d| names_name_key(d.message())) => return Err(name_taken()),
            Err(e) => return Err(e.into()),
        }
    }
    genre.name = name.unwrap_or(genre.name);
    genre.updated_at = now;
    let message = Message::general(format!("Genre \"{}\" updated successfully.", genre.name));
    Ok(envelope::ok_with(&message, &GenreOut::from(genre)))
}

/// The caller when they hold Admins, or 403 with `refusal`.
async fn admin_user(st: &ComicsState, user: Option<AuthUser>, refusal: &str) -> ApiResult<AuthUser> {
    match user {
        Some(user) if is_admin(st, Some(&user)).await? => Ok(user),
        _ => Err(ApiError::Forbidden(refusal.into())),
    }
}

/// Sets the genre `id` active or not, refusing when it already is.
async fn set_active(st: &ComicsState, user: &AuthUser, id: &str, active: bool) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let genre = find(&mut conn, id, true).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let (state, done) = if active { ("active", "reinstated") } else { ("inactive", "deactivated") };
    if genre.is_active == active {
        return Err(ApiError::bad(format!("Genre \"{}\" is already {state}.", genre.name)));
    }
    sqlx::query("UPDATE genre SET is_active = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(active)
        .bind(user.id())
        .bind(platform::time::now_micros())
        .bind(&genre.id)
        .execute(&mut *conn)
        .await?;
    let message = Message::general(format!("Genre \"{}\" {done} successfully.", genre.name));
    Ok(envelope::ok_with(&message, &json!({"id": genre.id, "is_active": active})))
}

/// `DELETE comics/genres/{genre_id}/`: Admins deactivate a genre.
///
/// # Errors
/// 403 for anyone else; 400 for a missing or inactive genre.
pub async fn deactivate(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let user = admin_user(&st, user, "Only admins can deactivate genres.").await?;
    set_active(&st, &user, &id, false).await
}

/// `POST comics/genres/{genre_id}/reinstate/`: `comic.manage` reactivates a genre.
///
/// # Errors
/// 403 without the role; 400 for a missing or active genre.
pub async fn reinstate(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ComicManage).await?;
    set_active(&st, &user, &id, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_admins_always_see_active_genres() {
        assert_eq!(active_filter(false, None).unwrap(), Some(true));
        assert_eq!(active_filter(true, Some("is_active=True")).unwrap(), Some(true));
        assert!(active_filter(true, Some("is_active=1")).is_err());
    }

    #[test]
    fn rows_render_with_drf_times() {
        let at = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, 5).unwrap();
        let g = Genre {
            id: "g".into(),
            name: "N".into(),
            slug: "n".into(),
            is_active: false,
            created_at: at,
            updated_at: at,
        };
        let v = serde_json::to_value(GenreOut::from(g)).unwrap();
        assert_eq!(
            v,
            json!({"id": "g", "name": "N", "slug": "n", "is_active": false,
            "created_at": "2026-01-02T03:04:05Z", "updated_at": "2026-01-02T03:04:05Z"})
        );
    }

    #[test]
    fn a_taken_name_is_a_general_field_error() {
        let ApiError::BadRequest { message, .. } = name_taken() else { panic!("400") };
        assert_eq!(message.general, [json!({"name": [NAME_TAKEN]})]);
        assert_eq!(SORT.order_by(Some("name"), Some("g.id")).as_deref(), Some("g.name ASC, g.id ASC"));
    }
}

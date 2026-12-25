//! A comic's contributors (`ComicContributorListView`,
//! `ComicContributorDetailView`): who wrote, drew, coloured or edits it.
//!
//! | Route (`muComics/comics/{comic_id}/contributors/…`) | Methods | Access |
//! |---|---|---|
//! | `` | GET; POST | anyone (H-Q8); creator or Admins |
//! | `{contributor_id}/` | PATCH, DELETE | creator or Admins |
//!
//! - The list follows the comic's visibility: drafts and archived comics
//!   answer "Comic not found." to everyone but their creator, editors and
//!   Admins (H-Q8, W4-MUC-2).
//! - `?role=` (exact, in SQL), `?search=` (name, role) and `?sortBy=role`
//!   narrow and order the list; without `sortBy` the order is by id.
//! - Roles are `writer`, `artist`, `colorist`, `editor`; the creator role
//!   is never assigned here. One account holds each role once per comic.
//! - Removing a contributor deletes the link row, as Django.

use axum::Router;
use axum::extract::{Path, RawQuery, Request, State};
use axum::response::Response;
use axum::routing::{get, patch};
use platform::auth::{AuthUser, MaybeUserStrict};
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, Errors, NULL, REQUIRED};
use platform::paged::{self, List};
use platform::pagination::{SortMap, query_last};
use platform::sql::{Arg, Where};
use serde::Serialize;
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::access::{Comic, Viewer, live_comic};
use crate::comic::form::{MUID, active_by_muid};
use crate::comic::write::logged_in;
use crate::comic::{body, not_found, strict};
use crate::{ComicsState, PREFIX};

/// Django's answer for a link that is not the comic's (400).
pub const NOT_FOUND: &str = "Contributor not found.";

/// Django's answer when the account already holds the role (400).
pub const TAKEN: &str = "Contributor with this role already exists.";

/// The roles a contributor may be given, in Django's choice order.
pub const ROLES: [&str; 4] = ["writer", "artist", "colorist", "editor"];

/// The list's `sort_fields`.
pub const SORT: SortMap = SortMap(&[("role", &["l.contributor_type"])]);

/// The list's rows, with the account and the comic joined.
const SELECT: &str = "SELECT l.id AS contributor_id, l.user_id, CAST(l.contributor_type AS CHAR) AS role, \
    u.full_name AS name, c.title AS comic_name FROM comic_contributor_link l \
    JOIN `user` u ON u.id = l.user_id JOIN comic c ON c.id = l.comic_id";

/// The routes of a comic's contributors.
pub(crate) fn routes() -> Router<ComicsState> {
    let at = |rest: &str| format!("{PREFIX}/comics/{{comic_id}}/contributors/{rest}");
    Router::new().route(&at(""), get(list).post(add)).route(&at("{contributor_id}/"), patch(update).delete(remove))
}

/// A row of the list (`ContributorListSerializer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Listed {
    /// The link's id.
    pub contributor_id: String,
    /// The account's id.
    pub user_id: String,
    /// The role.
    pub role: String,
    /// The account's full name.
    pub name: Option<String>,
    /// The comic's title.
    pub comic_name: String,
}

/// A link with the account's muid, for the replies.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
struct Link {
    id: String,
    role: String,
    muid: String,
}

/// The `role` of `body` (DRF `ChoiceField` over [`ROLES`]: exact, never
/// trimmed).
///
/// ```
/// use comics::contributors::role;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v| Body::from_json(json!({ "role": v }).as_object().unwrap().clone());
/// assert_eq!(role(&body(json!("artist"))), Ok("artist".into()));
/// assert_eq!(role(&body(json!("creator"))), Err("\"creator\" is not a valid choice.".into()));
/// assert_eq!(role(&body(json!(true))), Err("\"True\" is not a valid choice.".into()));
/// assert_eq!(role(&body(json!(null))), Err("This field may not be null.".into()));
/// assert_eq!(role(&Body::default()), Err("This field is required.".into()));
/// ```
///
/// # Errors
/// DRF's message for a missing, null or unknown role.
pub fn role(body: &Body) -> Result<String, String> {
    match body.get("role") {
        None => Err(REQUIRED.into()),
        Some(Value::Null) => Err(NULL.into()),
        Some(Value::String(s)) if ROLES.contains(&s.as_str()) => Ok(s.clone()),
        Some(v) => Err(format!("\"{}\" is not a valid choice.", platform::py::to_str(v))),
    }
}

/// Whether `e` is a unique-key violation (the account holds the role).
fn is_taken(e: &sqlx::Error) -> bool {
    e.as_database_error().is_some_and(sqlx::error::DatabaseError::is_unique_violation)
}

/// The list's condition for the comic `comic_id` and the query `raw`.
pub fn filter(comic_id: &str, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("l.comic_id = ?", [Arg::Str(comic_id.to_owned())]);
    if let Some(role) = query_last(raw, "role").filter(|r| !r.is_empty()) {
        w.and("l.contributor_type = ?", [Arg::Str(role)]);
    }
    let search = query_last(raw, "search").filter(|s| !s.is_empty());
    w.search(&["u.full_name", "l.contributor_type"], search.as_deref());
    w
}

/// `GET comics/{comic_id}/contributors/`: a page of the comic's
/// contributors, for those who see the comic.
///
/// # Errors
/// 400 "Comic not found." for a missing, deleted or hidden comic;
/// 403/1000 for a refused token.
pub async fn list(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    Path(comic_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, user.as_ref()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let Some(comic) = live_comic(&mut conn, &comic_id).await? else { return Err(not_found()) };
    if !viewer.sees(&mut conn, &comic).await? {
        return Err(not_found());
    }
    drop(conn);
    let w = filter(&comic.id, raw.as_deref());
    let list = List {
        count_from: "FROM comic_contributor_link l JOIN `user` u ON u.id = l.user_id",
        select: SELECT,
        sort: SORT,
        tiebreak: "l.id",
        default_order: "l.id ASC",
    };
    let page = list.fetch::<Listed>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    Ok(paged::respond(&page.rows, &page.pagination))
}

/// The live comic `comic_id`, when `user` is its creator or Admins;
/// `verb` names the step in the refusal.
async fn managed(
    st: &ComicsState,
    conn: &mut MySqlConnection,
    user: &AuthUser,
    comic_id: &str,
    verb: &str,
) -> ApiResult<Comic> {
    let viewer = Viewer::of(&st.core, Some(user)).await?;
    let Some(comic) = live_comic(conn, comic_id).await? else { return Err(not_found()) };
    if !viewer.creator_or_admin(&comic) {
        return Err(ApiError::Forbidden(format!("Only the comic creator or an admin can {verb} contributors.")));
    }
    Ok(comic)
}

/// The link `id` of the comic `comic_id`.
async fn link(conn: &mut MySqlConnection, comic_id: &str, id: &str) -> ApiResult<Link> {
    let found: Option<Link> = sqlx::query_as(
        "SELECT l.id, CAST(l.contributor_type AS CHAR) AS role, u.muid FROM comic_contributor_link l \
         JOIN `user` u ON u.id = l.user_id WHERE l.id = ? AND l.comic_id = ?",
    )
    .bind(id)
    .bind(comic_id)
    .fetch_optional(&mut *conn)
    .await?;
    found.ok_or_else(|| ApiError::bad(NOT_FOUND))
}

/// The account (`(id, muid)`) and role of an add's `body`
/// (`ContributorWriteSerializer`, strict).
async fn read_add(conn: &mut MySqlConnection, body: &Body) -> ApiResult<((String, String), String)> {
    strict(body, &["muid", "role"])?;
    let mut e = Errors::default();
    let mut account = None;
    match body.char("muid", &MUID, true) {
        Ok(Some(muid)) => match active_by_muid(conn, &muid).await? {
            Some(found) => account = Some(found),
            None => e.add("muid", format!("No Active user with muid \"{muid}\" not found.")),
        },
        Ok(None) => {}
        Err(m) => e.add("muid", m),
    }
    let role = role(body).map_err(|m| e.add("role", m)).ok();
    match (account, role) {
        (Some(account), Some(role)) if e.is_empty() => Ok((account, role)),
        _ => Err(e.into_general_error()),
    }
}

/// `POST comics/{comic_id}/contributors/`: gives an account a role on the
/// comic.
///
/// # Errors
/// 403 without a login, or for a caller who is neither the creator nor
/// Admins; 400 for a missing comic, a refused field or a held role.
pub async fn add(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    Path(comic_id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    let user = logged_in(user)?;
    let mut conn = st.core.pool.acquire().await?;
    let comic = managed(&st, &mut conn, &user, &comic_id, "add").await?;
    let body = body(req).await?;
    let ((account, muid), role) = read_add(&mut conn, &body).await?;
    let done = sqlx::query(
        "INSERT INTO comic_contributor_link (id, comic_id, user_id, contributor_type, created_by, created_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&comic.id)
    .bind(&account)
    .bind(&role)
    .bind(user.id())
    .bind(platform::time::now_micros())
    .execute(&mut *conn)
    .await;
    match done {
        Err(e) if is_taken(&e) => Err(ApiError::bad(TAKEN)),
        other => {
            other?;
            Ok(envelope::ok_message(format!("{role} {muid} added successfully.")))
        }
    }
}

/// `PATCH comics/{comic_id}/contributors/{contributor_id}/`: changes a
/// contributor's role (`ContributorRoleUpdateSerializer`, strict).
///
/// # Errors
/// 403 for a caller who is neither the creator nor Admins; 400 for a
/// missing comic or link, a refused role or a held role.
pub async fn update(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path((comic_id, contributor_id)): Path<(String, String)>,
    req: Request,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let comic = managed(&st, &mut conn, &user, &comic_id, "update").await?;
    let found = link(&mut conn, &comic.id, &contributor_id).await?;
    let body = body(req).await?;
    strict(&body, &["role"])?;
    let role = role(&body).map_err(|m| {
        let mut e = Errors::default();
        e.add("role", m);
        e.into_general_error()
    })?;
    let done = sqlx::query("UPDATE comic_contributor_link SET contributor_type = ? WHERE id = ?")
        .bind(&role)
        .bind(&found.id)
        .execute(&mut *conn)
        .await;
    match done {
        Err(e) if is_taken(&e) => Err(ApiError::bad(TAKEN)),
        other => {
            other?;
            Ok(envelope::ok_message(format!("{role} {} updated.", found.muid)))
        }
    }
}

/// `DELETE comics/{comic_id}/contributors/{contributor_id}/`: removes a
/// contributor.
///
/// # Errors
/// 403 for a caller who is neither the creator nor Admins; 400 for a
/// missing comic or link.
pub async fn remove(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path((comic_id, contributor_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let comic = managed(&st, &mut conn, &user, &comic_id, "remove").await?;
    let found = link(&mut conn, &comic.id, &contributor_id).await?;
    sqlx::query("DELETE FROM comic_contributor_link WHERE id = ?").bind(&found.id).execute(&mut *conn).await?;
    Ok(envelope::ok_message(format!("{} {} removed.", found.role, found.muid)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roles_leave_out_the_creator() {
        assert!(!ROLES.contains(&"creator"));
        let body = Body::from_json(json!({"role": " editor"}).as_object().unwrap().clone());
        assert_eq!(role(&body), Err("\" editor\" is not a valid choice.".into()), "never trimmed");
    }

    #[test]
    fn the_filter_scopes_to_the_comic() {
        let w = filter("c1", Some("role=&search=x"));
        assert_eq!(w.sql(), "l.comic_id = ? AND (u.full_name LIKE ? OR l.contributor_type LIKE ?)");
        let w = filter("c1", Some("role=a&role=writer"));
        assert_eq!(w.args(), &[Arg::Str("c1".into()), Arg::Str("writer".into())], "the last role");
    }

    #[test]
    fn the_sort_key_is_role() {
        assert_eq!(SORT.order_by(Some("-role"), Some("l.id")).as_deref(), Some("l.contributor_type DESC, l.id ASC"));
        assert_eq!(SORT.order_by(Some("name"), Some("l.id")), None);
    }

    #[test]
    fn only_unique_violations_are_taken() {
        assert!(!is_taken(&sqlx::Error::RowNotFound));
    }
}

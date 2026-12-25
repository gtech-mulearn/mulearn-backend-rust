//! Departments (`DepartmentAPI`), for Admins:
//!
//! - `GET departments/`: paged `{id, title}`, searched and sorted by title,
//!   in id order by default.
//! - `POST departments/create/`: `{title}` (1 to 100 characters; W3-ORG-12:
//!   Django took a body `id`, blank too, and any title length). Errors in
//!   `response`, as Django's.
//! - `PUT departments/edit/{department_id}/`: the same body; errors in
//!   `response`.
//! - `DELETE departments/delete/{department_id}/`: refused while a
//!   membership or an organisation request names the department
//!   (W3-ORG-8: Django deleted every membership naming it, and answered 500
//!   while a request did).
//!
//! Django serves each method on both paths of a pair, so `POST departments/`,
//! `GET departments/create/`, `DELETE departments/edit/{id}/` and
//! `PUT departments/delete/{id}/` answer as their twins.
//!
//! An unknown id answers [`UNKNOWN`] (W3-ORG-13: Django answered 500). A
//! write locks its row; it and its audit row commit together (W3-ORG-26);
//! then the signup lists are read again.

use axum::Router;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, CharSpec, Errors};
use platform::in_use::{self, Use};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::Where;
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::trail::{self, About};
use crate::{ORGANISATION, OrgsState};

/// An unknown department id.
pub const UNKNOWN: &str = "Invalid department id";

/// `title` (the column's `VARCHAR(100)`).
pub const TITLE: CharSpec = CharSpec::text(100);

/// The audit rows' table.
const ENTITY: &str = "department";

/// What still names a department.
pub const USES: [Use; 2] = [
    Use { label: "memberships", table: "user_organization_link", column: "department_id" },
    Use { label: "organisation requests", table: "unverified_organization", column: "department_id" },
];

/// The list: sorted by title on request, id order by default.
pub const LIST: List = List {
    count_from: "FROM department d",
    select: "SELECT d.id, d.title FROM department d",
    sort: SortMap(&[("title", &["d.title"])]),
    tiebreak: "d.id",
    default_order: "d.id ASC",
};

/// A create done.
///
/// ```
/// assert_eq!(orgs::department::created("CSE"), "CSE created successfully");
/// ```
pub fn created(title: &str) -> String {
    format!("{title} created successfully")
}

/// An edit done, with the new title.
///
/// ```
/// assert_eq!(orgs::department::updated("CSE"), "CSE updated successfully");
/// ```
pub fn updated(title: &str) -> String {
    format!("{title} updated successfully")
}

/// A delete done.
///
/// ```
/// assert_eq!(orgs::department::deleted("CSE"), "CSE deleted successfully");
/// ```
pub fn deleted(title: &str) -> String {
    format!("{title} deleted successfully")
}

/// The department routes.
pub fn router() -> Router<OrgsState> {
    let d = format!("{ORGANISATION}/departments");
    Router::new()
        .route(&format!("{d}/"), get(list).post(create))
        .route(&format!("{d}/create/"), post(create).get(list))
        .route(&format!("{d}/edit/{{department_id}}/"), put(edit).delete(remove))
        .route(&format!("{d}/delete/{{department_id}}/"), delete(remove).put(edit))
}

/// `GET departments/`.
pub async fn list(State(st): State<OrgsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let raw = raw.as_deref();
    let mut w = Where::default();
    w.search(&["d.title"], PageQuery::parse(raw).search.as_deref());
    let page = LIST.fetch::<(String, String)>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(|(id, title)| json!({"id": id, "title": title})).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// The body's title, or its errors (in `response`).
fn title(body: &Body) -> ApiResult<String> {
    if let Some(errors) = body.shape_errors() {
        return Err(errors.into_response_error());
    }
    body.char("title", &TITLE, true).map(Option::unwrap_or_default).map_err(|message| {
        let mut errors = Errors::default();
        errors.add("title", message);
        errors.into_response_error()
    })
}

/// Department `id` and its title, locked until the transaction ends.
async fn lock(conn: &mut MySqlConnection, id: &str) -> ApiResult<(String, String)> {
    let row: Option<(String, String)> = sqlx::query_as("SELECT id, title FROM department WHERE id = ? FOR UPDATE")
        .bind(id)
        .fetch_optional(conn)
        .await?;
    row.ok_or_else(|| ApiError::bad(UNKNOWN))
}

/// One audit row about department `id`.
async fn record(
    conn: &mut MySqlConnection,
    action: Action,
    user: &AuthUser,
    id: &str,
    old: Option<&str>,
    new: Option<&str>,
) -> sqlx::Result<()> {
    let about = About { entity: ENTITY, id, subject: None };
    let title = |t: &str| json!({"title": t});
    trail::record(conn, action, user.id(), about, old.map(title), new.map(title)).await
}

/// `POST departments/create/`.
pub async fn create(
    State(st): State<OrgsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let title = title(&Body::parse(&headers, &bytes)?)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    let mut tx = st.core.pool.begin().await?;
    sqlx::query(
        "INSERT INTO department (id, title, updated_by, updated_at, created_by, created_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&title)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    record(&mut tx, Action::OrgCreate, &user, &id, None, Some(&title)).await?;
    tx.commit().await?;
    st.changed();
    Ok(envelope::ok_message(created(&title)))
}

/// `PUT departments/edit/{department_id}/`.
pub async fn edit(
    State(st): State<OrgsState>,
    user: AuthUser,
    Path(department_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let mut tx = st.core.pool.begin().await?;
    let (id, old) = lock(&mut tx, &department_id).await?;
    // Django found the row before it read the body.
    let title = title(&Body::parse(&headers, &bytes)?)?;
    sqlx::query("UPDATE department SET title = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(&title)
        .bind(user.id())
        .bind(now_micros())
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    if title != old {
        record(&mut tx, Action::OrgUpdate, &user, &id, Some(&old), Some(&title)).await?;
    }
    tx.commit().await?;
    st.changed();
    Ok(envelope::ok_message(updated(&title)))
}

/// `DELETE departments/delete/{department_id}/`.
pub async fn remove(
    State(st): State<OrgsState>,
    user: AuthUser,
    Path(department_id): Path<String>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let mut tx = st.core.pool.begin().await?;
    // The row lock makes a new membership naming it wait for the delete.
    let (id, title) = lock(&mut tx, &department_id).await?;
    let counts = in_use::count(&mut tx, &USES, &id).await?;
    if let Some(text) = in_use::refusal("department", &counts) {
        return Err(ApiError::bad(text));
    }
    sqlx::query("DELETE FROM department WHERE id = ?").bind(&id).execute(&mut *tx).await?;
    record(&mut tx, Action::OrgDelete, &user, &id, Some(&title), None).await?;
    tx.commit().await?;
    st.changed();
    Ok(envelope::ok_message(deleted(&title)))
}

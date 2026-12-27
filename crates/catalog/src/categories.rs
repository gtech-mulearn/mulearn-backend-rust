//! Categories (`api/dashboard/category/category_views.py`, `CategoryAPI`):
//! the labels events pick from.
//!
//! | Route (`dashboard/category/…`) | Methods | Access |
//! |---|---|---|
//! | `` (the prefix) | GET; POST | login; `catalog.create` |
//! | `{category_id}/` | GET; PUT, PATCH, DELETE | login; `catalog.edit`, `catalog.delete` |
//!
//! - Django's other four combinations (PUT, PATCH, DELETE on the prefix and
//!   POST on an id) answered 500 to every caller; they are not routed, so
//!   they answer 405 (W4-CAT-1).
//! - Errors keep Django's shape: the serializer's errors as the general
//!   message; an unknown id is 400 "Invalid Category id".
//! - A delete is refused while an event uses the category (W4-CAT-5: Django
//!   set the events' category to null). `entity_id` is stored as sent and
//!   never read, as in Django; names are not unique.
//! - Each write commits with its audit row.

use axum::Router;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::get;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors, NULL, REQUIRED, char_field};
use platform::in_use::{self, Use};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::Where;
use platform::time::{drf_datetime, now_micros};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::CatalogState;
use crate::trail::{self, About};

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/dashboard/category";

/// Django's answer to an unknown id.
pub const UNKNOWN: &str = "Invalid Category id";

/// The audit rows' table.
const ENTITY: &str = "categories";

/// `name`: the model's `CharField(max_length=255)`.
const NAME: CharSpec = CharSpec::text(255);
/// `description`: a `TextField(blank=True, null=True)`.
const DESCRIPTION: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };
/// `entity_id`: `CharField(max_length=36)`.
const ENTITY_ID: CharSpec = CharSpec::text(36);
/// `entity_type`'s one choice.
pub const ENTITY_TYPES: [&str; 1] = ["event"];

/// The list: Django's paginator with a name search and no sort keys, so
/// the rows come by id.
const LIST: List<'static> = List {
    count_from: "FROM categories c",
    select: "SELECT c.id, cu.full_name AS created_by, uu.full_name AS updated_by, c.name, c.description, c.entity_id,
                    c.entity_type, c.updated_at, c.created_at
               FROM categories c LEFT JOIN user cu ON cu.id = c.created_by LEFT JOIN user uu ON uu.id = c.updated_by",
    sort: SortMap(&[]),
    tiebreak: "c.id",
    default_order: "c.id ASC",
};

/// A row as `CategoryListSerializer` shows it: the users by full name.
#[derive(Debug, sqlx::FromRow, Serialize)]
struct Row {
    id: String,
    created_by: Option<String>,
    updated_by: Option<String>,
    name: String,
    description: Option<String>,
    entity_id: String,
    entity_type: String,
    #[serde(serialize_with = "datetime")]
    updated_at: Option<DateTime<Utc>>,
    #[serde(serialize_with = "datetime")]
    created_at: Option<DateTime<Utc>>,
}

/// A nullable `TIMESTAMP` (read in UTC, the session's zone) in DRF's
/// spelling.
#[expect(clippy::ref_option, reason = "serde's `serialize_with` passes the field by reference")]
fn datetime<S: serde::Serializer>(t: &Option<DateTime<Utc>>, s: S) -> Result<S::Ok, S::Error> {
    t.map(|t| drf_datetime(t.naive_utc())).serialize(s)
}

/// The fields a write may set (`CategoryCUDSerializer`), as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Fields {
    /// `name`.
    pub name: String,
    /// `description`.
    pub description: Option<String>,
    /// `entity_id`.
    pub entity_id: String,
    /// `entity_type`.
    pub entity_type: String,
}

/// `entity_type`'s `ChoiceField`.
///
/// ```
/// use catalog::categories::entity_type;
/// use serde_json::json;
/// assert_eq!(entity_type(&json!("event")), Ok("event".to_owned()));
/// assert_eq!(entity_type(&json!("Event")), Err("\"Event\" is not a valid choice.".to_owned()));
/// assert_eq!(entity_type(&json!(true)), Err("\"True\" is not a valid choice.".to_owned()));
/// assert_eq!(entity_type(&json!(null)), Err("This field may not be null.".to_owned()));
/// ```
pub fn entity_type(v: &Value) -> Result<String, String> {
    if v.is_null() {
        return Err(NULL.to_owned());
    }
    let text = platform::py::to_str(v);
    if ENTITY_TYPES.contains(&text.as_str()) { Ok(text) } else { Err(format!("\"{text}\" is not a valid choice.")) }
}

/// The body over `current` (empty for a create): every field required
/// unless `partial` (PATCH), each checked as its serializer field.
///
/// # Errors
/// The serializer's errors, field by field.
pub fn fields(body: &Body, current: &Fields, partial: bool) -> Result<Fields, Errors> {
    if let Some(errors) = body.shape_errors() {
        return Err(errors);
    }
    let mut errors = Errors::default();
    let mut next = current.clone();
    let mut text = |key: &str, spec: &CharSpec| -> Option<Option<String>> {
        let Some(v) = body.get(key) else {
            if !partial && !spec.allow_null {
                errors.add(key, REQUIRED);
            }
            return None;
        };
        char_field(v, spec).map_err(|message| errors.add(key, message)).ok()
    };
    if let Some(Some(name)) = text("name", &NAME) {
        next.name = name;
    }
    if let Some(description) = text("description", &DESCRIPTION) {
        next.description = description;
    }
    if let Some(Some(id)) = text("entity_id", &ENTITY_ID) {
        next.entity_id = id;
    }
    match body.get("entity_type").map(entity_type) {
        Some(Ok(kind)) => next.entity_type = kind,
        Some(Err(message)) => errors.add("entity_type", message),
        None if !partial => errors.add("entity_type", REQUIRED),
        None => {}
    }
    if errors.is_empty() { Ok(next) } else { Err(errors) }
}

/// `GET dashboard/category/`: Django's paged rows.
async fn list(State(st): State<CatalogState>, _user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut w = Where::default();
    w.search(&["c.name"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let page = LIST.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    Ok(paged::respond(&page.rows, &page.pagination))
}

/// `GET dashboard/category/{category_id}/`.
async fn one(State(st): State<CatalogState>, _user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let sql = format!("{} WHERE c.id = ?", LIST.select);
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&id).fetch_optional(&st.core.pool).await?;
    Ok(envelope::ok(&row.ok_or_else(|| ApiError::bad(UNKNOWN))?))
}

/// `POST dashboard/category/`: the new row's fields, without its id, as
/// Django answers.
async fn create(
    State(st): State<CatalogState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CatalogCreate).await?;
    let body = Body::parse(&headers, &bytes)?;
    let new = fields(&body, &Fields::default(), false).map_err(Errors::into_general_error)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    let mut tx = st.core.pool.begin().await?;
    sqlx::query(
        "INSERT INTO categories (id, name, description, entity_id, entity_type, created_by, created_at, updated_by, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&new.name)
    .bind(&new.description)
    .bind(&new.entity_id)
    .bind(&new.entity_type)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let about = About { entity: ENTITY, id: &id };
    trail::record(&mut tx, Action::CategoryCreate, user.id(), about, None, Some(json!(new))).await?;
    tx.commit().await?;
    Ok(envelope::ok_with(&Message::general("Category created successfully"), &new))
}

/// Category `id`'s writable fields, locked until the transaction ends.
async fn lock(conn: &mut MySqlConnection, id: &str) -> Result<Fields, ApiError> {
    let found: Option<Fields> =
        sqlx::query_as("SELECT name, description, entity_id, entity_type FROM categories WHERE id = ? FOR UPDATE")
            .bind(id)
            .fetch_optional(conn)
            .await?;
    found.ok_or_else(|| ApiError::bad(UNKNOWN))
}

/// `PUT` (every field) and `PATCH` (the fields sent) on an id.
async fn update(
    st: CatalogState,
    user: AuthUser,
    id: String,
    headers: HeaderMap,
    bytes: Bytes,
    partial: bool,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CatalogEdit).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let old = lock(&mut tx, &id).await?;
    let new = fields(&body, &old, partial).map_err(Errors::into_general_error)?;
    sqlx::query(
        "UPDATE categories SET name = ?, description = ?, entity_id = ?, entity_type = ?, updated_by = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(&new.name)
    .bind(&new.description)
    .bind(&new.entity_id)
    .bind(&new.entity_type)
    .bind(user.id())
    .bind(now_micros())
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    if let Some((before, after)) = trail::changes(&json!(old), &json!(new)) {
        let about = About { entity: ENTITY, id: &id };
        trail::record(&mut tx, Action::CategoryUpdate, user.id(), about, Some(before), Some(after)).await?;
    }
    tx.commit().await?;
    Ok(envelope::ok_with(&Message::general("Category updated successfully"), &new))
}

/// `PUT dashboard/category/{category_id}/`.
async fn put(
    State(st): State<CatalogState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    update(st, user, id, headers, bytes, false).await
}

/// `PATCH dashboard/category/{category_id}/`.
async fn patch(
    State(st): State<CatalogState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    update(st, user, id, headers, bytes, true).await
}

/// What uses a category: events (W4-CAT-5).
const USES: [Use; 1] = [Use { label: "events", table: "events", column: "category_id" }];

/// The refusal of a delete while events use the category, or `None`.
///
/// ```
/// use catalog::categories::in_use_refusal;
/// assert_eq!(in_use_refusal(&[("events", 0)]), None);
/// assert_eq!(
///     in_use_refusal(&[("events", 3)]).as_deref(),
///     Some("This category is in use (events: 3) and cannot be deleted.")
/// );
/// ```
pub fn in_use_refusal(counts: &[(&str, i64)]) -> Option<String> {
    in_use::refusal("category", counts)
}

/// `DELETE dashboard/category/{category_id}/`: refused while in use.
async fn remove(State(st): State<CatalogState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CatalogDelete).await?;
    let mut tx = st.core.pool.begin().await?;
    // The row lock makes an event that picks the category (a foreign key)
    // wait for this delete.
    let old = lock(&mut tx, &id).await?;
    if let Some(text) = in_use_refusal(&in_use::count(&mut tx, &USES, &id).await?) {
        return Err(ApiError::bad(text));
    }
    sqlx::query("DELETE FROM categories WHERE id = ?").bind(&id).execute(&mut *tx).await?;
    let about = About { entity: ENTITY, id: &id };
    trail::record(&mut tx, Action::CategoryDelete, user.id(), about, Some(json!(old)), None).await?;
    tx.commit().await?;
    Ok(envelope::ok_message("Category deleted successfully"))
}

/// The category routes: only the combinations Django answers.
pub fn router() -> Router<CatalogState> {
    Router::new()
        .route(&format!("{PREFIX}/"), get(list).post(create))
        .route(&format!("{PREFIX}/{{category_id}}/"), get(one).put(put).patch(patch).delete(remove))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: Value) -> Body {
        let Value::Object(map) = v else { panic!("a test body is an object") };
        Body::from_json(map)
    }

    fn current() -> Fields {
        Fields { name: "Old".into(), description: Some("d".into()), entity_id: "e".into(), entity_type: "event".into() }
    }

    #[test]
    fn a_full_write_needs_every_field_but_the_description() {
        let e = fields(&body(json!({})), &Fields::default(), false).unwrap_err();
        assert_eq!(Value::Object(e.0), json!({"name": [REQUIRED], "entity_id": [REQUIRED], "entity_type": [REQUIRED]}));
        let ok =
            fields(&body(json!({"name": " N ", "entity_id": "x", "entity_type": "event"})), &current(), false).unwrap();
        assert_eq!(ok, Fields { name: "N".into(), entity_id: "x".into(), ..current() });
    }

    #[test]
    fn a_patch_changes_only_what_it_sends_and_may_clear_the_description() {
        assert_eq!(fields(&body(json!({})), &current(), true).unwrap(), current());
        let cleared = fields(&body(json!({"description": null})), &current(), true).unwrap();
        assert_eq!(cleared, Fields { description: None, ..current() });
        let blank = fields(&body(json!({"description": "  "})), &current(), true).unwrap();
        assert_eq!(blank.description.as_deref(), Some(""));
    }

    #[test]
    fn each_field_reports_its_own_error() {
        let sent = json!({"name": "", "entity_id": "x".repeat(37), "entity_type": "task"});
        let e = fields(&body(sent), &current(), true).unwrap_err();
        assert_eq!(
            Value::Object(e.0),
            json!({
                "name": ["This field may not be blank."],
                "entity_id": ["Ensure this field has no more than 36 characters."],
                "entity_type": ["\"task\" is not a valid choice."],
            })
        );
    }

    #[test]
    fn a_row_serializes_in_the_list_serializers_order() {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).and_then(|d| d.and_hms_opt(3, 4, 5)).map(|t| t.and_utc());
        let row = Row {
            id: "i".into(),
            created_by: Some("C".into()),
            updated_by: None,
            name: "n".into(),
            description: None,
            entity_id: "e".into(),
            entity_type: "event".into(),
            updated_at: t,
            created_at: None,
        };
        let text = serde_json::to_string(&row).unwrap();
        assert_eq!(
            text,
            r#"{"id":"i","created_by":"C","updated_by":null,"name":"n","description":null,"entity_id":"e","entity_type":"event","updated_at":"2026-01-02T03:04:05Z","created_at":null}"#
        );
    }
}

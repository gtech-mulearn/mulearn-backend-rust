//! Task channels (`api/dashboard/channels/channel_views.py`,
//! `ChannelCRUDAPI`): the Discord channels a task's hashtag is accepted in.
//!
//! | Route (`dashboard/channels/…`) | Methods | Access |
//! |---|---|---|
//! | `` (the prefix) | GET; POST | login; `catalog.create` |
//! | `{channel_id}/` | PUT, DELETE | `catalog.edit`, `catalog.delete` |
//!
//! - Django's other four combinations (PUT and DELETE on the prefix, GET
//!   and POST on an id) answered 500; they are not routed, so they answer
//!   405 (W4-CAT-1).
//! - `discord_id` must be a Discord snowflake, 17 to 20 digits, on create
//!   and edit (W4-CAT-3: Django took any 36 characters, and the dashboard's
//!   edit wrote the row's UUID there, which breaks the bot's `int()`).
//! - A delete is refused while a task uses the channel, with the count
//!   (W4-CAT-2: Django's cascade deleted those tasks and their karma, μCoin
//!   and voucher logs).
//! - Errors keep Django's shapes: the create's in `message.general`, the
//!   edit's in `message`; an unknown id is 400 "Invalid channels id".
//! - Each write commits with its audit row. The bot also inserts channel
//!   rows itself; nothing here caches them.

use axum::Router;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::{get, put};
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors, REQUIRED, char_field};
use platform::in_use::{self, Use};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::Where;
use platform::time::{drf_datetime, now_micros};
use platform::user_fields::duplicate_key;
use serde::Serialize;
use serde_json::json;
use sqlx::MySqlConnection;

use crate::CatalogState;
use crate::trail::{self, About};

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/dashboard/channels";

/// Django's answer to an unknown id.
pub const UNKNOWN: &str = "Invalid channels id";

/// The audit rows' table.
const ENTITY: &str = "channel";

/// `name`: `CharField(max_length=75, unique=True)`.
const NAME: CharSpec = CharSpec::text(75);
/// `discord_id`: `CharField(max_length=36)`.
const DISCORD_ID: CharSpec = CharSpec::text(36);

/// `UniqueValidator`'s text for the name.
pub const NAME_TAKEN: &str = "channel with this name already exists.";

/// The error for a `discord_id` that is not a snowflake (W4-CAT-3).
pub const NOT_SNOWFLAKE: &str = "Must be a Discord channel id: 17 to 20 digits.";

/// The list: Django's paginator searching id, name and Discord id, no sort
/// keys, so the rows come by id.
const LIST: List<'static> = List {
    count_from: "FROM channel c",
    select: "SELECT c.id, cu.full_name AS created_by, uu.full_name AS updated_by, c.name, c.discord_id, c.updated_at,
                    c.created_at
               FROM channel c LEFT JOIN user cu ON cu.id = c.created_by LEFT JOIN user uu ON uu.id = c.updated_by",
    sort: SortMap(&[]),
    tiebreak: "c.id",
    default_order: "c.id ASC",
};

/// A row as `ChannelListSerializer` shows it: the users by full name.
#[derive(Debug, sqlx::FromRow, Serialize)]
struct Row {
    id: String,
    created_by: Option<String>,
    updated_by: Option<String>,
    name: String,
    discord_id: String,
    #[serde(serialize_with = "datetime")]
    updated_at: NaiveDateTime,
    #[serde(serialize_with = "datetime")]
    created_at: NaiveDateTime,
}

/// A timestamp in DRF's spelling.
fn datetime<S: serde::Serializer>(t: &NaiveDateTime, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&drf_datetime(*t))
}

/// A channel's writable fields (`ChannelCUDSerializer`), as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Fields {
    /// `name`.
    pub name: String,
    /// `discord_id`.
    pub discord_id: String,
}

/// Whether `id` is a Discord snowflake: 17 to 20 ASCII digits.
///
/// ```
/// use catalog::channels::is_snowflake;
/// assert!(is_snowflake("12345678901234567"));
/// assert!(is_snowflake("12345678901234567890"));
/// assert!(!is_snowflake("1234567890123456"));
/// assert!(!is_snowflake("123456789012345678901"));
/// assert!(!is_snowflake("1959b9ef-58d0-4674-b34d-e73d60c290d0"));
/// assert!(!is_snowflake("１２３４５６７８９０１２３４５６７"));
/// ```
pub fn is_snowflake(id: &str) -> bool {
    (17..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

/// The body over `current` (empty for a create; the edit is partial),
/// before the name's uniqueness, which needs the database.
///
/// # Errors
/// The serializer's errors, field by field.
pub fn fields(body: &Body, current: &Fields, partial: bool) -> Result<Fields, Errors> {
    if let Some(errors) = body.shape_errors() {
        return Err(errors);
    }
    let mut errors = Errors::default();
    let mut next = current.clone();
    for (key, spec) in [("name", &NAME), ("discord_id", &DISCORD_ID)] {
        let Some(v) = body.get(key) else {
            if !partial {
                errors.add(key, REQUIRED);
            }
            continue;
        };
        match char_field(v, spec) {
            Err(message) => errors.add(key, message),
            Ok(None) => {}
            Ok(Some(value)) if key == "discord_id" && !is_snowflake(&value) => errors.add(key, NOT_SNOWFLAKE),
            Ok(Some(value)) if key == "name" => next.name = value,
            Ok(Some(value)) => next.discord_id = value,
        }
    }
    if errors.is_empty() { Ok(next) } else { Err(errors) }
}

/// Whether another channel (not `except`) has `name`, compared as the
/// unique index compares it.
async fn name_taken(conn: &mut MySqlConnection, name: &str, except: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM channel WHERE name = ? AND id <> ?)")
        .bind(name)
        .bind(except)
        .fetch_one(conn)
        .await
}

/// The name's `UniqueValidator` error.
fn taken_errors() -> Errors {
    let mut e = Errors::default();
    e.add("name", NAME_TAKEN);
    e
}

/// A clash on the name's unique index that slipped past the check, as the
/// validator's error; any other error unchanged.
fn clash(err: sqlx::Error, into: fn(Errors) -> ApiError) -> ApiError {
    let named = err.as_database_error().and_then(|e| duplicate_key(e.message())) == Some("name");
    if named { into(taken_errors()) } else { err.into() }
}

/// `GET dashboard/channels/`: Django's paged rows.
async fn list(State(st): State<CatalogState>, _user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut w = Where::default();
    w.search(&["c.id", "c.name", "c.discord_id"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let page = LIST.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    Ok(paged::respond(&page.rows, &page.pagination))
}

/// `POST dashboard/channels/`: "<name> Channel created successfully" with
/// `{name, discord_id}`, the name as sent (Django read `request.data`).
async fn create(
    State(st): State<CatalogState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CatalogCreate).await?;
    let body = Body::parse(&headers, &bytes)?;
    let new = fields(&body, &Fields::default(), false).map_err(Errors::into_general_error)?;
    let mut tx = st.core.pool.begin().await?;
    if name_taken(&mut tx, &new.name, "").await? {
        return Err(taken_errors().into_general_error());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO channel (id, name, discord_id, created_by, created_at, updated_by, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&new.name)
    .bind(&new.discord_id)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(|e| clash(e, Errors::into_general_error))?;
    let about = About { entity: ENTITY, id: &id };
    trail::record(&mut tx, Action::ChannelCreate, user.id(), about, None, Some(json!(new))).await?;
    tx.commit().await?;
    let sent = body.get("name").map(platform::py::to_str).unwrap_or_default();
    Ok(envelope::ok_with(&Message::general(format!("{sent} Channel created successfully")), &new))
}

/// Channel `id`'s writable fields, locked until the transaction ends.
async fn lock(conn: &mut MySqlConnection, id: &str) -> Result<Fields, ApiError> {
    let found: Option<Fields> = sqlx::query_as("SELECT name, discord_id FROM channel WHERE id = ? FOR UPDATE")
        .bind(id)
        .fetch_optional(conn)
        .await?;
    found.ok_or_else(|| ApiError::bad(UNKNOWN))
}

/// `PUT dashboard/channels/{channel_id}/`: the fields sent;
/// "<new name> Edited Successfully".
async fn edit(
    State(st): State<CatalogState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CatalogEdit).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let old = lock(&mut tx, &id).await?;
    let new = fields(&body, &old, true).map_err(Errors::into_message_error)?;
    if body.get("name").is_some() && name_taken(&mut tx, &new.name, &id).await? {
        return Err(taken_errors().into_message_error());
    }
    sqlx::query("UPDATE channel SET name = ?, discord_id = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(&new.name)
        .bind(&new.discord_id)
        .bind(user.id())
        .bind(now_micros())
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| clash(e, Errors::into_message_error))?;
    if let Some((before, after)) = trail::changes(&json!(old), &json!(new)) {
        let about = About { entity: ENTITY, id: &id };
        trail::record(&mut tx, Action::ChannelUpdate, user.id(), about, Some(before), Some(after)).await?;
    }
    tx.commit().await?;
    Ok(envelope::ok_message(format!("{} Edited Successfully", new.name)))
}

/// What uses a channel: tasks, deleted ones too (their rows still hold
/// the karma logs a cascade would remove).
const USES: [Use; 1] = [Use { label: "tasks", table: "task_list", column: "channel_id" }];

/// The refusal of a delete while tasks use the channel, or `None`.
///
/// ```
/// use catalog::channels::in_use_refusal;
/// assert_eq!(in_use_refusal(&[("tasks", 0)]), None);
/// assert_eq!(
///     in_use_refusal(&[("tasks", 4)]).as_deref(),
///     Some("This channel is in use (tasks: 4) and cannot be deleted.")
/// );
/// ```
pub fn in_use_refusal(counts: &[(&str, i64)]) -> Option<String> {
    in_use::refusal("channel", counts)
}

/// `DELETE dashboard/channels/{channel_id}/`: refused while in use.
async fn remove(State(st): State<CatalogState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CatalogDelete).await?;
    let mut tx = st.core.pool.begin().await?;
    // The row lock makes a task that picks the channel (a foreign key) wait
    // for this delete.
    let old = lock(&mut tx, &id).await?;
    if let Some(text) = in_use_refusal(&in_use::count(&mut tx, &USES, &id).await?) {
        return Err(ApiError::bad(text));
    }
    sqlx::query("DELETE FROM channel WHERE id = ?").bind(&id).execute(&mut *tx).await?;
    let about = About { entity: ENTITY, id: &id };
    trail::record(&mut tx, Action::ChannelDelete, user.id(), about, Some(json!(old)), None).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(format!("{} Deleted Successfully", old.name)))
}

/// The channel routes: only the combinations Django answers.
pub fn router() -> Router<CatalogState> {
    Router::new()
        .route(&format!("{PREFIX}/"), get(list).post(create))
        .route(&format!("{PREFIX}/{{channel_id}}/"), put(edit).delete(remove))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn body(v: Value) -> Body {
        let Value::Object(map) = v else { panic!("a test body is an object") };
        Body::from_json(map)
    }

    const SNOWFLAKE: &str = "123456789012345678";

    #[test]
    fn a_create_needs_both_fields_and_a_snowflake() {
        let e = fields(&body(json!({})), &Fields::default(), false).unwrap_err();
        assert_eq!(Value::Object(e.0), json!({"name": [REQUIRED], "discord_id": [REQUIRED]}));
        let e = fields(&body(json!({"name": "n", "discord_id": "abc"})), &Fields::default(), false).unwrap_err();
        assert_eq!(Value::Object(e.0), json!({"discord_id": [NOT_SNOWFLAKE]}));
        let ok =
            fields(&body(json!({"name": " n ", "discord_id": format!(" {SNOWFLAKE} ")})), &Fields::default(), false);
        assert_eq!(ok.unwrap(), Fields { name: "n".into(), discord_id: SNOWFLAKE.into() });
    }

    #[test]
    fn an_edit_changes_only_what_it_sends_and_checks_the_serializer_first() {
        let current = Fields { name: "old".into(), discord_id: SNOWFLAKE.into() };
        assert_eq!(fields(&body(json!({})), &current, true).unwrap(), current);
        let renamed = fields(&body(json!({"name": "new"})), &current, true).unwrap();
        assert_eq!(renamed, Fields { name: "new".into(), ..current.clone() });
        let e = fields(&body(json!({"name": "", "discord_id": "x".repeat(37)})), &current, true).unwrap_err();
        assert_eq!(
            Value::Object(e.0),
            json!({"name": ["This field may not be blank."], "discord_id": ["Ensure this field has no more than 36 characters."]})
        );
        let numeric = fields(&body(json!({"discord_id": 123_456_789_012_345_678_u64})), &current, true).unwrap();
        assert_eq!(numeric.discord_id, SNOWFLAKE);
    }

    #[test]
    fn a_row_serializes_in_the_list_serializers_order() {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).and_then(|d| d.and_hms_opt(3, 4, 5)).unwrap();
        let row = Row {
            id: "i".into(),
            created_by: None,
            updated_by: Some("U".into()),
            name: "n".into(),
            discord_id: SNOWFLAKE.into(),
            updated_at: t,
            created_at: t,
        };
        assert_eq!(
            serde_json::to_string(&row).unwrap(),
            format!(
                r#"{{"id":"i","created_by":null,"updated_by":"U","name":"n","discord_id":"{SNOWFLAKE}","updated_at":"2026-01-02T03:04:05Z","created_at":"2026-01-02T03:04:05Z"}}"#
            )
        );
        assert_eq!(taken_errors().0["name"], json!([NAME_TAKEN]));
    }
}

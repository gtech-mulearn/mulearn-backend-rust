//! `POST dashboard/location/{level}/`, `PATCH` and `DELETE {level}/{id}/`.
//!
//! - The body is JSON or a form (W1-B4: Django failed on forms). `label` is
//!   the name, at most 75 characters; below countries, the parent level's
//!   field (`country`, `state`, `zone`) is the parent's id, with DRF's
//!   `PrimaryKeyRelatedField` messages. A country's name is unique (W1-B47:
//!   Django sent a long name to MySQL, a 500, and saved a second country of
//!   the same name though the model marks the name unique).
//! - `created_by` and `updated_by` come from the token only (W1-B5: Django's
//!   PATCH took `created_by` from the body).
//! - An unknown id is 400 "{Level} not found" (W1-B3: Django answered 500).
//! - DELETE is refused while any row refers to the location
//!   ([ADR 0023](../../../../docs/adr/0023-location-delete-refused-while-in-use.md),
//!   W1-B6: Django cascaded into organisations and users).
//! - After a write the dropdowns are dropped here and in Django's cache, on a
//!   best-effort basis, after the commit (W1-B7: Django's cache outage
//!   turned a committed write into a 500).

use axum::http::HeaderMap;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors, REQUIRED, primary_key_field};
use platform::permission::Permission;
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::json;
use sqlx::{MySqlConnection, Row as _};

use super::Level;
use crate::CatalogState;

/// The `name` column.
const LABEL: CharSpec = CharSpec::text(75);

/// Django's keys for the three dropdowns (`location_views.py`).
const DJANGO_KEYS: [&str; 3] = ["location_countries_list", "location_states_list", "location_zones_list"];

/// A validated body. `None` keeps the value on an edit.
struct Input {
    label: Option<String>,
    parent: Option<String>,
}

/// The locked row of an edit or delete.
#[derive(sqlx::FromRow)]
struct Current {
    id: String,
    name: String,
    parent: Option<String>,
    created_by: String,
}

/// Country names are unique, but the table has no unique index (W1-B47):
/// a country write first locks every country row, in id order, so two
/// writes cannot both pass the name check. The table is small and its
/// writes rare. Other levels take no such lock.
async fn lock_names(conn: &mut MySqlConnection, level: Level) -> sqlx::Result<()> {
    if level == Level::Country {
        sqlx::query("SELECT id FROM country ORDER BY id FOR UPDATE").execute(conn).await?;
    }
    Ok(())
}

/// The create or edit serializer: field rules in declared order, errors as
/// `general: [{field: [message]}]` (`general_message=serializer.errors`).
/// `editing` is the edited row's id; an edit needs no field. Runs in the
/// write's transaction: the parent found stays locked until the commit, so a
/// delete of it waits and then refuses.
async fn validate(conn: &mut MySqlConnection, body: &Body, level: Level, editing: Option<&str>) -> ApiResult<Input> {
    if let Some(errors) = body.shape_errors() {
        return Err(errors.into_general_error());
    }
    let required = editing.is_none();
    let mut errors = Errors::default();
    let label = body.char("label", &LABEL, required).unwrap_or_else(|message| {
        errors.add("label", message);
        None
    });
    if let (Level::Country, Some(name)) = (level, &label) {
        let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM country WHERE name = ? AND id <> ?)")
            .bind(name)
            .bind(editing.unwrap_or_default())
            .fetch_one(&mut *conn)
            .await?;
        if taken {
            errors.add("label", "country with this name already exists.");
        }
    }
    let mut parent = None;
    if let Some(above) = level.parent() {
        match body.get(above.table()) {
            None if required => errors.add(above.table(), REQUIRED),
            None => {}
            Some(value) => match primary_key_field(&mut *conn, above.table(), value, false).await? {
                Ok(id) => parent = id,
                Err(message) => errors.add(above.table(), message),
            },
        }
    }
    if errors.is_empty() { Ok(Input { label, parent }) } else { Err(errors.into_general_error()) }
}

/// The saved row as the create/edit serializer writes it.
struct Saved<'a> {
    level: Level,
    label: &'a str,
    parent: Option<&'a str>,
    created_by: &'a str,
    updated_by: &'a str,
}

impl Serialize for Saved<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("label", self.label)?;
        match self.level.parent() {
            // `CountryCreateEditSerializer.Meta.fields`.
            None => {
                m.serialize_entry("updated_by", self.updated_by)?;
                m.serialize_entry("created_by", self.created_by)?;
            }
            Some(above) => {
                m.serialize_entry(above.table(), &self.parent)?;
                m.serialize_entry("created_by", self.created_by)?;
                m.serialize_entry("updated_by", self.updated_by)?;
            }
        }
        m.end()
    }
}

fn not_found(level: Level) -> ApiError {
    ApiError::bad(format!("{} not found", level.entity()))
}

/// Drops the dropdowns here and in Django's cache. Best effort, after commit.
async fn after_write(st: &CatalogState) {
    st.dropdowns.invalidate();
    st.core.django_cache.delete(&DJANGO_KEYS).await;
}

/// `POST dashboard/location/{level}/`.
pub async fn create(
    st: &CatalogState,
    user: &AuthUser,
    headers: &HeaderMap,
    bytes: &[u8],
    level: Level,
) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::LocationCreate).await?;
    let body = Body::parse(headers, bytes)?;
    let mut tx = st.core.pool.begin().await?;
    lock_names(&mut tx, level).await?;
    let input = validate(&mut tx, &body, level, None).await?;
    let label = input.label.unwrap_or_default();
    let mut insert = sqlx::query(sqlx::AssertSqlSafe(level.sql().insert.as_str()))
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&label);
    if level.parent().is_some() {
        insert = insert.bind(&input.parent);
    }
    insert.bind(user.id()).bind(user.id()).execute(&mut *tx).await?;
    tx.commit().await?;
    after_write(st).await;
    let saved =
        Saved { level, label: &label, parent: input.parent.as_deref(), created_by: user.id(), updated_by: user.id() };
    Ok(envelope::ok(&saved))
}

/// `PATCH dashboard/location/{level}/{id}/`.
pub async fn edit(
    st: &CatalogState,
    user: &AuthUser,
    id: &str,
    headers: &HeaderMap,
    bytes: &[u8],
    level: Level,
) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::LocationEdit).await?;
    let body = Body::parse(headers, bytes)?;
    let mut tx = st.core.pool.begin().await?;
    lock_names(&mut tx, level).await?;
    let current: Current = sqlx::query_as(sqlx::AssertSqlSafe(level.sql().lock.as_str()))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| not_found(level))?;
    let input = validate(&mut tx, &body, level, Some(&current.id)).await?;
    let mut update = sqlx::query(sqlx::AssertSqlSafe(level.sql().update.as_str())).bind(&input.label);
    if level.parent().is_some() {
        update = update.bind(&input.parent);
    }
    update.bind(user.id()).bind(&current.id).execute(&mut *tx).await?;
    tx.commit().await?;
    after_write(st).await;
    let saved = Saved {
        level,
        label: input.label.as_deref().unwrap_or(&current.name),
        parent: input.parent.as_deref().or(current.parent.as_deref()),
        created_by: &current.created_by,
        updated_by: user.id(),
    };
    Ok(envelope::ok(&saved))
}

/// `DELETE dashboard/location/{level}/{id}/`: refused while in use.
pub async fn remove(st: &CatalogState, user: &AuthUser, id: &str, level: Level) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::LocationDelete).await?;
    let sql = level.sql();
    let mut tx = st.core.pool.begin().await?;
    // The row lock makes an insert that refers to it wait for the delete, so
    // nothing starts using the row between the count and the delete.
    let current: Current = sqlx::query_as(sqlx::AssertSqlSafe(sql.lock.as_str()))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| not_found(level))?;
    let mut count = sqlx::query(sqlx::AssertSqlSafe(sql.uses.as_str()));
    for _ in level.references() {
        count = count.bind(&current.id);
    }
    let row = count.fetch_one(&mut *tx).await?;
    let mut used = Vec::new();
    for (i, reference) in level.references().iter().enumerate() {
        let n: i64 = row.try_get(i)?;
        if n > 0 {
            used.push(format!("{}: {n}", reference.label));
        }
    }
    if !used.is_empty() {
        let text = format!("This {} is in use ({}) and cannot be deleted.", level.table(), used.join(", "));
        return Err(ApiError::bad(text));
    }
    sqlx::query(sqlx::AssertSqlSafe(sql.delete.as_str())).bind(&current.id).execute(&mut *tx).await?;
    tx.commit().await?;
    after_write(st).await;
    Ok(envelope::ok_with(&Message::general(format!("{} deleted successfully", level.entity())), &json!({})))
}

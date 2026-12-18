//! `GET dashboard/location/{level}/` and `{level}/{id}/`: the paged list and
//! one row, each row with its ancestors' names and its users' names.
//!
//! - `search` matches the name, the ancestors Django searched
//!   ([`Level`]'s `searched`) and both users' names; `sortBy` takes the
//!   view's `sort_fields`, then the id. Without `sortBy` the list is by id,
//!   as Django's paginator orders it; an unknown key does the same (Django
//!   left that list unordered).
//! - The one-row route answers Django's `_single_record_response`: the row
//!   or none, `count` 0 or 1, `totalPages` 1 or 0.

use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged;
use platform::pagination::{PageQuery, Pagination};
use platform::permission::Permission;
use platform::search::any_contains;
use platform::time::drf_datetime;
use serde::ser::{Serialize, SerializeMap, Serializer};

use super::Level;
use crate::CatalogState;
use axum::response::Response;

/// One location with the names around it.
#[derive(Debug, sqlx::FromRow)]
pub struct Row {
    label: String,
    value: String,
    #[sqlx(default)]
    country: Option<String>,
    #[sqlx(default)]
    state: Option<String>,
    #[sqlx(default)]
    zone: Option<String>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
    created_by: Option<String>,
    updated_by: Option<String>,
}

impl Row {
    fn name_of(&self, level: Level) -> Option<&str> {
        match level {
            Level::Country => self.country.as_deref(),
            Level::State => self.state.as_deref(),
            Level::Zone => self.zone.as_deref(),
            Level::District => None,
        }
    }
}

/// A row as the level's retrieval serializer writes it: `label`, `value`,
/// the ancestors top first, then the dates and the users' names.
struct Item<'a> {
    level: Level,
    row: &'a Row,
}

impl Serialize for Item<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let r = self.row;
        let mut m = s.serialize_map(Some(6 + self.level.ancestors().len()))?;
        m.serialize_entry("label", &r.label)?;
        m.serialize_entry("value", &r.value)?;
        for &above in self.level.ancestors() {
            m.serialize_entry(above.table(), &r.name_of(above))?;
        }
        m.serialize_entry("created_at", &drf_datetime(r.created_at))?;
        m.serialize_entry("updated_at", &drf_datetime(r.updated_at))?;
        m.serialize_entry("created_by", &r.created_by)?;
        m.serialize_entry("updated_by", &r.updated_by)?;
        m.end()
    }
}

fn items(level: Level, rows: &[Row]) -> Vec<Item<'_>> {
    rows.iter().map(|row| Item { level, row }).collect()
}

/// `GET dashboard/location/{level}/`.
pub async fn list(st: &CatalogState, user: &AuthUser, raw: Option<&str>, level: Level) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::LocationRead).await?;
    let (filter, args) = match PageQuery::parse(raw).search {
        Some(text) => {
            let columns: Vec<&str> = level.sql().searched.iter().map(String::as_str).collect();
            any_contains(&columns, &text)
        }
        None => ("TRUE".to_owned(), Vec::new()),
    };
    let page = level.list().fetch::<Row>(&st.core.pool, raw, &filter, &args).await?;
    Ok(paged::respond(&items(level, &page.rows), &page.pagination))
}

/// `GET dashboard/location/{level}/{id}/`.
pub async fn one(st: &CatalogState, user: &AuthUser, id: &str, level: Level) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::LocationRead).await?;
    let row: Option<Row> =
        sqlx::query_as(sqlx::AssertSqlSafe(level.sql().one.as_str())).bind(id).fetch_optional(&st.core.pool).await?;
    let rows: Vec<Row> = row.into_iter().collect();
    let pagination =
        Pagination { count: rows.len(), total_pages: rows.len(), is_next: false, is_prev: false, next_page: None };
    Ok(paged::respond(&items(level, &rows), &pagination))
}

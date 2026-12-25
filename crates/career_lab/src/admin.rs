//! `GET`/`POST hiring/` (`HiringAPI`), `GET`/`PUT`/`DELETE hiring/{id}/`
//! (`HiringDetailAPI`) and `GET hiring/csv/` (`HiringCSVAPI.get`).
//!
//! The list takes the public lists' filters, `search` and `sortBy`, newest
//! posting first; each post has every `HiringSerializer` field
//! ([`Period::All`]). A `PUT` is partial, as Django's. A delete removes the
//! row. The export streams every post the filters keep (no `search`), in
//! id order, with a fixed header of the serializer's fields (W4-CAR-1:
//! Django built the file in memory, read two names per post, and dropped
//! the `created_by` and `updated_by` columns when no post had one).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::Utc;
use platform::auth::AuthUser;
use platform::csv_export::{self, Keyset, Page, Pages};
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_message, ok_with};
use platform::form::{Body, Errors};
use platform::paged;
use platform::permission::Permission;
use platform::time::now_micros;
use serde_json::Value;
use site::careers::{self, HiringRow, Period};
use sqlx::{MySqlConnection, MySqlPool};

use crate::CareerLabState;
use crate::form::{self, Cell, Columns};

/// An unknown post (body code 404).
pub const NOT_FOUND: &str = "Hiring posting not found.";

/// The export's columns: `HiringSerializer`'s fields.
pub const HEADER: [&str; 17] = [
    "id",
    "posted_date",
    "role",
    "organization",
    "title",
    "location",
    "lastdate",
    "applylink",
    "jdlink",
    "duration",
    "remuneration",
    "vacancies",
    "extracontent",
    "created_by",
    "created_at",
    "updated_by",
    "updated_at",
];

/// Adds `cells` to `q` in order.
pub fn bind<'q>(
    mut q: sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments>,
    cells: &'q [(&'static str, Cell)],
) -> sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments> {
    for (_, cell) in cells {
        q = match cell {
            Cell::Text(v) => q.bind(v.as_deref()),
            Cell::Date(v) => q.bind(*v),
            Cell::Int(v) => q.bind(*v),
        };
    }
    q
}

/// Post `id` as the serializer writes it.
async fn one(conn: &mut MySqlConnection, id: &str) -> ApiResult<Value> {
    let sql = format!("{} WHERE h.id = ?", careers::SELECT);
    let row: HiringRow = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    Ok(careers::item(&row, Period::All))
}

/// `GET hiring/`.
pub async fn list(State(st): State<CareerLabState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CareerLabManage).await?;
    let raw = raw.as_deref();
    let w = careers::conditions(Period::All, raw, Utc::now().date_naive());
    let page = careers::LIST.fetch::<HiringRow>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(|h| careers::item(h, Period::All)).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// Inserts post `id` with `cells`, by `by`.
pub async fn insert(conn: &mut MySqlConnection, id: &str, cells: &Columns, by: &str) -> sqlx::Result<()> {
    let names: Vec<&str> = cells.iter().map(|(c, _)| *c).collect();
    let sql = format!(
        "INSERT INTO hiring (id, {}created_by_id, updated_by_id, created_at, updated_at) VALUES (?, {}?, ?, ?, ?)",
        names.iter().fold(String::new(), |mut out, n| {
            out.push_str(n);
            out.push_str(", ");
            out
        }),
        "?, ".repeat(names.len())
    );
    let now = now_micros();
    bind(sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id), cells)
        .bind(by)
        .bind(by)
        .bind(now)
        .bind(now)
        .execute(conn)
        .await?;
    Ok(())
}

/// `POST hiring/`.
pub async fn create(
    State(st): State<CareerLabState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CareerLabManage).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let cells = form::check(&body, true).map_err(Errors::into_message_error)?;
    let id = uuid::Uuid::new_v4().to_string();
    let mut conn = st.core.pool.acquire().await?;
    insert(&mut conn, &id, &cells, user.id()).await?;
    let item = one(&mut conn, &id).await?;
    Ok(ok_with(&Message::general("Hiring posting created successfully."), &item))
}

/// `GET hiring/{id}/`.
pub async fn detail(State(st): State<CareerLabState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CareerLabManage).await?;
    let mut conn = st.core.pool.acquire().await?;
    Ok(ok(&one(&mut conn, &id).await?))
}

/// `PUT hiring/{id}/`: a partial edit.
pub async fn update(
    State(st): State<CareerLabState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CareerLabManage).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM hiring WHERE id = ? FOR UPDATE").bind(&id).fetch_optional(&mut *tx).await?;
    if found.is_none() {
        return Err(ApiError::coded(404, NOT_FOUND));
    }
    let cells = form::check(&body, false).map_err(Errors::into_message_error)?;
    let sets = cells.iter().fold(String::new(), |mut out, (c, _)| {
        out.push_str(c);
        out.push_str(" = ?, ");
        out
    });
    let sql = format!("UPDATE hiring SET {sets}updated_by_id = ?, updated_at = ? WHERE id = ?");
    bind(sqlx::query(sqlx::AssertSqlSafe(sql)), &cells)
        .bind(user.id())
        .bind(now_micros())
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    let item = one(&mut tx, &id).await?;
    tx.commit().await?;
    Ok(ok_with(&Message::general("Hiring posting updated successfully."), &item))
}

/// `DELETE hiring/{id}/`.
pub async fn remove(State(st): State<CareerLabState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CareerLabManage).await?;
    let gone = sqlx::query("DELETE FROM hiring WHERE id = ?").bind(&id).execute(&st.core.pool).await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::coded(404, NOT_FOUND));
    }
    Ok(ok_message("Hiring posting deleted successfully."))
}

/// A post's export cells, in [`HEADER`] order; a missing name is empty.
pub fn cells(h: &HiringRow) -> Vec<String> {
    let item = careers::item(h, Period::All);
    HEADER.iter().map(|k| item.get(*k).map(csv_export::cell).unwrap_or_default()).collect()
}

/// The export's pages, by id.
struct Export {
    pool: MySqlPool,
    keys: Keyset,
}

impl Pages for Export {
    async fn next(&mut self) -> sqlx::Result<Option<Page>> {
        let Some((w, tail)) = self.keys.page() else { return Ok(None) };
        let sql = format!("{} WHERE {}{tail}", careers::SELECT, w.sql());
        let rows: Vec<HiringRow> =
            platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
                .fetch_all(&self.pool)
                .await?;
        self.keys.advance(rows.last().map(|r| r.id.clone()), rows.len());
        Ok(Some(rows.iter().map(cells).collect()))
    }
}

/// `GET hiring/csv/`.
pub async fn export(State(st): State<CareerLabState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CareerLabManage).await?;
    let w = careers::filters(Period::All, raw.as_deref(), Utc::now().date_naive());
    let pages = Export { pool: st.core.pool.clone(), keys: Keyset::new(w, "h.id") };
    Ok(csv_export::download("Hiring", &HEADER, pages))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, NaiveDateTime};

    #[test]
    fn export_cells_follow_the_header_and_blank_a_missing_name() {
        let at = NaiveDateTime::default();
        let h = HiringRow {
            id: "h1".into(),
            posted_date: None,
            role: "Dev, Ops".into(),
            organization: "Org".into(),
            title: None,
            location: None,
            lastdate: NaiveDate::from_ymd_opt(2027, 1, 2).unwrap_or_default(),
            applylink: None,
            jdlink: None,
            duration: None,
            remuneration: None,
            vacancies: Some(3),
            extracontent: None,
            created_by_id: None,
            created_by: None,
            created_at: at,
            updated_by_id: Some("u".into()),
            updated_by: Some("Asha".into()),
            updated_at: at,
        };
        let c = cells(&h);
        assert_eq!(c.len(), HEADER.len());
        assert_eq!((c[0].as_str(), c[1].as_str(), c[2].as_str()), ("h1", "", "Dev, Ops"));
        assert_eq!((c[6].as_str(), c[11].as_str(), c[13].as_str(), c[15].as_str()), ("2027-01-02", "3", "", "Asha"));
    }
}

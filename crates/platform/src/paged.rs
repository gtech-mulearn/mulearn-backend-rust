//! Paged SQL lists: Django's `CommonUtils.get_paginated_queryset` and
//! `CustomResponse.paginated_response` over one table.
//!
//! A [`List`] holds a route's fixed SQL. [`List::fetch`] counts the rows a
//! filter matches, works out the requested page ([`page_window`]) and loads
//! only that page: two queries per request whatever the page size. Related
//! rows for the page are then loaded in set queries by the caller, never
//! one query per row.

use axum::response::Response;
use serde::Serialize;
use sqlx::mysql::MySqlRow;
use sqlx::{FromRow, MySqlPool};

use crate::bind_args;
use crate::envelope;
use crate::pagination::{PageQuery, Pagination, SortMap, page_window, sort_by};
use crate::sql::Arg;

/// A paged list's fixed SQL. Every piece is code, never request text; the
/// filter's values are bound.
#[derive(Debug, Clone, Copy)]
pub struct List<'a> {
    /// `FROM` with the joins the filter needs, for the count.
    pub count_from: &'a str,
    /// `SELECT ... FROM ...` with every join the rows need.
    pub select: &'a str,
    /// The route's `sort_fields`.
    pub sort: SortMap,
    /// The unique column appended to a requested sort (Django's `pk`).
    pub tiebreak: &'a str,
    /// The order when `sortBy` is missing or not a key.
    pub default_order: &'a str,
}

/// One page of rows and its pagination object.
#[derive(Debug)]
pub struct Page<T> {
    /// The rows of the requested page, in order.
    pub rows: Vec<T>,
    /// `{count, totalPages, isNext, isPrev, nextPage}`.
    pub pagination: Pagination,
}

impl List<'_> {
    /// The page `raw` asks for (`pageIndex`, `perPage`, `sortBy`) of the rows
    /// matching `filter`, whose `?` are bound from `args` in order.
    ///
    /// # Errors
    /// A database error.
    pub async fn fetch<T>(
        &self,
        pool: &MySqlPool,
        raw: Option<&str>,
        filter: &str,
        args: &[Arg],
    ) -> Result<Page<T>, sqlx::Error>
    where
        T: for<'r> FromRow<'r, MySqlRow> + Send + Unpin,
    {
        let sql = format!("SELECT COUNT(*) {} WHERE {filter}", self.count_from);
        let count: i64 = bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), args).fetch_one(pool).await?;
        let (range, pagination) = page_window(usize::try_from(count).unwrap_or(0), &PageQuery::parse(raw));
        if range.is_empty() {
            return Ok(Page { rows: Vec::new(), pagination });
        }
        let order = self.order(raw);
        let sql = format!("{} WHERE {filter} ORDER BY {order} LIMIT ? OFFSET ?", self.select);
        let rows = bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), args)
            .bind(range.len() as u64)
            .bind(range.start as u64)
            .fetch_all(pool)
            .await?;
        Ok(Page { rows, pagination })
    }

    /// The `ORDER BY` list for `raw`'s `sortBy`.
    ///
    /// ```
    /// use platform::paged::List;
    /// use platform::pagination::SortMap;
    /// let list = List {
    ///     count_from: "FROM t",
    ///     select: "SELECT t.id FROM t",
    ///     sort: SortMap(&[("name", &["t.name"])]),
    ///     tiebreak: "t.id",
    ///     default_order: "t.id ASC",
    /// };
    /// assert_eq!(list.order(Some("sortBy=-name")), "t.name DESC, t.id ASC");
    /// assert_eq!(list.order(Some("sortBy=other")), "t.id ASC");
    /// assert_eq!(list.order(None), "t.id ASC");
    /// ```
    pub fn order(&self, raw: Option<&str>) -> String {
        self.sort
            .order_by(sort_by(raw).as_deref(), Some(self.tiebreak))
            .unwrap_or_else(|| self.default_order.to_owned())
    }
}

#[derive(Serialize)]
struct Body<'a, D: Serialize> {
    data: &'a D,
    pagination: &'a Pagination,
}

/// `paginated_response`: `{"data": data, "pagination": pagination}` in the
/// success envelope.
///
/// ```
/// use platform::pagination::{PageQuery, page_window};
/// let (_, pagination) = page_window(0, &PageQuery::parse(None));
/// let res = platform::paged::respond(&[1, 2], &pagination);
/// assert_eq!(res.status(), 200);
/// ```
pub fn respond<D: Serialize>(data: &D, pagination: &Pagination) -> Response {
    envelope::ok(&Body { data, pagination })
}

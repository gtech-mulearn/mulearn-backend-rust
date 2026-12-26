//! `GET export/` (`ExportVoucherLogAPI`): every voucher as the gzip CSV
//! "Voucher Log.csv", its columns the list's fields.
//!
//! W5-KV-12: Django built every row in memory with four reads each, in no
//! order. Here the rows are read joined, a page at a time after the last
//! row sent, in `created_at, id` order, and streamed. `claimed` is written
//! `True`/`False` and an empty value as an empty cell, as Django's writer
//! did; the header is written even when there is no voucher.

use std::future::Future;

use axum::extract::State;
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::csv_export::{self, PAGE_ROWS, Page, Pages, cell};
use platform::envelope::ApiResult;
use platform::openapi::{Forbidden, ServerError};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use sqlx::MySqlPool;

use crate::VouchersState;
use crate::rows::{COLUMNS, Row, SELECT, Voucher};

/// The file's name, without `.csv`.
pub const NAME: &str = "Voucher Log";

/// The condition for rows after `after` in `created_at, id` order.
///
/// ```
/// let at = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(0, 0, 0).unwrap();
/// let w = vouchers::export::page_filter(Some(&(at, "v9".into())));
/// assert_eq!(w.sql(), "(v.created_at > ? OR (v.created_at = ? AND v.id > ?))");
/// assert_eq!(w.args().len(), 3);
/// assert_eq!(vouchers::export::page_filter(None).sql(), "TRUE");
/// ```
#[must_use]
pub fn page_filter(after: Option<&(NaiveDateTime, String)>) -> Where {
    let mut w = Where::default();
    if let Some((at, id)) = after {
        w.and(
            "(v.created_at > ? OR (v.created_at = ? AND v.id > ?))",
            [Arg::Time(*at), Arg::Time(*at), Arg::Str(id.clone())],
        );
    }
    w
}

/// The export's pages.
struct Export {
    pool: MySqlPool,
    after: Option<(NaiveDateTime, String)>,
    done: bool,
}

impl Export {
    async fn page(&mut self) -> sqlx::Result<Option<Page>> {
        if self.done {
            return Ok(None);
        }
        let w = page_filter(self.after.as_ref());
        let sql = format!("{SELECT} WHERE {} ORDER BY v.created_at, v.id LIMIT {PAGE_ROWS}", w.sql());
        let rows: Vec<Row> = platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
            .fetch_all(&self.pool)
            .await?;
        self.done = rows.len() < PAGE_ROWS;
        if let Some(last) = rows.last() {
            self.after = Some((last.created_at, last.id.clone()));
        }
        Ok(Some(
            rows.into_iter()
                .map(|r| {
                    let v = serde_json::json!(Voucher::from(r));
                    COLUMNS.iter().map(|c| cell(&v[*c])).collect()
                })
                .collect(),
        ))
    }
}

impl Pages for Export {
    fn next(&mut self) -> impl Future<Output = sqlx::Result<Option<Page>>> + Send {
        self.page()
    }
}

/// `GET export/`: "Voucher Log.csv".
///
/// # Errors
/// 403 without `voucher.manage`.
#[utoipa::path(
    get,
    path = "/export/",
    operation_id = "vouchers.export",
    tag = "vouchers",
    summary = "Download every voucher as CSV",
    description = "Every voucher, oldest first, as `Voucher Log.csv`: the list's fields as columns, `claimed` as \
        `True` or `False`, a missing value as an empty cell. The body is gzip-compressed (`Content-Encoding: \
        gzip`) and streamed.",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The CSV file.", content_type = "text/csv", body = String, headers(
            ("Content-Disposition" = String, description = "`attachment; filename=\"Voucher Log.csv\"`"),
            ("Content-Encoding" = String, description = "`gzip`"),
        )),
        (status = 403, response = Forbidden),
        (status = "5XX", response = ServerError),
    )
)]
pub async fn export(State(st): State<VouchersState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::VoucherManage).await?;
    let pages = Export { pool: st.core.pool.clone(), after: None, done: false };
    Ok(csv_export::download(NAME, &COLUMNS, pages))
}

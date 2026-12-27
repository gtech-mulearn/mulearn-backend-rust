//! `GET media-content/bulk/export/<content_type>/`
//! (`MediaContentBulkExportAPI`): every live record of one show as a
//! gzip-encoded CSV, its columns the show's read fields.
//!
//! Rows go out in the lists' order (newest date, newest made, then id;
//! W4-MED-9: Django's had no order) a page at a time, each page found from
//! the last row sent, so memory stays bounded and no row repeats. Office
//! Hours' interest groups are written as Python wrote the list.

use std::future::Future;

use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime};
use platform::Core;
use platform::auth::AuthUser;
use platform::csv_export::{self, PAGE_ROWS, Page, Pages, cell};
use platform::envelope::{ApiError, ApiResult};
use platform::permission::Permission;
use platform::sql::{Arg, Where};

use crate::MediaState;
use crate::read::DEFAULT_ORDER;
use crate::rows::{self, LIVE, Record, SELECT};
use crate::show::Show;

/// Django's answer to a content type that is no show.
pub const INVALID_TYPE: &str =
    "Invalid content type. Must be office_hours, salt_mango_tree, inspiration_station, or grab_your_superpowers.";

/// Where the next page starts: the sort key of the last row sent.
type After = (NaiveDate, NaiveDateTime, String);

/// The condition for rows after `after` in [`DEFAULT_ORDER`].
///
/// ```
/// use chrono::NaiveDate;
/// let day = NaiveDate::from_ymd_opt(2025, 6, 27).unwrap();
/// let w = media_content::export::page_filter(media_content::Show::OfficeHours, Some(&(day, day.and_hms_opt(1, 0, 0).unwrap(), "id".into())));
/// assert!(w.sql().ends_with("(mc.date < ? OR (mc.date = ? AND (mc.created_at < ? OR (mc.created_at = ? AND mc.id > ?))))"));
/// assert_eq!(w.args().len(), 6);
/// ```
pub fn page_filter(show: Show, after: Option<&After>) -> Where {
    let mut w = Where::default();
    w.and(LIVE, [Arg::Str(show.content_type().to_owned())]);
    if let Some((date, at, id)) = after {
        w.and(
            "(mc.date < ? OR (mc.date = ? AND (mc.created_at < ? OR (mc.created_at = ? AND mc.id > ?))))",
            [Arg::Date(*date), Arg::Date(*date), Arg::Time(*at), Arg::Time(*at), Arg::Str(id.clone())],
        );
    }
    w
}

/// The pages of one show's export.
struct Export {
    core: Core,
    show: Show,
    after: Option<After>,
    done: bool,
}

impl Export {
    async fn page(&mut self) -> sqlx::Result<Option<Page>> {
        if self.done {
            return Ok(None);
        }
        let w = page_filter(self.show, self.after.as_ref());
        let sql = format!("{SELECT} WHERE {} ORDER BY {DEFAULT_ORDER} LIMIT {PAGE_ROWS}", w.sql());
        let records: Vec<Record> =
            platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
                .fetch_all(&self.core.pool)
                .await?;
        self.done = records.len() < PAGE_ROWS;
        if let Some(last) = records.last() {
            self.after = Some((last.date, last.created_at, last.id.clone()));
        }
        let mut conn = self.core.pool.acquire().await?;
        let values = rows::render_all(&mut conn, self.show, &records, &self.core.media).await?;
        let columns = self.show.columns();
        Ok(Some(values.iter().map(|v| columns.iter().map(|c| cell(&v[*c])).collect()).collect()))
    }
}

impl Pages for Export {
    fn next(&mut self) -> impl Future<Output = sqlx::Result<Option<Page>>> + Send {
        self.page()
    }
}

/// `GET media-content/bulk/export/<content_type>/`: `<content_type>_export.csv`.
///
/// # Errors
/// 403 without `media_content.export`; 400 for a content type that is no show.
pub async fn export(st: MediaState, user: AuthUser, content_type: String) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MediaContentExport).await?;
    let show = Show::from_content_type(&content_type).ok_or_else(|| ApiError::bad(INVALID_TYPE))?;
    let pages = Export { core: st.core.clone(), show, after: None, done: false };
    Ok(csv_export::download(&format!("{content_type}_export"), show.columns(), pages))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_page_is_every_live_record_of_the_show() {
        let w = page_filter(Show::GrabYourSuperpowers, None);
        assert_eq!(w.sql(), LIVE);
        assert_eq!(w.args(), [Arg::Str("grab_your_superpowers".into())]);
    }

    #[test]
    fn later_pages_continue_after_the_last_key_in_list_order() {
        let day = NaiveDate::from_ymd_opt(2025, 6, 27).unwrap();
        let at = day.and_hms_opt(8, 0, 0).unwrap();
        let w = page_filter(Show::SaltMangoTree, Some(&(day, at, "k".into())));
        assert_eq!(
            &w.args()[1..],
            [Arg::Date(day), Arg::Date(day), Arg::Time(at), Arg::Time(at), Arg::Str("k".into())]
        );
        assert_eq!(DEFAULT_ORDER, "mc.date DESC, mc.created_at DESC, mc.id ASC", "the filter follows this order");
    }
}

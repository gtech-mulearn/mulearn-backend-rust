//! The public reads (`*ListCreateAPI.get`, `*DetailAPI.get`): no login, and
//! a token sent is not read (`PublicGetMixin`).
//!
//! A list is a page of the show's live records, newest date first, then
//! newest made, then by id so equal rows keep one order (W4-MED-9);
//! `?status=` (repeated or comma separated) keeps records by date,
//! `?zone=` the episodes of one zone, `?search=` and `?sortBy=` work as in
//! every list. A page costs three queries, whatever its size.

use std::collections::BTreeSet;

use axum::response::Response;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::paged::{self, List};
use platform::pagination::{query_all, query_last};
use platform::sql::{Arg, Where};

use crate::MediaState;
use crate::rows::{self, LIVE, Record, SELECT};
use crate::show::Show;

/// The order of a list without `sortBy` (W4-MED-9).
pub const DEFAULT_ORDER: &str = "mc.date DESC, mc.created_at DESC, mc.id ASC";

/// The `?status=` values, each once: stripped, lower case, comma lists split.
///
/// ```
/// let s = media_content::read::statuses(Some("status=Upcoming,%20ongoing&status=&status=x"));
/// assert_eq!(s.into_iter().collect::<Vec<_>>(), ["ongoing", "upcoming", "x"]);
/// ```
pub fn statuses(raw: Option<&str>) -> BTreeSet<String> {
    query_all(raw, "status")
        .iter()
        .flat_map(|v| v.split(','))
        .map(|s| platform::py::strip(s).to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The condition of `_apply_common_filters`: the show's live records,
/// narrowed by status (against `today`) and, for the episodes, zone.
pub fn filter(show: Show, raw: Option<&str>, today: chrono::NaiveDate) -> Where {
    let mut w = Where::default();
    w.and(LIVE, [Arg::Str(show.content_type().to_owned())]);
    let wanted = statuses(raw);
    let terms: Vec<&str> = [("upcoming", "mc.date > ?"), ("ongoing", "mc.date = ?"), ("completed", "mc.date < ?")]
        .into_iter()
        .filter(|(name, _)| wanted.contains(*name))
        .map(|(_, term)| term)
        .collect();
    if !terms.is_empty() {
        w.and(format!("({})", terms.join(" OR ")), terms.iter().map(|_| Arg::Date(today)));
    }
    if show.has_zone()
        && let Some(zone) = query_last(raw, "zone").filter(|z| !z.is_empty())
    {
        w.and("mc.zone = ?", [Arg::Str(zone)]);
    }
    let search = query_last(raw, "search").filter(|s| !s.is_empty());
    w.search(show.search(), search.as_deref());
    w
}

/// `GET media-content/<show>/`: a page of records.
///
/// # Errors
/// A database error.
pub async fn list(st: MediaState, show: Show, raw: Option<String>) -> ApiResult<Response> {
    let core = &st.core;
    let w = filter(show, raw.as_deref(), rows::today());
    let list = List {
        count_from: "FROM media_content mc",
        select: SELECT,
        sort: show.sort(),
        tiebreak: "mc.id",
        default_order: DEFAULT_ORDER,
    };
    let page = list.fetch::<Record>(&core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let mut conn = core.pool.acquire().await?;
    let data = rows::render_all(&mut conn, show, &page.rows, &core.media).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET media-content/<show>/<id>/`: one record.
///
/// # Errors
/// 400 "<show> not found."; a database error.
pub async fn one(st: MediaState, show: Show, id: String) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let record =
        rows::find(&mut conn, show, &id, false).await?.ok_or_else(|| ApiError::bad(show.says("not found.")))?;
    let data = rows::render_all(&mut conn, show, std::slice::from_ref(&record), &st.core.media).await?;
    Ok(envelope::ok_with(&Message::general(show.says("retrieved.")), &data[0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2025, 6, 27).unwrap()
    }

    #[test]
    fn statuses_build_one_or_of_date_terms() {
        let w = filter(Show::OfficeHours, Some("status=completed&status=UPCOMING"), day());
        assert_eq!(w.sql(), "mc.content_type = ? AND mc.deleted_at IS NULL AND (mc.date > ? OR mc.date < ?)");
        assert_eq!(w.args().len(), 3);
        assert_eq!(w.args()[1], Arg::Date(day()));
        let only_unknown = filter(Show::OfficeHours, Some("status=later"), day());
        assert_eq!(only_unknown.terms().len(), 1, "an unknown status keeps every record");
        let ongoing = filter(Show::GrabYourSuperpowers, Some("status=%20ongoing%20"), day());
        assert!(ongoing.sql().ends_with("(mc.date = ?)"));
    }

    #[test]
    fn only_episodes_filter_by_zone_and_search_uses_the_shows_columns() {
        let w = filter(Show::SaltMangoTree, Some("zone=NORTH&search=mango"), day());
        assert!(w.sql().contains("mc.zone = ?"));
        assert!(w.sql().contains("mc.campus LIKE ?"));
        assert!(!filter(Show::GrabYourSuperpowers, Some("zone=NORTH"), day()).sql().contains("zone"));
        assert!(!filter(Show::InspirationStation, Some("zone="), day()).sql().contains("zone"));
        let oh = filter(Show::OfficeHours, Some("search=ann"), day());
        assert!(oh.sql().contains("mc.performer LIKE ?") && !oh.sql().contains("mc.campus"));
    }
}

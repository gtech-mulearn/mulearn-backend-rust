//! `page` / `page_size`, read as the notification views read them
//! (`notification_view.py`: the feed and the announcement list).

use platform::pagination::query_last;
use platform::py;

/// Largest `page_size`.
pub const MAX_PAGE_SIZE: u64 = 100;
/// `page_size` when it is missing or a paging value is not an integer.
pub const DEFAULT_PAGE_SIZE: u64 = 20;

/// `max(1, int(page))` and `min(100, max(1, int(page_size)))`; a value
/// Python's `int()` refuses resets both to page 1 of 20.
///
/// ```
/// use notify::paging::page_and_size;
/// assert_eq!(page_and_size(Some("page=2&page_size=500")), (2, 100));
/// assert_eq!(page_and_size(Some("page=0&page_size=0")), (1, 1));
/// assert_eq!(page_and_size(Some("page=3&page_size=x")), (1, 20));
/// assert_eq!(page_and_size(Some("page=%202%20&page_size=+3")), (2, 3));
/// assert_eq!(page_and_size(None), (1, 20));
/// ```
pub fn page_and_size(raw: Option<&str>) -> (u64, u64) {
    let page = query_last(raw, "page").map_or(Some(1), |v| py::int(&v));
    let size = query_last(raw, "page_size").map_or(Some(i128::from(DEFAULT_PAGE_SIZE)), |v| py::int(&v));
    match (page, size) {
        (Some(p), Some(s)) => (p.clamp(1, i128::from(u64::MAX)) as u64, s.clamp(1, i128::from(MAX_PAGE_SIZE)) as u64),
        _ => (1, DEFAULT_PAGE_SIZE),
    }
}

/// The row offset of a page, or `None` when it is past what SQL can skip
/// (the page is then empty).
pub fn offset(page: u64, page_size: u64) -> Option<i64> {
    (page - 1).checked_mul(page_size).and_then(|o| i64::try_from(o).ok())
}

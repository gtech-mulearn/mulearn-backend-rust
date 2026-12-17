//! `pageIndex` / `perPage` / `search` query parameters and the pagination object.
//!
//! Output is identical to Django's `CommonUtils.get_paginated_queryset`:
//! `{"count", "totalPages", "isNext", "isPrev", "nextPage"}`, a page past the
//! end returns the last page, and `perPage` is clamped to 1..=1000. One fix:
//! `pageIndex` below 1 now returns the first page (Django returned the last).

use serde::Serialize;

/// Largest page size a client may ask for (Django `MAX_PAGE_SIZE`).
pub const MAX_PAGE_SIZE: usize = 1000;
/// Page size when `perPage` is missing or not an integer.
pub const DEFAULT_PAGE_SIZE: usize = 10;

/// Parsed paging and search parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageQuery {
    /// Requested 1-based page (clamped to at least 1).
    pub page: u64,
    /// Rows per page, 1..=1000.
    pub per_page: usize,
    /// Non-empty search text.
    pub search: Option<String>,
    /// True when any of `pageIndex`, `perPage`, `search` is present, even empty.
    pub requested: bool,
}

/// The value of the last `key=` in a raw query string (Django `QueryDict.get`).
///
/// ```
/// use platform::pagination::query_last;
/// assert_eq!(query_last(Some("a=1&a=2+x%21"), "a").as_deref(), Some("2 x!"));
/// assert_eq!(query_last(Some("b"), "b").as_deref(), Some(""));
/// assert_eq!(query_last(None, "a"), None);
/// ```
pub fn query_last(raw: Option<&str>, key: &str) -> Option<String> {
    raw.and_then(|raw| {
        form_urlencoded::parse(raw.as_bytes()).filter(|(k, _)| k == key).last().map(|(_, v)| v.into_owned())
    })
}

/// Python `int(text)` for page numbers: optional whitespace and sign, digits, underscores.
fn py_int(text: &str) -> Option<i128> {
    let t = text.trim();
    let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
    let ok = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit() || b == b'_')
        && !digits.starts_with('_')
        && !digits.ends_with('_')
        && !digits.contains("__");
    if !ok {
        return None;
    }
    // Very long numbers saturate: they only ever mean "past the last page".
    Some(t.replace('_', "").parse::<i128>().unwrap_or(if t.starts_with('-') { i128::MIN } else { i128::MAX }))
}

impl PageQuery {
    /// Parses a raw query string.
    ///
    /// ```
    /// use platform::pagination::PageQuery;
    /// let q = PageQuery::parse(Some("pageIndex=3&perPage=5000&search=jos%C3%A9"));
    /// assert_eq!((q.page, q.per_page, q.search.as_deref(), q.requested), (3, 1000, Some("josé"), true));
    /// let d = PageQuery::parse(None);
    /// assert_eq!((d.page, d.per_page, d.search, d.requested), (1, 10, None, false));
    /// ```
    pub fn parse(raw: Option<&str>) -> Self {
        let page_raw = query_last(raw, "pageIndex");
        let per_raw = query_last(raw, "perPage");
        let search_raw = query_last(raw, "search");
        let requested = page_raw.is_some() || per_raw.is_some() || search_raw.is_some();
        let page = page_raw.as_deref().and_then(py_int).unwrap_or(1).clamp(1, i128::from(u64::MAX));
        let per_page = per_raw
            .as_deref()
            .and_then(py_int)
            .map_or(DEFAULT_PAGE_SIZE as i128, |n| n.clamp(1, MAX_PAGE_SIZE as i128));
        Self { page: page as u64, per_page: per_page as usize, search: search_raw.filter(|s| !s.is_empty()), requested }
    }
}

/// The `pagination` object of a paged response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pagination {
    /// Rows across all pages.
    pub count: usize,
    /// Number of pages (at least 1).
    #[serde(rename = "totalPages")]
    pub total_pages: usize,
    /// Another page follows.
    #[serde(rename = "isNext")]
    pub is_next: bool,
    /// A page precedes.
    #[serde(rename = "isPrev")]
    pub is_prev: bool,
    /// Number of the next page, or null.
    #[serde(rename = "nextPage")]
    pub next_page: Option<usize>,
}

/// The row range of the requested page and its pagination object.
///
/// ```
/// use platform::pagination::{page_window, PageQuery};
/// let q = PageQuery::parse(Some("pageIndex=99&perPage=10"));
/// let (range, p) = page_window(25, &q);
/// assert_eq!(range, 20..25);
/// assert_eq!((p.total_pages, p.is_next, p.is_prev, p.next_page), (3, false, true, None));
/// ```
pub fn page_window(count: usize, q: &PageQuery) -> (std::ops::Range<usize>, Pagination) {
    let total_pages = count.div_ceil(q.per_page).max(1);
    let page = usize::try_from(q.page).unwrap_or(usize::MAX).min(total_pages);
    let start = (page - 1) * q.per_page;
    let end = (start + q.per_page).min(count);
    let pagination = Pagination {
        count,
        total_pages,
        is_next: page < total_pages,
        is_prev: page > 1,
        next_page: (page < total_pages).then_some(page + 1),
    };
    (start.min(count)..end, pagination)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn parses_like_python_int() {
        let page = |s: &str| PageQuery::parse(Some(&format!("pageIndex={s}"))).page;
        assert_eq!(page("%202%20"), 2);
        assert_eq!(page("+3"), 3);
        assert_eq!(page("1_0"), 10);
        assert_eq!(page("1.5"), 1);
        assert_eq!(page("abc"), 1);
        assert_eq!(page("0"), 1);
        assert_eq!(page("-4"), 1);
        assert_eq!(page("99999999999999999999999999999999999999999999"), u64::MAX);
        let per = |s: &str| PageQuery::parse(Some(&format!("perPage={s}"))).per_page;
        assert_eq!(per("0"), 1);
        assert_eq!(per("-5"), 1);
        assert_eq!(per("x"), 10);
        assert_eq!(per("20"), 20);
    }

    #[test]
    fn empty_search_still_counts_as_requested() {
        let q = PageQuery::parse(Some("search="));
        assert!(q.requested);
        assert_eq!(q.search, None);
    }

    #[test]
    fn empty_board_has_one_page() {
        let (range, p) = page_window(0, &PageQuery::parse(None));
        assert_eq!(range, 0..0);
        assert_eq!(p, Pagination { count: 0, total_pages: 1, is_next: false, is_prev: false, next_page: None });
    }

    proptest! {
        #[test]
        fn window_is_always_inside_the_board(count in 0usize..10_000, page in 1u64..2_000, per in 1usize..=1000) {
            let q = PageQuery { page, per_page: per, search: None, requested: true };
            let (r, p) = page_window(count, &q);
            prop_assert!(r.start <= r.end && r.end <= count);
            prop_assert!(r.len() <= per);
            prop_assert_eq!(p.total_pages, count.div_ceil(per).max(1));
            prop_assert_eq!(p.is_next, p.next_page.is_some());
            if count > 0 { prop_assert!(!r.is_empty()); }
        }
    }
}

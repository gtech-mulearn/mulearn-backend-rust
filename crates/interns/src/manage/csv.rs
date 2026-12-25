//! The manage CSV downloads: rows built in Django's order, sent through
//! [`platform::csv_export`] a page at a time.

pub use platform::csv_export::download;
use platform::csv_export::{PAGE_ROWS, Page, Pages};

/// Rows already read, given out [`PAGE_ROWS`] at a time.
#[derive(Debug, Clone, Default)]
pub struct Rows(std::vec::IntoIter<Vec<String>>);

impl Rows {
    /// The pages of `rows`, in order.
    pub fn new(rows: Vec<Vec<String>>) -> Self {
        Self(rows.into_iter())
    }

    /// The next page, `None` once every row was given.
    ///
    /// ```
    /// let mut r = interns::manage::csv::Rows::new(vec![vec!["a".into()]; 501]);
    /// assert_eq!(r.take().map(|p| p.len()), Some(500));
    /// assert_eq!(r.take().map(|p| p.len()), Some(1));
    /// assert!(r.take().is_none());
    /// ```
    pub fn take(&mut self) -> Option<Page> {
        let page: Page = self.0.by_ref().take(PAGE_ROWS).collect();
        (!page.is_empty()).then_some(page)
    }
}

impl Pages for Rows {
    fn next(&mut self) -> impl Future<Output = sqlx::Result<Option<Page>>> + Send {
        std::future::ready(Ok(self.take()))
    }
}

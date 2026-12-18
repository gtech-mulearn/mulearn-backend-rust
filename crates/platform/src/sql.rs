//! Bound values for dynamic `WHERE` clauses: a handler collects one [`Arg`]
//! per `?` while it builds the SQL text from fixed pieces, then
//! [`bind_args!`](crate::bind_args) binds them in order. Request text only
//! ever reaches the database as a bound value.

use chrono::{NaiveDate, NaiveDateTime};

/// One `?` value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    /// Text.
    Str(String),
    /// A naive UTC datetime.
    Time(NaiveDateTime),
    /// A date.
    Date(NaiveDate),
    /// An integer.
    Int(i64),
    /// A boolean (`tinyint(1)`).
    Bool(bool),
}

/// `n` comma-separated `?` for an `IN (...)` list, one per bound value.
/// `IN ()` is not valid SQL, so callers skip the query when `n` is 0.
///
/// ```
/// assert_eq!(platform::sql::marks(3), "?, ?, ?");
/// assert_eq!(platform::sql::marks(1), "?");
/// ```
pub fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// Binds every [`Arg`] to a `sqlx` query, in order.
#[macro_export]
macro_rules! bind_args {
    ($query:expr, $args:expr) => {{
        let mut q = $query;
        for arg in $args {
            q = match arg {
                $crate::sql::Arg::Str(v) => q.bind(v),
                $crate::sql::Arg::Time(v) => q.bind(v),
                $crate::sql::Arg::Date(v) => q.bind(v),
                $crate::sql::Arg::Int(v) => q.bind(v),
                $crate::sql::Arg::Bool(v) => q.bind(v),
            };
        }
        q
    }};
}

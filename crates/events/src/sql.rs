//! Bound values for the dynamic `WHERE` clauses of event reads.

use chrono::NaiveDateTime;

/// One `?` value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    /// Text.
    Str(String),
    /// A naive UTC datetime.
    Time(NaiveDateTime),
    /// A boolean (`tinyint(1)`).
    Bool(bool),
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
                $crate::sql::Arg::Bool(v) => q.bind(v),
            };
        }
        q
    }};
}

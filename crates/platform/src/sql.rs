//! Bound values for dynamic `WHERE` clauses: a handler collects one [`Arg`]
//! per `?` while it builds the SQL text from fixed pieces, then
//! [`bind_args!`](crate::bind_args) binds them in order. Request text only
//! ever reaches the database as a bound value.
//!
//! Queries over a list of ids write [`IDS`] where the list goes and run
//! through [`fetch_in`] (or [`query_in`] / [`query_as_in`]): one `?` per id,
//! every id bound, and no query at all for an empty list.

use chrono::{NaiveDate, NaiveDateTime};
use sqlx::mysql::{MySqlArguments, MySqlRow};
use sqlx::query::{Query, QueryAs};
use sqlx::{FromRow, MySql};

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
    /// Text or `NULL`.
    MaybeStr(Option<String>),
}

/// A `WHERE` clause built from fixed SQL terms joined with `AND`, holding
/// the values of their `?` in order. Request text only ever enters as a
/// value.
///
/// ```
/// use platform::sql::{Arg, Where};
/// let mut w = Where::default();
/// assert_eq!(w.sql(), "TRUE");
/// w.and("c.id = ?", [Arg::Int(7)]).search(&["o.title", "o.code"], Some("x")).search(&["o.title"], None);
/// assert_eq!(w.sql(), "c.id = ? AND (o.title LIKE ? OR o.code LIKE ?)");
/// assert_eq!(w.args().len(), 3);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Where {
    terms: Vec<String>,
    args: Vec<Arg>,
}

impl Where {
    /// Adds `term` and the values of its `?`, in order.
    pub fn and(&mut self, term: impl Into<String>, args: impl IntoIterator<Item = Arg>) -> &mut Self {
        self.terms.push(term.into());
        self.args.extend(args);
        self
    }

    /// Django's search box over `columns` ([`any_contains`](crate::search::any_contains)),
    /// when there is a search text.
    pub fn search(&mut self, columns: &[&str], text: Option<&str>) -> &mut Self {
        if let Some(text) = text {
            let (term, patterns) = crate::search::any_contains(columns, text);
            self.and(term, patterns);
        }
        self
    }

    /// The terms, in order.
    pub fn terms(&self) -> &[String] {
        &self.terms
    }

    /// The bound values, in order.
    pub fn args(&self) -> &[Arg] {
        &self.args
    }

    /// The clause: the terms joined with `AND`, or `TRUE` without any.
    pub fn sql(&self) -> String {
        if self.terms.is_empty() { "TRUE".to_owned() } else { self.terms.join(" AND ") }
    }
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

/// `rows` groups of `cols` marks for a multi-row `INSERT ... VALUES`.
///
/// ```
/// assert_eq!(platform::sql::rows(2, 3), "(?, ?, ?), (?, ?, ?)");
/// ```
pub fn rows(rows: usize, cols: usize) -> String {
    repeat_row(&format!("({})", marks(cols)), rows)
}

/// `n` copies of the `VALUES` row `row`, for rows that hold literals too.
///
/// ```
/// assert_eq!(platform::sql::repeat_row("(?, 1)", 3), "(?, 1), (?, 1), (?, 1)");
/// assert_eq!(platform::sql::repeat_row("(?)", 1), "(?)");
/// ```
pub fn repeat_row(row: &str, n: usize) -> String {
    vec![row; n].join(", ")
}

/// Runs `sql` with `args` bound in order; the number of rows it changed.
///
/// # Errors
/// The statement fails.
pub async fn execute(conn: &mut sqlx::MySqlConnection, sql: String, args: Vec<Arg>) -> sqlx::Result<u64> {
    let done = crate::bind_args!(sqlx::query(sqlx::AssertSqlSafe(sql)), args).execute(conn).await?;
    Ok(done.rows_affected())
}

/// Where an id list goes in the SQL given to [`fetch_in`], [`query_in`] and
/// [`query_as_in`]; in `format!` text write `{IDS}`.
pub const IDS: &str = "{ids}";

/// `sql` with [`IDS`] replaced by `n` marks.
///
/// ```
/// assert_eq!(platform::sql::expand_ids("a IN ({ids})", 2), "a IN (?, ?)");
/// ```
pub fn expand_ids(sql: &str, n: usize) -> String {
    sql.replace(IDS, &marks(n))
}

/// `sql` with its id list expanded, `before` bound to the `?` ahead of the
/// list, then every id. The caller skips an empty list (`IN ()` is not SQL).
pub fn query_in(sql: &str, before: &[Arg], ids: &[impl AsRef<str>]) -> Query<'static, MySql, MySqlArguments> {
    let q = crate::bind_args!(sqlx::query(sqlx::AssertSqlSafe(expand_ids(sql, ids.len()))), before.iter().cloned());
    ids.iter().fold(q, |q, id| q.bind(id.as_ref().to_owned()))
}

/// [`query_in`] reading rows as `T`.
pub fn query_as_in<T>(sql: &str, before: &[Arg], ids: &[impl AsRef<str>]) -> QueryAs<'static, MySql, T, MySqlArguments>
where
    T: for<'r> FromRow<'r, MySqlRow>,
{
    let q = sqlx::query_as(sqlx::AssertSqlSafe(expand_ids(sql, ids.len())));
    let q = crate::bind_args!(q, before.iter().cloned());
    ids.iter().fold(q, |q, id| q.bind(id.as_ref().to_owned()))
}

/// Every row of [`query_as_in`]; no query, and no rows, for an empty list.
///
/// # Errors
/// A failed query.
pub async fn fetch_in<'c, T, E>(executor: E, sql: &str, before: &[Arg], ids: &[impl AsRef<str>]) -> sqlx::Result<Vec<T>>
where
    E: sqlx::Executor<'c, Database = MySql>,
    T: for<'r> FromRow<'r, MySqlRow> + Send + Unpin,
{
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    query_as_in(sql, before, ids).fetch_all(executor).await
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
                $crate::sql::Arg::MaybeStr(v) => q.bind(v),
            };
        }
        q
    }};
}

/// The SQL test for a role link that grants its role: verified, active, not
/// revoked and not expired (`expires_at`, alter 2.09; roles-as-data plan,
/// D7). `held_link!("l")` names the columns through alias `l`,
/// `held_link!()` leaves them bare. It is a literal, so it fits `concat!`.
///
/// ```
/// assert_eq!(
///     platform::held_link!("l"),
///     "l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL \
///      AND (l.expires_at IS NULL OR l.expires_at > UTC_TIMESTAMP())"
/// );
/// assert_eq!(
///     platform::held_link!(),
///     "verified = 1 AND is_active = 1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP())"
/// );
/// ```
#[macro_export]
macro_rules! held_link {
    () => {
        "verified = 1 AND is_active = 1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP())"
    };
    ($a:literal) => {
        concat!(
            $a,
            ".verified = 1 AND ",
            $a,
            ".is_active = 1 AND ",
            $a,
            ".revoked_at IS NULL AND (",
            $a,
            ".expires_at IS NULL OR ",
            $a,
            ".expires_at > UTC_TIMESTAMP())"
        )
    };
}

/// The SQL condition that role link `$a` is still in force: not taken back
/// and not expired. [`held_link!`] adds verified and active; reads that
/// keep Django's own link filter (verified only, or any state) add this, so
/// a link taken back or expired in the access editor stops counting there
/// too. A literal, so it fits `concat!`.
///
/// ```
/// assert_eq!(
///     platform::link_in_force!("rl"),
///     "rl.revoked_at IS NULL AND (rl.expires_at IS NULL OR rl.expires_at > UTC_TIMESTAMP())"
/// );
/// ```
#[macro_export]
macro_rules! link_in_force {
    ($a:literal) => {
        concat!($a, ".revoked_at IS NULL AND (", $a, ".expires_at IS NULL OR ", $a, ".expires_at > UTC_TIMESTAMP())")
    };
}

/// The SQL `SET` list that makes a role link held again: verified, active,
/// not revoked and without an end. Every flow that revives a link uses it,
/// so a link that expired is held again when it is granted again. A
/// literal, so it fits `concat!`.
///
/// ```
/// assert_eq!(
///     platform::revive_link!(),
///     "verified = 1, is_active = 1, revoked_at = NULL, revoked_by = NULL, expires_at = NULL"
/// );
/// ```
#[macro_export]
macro_rules! revive_link {
    () => {
        "verified = 1, is_active = 1, revoked_at = NULL, revoked_by = NULL, expires_at = NULL"
    };
}

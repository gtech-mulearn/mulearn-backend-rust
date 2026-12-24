//! System roles (discovery D, Q1; W3-ROL-4, W3-ROL-20).
//!
//! The code, the clients and the Discord bot recognise roles by title: every
//! `RoleType` title ([`role::FIXED`]) and the titles an interest group's
//! roles take (`"{code} IGLead"`, `"{code} CampusIGLead"`,
//! `"{code} CampusIGCoLead"`, the legacy `"{code} CampusLead"` and
//! `"{cluster} ClusterIGLead"`). Such a role is a system role: it is never
//! renamed or deleted here, and no role is created or renamed into such a
//! title. The test runs in SQL, through the column's collation, so a title
//! that differs only in case or accents ("admïns") is reserved too.

use platform::permission::role;
use platform::sql::marks;
use sqlx::MySqlConnection;

/// The title endings of interest-group roles.
pub const SUFFIXES: [&str; 5] = [
    role::PER_IG_LEAD_SUFFIX,
    role::IG_CAMPUS_LEAD_SUFFIX,
    role::IG_CAMPUS_COLEAD_SUFFIX,
    role::LEGACY_IG_CAMPUS_LEAD_SUFFIX,
    role::CLUSTER_LEAD_SUFFIX,
];

/// The `LIKE` patterns of [`SUFFIXES`].
///
/// ```
/// let p = roles::system::patterns();
/// assert_eq!(p[0], "% IGLead");
/// assert!(p.contains(&"% CampusIGCoLead".to_owned()) && p.contains(&"% clusteriglead".to_owned()));
/// ```
pub fn patterns() -> [String; 5] {
    SUFFIXES.map(|suffix| format!("%{suffix}"))
}

/// The test: one title, compared folded with every fixed title and pattern.
/// Its placeholders take the title first, then the fixed titles, then the
/// patterns.
///
/// ```
/// let sql = roles::system::reserved_sql();
/// assert!(sql.contains("COLLATE utf8mb4_0900_ai_ci AS t"));
/// assert_eq!(sql.matches('?').count(), 1 + 24 + 5);
/// assert!(sql.find('?') < sql.find("t IN ("), "the title binds first");
/// ```
pub fn reserved_sql() -> String {
    format!(
        "WITH x AS (SELECT CONVERT(? USING utf8mb4) COLLATE utf8mb4_0900_ai_ci AS t) SELECT t IN ({}) OR {} FROM x",
        marks(role::FIXED.len()),
        vec!["t LIKE ?"; SUFFIXES.len()].join(" OR "),
    )
}

/// Whether `title` is a system role's title, or folds to one.
///
/// # Errors
/// A failed query.
pub async fn is_reserved(conn: &mut MySqlConnection, title: &str) -> sqlx::Result<bool> {
    let q = sqlx::query_scalar(sqlx::AssertSqlSafe(reserved_sql())).bind(title.to_owned());
    let q = role::FIXED.iter().fold(q, |q, fixed| q.bind(*fixed));
    let q = patterns().into_iter().fold(q, sqlx::query::QueryScalar::bind);
    q.fetch_one(conn).await
}

/// The refusal of renaming system role `title`.
///
/// ```
/// assert_eq!(roles::system::no_rename("Admins"), "The 'Admins' role is a system role and cannot be renamed.");
/// ```
pub fn no_rename(title: &str) -> String {
    format!("The '{title}' role is a system role and cannot be renamed.")
}

/// The refusal of deleting system role `title`.
///
/// ```
/// assert_eq!(roles::system::no_delete("Mentor"), "The 'Mentor' role is a system role and cannot be deleted.");
/// ```
pub fn no_delete(title: &str) -> String {
    format!("The '{title}' role is a system role and cannot be deleted.")
}

/// The refusal of a new title that is, or folds to, a system role's.
///
/// ```
/// assert_eq!(roles::system::taken("admins"), "'admins' is reserved for a system role. Choose another title.");
/// ```
pub fn taken(title: &str) -> String {
    format!("'{title}' is reserved for a system role. Choose another title.")
}

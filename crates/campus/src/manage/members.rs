//! Whom a campus role write may name, and who holds an office at a college.
//!
//! Both start from [`Scope::member_links`] (a verified College link of an active account) and keep only the
//! link that is the user's **newest** verified College link ([`NEWEST`]): the college is then that user's
//! campus, as [`users::org_verify::campus_college`] resolves it for the caller (Q-B1). Django accepted any
//! link to the college, unverified and alumni ones included, so a CL could hand an office to someone whose
//! campus is elsewhere, and transfers deleted role links of people whose campus is elsewhere (see the
//! confidential list).
//!
//! - [`campus_of`]: the users whose campus is the college: who holds an office there ([`holders`]).
//! - [`current`]: those of them whose link is not an alumnus's: whom a write may name.

use platform::sql::{Arg, Where};
use sqlx::{FromRow, MySqlConnection};

use crate::scope::{MEMBER_LINKS, Scope};

/// The term keeping a member link `m` that is its user's newest verified College link, in
/// [`users::org_verify::campus_college`]'s order (`created_at`, then `id`).
///
/// ```
/// assert!(campus::manage::members::NEWEST.contains("nl.created_at = m.created_at AND nl.id > m.id"));
/// ```
pub const NEWEST: &str = "NOT EXISTS (SELECT 1 FROM user_organization_link nl JOIN organization nlo \
     ON nlo.id = nl.org_id WHERE nl.user_id = m.user_id AND nl.verified = 1 AND nlo.org_type = 'College' \
     AND (nl.created_at > m.created_at OR (nl.created_at = m.created_at AND nl.id > m.id)))";

/// The users `u` whose campus link `m` passes `extra`.
fn on_campus(college: &str, extra: &[&str]) -> Where {
    let mut links = Scope::College(college.to_owned()).member_links();
    links.and(NEWEST, []);
    for term in extra {
        links.and(*term, []);
    }
    let mut w = Where::default();
    w.and(format!("u.id IN (SELECT u.id FROM {MEMBER_LINKS} WHERE {})", links.sql()), links.args().iter().cloned());
    w
}

/// The users whose campus is `college`, as a term over `user u`.
///
/// ```
/// use campus::manage::members::{NEWEST, campus_of};
/// let w = campus_of("c");
/// assert!(w.sql().starts_with("u.id IN (SELECT u.id FROM user_organization_link m JOIN"));
/// assert!(w.sql().ends_with(&format!("AND {NEWEST})")));
/// assert!(!w.sql().contains("is_alumni"));
/// assert_eq!(w.args(), &[platform::sql::Arg::Str("c".into())]);
/// ```
pub fn campus_of(college: &str) -> Where {
    on_campus(college, &[])
}

/// The current members of `college`: [`campus_of`], their link not an alumnus's (Django's
/// `is_alumni=False`, which also leaves out a `NULL` flag).
///
/// ```
/// use campus::manage::members::current;
/// assert!(current("c").sql().ends_with("AND m.is_alumni = 0)"));
/// ```
pub fn current(college: &str) -> Where {
    on_campus(college, &["m.is_alumni = 0"])
}

/// The active account with this μID (Django's `User.objects.filter(muid=...)`; the collation compares).
///
/// # Errors
/// A failed query.
pub async fn active_by_muid(conn: &mut MySqlConnection, muid: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(concat!(
        "SELECT u.id FROM `user` u WHERE u.muid = ? AND ",
        platform::active_user!(),
        " ORDER BY u.id LIMIT 1"
    ))
    .bind(muid)
    .fetch_optional(conn)
    .await
}

/// Whether `user_id` is a current member of `college` ([`current`]).
///
/// # Errors
/// A failed query.
pub async fn is_current(conn: &mut MySqlConnection, college: &str, user_id: &str) -> sqlx::Result<bool> {
    let w = current(college);
    let sql = format!("SELECT EXISTS (SELECT 1 FROM `user` u WHERE u.id = ? AND {})", w.sql());
    let args = std::iter::once(Arg::Str(user_id.to_owned())).chain(w.args().iter().cloned());
    platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), args).fetch_one(conn).await
}

/// Whether `user_id` holds (verified, active, unrevoked) a role titled `title` (the collation compares).
///
/// # Errors
/// A failed query.
pub async fn holds(conn: &mut MySqlConnection, user_id: &str, title: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? \
         AND r.title = ? AND ",
        platform::held_link!("l"),
        ")"
    ))
    .bind(user_id)
    .bind(title)
    .fetch_one(conn)
    .await
}

/// A held role link of someone whose campus is the college.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Holder {
    /// The role link.
    pub id: String,
    /// Its holder.
    pub user_id: String,
}

/// The query of [`holders`], with `{}` for [`campus_of`]: the role id binds first.
pub const HOLDERS: &str = concat!(
    "SELECT l.id, l.user_id FROM user_role_link l JOIN `user` u ON u.id = l.user_id WHERE l.role_id = ? AND ",
    platform::held_link!("l"),
    " AND {} ORDER BY l.id FOR UPDATE OF l"
);

/// The held links of `role_id` whose holders' campus is `college`, by id, locked until the transaction
/// ends (only the links: the accounts are locked first by the caller).
///
/// # Errors
/// A failed query.
pub async fn holders(conn: &mut MySqlConnection, college: &str, role_id: &str) -> sqlx::Result<Vec<Holder>> {
    let w = campus_of(college);
    let sql = HOLDERS.replace("{}", &w.sql());
    let args = std::iter::once(Arg::Str(role_id.to_owned())).chain(w.args().iter().cloned());
    platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), args).fetch_all(conn).await
}

/// The id of the role titled `title` (the first by id; the collation compares).
///
/// # Errors
/// A failed query.
pub async fn role_id(conn: &mut MySqlConnection, title: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT id FROM role WHERE title = ? ORDER BY id LIMIT 1").bind(title).fetch_optional(conn).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holders_lock_only_held_links_of_campus_users() {
        assert!(HOLDERS.contains("l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL"), "{HOLDERS}");
        assert!(HOLDERS.ends_with("FOR UPDATE OF l"));
        assert_eq!(HOLDERS.matches('?').count(), 1);
        assert_eq!(HOLDERS.matches("{}").count(), 1);
    }

    #[test]
    fn a_campus_is_the_newest_verified_college_link_of_an_active_account() {
        let w = campus_of("c");
        for term in ["mo.org_type = 'College'", "mo.id = ?", "m.verified = 1", platform::db::ACTIVE, NEWEST] {
            assert!(w.sql().contains(term), "{term} in {}", w.sql());
        }
        assert!(NEWEST.contains("nlo.org_type = 'College'") && NEWEST.contains("nl.verified = 1"));
        assert_eq!(current("c").args(), w.args());
    }
}

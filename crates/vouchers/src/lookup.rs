//! The holder, task and duplicate lookups of the create, edit and import.
//!
//! W5-KV-9: a holder named by muid matches as SQL compares (the column's
//! collation); one named by email must equal the account's email after
//! lowercasing; more than one match is refused. Only active accounts hold
//! vouchers (Django's `ActiveUserManager`). W5-KV-11: deleted tasks are
//! refused; inactive ones are allowed, as in Django.

use chrono::{Datelike, NaiveDate, NaiveDateTime};
use platform::sql::Arg;
use sqlx::MySqlConnection;

/// The holder refusal.
pub const BAD_USER: &str = "Enter a valid user";
/// The task refusal.
pub const BAD_TASK: &str = "Enter a valid task";
/// Two live tasks under one hashtag.
pub const SHARED_HASHTAG: &str = "Multiple tasks share this hashtag; contact an admin to resolve the duplicate.";

/// One candidate holder of a muid-or-email lookup.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Candidate {
    /// `user.id`.
    pub id: String,
    /// `user.email`.
    pub email: String,
    /// Whether the muid matched (as SQL compares).
    pub by_muid: bool,
}

/// The one holder `given` names among `found`, or `None`.
///
/// ```
/// use vouchers::lookup::{Candidate, holder};
/// let c = |id: &str, email: &str, by_muid| Candidate { id: id.into(), email: email.into(), by_muid };
/// assert_eq!(holder("A@X.org", &[c("1", "a@x.org", false)]), Some("1".into()));
/// assert_eq!(holder("a@x.org", &[c("1", "á@x.org", false)]), None, "an accent fold is no match");
/// assert_eq!(holder("asha@mulearn", &[c("1", "a@x.org", true)]), Some("1".into()));
/// assert_eq!(holder("a@x.org", &[c("1", "b@x.org", true), c("2", "a@x.org", false)]), None, "two matches");
/// ```
#[must_use]
pub fn holder(given: &str, found: &[Candidate]) -> Option<String> {
    let wanted = given.to_lowercase();
    let mut kept = found.iter().filter(|c| c.by_muid || c.email.to_lowercase() == wanted);
    match (kept.next(), kept.next()) {
        (Some(one), None) => Some(one.id.clone()),
        _ => None,
    }
}

/// The active account `given` (a muid or an email) names.
///
/// # Errors
/// A database error.
pub async fn user(conn: &mut MySqlConnection, given: &str) -> sqlx::Result<Option<String>> {
    let found: Vec<Candidate> = sqlx::query_as(concat!(
        "SELECT u.id, u.email, (u.muid = ?) AS by_muid FROM `user` u WHERE (u.muid = ? OR u.email = ?) AND ",
        platform::active_user!(),
        " LIMIT 3"
    ))
    .bind(given)
    .bind(given)
    .bind(given)
    .fetch_all(conn)
    .await?;
    Ok(holder(given, &found))
}

/// The live task under `hashtag`, or the refusal text.
///
/// # Errors
/// A database error.
pub async fn task(conn: &mut MySqlConnection, hashtag: &str) -> sqlx::Result<Result<String, &'static str>> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM task_list WHERE hashtag = ? AND is_deleted = 0 LIMIT 2")
        .bind(hashtag)
        .fetch_all(conn)
        .await?;
    Ok(match ids.as_slice() {
        [] => Err(BAD_TASK),
        [one] => Ok(one.clone()),
        _ => Err(SHARED_HASHTAG),
    })
}

/// The duplicate rule's key: holder, task, month and week.
#[derive(Debug, Clone, PartialEq, Eq, Hash, sqlx::FromRow)]
pub struct Key {
    /// `user_id`.
    pub user_id: String,
    /// `task_id`.
    pub task_id: String,
    /// `month`.
    pub month: String,
    /// `week`.
    pub week: Option<String>,
}

/// `[start, end)` of the UTC year of `now` (`created_at__year`).
///
/// ```
/// let now = chrono::NaiveDate::from_ymd_opt(2026, 7, 9).unwrap().and_hms_opt(1, 2, 3).unwrap();
/// let (start, end) = vouchers::lookup::year_of(now);
/// assert_eq!((start.to_string(), end.to_string()), ("2026-01-01 00:00:00".into(), "2027-01-01 00:00:00".into()));
/// ```
#[must_use]
pub fn year_of(now: NaiveDateTime) -> (NaiveDateTime, NaiveDateTime) {
    let first = |y: i32| NaiveDate::from_ymd_opt(y, 1, 1).unwrap_or_default().and_time(chrono::NaiveTime::MIN);
    (first(now.year()), first(now.year() + 1))
}

/// Whether another voucher of this year (not `except`) has `key`.
///
/// # Errors
/// A database error.
pub async fn duplicate(
    conn: &mut MySqlConnection,
    key: &Key,
    now: NaiveDateTime,
    except: Option<&str>,
) -> sqlx::Result<bool> {
    let (start, end) = year_of(now);
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM voucher_log WHERE user_id = ? AND task_id = ? AND month = ? AND week <=> ? \
         AND created_at >= ? AND created_at < ? AND id <> ? LIMIT 1",
    )
    .bind(&key.user_id)
    .bind(&key.task_id)
    .bind(&key.month)
    .bind(&key.week)
    .bind(start)
    .bind(end)
    .bind(except.unwrap_or(""))
    .fetch_optional(conn)
    .await?;
    Ok(found.is_some())
}

/// The keys this year's vouchers of `users` already hold: one query.
///
/// # Errors
/// A database error.
pub async fn keys_of(conn: &mut MySqlConnection, users: &[String], now: NaiveDateTime) -> sqlx::Result<Vec<Key>> {
    let (start, end) = year_of(now);
    platform::sql::fetch_in(
        conn,
        "SELECT user_id, task_id, month, week FROM voucher_log WHERE created_at >= ? AND created_at < ? \
         AND user_id IN ({ids})",
        &[Arg::Time(start), Arg::Time(end)],
        users,
    )
    .await
}

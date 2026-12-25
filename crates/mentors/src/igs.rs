//! A mentor's interest groups: the preferred ids of the applications, the
//! MENTOR IG links and the `IG_MENTOR` grants (Django
//! `dash_mentor_helper.get_effective_ig_ids`, `reconcile_mentor_ig_links`,
//! `reconcile_mentor_ig_grants`, `release_mentor_ig_links`).
//!
//! A mentor's active groups are the union of the preferred ids of every
//! approved application, so one application never takes away a group
//! another still grants. Each step is a set query over the whole list,
//! never one query per group.

use std::collections::BTreeSet;

use platform::sql::{Arg, fetch_in, query_in};
use platform::time::{now_micros, whole_second};
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::model::distinct_ids;

/// The ids a `preferred_ig_ids` value holds, as strings, blanks left out
/// (`str(i) for i in ids if i`).
///
/// ```
/// use serde_json::json;
/// assert_eq!(mentors::igs::stored(Some(&json!(["a", "", null, 7]))), ["a", "7"]);
/// assert!(mentors::igs::stored(Some(&json!("a"))).is_empty());
/// assert!(mentors::igs::stored(None).is_empty());
/// ```
pub fn stored(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(items)) = value else { return Vec::new() };
    items
        .iter()
        .filter_map(|v| match v {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .collect()
}

/// The ids among `ids` that name an interest group, as the table spells
/// them; `active_only` keeps the active ones (`_active_ig_ids`).
///
/// # Errors
/// A failed query.
pub async fn known(conn: &mut MySqlConnection, ids: &[String], active_only: bool) -> sqlx::Result<BTreeSet<String>> {
    let sql = if active_only {
        "SELECT id FROM interest_group WHERE id IN ({ids}) AND status = 'active'"
    } else {
        "SELECT id FROM interest_group WHERE id IN ({ids})"
    };
    let rows: Vec<(String,)> = fetch_in(conn, sql, &[], &distinct_ids(ids)).await?;
    Ok(rows.into_iter().map(|(id,)| id.to_lowercase()).collect())
}

/// The groups `user_id` would mentor if `preferred` were in effect for one
/// application, unioned with every other approved application of theirs
/// (`get_effective_ig_ids`; `exclude` is the application itself). Lower-cased.
///
/// # Errors
/// A failed query.
pub async fn effective(
    conn: &mut MySqlConnection,
    user_id: &str,
    preferred: &[String],
    exclude: Option<&str>,
) -> sqlx::Result<BTreeSet<String>> {
    let rows: Vec<(Option<platform::json_text::JsonText>,)> = sqlx::query_as(
        "SELECT CAST(preferred_ig_ids AS CHAR) FROM mentor_application WHERE user_id = ? AND status = 'APPROVED' AND NOT (id <=> ?)",
    )
    .bind(user_id)
    .bind(exclude)
    .fetch_all(&mut *conn)
    .await?;
    let mut all: BTreeSet<String> = distinct_ids(preferred).into_iter().collect();
    for (ids,) in rows {
        all.extend(distinct_ids(stored(ids.as_ref().map(|j| &j.0))));
    }
    Ok(all)
}

/// Makes `user_id`'s active MENTOR IG links exactly `desired` (the groups
/// that exist): new links are created, old ones reactivated, the rest
/// deactivated (`reconcile_mentor_ig_links`). Other link types are never
/// touched.
///
/// # Errors
/// A failed query.
pub async fn set_links(
    conn: &mut MySqlConnection,
    user_id: &str,
    desired: &BTreeSet<String>,
    actor: &str,
) -> sqlx::Result<()> {
    let wanted: Vec<String> =
        known(conn, &desired.iter().cloned().collect::<Vec<_>>(), false).await?.into_iter().collect();
    // Django's `get_current_utc_time()`: whole seconds (no `auto_now` here).
    let now = whole_second(now_micros());
    let off = format!(
        "UPDATE user_ig_link SET is_active = 0, unassigned_at = ? WHERE user_id = ? AND assignment_type = 'MENTOR' \
         AND is_active = 1{}",
        if wanted.is_empty() { "" } else { " AND ig_id NOT IN ({ids})" }
    );
    query_in(&off, &[Arg::Time(now), Arg::Str(user_id.to_owned())], &wanted).execute(&mut *conn).await?;
    if wanted.is_empty() {
        return Ok(());
    }
    let on = "UPDATE user_ig_link SET is_active = 1, unassigned_at = NULL, assigned_by = ? \
              WHERE user_id = ? AND assignment_type = 'MENTOR' AND is_active = 0 AND ig_id IN ({ids})";
    query_in(on, &[Arg::Str(actor.to_owned()), Arg::Str(user_id.to_owned())], &wanted).execute(&mut *conn).await?;
    let have: Vec<(String,)> = fetch_in(
        &mut *conn,
        "SELECT LOWER(ig_id) FROM user_ig_link WHERE user_id = ? AND assignment_type = 'MENTOR' AND ig_id IN ({ids})",
        &[Arg::Str(user_id.to_owned())],
        &wanted,
    )
    .await?;
    let have: BTreeSet<String> = have.into_iter().map(|(id,)| id).collect();
    let missing: Vec<&String> = wanted.iter().filter(|id| !have.contains(*id)).collect();
    if missing.is_empty() {
        return Ok(());
    }
    let sql = format!(
        "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active, assigned_by) \
         VALUES {}",
        platform::sql::repeat_row("(?, ?, ?, ?, ?, 'MENTOR', 1, ?)", missing.len())
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for ig in missing {
        q = q.bind(uuid::Uuid::new_v4().to_string()).bind(user_id).bind(ig).bind(actor).bind(now).bind(actor);
    }
    q.execute(conn).await?;
    Ok(())
}

/// The `IG_MENTOR` grant rows of one application (`(id, lower-cased
/// scope_id, active)`) split into the ids to deactivate, the ids to
/// reactivate and the `wanted` groups no row covers.
///
/// ```
/// let rows = [
///     ("g1".to_owned(), Some("a".to_owned()), true),
///     ("g2".to_owned(), Some("b".to_owned()), false),
///     ("g3".to_owned(), Some("c".to_owned()), true),
/// ];
/// let wanted = ["b".to_owned(), "c".to_owned(), "d".to_owned()];
/// let (off, on, missing) = mentors::igs::grant_plan(&rows, &wanted);
/// assert_eq!((off, on), (vec!["g1"], vec!["g2"]));
/// assert_eq!(missing, ["d"]);
/// ```
#[must_use]
pub fn grant_plan<'a>(
    rows: &'a [(String, Option<String>, bool)],
    wanted: &'a [String],
) -> (Vec<&'a str>, Vec<&'a str>, Vec<&'a String>) {
    let is_wanted = |scope: &Option<String>| scope.as_ref().is_some_and(|s| wanted.contains(s));
    let off = rows.iter().filter(|(_, scope, on)| *on && (wanted.is_empty() || scope.is_some() && !is_wanted(scope)));
    let on = rows.iter().filter(|(_, scope, on)| !*on && is_wanted(scope));
    let missing = wanted.iter().filter(|ig| !rows.iter().any(|(_, scope, _)| scope.as_ref() == Some(*ig)));
    (off.map(|r| r.0.as_str()).collect(), on.map(|r| r.0.as_str()).collect(), missing.collect())
}

/// Makes the active `IG_MENTOR` grants of application `app_id` exactly
/// `desired` (the groups that exist), reactivating old grants before
/// creating new ones (`reconcile_mentor_ig_grants`). Other scope types are
/// never touched. Grants carry no `mentor_id`, as Django writes them.
///
/// The rows are read by application and changed by primary key: an update
/// filtered on the group picks the scope index and locks the grants of
/// every other mentor of that group.
///
/// # Errors
/// A failed query.
pub async fn set_grants(conn: &mut MySqlConnection, app_id: &str, desired: &[String], actor: &str) -> sqlx::Result<()> {
    let wanted: Vec<String> = known(conn, desired, false).await?.into_iter().collect();
    let rows: Vec<(String, Option<String>, bool)> = sqlx::query_as(
        "SELECT id, LOWER(scope_id), is_active FROM mentor_scope_grant \
         WHERE application_id = ? AND scope_type = 'IG_MENTOR' ORDER BY id",
    )
    .bind(app_id)
    .fetch_all(&mut *conn)
    .await?;
    let (off, on, missing) = grant_plan(&rows, &wanted);
    // Django's `get_current_utc_time()`: whole seconds (no `auto_now` here).
    let now = whole_second(now_micros());
    if !off.is_empty() {
        let sql = "UPDATE mentor_scope_grant SET is_active = 0, revoked_by = ?, revoked_at = ? \
                   WHERE is_active = 1 AND id IN ({ids})";
        query_in(sql, &[Arg::Str(actor.to_owned()), Arg::Time(now)], &off).execute(&mut *conn).await?;
    }
    if !on.is_empty() {
        let sql = "UPDATE mentor_scope_grant SET is_active = 1, revoked_by = NULL, revoked_at = NULL \
                   WHERE is_active = 0 AND id IN ({ids})";
        query_in(sql, &[], &on).execute(&mut *conn).await?;
    }
    if missing.is_empty() {
        return Ok(());
    }
    let sql = format!(
        "INSERT INTO mentor_scope_grant (id, scope_type, scope_id, is_active, granted_by, granted_at, application_id) \
         VALUES {}",
        platform::sql::repeat_row("(?, 'IG_MENTOR', ?, 1, ?, ?, ?)", missing.len())
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for ig in missing {
        q = q.bind(uuid::Uuid::new_v4().to_string()).bind(ig).bind(actor).bind(now).bind(app_id);
    }
    q.execute(conn).await?;
    Ok(())
}

/// Deactivates `user_id`'s MENTOR links to `ig_ids` that no approved
/// application other than `exclude` still claims (`release_mentor_ig_links`).
///
/// # Errors
/// A failed query.
pub async fn release(conn: &mut MySqlConnection, user_id: &str, ig_ids: &[String], exclude: &str) -> sqlx::Result<()> {
    let claimed = effective(conn, user_id, &[], Some(exclude)).await?;
    let free: Vec<String> = distinct_ids(ig_ids).into_iter().filter(|id| !claimed.contains(id)).collect();
    if free.is_empty() {
        return Ok(());
    }
    query_in(
        "UPDATE user_ig_link SET is_active = 0, unassigned_at = ? WHERE user_id = ? AND assignment_type = 'MENTOR' \
         AND is_active = 1 AND ig_id IN ({ids})",
        &[Arg::Time(whole_second(now_micros())), Arg::Str(user_id.to_owned())],
        &free,
    )
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stored_ids_skip_blanks_and_non_lists() {
        assert_eq!(stored(Some(&json!(["x", "y"]))), ["x", "y"]);
        assert_eq!(stored(Some(&json!(null))), Vec::<String>::new());
        assert_eq!(stored(Some(&json!({"a": 1}))), Vec::<String>::new());
        assert_eq!(stored(Some(&json!([false, "z"]))), ["z"]);
    }

    fn row(id: &str, scope: Option<&str>, on: bool) -> (String, Option<String>, bool) {
        (id.to_owned(), scope.map(str::to_owned), on)
    }

    #[test]
    fn grant_plan_matches_the_reconcile_rules() {
        let rows =
            [row("a", Some("x"), true), row("b", Some("y"), false), row("c", None, true), row("d", Some("y"), false)];
        // Nothing wanted: every active grant goes, a NULL scope included.
        let none: [String; 0] = [];
        assert_eq!(grant_plan(&rows, &none), (vec!["a", "c"], vec![], vec![]));
        // A NULL scope is neither kept nor dropped by a list; both old rows return.
        let y = ["y".to_owned()];
        assert_eq!(grant_plan(&rows, &y), (vec!["a"], vec!["b", "d"], vec![]));
        let x = ["x".to_owned(), "z".to_owned()];
        let (off, on, missing) = grant_plan(&rows, &x);
        assert_eq!((off, on), (Vec::<&str>::new(), Vec::<&str>::new()));
        assert_eq!(missing, ["z"]);
    }
}

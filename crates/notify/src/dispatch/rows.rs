//! The personal rows a typed dispatch writes (`_write_notifications`,
//! service.py:202-297) and the dedupe check in front of them.
//!
//! Django inserts with `ignore_conflicts`, so a repeat of a
//! `(user, dedupe_key)` is silently skipped. Here the keys already written
//! are read first (one query), so only new rows are written, badged and
//! pushed; the `INSERT` still ignores a duplicate key a concurrent dispatch
//! wrote meanwhile, but any other failure (a missing user) is an error.

use std::collections::HashSet;

use platform::py::prefix;
use platform::sql::repeat_row;
use platform::time::now_micros;
use sqlx::{AssertSqlSafe, MySqlConnection};

use super::kind::Kind;
use crate::ids::new_hex;

/// Rows per `INSERT` (Django's `bulk_create` batch size).
const BATCH: usize = 1000;

/// Pairs per dedupe lookup.
const LOOKUP: usize = 500;

/// One `VALUES` row of [`insert`]: unread and unarchived.
const ROW: &str = "(?, ?, ?, ?, ?, ?, CAST(? AS JSON), ?, ?, ?, 0, 0, ?, ?, ?, ?)";

/// What every recipient of one dispatch gets.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fields<'a> {
    pub(crate) kind: Kind,
    pub(crate) title: &'a str,
    pub(crate) body: &'a str,
    /// The producer's context, as JSON text.
    pub(crate) context: &'a str,
    pub(crate) entity_type: Option<&'a str>,
    pub(crate) entity_id: Option<&'a str>,
    pub(crate) actor_id: Option<&'a str>,
    pub(crate) dedupe_key: Option<&'a str>,
    pub(crate) redirect_url: Option<&'a str>,
}

impl Fields<'_> {
    /// The fields cut to the `notification` column widths, as MySQL cut
    /// Django's ignored-conflict insert.
    fn fitted(&self) -> Self {
        Self {
            kind: self.kind,
            title: prefix(self.title, 50),
            body: prefix(self.body, 200),
            context: self.context,
            entity_type: self.entity_type.map(|t| prefix(t, 40)),
            entity_id: self.entity_id.map(|e| prefix(e, 36)),
            actor_id: self.actor_id,
            dedupe_key: self.dedupe_key.map(|k| prefix(k, 160)),
            redirect_url: self.redirect_url.map(|u| prefix(u, 255)),
        }
    }
}

/// The `(user_id, dedupe_key)` pairs of `pairs` that already have a row.
pub(crate) async fn written(
    conn: &mut MySqlConnection,
    pairs: &[(&str, &str)],
) -> sqlx::Result<HashSet<(String, String)>> {
    let mut found = HashSet::new();
    for chunk in pairs.chunks(LOOKUP) {
        let sql = format!(
            "SELECT user_id, dedupe_key FROM notification WHERE (user_id, dedupe_key) IN ({})",
            repeat_row("(?, ?)", chunk.len())
        );
        let q = chunk.iter().fold(sqlx::query_as(AssertSqlSafe(sql)), |q, (u, k)| q.bind(*u).bind(prefix(k, 160)));
        found.extend(q.fetch_all(&mut *conn).await?);
    }
    Ok(found)
}

/// Writes one row for each `(fields, user)` whose account still exists
/// ([`crate::write::live`]); `created_by` names the writing account of each.
pub(crate) async fn insert(
    conn: &mut MySqlConnection,
    rows: &[(&Fields<'_>, &str)],
    created_by: impl Fn(&Fields<'_>, &str) -> String,
) -> sqlx::Result<()> {
    let now = now_micros();
    let users: Vec<&str> = rows.iter().map(|(_, u)| *u).collect();
    let alive = crate::write::live(conn, &users).await?;
    let rows: Vec<&(&Fields<'_>, &str)> = rows.iter().filter(|(_, u)| alive.contains(*u)).collect();
    for chunk in rows.chunks(BATCH) {
        let sql = format!(
            "INSERT INTO notification (id, user_id, type, category, title, description, context, entity_type, \
             entity_id, actor_id, is_read, is_archived, dedupe_key, redirect_url, created_by, created_at) VALUES {} \
             ON DUPLICATE KEY UPDATE id = id",
            repeat_row(ROW, chunk.len())
        );
        let mut q = sqlx::query(AssertSqlSafe(sql));
        for &&(given, user) in chunk {
            let f = given.fitted();
            q = q
                .bind(new_hex())
                .bind(user)
                .bind(f.kind.as_str())
                .bind(f.kind.category().as_str())
                .bind(f.title)
                .bind(f.body)
                .bind(f.context)
                .bind(f.entity_type)
                .bind(f.entity_id)
                .bind(f.actor_id)
                .bind(f.dedupe_key)
                .bind(f.redirect_url)
                .bind(created_by(given, user))
                .bind(now);
        }
        q.execute(&mut *conn).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_cut_to_the_column_widths() {
        let long = "é".repeat(300);
        let f = Fields {
            kind: Kind::LcInvite,
            title: &long,
            body: &long,
            context: "{}",
            entity_type: Some(&long),
            entity_id: Some(&long),
            actor_id: Some("a"),
            dedupe_key: Some(&long),
            redirect_url: Some(&long),
        };
        let fit = f.fitted();
        let n = |s: Option<&str>| s.map(|s| s.chars().count());
        assert_eq!((fit.title.chars().count(), fit.body.chars().count()), (50, 200));
        assert_eq!((n(fit.entity_type), n(fit.entity_id), n(fit.dedupe_key)), (Some(40), Some(36), Some(160)));
        assert_eq!((n(fit.redirect_url), fit.actor_id, fit.kind), (Some(255), Some("a"), Kind::LcInvite));
    }
}

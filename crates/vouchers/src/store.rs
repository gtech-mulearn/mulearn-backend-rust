//! Issuing vouchers: the one writer of new `voucher_log` rows, shared by
//! the create route and the import.
//!
//! Under [`Lock`], in one transaction: the year's duplicate keys of the
//! holders are read (one query), every draft that repeats one is left out,
//! the rest get the next codes of the day, go in by multi-row inserts and
//! get one audit row each (W5-KV-1, W5-KV-2). Audit rows name a voucher by
//! its code, which keeps a deleted voucher's code from being issued again.

use std::collections::HashSet;
use std::hash::BuildHasher;

use chrono::NaiveDateTime;
use platform::audit::{self, Action, Entry};
use platform::envelope::ApiResult;
use platform::sql::repeat_row;
use serde_json::{Value, json};
use sqlx::{Connection, MySqlConnection, MySqlPool};

use crate::code::{self, Lock};
use crate::lookup::{self, Key};

/// The audit rows' `entity_name`.
pub const ENTITY: &str = "voucher_log";

/// Rows per `INSERT`: 13 values a row, far below MySQL's 65,535 placeholders.
const CHUNK: usize = 500;

/// A voucher to issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// Holder, task, month and week.
    pub key: Key,
    /// `karma`, 1 to 2,147,483,647.
    pub karma: i32,
    /// `description`.
    pub description: Option<String>,
    /// `event`.
    pub event: Option<String>,
}

/// A voucher issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issued {
    /// The draft's position in the list given.
    pub at: usize,
    /// The new `id`.
    pub id: String,
    /// The new `code`.
    pub code: String,
}

/// What [`issue`] did with each draft.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The vouchers written, in draft order.
    pub issued: Vec<Issued>,
    /// Positions of the drafts refused as duplicates of this year's vouchers.
    pub duplicates: Vec<usize>,
}

/// What an audit row keeps of a voucher.
#[must_use]
pub fn audit_data(id: &str, code: &str, draft: &Draft) -> Value {
    json!({
        "id": id,
        "code": code,
        "user_id": draft.key.user_id,
        "task_id": draft.key.task_id,
        "karma": draft.karma,
        "month": draft.key.month,
        "week": draft.key.week,
        "description": draft.description,
        "event": draft.event,
    })
}

/// The positions of `drafts` whose key `existing` already holds.
///
/// ```
/// use std::collections::HashSet;
/// use vouchers::lookup::Key;
/// use vouchers::store::{Draft, repeats};
/// let key = |u: &str| Key { user_id: u.into(), task_id: "t".into(), month: "May".into(), week: None };
/// let draft = |u: &str| Draft { key: key(u), karma: 1, description: None, event: None };
/// let existing: HashSet<Key> = [key("b")].into();
/// assert_eq!(repeats(&[draft("a"), draft("b")], &existing), [1]);
/// ```
#[must_use]
pub fn repeats<S: BuildHasher>(drafts: &[Draft], existing: &HashSet<Key, S>) -> Vec<usize> {
    drafts.iter().enumerate().filter(|(_, d)| existing.contains(&d.key)).map(|(i, _)| i).collect()
}

/// Issues `drafts` by `actor` at `now` (whole seconds), audited as
/// `action`.
///
/// # Errors
/// A database error, or 503 when the code lock stays busy.
pub async fn issue(
    pool: &MySqlPool,
    actor: &str,
    action: Action,
    drafts: &[Draft],
    now: NaiveDateTime,
) -> ApiResult<Outcome> {
    let mut lock = Lock::take(pool).await?;
    let outcome = write(lock.conn(), actor, action, drafts, now).await?;
    lock.release().await?;
    Ok(outcome)
}

/// [`issue`]'s transaction, on the connection holding the lock.
async fn write(
    conn: &mut MySqlConnection,
    actor: &str,
    action: Action,
    drafts: &[Draft],
    now: NaiveDateTime,
) -> sqlx::Result<Outcome> {
    let mut tx = conn.begin().await?;
    let holders: Vec<String> =
        drafts.iter().map(|d| d.key.user_id.clone()).collect::<HashSet<_>>().into_iter().collect();
    let existing: HashSet<Key> = lookup::keys_of(&mut tx, &holders, now).await?.into_iter().collect();
    let duplicates = repeats(drafts, &existing);
    let fresh: Vec<usize> = (0..drafts.len()).filter(|i| !duplicates.contains(i)).collect();
    let codes = code::next(&mut tx, &code::prefix(now.date()), fresh.len()).await?;
    let issued: Vec<Issued> =
        fresh.iter().zip(codes).map(|(&at, code)| Issued { at, id: uuid::Uuid::new_v4().to_string(), code }).collect();
    for chunk in issued.chunks(CHUNK) {
        insert(&mut tx, actor, drafts, chunk, now).await?;
    }
    let entries = issued
        .iter()
        .map(|v| Entry {
            action,
            actor_id: actor,
            subject_id: Some(&drafts[v.at].key.user_id),
            ig_id: None,
            entity_name: ENTITY,
            entity_id: &v.code,
            old_data: None,
            new_data: Some(audit_data(&v.id, &v.code, &drafts[v.at])),
            remarks: None,
        })
        .collect();
    audit::record_many(&mut tx, entries).await?;
    tx.commit().await?;
    Ok(Outcome { issued, duplicates })
}

/// One multi-row insert of `chunk`.
async fn insert(
    conn: &mut MySqlConnection,
    actor: &str,
    drafts: &[Draft],
    chunk: &[Issued],
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    let sql = format!(
        "INSERT INTO voucher_log (id, code, user_id, task_id, karma, week, month, claimed, event, description, \
         updated_by, updated_at, created_by, created_at) VALUES {}",
        repeat_row("(?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?, ?, ?, ?)", chunk.len())
    );
    let q = chunk.iter().fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, v| {
        let d = &drafts[v.at];
        q.bind(v.id.clone())
            .bind(v.code.clone())
            .bind(d.key.user_id.clone())
            .bind(d.key.task_id.clone())
            .bind(d.karma)
            .bind(d.key.week.clone())
            .bind(d.key.month.clone())
            .bind(d.event.clone())
            .bind(d.description.clone())
            .bind(actor.to_owned())
            .bind(now)
            .bind(actor.to_owned())
            .bind(now)
    });
    q.execute(conn).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_audit_data_names_the_voucher_and_every_written_field() {
        let key = Key { user_id: "u".into(), task_id: "t".into(), month: "May".into(), week: Some("W1".into()) };
        let d = Draft { key, karma: 9, description: Some("d".into()), event: None };
        let v = audit_data("i", "P0101260001", &d);
        assert_eq!(
            v,
            json!({"id": "i", "code": "P0101260001", "user_id": "u", "task_id": "t", "karma": 9, "month": "May",
                   "week": "W1", "description": "d", "event": null})
        );
    }
}

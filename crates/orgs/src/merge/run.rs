//! A merge, in the caller's transaction: both organisations locked, every
//! [`RELATIONS`] entry's statements run, the destination's `college` row
//! rule applied, the source deleted, and an audit row (W3-ORG-26). Shared
//! by `merge_organizations/` and `transfer/`
//! (owner Q2; W3-ORG-7: Django's transfer moved only memberships and
//! deleted the rest with the source, outside a transaction).

use platform::audit::Action;
use platform::sql::Arg;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::preview;
use super::relations::RELATIONS;
use crate::institute::write::{self, ENTITY, Stored};
use crate::kind::OrgType;
use crate::trail::{self, About};

/// The organisation with id `id` (compared as the key compares).
///
/// # Errors
/// A failed query.
pub async fn by_id(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Stored>> {
    sqlx::query_as("SELECT id, title, code, org_type, affiliation_id, district_id FROM organization WHERE id = ?")
        .bind(id)
        .fetch_optional(conn)
        .await
}

/// The organisation with code `code` (compared folded, as Django's filter).
///
/// # Errors
/// A failed query.
pub async fn by_code(conn: &mut MySqlConnection, code: &str) -> sqlx::Result<Option<Stored>> {
    sqlx::query_as("SELECT id, title, code, org_type, affiliation_id, district_id FROM organization WHERE code = ?")
        .bind(code)
        .fetch_optional(conn)
        .await
}

/// Both organisations, locked in id order, so two merges of one pair wait
/// for each other instead of deadlocking: `(dest, source)`, each `None`
/// when gone.
///
/// # Errors
/// A failed query.
pub async fn lock_pair(
    conn: &mut MySqlConnection,
    dest: &str,
    source: &str,
) -> sqlx::Result<(Option<Stored>, Option<Stored>)> {
    let rows: Vec<Stored> = sqlx::query_as(
        "SELECT id, title, code, org_type, affiliation_id, district_id FROM organization WHERE id IN (?, ?)
          ORDER BY id FOR UPDATE",
    )
    .bind(dest)
    .bind(source)
    .fetch_all(conn)
    .await?;
    Ok(pair(rows, dest))
}

/// Locked rows as `(dest, source)`: the row with id `dest`, and the other.
fn pair(rows: Vec<Stored>, dest: &str) -> (Option<Stored>, Option<Stored>) {
    let (d, s): (Vec<Stored>, Vec<Stored>) = rows.into_iter().partition(|r| r.id == dest);
    (d.into_iter().next(), s.into_iter().next())
}

/// Whether the organisation is a College (its type compared folded).
pub fn is_college(org: &Stored) -> bool {
    OrgType::parse(&org.org_type) == Some(OrgType::College)
}

/// What a merge changed: by `table.column`, the source rows moved and deleted.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Moved {
    /// Rows moved to the destination.
    pub moved: Map<String, Value>,
    /// Source rows deleted because the destination has its own.
    pub deleted: Map<String, Value>,
}

impl Moved {
    fn add(&mut self, name: &str, sql: &str, rows: u64) {
        if rows == 0 || sql.contains("SET d.verified") {
            return;
        }
        let to = if sql.starts_with("DELETE") { &mut self.deleted } else { &mut self.moved };
        to.insert(name.to_owned(), json!(rows));
    }
}

/// Merges `source` into `dest`, both locked by [`lock_pair`]: every
/// relation's rows, the destination's `college` row (a College keeps or
/// gains one, any other type has none), the source deleted, and an audit
/// row by `by` as `action` about the source. Its counts.
///
/// # Errors
/// A failed statement.
pub async fn merge(
    conn: &mut MySqlConnection,
    dest: &Stored,
    source: &Stored,
    by: &str,
    action: Action,
) -> sqlx::Result<Moved> {
    let college = is_college(dest);
    let mut moved = Moved::default();
    for relation in &RELATIONS {
        for (sql, ids) in relation.statements(college) {
            let bound: Vec<Arg> = preview::args(&ids, &dest.id, &source.id);
            let done = platform::sql::execute(&mut *conn, sql.clone(), bound).await?;
            moved.add(&relation.name(), &sql, done);
        }
    }
    let now = platform::time::now_micros();
    let kind = OrgType::parse(&dest.org_type);
    if let Some(kind) = kind {
        write::sync_college(&mut *conn, &dest.id, kind, by, now).await?;
    }
    sqlx::query("DELETE FROM organization WHERE id = ?").bind(&source.id).execute(&mut *conn).await?;
    let about = About { entity: ENTITY, id: &source.id, subject: None };
    let after = json!({"into": dest.id, "moved": moved.moved, "deleted": moved.deleted});
    trail::record(conn, action, by, about, Some(source.audited()), Some(after)).await?;
    Ok(moved)
}

/// An organisation of type `kind` with id `id`, for unit tests.
#[cfg(test)]
pub(crate) fn sample(id: &str, kind: &str) -> Stored {
    Stored {
        id: id.into(),
        title: "t".into(),
        code: "c".into(),
        org_type: kind.into(),
        affiliation_id: None,
        district_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_split_moves_and_deletes_and_skip_the_verified_step() {
        let mut m = Moved::default();
        m.add("t.c", "UPDATE `t` SET `c` = ? WHERE `c` = ?", 3);
        m.add("t.c", "DELETE s FROM `t` s JOIN `t` d ON d.`c` = ? WHERE s.`c` = ?", 2);
        m.add("u.c", "UPDATE `u` d JOIN `u` s ON s.`c` = ? SET d.verified = 1 WHERE d.`c` = ?", 4);
        m.add("v.c", "UPDATE `v` SET `c` = ? WHERE `c` = ?", 0);
        assert_eq!(Value::Object(m.moved), json!({"t.c": 3}));
        assert_eq!(Value::Object(m.deleted), json!({"t.c": 2}));
    }

    use super::sample as org;

    #[test]
    fn only_a_college_is_one() {
        assert!(is_college(&org("i", "college")) && is_college(&org("i", "College")));
        assert!(!is_college(&org("i", "School")) && !is_college(&org("i", "Colleges")));
    }

    #[test]
    fn locked_rows_pair_by_the_destination_id() {
        let (a, b) = (org("a", "School"), org("b", "School"));
        assert_eq!(pair(vec![a.clone(), b.clone()], "b"), (Some(b.clone()), Some(a.clone())));
        assert_eq!(pair(vec![a.clone(), b.clone()], "a"), (Some(a.clone()), Some(b.clone())));
        assert_eq!(pair(vec![a.clone()], "a"), (Some(a.clone()), None));
        assert_eq!(pair(vec![b.clone()], "a"), (None, Some(b)));
        assert_eq!(pair(vec![], "a"), (None, None));
    }
}

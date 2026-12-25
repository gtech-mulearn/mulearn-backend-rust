//! The merge preview's summary (owner Q4; W3-ORG-3: Django's summarised
//! the destination's rows): per [`RELATIONS`] entry, the source's rows that
//! move (`update`) and those deleted (`delete`), each with its exact count
//! and at most [`IDS_SHOWN`] ids in id order. Two queries whatever the
//! number of relations or rows: every count in one, then the ids of the
//! non-empty lines in one `UNION ALL` (Django evaluated every relation in
//! full, three queries each).

use platform::sql::Arg;
use serde_json::{Value, json};
use sqlx::{MySqlConnection, Row};

use super::relations::{Dropped, Id, RELATIONS, Relation};

/// The most ids one line of the summary lists.
pub const IDS_SHOWN: usize = 100;

/// One line of the summary: a relation's source rows that a merge moves or
/// deletes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The relation.
    pub relation: &'static Relation,
    /// `update` (moved) or `delete`.
    pub action: &'static str,
    /// The SQL test on the source's rows `s`.
    pub test: String,
    /// The organisation each `?` of `test` takes.
    pub ids: Vec<Id>,
}

impl Part {
    /// `FROM <table> s WHERE <test>`.
    fn from(&self) -> String {
        format!("FROM `{}` s WHERE {}", self.relation.table, self.test)
    }
}

/// Every possible line, in order, for a destination that is a College or not.
///
/// ```
/// use orgs::merge::preview::parts;
/// let lines = parts(true);
/// assert_eq!((lines[0].action, lines[0].test.as_str()), ("update", "s.`org_id` = ? AND NOT EXISTS (SELECT 1 FROM `user_organization_link` d WHERE d.`org_id` = ? AND d.`user_id` = s.`user_id`)"));
/// assert_eq!(lines[1].action, "delete");
/// assert_eq!(parts(false)[2].action, "delete", "a non-College destination keeps no college row");
/// ```
pub fn parts(dest_is_college: bool) -> Vec<Part> {
    let mut out = Vec::new();
    for relation in &RELATIONS {
        let base = format!("s.`{}` = ?", relation.column);
        let line = |action, test, ids| Part { relation, action, test, ids };
        match relation.dropped(dest_is_college) {
            Dropped::Never => out.push(line("update", base, vec![Id::Source])),
            Dropped::Always => out.push(line("delete", base, vec![Id::Source])),
            Dropped::When(test) => {
                out.push(line("update", format!("{base} AND NOT {test}"), vec![Id::Source, Id::Dest]));
                out.push(line("delete", format!("{base} AND {test}"), vec![Id::Source, Id::Dest]));
            }
        }
    }
    out
}

/// One query counting every line, in order.
///
/// ```
/// use orgs::merge::preview::{count_sql, parts};
/// let sql = count_sql(&parts(true)[2..4]);
/// assert_eq!(sql, "SELECT (SELECT COUNT(*) FROM `college` s WHERE s.`org_id` = ? AND NOT EXISTS (SELECT 1 FROM `college` d WHERE d.`org_id` = ?)), (SELECT COUNT(*) FROM `college` s WHERE s.`org_id` = ? AND EXISTS (SELECT 1 FROM `college` d WHERE d.`org_id` = ?))");
/// ```
pub fn count_sql(parts: &[Part]) -> String {
    let counts: Vec<String> = parts.iter().map(|p| format!("(SELECT COUNT(*) {})", p.from())).collect();
    format!("SELECT {}", counts.join(", "))
}

/// One query for the first [`IDS_SHOWN`] ids of each `(index, line)`, by
/// line index and then id.
///
/// ```
/// use orgs::merge::preview::{ids_sql, parts};
/// let lines = parts(true);
/// assert_eq!(
///     ids_sql(&[(4, &lines[4])]),
///     "(SELECT 4 AS k, CAST(s.id AS CHAR) AS id FROM `org_discord_link` s WHERE s.`org_id` = ? AND NOT EXISTS (SELECT 1 FROM `org_discord_link` d WHERE d.`org_id` = ?) ORDER BY s.id LIMIT 100) ORDER BY k, id"
/// );
/// ```
pub fn ids_sql(lines: &[(usize, &Part)]) -> String {
    let selects: Vec<String> = lines
        .iter()
        .map(|(k, p)| {
            format!("(SELECT {k} AS k, CAST(s.id AS CHAR) AS id {} ORDER BY s.id LIMIT {IDS_SHOWN})", p.from())
        })
        .collect();
    format!("{} ORDER BY k, id", selects.join(" UNION ALL "))
}

/// The values of `ids` for a merge of `source` into `dest`.
pub fn args<'a>(ids: impl IntoIterator<Item = &'a Id>, dest: &str, source: &str) -> Vec<Arg> {
    ids.into_iter()
        .map(|id| {
            Arg::Str(match id {
                Id::Dest => dest.to_owned(),
                Id::Source => source.to_owned(),
            })
        })
        .collect()
}

/// The summary of merging `source` into `dest` (ids), the destination a
/// College or not: `[{model, field_name, count, action, instance_ids}]`,
/// non-empty lines only.
///
/// # Errors
/// A failed query.
pub async fn summary(
    conn: &mut MySqlConnection,
    dest: &str,
    source: &str,
    dest_is_college: bool,
) -> sqlx::Result<Vec<Value>> {
    let lines = parts(dest_is_college);
    let bound = args(lines.iter().flat_map(|p| &p.ids), dest, source);
    let row =
        platform::bind_args!(sqlx::query(sqlx::AssertSqlSafe(count_sql(&lines))), bound).fetch_one(&mut *conn).await?;
    let mut counts = Vec::with_capacity(lines.len());
    for i in 0..lines.len() {
        counts.push(row.try_get::<i64, _>(i)?);
    }
    let shown: Vec<(usize, &Part)> = lines.iter().enumerate().filter(|(i, _)| counts[*i] > 0).collect();
    if shown.is_empty() {
        return Ok(Vec::new());
    }
    let bound = args(shown.iter().flat_map(|(_, p)| &p.ids), dest, source);
    let rows: Vec<(i64, String)> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(ids_sql(&shown))), bound).fetch_all(&mut *conn).await?;
    Ok(shown
        .iter()
        .map(|(k, p)| {
            let ids: Vec<&str> =
                rows.iter().filter(|(i, _)| usize::try_from(*i) == Ok(*k)).map(|(_, id)| id.as_str()).collect();
            json!({
                "model": p.relation.model,
                "field_name": p.relation.field,
                "count": counts[*k],
                "action": p.action,
                "instance_ids": ids,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_relation_has_its_lines_with_one_value_per_mark() {
        for college in [true, false] {
            let lines = parts(college);
            for p in &lines {
                assert_eq!(p.test.matches('?').count(), p.ids.len(), "{}", p.test);
                assert_eq!(p.ids[0], Id::Source);
            }
            let relations: Vec<&str> = lines.iter().map(|p| p.relation.table).collect();
            for r in &RELATIONS {
                assert!(relations.contains(&r.table), "{} has a line", r.table);
            }
        }
        let moved_only = parts(true).iter().filter(|p| p.relation.table == "task_list").count();
        assert_eq!(moved_only, 1, "a moved relation has no delete line");
        let with_college = parts(true).len();
        assert_eq!(parts(false).len(), with_college - 1, "a non-College destination: the college rows all go");
    }

    #[test]
    fn values_follow_the_marks() {
        let bound = args(&[Id::Source, Id::Dest, Id::Source], "d", "s");
        assert_eq!(bound, [Arg::Str("s".into()), Arg::Str("d".into()), Arg::Str("s".into())]);
        let lines = parts(true);
        let both = ids_sql(&[(0, &lines[0]), (7, &lines[7])]);
        assert_eq!(both.matches(" UNION ALL ").count(), 1);
        assert!(both.starts_with("(SELECT 0 AS k") && both.contains("(SELECT 7 AS k"), "{both}");
        assert_eq!(count_sql(&lines).matches("SELECT COUNT(*)").count(), lines.len());
    }
}

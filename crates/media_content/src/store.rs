//! The writes: records, their `ig_media_content_link` rows and their audit
//! rows, all in the caller's transaction (W4-MED-4, H-Q6).
//!
//! An Office Hours record stores its link ids in `interest_groups`; the
//! ids are made here, so the record, its links and that list are written
//! together, and a batch of records takes one insert for the records and
//! one for the links.

use chrono::NaiveTime;
use platform::audit::{self, Action, Entry};
use platform::sql::{Arg, execute, repeat_row, rows};
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::form::Fields;
use crate::rows::Record;
use crate::show::Show;

/// The audit rows' table.
pub const ENTITY: &str = "media_content";

/// Records per insert: 17 values a row, far below MySQL's placeholder cap.
const BATCH: usize = 500;

/// A record about to be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRecord {
    /// Its id.
    pub id: String,
    /// Its show.
    pub show: Show,
    /// Its checked fields.
    pub fields: Fields,
    /// Its poster key, if any.
    pub poster: Option<String>,
    /// Its links: `(link id, interest group id)`.
    pub links: Vec<(String, String)>,
}

impl NewRecord {
    /// A record of `show` with fresh ids for it and one link per group.
    pub fn new(show: Show, fields: Fields, poster: Option<String>) -> Self {
        let links = links_for(fields.interest_groups.as_deref().unwrap_or_default());
        Self { id: uuid::Uuid::new_v4().to_string(), show, fields, poster, links }
    }

    /// The link ids, in order.
    pub fn link_ids(&self) -> Vec<String> {
        self.links.iter().map(|(id, _)| id.clone()).collect()
    }
}

/// A fresh link id for each interest group.
pub fn links_for(igs: &[String]) -> Vec<(String, String)> {
    igs.iter().map(|ig| (uuid::Uuid::new_v4().to_string(), ig.clone())).collect()
}

/// The link ids as the JSON text `interest_groups` stores.
///
/// ```
/// let links = vec![("l1".to_owned(), "g".to_owned())];
/// assert_eq!(media_content::store::id_list(&links), r#"["l1"]"#);
/// ```
pub fn id_list(links: &[(String, String)]) -> String {
    Value::from(links.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>()).to_string()
}

/// `HH:MM:SS`, as a `TIME` column takes it.
fn time(t: Option<NaiveTime>) -> Arg {
    Arg::MaybeStr(t.map(|t| t.format("%H:%M:%S").to_string()))
}

/// A sent text field's value (null when sent as null).
fn sent(v: Option<&Option<String>>) -> Arg {
    Arg::MaybeStr(v.cloned().flatten())
}

/// Inserts `records` by `actor` and their links: one insert for every
/// record and one for every link.
///
/// # Errors
/// A database error.
pub async fn insert(conn: &mut MySqlConnection, records: &[NewRecord], actor: &str) -> sqlx::Result<()> {
    let now = now_micros();
    for chunk in records.chunks(BATCH) {
        let mut args = Vec::with_capacity(chunk.len() * 17);
        for r in chunk {
            let f = &r.fields;
            let igs = (r.show == Show::OfficeHours).then(|| id_list(&r.links));
            args.extend([
                Arg::Str(r.id.clone()),
                Arg::Str(r.show.content_type().to_owned()),
                Arg::Str(f.title.clone().unwrap_or_default()),
                f.date.map_or(Arg::MaybeStr(None), Arg::Date),
                time(f.time),
                sent(f.description.as_ref()),
                sent(f.link.as_ref()),
                sent(f.performer.as_ref()),
                sent(f.designation.as_ref()),
                Arg::MaybeStr(igs),
                Arg::MaybeStr(r.poster.clone()),
                Arg::MaybeStr(f.campus.clone()),
                sent(f.zone.as_ref()),
                Arg::Str(actor.to_owned()),
                Arg::Str(actor.to_owned()),
                Arg::Time(now),
                Arg::Time(now),
            ]);
        }
        let row = "(?, ?, ?, ?, ?, ?, ?, ?, ?, CAST(? AS JSON), ?, ?, ?, ?, ?, ?, ?)";
        let sql = format!(
            "INSERT INTO media_content (id, content_type, title, date, time, description, link, performer,
             designation, interest_groups, poster_thumbnail, campus, zone, created_by, updated_by, created_at,
             updated_at) VALUES {}",
            repeat_row(row, chunk.len())
        );
        execute(conn, sql, args).await?;
    }
    let links: Vec<(&str, &(String, String))> =
        records.iter().flat_map(|r| r.links.iter().map(move |l| (r.id.as_str(), l))).collect();
    put_links(conn, &links).await
}

/// Inserts `(record id, (link id, interest group id))` rows.
async fn put_links(conn: &mut MySqlConnection, links: &[(&str, &(String, String))]) -> sqlx::Result<()> {
    let now = now_micros();
    for chunk in links.chunks(BATCH) {
        let args = chunk.iter().flat_map(|(record, (id, ig))| {
            [Arg::Str(id.clone()), Arg::Str((*record).to_owned()), Arg::Str(ig.clone()), Arg::Time(now)]
        });
        let sql = format!(
            "INSERT INTO ig_media_content_link (id, media_content_id, ig_id, created_at) VALUES {}",
            rows(chunk.len(), 4)
        );
        execute(conn, sql, args.collect()).await?;
    }
    Ok(())
}

/// An edit of `before` by `actor`: the fields sent, the poster when it
/// changes (`Some`), and the links when `interest_groups` was sent (they
/// replace the old ones).
///
/// # Errors
/// A database error.
pub async fn update(
    conn: &mut MySqlConnection,
    before: &Record,
    fields: &Fields,
    poster: Option<Option<String>>,
    actor: &str,
) -> sqlx::Result<()> {
    let mut sets = vec!["updated_by = ?", "updated_at = ?"];
    let mut args = vec![Arg::Str(actor.to_owned()), Arg::Time(now_micros())];
    let mut set = |column: &'static str, arg: Arg| {
        sets.push(column);
        args.push(arg);
    };
    if let Some(t) = &fields.title {
        set("title = ?", Arg::Str(t.clone()));
    }
    if let Some(d) = fields.date {
        set("date = ?", Arg::Date(d));
    }
    if fields.time.is_some() {
        set("time = ?", time(fields.time));
    }
    for (column, value) in [
        ("description = ?", &fields.description),
        ("link = ?", &fields.link),
        ("performer = ?", &fields.performer),
        ("designation = ?", &fields.designation),
        ("zone = ?", &fields.zone),
    ] {
        if value.is_some() {
            set(column, sent(value.as_ref()));
        }
    }
    if let Some(c) = &fields.campus {
        set("campus = ?", Arg::Str(c.clone()));
    }
    if let Some(p) = poster {
        set("poster_thumbnail = ?", Arg::MaybeStr(p));
    }
    let links = fields.interest_groups.as_deref().map(links_for);
    if let Some(links) = &links {
        set("interest_groups = CAST(? AS JSON)", Arg::Str(id_list(links)));
    }
    args.push(Arg::Str(before.id.clone()));
    execute(conn, format!("UPDATE media_content SET {} WHERE id = ?", sets.join(", ")), args).await?;
    if let Some(links) = links {
        sqlx::query("DELETE FROM ig_media_content_link WHERE media_content_id = ?")
            .bind(&before.id)
            .execute(&mut *conn)
            .await?;
        let rows: Vec<(&str, &(String, String))> = links.iter().map(|l| (before.id.as_str(), l)).collect();
        put_links(conn, &rows).await?;
    }
    Ok(())
}

/// Soft-deletes `id` by `actor` (`deleted_at`, `updated_by`; Django left
/// `updated_at` as it was).
///
/// # Errors
/// A database error.
pub async fn soft_delete(conn: &mut MySqlConnection, id: &str, actor: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE media_content SET deleted_at = ?, updated_by = ? WHERE id = ?")
        .bind(now_micros())
        .bind(actor)
        .bind(id)
        .execute(conn)
        .await
        .map(|_| ())
}

/// What an audit row records of a record.
pub fn summary(content_type: &str, title: &str, date: Option<chrono::NaiveDate>) -> Value {
    json!({"content_type": content_type, "title": title, "date": date.map(|d| d.to_string())})
}

/// Writes one audit row per `(action, record id, old, new)`, by `actor`.
///
/// # Errors
/// A database error.
pub async fn audit(
    conn: &mut MySqlConnection,
    actor: &str,
    rows: Vec<(Action, &str, Option<Value>, Option<Value>)>,
) -> sqlx::Result<()> {
    let entries = rows
        .into_iter()
        .map(|(action, id, old_data, new_data)| Entry {
            action,
            actor_id: actor,
            subject_id: None,
            ig_id: None,
            entity_name: ENTITY,
            entity_id: id,
            old_data,
            new_data,
            remarks: None,
        })
        .collect();
    audit::record_many(conn, entries).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_record_gets_one_link_per_group_in_order() {
        let fields = Fields { interest_groups: Some(vec!["g2".into(), "g1".into()]), ..Fields::default() };
        let r = NewRecord::new(Show::OfficeHours, fields, None);
        assert_eq!(r.links.iter().map(|(_, ig)| ig.as_str()).collect::<Vec<_>>(), ["g2", "g1"]);
        assert_ne!(r.links[0].0, r.links[1].0);
        let ids: Vec<String> = serde_json::from_str(&id_list(&r.links)).unwrap();
        assert_eq!(ids, r.link_ids());
        assert_eq!(NewRecord::new(Show::SaltMangoTree, Fields::default(), None).links, vec![]);
        assert_eq!(id_list(&[]), "[]");
    }

    #[test]
    fn values_bind_as_their_columns_take_them() {
        assert_eq!(time(NaiveTime::from_hms_opt(9, 5, 0)), Arg::MaybeStr(Some("09:05:00".into())));
        assert_eq!(time(None), Arg::MaybeStr(None));
        assert_eq!(sent(Some(&None)), Arg::MaybeStr(None));
        assert_eq!(sent(Some(&Some("x".into()))), Arg::MaybeStr(Some("x".into())));
        let day = chrono::NaiveDate::from_ymd_opt(2025, 6, 27);
        assert_eq!(
            summary("office_hours", "T", day),
            json!({"content_type": "office_hours", "title": "T", "date": "2025-06-27"})
        );
    }
}

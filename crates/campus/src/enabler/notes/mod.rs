//! `campuses/<campus_id>/notes/`: Django's `EnablerCampusNoteAPI` with `EnablerCampusNoteSerializer`, the
//! caller's own follow-up notes on one campus. Notes are private: no other Enabler or Lead Enabler sees them.
//!
//! - `GET` lists the caller's notes on the campus, searched by text, newest first, then by id (Django had no
//!   tiebreak: W3-ENH-9); the author's name is read in the same query (Django read it once per row:
//!   W3-ENH-10). Notes stay readable by their author after the campus stops being theirs (owner default
//!   E-Q2), so this method has no assignment check, as in Django.
//! - `POST`, `PATCH` and `DELETE` are in [`mod@write`]; the bodies they read are in [`form`].
//!
//! A row is `{id, enabler_name, note, status, priority, follow_up_date, created_at, updated_at}`:
//! `follow_up_date` a plain date, the times DRF's ISO text with `Z`.

pub mod form;
pub mod write;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime};
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::FromRow;

use super::gate;
use crate::CampusState;

/// The list: newest first, then by id; Django had no sort map, so `sortBy` is ignored.
pub const NOTES: List<'static> = List {
    count_from: "FROM enabler_campus_note n",
    select: "SELECT n.id, u.full_name AS enabler_name, n.note, n.status, n.priority, n.follow_up_date, \
             n.created_at, n.updated_at FROM enabler_campus_note n JOIN `user` u ON u.id = n.enabler_id",
    sort: SortMap(&[]),
    tiebreak: "n.id",
    default_order: "n.created_at DESC, n.id DESC",
};

/// One note as every method answers it.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Note {
    /// `enabler_campus_note.id`.
    pub id: String,
    /// The author's full name.
    pub enabler_name: String,
    /// The text.
    pub note: String,
    /// `open` or `closed` (older rows may hold other text, or none).
    pub status: Option<String>,
    /// `low`, `medium` or `high` (older rows may hold other text, or none).
    pub priority: Option<String>,
    /// The follow-up day.
    pub follow_up_date: Option<NaiveDate>,
    /// Written.
    pub created_at: NaiveDateTime,
    /// Last changed.
    pub updated_at: NaiveDateTime,
}

impl Note {
    /// The serializer's keys, in its order.
    ///
    /// ```
    /// use campus::enabler::notes::Note;
    /// let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(9, 30, 0).unwrap();
    /// let note = Note {
    ///     id: "n".into(), enabler_name: "Asha".into(), note: "Visit".into(), status: Some("open".into()),
    ///     priority: None, follow_up_date: Some(t.date()), created_at: t, updated_at: t,
    /// };
    /// assert_eq!(
    ///     note.json().to_string(),
    ///     r#"{"id":"n","enabler_name":"Asha","note":"Visit","status":"open","priority":null,"follow_up_date":"2026-12-25","created_at":"2026-12-25T09:30:00Z","updated_at":"2026-12-25T09:30:00Z"}"#
    /// );
    /// ```
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "enabler_name": self.enabler_name,
            "note": self.note,
            "status": self.status,
            "priority": self.priority,
            "follow_up_date": self.follow_up_date.map(|d| d.format("%Y-%m-%d").to_string()),
            "created_at": drf_datetime(self.created_at),
            "updated_at": drf_datetime(self.updated_at),
        })
    }
}

/// `enabler`'s notes on `campus`, searched by text.
///
/// ```
/// use campus::enabler::notes::filter;
/// let w = filter("me", "c", Some("visit"));
/// assert_eq!(w.sql(), "n.enabler_id = ? AND n.campus_id = ? AND (n.note LIKE ?)");
/// assert_eq!(w.args().len(), 3);
/// ```
pub fn filter(enabler: &str, campus: &str, search: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("n.enabler_id = ?", [Arg::Str(enabler.to_owned())])
        .and("n.campus_id = ?", [Arg::Str(campus.to_owned())])
        .search(&["n.note"], search);
    w
}

/// The note `id` as the answers show it; `None` when there is none.
///
/// # Errors
/// A failed query.
pub async fn read<'e, E>(exec: E, id: &str) -> sqlx::Result<Option<Note>>
where
    E: sqlx::Executor<'e, Database = sqlx::MySql>,
{
    let sql = format!("{} WHERE n.id = ?", NOTES.select);
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(exec).await
}

/// `GET campuses/<campus_id>/notes/`: a page of the caller's notes on the campus.
///
/// # Errors
/// The gate's refusals, or a failed query.
pub async fn list(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(campus_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    gate(&st, &user).await?;
    let raw = raw.as_deref();
    let w = filter(user.id(), &campus_id, PageQuery::parse(raw).search.as_deref());
    let page = NOTES.fetch::<Note>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Note::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_come_newest_first_then_by_id_whatever_the_sort() {
        assert_eq!(NOTES.order(None), "n.created_at DESC, n.id DESC");
        assert_eq!(NOTES.order(Some("sortBy=created_at")), "n.created_at DESC, n.id DESC");
        assert!(NOTES.select.ends_with("JOIN `user` u ON u.id = n.enabler_id"));
    }

    #[test]
    fn a_note_without_a_date_or_status_shows_nulls() {
        let t = NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_micro_opt(3, 4, 5, 6).unwrap();
        let note = Note {
            id: "n".into(),
            enabler_name: "E".into(),
            note: "x".into(),
            status: None,
            priority: Some("high".into()),
            follow_up_date: None,
            created_at: t,
            updated_at: t,
        };
        let v = note.json();
        assert_eq!((&v["status"], &v["follow_up_date"]), (&Value::Null, &Value::Null));
        assert_eq!((&v["priority"], &v["created_at"]), (&json!("high"), &json!("2026-01-02T03:04:05.000006Z")));
    }
}

//! `media_content` rows and the read serializers' shapes.
//!
//! A page of Office Hours names its interest groups with one query for
//! every row of the page (`_ig_names_map_for_records`); each row lists
//! them in its stored link order. `status` is the record's date against
//! today's UTC date.

use std::collections::HashMap;
use std::hash::BuildHasher;

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use platform::media::MediaStore;
use platform::time::drf_datetime;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use crate::show::Show;

/// The columns every read selects, from `media_content mc`.
pub const SELECT: &str = "SELECT mc.id, mc.content_type, mc.title, mc.date, mc.time, mc.description, mc.link,
    mc.performer, mc.designation, CAST(mc.interest_groups AS CHAR) AS interest_groups, mc.poster_thumbnail,
    mc.campus, mc.zone, mc.created_at, mc.updated_at FROM media_content mc";

/// A live record of `show` (alias `mc`): bind the content type.
pub const LIVE: &str = "mc.content_type = ? AND mc.deleted_at IS NULL";

/// One `media_content` row.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Record {
    /// `id`.
    pub id: String,
    /// `content_type`.
    pub content_type: String,
    /// `title` (the episodes' `topic`).
    pub title: String,
    /// `date`.
    pub date: NaiveDate,
    /// `time`.
    pub time: Option<NaiveTime>,
    /// `description`.
    pub description: Option<String>,
    /// `link`.
    pub link: Option<String>,
    /// `performer`.
    pub performer: Option<String>,
    /// `designation`.
    pub designation: Option<String>,
    /// `interest_groups` as JSON text: the record's link ids.
    pub interest_groups: Option<String>,
    /// `poster_thumbnail`.
    pub poster_thumbnail: Option<String>,
    /// `campus`.
    pub campus: Option<String>,
    /// `zone`.
    pub zone: Option<String>,
    /// `created_at`.
    pub created_at: NaiveDateTime,
    /// `updated_at`.
    pub updated_at: NaiveDateTime,
}

impl Record {
    /// The stored link ids, in order; anything but a list of text is none.
    ///
    /// ```
    /// let mut r = media_content::rows::tests_record();
    /// r.interest_groups = Some(r#"["l2", "l1", 3]"#.into());
    /// assert_eq!(r.link_ids(), ["l2", "l1"]);
    /// r.interest_groups = Some("{}".into());
    /// assert!(r.link_ids().is_empty());
    /// ```
    pub fn link_ids(&self) -> Vec<String> {
        let parsed = self.interest_groups.as_deref().and_then(|t| serde_json::from_str::<Value>(t).ok());
        let Some(Value::Array(items)) = parsed else { return Vec::new() };
        items.into_iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
    }
}

/// A record with every field set, for examples.
#[doc(hidden)]
pub fn tests_record() -> Record {
    let at = NaiveDate::from_ymd_opt(2025, 6, 1).unwrap().and_hms_opt(9, 0, 0).unwrap();
    Record {
        id: "r1".into(),
        content_type: "office_hours".into(),
        title: "Talk".into(),
        date: NaiveDate::from_ymd_opt(2025, 6, 27).unwrap(),
        time: NaiveTime::from_hms_opt(10, 30, 0),
        description: Some("About".into()),
        link: None,
        performer: Some("Ann".into()),
        designation: None,
        interest_groups: None,
        poster_thumbnail: None,
        campus: Some("CET".into()),
        zone: Some("SOUTH".into()),
        created_at: at,
        updated_at: at,
    }
}

/// `_compute_status`: upcoming, ongoing or completed against `today`.
///
/// ```
/// use chrono::NaiveDate;
/// use media_content::rows::status;
/// let day = |d| NaiveDate::from_ymd_opt(2025, 6, d).unwrap();
/// assert_eq!((status(day(2), day(1)), status(day(1), day(1)), status(day(1), day(2))), ("upcoming", "ongoing", "completed"));
/// ```
pub fn status(date: NaiveDate, today: NaiveDate) -> &'static str {
    match date.cmp(&today) {
        std::cmp::Ordering::Greater => "upcoming",
        std::cmp::Ordering::Equal => "ongoing",
        std::cmp::Ordering::Less => "completed",
    }
}

/// Today's UTC date, the status clock.
pub fn today() -> NaiveDate {
    chrono::Utc::now().date_naive()
}

/// The interest group name of each link id among `records`, in one query.
///
/// # Errors
/// A database error.
pub async fn ig_names(conn: &mut MySqlConnection, records: &[Record]) -> sqlx::Result<HashMap<String, String>> {
    let mut ids: Vec<String> = records.iter().flat_map(Record::link_ids).collect();
    ids.sort_unstable();
    ids.dedup();
    let sql = "SELECT l.id, ig.name FROM ig_media_content_link l JOIN interest_group ig ON ig.id = l.ig_id
               WHERE l.id IN ({ids})";
    let rows: Vec<(String, String)> = platform::sql::fetch_in(conn, sql, &[], &ids).await?;
    Ok(rows.into_iter().collect())
}

/// Text or null.
fn opt(v: Option<&str>) -> Value {
    v.map_or(Value::Null, |s| Value::String(s.to_owned()))
}

/// One record as `show`'s read serializer gives it, keys in its order.
/// `names` maps link ids to interest group names (Office Hours).
pub fn render<S: BuildHasher>(
    show: Show,
    r: &Record,
    names: &HashMap<String, String, S>,
    media: &MediaStore,
    today: NaiveDate,
) -> Value {
    let mut out = Map::new();
    for &key in show.columns() {
        let value = match key {
            "id" => json!(r.id),
            "title" | "topic" => json!(r.title),
            "date" => json!(r.date.format("%Y-%m-%d").to_string()),
            "time" => r.time.map_or(Value::Null, |t| json!(t.format("%H:%M:%S").to_string())),
            "description" => opt(r.description.as_deref()),
            "link" => opt(r.link.as_deref()),
            "performer" => opt(r.performer.as_deref()),
            "designation" => opt(r.designation.as_deref()),
            "campus" => opt(r.campus.as_deref()),
            "zone" => opt(r.zone.as_deref()),
            "interest_groups" => r.link_ids().iter().filter_map(|id| names.get(id)).cloned().collect(),
            "poster_thumbnail" => opt(media.stored_url(r.poster_thumbnail.as_deref()).as_deref()),
            "status" => json!(status(r.date, today)),
            "created_at" => json!(drf_datetime(r.created_at)),
            "updated_at" => json!(drf_datetime(r.updated_at)),
            _ => Value::Null,
        };
        out.insert(key.to_owned(), value);
    }
    Value::Object(out)
}

/// Every record of a page, rendered, with the interest group names read in
/// one query.
///
/// # Errors
/// A database error.
pub async fn render_all(
    conn: &mut MySqlConnection,
    show: Show,
    records: &[Record],
    media: &MediaStore,
) -> sqlx::Result<Vec<Value>> {
    let names = if show == Show::OfficeHours { ig_names(conn, records).await? } else { HashMap::new() };
    let today = today();
    Ok(records.iter().map(|r| render(show, r, &names, media, today)).collect())
}

/// The live record `id` of `show`, locked when `lock`.
///
/// # Errors
/// A database error.
pub async fn find(conn: &mut MySqlConnection, show: Show, id: &str, lock: bool) -> sqlx::Result<Option<Record>> {
    let sql = format!("{SELECT} WHERE mc.id = ? AND {LIVE}{}", if lock { " FOR UPDATE" } else { "" });
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).bind(show.content_type()).fetch_optional(conn).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn office_hours_render_names_in_link_order_and_the_poster_url() {
        let media = MediaStore::new("/srv", "https://api.example");
        let mut r = tests_record();
        r.interest_groups = Some(r#"["l2", "gone", "l1"]"#.into());
        r.poster_thumbnail = Some("media_content/posters/a.png".into());
        let names = HashMap::from([("l1".to_owned(), "Web".to_owned()), ("l2".to_owned(), "AI".to_owned())]);
        let today = NaiveDate::from_ymd_opt(2025, 6, 27).unwrap();
        let v = render(Show::OfficeHours, &r, &names, &media, today);
        assert_eq!(v["interest_groups"], json!(["AI", "Web"]));
        assert_eq!(v["poster_thumbnail"], "https://api.example/muback-media/media_content/posters/a.png");
        assert_eq!(
            (v["status"].as_str(), v["date"].as_str(), v["time"].as_str()),
            (Some("ongoing"), Some("2025-06-27"), Some("10:30:00"))
        );
        assert_eq!(v["created_at"], "2025-06-01T09:00:00Z");
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(keys, Show::OfficeHours.columns());
    }

    #[test]
    fn episodes_show_the_title_as_topic_and_superpowers_their_speaker() {
        let media = MediaStore::new("/srv", "");
        let mut r = tests_record();
        r.time = None;
        let today = NaiveDate::from_ymd_opt(2025, 6, 28).unwrap();
        let v = render(Show::SaltMangoTree, &r, &HashMap::new(), &media, today);
        assert_eq!(
            (v["topic"].as_str(), v["zone"].as_str(), v["status"].as_str()),
            (Some("Talk"), Some("SOUTH"), Some("completed"))
        );
        assert_eq!(v["time"], Value::Null);
        assert!(v.get("title").is_none() && v.get("performer").is_none());
        let v = render(Show::GrabYourSuperpowers, &r, &HashMap::new(), &media, today);
        assert_eq!(
            (v["performer"].as_str(), v["campus"].as_str(), v["designation"].clone()),
            (Some("Ann"), Some("CET"), Value::Null)
        );
        assert!(v.get("zone").is_none() && v.get("topic").is_none());
    }

    #[test]
    fn link_ids_read_only_a_list_of_text() {
        let mut r = tests_record();
        assert_eq!(r.link_ids(), Vec::<String>::new());
        for (text, want) in [("[]", vec![]), ("not json", vec![]), (r#"["a"]"#, vec!["a"]), ("\"a\"", vec![])] {
            r.interest_groups = Some(text.into());
            assert_eq!(r.link_ids(), want, "{text}");
        }
    }
}

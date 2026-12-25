//! Writing a checked [`Draft`]: the insert of a new event, the update of
//! one, and the change list Django logs for an edit (`build_diff` in
//! `event_logger.py`).
//!
//! The slug is the title's [`slugify`], with `-1`, `-2`, … while taken;
//! a write that still meets a taken slug (two saves at once) picks the
//! next one and tries again (W4-EVT-13; Django answered 500).

use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};
use sqlx::mysql::MySqlArguments;
use sqlx::query::Query;
use sqlx::{MySql, MySqlConnection};

use super::{Draft, Val, column};
use crate::dash::history::{label, model_value};
use crate::rows::EventRow;
use platform::slug::slugify;

/// Tries of a write that meets a taken slug.
const SLUG_TRIES: usize = 5;

/// Binds one value.
fn bind<'q>(q: Query<'q, MySql, MySqlArguments>, v: &'q Val) -> Query<'q, MySql, MySqlArguments> {
    match v {
        Val::Text(t) => q.bind(t.as_deref()),
        Val::Time(t) => q.bind(*t),
        Val::Int(n) => q.bind(*n),
        Val::Bool(b) => q.bind(*b),
        Val::Json(Value::Null) => q.bind(None::<String>),
        Val::Json(j) => q.bind(Some(j.to_string())),
    }
}

/// A free slug for `title`.
async fn free_slug(conn: &mut MySqlConnection, title: &str, except: Option<&str>) -> sqlx::Result<String> {
    let base = slugify(title);
    let mut slug = base.clone();
    for n in 1.. {
        let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM events WHERE slug = ? AND id <> ?)")
            .bind(&slug)
            .bind(except.unwrap_or(""))
            .fetch_one(&mut *conn)
            .await?;
        if !taken {
            break;
        }
        slug = format!("{base}-{n}");
    }
    Ok(slug)
}

/// Whether the error is the slug's unique key.
fn slug_taken(e: &sqlx::Error) -> bool {
    e.as_database_error().is_some_and(|d| d.is_unique_violation() && d.message().contains("uq_events_slug"))
}

/// Inserts a new `draft` event `id` from the checked fields; the rest take
/// the model defaults.
///
/// # Errors
/// A failed insert.
pub async fn insert(conn: &mut MySqlConnection, id: &str, d: &Draft, user_id: &str) -> sqlx::Result<()> {
    let title = d.get("title").and_then(Val::text).unwrap_or_default();
    let columns: Vec<String> = d.0.iter().map(|(n, _)| column(n)).collect();
    let organiser = if d.get("organiser_type").is_some() { "" } else { ", organiser_type" };
    let sql = format!(
        "INSERT INTO events (id, slug, status, created_by, updated_by, created_at, updated_at{organiser}, {})
         VALUES (?, ?, 'draft', ?, ?, ?, ?{}{})",
        columns.join(", "),
        if organiser.is_empty() { "" } else { ", 'admin'" },
        ", ?".repeat(columns.len())
    );
    let now = platform::time::now_micros();
    for _ in 0..SLUG_TRIES {
        let slug = free_slug(conn, title, None).await?;
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.clone())).bind(id).bind(slug).bind(user_id).bind(user_id);
        q = q.bind(now).bind(now);
        for (_, v) in &d.0 {
            q = bind(q, v);
        }
        match q.execute(&mut *conn).await {
            Err(e) if slug_taken(&e) => {}
            other => return other.map(drop),
        }
    }
    Err(sqlx::Error::Protocol("no free slug".into()))
}

/// Writes the checked fields onto `e` (a new slug when the title changes)
/// and stamps the editor.
///
/// # Errors
/// A failed update.
pub async fn update(conn: &mut MySqlConnection, e: &EventRow, d: &Draft, user_id: &str) -> sqlx::Result<()> {
    let sets: Vec<String> = d.0.iter().map(|(n, _)| format!("{} = ?", column(n))).collect();
    let new_title = d.get("title").and_then(Val::text).filter(|t| *t != e.title);
    let slug = if new_title.is_some() { "slug = ?, " } else { "" };
    let mut assigned = sets.join(", ");
    if !assigned.is_empty() {
        assigned.push_str(", ");
    }
    let sql = format!("UPDATE events SET {assigned}{slug}updated_by = ?, updated_at = ? WHERE id = ?");
    let now = platform::time::now_micros();
    for _ in 0..SLUG_TRIES {
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
        for (_, v) in &d.0 {
            q = bind(q, v);
        }
        if let Some(title) = new_title {
            q = q.bind(free_slug(conn, title, Some(&e.id)).await?);
        }
        match q.bind(user_id).bind(now).bind(&e.id).execute(&mut *conn).await {
            Err(err) if slug_taken(&err) => {}
            other => return other.map(drop),
        }
    }
    Err(sqlx::Error::Protocol("no free slug".into()))
}

/// The model a related field names, for `str(instance)`.
fn model(field: &str) -> Option<&'static str> {
    match field {
        "category" => Some("Category"),
        "scope_org" | "organiser_org" => Some("Organization"),
        "scope_ig" | "organiser_ig" => Some("InterestGroup"),
        _ => None,
    }
}

/// `_serialize_value` of a checked value of `field`.
fn shown(field: &str, v: &Val) -> Value {
    let time = |t: &NaiveDateTime| json!(platform::time::py_isoformat_utc(*t));
    match (model(field), v) {
        (Some(m), Val::Text(id)) => model_value(m, id.as_deref()),
        (_, Val::Text(t)) => json!(t),
        (_, Val::Time(t)) => t.as_ref().map_or(Value::Null, time),
        (_, Val::Int(n)) => json!(n),
        (_, Val::Bool(b)) => json!(b),
        (_, Val::Json(j)) => j.clone(),
    }
}

/// The stored value of `field` on `e`, as a checked value.
fn stored(e: &EventRow, field: &str) -> Val {
    let t = |s: &Option<String>| Val::Text(s.clone());
    let s = |s: &str| Val::Text(Some(s.to_owned()));
    match field {
        "title" => s(&e.title),
        "description" => t(&e.description),
        "cover_image" => t(&e.cover_image),
        "banner_image" => t(&e.banner_image),
        "category" => t(&e.category_id),
        "start_datetime" => Val::Time(Some(e.start_datetime)),
        "end_datetime" => Val::Time(Some(e.end_datetime)),
        "registration_url" => t(&e.registration_url),
        "registration_deadline" => Val::Time(e.registration_deadline),
        "min_karma" => Val::Int(e.min_karma.and_then(|k| i64::try_from(k).ok())),
        "venue_type" => s(&e.venue_type),
        "venue_address" => t(&e.venue_address),
        "venue_city" => t(&e.venue_city),
        "venue_maps_url" => t(&e.venue_maps_url),
        "venue_online_link" => t(&e.venue_online_link),
        "venue_platform" => t(&e.venue_platform),
        "scope" => s(&e.scope),
        "scope_org" => t(&e.scope_org_id),
        "scope_ig" => t(&e.scope_ig_id),
        "scope_ci_id" => t(&e.scope_ci_id),
        "organiser_type" => s(&e.organiser_type),
        "organiser_ig" => t(&e.organiser_ig_id),
        "organiser_org" => t(&e.organiser_org_id),
        "organiser_ci_id" => t(&e.organiser_ci_id),
        "is_collaboration" => Val::Bool(e.is_collaboration),
        "is_featured" => Val::Bool(e.is_featured),
        "tags" => Val::Json(e.tags_json()),
        "user_limit" => Val::Int(Some(i64::from(e.user_limit))),
        "event_scope" => s(&e.event_scope),
        _ => s(&e.event_type),
    }
}

/// The fields `d` changes on `e`, with the old and new values as Django
/// logs them.
pub fn changed(e: &EventRow, d: &Draft) -> Vec<(&'static str, Value, Value)> {
    d.0.iter()
        .map(|(field, new)| (*field, shown(field, &stored(e, field)), shown(field, new)))
        .filter(|(_, from, to)| from != to)
        .collect()
}

/// The change list by label, `{label: {from, to}}` (`build_diff`; a later
/// field with the same label replaces an earlier one, as in Django).
pub fn diff(changes: &[(&'static str, Value, Value)]) -> Map<String, Value> {
    changes.iter().map(|(field, from, to)| (label(field), json!({ "from": from, "to": to }))).collect()
}

/// Whether a change touches a field a review covers.
///
/// ```
/// use events::dash::form::save::reviewed;
/// assert!(!reviewed(&["venue_city", "event_scope"]) && reviewed(&["venue_city", "organiser_ig"]));
/// ```
pub fn reviewed(fields: &[&str]) -> bool {
    const FIELDS: [&str; 13] = [
        "title",
        "description",
        "registration_url",
        "venue_online_link",
        "scope",
        "scope_org",
        "scope_ig",
        "scope_ci_id",
        "organiser_type",
        "organiser_ig",
        "organiser_org",
        "organiser_ci_id",
        "min_karma",
    ];
    fields.iter().any(|f| FIELDS.contains(f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn related_and_time_values_show_as_django_logs_them() {
        assert_eq!(
            shown("category", &Val::Text(Some("c1".into()))),
            json!({"id": "c1", "name": "Category object (c1)"})
        );
        assert_eq!(shown("category", &Val::Text(None)), Value::Null);
        let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).and_then(|d| d.and_hms_opt(10, 0, 0));
        assert_eq!(shown("start_datetime", &Val::Time(t)), json!("2026-01-05T10:00:00+00:00"));
        assert_eq!(shown("min_karma", &Val::Int(None)), Value::Null);
    }

    #[test]
    fn model_names() {
        assert_eq!(
            [model("scope_org"), model("organiser_ig"), model("title")],
            [Some("Organization"), Some("InterestGroup"), None]
        );
    }
}

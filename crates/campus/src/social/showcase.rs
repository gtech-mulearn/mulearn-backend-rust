//! `GET` and `PATCH showcase/`: Django's `CampusShowcaseAPI` (`CampusShowcaseSerializer`,
//! `db/organization.py` `CollegeShowcase`).
//!
//! Ported though nothing reads the showcase yet (blueprint §5: none retired now). The PATCH writes only the
//! fields sent, creating the row on the first one (`highlights`, `gallery` and `testimonials` start as
//! `[]`), with one `INSERT … ON DUPLICATE KEY UPDATE` on the college key. `org_id` and `updated_at` are read
//! only: sent, they are accepted and ignored, as DRF did. Unlike Django (W3-CMP-15), `hero_image` must be an
//! `http(s)` link and `contact_email` an email address, and the field errors go in `message` (Django put
//! them in `response`).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, CharSpec, Errors, NULL, char_field, email_ok};
use platform::sql::{self, Arg};
use platform::time::{drf_datetime, now_micros};
use serde_json::{Value, json};
use sqlx::FromRow;

use crate::CampusState;
use crate::fields;
use crate::staff::{self, NoCollege};

/// The serializer's keys (the first and last are read only).
pub const KEYS: [&str; 9] = [
    "org_id",
    "about",
    "hero_image",
    "highlights",
    "gallery",
    "testimonials",
    "contact_email",
    "contact_phone",
    "updated_at",
];
/// The three JSON lists.
pub const LISTS: [&str; 3] = ["highlights", "gallery", "testimonials"];
/// `hero_image`'s `max_length`.
pub const HERO_MAX: usize = 255;
/// Django's text for a college without a showcase.
pub const NOT_FOUND: &str = "Showcase not found for this campus";
/// Django's answer to a PATCH.
pub const UPDATED: &str = "Campus showcase updated successfully";
/// Django's `EmailValidator` message.
pub const INVALID_EMAIL: &str = "Enter a valid email address.";
/// DRF's `JSONField` message for a form value that is not JSON.
pub const INVALID_JSON: &str = "Value must be valid JSON.";

/// `about`: a `TextField(null=True, blank=True)`.
const ABOUT: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };

#[derive(Debug, FromRow)]
struct Row {
    org_id: String,
    about: Option<String>,
    hero_image: Option<String>,
    highlights: Option<String>,
    gallery: Option<String>,
    testimonials: Option<String>,
    contact_email: Option<String>,
    contact_phone: Option<String>,
    updated_at: NaiveDateTime,
}

/// A stored JSON column as Django read it.
fn stored(text: Option<&str>) -> Value {
    text.and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null)
}

impl Row {
    fn json(&self) -> Value {
        json!({
            "org_id": self.org_id,
            "about": self.about,
            "hero_image": self.hero_image,
            "highlights": stored(self.highlights.as_deref()),
            "gallery": stored(self.gallery.as_deref()),
            "testimonials": stored(self.testimonials.as_deref()),
            "contact_email": self.contact_email,
            "contact_phone": self.contact_phone,
            "updated_at": drf_datetime(self.updated_at),
        })
    }
}

/// `GET showcase/`.
///
/// # Errors
/// The gate's refusal, no showcase, or a failed query.
pub async fn read(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    let org = staff::read(&st, &user, NoCollege::Have).await?;
    let row: Option<Row> = sqlx::query_as(
        "SELECT org_id, about, hero_image, CAST(highlights AS CHAR) AS highlights, CAST(gallery AS CHAR) AS gallery,
                CAST(testimonials AS CHAR) AS testimonials, contact_email, contact_phone, updated_at
           FROM college_showcase WHERE org_id = ?",
    )
    .bind(&org)
    .fetch_optional(&st.core.pool)
    .await?;
    let row = row.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    Ok(envelope::ok(&row.json()))
}

/// One JSON list field: any JSON but null; a form value is parsed as JSON.
///
/// ```
/// use campus::social::showcase::list_field;
/// use serde_json::json;
/// assert_eq!(list_field(&json!([1]), false), Ok(json!([1])));
/// assert_eq!(list_field(&json!("[1]"), true), Ok(json!([1])));
/// assert_eq!(list_field(&json!("[1]"), false), Ok(json!("[1]")));
/// assert!(list_field(&json!(null), false).is_err());
/// assert!(list_field(&json!("{"), true).is_err());
/// ```
///
/// # Errors
/// DRF's message.
pub fn list_field(v: &Value, form: bool) -> Result<Value, String> {
    match v {
        Value::Null => Err(NULL.into()),
        Value::String(s) if form => serde_json::from_str(s).map_err(|_| INVALID_JSON.to_owned()),
        other => Ok(other.clone()),
    }
}

/// `contact_email`: at most 255 characters, blank, null or an email address.
fn email(v: &Value) -> Result<Option<String>, String> {
    let text = char_field(v, &CharSpec::optional(255))?;
    match text {
        Some(t) if !t.is_empty() && !email_ok(&t) => Err(INVALID_EMAIL.into()),
        other => Ok(other),
    }
}

/// The columns a PATCH writes, with their values, in the serializer's order.
///
/// ```
/// use campus::social::showcase::form;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = Body::from_json(json!({"updated_at": "x", "gallery": [], "about": "Hi"}).as_object().unwrap().clone());
/// let cols: Vec<&str> = form(&body).unwrap().iter().map(|(c, _)| *c).collect();
/// assert_eq!(cols, ["about", "gallery"]);
/// ```
///
/// # Errors
/// The field errors, or only the unknown keys.
pub fn form(body: &Body) -> Result<Vec<(&'static str, Arg)>, Errors> {
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&KEYS)) {
        return Err(e);
    }
    let one = |r: Result<Option<String>, String>| r.map(Arg::MaybeStr).map_err(|m| vec![m]);
    let mut e = Errors::default();
    let mut cols = Vec::new();
    for key in KEYS {
        let Some(v) = body.get(key) else { continue };
        let read = match key {
            "about" => one(char_field(v, &ABOUT)),
            "hero_image" => fields::url(v, HERO_MAX, true, true).map(Arg::MaybeStr),
            "highlights" | "gallery" | "testimonials" => {
                list_field(v, body.is_form()).map(|j| Arg::Str(j.to_string())).map_err(|m| vec![m])
            }
            "contact_email" => one(email(v)),
            "contact_phone" => one(char_field(v, &CharSpec::optional(20))),
            _ => continue,
        };
        match read {
            Ok(arg) => cols.push((key, arg)),
            Err(messages) => messages.into_iter().for_each(|m| e.add(key, m)),
        }
    }
    if e.is_empty() { Ok(cols) } else { Err(e) }
}

/// The upsert of `sent` columns for college `org` by `actor` at `now`.
fn upsert(org: &str, actor: &str, now: NaiveDateTime, sent: &[(&'static str, Arg)]) -> (String, Vec<Arg>) {
    let value = |key: &str| sent.iter().find(|(k, _)| *k == key).map(|(_, a)| a.clone());
    let mut args = vec![Arg::Str(uuid::Uuid::new_v4().to_string()), Arg::Str(org.to_owned())];
    for key in ["about", "hero_image"] {
        args.push(value(key).unwrap_or(Arg::MaybeStr(None)));
    }
    for key in LISTS {
        args.push(value(key).unwrap_or_else(|| Arg::Str("[]".into())));
    }
    for key in ["contact_email", "contact_phone"] {
        args.push(value(key).unwrap_or(Arg::MaybeStr(None)));
    }
    args.extend([Arg::Str(actor.to_owned()), Arg::Str(actor.to_owned()), Arg::Time(now), Arg::Time(now)]);
    let mut updates: Vec<String> = sent.iter().map(|(k, _)| format!("{k} = VALUES({k})")).collect();
    updates.extend(["updated_by = VALUES(updated_by)".to_owned(), "updated_at = VALUES(updated_at)".to_owned()]);
    let sql = format!(
        "INSERT INTO college_showcase (id, org_id, about, hero_image, highlights, gallery, testimonials, contact_email,
                                       contact_phone, updated_by, created_by, created_at, updated_at)
         VALUES (?, ?, ?, ?, CAST(? AS JSON), CAST(? AS JSON), CAST(? AS JSON), ?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE {}",
        updates.join(", ")
    );
    (sql, args)
}

/// `PATCH showcase/`.
///
/// # Errors
/// The gate's refusal, the body's errors, or a failed query.
pub async fn write(
    State(st): State<CampusState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let org = staff::manage(&st, &user, NoCollege::Have).await?;
    let body = Body::parse(&headers, &bytes)?;
    let sent = form(&body).map_err(Errors::into_message_error)?;
    let mut tx = super::begin(&st, &user).await?;
    let (sql_text, args) = upsert(&org, user.id(), now_micros(), &sent);
    sql::execute(&mut tx, sql_text, args).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(UPDATED))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: Value) -> Body {
        let Value::Object(map) = v else { panic!("not an object") };
        Body::from_json(map)
    }

    #[test]
    fn links_and_emails_are_checked() {
        let e = form(&body(json!({"hero_image": "javascript:x", "contact_email": "nobody", "highlights": null})))
            .unwrap_err();
        assert_eq!(
            Value::Object(e.0),
            json!({"hero_image": [platform::form::INVALID_URL], "highlights": [NULL], "contact_email": [INVALID_EMAIL]})
        );
        assert!(form(&body(json!({"contact_email": "", "hero_image": null}))).is_ok());
        assert_eq!(form(&body(json!({"contact_phone": "1".repeat(21)}))).unwrap_err().0.len(), 1);
        assert_eq!(form(&body(json!({"x": 1, "about": 2}))).unwrap_err().0.keys().collect::<Vec<_>>(), ["x"]);
    }

    #[test]
    fn the_upsert_writes_only_what_was_sent() {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(1, 2, 3).unwrap();
        let (sql, args) = upsert("org", "me", t, &[("gallery", Arg::Str("[1]".into()))]);
        assert!(sql.contains("ON DUPLICATE KEY UPDATE gallery = VALUES(gallery), updated_by = VALUES(updated_by)"));
        assert_eq!(args.len(), 13);
        assert_eq!(args[2], Arg::MaybeStr(None));
        assert_eq!(args[4], Arg::Str("[]".into()));
        assert_eq!(args[5], Arg::Str("[1]".into()));
        let (sql, _) = upsert("org", "me", t, &[]);
        assert!(sql.contains("UPDATE updated_by = VALUES(updated_by), updated_at = VALUES(updated_at)"));
    }

    #[test]
    fn a_stored_row_answers_its_lists_as_json() {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(1, 2, 3).unwrap();
        let row = Row {
            org_id: "o".into(),
            about: None,
            hero_image: None,
            highlights: Some("[\"a\"]".into()),
            gallery: None,
            testimonials: Some("[]".into()),
            contact_email: None,
            contact_phone: None,
            updated_at: t,
        };
        let v = row.json();
        assert_eq!(
            (&v["highlights"], &v["gallery"], &v["updated_at"]),
            (&json!(["a"]), &Value::Null, &json!("2026-01-05T01:02:03Z"))
        );
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, KEYS);
    }
}

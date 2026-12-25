//! Reading progress (Django `ReadingProgressAPI`,
//! `ComicReadingProgressSerializer`).
//!
//! - `GET` answers the caller's row for the comic, or `{}`.
//! - `PUT` needs a published, live comic; a `last_chapter_id` must name a
//!   published, live chapter of it, and a `last_page_number` a live page of
//!   that chapter. One upsert on `uq_reading_progress` (Django inserted,
//!   then on a clash locked and updated).
//! - Errors are "Validation failed." with the serializer errors in
//!   `response`.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors, integer_field};
use platform::time::{drf_datetime, now_micros};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::{COMIC_UNAVAILABLE, published_comic, validation_failed};
use crate::ComicsState;

const CHAPTER: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: false, trim: true };

/// The fields a progress body may send (`comic_id` is the path's).
pub const FIELDS: [&str; 3] = ["comic_id", "last_chapter_id", "last_page_number"];

/// A progress row.
#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: String,
    comic_id: String,
    last_chapter_id: Option<String>,
    last_page_number: Option<i32>,
    updated_at: NaiveDateTime,
}

/// `{id, comic_id, last_chapter_id, last_page_number, updated_at}`.
fn shown(id: &str, comic_id: &str, chapter: Option<&str>, page: Option<i64>, at: NaiveDateTime) -> Value {
    json!({
        "id": id, "comic_id": comic_id, "last_chapter_id": chapter, "last_page_number": page,
        "updated_at": drf_datetime(at),
    })
}

/// `GET reader/comics/{id}/progress/`: the caller's progress, or `{}`.
///
/// # Errors
/// Database errors.
pub async fn read(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT id, comic_id, last_chapter_id, last_page_number, updated_at FROM comic_reading_progress \
         WHERE comic_id = ? AND user_id = ? LIMIT 1",
    )
    .bind(&id)
    .bind(user.id())
    .fetch_optional(&st.core.pool)
    .await?;
    let data = row.map_or_else(
        || json!({}),
        |r| shown(&r.id, &r.comic_id, r.last_chapter_id.as_deref(), r.last_page_number.map(i64::from), r.updated_at),
    );
    Ok(envelope::ok(&data))
}

/// The strict serializer's refusal, before any field is read: a body that
/// is not an object (Django failed on it with a 500, W4-MUC-19) or keys
/// outside [`FIELDS`].
pub fn strict(body: &Body) -> Option<Errors> {
    body.shape_errors().or_else(|| body.unknown_fields(&FIELDS))
}

/// The body's `last_chapter_id` and `last_page_number`, field by field
/// (DRF `CharField(allow_null)`, `IntegerField(allow_null)`).
///
/// # Errors
/// The field errors, as `serializer.errors`.
pub fn fields(body: &Body) -> Result<(Option<String>, Option<i64>), Errors> {
    let mut e = Errors::default();
    let chapter = body.char("last_chapter_id", &CHAPTER, false).map_err(|t| e.add("last_chapter_id", t)).ok().flatten();
    let page = match body.get("last_page_number") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() && body.is_form() => None,
        Some(v) => integer_field(v, None, None).map_err(|t| e.add("last_page_number", t)).ok(),
    };
    if e.is_empty() { Ok((chapter, page)) } else { Err(e) }
}

/// One serializer error on `field`.
fn one(field: &str, text: &str) -> Value {
    json!({ field: [text] })
}

/// Django's `validate`: the chapter and page the body names exist for
/// `comic`; `None` when they do.
async fn place_error(
    conn: &mut MySqlConnection,
    comic: &str,
    chapter: Option<&str>,
    page: Option<i64>,
) -> sqlx::Result<Option<Value>> {
    let Some(chapter) = chapter.filter(|c| !c.is_empty()) else {
        return Ok(page.map(|_| one("last_page_number", "Cannot provide page number without chapter.")));
    };
    let found: Option<String> = sqlx::query_scalar(
        "SELECT id FROM chapter WHERE id = ? AND comic_id = ? AND status = 'published' AND deleted_at IS NULL",
    )
    .bind(chapter)
    .bind(comic)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(chapter) = found else {
        let text = "Chapter not found, not published, or does not belong to this comic.";
        return Ok(Some(one("last_chapter_id", text)));
    };
    let Some(page) = page else { return Ok(None) };
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM chapter_page WHERE chapter_id = ? AND page_number = ? AND deleted_at IS NULL)",
    )
    .bind(&chapter)
    .bind(page)
    .fetch_one(&mut *conn)
    .await?;
    Ok((!exists).then(|| one("last_page_number", "Page not found in this chapter.")))
}

/// `PUT reader/comics/{id}/progress/`: "Reading progress saved successfully"
/// and the row.
///
/// # Errors
/// 400 "Validation failed." with the serializer errors in `response`.
pub async fn save(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = strict(&body) {
        return Err(validation_failed(Value::Object(e.0)));
    }
    let mut tx = st.core.pool.begin().await?;
    let comic = published_comic(&mut tx, &id).await?;
    let (chapter, page) = match (fields(&body), &comic) {
        (Err(mut e), None) => {
            e.add("comic_id", COMIC_UNAVAILABLE);
            return Err(validation_failed(Value::Object(e.0)));
        }
        (Err(e), Some(_)) => return Err(validation_failed(Value::Object(e.0))),
        (Ok(_), None) => return Err(validation_failed(one("comic_id", COMIC_UNAVAILABLE))),
        (Ok(f), Some(_)) => f,
    };
    let comic = comic.unwrap_or_default();
    if let Some(errors) = place_error(&mut tx, &comic, chapter.as_deref(), page).await? {
        return Err(validation_failed(errors));
    }
    let now = now_micros();
    sqlx::query(
        "INSERT INTO comic_reading_progress (id, user_id, comic_id, last_chapter_id, last_page_number, updated_at, \
         created_at) VALUES (?, ?, ?, ?, ?, ?, ?) AS new ON DUPLICATE KEY UPDATE \
         last_chapter_id = new.last_chapter_id, last_page_number = new.last_page_number, updated_at = new.updated_at",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user.id())
    .bind(&comic)
    .bind(&chapter)
    .bind(page)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let row_id: String = sqlx::query_scalar("SELECT id FROM comic_reading_progress WHERE user_id = ? AND comic_id = ?")
        .bind(user.id())
        .bind(&comic)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    let data = shown(&row_id, &comic, chapter.as_deref(), page, now);
    Ok(envelope::ok_with(&Message::general("Reading progress saved successfully"), &data))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: &Value) -> Body {
        Body::from_json(v.as_object().unwrap().clone())
    }

    #[test]
    fn fields_read_like_drf() {
        assert_eq!(fields(&body(&json!({}))).unwrap(), (None, None));
        let got = fields(&body(&json!({"comic_id": "x", "last_chapter_id": " h ", "last_page_number": "3"}))).unwrap();
        assert_eq!(got, (Some("h".into()), Some(3)));
        assert_eq!(fields(&body(&json!({"last_chapter_id": null, "last_page_number": null}))).unwrap(), (None, None));
    }

    #[test]
    fn fields_refuse_like_drf() {
        let e = fields(&body(&json!({"last_chapter_id": "", "last_page_number": "x"}))).unwrap_err();
        assert_eq!(
            Value::Object(e.0),
            json!({"last_chapter_id": ["This field may not be blank."], "last_page_number": ["A valid integer is required."]})
        );
        let e = strict(&body(&json!({"page": 1, "comic_id": "c"}))).unwrap();
        assert_eq!(Value::Object(e.0), json!({"page": ["Unknown field."]}));
        assert!(strict(&body(&json!({"comic_id": "c", "last_page_number": 1}))).is_none());
    }

    #[test]
    fn shown_has_djangos_keys() {
        let at = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, 5).unwrap();
        let v = shown("p", "c", Some("h"), Some(2), at);
        assert_eq!(
            v,
            json!({"id": "p", "comic_id": "c", "last_chapter_id": "h", "last_page_number": 2, "updated_at": "2026-01-02T03:04:05Z"})
        );
        assert_eq!(one("a", "b"), json!({"a": ["b"]}));
    }
}

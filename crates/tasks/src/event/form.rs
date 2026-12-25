//! The event task form (`EventTaskWriteSerializer`, `serializers.py`):
//! `hashtag`, `title`, `description`, `karma`, `type`, `ig`, `level`, `org`
//! and `bonus_time`, with errors as `message = serializer.errors`.
//!
//! - A create needs `hashtag`, `title` and `type`; an edit is partial.
//! - The shared [`crate::rules`] apply (Django checked none of them here):
//!   hashtags unique and system hashtags kept (W2-TSK-4, W2-TSK-6), karma
//!   null or at least 1 (W2-TSK-14).
//! - A form body reads as DRF reads HTML input ([`crate::fields::input`]).

use platform::form::{Body, CharSpec, Errors, datetime_field};
use sqlx::MySqlConnection;

use crate::changes::{Changes, Val};
use crate::fields::{Input, input, int, key, text};
use crate::rules::{self, KARMA_MIN};

const HASHTAG: CharSpec = CharSpec::text(75);
const TITLE: CharSpec = CharSpec::text(75);
const DESCRIPTION: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };

/// The columns whose change sends an approved task back to review.
pub const REVIEWED: [&str; 3] = ["karma", "type_id", "ig_id"];

/// The task an edit changes: its id and hashtag.
#[derive(Debug, Clone, Copy)]
pub struct Editing<'a> {
    /// Task id.
    pub id: &'a str,
    /// Current hashtag.
    pub hashtag: &'a str,
}

/// Validates `body`; `editing` is the task an edit changes.
///
/// # Errors
/// A failed query.
pub async fn validate(
    conn: &mut MySqlConnection,
    body: &Body,
    editing: Option<Editing<'_>>,
) -> sqlx::Result<Result<Changes, Errors>> {
    if let Some(errors) = body.shape_errors() {
        return Ok(Err(errors));
    }
    let create = editing.is_none();
    let mut out = Changes::default();
    let mut errors = Errors::default();
    if let Some(hashtag) = text(body, "hashtag", &HASHTAG, create, &mut errors) {
        let hashtag = hashtag.unwrap_or_default();
        match editing {
            Some(task) if rules::is_protected(task.hashtag) && hashtag != task.hashtag => {
                errors.add("hashtag", rules::SYSTEM_HASHTAG);
            }
            _ => match rules::hashtag_clash(conn, &hashtag, editing.map(|t| t.id)).await? {
                Some(message) => errors.add("hashtag", message),
                None => out.put("hashtag", Val::Text(Some(hashtag))),
            },
        }
    }
    if let Some(title) = text(body, "title", &TITLE, create, &mut errors) {
        out.put("title", Val::Text(title));
    }
    if let Some(description) = text(body, "description", &DESCRIPTION, false, &mut errors) {
        out.put("description", Val::Text(description));
    }
    int(body, "karma", "karma", (true, KARMA_MIN), false, &mut out, &mut errors);
    key(conn, body, "type", "type_id", true, create, &mut out, &mut errors).await?;
    key(conn, body, "ig", "ig_id", false, create, &mut out, &mut errors).await?;
    key(conn, body, "level", "level_id", false, create, &mut out, &mut errors).await?;
    key(conn, body, "org", "org_id", false, create, &mut out, &mut errors).await?;
    match input(body, "bonus_time", (true, false), create, false) {
        Input::Skip => {}
        Input::Null => out.put("bonus_time", Val::Time(None)),
        Input::Given(v) => match datetime_field(v) {
            Ok(t) => out.put("bonus_time", Val::Time(Some(t))),
            Err(message) => errors.add("bonus_time", message),
        },
    }
    Ok(if errors.is_empty() { Ok(out) } else { Err(errors) })
}

/// Whether the changes move a reviewed field of a task whose values are
/// `current` (`karma`, `type_id`, `ig_id`).
///
/// ```
/// use tasks::changes::{Changes, Val};
/// use tasks::event::form::moves_reviewed;
/// let now = (Some(5), "t1", None);
/// let mut c = Changes::default();
/// c.put("karma", Val::Int(Some(5)));
/// c.put("title", Val::Text(Some("new".into())));
/// assert!(!moves_reviewed(&c, now));
/// c.put("ig_id", Val::Text(Some("g1".into())));
/// assert!(moves_reviewed(&c, now));
/// let mut k = Changes::default();
/// k.put("karma", Val::Int(None));
/// assert!(moves_reviewed(&k, now));
/// let mut t = Changes::default();
/// t.put("type_id", Val::Text(Some("t2".into())));
/// assert!(moves_reviewed(&t, now));
/// ```
pub fn moves_reviewed(changes: &Changes, (karma, type_id, ig_id): (Option<i32>, &str, Option<&str>)) -> bool {
    REVIEWED.iter().any(|column| match (column, changes.get(column)) {
        (&"karma", Some(Val::Int(v))) => *v != karma.map(i64::from),
        (&"type_id", Some(Val::Text(v))) => v.as_deref() != Some(type_id),
        (&"ig_id", Some(Val::Text(v))) => v.as_deref() != ig_id,
        _ => false,
    })
}

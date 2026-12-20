//! The staff task form (`TaskModifySerializer`, dash_task_serializer.py):
//! field rules in Django's order, errors as `message = serializer.errors`.
//!
//! - A create needs `hashtag`, `title` and `type`; an edit is partial.
//! - `created_by` and `updated_by` are never read from the body (W2-TSK-13:
//!   Django's edit let the body change the author).
//! - The shared [`crate::rules`] apply: hashtags unique and system hashtags
//!   kept (W2-TSK-4, W2-TSK-6), bounds (W2-TSK-14), `http(s)` links
//!   (W2-TSK-26).
//! - A form body reads as DRF reads HTML input: an empty value is null
//!   where null is allowed, a missing boolean is false on a create.
//! - Legacy `event` text that is the id of an existing event moves to
//!   `event_id`, as Django's `validate` does.

use platform::form::{Body, CharSpec, Errors, INVALID_URL, datetime_field, uuid_field};
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::changes::{Changes, Val};
use crate::fields::{Input, boolean, input, int, key, text};
use crate::row::TaskRow;
use crate::rules::{self, BONUS_MIN, KARMA_MIN, USAGE_MIN};

const HASHTAG: CharSpec = CharSpec::text(75);
const LINK: CharSpec = CharSpec::optional(200);
const TITLE: CharSpec = CharSpec::text(75);
const DESCRIPTION: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };
const EVENT: CharSpec = CharSpec { max_length: Some(50), allow_null: true, allow_blank: false, trim: true };
const EVENT_ID: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: false, trim: true };

/// Validates `body`; `editing` is the task an edit changes.
pub async fn validate(
    conn: &mut MySqlConnection,
    body: &Body,
    editing: Option<&TaskRow>,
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
            Some(task) if rules::is_protected(&task.hashtag) && hashtag != task.hashtag => {
                errors.add("hashtag", rules::SYSTEM_HASHTAG);
            }
            _ => match rules::hashtag_clash(conn, &hashtag, editing.map(|t| t.id.as_str())).await? {
                Some(message) => errors.add("hashtag", message),
                None => out.put("hashtag", Val::Text(Some(hashtag))),
            },
        }
    }
    if let Some(link) = text(body, "discord_link", &LINK, false, &mut errors) {
        if link.as_deref().is_some_and(|l| !rules::link_ok(l)) {
            errors.add("discord_link", INVALID_URL);
        } else {
            out.put("discord_link", Val::Text(link));
        }
    }
    if let Some(title) = text(body, "title", &TITLE, create, &mut errors) {
        out.put("title", Val::Text(title));
    }
    if let Some(description) = text(body, "description", &DESCRIPTION, false, &mut errors) {
        out.put("description", Val::Text(description));
    }
    int(body, "karma", "karma", (true, KARMA_MIN), false, &mut out, &mut errors);
    key(conn, body, "channel", "channel_id", false, create, &mut out, &mut errors).await?;
    key(conn, body, "type", "type_id", true, create, &mut out, &mut errors).await?;
    boolean(body, "active", create, &mut out, &mut errors);
    boolean(body, "variable_karma", create, &mut out, &mut errors);
    int(body, "usage_count", "usage_count", (false, USAGE_MIN), false, &mut out, &mut errors);
    key(conn, body, "level", "level_id", false, create, &mut out, &mut errors).await?;
    key(conn, body, "org", "org_id", false, create, &mut out, &mut errors).await?;
    key(conn, body, "ig", "ig_id", false, create, &mut out, &mut errors).await?;
    if let Some(event) = text(body, "event", &EVENT, false, &mut errors) {
        out.put("event", Val::Text(event));
    }
    int(body, "bonus_karma", "bonus_karma", (true, BONUS_MIN), false, &mut out, &mut errors);
    match input(body, "bonus_time", (true, false), create, false) {
        Input::Skip => {}
        Input::Null => out.put("bonus_time", Val::Time(None)),
        Input::Given(v) => match datetime_field(v) {
            Ok(t) => out.put("bonus_time", Val::Time(Some(t))),
            Err(message) => errors.add("bonus_time", message),
        },
    }
    if let Some(event_id) = text(body, "event_id", &EVENT_ID, false, &mut errors) {
        if event_id.as_deref().is_some_and(|id| uuid_field(&Value::from(id)).is_err()) {
            errors.add("event_id", "Invalid event id.");
        } else {
            out.put("event_id", Val::Text(event_id));
        }
    }
    if !errors.is_empty() {
        return Ok(Err(errors));
    }
    move_event_text(conn, &mut out).await?;
    Ok(Ok(out))
}

/// Django's `validate`: event text that names an existing event, given
/// without an `event_id`, becomes the `event_id`.
async fn move_event_text(conn: &mut MySqlConnection, out: &mut Changes) -> sqlx::Result<()> {
    let Some(Val::Text(Some(text))) = out.get("event").cloned() else { return Ok(()) };
    if out.event_id().flatten().is_some_and(|id| !id.is_empty()) || uuid_field(&Value::from(text.as_str())).is_err() {
        return Ok(());
    }
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM events WHERE id = ?").bind(&text).fetch_optional(&mut *conn).await?;
    if found.is_some() {
        out.put("event", Val::Text(None));
        out.put("event_id", Val::Text(Some(text)));
    }
    Ok(())
}

//! The body of `POST comics/` and `PATCH comics/{comic_id}/` (Django
//! `ComicWriteSerializer`, strict).
//!
//! - `title` (150, trimmed) is required on create; `description` and
//!   `cover_image_key` (255) may be null or blank; `creator_muid` names an
//!   active account and is required on create, read but unused on edits.
//! - A cover is a file the caller uploaded (W4-MUC-3); an edit may send
//!   the stored value again unchanged.
//! - Field errors come together, in Django's field order, as the general
//!   message; the create-only `creator_muid` check runs after them.

use platform::envelope::ApiResult;
use platform::form::{Body, CharSpec, Errors};
use sqlx::MySqlConnection;

use super::render::Row;
use crate::ComicsState;

/// The fields the serializer knows, in its order.
pub const FIELDS: [&str; 4] = ["title", "description", "cover_image_key", "creator_muid"];

/// `title`: required text of at most 150 characters.
pub const TITLE: CharSpec = CharSpec::text(150);

/// `description`: any length, null or blank allowed.
pub const DESCRIPTION: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };

/// `cover_image_key`: at most 255 characters, null or blank allowed.
pub const COVER: CharSpec = CharSpec::optional(255);

/// A muid: any length, no null or blank.
pub const MUID: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };

/// Django's error when a create names no creator.
pub const CREATOR_REQUIRED: &str = "This field is required when creating a comic.";

/// Django's error for a muid that names no active account.
///
/// ```
/// assert_eq!(comics::comic::form::no_creator("x@m"), "No active user with muid \"x@m\" found.");
/// ```
pub fn no_creator(muid: &str) -> String {
    format!("No active user with muid \"{muid}\" found.")
}

/// A comic write's fields; `None` for a field the body did not send.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Fields {
    /// The title.
    pub title: Option<String>,
    /// The description (`Some(None)`: null).
    pub description: Option<Option<String>>,
    /// The cover's key (`Some(None)`: null).
    pub cover_image_key: Option<Option<String>>,
    /// The id of the account `creator_muid` names.
    pub creator: Option<String>,
}

/// The id and stored muid of the active account with `muid` (compared as
/// Django's lookup compares it, in SQL).
///
/// # Errors
/// Database errors.
pub async fn active_by_muid(conn: &mut MySqlConnection, muid: &str) -> sqlx::Result<Option<(String, String)>> {
    let sql = format!("SELECT u.id, u.muid FROM `user` u WHERE u.muid = ? AND {}", platform::db::ACTIVE);
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(muid).fetch_optional(&mut *conn).await
}

/// The fields of `body`, sent by `caller`; `edit` is the comic an edit
/// changes (`None` on create).
///
/// # Errors
/// 400 with the serializer's errors as the general message.
pub async fn read(
    st: &ComicsState,
    conn: &mut MySqlConnection,
    body: &Body,
    caller: &str,
    edit: Option<&Row>,
) -> ApiResult<Fields> {
    super::strict(body, &FIELDS)?;
    let mut e = Errors::default();
    let mut f = Fields::default();
    match body.char("title", &TITLE, edit.is_none()) {
        Ok(title) => f.title = title,
        Err(m) => e.add("title", m),
    }
    if body.get("description").is_some() {
        match body.char("description", &DESCRIPTION, false) {
            Ok(d) => f.description = Some(d),
            Err(m) => e.add("description", m),
        }
    }
    if body.get("cover_image_key").is_some() {
        match body.char("cover_image_key", &COVER, false) {
            Ok(Some(text)) if !text.is_empty() => {
                let current = edit.and_then(|r| r.cover_image_key.as_deref());
                if current == Some(text.as_str()) {
                    f.cover_image_key = Some(Some(text));
                } else {
                    match st.uploads.own_key(caller, &text).await {
                        Ok(key) => f.cover_image_key = Some(Some(key.as_str().to_owned())),
                        Err(refused) => e.add("cover_image_key", refused.to_string()),
                    }
                }
            }
            Ok(cover) => f.cover_image_key = Some(cover),
            Err(m) => e.add("cover_image_key", m),
        }
    }
    if body.get("creator_muid").is_some() {
        match body.char("creator_muid", &MUID, false) {
            Ok(Some(muid)) => match active_by_muid(conn, &muid).await? {
                Some((id, _)) => f.creator = Some(id),
                None => e.add("creator_muid", no_creator(&muid)),
            },
            Ok(None) => {}
            Err(m) => e.add("creator_muid", m),
        }
    }
    if !e.is_empty() {
        return Err(e.into_general_error());
    }
    if edit.is_none() && f.creator.is_none() {
        e.add("creator_muid", CREATOR_REQUIRED);
        return Err(e.into_general_error());
    }
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_follow_the_model() {
        use platform::form::{BLANK, NULL};
        let body = Body::from_json(
            serde_json::json!({"t": " ", "n": null, "m": " a@m ", "long": "x".repeat(151)})
                .as_object()
                .unwrap()
                .clone(),
        );
        assert_eq!(TITLE.max_length, Some(150));
        assert_eq!(body.char("t", &TITLE, true), Err(BLANK.into()));
        assert_eq!(body.char("n", &TITLE, true), Err(NULL.into()));
        assert!(body.char("long", &TITLE, true).is_err());
        assert_eq!(
            (body.char("t", &DESCRIPTION, false), body.char("n", &DESCRIPTION, false)),
            (Ok(Some(String::new())), Ok(None))
        );
        assert!(body.char("long", &DESCRIPTION, false).is_ok(), "no limit");
        assert_eq!(COVER.max_length, Some(255));
        assert_eq!(body.char("n", &COVER, false), Ok(None));
        assert_eq!(body.char("m", &MUID, true), Ok(Some("a@m".into())));
        assert_eq!(body.char("t", &MUID, true), Err(BLANK.into()));
        assert_eq!(FIELDS[3], "creator_muid");
    }
}

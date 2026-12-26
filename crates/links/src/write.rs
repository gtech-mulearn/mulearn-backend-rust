//! `POST` (create), `PUT` (edit) and `DELETE` of `UrlShortenerAPI`
//! (`url_shortener_view.py`), each with its audit row in the same
//! transaction: `SHORT_LINK_CREATE`, `SHORT_LINK_UPDATE` and
//! `SHORT_LINK_DELETE`, holding the title, short URL and target.
//!
//! An edit finds the link first ("Invalid Url ID"), then checks the body;
//! `short_url` is required again, as Django's full update read it, and
//! `title` is written when sent (W5-URL-4). A `short_url` another link holds
//! is refused with the `UniqueValidator`'s text, also when two writes race
//! for it (W5-URL-6). A delete of an unknown link is a 400 (W5-URL-7). The
//! link's clicks go with it (the foreign key cascades).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::{Body, Errors};
use platform::permission::Permission;
use platform::time::{now_micros, whole_second};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::LinksState;
use crate::form::{Fields, RULE, TAKEN, fields, short_url_ok};

/// A stored link's id and the fields an audit row holds.
#[derive(Debug, Clone, sqlx::FromRow)]
struct Stored {
    id: String,
    title: String,
    short_url: String,
    long_url: String,
}

impl Stored {
    /// The audit row's data.
    fn data(&self) -> Value {
        json!({"title": self.title, "short_url": self.short_url, "long_url": self.long_url})
    }
}

/// The link `id` names, locked for this transaction.
async fn locked(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Stored>> {
    sqlx::query_as("SELECT id, title, short_url, long_url FROM url_shortener WHERE id = ? FOR UPDATE")
        .bind(id)
        .fetch_optional(conn)
        .await
}

/// The body's fields once every check passed: the field checks, then
/// `short_url`'s uniqueness (as the table's key compares it, leaving out
/// the link being edited), then its character rule when it is new or
/// changed (`current` is the edited link's).
async fn checked(
    conn: &mut MySqlConnection,
    headers: &HeaderMap,
    bytes: &[u8],
    edited: Option<&Stored>,
) -> ApiResult<Fields> {
    let body = Body::parse(headers, bytes)?;
    let (f, mut errors) = fields(&body).map_err(Errors::into_message_error)?;
    if let Some(short) = &f.short_url {
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM url_shortener WHERE short_url = ? AND (? IS NULL OR id <> ?))",
        )
        .bind(short)
        .bind(edited.map(|s| &s.id))
        .bind(edited.map(|s| &s.id))
        .fetch_one(&mut *conn)
        .await?;
        if taken {
            errors.add("short_url", TAKEN);
        } else if edited.is_none_or(|s| s.short_url != *short) && !short_url_ok(short) {
            errors.add("short_url", RULE);
        }
    }
    if errors.is_empty() { Ok(f) } else { Err(errors.into_message_error()) }
}

/// A write that met the `short_url` key after the check (a racing write
/// took it first) answers as the check would have.
fn race(err: sqlx::Error) -> ApiError {
    match &err {
        sqlx::Error::Database(e) if e.is_unique_violation() => {
            let mut errors = Errors::default();
            errors.add("short_url", TAKEN);
            errors.into_message_error()
        }
        _ => err.into(),
    }
}

/// Writes the audit row of a link change.
async fn record(
    conn: &mut MySqlConnection,
    action: Action,
    user: &AuthUser,
    id: &str,
    old: Option<Value>,
    new: Option<Value>,
) -> sqlx::Result<()> {
    audit::record(
        conn,
        Entry {
            action,
            actor_id: user.id(),
            subject_id: None,
            ig_id: None,
            entity_name: "url_shortener",
            entity_id: id,
            old_data: old,
            new_data: new,
            remarks: None,
        },
    )
    .await
    .map(drop)
}

/// `POST create/` and `list/`: a new link; a left-out title or target is
/// stored empty, as Django did.
pub async fn create(
    State(st): State<LinksState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ShortLinkManage).await?;
    let mut tx = st.core.pool.begin().await?;
    let f = checked(&mut tx, &headers, &bytes, None).await?;
    let link = Stored {
        id: uuid::Uuid::new_v4().to_string(),
        title: f.title.unwrap_or_default(),
        short_url: f.short_url.unwrap_or_default(),
        long_url: f.long_url.unwrap_or_default(),
    };
    let now = whole_second(now_micros());
    sqlx::query(
        "INSERT INTO url_shortener (id, title, short_url, long_url, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&link.id)
    .bind(&link.title)
    .bind(&link.short_url)
    .bind(&link.long_url)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(race)?;
    record(&mut tx, Action::ShortLinkCreate, &user, &link.id, None, Some(link.data())).await?;
    tx.commit().await?;
    Ok(ok_message("Url created successfully."))
}

/// `PUT edit/{url_id}/` and `delete/{url_id}/`: the new short URL, and the
/// target and title when sent.
pub async fn update(
    State(st): State<LinksState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ShortLinkManage).await?;
    let mut tx = st.core.pool.begin().await?;
    let Some(old) = locked(&mut tx, &id).await? else { return Err(ApiError::bad("Invalid Url ID")) };
    let f = checked(&mut tx, &headers, &bytes, Some(&old)).await?;
    let new = Stored {
        id: old.id.clone(),
        title: f.title.unwrap_or_else(|| old.title.clone()),
        short_url: f.short_url.unwrap_or_else(|| old.short_url.clone()),
        long_url: f.long_url.unwrap_or_else(|| old.long_url.clone()),
    };
    sqlx::query(
        "UPDATE url_shortener SET title = ?, short_url = ?, long_url = ?, updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&new.title)
    .bind(&new.short_url)
    .bind(&new.long_url)
    .bind(user.id())
    .bind(whole_second(now_micros()))
    .bind(&new.id)
    .execute(&mut *tx)
    .await
    .map_err(race)?;
    record(&mut tx, Action::ShortLinkUpdate, &user, &new.id, Some(old.data()), Some(new.data())).await?;
    tx.commit().await?;
    Ok(ok_message("Url Edited Successfully"))
}

/// `DELETE delete/{url_id}/` and `edit/{url_id}/`.
pub async fn delete(State(st): State<LinksState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ShortLinkManage).await?;
    let mut tx = st.core.pool.begin().await?;
    let Some(old) = locked(&mut tx, &id).await? else { return Err(ApiError::bad("invalid URL id")) };
    sqlx::query("DELETE FROM url_shortener WHERE id = ?").bind(&old.id).execute(&mut *tx).await?;
    record(&mut tx, Action::ShortLinkDelete, &user, &old.id, Some(old.data()), None).await?;
    tx.commit().await?;
    Ok(ok_message("Url deleted successfully.."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_data_names_the_three_fields() {
        let s = Stored { id: "i".into(), title: "T".into(), short_url: "s".into(), long_url: "https://x.org".into() };
        assert_eq!(s.data(), json!({"title": "T", "short_url": "s", "long_url": "https://x.org"}));
    }

    /// A database error of `kind`.
    #[derive(Debug)]
    struct Fake(sqlx::error::ErrorKind);

    impl std::fmt::Display for Fake {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("fake")
        }
    }

    impl std::error::Error for Fake {}

    impl sqlx::error::DatabaseError for Fake {
        fn message(&self) -> &'static str {
            "fake"
        }
        fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
            self
        }
        fn kind(&self) -> sqlx::error::ErrorKind {
            match self.0 {
                sqlx::error::ErrorKind::UniqueViolation => sqlx::error::ErrorKind::UniqueViolation,
                _ => sqlx::error::ErrorKind::Other,
            }
        }
    }

    #[test]
    fn a_lost_race_for_the_key_answers_the_check_text() {
        let lost = race(sqlx::Error::Database(Box::new(Fake(sqlx::error::ErrorKind::UniqueViolation))));
        let ApiError::BadRequest { message, .. } = lost else { panic!("a 400") };
        assert_eq!(message.extra["short_url"], json!([TAKEN]));
        let other = race(sqlx::Error::Database(Box::new(Fake(sqlx::error::ErrorKind::Other))));
        assert!(!matches!(other, ApiError::BadRequest { .. }));
        assert!(!matches!(race(sqlx::Error::RowNotFound), ApiError::BadRequest { .. }));
    }
}

//! Writing interest groups: creating one (Admins, IG Lead), a company's
//! request for a new one, editing (one handler behind PUT `ig/{pk}/` and
//! PATCH `ig/get/{pk}/`, owner ruling Q6) and deleting (Admins, ruling Q4).
//!
//! Each write is one transaction: the group row, its images, its role
//! titles and its people. It locks the rows of the people it will link
//! first, in id order, then the group's row (ADR 0017, W2-IGA-63): an
//! account suspended or erased meanwhile gets no link, and the mentors are
//! checked under those locks. Holders the write removes are not locked.
//! After the commit the IG list version moves on
//! (W2-IGA-12), the cached roles of everyone whose links changed are
//! dropped, an image file from before media assets is removed when the
//! slot got a new value (as Django does), and Discord hears about a
//! created, renamed or deleted group.

pub mod create;
pub mod edit;
pub mod fields;
pub mod mentors;
pub mod remove;
pub mod staff;
pub mod titles;

use chrono::NaiveDateTime;
use platform::envelope::ApiError;
use platform::ig_media::{self, IgImages};
use platform::media::Picture;
use platform::media_attach::{self, AttachError, IG_COVER, Purpose};
use serde::Serialize;
use serde_json::{Value, json};
use platform::sql::fetch_in;
use sqlx::{MySql, MySqlConnection, Transaction};

use self::fields::Draft;
use crate::GroupsState;

/// The active users among `muids`, as `(id, muid)`.
pub(crate) async fn active_by_muid<'c, E>(exec: E, muids: &[impl AsRef<str>]) -> sqlx::Result<Vec<(String, String)>>
where
    E: sqlx::Executor<'c, Database = MySql>,
{
    let sql = "SELECT id, muid FROM `user` WHERE muid IN ({ids}) AND suspended_at IS NULL AND suspended_by IS NULL";
    fetch_in(exec, sql, &[], muids).await
}

/// Locks the rows of the users the write will link: its `leads` (when it
/// syncs them) and its `mentors`, by μID.
pub(crate) async fn lock_people(
    tx: &mut Transaction<'_, MySql>,
    leads: Option<&[String]>,
    mentors: Option<&[String]>,
) -> sqlx::Result<()> {
    let muids: Vec<&String> = leads.into_iter().chain(mentors).flatten().collect();
    let ids: Vec<(String,)> = fetch_in(&mut **tx, "SELECT id FROM `user` WHERE muid IN ({ids})", &[], &muids).await?;
    let ids: Vec<String> = ids.into_iter().map(|(id,)| id).collect();
    platform::db::lock_users(tx, &ids).await
}

/// A written group as Django's create and update serializer answers it.
#[derive(Debug, sqlx::FromRow, Serialize)]
struct Row {
    name: String,
    code: String,
    category: String,
    status: String,
    about: Option<String>,
    prerequisites: Option<String>,
    career_opportunities: Option<String>,
    resource: Option<String>,
    top_blogs: Option<String>,
    people_to_follow: Option<String>,
    leads: Option<String>,
    mentors: Option<String>,
    thinktank: Option<String>,
    office_hours: Option<String>,
    created_by: String,
    updated_by: String,
}

/// The row with its images, in Django's field order.
#[derive(Serialize)]
struct Answer {
    #[serde(flatten)]
    row: Row,
    #[serde(flatten)]
    images: IgImages,
}

/// `{"interestGroup": {...}}` for group `id`, read after the commit.
///
/// # Errors
/// A failed query, or a group deleted meanwhile.
pub(crate) async fn answer(st: &GroupsState, id: &str) -> Result<Value, ApiError> {
    let row: Row = sqlx::query_as(
        "SELECT name, code, category, CAST(status AS CHAR) AS status, about, prerequisites, career_opportunities,
                resource, top_blogs, people_to_follow, leads, mentors, thinktank, office_hours, created_by, updated_by
         FROM interest_group WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&st.core.pool)
    .await?
    .ok_or_else(|| ApiError::bad("Interest Group not found"))?;
    let images = ig_media::load(&st.core.pool, &st.core.media, &[id]).await?.get(id);
    Ok(json!({ "interestGroup": Answer { row, images } }))
}

/// What a create or an edit answers when another write took the name or
/// code between the check and the save (the columns' unique keys).
pub const RACED: &str = "An interest group with this name or code was just saved. Try again.";

/// An edit checked against a group that changed before its lock was taken.
pub const CHANGED: &str = "This interest group was just changed. Reload it and try again.";

/// A unique key's refusal as a 400 ([`RACED`]); any other failure as it is.
pub(crate) fn unique(e: sqlx::Error) -> ApiError {
    match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => ApiError::bad(RACED),
        _ => e.into(),
    }
}

/// Inserts group `id` from a checked create or request.
pub(crate) async fn insert(
    conn: &mut MySqlConnection,
    id: &str,
    draft: &Draft,
    status: &str,
    actor: &str,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    let texts: Vec<&str> = draft.texts.iter().map(|(c, _)| *c).collect();
    let extra = if texts.is_empty() { String::new() } else { format!(", {}", texts.join(", ")) };
    let marks = ", ?".repeat(texts.len());
    let sql = format!(
        "INSERT INTO interest_group (id, name, code, category, status, created_by, updated_by, created_at, updated_at{extra})
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?{marks})"
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .bind(draft.name.as_deref())
        .bind(draft.code.as_deref())
        .bind(draft.category.as_deref().unwrap_or("others"))
        .bind(status)
        .bind(actor)
        .bind(actor)
        .bind(now)
        .bind(now);
    for (_, value) in &draft.texts {
        q = q.bind(value.as_deref());
    }
    q.execute(conn).await.map(|_| ())
}

/// Writes an edit's columns to group `id`.
pub(crate) async fn update(
    conn: &mut MySqlConnection,
    id: &str,
    draft: &Draft,
    actor: &str,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    let mut sets: Vec<&str> = Vec::new();
    let mut values: Vec<Option<&str>> = Vec::new();
    for (column, value) in [("name", &draft.name), ("code", &draft.code), ("category", &draft.category)] {
        if let Some(v) = value {
            sets.push(column);
            values.push(Some(v));
        }
    }
    for (column, value) in &draft.texts {
        sets.push(column);
        values.push(value.as_deref());
    }
    let assigned: Vec<String> =
        sets.iter().map(|c| format!("{c} = ?")).chain(["updated_by = ?, updated_at = ?".into()]).collect();
    let sql = format!("UPDATE interest_group SET {} WHERE id = ?", assigned.join(", "));
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for v in values {
        q = q.bind(v);
    }
    q.bind(actor).bind(now).bind(id).execute(conn).await.map(|_| ())
}

/// Sets the image slots the body sent.
///
/// # Errors
/// An image the caller may not use (Django `MediaError`, 400), or a failed
/// query.
pub(crate) async fn attach(conn: &mut MySqlConnection, id: &str, draft: &Draft, actor: &str) -> Result<(), ApiError> {
    for (purpose, value) in &draft.images {
        media_attach::set(&mut *conn, purpose, id, value, actor).await.map_err(|e| match e {
            AttachError::Refused(text) => ApiError::bad(text),
            AttachError::Db(e) => e.into(),
        })?;
    }
    Ok(())
}

/// The legacy file of an image slot.
fn legacy(purpose: &Purpose) -> Picture {
    if *purpose == IG_COVER { Picture::IgCover } else { Picture::IgIcon }
}

/// After the commit: the users' cached roles go, the IG list version moves
/// on, and the legacy files of the slots that got a value are removed.
pub(crate) async fn settle(st: &GroupsState, id: &str, draft: &Draft, users: &[String]) {
    st.core.permissions.invalidate_many(users).await;
    st.core.django_cache.bump_ig_list().await;
    let kinds: Vec<Picture> = draft.images.iter().map(|(p, _)| legacy(p)).collect();
    drop_legacy(st, id, &kinds).await;
}

/// Removes group `id`'s legacy image files of `kinds`, after the commit; a
/// failure is logged, as the write stands.
pub(crate) async fn drop_legacy(st: &GroupsState, id: &str, kinds: &[Picture]) {
    for kind in kinds {
        if let Err(e) = st.core.media.remove(*kind, id).await {
            tracing::warn!(error = %e, ig = id, "could not remove a legacy group image");
        }
    }
}

#[cfg(test)]
mod tests {
    use platform::media_attach::IG_ICON;

    use super::*;

    #[test]
    fn each_slot_replaces_its_own_legacy_file() {
        assert_eq!(legacy(&IG_COVER), Picture::IgCover);
        assert_eq!(legacy(&IG_ICON), Picture::IgIcon);
    }

    /// A database error of one kind.
    #[derive(Debug)]
    struct Refused(bool);

    impl std::fmt::Display for Refused {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("refused")
        }
    }

    impl std::error::Error for Refused {}

    impl sqlx::error::DatabaseError for Refused {
        fn message(&self) -> &'static str {
            "refused"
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
            if self.0 { sqlx::error::ErrorKind::UniqueViolation } else { sqlx::error::ErrorKind::Other }
        }
    }

    #[test]
    fn a_taken_key_is_a_400_and_anything_else_stays_a_failure() {
        let raced = unique(sqlx::Error::Database(Box::new(Refused(true))));
        assert!(
            matches!(&raced, ApiError::BadRequest { message, .. } if message.general == [json!(RACED)]),
            "{raced:?}"
        );
        let other = unique(sqlx::Error::Database(Box::new(Refused(false))));
        assert!(!matches!(other, ApiError::BadRequest { .. }), "{other:?}");
        assert!(!matches!(unique(sqlx::Error::RowNotFound), ApiError::BadRequest { .. }));
    }
}

//! Chapter writes inside one transaction each: the number check, the
//! deleted holder of a number moved away (W4-MUC-7), the slug (W4-MUC-8)
//! and the row.

use chrono::NaiveDateTime;
use platform::form::Errors;
use platform::sql::{Arg, execute};
use platform::user_fields::duplicate_key;
use sqlx::MySqlConnection;

use super::form::Fields;
use super::number::Number;
use crate::slug::{self, Table};

/// DRF's `UniqueTogetherValidator` message for a number a live chapter of
/// the comic holds. It runs before the serializer's own `validate()`, so
/// Django never reached that method's text.
pub const NUMBER_TAKEN: &str = "The fields comic, chapter_number must make a unique set.";

/// The unique key on `(comic_id, chapter_number)`.
const NUMBER_KEY: &str = "uq_comic_chapter_number";

/// The validator's error for a taken number, under `non_field_errors`.
pub fn number_taken() -> Errors {
    let mut e = Errors::default();
    e.add("non_field_errors", NUMBER_TAKEN);
    e
}

/// Why a chapter write did not happen.
#[derive(Debug)]
pub enum WriteError {
    /// The number is taken: [`number_taken`].
    Taken,
    /// The database failed.
    Db(sqlx::Error),
}

impl From<sqlx::Error> for WriteError {
    fn from(e: sqlx::Error) -> Self {
        if e.as_database_error().and_then(|d| duplicate_key(d.message())) == Some(NUMBER_KEY) {
            Self::Taken
        } else {
            Self::Db(e)
        }
    }
}

/// Whether a live chapter of `comic_id` other than `except` holds `number`.
///
/// # Errors
/// Database errors.
pub async fn live_number(
    conn: &mut MySqlConnection,
    comic_id: &str,
    number: Number,
    except: &str,
) -> sqlx::Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM chapter WHERE comic_id = ? AND chapter_number = CAST(? AS DECIMAL(6,2)) \
               AND deleted_at IS NULL AND id <> ?)";
    let (found,): (bool,) =
        sqlx::query_as(sql).bind(comic_id).bind(number.text()).bind(except).fetch_one(&mut *conn).await?;
    Ok(found)
}

/// Moves a deleted chapter of `comic_id` holding `number` one above the
/// comic's highest number, so the number can be used again (W4-MUC-7).
///
/// # Errors
/// Database errors.
pub async fn free_number(conn: &mut MySqlConnection, comic_id: &str, number: Number) -> sqlx::Result<()> {
    let top: Option<String> =
        sqlx::query_scalar("SELECT CAST(MAX(chapter_number) AS CHAR) FROM chapter WHERE comic_id = ? FOR UPDATE")
            .bind(comic_id)
            .fetch_one(&mut *conn)
            .await?;
    let Some(top) = top else { return Ok(()) };
    sqlx::query(
        "UPDATE chapter SET chapter_number = CAST(? AS DECIMAL(6,2)) + 1 WHERE comic_id = ? \
         AND chapter_number = CAST(? AS DECIMAL(6,2)) AND deleted_at IS NOT NULL",
    )
    .bind(top)
    .bind(comic_id)
    .bind(number.text())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A new chapter of `comic_id` by `user_id` from `f` (title and number
/// present). The slug is retried once if a concurrent write takes it.
///
/// # Errors
/// [`WriteError`].
pub async fn insert(
    conn: &mut MySqlConnection,
    id: &str,
    comic_id: &str,
    f: &Fields,
    user_id: &str,
    now: NaiveDateTime,
) -> Result<(), WriteError> {
    let number = f.chapter_number.unwrap_or_default();
    if live_number(conn, comic_id, number, id).await? {
        return Err(WriteError::Taken);
    }
    free_number(conn, comic_id, number).await?;
    let title = f.title.clone().unwrap_or_default();
    let mut retried = false;
    loop {
        let slug = slug::unique(conn, Table::Chapter, &title, id).await?;
        let done = sqlx::query(
            "INSERT INTO chapter (id, comic_id, title, slug, description, chapter_number, cover_image_key, status, \
             updated_by, updated_at, created_by, created_at) \
             VALUES (?, ?, ?, ?, ?, CAST(? AS DECIMAL(6,2)), ?, 'draft', ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(comic_id)
        .bind(&title)
        .bind(&slug)
        .bind(f.description.clone().flatten())
        .bind(number.text())
        .bind(f.cover_image_key.clone().flatten())
        .bind(user_id)
        .bind(now)
        .bind(user_id)
        .bind(now)
        .execute(&mut *conn)
        .await;
        match done {
            Err(e) if !retried && slug::is_slug_clash(&e) => retried = true,
            other => return other.map(|_| ()).map_err(WriteError::from),
        }
    }
}

/// Applies `f` to the chapter `id` of `comic_id` whose title is `title`:
/// only the columns sent, the slug when the title changes, and who and when.
///
/// # Errors
/// [`WriteError`].
pub async fn update(
    conn: &mut MySqlConnection,
    id: &str,
    comic_id: &str,
    title: &str,
    f: &Fields,
    user_id: &str,
    now: NaiveDateTime,
) -> Result<(), WriteError> {
    if let Some(number) = f.chapter_number {
        if live_number(conn, comic_id, number, id).await? {
            return Err(WriteError::Taken);
        }
        free_number(conn, comic_id, number).await?;
    }
    let mut retried = false;
    loop {
        let (mut sets, mut args) = (Vec::new(), Vec::new());
        if let Some(t) = &f.title {
            sets.push("title = ?");
            args.push(Arg::Str(t.clone()));
            if t != title {
                sets.push("slug = ?");
                args.push(Arg::Str(slug::unique(conn, Table::Chapter, t, id).await?));
            }
        }
        if let Some(d) = &f.description {
            sets.push("description = ?");
            args.push(Arg::MaybeStr(d.clone()));
        }
        if let Some(n) = f.chapter_number {
            sets.push("chapter_number = CAST(? AS DECIMAL(6,2))");
            args.push(Arg::Str(n.text()));
        }
        if let Some(c) = &f.cover_image_key {
            sets.push("cover_image_key = ?");
            args.push(Arg::MaybeStr(c.clone()));
        }
        sets.extend(["updated_by = ?", "updated_at = ?"]);
        args.extend([Arg::Str(user_id.to_owned()), Arg::Time(now), Arg::Str(id.to_owned())]);
        let sql = format!("UPDATE chapter SET {} WHERE id = ?", sets.join(", "));
        match execute(conn, sql, args).await {
            Err(e) if !retried && slug::is_slug_clash(&e) => retried = true,
            other => return other.map(|_| ()).map_err(WriteError::from),
        }
    }
}

/// Soft-deletes the chapter `id` and its live pages.
///
/// # Errors
/// Database errors.
pub async fn soft_delete(conn: &mut MySqlConnection, id: &str, user_id: &str, now: NaiveDateTime) -> sqlx::Result<()> {
    sqlx::query("UPDATE chapter SET deleted_at = ?, deleted_by = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(user_id)
        .bind(user_id)
        .bind(now)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "UPDATE chapter_page SET deleted_at = ?, deleted_by = ?, updated_by = ?, updated_at = ? \
         WHERE chapter_id = ? AND deleted_at IS NULL",
    )
    .bind(now)
    .bind(user_id)
    .bind(user_id)
    .bind(now)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_taken_error_is_the_unique_set_error() {
        let e = number_taken();
        assert_eq!(
            serde_json::Value::Object(e.0),
            serde_json::json!({"non_field_errors": ["The fields comic, chapter_number must make a unique set."]})
        );
    }

    #[test]
    fn other_errors_stay_database_errors() {
        assert!(matches!(WriteError::from(sqlx::Error::RowNotFound), WriteError::Db(_)));
    }
}

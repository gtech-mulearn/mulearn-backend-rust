//! Page numbers: DRF's field for one (`PositiveIntegerField`, then the
//! serializer's "starting from 1"), and the SQL that keeps
//! `uq_chapter_page_number (chapter_id, page_number)` satisfied when a
//! deleted page holds a number someone wants again (W4-MUC-7) and when
//! pages swap numbers (W4-MUC-6).

use platform::form::{Errors, NULL, integer_field};
use platform::user_fields::duplicate_key;
use serde_json::Value;
use sqlx::MySqlConnection;

/// The serializer's message for a number below 1.
pub const NOT_POSITIVE: &str = "Page number must be a positive integer starting from 1.";

/// DRF's `UniqueTogetherValidator` message for a number a live page of the
/// chapter holds. It runs before the serializer's own `validate()`, so
/// Django never reached that method's text.
pub const NUMBER_TAKEN: &str = "The fields chapter, page_number must make a unique set.";

/// The unique key on `(chapter_id, page_number)`.
const NUMBER_KEY: &str = "uq_chapter_page_number";

/// The largest number the `int unsigned` column holds.
pub const COLUMN_MAX: i64 = 4_294_967_295;

/// A sent `page_number`: DRF's `IntegerField(min_value=0, max_value=…)`
/// messages, then "starting from 1".
///
/// ```
/// use comics::pages::numbers::read;
/// use serde_json::json;
/// assert_eq!(read(&json!(3)), Ok(3));
/// assert_eq!(read(&json!("4")), Ok(4));
/// assert_eq!(read(&json!(0)).unwrap_err(), "Page number must be a positive integer starting from 1.");
/// assert_eq!(read(&json!(-1)).unwrap_err(), "Ensure this value is greater than or equal to 0.");
/// assert_eq!(read(&json!("x")).unwrap_err(), "A valid integer is required.");
/// ```
///
/// # Errors
/// The field's message.
pub fn read(value: &Value) -> Result<u32, String> {
    if value.is_null() {
        return Err(NULL.to_owned());
    }
    let n = integer_field(value, Some(0), Some(COLUMN_MAX))?;
    if n < 1 {
        return Err(NOT_POSITIVE.to_owned());
    }
    u32::try_from(n).map_err(|_| NOT_POSITIVE.to_owned())
}

/// The validator's error for a taken number, under `non_field_errors`.
pub fn number_taken() -> Errors {
    let mut e = Errors::default();
    e.add("non_field_errors", NUMBER_TAKEN);
    e
}

/// Whether `err` hit the page number key (a concurrent write).
pub fn is_number_clash(err: &sqlx::Error) -> bool {
    err.as_database_error().and_then(|d| duplicate_key(d.message())) == Some(NUMBER_KEY)
}

/// Whether a live page of `chapter_id` other than `except` holds `number`.
///
/// # Errors
/// Database errors.
pub async fn live_number(
    conn: &mut MySqlConnection,
    chapter_id: &str,
    number: u32,
    except: &str,
) -> sqlx::Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM chapter_page WHERE chapter_id = ? AND page_number = ? \
               AND deleted_at IS NULL AND id <> ?)";
    let (found,): (bool,) =
        sqlx::query_as(sql).bind(chapter_id).bind(number).bind(except).fetch_one(&mut *conn).await?;
    Ok(found)
}

/// The highest number any page of `chapter_id` holds, deleted ones too
/// (0 for none), locking the chapter's pages until the commit.
///
/// # Errors
/// Database errors.
pub async fn top(conn: &mut MySqlConnection, chapter_id: &str) -> sqlx::Result<u32> {
    let top: Option<u32> =
        sqlx::query_scalar("SELECT MAX(page_number) FROM chapter_page WHERE chapter_id = ? FOR UPDATE")
            .bind(chapter_id)
            .fetch_one(&mut *conn)
            .await?;
    Ok(top.unwrap_or(0))
}

/// Moves a deleted page of `chapter_id` holding `number` above every
/// number of the chapter (W4-MUC-7).
///
/// # Errors
/// Database errors.
pub async fn free_number(conn: &mut MySqlConnection, chapter_id: &str, number: u32) -> sqlx::Result<()> {
    let above = top(conn, chapter_id).await?.saturating_add(1);
    sqlx::query(
        "UPDATE chapter_page SET page_number = ? WHERE chapter_id = ? AND page_number = ? AND deleted_at IS NOT NULL",
    )
    .bind(above)
    .bind(chapter_id)
    .bind(number)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// How far to lift pages so that no lifted number meets a wanted one or an
/// unmoved one: above the chapter's highest number and the highest wanted.
///
/// ```
/// assert_eq!(comics::pages::numbers::lift(5, &[1, 9, 2]), 9);
/// assert_eq!(comics::pages::numbers::lift(7, &[1, 2]), 7);
/// ```
pub fn lift(top: u32, wanted: &[u32]) -> u32 {
    wanted.iter().copied().fold(top, u32::max)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn bounds() {
        assert_eq!(read(&json!(4_294_967_295_u64)), Ok(u32::MAX));
        assert_eq!(
            read(&json!(4_294_967_296_u64)).unwrap_err(),
            "Ensure this value is less than or equal to 4294967295."
        );
        assert_eq!(read(&json!(null)).unwrap_err(), "This field may not be null.");
        assert_eq!(read(&json!(true)).unwrap_err(), "A valid integer is required.");
        assert_eq!(read(&json!(1)), Ok(1));
    }

    #[test]
    fn taken_is_the_unique_set_error() {
        assert_eq!(
            Value::Object(number_taken().0),
            json!({"non_field_errors": ["The fields chapter, page_number must make a unique set."]})
        );
        assert!(!is_number_clash(&sqlx::Error::RowNotFound));
    }

    #[test]
    fn lift_is_never_below_top() {
        assert_eq!(lift(3, &[]), 3);
        assert_eq!(lift(0, &[4]), 4);
    }
}

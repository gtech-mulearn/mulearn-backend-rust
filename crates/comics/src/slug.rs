//! Slugs of genres, comics and chapters (Django `_generate_unique_slug`,
//! W4-MUC-8): `slugify(text)[:70]`, then `-1`, `-2`, … until free.
//!
//! - One read finds every taken candidate (Django ran one EXISTS per try).
//! - A text with no ASCII letters or digits (a Malayalam title) slugifies
//!   to `""`; the row's id prefix stands in, so such rows no longer share
//!   `""`, `-1`, `-2`, ….
//! - A concurrent write can still take the slug first: the caller retries
//!   once when [`is_slug_clash`] says the insert or update hit the key.

use std::collections::HashSet;

use platform::slug::slugify;
use sqlx::MySqlConnection;

/// The characters of the base Django keeps before a counter.
pub const BASE_CHARS: usize = 70;

/// Characters of the row's id used when the text has no slug.
pub const ID_PREFIX: usize = 8;

/// A table with a unique `slug` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    /// `genre`.
    Genre,
    /// `comic`.
    Comic,
    /// `chapter`.
    Chapter,
}

impl Table {
    /// The table's name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Genre => "genre",
            Self::Comic => "comic",
            Self::Chapter => "chapter",
        }
    }
}

/// The base of a slug for `text` on the row `id`: Django's first
/// [`BASE_CHARS`] characters, or the id's first [`ID_PREFIX`] when the
/// text has none.
///
/// ```
/// use comics::slug::base;
/// assert_eq!(base("Night Shift", "0b7c3f0e-1a2b"), "night-shift");
/// assert_eq!(base("മലയാളം", "0b7c3f0e-1a2b"), "0b7c3f0e");
/// assert_eq!(base(&"x".repeat(90), "id").len(), 70);
/// ```
pub fn base(text: &str, id: &str) -> String {
    let slug: String = slugify(text).chars().take(BASE_CHARS).collect();
    if slug.is_empty() { id.chars().take(ID_PREFIX).collect() } else { slug }
}

/// The first of `base`, `base-1`, `base-2`, … not in `taken`.
///
/// ```
/// use std::collections::HashSet;
/// use comics::slug::first_free;
/// let taken: HashSet<String> = ["a", "a-1", "a-3"].map(String::from).into();
/// assert_eq!(first_free("a", &taken), "a-2");
/// assert_eq!(first_free("b", &taken), "b");
/// ```
pub fn first_free<S: std::hash::BuildHasher>(base: &str, taken: &HashSet<String, S>) -> String {
    if !taken.contains(base) {
        return base.to_owned();
    }
    // `taken` is finite, so one of its length + 1 counters is free.
    (1..=taken.len() + 1).map(|n| format!("{base}-{n}")).find(|s| !taken.contains(s)).unwrap_or_default()
}

/// `text` as a `LIKE` literal: `\`, `%` and `_` escaped.
///
/// ```
/// assert_eq!(comics::slug::like_literal("a_b%c\\"), "a\\_b\\%c\\\\");
/// ```
pub fn like_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A free slug in `table` for `text` on the row `id` (the row itself, on
/// an edit, does not count as taking it). One query.
///
/// # Errors
/// Database errors.
pub async fn unique(conn: &mut MySqlConnection, table: Table, text: &str, id: &str) -> sqlx::Result<String> {
    let base = base(text, id);
    let sql = format!("SELECT slug FROM {} WHERE (slug = ? OR slug LIKE CONCAT(?, '-%')) AND id <> ?", table.name());
    let taken: Vec<(String,)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(&base)
        .bind(like_literal(&base))
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
    let taken: HashSet<String> = taken.into_iter().map(|(s,)| s.to_lowercase()).collect();
    Ok(first_free(&base, &taken))
}

/// Whether `err` is a write that hit the `slug` unique key.
pub fn is_slug_clash(err: &sqlx::Error) -> bool {
    err.as_database_error().is_some_and(|d| names_slug_key(d.message()))
}

/// Whether a MySQL error `message` is a duplicate entry for the `slug` key.
///
/// ```
/// use comics::slug::names_slug_key;
/// assert!(names_slug_key("Duplicate entry 'a' for key 'comic.slug'"));
/// assert!(!names_slug_key("Duplicate entry 'a' for key 'genre.name'"));
/// assert!(!names_slug_key("Data too long for column 'slug'"));
/// ```
pub fn names_slug_key(message: &str) -> bool {
    platform::user_fields::duplicate_key(message) == Some("slug")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_counts_characters_not_bytes() {
        assert_eq!(base(&"ab ".repeat(40), "id").chars().count(), 70);
        assert_eq!(base("", "abcdefghij"), "abcdefgh");
        assert_eq!(base("!!!", "short"), "short");
    }

    #[test]
    fn first_free_walks_the_counter() {
        let taken: HashSet<String> = ["x", "x-1", "x-2"].map(String::from).into();
        assert_eq!(first_free("x", &taken), "x-3");
        assert_eq!(first_free("x", &HashSet::new()), "x");
    }

    #[test]
    fn table_names() {
        assert_eq!(Table::Genre.name(), "genre");
        assert_eq!(Table::Comic.name(), "comic");
        assert_eq!(Table::Chapter.name(), "chapter");
    }

    #[test]
    fn like_literal_leaves_plain_text() {
        assert_eq!(like_literal("plain-text"), "plain-text");
    }
}

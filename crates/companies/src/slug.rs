//! Company slugs: Django's `slugify` of the name and the `-{counter}` loop
//! of `CompanyRegisterSerializer.create` (serializers.py:133-142).
//!
//! The slug is made once, at registration, and kept on rename (owner ruling
//! Q7, W4-COM-18), so public links never break.

use platform::slug::slugify;
use sqlx::MySqlConnection;

/// The slug of a name with no ASCII letter or digit (Django made `""`, a
/// public link with no slug; W4-COM-31).
pub const FALLBACK: &str = "company";

/// The base of a name's slug: its [`slugify`], or [`FALLBACK`].
///
/// ```
/// assert_eq!(companies::slug::base("Acme"), "acme");
/// assert_eq!(companies::slug::base("ഗൂഗിൾ"), "company");
/// ```
pub fn base(name: &str) -> String {
    let s = slugify(name);
    if s.is_empty() { FALLBACK.to_owned() } else { s }
}

/// The first free slug of `base`, `base-1`, `base-2`, … given the `taken`
/// slugs that start with `base`.
///
/// ```
/// use companies::slug::first_free;
/// assert_eq!(first_free("acme", &[]), "acme");
/// assert_eq!(first_free("acme", &["acme".into(), "acme-1".into(), "acme-3".into()]), "acme-2");
/// assert_eq!(first_free("acme", &["ACME".into()]), "acme-1");
/// ```
pub fn first_free(base: &str, taken: &[String]) -> String {
    let taken: std::collections::HashSet<String> = taken.iter().map(|t| t.to_lowercase()).collect();
    if !taken.contains(base) {
        return base.to_owned();
    }
    (1u32..=u32::MAX)
        .map(|n| format!("{base}-{n}"))
        .find(|s| !taken.contains(s))
        .unwrap_or_else(|| format!("{base}-{}", uuid::Uuid::new_v4().simple()))
}

/// `LIKE` pattern text for `base`: `\`, `%` and `_` escaped.
///
/// ```
/// assert_eq!(companies::slug::like_prefix("a_b"), "a\\_b-%");
/// ```
pub fn like_prefix(base: &str) -> String {
    let escaped = base.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("{escaped}-%")
}

/// A free slug for `name`, read in one query.
///
/// # Errors
/// A failed query.
pub async fn unique(conn: &mut MySqlConnection, name: &str) -> sqlx::Result<String> {
    unique_except(conn, name, "").await
}

/// [`unique`] for a rename of company `own_id`, whose own slug is free to
/// it (Django excluded the company itself).
///
/// # Errors
/// A failed query.
pub async fn unique_except(conn: &mut MySqlConnection, name: &str, own_id: &str) -> sqlx::Result<String> {
    let base = base(name);
    let taken: Vec<String> = sqlx::query_scalar("SELECT slug FROM company WHERE (slug = ? OR slug LIKE ?) AND id <> ?")
        .bind(&base)
        .bind(like_prefix(&base))
        .bind(own_id)
        .fetch_all(conn)
        .await?;
    Ok(first_free(&base, &taken))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn slugs_are_clean(name in ".{0,40}") {
            let s = slugify(&name);
            prop_assert!(s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'));
            prop_assert!(!s.starts_with('-') && !s.ends_with('-') && !s.contains("--"));
            prop_assert!(!base(&name).is_empty());
        }

        #[test]
        fn the_free_slug_is_never_taken(n in 0usize..6) {
            let taken: Vec<String> = std::iter::once("x".to_owned()).chain((1..n).map(|i| format!("x-{i}"))).collect();
            let free = first_free("x", &taken);
            prop_assert!(!taken.contains(&free));
        }
    }
}

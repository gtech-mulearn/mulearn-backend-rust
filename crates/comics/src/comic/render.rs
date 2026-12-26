//! Comic rows as Django's serializers give them (`ComicListItemSerializer`,
//! `ComicDetailSerializer`), with a page's genres, contributors and people
//! read in three queries whatever its size.
//!
//! - `cover_image_key` is the stored key, as Django shows it.
//! - Genres are the active ones only, in link index order.
//! - People are read with suspended accounts too, as Django's joins do.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use platform::time::drf_datetime;
use serde::Serialize;
use sqlx::MySqlConnection;

use crate::access::Comic;
use crate::users::{self, Minimal};

/// The columns of a [`Row`] from the table aliased `c`.
pub const SELECT: &str = "SELECT c.id, c.title, c.slug, c.description, c.cover_image_key, \
    CAST(c.status AS CHAR) AS status, c.like_count, c.comment_count, c.bookmark_count, c.published_at, \
    c.created_by, c.created_at, c.updated_by, c.updated_at FROM comic c";

/// A comic row.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Row {
    /// Its id.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Its slug.
    pub slug: String,
    /// Its description.
    pub description: Option<String>,
    /// Its cover's stored key.
    pub cover_image_key: Option<String>,
    /// Its stored state.
    pub status: String,
    /// Likes counted on the row.
    pub like_count: i32,
    /// Comments counted on the row.
    pub comment_count: i32,
    /// Bookmarks counted on the row.
    pub bookmark_count: i32,
    /// When it was first published.
    pub published_at: Option<NaiveDateTime>,
    /// Its creator's id.
    pub created_by: String,
    /// When it was made.
    pub created_at: NaiveDateTime,
    /// Who last changed it.
    pub updated_by: String,
    /// When it last changed.
    pub updated_at: NaiveDateTime,
}

impl Row {
    /// The parts the access checks read.
    pub fn comic(&self) -> Comic {
        Comic {
            id: self.id.clone(),
            title: self.title.clone(),
            status: self.status.clone(),
            created_by: self.created_by.clone(),
        }
    }
}

/// The live comic `id`.
///
/// # Errors
/// Database errors.
pub async fn find(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Row>> {
    let sql = format!("{SELECT} WHERE c.id = ? AND c.deleted_at IS NULL");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(&mut *conn).await
}

/// `{id, name, slug}` (Django `MinimalGenreSerializer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct GenreMini {
    /// The genre's id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its slug.
    pub slug: String,
}

/// `{id, user, contributor_type, created_at}` (Django `ContributorSerializer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Contributor {
    /// The link's id.
    pub id: String,
    /// The contributor.
    pub user: Option<Minimal>,
    /// Their part.
    pub contributor_type: String,
    /// When they were added.
    pub created_at: String,
}

/// A list row (Django `ComicListItemSerializer`).
#[derive(Debug, Serialize)]
pub struct ListItem {
    id: String,
    title: String,
    slug: String,
    cover_image_key: Option<String>,
    status: String,
    like_count: i32,
    comment_count: i32,
    bookmark_count: i32,
    published_at: Option<String>,
    created_by: Option<Minimal>,
    created_at: String,
    genres: Vec<GenreMini>,
    contributors: Vec<Contributor>,
}

/// One comic in full (Django `ComicDetailSerializer`).
#[derive(Debug, Serialize)]
pub struct Detail {
    id: String,
    title: String,
    slug: String,
    description: Option<String>,
    cover_image_key: Option<String>,
    status: String,
    like_count: i32,
    comment_count: i32,
    bookmark_count: i32,
    published_at: Option<String>,
    genres: Vec<GenreMini>,
    contributors: Vec<Contributor>,
    created_by: Option<Minimal>,
    created_at: String,
    updated_by: Option<Minimal>,
    updated_at: String,
}

impl Detail {
    /// Shows `at` as both times: a new comic answered from memory, as
    /// Django answers it (to the microsecond).
    #[must_use]
    pub fn made_at(mut self, at: NaiveDateTime) -> Self {
        self.created_at = drf_datetime(at);
        self.updated_at = drf_datetime(at);
        self
    }

    /// Shows `at` as the last change, as Django answers an edit.
    #[must_use]
    pub fn changed_at(mut self, at: NaiveDateTime) -> Self {
        self.updated_at = drf_datetime(at);
        self
    }
}

/// The genres, contributors and people of some comics.
#[derive(Debug, Default)]
pub struct Related {
    genres: HashMap<String, Vec<GenreMini>>,
    contributors: HashMap<String, Vec<Contributor>>,
    users: HashMap<String, Minimal>,
}

#[derive(sqlx::FromRow)]
struct GenreLink {
    comic_id: String,
    id: String,
    name: String,
    slug: String,
}

#[derive(sqlx::FromRow)]
struct ContributorLink {
    comic_id: String,
    id: String,
    user_id: String,
    contributor_type: String,
    created_at: NaiveDateTime,
}

/// The related rows of `rows`: three queries, none for no rows. A comic's
/// genres and contributors come in link id order (W4-MUC-20). Django's
/// prefetch had no order: MySQL read contributors through their unique key,
/// so by user id, and genres by genre.
///
/// # Errors
/// Database errors.
pub async fn related(conn: &mut MySqlConnection, rows: &[Row]) -> sqlx::Result<Related> {
    if rows.is_empty() {
        return Ok(Related::default());
    }
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let links: Vec<GenreLink> = platform::sql::fetch_in(
        &mut *conn,
        "SELECT gl.comic_id, g.id, g.name, g.slug FROM comic_genre_link gl JOIN genre g ON g.id = gl.genre_id \
         WHERE g.is_active = 1 AND gl.comic_id IN ({ids}) ORDER BY gl.comic_id, gl.id",
        &[],
        &ids,
    )
    .await?;
    let people: Vec<ContributorLink> = platform::sql::fetch_in(
        &mut *conn,
        "SELECT l.comic_id, l.id, l.user_id, CAST(l.contributor_type AS CHAR) AS contributor_type, l.created_at \
         FROM comic_contributor_link l WHERE l.comic_id IN ({ids}) ORDER BY l.comic_id, l.id",
        &[],
        &ids,
    )
    .await?;
    let mut user_ids: Vec<&str> = rows.iter().flat_map(|r| [r.created_by.as_str(), r.updated_by.as_str()]).collect();
    user_ids.extend(people.iter().map(|p| p.user_id.as_str()));
    user_ids.sort_unstable();
    user_ids.dedup();
    let users = users::minimal(conn, &user_ids).await?;
    let mut out = Related { users, ..Related::default() };
    for l in links {
        out.genres.entry(l.comic_id).or_default().push(GenreMini { id: l.id, name: l.name, slug: l.slug });
    }
    for p in people {
        let user = out.users.get(&p.user_id).cloned();
        let c = Contributor {
            id: p.id,
            user,
            contributor_type: p.contributor_type,
            created_at: drf_datetime(p.created_at),
        };
        out.contributors.entry(p.comic_id).or_default().push(c);
    }
    Ok(out)
}

impl Related {
    fn genres(&self, id: &str) -> Vec<GenreMini> {
        self.genres.get(id).cloned().unwrap_or_default()
    }

    fn contributors(&self, id: &str) -> Vec<Contributor> {
        self.contributors.get(id).cloned().unwrap_or_default()
    }

    fn user(&self, id: &str) -> Option<Minimal> {
        self.users.get(id).cloned()
    }

    /// `row` as a list row.
    pub fn list_item(&self, row: Row) -> ListItem {
        ListItem {
            genres: self.genres(&row.id),
            contributors: self.contributors(&row.id),
            created_by: self.user(&row.created_by),
            published_at: row.published_at.map(drf_datetime),
            created_at: drf_datetime(row.created_at),
            id: row.id,
            title: row.title,
            slug: row.slug,
            cover_image_key: row.cover_image_key,
            status: row.status,
            like_count: row.like_count,
            comment_count: row.comment_count,
            bookmark_count: row.bookmark_count,
        }
    }

    /// `row` in full.
    pub fn detail(&self, row: Row) -> Detail {
        Detail {
            genres: self.genres(&row.id),
            contributors: self.contributors(&row.id),
            created_by: self.user(&row.created_by),
            updated_by: self.user(&row.updated_by),
            published_at: row.published_at.map(drf_datetime),
            created_at: drf_datetime(row.created_at),
            updated_at: drf_datetime(row.updated_at),
            id: row.id,
            title: row.title,
            slug: row.slug,
            description: row.description,
            cover_image_key: row.cover_image_key,
            status: row.status,
            like_count: row.like_count,
            comment_count: row.comment_count,
            bookmark_count: row.bookmark_count,
        }
    }
}

/// The live comic `id` in full, or `None`. Four queries.
///
/// # Errors
/// Database errors.
pub async fn detail(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Detail>> {
    let Some(row) = find(conn, id).await? else { return Ok(None) };
    let related = related(conn, std::slice::from_ref(&row)).await?;
    Ok(Some(related.detail(row)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(10, 0, s).unwrap()
    }

    fn row() -> Row {
        Row {
            id: "c1".into(),
            title: "T".into(),
            slug: "t".into(),
            description: None,
            cover_image_key: Some("k".into()),
            status: "draft".into(),
            like_count: 1,
            comment_count: 2,
            bookmark_count: 3,
            published_at: None,
            created_by: "u1".into(),
            created_at: at(1),
            updated_by: "u2".into(),
            updated_at: at(2),
        }
    }

    #[test]
    fn rows_render_with_their_related_rows() {
        let mut rel = Related::default();
        let u = Minimal { id: "u1".into(), full_name: "Ann".into(), muid: "ann@mulearn".into() };
        rel.users.insert("u1".into(), u.clone());
        rel.genres.insert("c1".into(), vec![GenreMini { id: "g".into(), name: "G".into(), slug: "g".into() }]);
        let item = serde_json::to_value(rel.list_item(row())).unwrap();
        assert_eq!(item["created_by"]["muid"], "ann@mulearn");
        assert_eq!(item["genres"][0]["slug"], "g");
        assert_eq!(item["contributors"], serde_json::json!([]));
        assert_eq!(item["created_at"], "2026-12-25T10:00:01Z");
        assert!(item.get("description").is_none());
        let full = serde_json::to_value(rel.detail(row())).unwrap();
        assert_eq!(full["updated_by"], serde_json::Value::Null, "unknown person");
        assert_eq!(full["updated_at"], "2026-12-25T10:00:02Z");
        assert_eq!(full["published_at"], serde_json::Value::Null);
        let c = row().comic();
        assert_eq!(
            (c.id.as_str(), c.title.as_str(), c.status.as_str(), c.created_by.as_str()),
            ("c1", "T", "draft", "u1")
        );
    }

    #[test]
    fn answers_from_memory_show_the_write_time() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_micro_opt(11, 0, 0, 5).unwrap();
        let d = serde_json::to_value(Related::default().detail(row()).made_at(now)).unwrap();
        assert_eq!(d["created_at"], "2026-12-25T11:00:00.000005Z");
        assert_eq!(d["updated_at"], d["created_at"]);
        let e = serde_json::to_value(Related::default().detail(row()).changed_at(now)).unwrap();
        assert_eq!(e["created_at"], "2026-12-25T10:00:01Z");
        assert_eq!(e["updated_at"], "2026-12-25T11:00:00.000005Z");
    }
}

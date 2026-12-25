//! Who may see and change a comic (Django `can_edit_comic`,
//! `_is_creator_or_admin`; owner defaults H-Q5, H-Q8; W4-MUC-2, W4-MUC-9).
//!
//! - **Admins** hold `comic.manage` (a verified `Admins` role).
//! - The **creator** is `comic.created_by`; an **editor** holds an `editor`
//!   contributor link. "Edits" is creator or editor (Django
//!   `can_edit_comic`); Admins do not edit unless a route says so.
//! - Creator-only steps also admit Admins (H-Q5, W4-MUC-11).
//! - Drafts and archived items, and their chapters, pages and comments,
//!   are seen by the creator, editors and Admins (H-Q8). Everyone else sees
//!   published chapters of published comics.
//! - A deleted comic hides its chapters, pages and comments (W4-MUC-9):
//!   [`live_comic`] and [`live_chapter`] find live rows of live comics only.

use platform::Core;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::permission::{Access, Permission};
use platform::sql::{Arg, Where};
use sqlx::MySqlConnection;

use crate::status::Status;

/// The caller of a muComics route: who, and whether they are Admins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Viewer {
    id: Option<String>,
    admin: bool,
}

impl Viewer {
    /// The caller `user` (`None`: anonymous), with their `comic.manage`
    /// access looked up.
    ///
    /// # Errors
    /// Database errors.
    pub async fn of(core: &Core, user: Option<&AuthUser>) -> ApiResult<Self> {
        let Some(user) = user else { return Ok(Self::default()) };
        let admin = core.permissions.access(user, Permission::ComicManage).await? == Access::Everywhere;
        Ok(Self { id: Some(user.id().to_owned()), admin })
    }

    /// A caller given directly.
    ///
    /// ```
    /// use comics::access::Viewer;
    /// let v = Viewer::new(Some("u1"), false);
    /// assert!(v.is("u1") && !v.is("u2") && !v.is_admin());
    /// assert!(!Viewer::default().is(""), "anonymous is nobody");
    /// ```
    pub fn new(id: Option<&str>, admin: bool) -> Self {
        Self { id: id.map(str::to_owned), admin }
    }

    /// The caller's id; `None` when anonymous.
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// Whether the caller holds `comic.manage` (verified `Admins`).
    pub const fn is_admin(&self) -> bool {
        self.admin
    }

    /// Whether the caller is the user `user_id`.
    pub fn is(&self, user_id: &str) -> bool {
        self.id.as_deref() == Some(user_id)
    }

    /// Whether the caller created `comic`.
    pub fn creates(&self, comic: &Comic) -> bool {
        self.is(&comic.created_by)
    }

    /// The creator or Admins: every step Django gave the creator alone
    /// (publish, archive, unarchive, delete; H-Q5).
    ///
    /// ```
    /// use comics::access::{Comic, Viewer};
    /// let c = Comic::sample("c1", "u1", "draft");
    /// assert!(Viewer::new(Some("u1"), false).creator_or_admin(&c));
    /// assert!(Viewer::new(Some("u2"), true).creator_or_admin(&c));
    /// assert!(!Viewer::new(Some("u2"), false).creator_or_admin(&c));
    /// ```
    pub fn creator_or_admin(&self, comic: &Comic) -> bool {
        self.admin || self.creates(comic)
    }

    /// Whether the caller is `comic`'s creator or one of its editors
    /// (Django `can_edit_comic`). One query unless they created it.
    ///
    /// # Errors
    /// Database errors.
    pub async fn edits(&self, conn: &mut MySqlConnection, comic: &Comic) -> sqlx::Result<bool> {
        let Some(id) = self.id() else { return Ok(false) };
        if self.creates(comic) {
            return Ok(true);
        }
        is_editor(conn, &comic.id, id).await
    }

    /// Whether the caller sees `comic` when it is a draft or archived:
    /// its creator, an editor, or Admins (H-Q8).
    ///
    /// # Errors
    /// Database errors.
    pub async fn sees_unpublished(&self, conn: &mut MySqlConnection, comic: &Comic) -> sqlx::Result<bool> {
        Ok(self.admin || self.edits(conn, comic).await?)
    }

    /// Whether the caller sees `comic` (published, or [`Self::sees_unpublished`]).
    ///
    /// # Errors
    /// Database errors.
    pub async fn sees(&self, conn: &mut MySqlConnection, comic: &Comic) -> sqlx::Result<bool> {
        Ok(comic.status() == Status::Published || self.sees_unpublished(conn, comic).await?)
    }

    /// Whether the caller sees `chapter` of `comic`: a published chapter
    /// of a published comic, or anything to those who see unpublished
    /// items of the comic (H-Q8).
    ///
    /// # Errors
    /// Database errors.
    pub async fn sees_chapter(
        &self,
        conn: &mut MySqlConnection,
        comic: &Comic,
        chapter: &Chapter,
    ) -> sqlx::Result<bool> {
        let public = comic.status() == Status::Published && chapter.status() == Status::Published;
        Ok(public || self.sees_unpublished(conn, comic).await?)
    }

    /// Limits a list of comics (the table aliased `alias`) to those the
    /// caller sees: everything for Admins, published comics for anonymous
    /// callers, and published comics plus their own and edited ones for
    /// everyone else.
    ///
    /// ```
    /// use comics::access::Viewer;
    /// use platform::sql::Where;
    /// let mut w = Where::default();
    /// Viewer::new(None, false).see_comics(&mut w, "c");
    /// assert_eq!(w.sql(), "c.status = 'published'");
    /// let mut w = Where::default();
    /// Viewer::new(Some("u"), true).see_comics(&mut w, "c");
    /// assert_eq!(w.sql(), "TRUE");
    /// let mut w = Where::default();
    /// Viewer::new(Some("u"), false).see_comics(&mut w, "c");
    /// assert!(w.sql().contains("c.created_by = ?") && w.args().len() == 2);
    /// ```
    pub fn see_comics(&self, w: &mut Where, alias: &str) {
        if self.admin {
            return;
        }
        let Some(id) = self.id() else {
            w.and(format!("{alias}.status = 'published'"), []);
            return;
        };
        w.and(
            format!(
                "({alias}.status = 'published' OR {alias}.created_by = ? OR EXISTS (SELECT 1 FROM \
                 comic_contributor_link sl WHERE sl.comic_id = {alias}.id AND sl.user_id = ? AND \
                 sl.contributor_type = 'editor'))"
            ),
            [Arg::Str(id.to_owned()), Arg::Str(id.to_owned())],
        );
    }
}

/// The columns of a [`Comic`] from the table aliased `c`.
pub const COMIC_COLUMNS: &str = "c.id, c.title, CAST(c.status AS CHAR) AS status, c.created_by";

/// The parts of a comic every check needs.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Comic {
    /// The comic's id.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Its stored state.
    pub status: String,
    /// The id of its creator.
    pub created_by: String,
}

impl Comic {
    /// A comic given directly (for checks and examples).
    pub fn sample(id: &str, created_by: &str, status: &str) -> Self {
        Self { id: id.into(), title: format!("Comic {id}"), status: status.into(), created_by: created_by.into() }
    }

    /// Its state.
    pub fn status(&self) -> Status {
        Status::stored(&self.status)
    }
}

/// The live (not deleted) comic `id`.
///
/// # Errors
/// Database errors.
pub async fn live_comic(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Comic>> {
    let sql = format!("SELECT {COMIC_COLUMNS} FROM comic c WHERE c.id = ? AND c.deleted_at IS NULL");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(&mut *conn).await
}

/// Whether `user_id` is an editor of the comic `comic_id`.
///
/// # Errors
/// Database errors.
pub async fn is_editor(conn: &mut MySqlConnection, comic_id: &str, user_id: &str) -> sqlx::Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM comic_contributor_link WHERE comic_id = ? AND user_id = ? AND \
               contributor_type = 'editor')";
    let (found,): (bool,) = sqlx::query_as(sql).bind(comic_id).bind(user_id).fetch_one(&mut *conn).await?;
    Ok(found)
}

/// The parts of a chapter every check needs.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Chapter {
    /// The chapter's id.
    pub id: String,
    /// Its comic's id.
    pub comic_id: String,
    /// Its title.
    pub title: String,
    /// Its stored state.
    pub status: String,
}

impl Chapter {
    /// Its state.
    pub fn status(&self) -> Status {
        Status::stored(&self.status)
    }

    /// Whether it is archived (Django `check_chapter_archived`).
    pub fn is_archived(&self) -> bool {
        self.status() == Status::Archived
    }
}

/// Django's refusal of any change to an archived chapter.
pub const CHAPTER_ARCHIVED: &str = "Archived chapters cannot be edited.";

/// The live chapter `id` of a live comic, with that comic (W4-MUC-9).
/// One query.
///
/// # Errors
/// Database errors.
pub async fn live_chapter(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<(Chapter, Comic)>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        ch_id: String,
        ch_title: String,
        ch_status: String,
        id: String,
        title: String,
        status: String,
        created_by: String,
    }
    let sql = format!(
        "SELECT ch.id AS ch_id, ch.title AS ch_title, ch.status AS ch_status, {COMIC_COLUMNS} FROM chapter ch \
         JOIN comic c ON c.id = ch.comic_id WHERE ch.id = ? AND ch.deleted_at IS NULL AND c.deleted_at IS NULL"
    );
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(&mut *conn).await?;
    Ok(row.map(|r| {
        let chapter = Chapter { id: r.ch_id, comic_id: r.id.clone(), title: r.ch_title, status: r.ch_status };
        (chapter, Comic { id: r.id, title: r.title, status: r.status, created_by: r.created_by })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anonymous_is_no_one() {
        let v = Viewer::default();
        assert_eq!(v.id(), None);
        assert!(!v.is_admin());
        assert!(!v.creates(&Comic::sample("c", "", "draft")));
    }

    #[test]
    fn admins_see_and_pass_creator_steps() {
        let c = Comic::sample("c", "owner", "archived");
        let admin = Viewer::new(Some("a"), true);
        assert!(admin.creator_or_admin(&c));
        assert!(!admin.creates(&c));
        let mut w = Where::default();
        admin.see_comics(&mut w, "x");
        assert_eq!(w.terms(), [] as [String; 0]);
    }

    #[test]
    fn members_see_published_own_and_edited() {
        let mut w = Where::default();
        Viewer::new(Some("u9"), false).see_comics(&mut w, "k");
        let sql = w.sql();
        assert!(sql.starts_with("(k.status = 'published' OR k.created_by = ?"));
        assert!(sql.contains("sl.comic_id = k.id") && sql.contains("contributor_type = 'editor'"));
        assert_eq!(w.args(), &[Arg::Str("u9".into()), Arg::Str("u9".into())]);
    }

    #[test]
    fn states_read_from_rows() {
        assert_eq!(Comic::sample("c", "u", "published").status(), Status::Published);
        let ch = Chapter { id: "h".into(), comic_id: "c".into(), title: "t".into(), status: "archived".into() };
        assert!(ch.is_archived());
        let draft = Chapter { status: "draft".into(), ..ch };
        assert!(!draft.is_archived());
    }
}

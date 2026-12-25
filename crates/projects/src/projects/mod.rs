//! Projects (`api/dashboard/projects/projects_view.py`): a learner's
//! showcase with links, images, skills, a team, votes and comments.
//!
//! | Route (`dashboard/projects/…`) | Methods | Access |
//! |---|---|---|
//! | `` (the prefix) | GET, POST | login |
//! | `{id}/` | GET; PUT; DELETE | visible; owner; owner or Admins |
//! | `{id}/status/` | PATCH | owner |
//! | `{id}/members/` | GET; POST | visible; owner |
//! | `{id}/members/{member_id}/` | DELETE | owner, or the member themself |
//! | `vote/`, `vote/{vote_id}/` | POST; DELETE | published projects of others; own votes |
//! | `comment/`, `comment/{comment_id}/` | POST; PUT; DELETE | published projects; author; author, project owner or Admins |
//!
//! - A draft or archived project is visible only to its owner and its
//!   linked members; anyone else gets "project not found" or an empty list
//!   (W4-PRJ-11). `?status=` narrows the visible set.
//! - Edit is the owner's, delete the owner's or an Admin's (W4-PRJ-10).
//! - Django's eight method and path combinations that always failed are
//!   not routed, so they answer 405 (W4-PRJ-1).
//! - Each write is one transaction (W4-PRJ-3). Reads load every child kind
//!   of a page in one query (W4-PRJ-4).

mod comments;
mod files;
mod form;
mod members;
mod read;
mod render;
mod votes;
mod write;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, patch, post, put};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::permission::{Access, Permission};
use sqlx::MySqlConnection;

use crate::ProjectsState;

pub use comments::{MAX_COMMENT, NOT_OWNED};
pub use files::media_url;
pub use form::{Link, MAX_IMAGES, MAX_LINK_LABEL, STATUSES, check_images, read_links, read_skill_ids};
pub use members::{ADDED_TITLE, added_text};
pub use votes::{NOT_PUBLISHED, OWN_PROJECT, vote_refusal};

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/dashboard/projects";

/// Django's answer to an unknown or hidden project.
pub const NOT_FOUND: &str = "project not found";

/// The named permission that lets an Admin delete any project and any
/// comment. Projects have none of their own yet; this one is granted to
/// the same verified Admins.
pub const MODERATE: Permission = Permission::ProblemStatementAdmin;

/// The biggest create or edit body: a logo, the most images and room for
/// the text fields.
pub const BODY_LIMIT: usize = (1 + MAX_IMAGES) * platform::media::MAX_IMAGE + 1024 * 1024;

/// What the access rules need of a project.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Head {
    /// `projects.id`.
    pub id: String,
    /// `title`.
    pub title: String,
    /// `draft`, `published` or `archived`.
    pub status: String,
    /// `logo`: the stored file name, if any.
    pub logo: Option<String>,
    /// `created_by`: the owner.
    pub created_by: String,
}

impl Head {
    /// The caller made the project.
    pub fn owned_by(&self, user: &str) -> bool {
        self.created_by == user
    }

    /// Open for votes and comments.
    pub fn is_published(&self) -> bool {
        self.status == "published"
    }
}

/// The projects a viewer may see (W4-PRJ-11): published ones, their own,
/// and those they are a linked member of. Binds the viewer twice.
pub const VISIBLE: &str = "(p.status = 'published' OR p.created_by = ? OR EXISTS
     (SELECT 1 FROM project_members vm WHERE vm.project_id = p.id AND vm.user_id = ?))";

const HEAD: &str = "SELECT p.id, p.title, p.status, p.logo, p.created_by FROM projects p WHERE p.id = ?";

/// The project `id` if `viewer` may see it.
///
/// # Errors
/// A database error.
pub async fn visible(conn: &mut MySqlConnection, id: &str, viewer: &str) -> sqlx::Result<Option<Head>> {
    let sql = format!("{HEAD} AND {VISIBLE}");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).bind(viewer).bind(viewer).fetch_optional(conn).await
}

/// [`visible`] with the row locked, for a write that depends on it.
///
/// # Errors
/// A database error.
pub async fn lock_visible(conn: &mut MySqlConnection, id: &str, viewer: &str) -> sqlx::Result<Option<Head>> {
    let sql = format!("{HEAD} AND {VISIBLE} FOR UPDATE OF p");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).bind(viewer).bind(viewer).fetch_optional(conn).await
}

/// The project `id`, whoever may see it, with the row locked (a
/// moderator's delete).
///
/// # Errors
/// A database error.
pub async fn lock(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Head>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{HEAD} FOR UPDATE"))).bind(id).fetch_optional(conn).await
}

/// The caller may moderate every project ([`MODERATE`]).
///
/// # Errors
/// A database error.
pub async fn is_moderator(st: &ProjectsState, user: &AuthUser) -> Result<bool, ApiError> {
    Ok(matches!(st.core.permissions.access(user, MODERATE).await?, Access::Everywhere))
}

/// A path id as Django's `<uuid:...>` converter takes it (lowercase,
/// hyphenated); anything else is no route at all (404).
///
/// ```
/// use projects::projects::uuid_path;
/// assert!(uuid_path("0b7c3f0e-1a2b-4c3d-9e8f-001122334455").is_ok());
/// assert!(uuid_path("0B7C3F0E-1A2B-4C3D-9E8F-001122334455").is_err());
/// assert!(uuid_path("0b7c3f0e1a2b4c3d9e8f001122334455").is_err());
/// assert!(uuid_path("vote").is_err());
/// ```
///
/// # Errors
/// [`ApiError::NotFound`].
pub fn uuid_path(raw: &str) -> ApiResult<&str> {
    let b = raw.as_bytes();
    let shape = b.len() == 36
        && b.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) { *c == b'-' } else { c.is_ascii_digit() || (b'a'..=b'f').contains(c) }
        });
    if shape { Ok(raw) } else { Err(ApiError::NotFound) }
}

/// The project routes: only the combinations Django answers (W4-PRJ-1).
pub fn router() -> Router<ProjectsState> {
    let upload = || DefaultBodyLimit::max(BODY_LIMIT);
    Router::new()
        .route(&format!("{PREFIX}/"), get(read::list).post(write::create).layer(upload()))
        .route(&format!("{PREFIX}/vote/"), post(votes::cast))
        .route(&format!("{PREFIX}/vote/{{id}}/"), delete(votes::remove))
        .route(&format!("{PREFIX}/comment/"), post(comments::create))
        .route(&format!("{PREFIX}/comment/{{id}}/"), put(comments::edit).delete(comments::remove))
        .route(&format!("{PREFIX}/{{id}}/"), get(read::one).put(write::update).delete(write::remove).layer(upload()))
        .route(&format!("{PREFIX}/{{id}}/status/"), patch(write::status))
        .route(&format!("{PREFIX}/{{id}}/members/"), get(members::list).post(members::add))
        .route(&format!("{PREFIX}/{{id}}/members/{{member_id}}/"), delete(members::remove))
}

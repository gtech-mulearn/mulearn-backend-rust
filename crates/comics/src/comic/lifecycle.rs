//! `POST comics/{comic_id}/publish/`, `archive/` and `unarchive/`
//! (`ComicPublishView`, `ComicArchiveView`, `ComicUnarchiveView`): a login
//! is required, and the creator or Admins may take the step (H-Q5,
//! W4-MUC-11; Django allowed the creator alone).
//!
//! | Step | From | To |
//! |---|---|---|
//! | publish | draft, with a title and a description | published, `published_at` set |
//! | archive | draft or published | archived |
//! | unarchive | archived | draft (`published_at` kept) |

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use serde_json::json;

use super::not_found;
use super::render;
use crate::ComicsState;
use crate::access::Viewer;
use crate::status::Status;

/// A lifecycle step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// draft → published.
    Publish,
    /// draft or published → archived.
    Archive,
    /// archived → draft.
    Unarchive,
}

impl Step {
    /// The verb in Django's refusal ("Only the comic creator can … this comic.").
    pub const fn verb(self) -> &'static str {
        match self {
            Self::Publish => "publish",
            Self::Archive => "archive",
            Self::Unarchive => "unarchive",
        }
    }

    /// The state the step leaves the comic in.
    pub const fn target(self) -> Status {
        match self {
            Self::Publish => Status::Published,
            Self::Archive => Status::Archived,
            Self::Unarchive => Status::Draft,
        }
    }

    /// Why a comic in `status`, with `title` and `description`, cannot take
    /// the step; `None` when it can.
    ///
    /// ```
    /// use comics::comic::lifecycle::Step;
    /// use comics::status::Status;
    /// assert_eq!(Step::Publish.refusal(Status::Draft, "T", Some("D")), None);
    /// assert_eq!(
    ///     Step::Publish.refusal(Status::Draft, "T", Some("")).as_deref(),
    ///     Some("Cannot publish: missing required fields: description.")
    /// );
    /// assert_eq!(Step::Unarchive.refusal(Status::Published, "T", None).as_deref(), Some("Only archived comics can be unarchived."));
    /// assert_eq!(Step::Archive.refusal(Status::Published, "T", None), None);
    /// ```
    pub fn refusal(self, status: Status, title: &str, description: Option<&str>) -> Option<String> {
        match (self, status) {
            (Self::Publish, Status::Published) => Some("Comic is already published.".into()),
            (Self::Publish, Status::Archived) => {
                Some("Archived comics cannot be published. Unarchive it first.".into())
            }
            (Self::Publish, Status::Draft) => {
                let missing: Vec<&str> = [("title", title), ("description", description.unwrap_or_default())]
                    .into_iter()
                    .filter(|(_, v)| v.is_empty())
                    .map(|(name, _)| name)
                    .collect();
                (!missing.is_empty())
                    .then(|| format!("Cannot publish: missing required fields: {}.", missing.join(", ")))
            }
            (Self::Archive, Status::Archived) => Some("Comic is already archived.".into()),
            (Self::Unarchive, s) if s != Status::Archived => Some("Only archived comics can be unarchived.".into()),
            _ => None,
        }
    }

    /// The word of Django's success message ("Comic "…" … successfully.").
    pub const fn done(self) -> &'static str {
        match self {
            Self::Publish => "published",
            Self::Archive => "archived",
            Self::Unarchive => "unarchived",
        }
    }
}

/// Takes `step` on the comic `id` for `user`.
async fn take(st: ComicsState, user: AuthUser, id: String, step: Step) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let row = render::find(&mut conn, &id).await?.ok_or_else(not_found)?;
    let comic = row.comic();
    if !viewer.creator_or_admin(&comic) {
        return Err(ApiError::Forbidden(format!("Only the comic creator can {} this comic.", step.verb())));
    }
    if let Some(why) = step.refusal(comic.status(), &row.title, row.description.as_deref()) {
        return Err(ApiError::bad(why));
    }
    let now = platform::time::now_micros();
    let published = if step == Step::Publish { ", published_at = ?" } else { "" };
    let sql = format!("UPDATE comic SET status = ?{published}, updated_by = ?, updated_at = ? WHERE id = ?");
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(step.target().as_str());
    if step == Step::Publish {
        q = q.bind(now);
    }
    q.bind(user.id()).bind(now).bind(&row.id).execute(&mut *conn).await?;
    let message = Message::general(format!("Comic \"{}\" {} successfully.", row.title, step.done()));
    Ok(envelope::ok_with(&message, &json!({"id": row.id, "status": step.target().as_str()})))
}

/// `POST comics/{comic_id}/publish/`.
///
/// # Errors
/// 403 for anyone but the creator and Admins; 400 for a missing comic or a
/// refused step.
pub async fn publish(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    take(st, user, id, Step::Publish).await
}

/// `POST comics/{comic_id}/archive/`.
///
/// # Errors
/// As [`publish`].
pub async fn archive(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    take(st, user, id, Step::Archive).await
}

/// `POST comics/{comic_id}/unarchive/`.
///
/// # Errors
/// As [`publish`].
pub async fn unarchive(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    take(st, user, id, Step::Unarchive).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_step_names_its_verb_and_target() {
        assert_eq!((Step::Publish.verb(), Step::Publish.done()), ("publish", "published"));
        assert_eq!((Step::Archive.verb(), Step::Archive.done()), ("archive", "archived"));
        assert_eq!((Step::Unarchive.verb(), Step::Unarchive.done()), ("unarchive", "unarchived"));
        assert_eq!(Step::Unarchive.target(), Status::Draft);
    }

    #[test]
    fn publish_lists_every_missing_field() {
        let why = Step::Publish.refusal(Status::Draft, "", None).unwrap();
        assert_eq!(why, "Cannot publish: missing required fields: title, description.");
        assert!(Step::Publish.refusal(Status::Archived, "T", Some("D")).unwrap().contains("Unarchive it first"));
        assert_eq!(Step::Archive.refusal(Status::Archived, "T", None).as_deref(), Some("Comic is already archived."));
        assert_eq!(Step::Archive.refusal(Status::Draft, "T", None), None);
        assert_eq!(Step::Unarchive.refusal(Status::Archived, "T", None), None);
        assert!(Step::Unarchive.refusal(Status::Draft, "T", None).is_some());
    }
}

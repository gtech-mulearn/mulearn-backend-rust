//! `POST chapters/{id}/publish/`, `…/archive/` (`ChapterPublishView`,
//! `ChapterArchiveView`) and the new `…/unarchive/` (owner default H-Q7,
//! W4-MUC-10), for the comic's creator and Admins (H-Q5, W4-MUC-11).
//!
//! - Publish: draft → published, `published_at` set; the comic may be a
//!   draft.
//! - Archive: draft or published → archived.
//! - Unarchive: archived → draft, `published_at` kept (as the comic route).

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::time::now_micros;
use serde_json::json;

use super::CHAPTER_NOT_FOUND;
use crate::ComicsState;
use crate::access::{self, Viewer};
use crate::status::Status;

/// A change of a chapter's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Draft → published.
    Publish,
    /// Draft or published → archived.
    Archive,
    /// Archived → draft.
    Unarchive,
}

impl Step {
    /// The verb in the refusal ("Only the comic creator can <verb> this chapter.").
    pub const fn verb(self) -> &'static str {
        match self {
            Self::Publish => "publish",
            Self::Archive => "archive",
            Self::Unarchive => "unarchive",
        }
    }

    /// The state it leads to.
    pub const fn target(self) -> Status {
        match self {
            Self::Publish => Status::Published,
            Self::Archive => Status::Archived,
            Self::Unarchive => Status::Draft,
        }
    }

    /// Django's refusal of this step from `current`, if any.
    ///
    /// ```
    /// use comics::chapters::steps::Step;
    /// use comics::status::Status;
    /// assert_eq!(Step::Publish.refusal(Status::Draft), None);
    /// assert_eq!(Step::Publish.refusal(Status::Archived), Some("Archived chapters cannot be published."));
    /// assert_eq!(Step::Archive.refusal(Status::Published), None);
    /// assert_eq!(Step::Unarchive.refusal(Status::Draft), Some("Only archived chapters can be unarchived."));
    /// ```
    pub const fn refusal(self, current: Status) -> Option<&'static str> {
        match (self, current) {
            (Self::Publish, Status::Published) => Some("Chapter is already published."),
            (Self::Publish, Status::Archived) => Some("Archived chapters cannot be published."),
            (Self::Archive, Status::Archived) => Some("Chapter is already archived."),
            (Self::Unarchive, Status::Draft | Status::Published) => Some("Only archived chapters can be unarchived."),
            _ => None,
        }
    }

    /// The word in the answer ("Chapter "<t>" <done> successfully.").
    pub const fn done(self) -> &'static str {
        match self {
            Self::Publish => "published",
            Self::Archive => "archived",
            Self::Unarchive => "unarchived",
        }
    }
}

/// Takes the chapter `id` through `step`: `{id, status}`.
///
/// # Errors
/// 404 "Chapter not found."; 403 unless the caller created the comic or is
/// Admins; 400 when the chapter's state refuses the step.
pub async fn take(st: &ComicsState, user: &AuthUser, id: &str, step: Step) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, Some(user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let (chapter, comic) =
        access::live_chapter(&mut conn, id).await?.ok_or_else(|| ApiError::NotFoundText(CHAPTER_NOT_FOUND.into()))?;
    if !viewer.creator_or_admin(&comic) {
        return Err(ApiError::Forbidden(format!("Only the comic creator can {} this chapter.", step.verb())));
    }
    if let Some(text) = step.refusal(chapter.status()) {
        return Err(ApiError::bad(text));
    }
    let target = step.target().as_str();
    let now = now_micros();
    sqlx::query(
        "UPDATE chapter SET status = ?, published_at = IF(?, ?, published_at), updated_by = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(target)
    .bind(step == Step::Publish)
    .bind(now)
    .bind(user.id())
    .bind(now)
    .bind(&chapter.id)
    .execute(&mut *conn)
    .await?;
    let text = format!("Chapter \"{}\" {} successfully.", chapter.title, step.done());
    Ok(envelope::ok_with(&Message::general(text), &json!({"id": chapter.id, "status": target})))
}

/// `POST chapters/{id}/publish/`.
pub async fn publish(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    take(&st, &user, &id, Step::Publish).await
}

/// `POST chapters/{id}/archive/`.
pub async fn archive(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    take(&st, &user, &id, Step::Archive).await
}

/// `POST chapters/{id}/unarchive/`.
pub async fn unarchive(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    take(&st, &user, &id, Step::Unarchive).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_refuses_its_own_target() {
        for step in [Step::Publish, Step::Archive] {
            assert!(step.refusal(step.target()).is_some(), "{step:?}");
        }
        assert_eq!(Step::Unarchive.refusal(Status::Archived), None);
        assert_eq!(Step::Archive.refusal(Status::Draft), None);
    }

    #[test]
    fn words() {
        assert_eq!(Step::Unarchive.verb(), "unarchive");
        assert_eq!(Step::Unarchive.done(), "unarchived");
        assert_eq!(Step::Publish.done(), "published");
        assert_eq!(Step::Archive.target(), Status::Archived);
    }
}

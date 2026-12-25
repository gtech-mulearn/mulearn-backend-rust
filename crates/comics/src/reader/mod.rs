//! The reader (`api/muComics/reader/`): a login's likes, bookmarks and
//! reading progress.
//!
//! | Route (`muComics/reader/…`) | Methods |
//! |---|---|
//! | `me/` | GET |
//! | `me/bookmarks/`, `me/progress/` | GET |
//! | `comics/{id}/likes/`, `comics/{id}/bookmarks/` | POST, DELETE |
//! | `comics/{id}/interaction-status/` | GET |
//! | `comics/{id}/progress/` | GET, PUT |
//!
//! Every route needs a login (Django's `CustomizePermission` as the
//! authentication class). Likes, bookmarks and progress need a published,
//! live comic; removing one, the status and the progress read do not look
//! at the comic. The comic's `like_count` and `bookmark_count` move with
//! each write, as Django moves them (W4-MUC-12).

pub mod interact;
pub mod me;
pub mod progress;

use axum::Router;
use axum::routing::get;
use platform::envelope::{ApiError, Message};
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::{ComicsState, PREFIX};

/// Django's general message beside the serializer errors in `response`.
pub const VALIDATION_FAILED: &str = "Validation failed.";

/// Django's `comic_id` error for a comic that is missing, deleted or not
/// published.
pub const COMIC_UNAVAILABLE: &str = "Comic not found or not available.";

/// `CustomResponse(general_message="Validation failed.", response=errors)`.
pub(crate) fn validation_failed(errors: Value) -> ApiError {
    ApiError::BadRequest { message: Box::new(Message::general(VALIDATION_FAILED)), response: Box::new(errors) }
}

/// The id of the published, live comic `id` (Django
/// `ComicInteractionValidationMixin`).
pub(crate) async fn published_comic(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT id FROM comic WHERE id = ? AND status = 'published' AND deleted_at IS NULL")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
}

/// The reader routes.
pub(crate) fn routes() -> Router<ComicsState> {
    let r = format!("{PREFIX}/reader");
    Router::new()
        .route(&format!("{r}/me/"), get(me::dashboard))
        .route(&format!("{r}/me/bookmarks/"), get(me::bookmarks))
        .route(&format!("{r}/me/progress/"), get(me::progress))
        .route(&format!("{r}/comics/{{id}}/likes/"), interact::routes(interact::Kind::Like))
        .route(&format!("{r}/comics/{{id}}/bookmarks/"), interact::routes(interact::Kind::Bookmark))
        .route(&format!("{r}/comics/{{id}}/interaction-status/"), get(interact::status))
        .route(&format!("{r}/comics/{{id}}/progress/"), get(progress::read).put(progress::save))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_failed_puts_errors_in_response() {
        let ApiError::BadRequest { message, response } = validation_failed(serde_json::json!({"a": ["b"]})) else {
            panic!("not a 400");
        };
        assert_eq!(message.general, [Value::String(VALIDATION_FAILED.into())]);
        assert_eq!(*response, serde_json::json!({"a": ["b"]}));
    }
}

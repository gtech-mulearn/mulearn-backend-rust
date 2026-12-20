//! The learner feed: the list, the unread badge and the read, archive and
//! delete writes.

pub mod badge;
pub mod list;
pub mod receipts;
pub mod sync;

use platform::envelope::ApiError;

/// Django's `_notification_not_found()`: 404 with `statusCode` 404, for an
/// id that is not the caller's and not a broadcast they see, so a status
/// never tells whether someone else's id exists.
pub fn not_found() -> ApiError {
    ApiError::NotFoundText("Notification not found".to_owned())
}

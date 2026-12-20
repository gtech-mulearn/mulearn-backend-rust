//! The review queue: `GET dashboard/task/pending/` and
//! `PATCH dashboard/task/{id}/review/`.
//!
//! Reviewers are Admins (any task) and cluster leads (`"{cluster}
//! ClusterIGLead"`: IG-lead tasks of interest groups in their cluster). Both
//! come from verified, active, unrevoked role links (W2-TSK-23: Django's
//! Admin check ignored `revoked_at`).

pub mod act;
pub mod input;
pub mod queue;

use platform::envelope::{ApiError, Message};
use serde_json::{Map, Value};

/// Django's refusal for a caller who reviews nothing.
pub const NO_REVIEW: &str = "You do not have permission to review this task.";

/// `400` with a general line and `message.error_code`.
pub fn coded(text: impl Into<String>, code: &str) -> ApiError {
    ApiError::BadRequest { message: Box::new(with_code(text, code)), response: Box::new(Value::Object(Map::new())) }
}

/// A message with a general line and `error_code`.
pub fn with_code(text: impl Into<String>, code: &str) -> Message {
    let mut extra = Map::new();
    extra.insert("error_code".into(), Value::from(code));
    Message { general: vec![Value::from(text.into())], extra }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coded_errors_carry_the_code_beside_the_text() {
        let ApiError::BadRequest { message, .. } = coded("Task not found.", "TASK_NOT_FOUND") else {
            panic!("400 expected")
        };
        assert_eq!(message.general, [Value::from("Task not found.")]);
        assert_eq!(message.extra.get("error_code"), Some(&Value::from("TASK_NOT_FOUND")));
    }
}

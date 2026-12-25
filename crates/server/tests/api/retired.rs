//! Routes the owner retired: Rust does not serve them, and every method on
//! them gets the JSON 404 (`{"general": ["Not found"]}`).

use serde_json::json;

use crate::common::{TestApp, admin, token};

/// Every path the hackathon module mounted, one per URL pattern (ADR 0035).
const HACKATHON: &[&str] = &[
    "list-hackathons/",
    "list-hackathons/upcoming/",
    "list-hackathons/h1/",
    "info/h1/",
    "create-hackathon/",
    "edit-hackathon/h1/",
    "delete-hackathon/h1/",
    "publish-hackathon/h1/",
    "submit-hackathon/",
    "list-organiser-hackathons/h1/",
    "add-organiser/h1/",
    "delete-organiser/l1/",
    "list-applicants/",
    "list-applicants/h1/",
    "list-form/h1/",
    "list-organisations/",
    "list-districts/",
    "list-default-form-fields/",
];

/// The hackathon module is retired (ADR 0035): no method on any of its paths
/// is served, even to an Admin, the only role Django let in.
#[tokio::test]
async fn hackathon_routes_are_not_served() {
    let Some(t) = TestApp::start().await else { return };
    let tok = token(&admin(&t.pool).await);
    for path in HACKATHON {
        let full = format!("hackathon/{path}");
        for method in ["GET", "POST", "PUT", "DELETE"] {
            let res = t.json(method, &full, Some(&tok), &json!({})).await;
            assert_eq!(res.status, 404, "{method} {full}");
            assert_eq!(res.general(), Some("Not found"), "{method} {full}");
        }
    }
}

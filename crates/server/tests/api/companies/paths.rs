//! Part 2's literal paths win over part 1's `{company_id}/`, and the
//! method and path pairs Django always failed on answer 405 (W4-COM-1).

use axum::http::StatusCode;
use companies::company_tasks::NO_LIST;
use companies::staff::{NO_PROFILE, NOT_FOUND};
use serde_json::json;

use super::{C, Crew, anonymous, coded};
use crate::common::{TestApp, adding_accounts};
use crate::projects::assert_405;

#[tokio::test]
async fn literal_paths_reach_their_own_handlers() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "pth", 1).await;
    let tok = Some(crew.tok(0));
    for (path, code, text) in [
        ("mulearners/", 403, NO_PROFILE),
        ("home-summary/", 404, NOT_FOUND),
        ("feedback/list/", 404, NOT_FOUND),
        ("impact-report/", 404, NOT_FOUND),
        ("tasks/", 403, NO_LIST),
        ("collaborations/", 403, "Verified company profile not found."),
    ] {
        coded(&t.get(&format!("{C}/{path}"), tok).await, code, text);
    }
    for path in ["mulearners/", "tasks/", "collaborations/", "home-summary/", "feedback/list/"] {
        anonymous(&t.get(&format!("{C}/{path}"), None).await);
    }
    anonymous(&t.json("POST", &format!("{C}/feedback/"), None, &json!({})).await);
    let res = t.json("POST", &format!("{C}/feedback/"), tok, &json!({})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert_405(
        &t,
        tok,
        &[
            ("GET", format!("{C}/feedback/")),
            ("DELETE", format!("{C}/mulearners/shortlist/")),
            ("GET", format!("{C}/mulearners/shortlist/{}/", crew.id(0))),
            ("POST", format!("{C}/mulearners/shortlist/{}/", crew.id(0))),
        ],
    )
    .await;
    crew.drop(&t.pool).await;
}

//! Part 2's gates: the token on every route but the public opportunity
//! list, the Mentor role where Django asked for it, and the method and
//! path pairs Django always failed on (405, W4-MEN-1).

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use serde_json::json;

use super::{M, Team};
use crate::common::{TestApp, adding_accounts, admin, token};
use crate::projects::{assert_405, assert_failure};

const X: &str = "00000000-0000-0000-0000-000000000000";

/// The part 2 routes behind the Mentor role (or the Admin's), with a method each answers.
fn mentor_routes() -> Vec<(&'static str, String)> {
    [
        ("POST", "session/create/".to_owned()),
        ("GET", "session/list/".to_owned()),
        ("GET", format!("session/list/{X}/")),
        ("PATCH", format!("session/update/{X}/")),
        ("DELETE", format!("session/update/{X}/")),
        ("POST", format!("session/complete/{X}/")),
        ("GET", "session/admin/list/".to_owned()),
        ("PATCH", format!("session/admin/verify/{X}/")),
        ("POST", format!("session/participant/add/{X}/")),
        ("GET", format!("session/participant/list/{X}/")),
        ("PATCH", format!("session/participant/update/{X}/")),
        ("GET", "availability/".to_owned()),
        ("POST", "availability/".to_owned()),
        ("GET", format!("availability/{X}/")),
        ("PATCH", format!("availability/{X}/")),
        ("DELETE", format!("availability/{X}/")),
        ("GET", "session/student-requests/".to_owned()),
        ("PATCH", format!("session/student-requests/{X}/verify/")),
        ("GET", "tasks/ig-dropdown/".to_owned()),
        ("GET", "tasks/".to_owned()),
        ("POST", "tasks/".to_owned()),
        ("GET", format!("tasks/{X}/")),
        ("PUT", format!("tasks/{X}/")),
        ("DELETE", format!("tasks/{X}/")),
        ("GET", "opportunities/".to_owned()),
        ("POST", "opportunities/".to_owned()),
        ("GET", format!("opportunities/{X}/")),
        ("PATCH", format!("opportunities/{X}/")),
        ("DELETE", format!("opportunities/{X}/")),
        ("POST", format!("opportunities/{X}/publish/")),
        ("POST", format!("opportunities/{X}/close/")),
    ]
    .into_iter()
    .map(|(m, p)| (m, format!("{M}/{p}")))
    .collect()
}

/// The part 2 routes any signed-in user may call.
fn open_routes() -> Vec<(&'static str, String)> {
    [
        ("GET", "session/available/".to_owned()),
        ("POST", format!("session/participation/join/{X}/")),
        ("GET", "session/participant/history/".to_owned()),
        ("PATCH", format!("session/participant/feedback/{X}/")),
        ("POST", "session/student/request/".to_owned()),
        ("GET", "session/student/my-requests/".to_owned()),
    ]
    .into_iter()
    .map(|(m, p)| (m, format!("{M}/{p}")))
    .collect()
}

#[tokio::test]
async fn every_route_but_the_public_list_needs_a_token() {
    let Some(t) = TestApp::start().await else { return };
    for (method, path) in mentor_routes().into_iter().chain(open_routes()) {
        let res = t.json(method, &path, None, &json!({})).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{method} {path}");
        assert_eq!(res.json["statusCode"], 1000, "{method} {path}");
    }
    let res = t.get(&format!("{M}/opportunities/public/"), None).await;
    assert!(res.ok()["pagination"]["count"].is_number());
}

#[tokio::test]
async fn a_learner_meets_the_role_gate_and_the_open_routes() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "gat", 1).await;
    let tok = Some(team.tok(0));
    for (method, path) in mentor_routes() {
        let res = t.json(method, &path, tok, &json!({})).await;
        assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    }
    for path in ["session/available/", "session/participant/history/", "session/student/my-requests/"] {
        assert_eq!(t.get(&format!("{M}/{path}"), tok).await.ok()["pagination"]["count"], 0, "{path}");
    }
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn unrouted_methods_answer_405() {
    let Some(t) = TestApp::start().await else { return };
    let tok = token(&admin(&t.pool).await);
    let pairs: Vec<(&str, String)> = [
        // Django's slot view needs an id for these, and a POST has none.
        ("PATCH", "availability/".to_owned()),
        ("DELETE", "availability/".to_owned()),
        ("POST", format!("availability/{X}/")),
        ("GET", "session/create/".to_owned()),
        ("POST", "session/list/".to_owned()),
        ("GET", format!("session/update/{X}/")),
        ("GET", format!("session/complete/{X}/")),
        ("POST", "session/available/".to_owned()),
        ("GET", format!("session/participation/join/{X}/")),
        ("GET", format!("session/participant/update/{X}/")),
        ("GET", "session/student/request/".to_owned()),
        ("PATCH", "tasks/".to_owned()),
        ("PATCH", format!("tasks/{X}/")),
        ("PUT", format!("opportunities/{X}/")),
        ("GET", format!("opportunities/{X}/publish/")),
        ("POST", "opportunities/public/".to_owned()),
    ]
    .into_iter()
    .map(|(m, p)| (m, format!("{M}/{p}")))
    .collect();
    assert_405(&t, Some(&tok), &pairs).await;
}

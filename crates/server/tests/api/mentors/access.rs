//! Who gets in: the token on every route, then each route's role (D-Q1:
//! the Mentor role only grants `mentor.workspace`; `activity/` also takes a
//! Campus Lead or Lead Enabler), and the methods no route answers (#16 and
//! #17 stay unregistered).

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use serde_json::json;

use super::{CM, M, Team, mentor, role};
use crate::common::{TestApp, adding_accounts};
use crate::projects::{assert_405, assert_failure};

/// Every route with a method it answers.
fn routes() -> Vec<(&'static str, String)> {
    let x = "00000000-0000-0000-0000-000000000000";
    let mut all: Vec<(&str, String)> = [
        ("POST", "register/"),
        ("GET", "register/"),
        ("PATCH", "register/"),
        ("GET", "status/"),
        ("POST", "change-company/"),
        ("GET", "list/"),
        ("GET", "roster/"),
        ("GET", "change-requests/"),
        ("POST", "admin/assign/"),
        ("GET", "admin/deactivated/"),
        ("GET", "profile/"),
        ("PATCH", "profile/"),
        ("GET", "profile/completion/"),
        ("GET", "activity/"),
        ("GET", "analytics/personal/"),
        ("GET", "overview/"),
        ("GET", "persona/current/"),
        ("GET", "persona/status/"),
        ("POST", "persona/switch/"),
    ]
    .into_iter()
    .map(|(m, p)| (m, format!("{M}/{p}")))
    .collect();
    for (m, p) in [
        ("GET", format!("{x}/preferred-igs/")),
        ("PATCH", format!("{x}/preferred-igs/")),
        ("GET", format!("detail/{x}/")),
        ("PATCH", format!("verify/{x}/")),
        ("GET", format!("{x}/grants/")),
        ("DELETE", format!("{x}/grants/{x}/")),
        ("DELETE", "admin/assign/nobody@mulearn/".to_owned()),
        ("POST", format!("admin/deactivate/{x}/")),
        ("POST", format!("admin/reactivate/{x}/")),
        ("GET", format!("public/profile/{x}/")),
        ("GET", format!("public/availability/{x}/")),
    ] {
        all.push((m, format!("{M}/{p}")));
    }
    for (m, p) in [("POST", "nominate/"), ("POST", "apply/"), ("GET", "list/")] {
        all.push((m, format!("{CM}/{p}")));
    }
    all
}

#[tokio::test]
async fn anonymous_callers_are_asked_for_a_token() {
    let Some(t) = TestApp::start().await else { return };
    for (method, path) in routes() {
        let res = t.json(method, &path, None, &json!({})).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{method} {path}");
        assert_eq!(
            res.json,
            json!({"hasError": true, "message": {"general": ["Invalid token header"]}, "statusCode": 1000}),
            "{method} {path}"
        );
    }
}

#[tokio::test]
async fn a_stranger_meets_each_routes_own_refusal() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "acs", 1).await;
    let tok = Some(team.tok(0));
    let x = "00000000-0000-0000-0000-000000000000";
    let role_gated = [
        ("POST", format!("{M}/change-company/")),
        ("GET", format!("{M}/list/")),
        ("GET", format!("{M}/roster/")),
        ("GET", format!("{M}/change-requests/")),
        ("GET", format!("{M}/detail/{x}/")),
        ("POST", format!("{M}/admin/assign/")),
        ("DELETE", format!("{M}/admin/assign/nobody@mulearn/")),
        ("GET", format!("{M}/admin/deactivated/")),
        ("POST", format!("{M}/admin/deactivate/{x}/")),
        ("POST", format!("{M}/admin/reactivate/{x}/")),
        ("GET", format!("{M}/{x}/preferred-igs/")),
        ("PATCH", format!("{M}/{x}/preferred-igs/")),
        ("GET", format!("{M}/profile/")),
        ("PATCH", format!("{M}/profile/")),
        ("GET", format!("{M}/profile/completion/")),
        ("GET", format!("{M}/activity/")),
        ("GET", format!("{M}/analytics/personal/")),
        ("GET", format!("{M}/persona/status/")),
        ("POST", format!("{M}/persona/switch/")),
    ];
    for (method, path) in &role_gated {
        let res = t.json(method, path, tok, &json!({})).await;
        assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    }
    // Deciders and grant readers: the refusal comes before the lookup (W4-MEN-31).
    let res = t.json("PATCH", &format!("{M}/verify/{x}/"), tok, &json!({"status": "APPROVED"})).await;
    crate::companies::coded(&res, 403, "You are not authorized to verify this mentor application.");
    let res = t.get(&format!("{M}/{x}/grants/"), tok).await;
    crate::companies::coded(&res, 403, "You are not authorized to view this mentor's grants.");
    let res = t.json("DELETE", &format!("{M}/{x}/grants/{x}/"), tok, &json!({})).await;
    crate::companies::coded(&res, 403, "You are not authorized to revoke this mentor's grants.");
    let res = t.get(&format!("{M}/overview/"), tok).await;
    crate::companies::coded(&res, 403, "No active mentor scopes found for this user.");
    let res = t.get(&format!("{M}/status/"), tok).await;
    crate::companies::coded(&res, 404, "No mentor requests found for your account.");
    let res = t.get(&format!("{M}/register/"), tok).await;
    crate::companies::coded(&res, 404, "No mentor application found for your account.");
    let res = t.json("POST", &format!("{CM}/nominate/"), tok, &json!({"muid": "x"})).await;
    crate::companies::coded(&res, 403, "You must be the company owner or an accepted co-admin to nominate mentors.");
    let res = t.get(&format!("{CM}/list/"), tok).await;
    crate::companies::coded(
        &res,
        403,
        "You must be the company owner or an accepted co-admin to view mentor applications.",
    );
    let res = t.get(&format!("{M}/persona/current/"), tok).await;
    assert_eq!(
        res.ok(),
        &json!({"active_persona": "learner", "active_scope_type": null, "active_scope_id": null,
                "available_scopes": []})
    );
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn the_mentor_role_opens_the_workspace_and_leads_see_the_activity_feed() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "acm", 4).await;
    let (ig, _) = super::ig(&t.pool, 0).await;
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    role(&t.pool, team.user(1), platform::permission::role::CAMPUS_LEAD).await;
    role(&t.pool, team.user(2), "Lead Enabler").await;
    for i in 0..3 {
        let res = t.get(&format!("{M}/activity/"), Some(team.tok(i))).await;
        assert_eq!(res.ok()["pagination"]["count"], 0, "{i}: {}", res.json);
    }
    for path in ["profile/completion/", "analytics/personal/", "persona/status/"] {
        t.get(&format!("{M}/{path}"), Some(team.tok(0))).await.ok();
        let res = t.get(&format!("{M}/{path}"), Some(team.tok(1))).await;
        assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    }
    // The Mentor role is no data role (D-Q1): no admin route opens.
    let res = t.get(&format!("{M}/list/"), Some(team.tok(0))).await;
    assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    let res = t.get(&format!("{M}/activity/"), Some(team.tok(3))).await;
    assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn unrouted_methods_answer_405() {
    let Some(t) = TestApp::start().await else { return };
    let tok = crate::common::token(&crate::common::admin(&t.pool).await);
    let x = "00000000-0000-0000-0000-000000000000";
    assert_405(
        &t,
        Some(&tok),
        &[
            // #16 and #17 stay unregistered.
            ("DELETE", format!("{M}/admin/assign/")),
            ("POST", format!("{M}/admin/assign/someone@mulearn/")),
            ("DELETE", format!("{M}/register/")),
            ("POST", format!("{M}/status/")),
            ("GET", format!("{M}/verify/{x}/")),
            ("POST", format!("{M}/{x}/grants/")),
            ("GET", format!("{M}/admin/deactivate/{x}/")),
            ("POST", format!("{M}/persona/current/")),
            ("GET", format!("{M}/persona/switch/")),
            ("POST", format!("{M}/overview/")),
            ("GET", format!("{CM}/nominate/")),
            ("GET", format!("{CM}/apply/")),
            ("POST", format!("{CM}/list/")),
        ],
    )
    .await;
}

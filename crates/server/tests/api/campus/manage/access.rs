//! Who reaches the campus role writes (`dashboard/campus/*`): the methods Django could not answer are not
//! routed (W3-CMP-1); staff read the execom pages, the Campus Lead and Lead Enabler write, and only the
//! Campus Lead runs the lead transfers (B-Q2); a caller without a college gets each view's own text.

use axum::http::StatusCode;
use campus::college::NO_ORG;
use campus::manage::HAS_NO_ORG;
use platform::permission::role;
use serde_json::json;

use super::at;
use crate::campus::World;
use crate::common::{TestApp, token};

const NO_ROLE: &str = "You do not have the required role to access this page.";

/// Every write route with a body that passes its field checks.
fn writes(muid: &str) -> Vec<(&'static str, String, serde_json::Value)> {
    vec![
        ("PATCH", at("change-student-type/x/"), json!({"is_alumni": true})),
        ("POST", at("transfer-ig-role/"), json!({"new_ig_muid": muid, "ig_code": "X"})),
        ("POST", at("execom/"), json!({"muid": muid, "role_title": "W3ZD Treasurer"})),
        ("DELETE", at("execom/x/"), json!({})),
        ("POST", at("execom/roles/"), json!({"role_title": "W3ZD Treasurer"})),
        ("POST", at("assign-mentor/"), json!({"muid": muid})),
    ]
}

#[tokio::test]
async fn methods_django_could_not_answer_are_405() {
    let Some(t) = TestApp::start().await else { return };
    let cases = [
        ("DELETE", "execom/"),
        ("GET", "execom/x/"),
        ("POST", "execom/x/"),
        ("PATCH", "execom/x/"),
        ("GET", "transfer-lead-role/"),
        ("GET", "transfer-enabler-role/"),
        ("DELETE", "transfer-ig-role/"),
        ("GET", "assign-mentor/"),
        ("GET", "change-student-type/x/"),
        ("POST", "change-student-type/x/"),
        ("DELETE", "execom/roles/"),
        ("POST", "execom/search/"),
        ("PUT", "execom/"),
    ];
    for (method, path) in cases {
        let res = t.json(method, &at(path), None, &json!({})).await;
        assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}: {}", res.json);
        assert_eq!(res.general(), Some(format!("Method \"{method}\" not allowed.").as_str()), "{method} {path}");
    }
}

#[tokio::test]
async fn staff_read_and_only_campus_leads_and_lead_enablers_write() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mac").await;
    let college = w.lone_college("c", "W3MAC").await;
    let (_, enabler) = w.office("Enabler", &college, role::ENABLER).await;
    let student = w.member("Student", &college).await;
    let (_, lead_enabler) = w.office("Lead Enabler", &college, role::LEAD_ENABLER).await;
    for path in ["execom/", "execom/roles/", "execom/search/?q=w3"] {
        t.get(&at(path), Some(&enabler)).await.ok();
        let res = t.get(&at(path), Some(&token(&student))).await;
        assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(NO_ROLE)), "{path}");
        assert_eq!(res.json["statusCode"], 403);
    }
    for (method, path, body) in writes(&student.muid) {
        let res = t.json(method, &path, Some(&enabler), &body).await;
        assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(NO_ROLE)), "{method} {path}");
    }
    let res = t.get(&at("transfer-ig-role/"), Some(&enabler)).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(t.get(&at("transfer-ig-role/"), Some(&lead_enabler)).await.ok(), &json!({"ig_list": []}));
    for (path, field) in [("transfer-lead-role/", "new_lead_muid"), ("transfer-enabler-role/", "new_enabler_muid")] {
        for body in [json!({ field: student.muid }), json!({})] {
            let res = t.json("POST", &at(path), Some(&lead_enabler), &body).await;
            assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(NO_ROLE)), "B-Q2: {path} {body}");
        }
    }
    w.done().await;
}

#[tokio::test]
async fn a_caller_without_a_verified_college_gets_each_views_text() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "man").await;
    let college = w.lone_college("c", "W3MAN").await;
    let lead = w.person("Lead").await;
    w.link(&lead, &college, false, w.ago(1)).await;
    w.role(&lead, role::CAMPUS_LEAD, super::Link::Held, w.ago(1)).await;
    let tok = token(&lead);
    let student = w.member("Student", &college).await;
    let res = t.json("POST", &at("transfer-lead-role/"), Some(&tok), &json!({"new_lead_muid": student.muid})).await;
    res.assert_bad(NO_ORG);
    t.json("PATCH", &at(&format!("change-student-type/{}/", student.id)), Some(&tok), &json!({"is_alumni": true}))
        .await
        .assert_bad(NO_ORG);
    t.json("POST", &at("assign-mentor/"), Some(&tok), &json!({"muid": student.muid})).await.assert_bad(NO_ORG);
    t.get(&at("transfer-ig-role/"), Some(&tok)).await.assert_bad(NO_ORG);
    for path in ["execom/", "execom/roles/", "execom/search/?q=x"] {
        t.get(&at(path), Some(&tok)).await.assert_bad(HAS_NO_ORG);
    }
    let body = json!({"muid": student.muid, "role_title": "W3ZD Treasurer"});
    t.json("POST", &at("execom/"), Some(&tok), &body).await.assert_bad(HAS_NO_ORG);
    t.json("DELETE", &at("execom/x/"), Some(&tok), &json!({})).await.assert_bad(HAS_NO_ORG);
    w.done().await;
}

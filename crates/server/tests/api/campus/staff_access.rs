//! Who reads the campus pages (`dashboard/campus/*`): the token; the caller's verified college for the home
//! pages and own charts; campus staff (a held Campus Lead, Lead Enabler or Enabler role, or an approved,
//! active campus mentor grant for their college: B-Q9, W3-CMP-17) for the staff pages; any College for the
//! `<org_id>` routes; `student-list/` retired (W3-CMP-2); and the methods no route answers.

use axum::http::StatusCode;
use campus::college::{NO_CAMPUS, NO_COLLEGE, NO_ORG};
use platform::permission::role;
use serde_json::json;

use super::college_world::Grant;
use super::{Link, World};
use crate::common::{TestApp, token};

const NO_ROLE: &str = "You do not have the required role to access this page.";

/// The routes of the caller's college for any member.
const OWN: [&str; 4] = ["home-summary/", "member-funnel/", "circle-health/", "recent-activity/"];

/// The staff routes, the student's μID in the activity route.
fn staff(muid: &str) -> Vec<String> {
    ["campus-details/", "student-details/", "student-details/csv/"]
        .map(|p| format!("dashboard/campus/{p}"))
        .into_iter()
        .chain([format!("dashboard/campus/students/{muid}/activity/")])
        .collect()
}

/// The routes that take a college id.
fn of_org(org: &str) -> Vec<(String, &'static str)> {
    [
        (format!("student-level/{org}/"), NO_COLLEGE),
        (format!("weekly-karma/{org}/"), NO_COLLEGE),
        (format!("{org}/"), NO_COLLEGE),
        (format!("{org}/leaderboard/"), NO_CAMPUS),
        (format!("{org}/karma-by-cluster/"), NO_CAMPUS),
    ]
    .map(|(p, text)| (format!("dashboard/campus/{p}"), text))
    .into()
}

/// Every route that answers GET.
fn every(org: &str, muid: &str) -> Vec<String> {
    let mut all: Vec<String> = OWN.map(|p| format!("dashboard/campus/{p}")).into();
    all.extend(["campus-list/", "student-level/", "weekly-karma/"].map(|p| format!("dashboard/campus/{p}")));
    all.extend(staff(muid));
    all.extend(of_org(org).into_iter().map(|(p, _)| p));
    all
}

#[tokio::test]
async fn anonymous_callers_are_asked_for_a_token() {
    let Some(t) = TestApp::start().await else { return };
    for path in every("x", "x") {
        let res = t.get(&path, None).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(res.json["statusCode"], 1000, "{path}");
    }
}

#[tokio::test]
async fn only_get_is_served_and_student_list_is_retired() {
    let Some(t) = TestApp::start().await else { return };
    let mut paths = every("x", "x");
    paths.push("dashboard/campus/student-list/".into());
    for path in &paths {
        for method in ["POST", "PUT", "PATCH", "DELETE"] {
            let res = t.json(method, path, None, &json!({})).await;
            assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
            assert_eq!(res.general(), Some(format!("Method \"{method}\" not allowed.").as_str()), "{method} {path}");
        }
    }
    let res = t.get("dashboard/campus/student-list/", None).await;
    assert_eq!((res.status, res.general()), (StatusCode::METHOD_NOT_ALLOWED, Some("Method \"GET\" not allowed.")));
}

#[tokio::test]
async fn staff_pages_need_a_held_campus_role_or_a_campus_mentor_grant() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "sac").await;
    let zone = w.zone("z", "W3ZD Staff Zone").await;
    let district = w.district("d", "W3ZD Staff District", &zone).await;
    let college = w.college("c", "W3ZDSAC", &district).await;
    let other = w.college("o", "W3ZDSAO", &district).await;
    let student = w.member("W3ZD Student", &college).await;
    let mut admitted = Vec::new();
    for title in [role::CAMPUS_LEAD, role::LEAD_ENABLER, role::ENABLER] {
        let f = w.member("W3ZD Staff", &college).await;
        w.role(&f, title, Link::Held, w.ago(5)).await;
        admitted.push(token(&f));
    }
    let mentor = w.member("W3ZD Mentor", &college).await;
    w.mentor(&mentor, &college, Grant { approved: true, active: true }).await;
    admitted.push(token(&mentor));
    let mut refused = Vec::new();
    refused.push(token(&w.member("W3ZD Plain", &college).await));
    for state in [Link::Pending, Link::Inactive, Link::Revoked] {
        let f = w.member("W3ZD Not Held", &college).await;
        w.role(&f, role::CAMPUS_LEAD, state, w.ago(5)).await;
        refused.push(token(&f));
    }
    for (grant, college_of_grant) in [
        (Grant { approved: true, active: true }, &other),
        (Grant { approved: false, active: true }, &college),
        (Grant { approved: true, active: false }, &college),
    ] {
        let f = w.member("W3ZD Not A Mentor Here", &college).await;
        w.mentor(&f, college_of_grant, grant).await;
        refused.push(token(&f));
    }
    let unlinked = w.person("W3ZD Lead Elsewhere").await;
    w.link(&unlinked, &college, false, w.ago(1)).await;
    w.role(&unlinked, role::CAMPUS_LEAD, Link::Held, w.ago(5)).await;
    for path in staff(&student.muid) {
        for tok in &refused {
            let res = t.get(&path, Some(tok)).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}: {}", res.json);
            assert_eq!((res.general(), &res.json["statusCode"]), (Some(NO_ROLE), &json!(403)), "{path}");
        }
        for tok in &admitted {
            assert_eq!(t.get(&path, Some(tok)).await.status, StatusCode::OK, "{path}");
        }
        t.get(&path, Some(&token(&unlinked))).await.assert_bad(NO_ORG);
    }
    w.tidy().await;
    w.finish().await;
}

#[tokio::test]
async fn home_pages_and_own_charts_need_a_verified_college() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "hac").await;
    let zone = w.zone("z", "W3ZD Home Access").await;
    let district = w.district("d", "W3ZD Home Access District", &zone).await;
    let college = w.college("c", "W3ZDHAC", &district).await;
    let club = w.org("k", "W3ZD Home Club", "W3ZDHAK", "Community", Some(&district)).await;
    let none = w.person("W3ZD Nowhere").await;
    let pending = w.person("W3ZD Pending").await;
    w.link(&pending, &college, false, w.ago(1)).await;
    let clubber = w.member("W3ZD Clubber", &club).await;
    let member = w.member("W3ZD Member", &college).await;
    let not_linked = json!({
        "hasError": true,
        "statusCode": 404,
        "message": {"general": ["User is not linked to a campus"], "error_code": "CAMPUS_NOT_FOUND"},
        "response": {},
    });
    for f in [&none, &pending, &clubber] {
        let tok = token(f);
        for path in OWN.map(|p| format!("dashboard/campus/{p}")) {
            let res = t.get(&path, Some(&tok)).await;
            assert_eq!((res.status, &res.json), (StatusCode::NOT_FOUND, &not_linked), "{path}");
        }
        for path in ["student-level/", "weekly-karma/"] {
            t.get(&format!("dashboard/campus/{path}"), Some(&tok)).await.assert_bad(NO_ORG);
        }
    }
    let tok = token(&member);
    for path in OWN.into_iter().chain(["student-level/", "weekly-karma/", "campus-list/"]) {
        t.get(&format!("dashboard/campus/{path}"), Some(&tok)).await.ok();
    }
    w.finish().await;
}

#[tokio::test]
async fn college_routes_take_only_colleges() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "oac").await;
    let zone = w.zone("z", "W3ZD Org Access").await;
    let district = w.district("d", "W3ZD Org Access District", &zone).await;
    let college = w.college("c", "W3ZDOAC", &district).await;
    let club = w.org("k", "W3ZD Org Club", "W3ZDOAK", "Community", Some(&district)).await;
    let outsider = w.person("W3ZD Outsider").await;
    let tok = token(&outsider);
    for org in [club.as_str(), "w3zd-oac-missing"] {
        for (path, text) in of_org(org) {
            t.get(&path, Some(&tok)).await.assert_bad(text);
        }
    }
    for (path, _) in of_org(&college) {
        t.get(&path, Some(&tok)).await.ok();
    }
    w.finish().await;
}

//! The enabler workspace (`dashboard/enabler/*`): who gets in and the methods no route answers, and the
//! [`Desk`] the other enabler suites build on (a [`World`] with one Enabler and their campuses).

use axum::http::StatusCode;
use chrono::NaiveDateTime;
use platform::permission::role;
use serde_json::json;

use super::{Link, World};
use crate::common::{Fixture, TestApp, token};

pub const NO_ROLE: &str = "You do not have the required role to access this page.";

/// `dashboard/enabler/<path>`.
pub fn path(path: &str) -> String {
    format!("dashboard/enabler/{path}")
}

/// The notes route of `campus`.
pub fn notes(campus: &str) -> String {
    path(&format!("campuses/{campus}/notes/"))
}

/// Every method route, with `campus` in the campus paths.
pub fn every_route(campus: &str) -> Vec<(&'static str, String)> {
    let mut routes: Vec<(&str, String)> = ["home-summary/", "reports/", "campuses/"]
        .into_iter()
        .map(|p| ("GET", path(p)))
        .chain([("GET", path(&format!("campuses/{campus}/review/")))])
        .collect();
    routes.extend(["GET", "POST", "PATCH", "DELETE"].map(|m| (m, notes(campus))));
    routes
}

/// One Enabler and the organisations around them:
/// - `zoned`: a College in a district of a zone, verified link;
/// - `bare`: a College without a district, verified link (its title sorts before `zoned`'s, its id after);
/// - `pending`: a College the Enabler has an unverified link to;
/// - `far`: a College the Enabler has no link to;
/// - `club`: a Community the Enabler has a verified link to.
pub struct Desk {
    pub w: World,
    pub zoned: String,
    pub bare: String,
    pub pending: String,
    pub far: String,
    pub club: String,
    pub me: Fixture,
    pub tok: String,
}

impl Desk {
    /// A fresh desk; `tag` (three letters) names its ids and codes.
    pub async fn new(t: &TestApp, tag: &'static str) -> Self {
        let mut w = World::new(&t.pool, tag).await;
        let zone = w.zone("z", &format!("W3ZD {tag} Zone")).await;
        let district = w.district("d", &format!("W3ZD {tag} District"), &zone).await;
        let zoned = w.college("c1", &format!("W3E{tag}1"), &district).await;
        let bare = w.org("c2", &format!("W3ZD Bare {tag}"), &format!("W3E{tag}2"), "College", None).await;
        let pending = w.college("c3", &format!("W3E{tag}3"), &district).await;
        let far = w.college("c4", &format!("W3E{tag}4"), &district).await;
        let club = w.org("k", &format!("W3ZD W3E{tag}K"), &format!("W3E{tag}K"), "Community", Some(&district)).await;
        let (me, tok) = enabler(&mut w, &format!("W3ZD {tag} Enabler"), role::ENABLER).await;
        for (org, verified) in [(&zoned, true), (&bare, true), (&pending, false), (&club, true)] {
            w.link(&me, org, verified, w.ago(20)).await;
        }
        Self { w, zoned, bare, pending, far, club, me, tok }
    }
}

/// A person holding `title` (Enabler or Lead Enabler), and their token.
pub async fn enabler(w: &mut World, name: &str, title: &str) -> (Fixture, String) {
    let f = w.person(name).await;
    w.role(&f, title, Link::Held, w.ago(5)).await;
    let tok = token(&f);
    (f, tok)
}

/// A note of `author` on `campus` written at `at`; its id.
pub async fn note(w: &World, author: &Fixture, campus: &str, text: &str, status: &str, at: NaiveDateTime) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO enabler_campus_note (id, enabler_id, campus_id, note, status, priority, created_by, updated_by,
                                          created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, 'medium', ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&author.id)
    .bind(campus)
    .bind(text)
    .bind(status)
    .bind(&author.id)
    .bind(&author.id)
    .bind(at)
    .bind(at)
    .execute(&w.pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn anonymous_callers_are_asked_for_a_token() {
    let Some(t) = TestApp::start().await else { return };
    for (method, path) in every_route("x") {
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
async fn only_a_held_enabler_or_lead_enabler_role_gets_in() {
    let Some(t) = TestApp::start().await else { return };
    let mut d = Desk::new(&t, "acc").await;
    let (lead, lead_tok) = enabler(&mut d.w, "W3ZD Lead Enabler", role::LEAD_ENABLER).await;
    d.w.link(&lead, &d.zoned, true, d.w.ago(3)).await;
    let mut refused = Vec::new();
    for title in [role::CAMPUS_LEAD, role::ZONAL_CAMPUS_LEAD] {
        let f = d.w.member("W3ZD Other Staff", &d.zoned).await;
        d.w.role(&f, title, Link::Held, d.w.ago(5)).await;
        refused.push(token(&f));
    }
    for state in [Link::Pending, Link::Inactive, Link::Revoked] {
        let f = d.w.member("W3ZD Not Held", &d.zoned).await;
        for title in [role::ENABLER, role::LEAD_ENABLER] {
            d.w.role(&f, title, state, d.w.ago(5)).await;
        }
        refused.push(token(&f));
    }
    refused.push(token(&d.w.member("W3ZD Student", &d.zoned).await));
    for (method, path) in every_route(&d.zoned) {
        for tok in &refused {
            let res = t.json(method, &path, Some(tok), &json!({})).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN, "{method} {path}: {}", res.json);
            assert_eq!((res.general(), &res.json["statusCode"]), (Some(NO_ROLE), &json!(403)), "{method} {path}");
        }
    }
    // Both titles read every page.
    for tok in [&d.tok, &lead_tok] {
        for (method, path) in every_route(&d.zoned).into_iter().filter(|(m, _)| *m == "GET") {
            assert_eq!(t.get(&path, Some(tok)).await.status, StatusCode::OK, "{method} {path}");
        }
    }
    // A Lead Enabler writes like an Enabler.
    let res = t.json("POST", &notes(&d.zoned), Some(&lead_tok), &json!({"note": "W3ZD lead note"})).await;
    assert_eq!(res.ok()["enabler_name"], "W3ZD Lead Enabler");
    d.w.finish().await;
}

#[tokio::test]
async fn no_route_answers_another_method() {
    let Some(t) = TestApp::start().await else { return };
    let mut wrong: Vec<(&str, String)> = Vec::new();
    for p in ["home-summary/", "reports/", "campuses/", "campuses/x/review/"] {
        wrong.extend(["POST", "PUT", "PATCH", "DELETE"].map(|m| (m, path(p))));
    }
    wrong.push(("PUT", notes("x")));
    for (method, path) in wrong {
        let res = t.json(method, &path, None, &json!({})).await;
        assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
        assert_eq!(res.general(), Some(format!("Method \"{method}\" not allowed.").as_str()), "{method} {path}");
    }
}

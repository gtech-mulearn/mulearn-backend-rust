//! Who gets in: the token, then the kind's lead role, then a verified college with a district; the region
//! it gives (W3-ZD-12); and the methods no route answers.

use axum::http::StatusCode;
use campus::region::{Kind, NO_COLLEGE};
use serde_json::json;

use super::{Link, World, every_path, lead_title, paths};
use crate::common::{TestApp, token};

const NO_ROLE: &str = "You do not have the required role to access this page.";

#[tokio::test]
async fn anonymous_callers_are_asked_for_a_token() {
    let Some(t) = TestApp::start().await else { return };
    for path in every_path() {
        let res = t.get(&path, None).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(
            res.json,
            json!({"hasError": true, "message": {"general": ["Invalid token header"]}, "statusCode": 1000}),
            "{path}"
        );
    }
}

#[tokio::test]
async fn only_a_held_lead_role_of_the_kind_gets_in() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "acc").await;
    let zone = w.zone("z", "W3ZD Access").await;
    let district = w.district("d", "W3ZD Access District", &zone).await;
    let college = w.college("c", "W3ZDACC", &district).await;
    let (_, zonal) = w.lead(Kind::Zone, "W3ZD Zonal", &college).await;
    let (_, district_lead) = w.lead(Kind::District, "W3ZD District", &college).await;
    let plain = w.member("W3ZD Plain", &college).await;
    w.role(&plain, platform::permission::role::CAMPUS_LEAD, Link::Held, w.ago(5)).await;
    let mut refused = vec![token(&plain)];
    for state in [Link::Pending, Link::Inactive, Link::Revoked] {
        let f = w.member("W3ZD Not Held", &college).await;
        for kind in Kind::BOTH {
            w.role(&f, lead_title(kind), state, w.ago(5)).await;
        }
        refused.push(token(&f));
    }
    for (kind, own, other) in [(Kind::Zone, &zonal, &district_lead), (Kind::District, &district_lead, &zonal)] {
        for path in paths(kind) {
            for tok in refused.iter().chain([other]) {
                let res = t.get(&path, Some(tok)).await;
                assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}: {}", res.json);
                assert_eq!((res.general(), &res.json["statusCode"]), (Some(NO_ROLE), &json!(403)), "{path}");
            }
            assert_eq!(t.get(&path, Some(own)).await.status, StatusCode::OK, "{path}");
        }
    }
    w.finish().await;
}

#[tokio::test]
async fn a_lead_without_a_verified_college_in_a_district_gets_a_400() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "noc").await;
    let zone = w.zone("z", "W3ZD Nowhere").await;
    let district = w.district("d", "W3ZD Nowhere District", &zone).await;
    let college = w.college("c", "W3ZDNOC", &district).await;
    let community = w.org("k", "W3ZD Club", "W3ZDNOK", "Community", Some(&district)).await;
    let homeless = w.org("h", "W3ZD Homeless", "W3ZDNOH", "College", None).await;
    for kind in Kind::BOTH {
        let none = w.person("W3ZD No Link").await;
        let pending = w.person("W3ZD Pending Link").await;
        w.link(&pending, &college, false, w.ago(1)).await;
        let club = w.member("W3ZD Club Member", &community).await;
        let lost = w.member("W3ZD No District", &homeless).await;
        for f in [&none, &pending, &club, &lost] {
            w.role(f, lead_title(kind), Link::Held, w.ago(5)).await;
            for path in paths(kind) {
                t.get(&path, Some(&token(f))).await.assert_bad(NO_COLLEGE);
            }
        }
    }
    w.finish().await;
}

#[tokio::test]
async fn the_region_comes_from_w3_zd_12() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "dec").await;
    let home = w.zone("z1", "W3ZD Home Zone").await;
    let away = w.zone("z2", "W3ZD Away Zone").await;
    let home_d = w.district("d1", "W3ZD Home District", &home).await;
    let away_d = w.district("d2", "W3ZD Away District", &away).await;
    let home_c = w.college("c1", "W3ZDDEC1", &home_d).await;
    let away_c = w.college("c2", "W3ZDDEC2", &away_d).await;
    let stranger = w.member("W3ZD Away Student", &away_c).await;
    w.wallet(&stranger, 10).await;
    for kind in Kind::BOTH {
        let (decoy, tok) = w.lead(kind, "W3ZD Decoy", &home_c).await;
        w.link(&decoy, &away_c, false, w.ago(0)).await;
        let res = t.get(&format!("dashboard/{}/{}", kind.segment(), kind.details_path()), Some(&tok)).await;
        let want = match kind {
            Kind::Zone => json!({"zone": "W3ZD Home Zone"}),
            Kind::District => json!({"district": "W3ZD Home District", "zone": "W3ZD Home Zone"}),
        };
        for (key, value) in want.as_object().unwrap() {
            assert_eq!(&res.ok()[key], value, "{kind:?}");
        }
        let students = t.get(&format!("dashboard/{}/student-details/", kind.segment()), Some(&tok)).await;
        let names: Vec<&str> =
            students.ok()["data"].as_array().unwrap().iter().map(|r| r["full_name"].as_str().unwrap()).collect();
        assert!(!names.contains(&"W3ZD Away Student"), "{kind:?}: {names:?}");
        // The newest verified link wins over an older one.
        let (mover, tok) = w.lead(kind, "W3ZD Mover", &home_c).await;
        w.link(&mover, &away_c, true, w.ago(0)).await;
        let res = t.get(&format!("dashboard/{}/{}", kind.segment(), kind.details_path()), Some(&tok)).await;
        assert_eq!(res.ok()["zone"], "W3ZD Away Zone", "{kind:?}");
    }
    w.finish().await;
}

#[tokio::test]
async fn no_route_answers_another_method() {
    let Some(t) = TestApp::start().await else { return };
    for path in every_path() {
        for method in ["POST", "PUT", "PATCH", "DELETE"] {
            let res = t.json(method, &path, None, &json!({})).await;
            assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
            assert_eq!(res.general(), Some(format!("Method \"{method}\" not allowed.").as_str()), "{method} {path}");
        }
    }
}

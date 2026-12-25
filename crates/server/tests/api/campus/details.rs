//! `zonal-details/` and `district-details/`: the figures over members only, each once; this month's
//! approved logs; the district lead rule; the region rank with its ties.

use campus::region::Kind;
use chrono::Duration;
use serde_json::json;

use super::{Link, World};
use crate::common::TestApp;

/// Far above any seeded region's karma, so a world's region ranks first.
const LOTS: i64 = 1_000_000_000;

#[tokio::test]
async fn zonal_figures_count_each_member_once() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "zfig").await;
    let home = w.zone("z1", "W3ZD Home").await;
    let other = w.zone("z2", "W3ZD Elsewhere").await;
    let d1 = w.district("d1", "W3ZD Home One", &home).await;
    let d2 = w.district("d2", "W3ZD Home Two", &home).await;
    let d3 = w.district("d3", "W3ZD Elsewhere One", &other).await;
    let c1 = w.college("c1", "W3ZDZF1", &d1).await;
    let c2 = w.college("c2", "W3ZDZF2", &d2).await;
    let away = w.college("c3", "W3ZDZF3", &d3).await;
    let club = w.org("k", "W3ZD Home Club", "W3ZDZFK", "Community", Some(&d1)).await;
    let (_, tok) = w.lead(Kind::Zone, "W3ZD Lead", &c1).await;
    let (start, next) = w.month();

    let rich = w.member("W3ZD A", &c1).await;
    w.wallet(&rich, LOTS).await;
    w.log(&rich, true, w.now).await;
    let first_day = w.member("W3ZD B", &c2).await;
    w.wallet(&first_day, 500_000).await;
    w.log(&first_day, true, start).await;
    let twice = w.member("W3ZD Twice", &c1).await;
    w.link(&twice, &c2, true, w.ago(3)).await;
    w.wallet(&twice, 7).await;
    w.log(&twice, true, w.now).await;
    w.log(&twice, true, w.now).await;
    let idle = w.member("W3ZD Idle", &c2).await;
    w.wallet(&idle, 3).await;
    w.log(&idle, false, w.now).await;
    w.log(&idle, true, start - Duration::seconds(1)).await;
    let early = w.member("W3ZD Early", &c2).await;
    w.log(&early, true, next).await;
    for (name, org, verified) in [("W3ZD Pending", &c1, false), ("W3ZD Club", &club, true), ("W3ZD Away", &away, true)]
    {
        let f = w.person(name).await;
        w.link(&f, org, verified, w.ago(2)).await;
        w.wallet(&f, LOTS).await;
        w.log(&f, true, w.now).await;
    }
    let gone = w.member("W3ZD Suspended", &c1).await;
    w.wallet(&gone, LOTS).await;
    w.log(&gone, true, w.now).await;
    w.suspend(&gone).await;

    let res = t.get("dashboard/zonal/zonal-details/", Some(&tok)).await;
    assert_eq!(
        res.ok(),
        &json!({
            "zone": "W3ZD Home",
            "rank": 1,
            "zonal_lead": "W3ZD Lead",
            "karma": LOTS + 500_000 + 7 + 3,
            "total_members": 6,
            "active_members": 3,
        })
    );
    let keys: Vec<&String> = res.ok().as_object().unwrap().keys().collect();
    assert_eq!(keys, ["zone", "rank", "zonal_lead", "karma", "total_members", "active_members"], "Django's order");
    w.finish().await;
}

#[tokio::test]
async fn the_district_lead_is_the_oldest_held_link_of_a_member() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "dlead").await;
    let zone = w.zone("z", "W3ZD Lead Zone").await;
    let home = w.district("d1", "W3ZD Lead District", &zone).await;
    let next_door = w.district("d2", "W3ZD Next District", &zone).await;
    let c1 = w.college("c1", "W3ZDDL1", &home).await;
    let c2 = w.college("c2", "W3ZDDL2", &home).await;
    let c3 = w.college("c3", "W3ZDDL3", &next_door).await;
    let (_, tok) = w.lead(Kind::District, "W3ZD Caller", &c1).await;
    let title = platform::permission::role::DISTRICT_CAMPUS_LEAD;
    let beta = w.member("W3ZD Lead Beta", &c2).await;
    w.role(&beta, title, Link::Held, w.ago(10)).await;
    w.wallet(&beta, 2 * LOTS).await;
    let alpha = w.member("W3ZD Lead Alpha", &c1).await;
    w.role(&alpha, title, Link::Held, w.ago(10)).await;
    for (days, state) in [(20, Link::Pending), (25, Link::Inactive), (30, Link::Revoked)] {
        let f = w.member("W3ZD Not Lead", &c1).await;
        w.role(&f, title, state, w.ago(days)).await;
        w.wallet(&f, 1).await;
        w.log(&f, true, w.now).await;
    }
    let outsider = w.member("W3ZD Outsider", &c3).await;
    w.role(&outsider, title, Link::Held, w.ago(40)).await;
    let gone = w.member("W3ZD Gone", &c1).await;
    w.role(&gone, title, Link::Held, w.ago(50)).await;
    w.suspend(&gone).await;

    let res = t.get("dashboard/district/district-details/", Some(&tok)).await;
    assert_eq!(
        res.ok(),
        &json!({
            "district": "W3ZD Lead District",
            "zone": "W3ZD Lead Zone",
            "rank": 1,
            "district_lead": "W3ZD Lead Alpha",
            "karma": 2 * LOTS + 3,
            "total_members": 6,
            "active_members": 3,
        })
    );
    w.finish().await;
}

#[tokio::test]
async fn regions_rank_by_member_karma_then_name() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "rank").await;
    // The ids sort the other way round from the names, so an id tiebreak would swap Alpha and Beta.
    let mut leads = Vec::new();
    for (local, name, karma) in [("3", "W3ZD Alpha", LOTS), ("2", "W3ZD Beta", LOTS), ("1", "W3ZD Gamma", LOTS + 1)] {
        let zone = w.zone(&format!("z{local}"), name).await;
        let district = w.district(&format!("d{local}"), &format!("{name} District"), &zone).await;
        let college = w.college(&format!("c{local}"), &format!("W3ZDRK{local}"), &district).await;
        let rich = w.member("W3ZD Rich", &college).await;
        w.wallet(&rich, karma).await;
        let zonal = w.lead(Kind::Zone, "W3ZD Zonal", &college).await.1;
        let district_lead = w.lead(Kind::District, "W3ZD District", &college).await.1;
        leads.push((name, zonal, district_lead));
    }
    for ((name, zonal, district_lead), rank) in leads.iter().zip([2, 3, 1]) {
        let res = t.get("dashboard/zonal/zonal-details/", Some(zonal)).await;
        assert_eq!((&res.ok()["zone"], &res.ok()["rank"]), (&json!(name), &json!(rank)));
        let res = t.get("dashboard/district/district-details/", Some(district_lead)).await;
        assert_eq!((&res.ok()["zone"], &res.ok()["rank"]), (&json!(name), &json!(rank)));
    }
    w.finish().await;
}

#[tokio::test]
async fn karma_is_zero_without_a_wallet() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "zero").await;
    let zone = w.zone("z", "W3ZD Penniless").await;
    let district = w.district("d", "W3ZD Penniless District", &zone).await;
    let college = w.college("c", "W3ZDZERO", &district).await;
    let (_, zonal) = w.lead(Kind::Zone, "W3ZD Zonal", &college).await;
    let (_, district_lead) = w.lead(Kind::District, "W3ZD District", &college).await;
    let res = t.get("dashboard/zonal/zonal-details/", Some(&zonal)).await;
    let body = res.ok();
    assert_eq!((&body["karma"], &body["total_members"], &body["active_members"]), (&json!(0), &json!(2), &json!(0)));
    assert!(body["rank"].as_u64() > Some(1), "ranked, below the seeded zones: {body}");
    let res = t.get("dashboard/district/district-details/", Some(&district_lead)).await;
    let body = res.ok();
    assert_eq!((&body["karma"], &body["district_lead"]), (&json!(0), &json!("W3ZD District")));
    assert!(body["rank"].as_u64() > Some(1), "{body}");
    w.finish().await;
}

#[tokio::test]
async fn the_figures_are_kept_a_minute_per_region() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "kept").await;
    let zone = w.zone("z", "W3ZD Kept").await;
    let district = w.district("d", "W3ZD Kept District", &zone).await;
    let college = w.college("c", "W3ZDKEPT", &district).await;
    let (_, zonal) = w.lead(Kind::Zone, "W3ZD Kept Zonal", &college).await;
    let (_, other_zonal) = w.lead(Kind::Zone, "W3ZD Kept Other", &college).await;
    let (_, district_lead) = w.lead(Kind::District, "W3ZD Kept District Lead", &college).await;
    let figures = |b: &serde_json::Value| (b["karma"].clone(), b["total_members"].clone(), b["active_members"].clone());
    let zone_before = figures(t.get("dashboard/zonal/zonal-details/", Some(&zonal)).await.ok());
    let district_before = figures(t.get("dashboard/district/district-details/", Some(&district_lead)).await.ok());
    assert_eq!(zone_before, (json!(0), json!(3), json!(0)));

    let late = w.member("W3ZD Kept Late", &college).await;
    w.wallet(&late, 40).await;
    w.log(&late, true, w.now).await;
    let res = t.get("dashboard/zonal/zonal-details/", Some(&zonal)).await;
    assert_eq!((figures(res.ok()), &res.ok()["zonal_lead"]), (zone_before, &json!("W3ZD Kept Zonal")), "kept");
    let res = t.get("dashboard/district/district-details/", Some(&district_lead)).await;
    assert_eq!(figures(res.ok()), district_before, "kept");
    let res = t.get("dashboard/zonal/zonal-details/", Some(&other_zonal)).await;
    let body = res.ok();
    assert_eq!((figures(body), &body["zonal_lead"]), ((json!(40), json!(4), json!(1)), &json!("W3ZD Kept Other")));
    w.finish().await;
}

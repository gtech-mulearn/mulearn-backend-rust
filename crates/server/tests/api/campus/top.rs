//! `top-districts/` and `top-campus/`: the region's three districts or colleges with the most member
//! karma, each member once per group, in rank order, ties by name.

use campus::region::Kind;
use serde_json::json;

use super::World;
use crate::common::TestApp;

/// Far above any karma the chart shows, for the rows it must leave out.
const LOTS: i64 = 1_000_000;

#[tokio::test]
async fn the_zones_top_three_districts() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "topz").await;
    let zone = w.zone("z", "W3ZD Top Zone").await;
    let other = w.zone("o", "W3ZD Other Zone").await;
    // Beta's id sorts before Alpha's: an id tiebreak would swap them.
    let kappa = w.district("d1", "W3ZD Kappa", &zone).await;
    let beta = w.district("d2", "W3ZD Beta", &zone).await;
    let alpha = w.district("d3", "W3ZD Alpha", &zone).await;
    let delta = w.district("d4", "W3ZD Delta", &zone).await;
    w.district("d5", "W3ZD Empty", &zone).await;
    let far = w.district("d6", "W3ZD Far", &other).await;
    let k1 = w.college("k1", "W3ZDTZK1", &kappa).await;
    let k2 = w.college("k2", "W3ZDTZK2", &kappa).await;
    let (_, tok) = w.lead(Kind::Zone, "W3ZD Lead", &k1).await;
    let both = w.member("W3ZD Both", &k1).await;
    w.link(&both, &k2, true, w.ago(2)).await;
    w.wallet(&both, 500).await;
    for (local, district, karma) in [("b", &beta, 300), ("a", &alpha, 300), ("d", &delta, 100), ("f", &far, LOTS)] {
        let college = w.college(local, &format!("W3ZDTZ{local}"), district).await;
        let member = w.member("W3ZD Member", &college).await;
        w.wallet(&member, karma).await;
        if district == &delta {
            let pending = w.person("W3ZD Pending").await;
            w.link(&pending, &college, false, w.ago(2)).await;
            w.wallet(&pending, LOTS).await;
            let gone = w.member("W3ZD Gone", &college).await;
            w.wallet(&gone, LOTS).await;
            w.suspend(&gone).await;
            let club = w.org("dk", "W3ZD Delta Club", "W3ZDTZDK", "Community", Some(district)).await;
            let fan = w.member("W3ZD Fan", &club).await;
            w.wallet(&fan, LOTS).await;
        }
    }
    let res = t.get("dashboard/zonal/top-districts/", Some(&tok)).await;
    assert_eq!(
        res.ok(),
        &json!([
            {"district": "W3ZD Kappa", "rank": 1, "karma": 500},
            {"district": "W3ZD Alpha", "rank": 2, "karma": 300},
            {"district": "W3ZD Beta", "rank": 3, "karma": 300},
        ])
    );
    w.finish().await;
}

#[tokio::test]
async fn the_districts_top_three_colleges() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "topd").await;
    let zone = w.zone("z", "W3ZD Top Zone").await;
    let district = w.district("d", "W3ZD Top District", &zone).await;
    let next_door = w.district("n", "W3ZD Next Door", &zone).await;
    let first = w.college("c1", "W3ZDTDC", &district).await;
    let (_, tok) = w.lead(Kind::District, "W3ZD Lead", &first).await;
    let rich = w.member("W3ZD Rich", &first).await;
    w.wallet(&rich, 700).await;
    // TDB's id sorts before TDA's.
    for (local, code, karma) in [("c2", "W3ZDTDB", 200), ("c3", "W3ZDTDA", 200), ("c4", "W3ZDTDD", 50)] {
        let college = w.college(local, code, &district).await;
        let member = w.member("W3ZD Member", &college).await;
        w.wallet(&member, karma).await;
    }
    let near = w.college("c5", "W3ZDTDN", &next_door).await;
    let neighbour = w.member("W3ZD Neighbour", &near).await;
    w.wallet(&neighbour, LOTS).await;
    let res = t.get("dashboard/district/top-campus/", Some(&tok)).await;
    assert_eq!(
        res.ok(),
        &json!([
            {"rank": 1, "campus_code": "W3ZDTDC", "karma": 700},
            {"rank": 2, "campus_code": "W3ZDTDA", "karma": 200},
            {"rank": 3, "campus_code": "W3ZDTDB", "karma": 200},
        ])
    );
    w.finish().await;
}

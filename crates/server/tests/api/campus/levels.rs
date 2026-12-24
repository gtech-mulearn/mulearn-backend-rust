//! `student-level/`: every level in `level_order`, with the region's members at it, each once.

use campus::region::Kind;
use serde_json::{Value, json};

use super::World;
use crate::common::TestApp;

#[tokio::test]
async fn every_level_counts_the_regions_members() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "lvl").await;
    let zone = w.zone("z", "W3ZD Level Zone").await;
    let other = w.zone("o", "W3ZD Other Zone").await;
    let home = w.district("d1", "W3ZD Level District", &zone).await;
    let next_door = w.district("d2", "W3ZD Next District", &zone).await;
    let far = w.district("d3", "W3ZD Far District", &other).await;
    let c1 = w.college("c1", "W3ZDLV1", &home).await;
    let c2 = w.college("c2", "W3ZDLV2", &next_door).await;
    let c3 = w.college("c3", "W3ZDLV3", &far).await;
    let (_, zonal) = w.lead(Kind::Zone, "W3ZD Zonal", &c1).await;
    let (_, district) = w.lead(Kind::District, "W3ZD District", &c1).await;
    // (level, college) of each student.
    for (order, org) in [(1, &c1), (1, &c1), (3, &c1), (3, &c2), (6, &c2)] {
        let f = w.member("W3ZD Student", org).await;
        w.at_level(&f, order).await;
    }
    let twice = w.member("W3ZD Twice", &c1).await;
    w.link(&twice, &c2, true, w.ago(1)).await;
    w.at_level(&twice, 5).await;
    let pending = w.person("W3ZD Pending").await;
    w.link(&pending, &c1, false, w.ago(1)).await;
    w.at_level(&pending, 2).await;
    let gone = w.member("W3ZD Gone", &c1).await;
    w.at_level(&gone, 2).await;
    w.suspend(&gone).await;
    let away = w.member("W3ZD Away", &c3).await;
    w.at_level(&away, 2).await;

    let orders: Vec<i32> =
        sqlx::query_scalar("SELECT level_order FROM level ORDER BY level_order, id").fetch_all(&t.pool).await.unwrap();
    let want = |counts: &[(i32, i64)]| -> Value {
        let rows = orders.iter().map(|o| {
            let n = counts.iter().find(|(order, _)| order == o).map_or(0, |(_, n)| *n);
            json!({"level_order": o, "students_count": n})
        });
        Value::Array(rows.collect())
    };
    let res = t.get("dashboard/zonal/student-level/", Some(&zonal)).await;
    assert_eq!(res.ok(), &want(&[(1, 2), (3, 2), (5, 1), (6, 1)]));
    let res = t.get("dashboard/district/student-level/", Some(&district)).await;
    assert_eq!(res.ok(), &want(&[(1, 2), (3, 1), (5, 1)]));
    w.finish().await;
}

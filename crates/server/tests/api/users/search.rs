//! `search/`: the public user directory.

use serde_json::Value;

use super::U;
use crate::common::{TestApp, admin, someone, token};

/// `(karma, id)` of each row, karma parsed back from its string.
fn order(rows: &[Value]) -> Vec<(i64, String)> {
    rows.iter()
        .map(|r| {
            let karma = r["karma"].as_str().map_or(i64::MIN, |k| k.parse().unwrap());
            (karma, r["id"].as_str().unwrap().to_owned())
        })
        .collect()
}

#[tokio::test]
async fn filters_match_once_and_karma_orders_with_the_id() {
    let Some(t) = TestApp::start().await else { return };
    let ig: (String, i64) = sqlx::query_as(
        "SELECT ig_id, COUNT(DISTINCT user_id) n FROM user_ig_link GROUP BY ig_id ORDER BY n DESC, ig_id LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let res = t.get(&format!("{U}/search/?ig_id={}&perPage=1000", ig.0), None).await;
    let rows = res.ok()["data"].as_array().unwrap().clone();
    assert_ne!(rows, Vec::<serde_json::Value>::new());
    let ids: std::collections::HashSet<&str> = rows.iter().filter_map(|r| r["id"].as_str()).collect();
    assert_eq!(ids.len(), rows.len(), "each user once");
    assert!(rows.iter().all(|r| r["interest_groups"].as_array().unwrap().iter().any(|g| g["id"] == ig.0.as_str())));
    let got = order(&rows);
    let mut sorted = got.clone();
    sorted.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    assert_eq!(got, sorted, "karma, highest first, then the id");
    let first = &rows[0];
    assert!(first["karma"].is_string() || first["karma"].is_null(), "karma is text: {first}");
    for key in ["full_name", "muid", "organizations", "profile_pic"] {
        assert!(first.get(key).is_some(), "{key} in {first}");
    }

    let boss = admin(&t.pool).await;
    let res =
        t.get(&format!("{U}/search/?role=admins&search={}", boss.muid), Some(&token(&someone(&t.pool).await))).await;
    let data = res.ok()["data"].as_array().unwrap().clone();
    assert_eq!(data.len(), 1, "the role matches as MySQL does, any case: {data:?}");
    assert_eq!(data[0]["id"], boss.id);
    let res = t.get(&format!("{U}/search/?org_id=no-such-org"), None).await;
    assert_eq!(res.ok()["pagination"]["count"], 0);
}

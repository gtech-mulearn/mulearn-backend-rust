//! Link edits at once on one partner: each waits for the one before, so
//! every edit succeeds and the partner ends with one edit's groups.

use std::collections::BTreeSet;

use serde_json::json;

use super::{P, cleanup, group, links, partner_named};
use crate::common::{TestApp, admin, at_once, token};

#[tokio::test]
async fn link_edits_at_once_leave_one_edits_groups() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let mark = "w1-cp-r-";
    cleanup(pool, mark).await;
    let tok = token(&admin(pool).await);
    let mut ids = Vec::new();
    for code in ["IOT", "MOB", "PM", "UIUX"] {
        ids.push(group(pool, code).await);
    }
    let name = format!("{mark}one");
    t.json("POST", &format!("{P}/"), Some(&tok), &json!({"name": name, "interest_groups": [ids[0]]})).await.ok();
    let path = format!("{P}/{}/", partner_named(pool, &name).await);
    // Overlapping sets, so a link one edit keeps another removes.
    let sets: Vec<Vec<String>> = vec![
        vec![ids[0].clone(), ids[1].clone()],
        vec![ids[1].clone(), ids[2].clone()],
        vec![ids[2].clone(), ids[3].clone(), ids[0].clone()],
        vec![ids[3].clone()],
        vec![ids[1].clone(), ids[1].clone(), ids[3].clone()],
    ];
    for _ in 0..3 {
        let requests = sets.iter().map(|s| (tok.clone(), json!({"interest_groups": s}))).collect();
        let statuses = at_once(&t, "PATCH", &path, requests).await;
        assert!(statuses.iter().all(axum::http::StatusCode::is_success), "{statuses:?}");
        let id = partner_named(pool, &name).await;
        let now: BTreeSet<String> = links(pool, &id).await.into_iter().collect();
        assert!(sets.iter().any(|s| s.iter().cloned().collect::<BTreeSet<_>>() == now), "{now:?}");
        let shown: BTreeSet<String> = t.get(&path, None).await.ok()["interest_groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(shown, now);
    }
    cleanup(pool, mark).await;
}

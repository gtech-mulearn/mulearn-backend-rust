//! The Admin's queues: `list/` leaves change requests to
//! `change-requests/`; `roster/` lists active mentors with a live grant;
//! `detail/{id}/` shows one application.

use serde_json::{Value, json};

use super::{M, Team, application, ig, mentor};
use crate::common::{TestApp, adding_accounts, admin, token};
use crate::companies::coded;

/// The ids of a page's rows.
fn ids(res: &crate::common::Res) -> Vec<Value> {
    res.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].clone()).collect()
}

#[tokio::test]
async fn the_admin_queues_split_new_applications_from_change_requests() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "rvw", 3).await;
    let tok = Some(token(&admin(&t.pool).await));
    let tok = tok.as_deref();
    let ((a, _), (b, _)) = (ig(&t.pool, 13).await, ig(&t.pool, 12).await);
    let fresh = application(&t.pool, team.user(0), team.user(0), "IG_MENTOR", "PENDING", None, &[&a]).await;
    let (held, _) = mentor(&t.pool, team.user(1), "IG_MENTOR", &a, Some(true)).await;
    let change = application(&t.pool, team.user(1), team.user(1), "IG_MENTOR", "PENDING", None, &[&a, &b]).await;
    mentor(&t.pool, team.user(2), "IG_MENTOR", &b, Some(false)).await;
    let q = format!("search={}", team.mark);
    let res = t.get(&format!("{M}/list/?{q}"), tok).await;
    let mut listed = ids(&res);
    listed.sort_by_key(|v| v.as_str().unwrap().to_owned());
    let mut want = vec![json!(fresh), json!(held)];
    want.extend(super::apps_of(&t.pool, team.id(2)).await.into_iter().map(|(id, _, _)| json!(id)));
    want.sort_by_key(|v| v.as_str().unwrap().to_owned());
    assert_eq!(listed, want, "change requests are left out");
    let res = t.get(&format!("{M}/list/?{q}&status=PENDING"), tok).await;
    assert_eq!(ids(&res), [json!(fresh)]);
    let res = t.get(&format!("{M}/change-requests/?{q}"), tok).await;
    assert_eq!(ids(&res), [json!(change)]);
    let res = t.get(&format!("{M}/roster/?{q}"), tok).await;
    let roster = res.ok()["data"].as_array().unwrap().clone();
    assert_eq!(roster.len(), 1, "active profiles with a live grant: {roster:?}");
    assert_eq!(roster[0]["user_full_name"], json!(team.name(1)));
    assert_eq!(ids(&t.get(&format!("{M}/roster/?{q}&mentor_tier=COMPANY_MENTOR"), tok).await), Vec::<Value>::new());
    let res = t.get(&format!("{M}/detail/{fresh}/"), tok).await;
    let row = res.ok();
    assert_eq!((&row["id"], &row["status"], &row["preferred_ig_ids"]), (&json!(fresh), &json!("PENDING"), &json!([a])));
    let missing = format!("{M}/detail/00000000-0000-0000-0000-000000000000/");
    coded(&t.get(&missing, tok).await, 404, "Mentor application not found.");
    team.drop(&t.pool).await;
}

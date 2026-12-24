//! The enabler workspace's reads: the campuses (W3-ENH-15), one campus, the home summary (W3-ENH-2,
//! W3-ENH-3) and the report (W3-ENH-5), with exact bodies on a [`Desk`].

use serde_json::{Value, json};

use super::enabler::{Desk, enabler, note, path};
use crate::common::TestApp;

/// The campus row of `id`, as the list and the review answer it.
fn row(id: &str, title: &str, code: &str, zone: Option<&str>) -> Value {
    json!({"id": id, "college_name": title, "campus_code": code, "zone": zone, "org_type": "College"})
}

#[tokio::test]
async fn the_campuses_follow_w3_enh_15() {
    let Some(t) = TestApp::start().await else { return };
    let d = Desk::new(&t, "cam").await;
    let zoned = row(&d.zoned, "W3ZD W3Ecam1", "W3Ecam1", Some("W3ZD cam Zone"));
    let bare = row(&d.bare, "W3ZD Bare cam", "W3Ecam2", None);
    let res = t.get(&path("campuses/"), Some(&d.tok)).await;
    assert_eq!(
        res.json,
        json!({"hasError": false, "statusCode": 200, "message": {"general": []}, "response": {
            "data": [bare, zoned],
            "pagination": {"count": 2, "totalPages": 1, "isNext": false, "isPrev": false, "nextPage": null},
        }})
    );
    // Title then id whatever the sort; pages hold perPage rows; the search reads the title and the code.
    let res = t.get(&path("campuses/?sortBy=-title&perPage=1&pageIndex=2"), Some(&d.tok)).await;
    assert_eq!(res.ok()["data"], json!([zoned]));
    assert_eq!(res.ok()["pagination"]["count"], 2);
    assert_eq!(t.get(&path("campuses/?search=w3ecam2"), Some(&d.tok)).await.ok()["data"], json!([bare]));
    assert_eq!(t.get(&path("campuses/?search=BARE"), Some(&d.tok)).await.ok()["data"], json!([bare]));
    // One campus: an assigned one, else Django's 400.
    let res = t.get(&path(&format!("campuses/{}/review/", d.zoned)), Some(&d.tok)).await;
    assert_eq!(res.json, json!({"hasError": false, "statusCode": 200, "message": {"general": []}, "response": zoned}));
    assert_eq!(t.get(&path(&format!("campuses/{}/review/", d.bare)), Some(&d.tok)).await.ok(), &bare);
    for other in [&d.pending, &d.far, &d.club, &"not-a-campus".to_owned()] {
        let res = t.get(&path(&format!("campuses/{other}/review/")), Some(&d.tok)).await;
        assert_eq!(
            res.json,
            json!({"hasError": true, "statusCode": 400, "message": {"general": ["Not assigned to this campus"]},
                   "response": {}}),
            "{other}"
        );
    }
    d.w.finish().await;
}

#[tokio::test]
async fn a_second_verified_college_is_a_campus_too() {
    let Some(t) = TestApp::start().await else { return };
    let mut d = Desk::new(&t, "two").await;
    // Verifying the pending link makes it a campus; another Enabler's links are theirs alone.
    sqlx::query("UPDATE user_organization_link SET verified = 1 WHERE user_id = ? AND org_id = ?")
        .bind(&d.me.id)
        .bind(&d.pending)
        .execute(&t.pool)
        .await
        .unwrap();
    let (other, _) = enabler(&mut d.w, "W3ZD Other Enabler", platform::permission::role::ENABLER).await;
    d.w.link(&other, &d.far, true, d.w.ago(2)).await;
    let res = t.get(&path("campuses/"), Some(&d.tok)).await;
    let ids: Vec<&str> = res.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [d.bare.as_str(), d.zoned.as_str(), d.pending.as_str()]);
    let res = t.get(&path("home-summary/"), Some(&d.tok)).await;
    assert_eq!(res.ok()["total_campuses"], 3);
    d.w.finish().await;
}

#[tokio::test]
async fn the_summary_counts_each_member_once_without_the_caller() {
    let Some(t) = TestApp::start().await else { return };
    let mut d = Desk::new(&t, "sum").await;
    let one = d.w.member("W3ZD One", &d.zoned).await;
    d.w.wallet(&one, 10).await;
    // Linked to both campuses, and twice to one: one student, one wallet (W3-ENH-2).
    let both = d.w.member("W3ZD Both", &d.zoned).await;
    d.w.link(&both, &d.bare, true, d.w.ago(10)).await;
    d.w.link(&both, &d.zoned, true, d.w.ago(9)).await;
    d.w.wallet(&both, 5).await;
    // A student without a wallet counts, with no karma.
    d.w.member("W3ZD No Wallet", &d.bare).await;
    // Not students: a pending link, a suspended member, members of the pending college and of the club.
    let pending = d.w.person("W3ZD Pending").await;
    d.w.link(&pending, &d.zoned, false, d.w.ago(3)).await;
    d.w.wallet(&pending, 100).await;
    let gone = d.w.member("W3ZD Suspended", &d.zoned).await;
    d.w.wallet(&gone, 50).await;
    d.w.suspend(&gone).await;
    for org in [d.pending.clone(), d.club.clone()] {
        let f = d.w.member("W3ZD Elsewhere", &org).await;
        d.w.wallet(&f, 7).await;
    }
    // The caller is a member of their own campuses and is left out (W3-ENH-3).
    d.w.wallet(&d.me, 1000).await;
    let res = t.get(&path("home-summary/"), Some(&d.tok)).await;
    assert_eq!(
        res.json,
        json!({"hasError": false, "statusCode": 200, "message": {"general": []},
               "response": {"total_campuses": 2, "total_students": 3, "total_karma": 15}})
    );
    d.w.finish().await;
}

#[tokio::test]
async fn the_report_counts_the_callers_follow_ups_w3_enh_5() {
    let Some(t) = TestApp::start().await else { return };
    let mut d = Desk::new(&t, "rep").await;
    let at = d.w.ago(1);
    for status in ["open", "OPEN", "closed", "done"] {
        note(&d.w, &d.me, &d.zoned, "W3ZD zoned", status, at).await;
    }
    note(&d.w, &d.me, &d.bare, "W3ZD bare", "closed", at).await;
    // Not counted: another Enabler's note on the same campus, and the caller's on a college not theirs.
    let (other, _) = enabler(&mut d.w, "W3ZD Other Enabler", platform::permission::role::ENABLER).await;
    d.w.link(&other, &d.zoned, true, d.w.ago(2)).await;
    note(&d.w, &other, &d.zoned, "W3ZD theirs", "open", at).await;
    note(&d.w, &d.me, &d.pending, "W3ZD pending", "open", at).await;
    let res = t.get(&path("reports/"), Some(&d.tok)).await;
    assert_eq!(
        res.json,
        json!({"hasError": false, "statusCode": 200, "message": {"general": []}, "response": {
            "period": "30d",
            "summary": {"assigned_campuses": 2, "active_campuses": 2, "at_risk_campuses": 0, "followups_closed": 2,
                        "followups_pending": 2},
            "campuses": [
                {"campus_id": d.bare, "campus_name": "W3ZD Bare rep", "followups_pending": 0},
                {"campus_id": d.zoned, "campus_name": "W3ZD W3Erep1", "followups_pending": 2},
            ],
        }})
    );
    d.w.finish().await;
}

#[tokio::test]
async fn an_enabler_without_a_verified_college_sees_nothing() {
    let Some(t) = TestApp::start().await else { return };
    let mut d = Desk::new(&t, "non").await;
    let (lonely, tok) = enabler(&mut d.w, "W3ZD Lonely", platform::permission::role::ENABLER).await;
    d.w.link(&lonely, &d.zoned, false, d.w.ago(1)).await;
    let empty = json!({"data": [], "pagination": {"count": 0, "totalPages": 1, "isNext": false, "isPrev": false,
                                                   "nextPage": null}});
    assert_eq!(t.get(&path("campuses/"), Some(&tok)).await.ok(), &empty);
    let res = t.get(&path("home-summary/"), Some(&tok)).await;
    assert_eq!(res.ok(), &json!({"total_campuses": 0, "total_students": 0, "total_karma": 0}));
    let res = t.get(&path("reports/"), Some(&tok)).await;
    assert_eq!(res.ok()["summary"]["assigned_campuses"], 0);
    assert_eq!(res.ok()["campuses"], json!([]));
    d.w.finish().await;
}

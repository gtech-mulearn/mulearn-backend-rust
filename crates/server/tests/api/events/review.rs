//! The review queue: the admin list, approve, reject and feature, and the
//! campus, mentor and company tiers. No one approves their own event.

use serde_json::{Value, json};

use super::{E, Suite, audited, cleanup, event, link, logged, lone_campus, notices};

const MARK: &str = "rs-w4-review-";

/// The ids a paged list returned, sorted.
fn listed(res: &Value) -> Vec<String> {
    let mut ids: Vec<String> =
        res["data"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect();
    ids.sort();
    ids
}

/// An event's status.
async fn status(pool: &sqlx::MySqlPool, id: &str) -> String {
    sqlx::query_scalar("SELECT status FROM events WHERE id = ?").bind(id).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn admins_review_pending_events_but_never_approve_their_own() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    let mark = format!("{MARK}admin-");
    cleanup(pool, &mark).await;
    let (creator, _) = s.user(50).await;
    let (admin, atok) = s.user(51).await;
    let (bare, btok) = s.user(52).await;
    s.give(&admin, "Admins").await;
    let (school, _, _) = lone_campus(pool, 3).await;
    let pending = [("status", "pending_approval"), ("scope", "campus"), ("scope_org_id", school.as_str())];
    let ev = event(pool, &mark, "Queue", &creator, &pending).await;
    let own = event(pool, &mark, "Own", &admin, &pending).await;

    let queue = format!("{E}/admin/?search={mark}&perPage=100");
    assert_eq!(s.t.get(&queue, Some(&btok)).await.status.as_u16(), 403);
    let mut both = vec![ev.clone(), own.clone()];
    both.sort();
    assert_eq!(listed(s.t.get(&queue, Some(&atok)).await.ok()), both);
    assert_eq!(listed(s.t.get(&format!("{queue}&status=published"), Some(&atok)).await.ok()), Vec::<String>::new());

    let approve = |id: &str| format!("{E}/admin/{id}/approve/");
    let refused = s.t.json("POST", &approve(&own), Some(&atok), &json!({})).await;
    assert_eq!(
        (refused.status.as_u16(), refused.general()),
        (403, Some("You cannot approve your own event submission."))
    );
    assert_eq!(s.t.json("POST", &approve(&ev), Some(&btok), &json!({})).await.status.as_u16(), 403);
    let res = s.t.json("POST", &approve(&ev), Some(&atok), &json!({})).await;
    assert_eq!(
        (res.ok(), res.general()),
        (&json!({"id": ev, "status": "published"}), Some("Event approved: pending_approval → published."))
    );
    s.t.json("POST", &approve(&ev), Some(&atok), &json!({}))
        .await
        .assert_bad("Event is not in a pending state (current: published).");
    assert_eq!(
        logged(pool, &ev).await,
        [json!({"action": "EVENT_APPROVED", "changes": {"Status": {"from": "pending_approval", "to": "published"}}})]
    );
    assert_eq!(audited(pool, &ev).await, ["EVENT_REVIEW"]);

    // Nor at the company tier, where an Admin answers for the owners.
    let company = [
        ("status", "pending_mentor_approval"),
        ("organiser_type", "company"),
        ("scope", "campus"),
        ("scope_org_id", school.as_str()),
    ];
    let own_company = event(pool, &mark, "Co", &admin, &company).await;
    let refused = s.t.json("POST", &format!("{E}/company/{own_company}/approve/"), Some(&atok), &json!({})).await;
    assert_eq!(
        (refused.status.as_u16(), refused.general()),
        (403, Some("You cannot approve your own event submission."))
    );
    assert_eq!(status(pool, &own_company).await, "pending_mentor_approval");

    // An Admin may reject their own event, with a reason.
    let reject = format!("{E}/admin/{own}/reject/");
    s.t.json("POST", &reject, Some(&atok), &json!({"reason": "  "}))
        .await
        .assert_bad("A rejection reason is required.");
    let res = s.t.json("POST", &reject, Some(&atok), &json!({"reason": " Dates clash "})).await;
    assert_eq!(
        (res.ok(), res.general()),
        (
            &json!({"id": own, "status": "rejected", "reason": "Dates clash"}),
            Some("Event rejected (was: pending_approval).")
        )
    );
    assert_eq!(
        logged(pool, &own).await,
        [json!({"action": "EVENT_REJECTED", "changes": {"Status": {"from": "pending_approval", "to": "rejected"}},
                "details": {"reason": "Dates clash"}})]
    );

    // A creator who is told of the rejection: not the Admin who rejected their own.
    let third = event(pool, &mark, "Third", &creator, &pending).await;
    s.t.json("POST", &format!("{E}/admin/{third}/reject/"), Some(&atok), &json!({"reason": "No"})).await.ok();
    let text = format!("Your event \"{mark}Third\" was rejected by the admin. Reason: No");
    assert_eq!(
        notices(pool, &third).await,
        [(creator.id.clone(), "EVENT_REJECTED".to_owned(), "Event Rejected".to_owned(), text)]
    );
    assert_eq!(notices(pool, &own).await, Vec::new());

    // Featuring toggles, or takes the value sent.
    let feature = format!("{E}/admin/{ev}/feature/");
    assert_eq!(s.t.json("PATCH", &feature, Some(&btok), &json!({})).await.status.as_u16(), 403);
    let res = s.t.json("PATCH", &feature, Some(&atok), &json!({})).await;
    assert_eq!((res.ok(), res.general()), (&json!({"id": ev, "is_featured": true}), Some("Event has been featured.")));
    let res = s.t.json("PATCH", &feature, Some(&atok), &json!({"is_featured": false})).await;
    assert_eq!(
        (res.ok(), res.general()),
        (&json!({"id": ev, "is_featured": false}), Some("Event has been unfeatured."))
    );
    s.t.json("PATCH", &feature, Some(&atok), &json!({"is_featured": "false"})).await.ok();
    let actions: Vec<Value> = logged(pool, &ev).await.iter().map(|l| l["action"].clone()).collect();
    assert_eq!(actions.len(), 3, "an unchanged flag logs nothing: {actions:?}");
    assert_eq!(audited(pool, &ev).await, ["EVENT_REVIEW", "EVENT_UPDATE", "EVENT_UPDATE"]);

    cleanup(pool, &mark).await;
    s.take_all(&[&creator, &admin, &bare]).await;
}

#[tokio::test]
async fn campus_leads_review_the_events_of_their_campus() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    let mark = format!("{MARK}campus-");
    cleanup(pool, &mark).await;
    let (creator, _) = s.user(53).await;
    let (lead, ltok) = s.user(54).await;
    let (far, ftok) = s.user(55).await;
    let (bare, btok) = s.user(56).await;
    let (school, _, _) = lone_campus(pool, 4).await;
    s.give(&lead, "Campus Lead").await;
    link(pool, &lead, &school).await;
    s.give(&far, "Campus Lead").await;
    let pending = [
        ("status", "pending_campus_approval"),
        ("organiser_type", "campus"),
        ("organiser_org_id", school.as_str()),
        ("scope", "campus"),
        ("scope_org_id", school.as_str()),
    ];
    let ev = event(pool, &mark, "Fest", &creator, &pending).await;
    let own = event(pool, &mark, "Own", &lead, &pending).await;
    let other = event(pool, &mark, "Other", &creator, &pending).await;

    let at = |tier: &str, id: &str, verb: &str| format!("{E}/{tier}/{id}/{verb}/");
    s.t.json("POST", &at("campus", &ev, "approve"), Some(&btok), &json!({}))
        .await
        .assert_bad("Campus lead or enabler role required.");
    s.t.json("POST", &at("campus", &ev, "approve"), Some(&ftok), &json!({}))
        .await
        .assert_bad("You are not authorized to approve events for this campus.");
    let refused = s.t.json("POST", &at("campus", &own, "approve"), Some(&ltok), &json!({})).await;
    assert_eq!(
        (refused.status.as_u16(), refused.general()),
        (403, Some("You cannot approve your own event submission."))
    );
    let res = s.t.json("POST", &at("campus", &ev, "approve"), Some(&ltok), &json!({})).await;
    assert_eq!((res.ok(), res.general()), (&json!({}), Some("Event approved successfully.")));
    assert_eq!(status(pool, &ev).await, "published");
    s.t.json("POST", &at("campus", &ev, "approve"), Some(&ltok), &json!({}))
        .await
        .assert_bad("Event is not pending campus approval.");
    assert_eq!(audited(pool, &ev).await, ["EVENT_REVIEW"]);

    s.t.json("POST", &at("campus", &other, "reject"), Some(&ltok), &json!({}))
        .await
        .assert_bad("A rejection reason is required.");
    let res = s.t.json("POST", &at("campus", &other, "reject"), Some(&ltok), &json!({"reason": "Clash"})).await;
    assert_eq!((res.ok(), res.general()), (&json!({}), Some("Event rejected successfully.")));
    assert_eq!(status(pool, &other).await, "rejected");
    let text = format!("Your event \"{mark}Other\" was rejected by the campus lead. Reason: Clash");
    let told: Vec<_> = notices(pool, &other).await.into_iter().filter(|n| n.1 == "EVENT_REJECTED").collect();
    assert_eq!(told, [(creator.id.clone(), "EVENT_REJECTED".to_owned(), "Event Rejected".to_owned(), text)]);

    // The other tiers: a mentor title, a company event and its owners.
    s.t.json("POST", &at("mentor", &own, "approve"), Some(&ltok), &json!({})).await.assert_bad("Mentor role required.");
    s.t.json("POST", &at("mentor", &own, "reject"), Some(&ltok), &json!({"reason": "x"}))
        .await
        .assert_bad("Mentor role required.");
    s.t.json("POST", &at("company", &own, "approve"), Some(&ltok), &json!({}))
        .await
        .assert_bad("This event is not a company event.");
    sqlx::query("UPDATE events SET organiser_type = 'company', status = 'pending_mentor_approval' WHERE id = ?")
        .bind(&own)
        .execute(pool)
        .await
        .unwrap();
    s.t.json("POST", &at("company", &own, "approve"), Some(&btok), &json!({}))
        .await
        .assert_bad("You are not authorized to approve events for this company.");
    s.t.json("POST", &at("company", &own, "reject"), Some(&btok), &json!({"reason": "x"}))
        .await
        .assert_bad("You are not authorized to reject events for this company.");

    cleanup(pool, &mark).await;
    s.take_all(&[&creator, &lead, &far, &bare]).await;
}

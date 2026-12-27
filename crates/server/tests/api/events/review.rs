//! The review queue: the admin list, approve, reject and feature, and the
//! campus, mentor and company tiers. No one approves their own event (HTTP 400,
//! `statusCode` 403, Django's company-tier answer).

use serde_json::{Value, json};

use super::{E, Suite, audited, cleanup, event, group, link, logged, lone_campus, notices};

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

/// The audit rows about an event, every column Django sets, by action.
async fn reviewed(pool: &sqlx::MySqlPool, id: &str) -> Vec<Value> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT CAST(JSON_OBJECT('action', CAST(action_type AS CHAR), 'actor', actor_user_id, 'subject', subject_user_id,
                 'ig', ig_id, 'entity', entity_name, 'old', old_data, 'new', new_data, 'remarks', remarks) AS CHAR)
         FROM system_action_log WHERE entity_id = ? ORDER BY action_type",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .unwrap();
    rows.iter().map(|r| serde_json::from_str(r).unwrap()).collect()
}

/// Django's audit row for a decision by `by` on an event `of` created, from
/// one status to another (`remarks`: the reject reason).
fn decided(action: &str, by: &str, of: &str, (from, to): (&str, &str), remarks: Option<&str>) -> Value {
    json!({"action": action, "actor": by, "subject": of, "ig": null, "entity": "events",
           "old": {"status": from}, "new": {"status": to}, "remarks": remarks})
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
        (refused.status.as_u16(), refused.json["statusCode"].as_u64(), refused.general()),
        (400, Some(403), Some("You cannot approve your own event submission."))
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
    assert!(audited(pool, &ev).await.is_empty(), "the admin tier writes no audit row");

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
        (refused.status.as_u16(), refused.json["statusCode"].as_u64(), refused.general()),
        (400, Some(403), Some("You cannot approve your own event submission."))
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
    assert!(audited(pool, &own).await.is_empty(), "the admin tier writes no audit row");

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
    assert_eq!(audited(pool, &ev).await, ["EVENT_UPDATE", "EVENT_UPDATE"]);

    cleanup(pool, &mark).await;
    s.take_all(&[&creator, &admin, &bare]).await;
}

#[tokio::test]
async fn admins_decide_company_and_campus_events() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    let mark = format!("{MARK}company-");
    cleanup(pool, &mark).await;
    let (creator, _) = s.user(59).await;
    let (admin, atok) = s.user(73).await;
    s.give(&admin, "Admins").await;
    let (school, _, _) = lone_campus(pool, 3).await;
    let company = [
        ("status", "pending_mentor_approval"),
        ("organiser_type", "company"),
        ("scope", "campus"),
        ("scope_org_id", school.as_str()),
    ];
    let (co_ok, co_no) =
        (event(pool, &mark, "CoOk", &creator, &company).await, event(pool, &mark, "CoNo", &creator, &company).await);
    let res = s.t.json("POST", &format!("{E}/company/{co_ok}/approve/"), Some(&atok), &json!({})).await;
    assert_eq!(res.general(), Some("Event approved successfully."));
    let res =
        s.t.json("POST", &format!("{E}/company/{co_no}/reject/"), Some(&atok), &json!({"reason": " Full "})).await;
    assert_eq!(res.general(), Some("Event rejected successfully."));
    let flow = ("pending_mentor_approval", "pending_approval");
    assert_eq!(reviewed(pool, &co_ok).await, [decided("COMPANY_EVENT_APPROVE", &admin.id, &creator.id, flow, None)]);
    let flow = ("pending_mentor_approval", "rejected");
    assert_eq!(
        reviewed(pool, &co_no).await,
        [decided("COMPANY_EVENT_REJECT", &admin.id, &creator.id, flow, Some("Full"))]
    );

    // An Admin also decides for any campus (`event.review`), linked or not.
    let campus = [
        ("status", "pending_campus_approval"),
        ("organiser_type", "campus"),
        ("organiser_org_id", school.as_str()),
        ("scope", "campus"),
        ("scope_org_id", school.as_str()),
    ];
    let fest = event(pool, &mark, "Fest", &creator, &campus).await;
    let res = s.t.json("POST", &format!("{E}/campus/{fest}/approve/"), Some(&atok), &json!({})).await;
    assert_eq!(res.general(), Some("Event approved successfully."));
    assert_eq!(status(pool, &fest).await, "published");

    cleanup(pool, &mark).await;
    s.take_all(&[&creator, &admin]).await;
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
        (refused.status.as_u16(), refused.json["statusCode"].as_u64(), refused.general()),
        (400, Some(403), Some("You cannot approve your own event submission."))
    );
    let res = s.t.json("POST", &at("campus", &ev, "approve"), Some(&ltok), &json!({})).await;
    assert_eq!((res.ok(), res.general()), (&json!({}), Some("Event approved successfully.")));
    assert_eq!(status(pool, &ev).await, "published");
    s.t.json("POST", &at("campus", &ev, "approve"), Some(&ltok), &json!({}))
        .await
        .assert_bad("Event is not pending campus approval.");
    let flow = ("pending_campus_approval", "published");
    assert_eq!(reviewed(pool, &ev).await, [decided("CAMPUS_EVENT_APPROVE", &lead.id, &creator.id, flow, None)]);

    s.t.json("POST", &at("campus", &other, "reject"), Some(&ltok), &json!({}))
        .await
        .assert_bad("A rejection reason is required.");
    let res = s.t.json("POST", &at("campus", &other, "reject"), Some(&ltok), &json!({"reason": "Clash"})).await;
    assert_eq!((res.ok(), res.general()), (&json!({}), Some("Event rejected successfully.")));
    assert_eq!(status(pool, &other).await, "rejected");
    let text = format!("Your event \"{mark}Other\" was rejected by the campus lead. Reason: Clash");
    let told: Vec<_> = notices(pool, &other).await.into_iter().filter(|n| n.1 == "EVENT_REJECTED").collect();
    assert_eq!(told, [(creator.id.clone(), "EVENT_REJECTED".to_owned(), "Event Rejected".to_owned(), text)]);
    let flow = ("pending_campus_approval", "rejected");
    assert_eq!(
        reviewed(pool, &other).await,
        [decided("CAMPUS_EVENT_REJECT", &lead.id, &creator.id, flow, Some("Clash"))]
    );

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

/// The mentor rows of [`mentors_review_the_events_of_their_group`], by id.
const MENTOR_ROWS: [(&str, &str); 4] = [
    ("user_ig_link", "rs-w4-review-mentor-ig"),
    ("mentor_scope_grant", "rs-w4-review-mentor-grant"),
    ("user_mentor", "rs-w4-review-mentor-profile"),
    ("mentor_application", "rs-w4-review-mentor-app"),
];

/// Makes `user` an active IG mentor of `ig`: an approved application, an
/// active profile and IG_MENTOR grant, and a MENTOR link to the group.
async fn make_mentor(pool: &sqlx::MySqlPool, user: &str, ig: &str) {
    forget_mentor(pool).await;
    for (sql, binds) in [
        (
            "INSERT INTO mentor_application (id, user_id, mentor_tier, status, created_by_id, updated_by_id, created_at,
                                             updated_at)
             VALUES ('rs-w4-review-mentor-app', ?, 'IG_MENTOR', 'APPROVED', ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
            vec![user, user, user],
        ),
        (
            "INSERT INTO user_mentor (id, user_id, updated_by, created_by, mentor_tier, status, is_active)
             VALUES ('rs-w4-review-mentor-profile', ?, ?, ?, 'IG_MENTOR', 'APPROVED', 1)",
            vec![user, user, user],
        ),
        (
            "INSERT INTO mentor_scope_grant (id, mentor_id, scope_type, is_active, granted_by, granted_at, application_id)
             VALUES ('rs-w4-review-mentor-grant', 'rs-w4-review-mentor-profile', 'IG_MENTOR', 1, ?, UTC_TIMESTAMP(),
                     'rs-w4-review-mentor-app')",
            vec![user],
        ),
        (
            "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active)
             VALUES ('rs-w4-review-mentor-ig', ?, ?, ?, UTC_TIMESTAMP(), 'MENTOR', 1)",
            vec![user, ig, user],
        ),
    ] {
        let q = binds.into_iter().fold(sqlx::query(sql), sqlx::query::Query::bind);
        q.execute(pool).await.unwrap();
    }
}

/// Removes the rows of [`make_mentor`].
async fn forget_mentor(pool: &sqlx::MySqlPool) {
    for (table, id) in MENTOR_ROWS {
        let sql = format!("DELETE FROM {table} WHERE id = ?");
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id).execute(pool).await.unwrap();
    }
}

#[tokio::test]
async fn mentors_review_the_events_of_their_group() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    let mark = format!("{MARK}mentor-");
    cleanup(pool, &mark).await;
    let (creator, _) = s.user(57).await;
    let (mentor, mtok) = s.user(58).await;
    let (ig, _, _) = group(pool, 3).await;
    s.give(&mentor, "Mentor").await;
    make_mentor(pool, &mentor.id, &ig).await;
    let pending =
        [("status", "pending_mentor_approval"), ("organiser_type", "global_ig"), ("organiser_ig_id", ig.as_str())];
    let (ok, no) =
        (event(pool, &mark, "Ok", &creator, &pending).await, event(pool, &mark, "No", &creator, &pending).await);

    let res = s.t.json("POST", &format!("{E}/mentor/{ok}/approve/"), Some(&mtok), &json!({})).await;
    assert_eq!((res.ok(), res.general()), (&json!({}), Some("Event approved successfully.")));
    assert_eq!(status(pool, &ok).await, "pending_approval");
    let flow = ("pending_mentor_approval", "pending_approval");
    assert_eq!(reviewed(pool, &ok).await, [decided("IG_EVENT_APPROVE", &mentor.id, &creator.id, flow, None)]);

    let res =
        s.t.json("POST", &format!("{E}/mentor/{no}/reject/"), Some(&mtok), &json!({"reason": " Off topic "})).await;
    assert_eq!((res.ok(), res.general()), (&json!({}), Some("Event rejected successfully.")));
    assert_eq!(status(pool, &no).await, "rejected");
    let flow = ("pending_mentor_approval", "rejected");
    assert_eq!(
        reviewed(pool, &no).await,
        [decided("IG_EVENT_REJECT", &mentor.id, &creator.id, flow, Some("Off topic"))]
    );

    forget_mentor(pool).await;
    cleanup(pool, &mark).await;
    s.take_all(&[&creator, &mentor]).await;
}

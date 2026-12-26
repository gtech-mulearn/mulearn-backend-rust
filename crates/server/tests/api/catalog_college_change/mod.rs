//! `PATCH dashboard/college/change-college/`: DRF's field errors, a move
//! waiting for the new campus (ADR 0028), department-only changes, a first
//! college, a cancelled transfer, campus role holders, two changes at once
//! and the user lock. The graduation year is in [`year`].

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{Fixture, TestApp, at_once, grant, pick, token};

mod year;

const PATH: &str = "dashboard/college/change-college/";
const WAITS: &str = ". It waits for the campus to approve it.";
const CAMPUS_ROLE: &str = "Your campus role belongs to your current college. Ask an Admin to change it.";

/// Campus roles, as SQL on role `r`.
const CAMPUS_ROLES: &str = "(r.title IN ('Campus Lead', 'Lead Enabler', 'Enabler') OR r.title LIKE '% CampusIGLead'
    OR r.title LIKE '% CampusIGCoLead' OR r.title LIKE '% CampusLead')";

/// A user the seed gave no organisation link and no campus role. Rows these
/// tests write are created by the user, and the seed has none, so they never
/// shift which user an offset names.
async fn newcomer(pool: &MySqlPool, offset: u32) -> Fixture {
    let filter = format!(
        "u.suspended_at IS NULL AND u.suspended_by IS NULL
         AND NOT EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                         WHERE l.user_id = u.id AND (o.org_type <> 'College' OR l.created_by <> u.id))
         AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                         WHERE rl.user_id = u.id AND rl.created_by <> u.id AND {CAMPUS_ROLES})"
    );
    let user = pick(pool, &filter, offset).await;
    reset(pool, &user).await;
    user
}

/// Two colleges and two departments, as `(id, title)`.
async fn places(pool: &MySqlPool) -> ([(String, String); 2], [(String, String); 2]) {
    let colleges: Vec<(String, String)> =
        sqlx::query_as("SELECT id, title FROM organization WHERE org_type = 'College' ORDER BY id LIMIT 2")
            .fetch_all(pool)
            .await
            .unwrap();
    let departments: Vec<(String, String)> =
        sqlx::query_as("SELECT id, title FROM department ORDER BY id LIMIT 2").fetch_all(pool).await.unwrap();
    let pair = |v: Vec<(String, String)>| -> [(String, String); 2] { v.try_into().unwrap() };
    (pair(colleges), pair(departments))
}

/// The user's college memberships: `(org_id, verified, department_id)`.
async fn memberships(pool: &MySqlPool, user: &Fixture) -> Vec<(String, bool, Option<String>)> {
    sqlx::query_as(
        "SELECT l.org_id, l.verified, l.department_id FROM user_organization_link l
         JOIN organization o ON o.id = l.org_id WHERE l.user_id = ? AND o.org_type = 'College' ORDER BY l.created_at",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The ids of the user's memberships.
async fn link_ids(pool: &MySqlPool, user: &Fixture) -> Vec<String> {
    sqlx::query_scalar("SELECT id FROM user_organization_link WHERE user_id = ? ORDER BY id")
        .bind(&user.id)
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn add(pool: &MySqlPool, user: &Fixture, org: &str, department: Option<&str>, verified: bool, days_ago: i64) {
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, department_id, verified, is_alumni, created_by, created_at)
         VALUES (UUID(), ?, ?, ?, ?, 0, ?, UTC_TIMESTAMP() - INTERVAL ? DAY)",
    )
    .bind(&user.id)
    .bind(org)
    .bind(department)
    .bind(verified)
    .bind(&user.id)
    .bind(days_ago)
    .execute(pool)
    .await
    .unwrap();
}

/// Removes the college memberships a test gave the user.
async fn cleanup(pool: &MySqlPool, user: &Fixture) {
    sqlx::query(
        "DELETE l FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         WHERE l.user_id = ? AND o.org_type = 'College'",
    )
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// Removes everything a test gave the user, including what a failed run left.
async fn reset(pool: &MySqlPool, user: &Fixture) {
    cleanup(pool, user).await;
    let sql = format!(
        "DELETE rl FROM user_role_link rl JOIN role r ON r.id = rl.role_id
         WHERE rl.user_id = ? AND rl.created_by = rl.user_id AND {CAMPUS_ROLES}"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&user.id).execute(pool).await.unwrap();
}

/// A 400 whose message is DRF's field errors after Django's empty
/// `general` list (`CustomResponse(message=serializer.errors)`).
#[track_caller]
fn fields(res: &crate::common::Res, want: &Value) {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    let mut message = json!({"general": []});
    message.as_object_mut().unwrap().extend(want.as_object().unwrap().clone());
    assert_eq!(res.json["message"], message);
}

#[tokio::test]
async fn fields_fail_like_drf() {
    let Some(t) = TestApp::start().await else { return };
    let user = newcomer(&t.pool, 40).await;
    let tok = token(&user);
    let ([(a, _), _], _) = places(&t.pool).await;
    let send = |body: Value| {
        let (t, tok) = (&t, &tok);
        async move { t.json("PATCH", PATH, Some(tok), &body).await }
    };
    fields(&send(json!({})).await, &json!({"org_id": ["This field is required."]}));
    fields(&send(json!({"org_id": "  "})).await, &json!({"org_id": ["This field may not be blank."]}));
    fields(&send(json!({"org_id": null})).await, &json!({"org_id": ["This field may not be null."]}));
    fields(
        &send(json!({"org_id": "x".repeat(37)})).await,
        &json!({"org_id": ["Ensure this field has no more than 36 characters."]}),
    );
    fields(
        &send(json!({"org_id": "nope", "department_id": "nope"})).await,
        &json!({"org_id": ["Invalid organization ID provided"], "department_id": ["Invalid department ID provided"]}),
    );
    fields(
        &send(json!({"org_id": a, "department_id": ""})).await,
        &json!({"department_id": ["This field may not be blank."]}),
    );
    fields(
        &send(json!([1])).await,
        &json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]}),
    );
    fields(&send(Value::Null).await, &json!({"non_field_errors": ["No data provided"]}));
    // A community, not a college.
    let community: String =
        sqlx::query_scalar("SELECT id FROM organization WHERE org_type <> 'College' ORDER BY id LIMIT 1")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    fields(&send(json!({"org_id": community})).await, &json!({"org_id": ["Invalid organization ID provided"]}));
    let refused = t.json("PATCH", PATH, Some("bad"), &json!({"org_id": a})).await;
    assert_eq!((refused.status, refused.json["statusCode"].clone()), (StatusCode::FORBIDDEN, json!(1000)));
    assert!(memberships(&t.pool, &user).await.is_empty(), "nothing was written");
}

#[tokio::test]
async fn a_move_waits_for_the_new_campus() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let user = newcomer(pool, 41).await;
    let tok = token(&user);
    let ([(a, _), (b, b_title)], [(d1, d1_title), (d2, d2_title)]) = places(pool).await;
    cleanup(pool, &user).await;
    // The newest membership moves as a new row; the older extra one goes.
    add(pool, &user, &a, Some(&d1), true, 1).await;
    add(pool, &user, &a, None, false, 2).await;
    sqlx::query("UPDATE user_organization_link SET graduation_year = '2027' WHERE user_id = ? AND verified = 1")
        .bind(&user.id)
        .execute(pool)
        .await
        .unwrap();
    let old = link_ids(pool, &user).await;
    let res = t.json("PATCH", PATH, Some(&tok), &json!({"org_id": b})).await;
    assert_eq!(
        res.general(),
        Some(format!("College updated successfully to {b_title}. Department remains {d1_title}{WAITS}").as_str())
    );
    let want = json!({"org_id": b, "org_title": b_title, "department_id": d1, "department_title": d1_title,
                      "action": "updated", "verified": false});
    assert_eq!(res.ok(), &want);
    assert_eq!(memberships(pool, &user).await, [(b.clone(), false, Some(d1.clone()))]);
    let new = link_ids(pool, &user).await;
    assert!(new.iter().all(|id| !old.contains(id)), "an approval of the old row cannot land on the new one");
    let carried: (Option<String>, Option<bool>) =
        sqlx::query_as("SELECT graduation_year, is_alumni FROM user_organization_link WHERE user_id = ?")
            .bind(&user.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(carried, (Some("2027".to_owned()), Some(false)));

    // The campus approves; a department change keeps the approval.
    sqlx::query("UPDATE user_organization_link SET verified = 1 WHERE user_id = ?")
        .bind(&user.id)
        .execute(pool)
        .await
        .unwrap();
    let res = t.json("PATCH", PATH, Some(&tok), &json!({"org_id": b, "department_id": d2})).await;
    assert_eq!(
        res.general(),
        Some(format!("College updated successfully to {b_title}. Department updated to {d2_title}").as_str())
    );
    assert_eq!(res.ok()["verified"], true);
    assert_eq!(memberships(pool, &user).await, [(b.clone(), true, Some(d2.clone()))]);

    // A form body; an empty department is null and keeps the department.
    let res = t.form("PATCH", PATH, Some(&tok), &format!("org_id={a}&department_id=")).await;
    assert_eq!(res.ok()["verified"], false);
    assert_eq!(res.ok()["department_id"], d2.as_str());
    assert_eq!(memberships(pool, &user).await, [(a.clone(), false, Some(d2.clone()))]);
    cleanup(pool, &user).await;
}

#[tokio::test]
async fn a_first_college_waits_too() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let user = newcomer(pool, 42).await;
    let ([(a, a_title), _], [(d1, d1_title), _]) = places(pool).await;
    cleanup(pool, &user).await;
    let res = t.json("PATCH", PATH, Some(&token(&user)), &json!({"org_id": a, "department_id": d1})).await;
    assert_eq!(
        res.general(),
        Some(format!("College linked successfully to {a_title}. Department set to {d1_title}{WAITS}").as_str())
    );
    assert_eq!(res.ok()["action"], "created");
    let keys: Vec<&String> = res.ok().as_object().unwrap().keys().collect();
    assert_eq!(keys, ["org_id", "org_title", "department_id", "department_title", "action", "verified"]);
    assert_eq!(memberships(pool, &user).await, [(a.clone(), false, Some(d1.clone()))]);
    let creator: String = sqlx::query_scalar("SELECT created_by FROM user_organization_link WHERE user_id = ?")
        .bind(&user.id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(creator, user.id);
    cleanup(pool, &user).await;
}

#[tokio::test]
async fn cancelling_a_transfer_keeps_the_approval() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let user = newcomer(pool, 45).await;
    let ([(a, a_title), (b, _)], [(d1, d1_title), _]) = places(pool).await;
    add(pool, &user, &a, Some(&d1), true, 2).await;
    add(pool, &user, &b, None, false, 1).await;
    let kept: String = sqlx::query_scalar("SELECT id FROM user_organization_link WHERE user_id = ? AND org_id = ?")
        .bind(&user.id)
        .bind(&a)
        .fetch_one(pool)
        .await
        .unwrap();
    let res = t.json("PATCH", PATH, Some(&token(&user)), &json!({"org_id": a})).await;
    assert_eq!(
        res.general(),
        Some(format!("College updated successfully to {a_title}. Department remains {d1_title}").as_str())
    );
    assert_eq!(res.ok()["verified"], true);
    assert_eq!(memberships(pool, &user).await, [(a.clone(), true, Some(d1.clone()))]);
    assert_eq!(link_ids(pool, &user).await, [kept]);
    cleanup(pool, &user).await;
}

#[tokio::test]
async fn campus_role_holders_cannot_move() {
    let Some(pending) = crate::common::Pending::new(&[]).await else { return };
    let core = pending.core().await;
    let t = pending.start().await;
    let pool = &t.pool;
    let user = newcomer(pool, 43).await;
    let tok = token(&user);
    let ([(a, _), (b, _)], [(d1, _), _]) = places(pool).await;
    cleanup(pool, &user).await;
    add(pool, &user, &a, None, true, 1).await;
    for (title, verified, refused) in
        [("Campus Lead", true, true), ("WEBDEV CampusIGCoLead", true, true), ("Lead Enabler", false, false)]
    {
        grant(pool, &user, title, verified, true).await;
        core.permissions.invalidate(&user.id).await;
        let res = t.json("PATCH", PATH, Some(&tok), &json!({"org_id": b})).await;
        if refused {
            res.assert_bad(CAMPUS_ROLE);
            assert_eq!(memberships(pool, &user).await, [(a.clone(), true, None)], "{title}");
            // The department may still change.
            let same = t.json("PATCH", PATH, Some(&tok), &json!({"org_id": a, "department_id": d1})).await;
            assert_eq!(same.ok()["verified"], true, "{title}");
        } else {
            assert_eq!(res.ok()["org_id"], b.as_str(), "an unverified role does not count");
        }
        reset(pool, &user).await;
        core.permissions.invalidate(&user.id).await;
        add(pool, &user, &a, None, true, 1).await;
    }

    grant(pool, &user, "Campus Lead", true, true).await;
    core.permissions.invalidate(&user.id).await;
    // A pending transfer may be cancelled, never completed.
    add(pool, &user, &b, None, false, 0).await;
    t.json("PATCH", PATH, Some(&tok), &json!({"org_id": b})).await.assert_bad(CAMPUS_ROLE);
    assert_eq!(memberships(pool, &user).await.len(), 2);
    let res = t.json("PATCH", PATH, Some(&tok), &json!({"org_id": a})).await;
    assert_eq!(res.ok()["verified"], true);
    assert_eq!(memberships(pool, &user).await, [(a.clone(), true, None)]);
    // With no college, a campus role cannot pick one.
    cleanup(pool, &user).await;
    t.json("PATCH", PATH, Some(&tok), &json!({"org_id": a})).await.assert_bad(CAMPUS_ROLE);
    assert_eq!(memberships(pool, &user).await, [], "nothing was written");
    reset(pool, &user).await;
    core.permissions.invalidate(&user.id).await;
}

#[tokio::test]
async fn two_changes_at_once_leave_one_membership() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let user = newcomer(pool, 44).await;
    let tok = token(&user);
    let ([(a, _), (b, _)], _) = places(pool).await;
    for _ in 0..5 {
        cleanup(pool, &user).await;
        let (to_a, to_b) = (json!({"org_id": a}), json!({"org_id": b}));
        let (one, two) =
            tokio::join!(t.json("PATCH", PATH, Some(&tok), &to_a), t.json("PATCH", PATH, Some(&tok), &to_b));
        let mut actions = [one.ok()["action"].clone(), two.ok()["action"].clone()];
        actions.sort_by_key(ToString::to_string);
        assert_eq!(actions, [json!("created"), json!("updated")]);
        assert_eq!(memberships(pool, &user).await.len(), 1);
    }
    cleanup(pool, &user).await;
}

/// Users changing college at once never deadlock: six without a college add
/// one, then all swap. The memberships are read without locks (the user row
/// lock already orders one user's changes), so no index gap and no college or
/// department row another user needs is held.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn users_changing_at_once_do_not_deadlock() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let mut users = Vec::new();
    for offset in 47..53 {
        users.push(newcomer(pool, offset).await);
    }
    let ([(a, _), (b, _)], [(d1, _), (d2, _)]) = places(pool).await;
    let change = |i: usize, swap: bool| {
        let (org, dept) = if i.is_multiple_of(2) == swap { (&b, &d2) } else { (&a, &d1) };
        json!({"org_id": org, "department_id": dept})
    };
    for round in 0..5 {
        for user in &users {
            cleanup(pool, user).await;
        }
        for swap in [false, true] {
            let requests = users.iter().enumerate().map(|(i, u)| (token(u), change(i, swap))).collect();
            let statuses = at_once(&t, "PATCH", PATH, requests).await;
            assert!(statuses.iter().all(|s| *s == StatusCode::OK), "round {round}, swap {swap}: {statuses:?}");
        }
    }
    for user in &users {
        cleanup(pool, user).await;
    }
}

/// The user lock refuses a suspended or missing user, so a change racing a
/// suspension answers "User not found".
#[tokio::test]
async fn the_user_lock_skips_suspended_and_missing_users() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let suspended: String = sqlx::query_scalar(
        "SELECT id FROM user WHERE suspended_at IS NOT NULL OR suspended_by IS NOT NULL ORDER BY id LIMIT 1",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let active = pick(pool, "u.suspended_at IS NULL AND u.suspended_by IS NULL", 46).await;
    let mut tx = pool.begin().await.unwrap();
    assert!(!platform::db::lock_user(&mut tx, &suspended).await.unwrap().is_active());
    assert!(!platform::db::lock_user(&mut tx, "no-such-user").await.unwrap().is_active());
    assert!(platform::db::lock_user(&mut tx, &active.id).await.unwrap().is_active());
    tx.rollback().await.unwrap();
}

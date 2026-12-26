//! KKEM's reads behind the partner key: `users/`, `users/{muid}/` and
//! `hackathon-stats/`.

use axum::body::Body;
use integrations::kkem::BAD_HEADER;
use integrations::kkem::bulk::BAD_DATETIME;
use integrations::kkem::partner::{NO_MEMBER, hackathon_figures};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{PARTNER_KEY, app, dwms_id, email, jsid};
use crate::common::{Fixture, Res, TestApp, adding_accounts, drop_account, request, throwaway};

/// `GET path` with `Authorization: <auth>`.
async fn partner_get(t: &TestApp, path: &str, auth: Option<&str>) -> Res {
    let mut req = request("GET", path, None);
    if let Some(a) = auth {
        req = req.header("authorization", a);
    }
    t.call(req.body(Body::empty()).unwrap()).await
}

fn key() -> String {
    format!("Bearer {PARTNER_KEY}")
}

async fn add_link(pool: &MySqlPool, user: &Fixture, value: &str, verified: bool) {
    sqlx::query(
        "INSERT INTO integration_authorization (id, integration_id, user_id, integration_value, verified, additional_field, created_at, updated_at)
         VALUES (UUID(), ?, ?, ?, ?, 'D', UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(dwms_id(pool).await)
    .bind(&user.id)
    .bind(value)
    .bind(verified)
    .execute(pool)
    .await
    .unwrap();
}

/// Two seeded tasks of two IGs: `(task, ig name)` each.
async fn ig_tasks(pool: &MySqlPool) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT t.id, g.id, g.name FROM task_list t JOIN interest_group g ON g.id = t.ig_id
         WHERE t.id = (SELECT MIN(t2.id) FROM task_list t2 WHERE t2.ig_id = g.id)
         ORDER BY g.id LIMIT 2",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn karma(pool: &MySqlPool, user: &Fixture, task: &str, karma: i32, approved: Option<bool>) {
    sqlx::query(
        "INSERT INTO karma_activity_log (id, user_id, karma, task_id, appraiser_approved, updated_by, updated_at, created_by, created_at)
         VALUES (UUID(), ?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(karma)
    .bind(task)
    .bind(approved)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// Member A: a numeric link, a wallet, two IG links and karma logs, one of
/// them not approved. Member B: a link that is not a number, nothing else.
/// C: an unverified link only.
async fn members(t: &TestApp) -> (Fixture, Fixture, Fixture, String, Vec<(String, String, String)>) {
    let (a, b, c) =
        (throwaway(&t.pool, "kkem-pa").await, throwaway(&t.pool, "kkem-pb").await, throwaway(&t.pool, "kkem-pc").await);
    let number = jsid("7");
    add_link(&t.pool, &a, &number, true).await;
    add_link(&t.pool, &b, &format!("DW-{}", &jsid("7")[..10]), true).await;
    add_link(&t.pool, &c, &jsid("7"), false).await;
    sqlx::query(
        "INSERT INTO wallet (id, user_id, karma, coin, created_by, updated_by, created_at, updated_at)
         VALUES (UUID(), ?, 50, 0, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&a.id)
    .bind(&a.id)
    .bind(&a.id)
    .execute(&t.pool)
    .await
    .unwrap();
    let igs = ig_tasks(&t.pool).await;
    // Link order is id order: the second IG's link sorts first.
    let stem = uuid::Uuid::new_v4().to_string();
    for (n, (_, ig, _)) in igs.iter().rev().enumerate() {
        sqlx::query("INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at) VALUES (?, ?, ?, ?, UTC_TIMESTAMP())")
            .bind(format!("{}{n}", &stem[..35]))
            .bind(&a.id)
            .bind(ig)
            .bind(&a.id)
            .execute(&t.pool)
            .await
            .unwrap();
    }
    karma(&t.pool, &a, &igs[0].0, 20, Some(true)).await;
    karma(&t.pool, &a, &igs[0].0, 99, None).await;
    karma(&t.pool, &a, &igs[0].0, 7, Some(false)).await;
    karma(&t.pool, &a, &igs[1].0, 5, Some(true)).await;
    (a, b, c, number, igs)
}

fn find<'a>(list: &'a Value, muid: &str) -> Vec<&'a Value> {
    list.as_array().unwrap().iter().filter(|m| m["mu_id"] == muid).collect()
}

#[tokio::test]
async fn the_partner_key_is_checked_exactly() {
    let Some(t) = app(None).await else { return };
    for auth in [None, Some("Bearer wrong"), Some("Bearer "), Some("Bearer  x"), Some("bearer test-kkem-partner-key")] {
        for path in
            ["integrations/kkem/users/", "integrations/kkem/users/x@mulearn/", "integrations/kkem/hackathon-stats/"]
        {
            partner_get(&t, path, auth).await.assert_bad(BAD_HEADER);
        }
    }
    let folded = format!("Bearer {}", PARTNER_KEY.to_uppercase());
    partner_get(&t, "integrations/kkem/hackathon-stats/", Some(&folded)).await.assert_bad(BAD_HEADER);
    let stats = partner_get(&t, "integrations/kkem/hackathon-stats/", Some(&format!("{} trailing", key()))).await;
    assert_eq!(stats.ok(), &hackathon_figures(), "the key is the text up to the next space");
    assert_eq!(stats.ok()[0]["hackathon"], "GTA CodeStorm");
    assert_eq!(stats.ok().as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn the_member_list_and_one_member_count_approved_karma() {
    let Some(t) = app(None).await else { return };
    let _accounts = adding_accounts().await;
    let (a, b, c, number, igs) = members(&t).await;
    let list = partner_get(&t, "integrations/kkem/users/", Some(&key())).await;
    assert_eq!(list.headers["content-type"], "application/json");
    let list = list.ok().clone();
    let expected_a = json!({
        "mu_id": a.muid, "email": email(&t.pool, &a).await, "jsid": number.parse::<i64>().unwrap(), "total_karma": 50,
        "interest_groups": [{"name": igs[1].2, "karma": 5}, {"name": igs[0].2, "karma": 20}],
    });
    assert_eq!(find(&list, &a.muid), [&expected_a]);
    let expected_b = json!({"mu_id": b.muid, "email": email(&t.pool, &b).await, "jsid": null, "total_karma": 0, "interest_groups": []});
    assert_eq!(find(&list, &b.muid), [&expected_b]);
    assert!(find(&list, &c.muid).is_empty(), "an unverified link is not a member");
    let position = |m: &str| list.as_array().unwrap().iter().position(|x| x["mu_id"] == m).unwrap();
    assert_eq!(position(&a.muid) < position(&b.muid), a.id < b.id, "ordered by user id");

    let one = partner_get(&t, &format!("integrations/kkem/users/{}/", a.muid), Some(&key())).await;
    assert_eq!(one.ok(), &expected_a, "one member counts approved karma only, as the list does");
    partner_get(&t, &format!("integrations/kkem/users/{}/", c.muid), Some(&key())).await.assert_bad(NO_MEMBER);
    for u in [&a, &b, &c] {
        drop_account(&t.pool, u).await;
    }
}

#[tokio::test]
async fn from_datetime_keeps_members_with_recent_karma() {
    let Some(t) = app(None).await else { return };
    let _accounts = adding_accounts().await;
    let (a, b, c, _, _) = members(&t).await;
    let since = (chrono::Utc::now() - chrono::Duration::hours(1)).format("%Y-%m-%dT%H:%M:%S");
    let recent = partner_get(&t, &format!("integrations/kkem/users/?from_datetime={since}"), Some(&key())).await;
    let recent = recent.ok();
    assert_eq!(find(recent, &a.muid).len(), 1);
    assert!(find(recent, &b.muid).is_empty(), "no karma log since");
    let later = (chrono::Utc::now() + chrono::Duration::hours(1)).format("%Y-%m-%dt%H:%M:%S");
    let none =
        partner_get(&t, &format!("integrations/kkem/users/?from_datetime=x&from_datetime={later}"), Some(&key())).await;
    assert!(find(none.ok(), &a.muid).is_empty(), "the last value counts");
    let all = partner_get(&t, "integrations/kkem/users/?from_datetime=", Some(&key())).await;
    assert_eq!(find(all.ok(), &b.muid).len(), 1, "blank is no filter");
    for bad in ["2026-01-05", "2026-01-05%2007:08:09", "2026-02-30T00:00:00", "yesterday"] {
        let res = partner_get(&t, &format!("integrations/kkem/users/?from_datetime={bad}"), Some(&key())).await;
        res.assert_bad(BAD_DATETIME);
    }
    for u in [&a, &b, &c] {
        drop_account(&t.pool, u).await;
    }
}

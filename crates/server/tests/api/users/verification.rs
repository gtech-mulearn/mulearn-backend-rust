//! `verification/`: the role-request queue, its export and its writes.

use std::io::Read;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{U, bare, lock, strip};
use crate::common::{Fixture, TestApp, adding_accounts, admin, drop_account, throwaway, token};

/// Gives `user` a link to role `title`; the link's id. `days_ago` dates it.
async fn request(pool: &MySqlPool, user: &Fixture, title: &str, verified: bool, days_ago: i64) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary)
         SELECT ?, ?, r.id, ?, ?, UTC_TIMESTAMP() - INTERVAL ? DAY, 1, 0 FROM role r WHERE r.title = ?",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(verified)
    .bind(&user.id)
    .bind(days_ago)
    .bind(title)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn audits(pool: &MySqlPool, action: &str, link: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT actor_user_id, CAST(COALESCE(new_data, old_data) AS CHAR) FROM system_action_log
          WHERE action_type = ? AND entity_id = ? ORDER BY created_at, id",
    )
    .bind(action)
    .bind(link)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn forget(pool: &MySqlPool, links: &[&str]) {
    for link in links {
        sqlx::query("DELETE FROM system_action_log WHERE entity_id = ?").bind(link).execute(pool).await.unwrap();
    }
}

fn row<'a>(page: &'a Value, id: &str) -> Option<&'a Value> {
    page["data"].as_array().unwrap().iter().find(|r| r["id"] == json!(id))
}

#[tokio::test]
async fn the_queue_shows_pending_requests_newest_first_with_profiles() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let (enabler, mentor, other) = (bare(&t.pool, 12).await, bare(&t.pool, 13).await, bare(&t.pool, 14).await);
    let older = request(&t.pool, &enabler, "Enabler", false, 2).await;
    let newer = request(&t.pool, &other, "Campus Lead", false, 1).await;
    let mentoring = request(&t.pool, &mentor, "Mentor", false, 0).await;
    request(&t.pool, &enabler, "Lead Enabler", true, 0).await;
    let (org, ig): (String, String) = sqlx::query_as(
        "SELECT (SELECT id FROM organization WHERE org_type = 'College' ORDER BY id LIMIT 1),
                (SELECT g.id FROM interest_group g WHERE NOT EXISTS
                   (SELECT 1 FROM user_ig_link l WHERE l.ig_id = g.id AND l.user_id = ?) ORDER BY g.id LIMIT 1)",
    )
    .bind(&enabler.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, graduation_year, created_by, created_at)
         VALUES (UUID(), ?, ?, 1, '2027', ?, UTC_TIMESTAMP())",
    )
    .bind(&enabler.id)
    .bind(&org)
    .bind(&enabler.id)
    .execute(&t.pool)
    .await
    .unwrap();
    let ig_link = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at) VALUES (?, ?, ?, ?, UTC_TIMESTAMP())",
    )
    .bind(&ig_link)
    .bind(&enabler.id)
    .bind(&ig)
    .bind(&enabler.id)
    .execute(&t.pool)
    .await
    .unwrap();
    let admin = admin(&t.pool).await;
    let tok = token(&admin);

    let res = t.get(&format!("{U}/verification/?role=enabler&perPage=1000"), Some(&tok)).await;
    let page = res.ok();
    assert!(row(page, &mentoring).is_none() && row(page, &newer).is_none(), "the role filter (any case)");
    let shown = row(page, &older).expect("the pending Enabler request");
    let keys: Vec<&str> = shown.as_object().unwrap().keys().map(String::as_str).collect();
    let header: Vec<&str> = users::verification::HEADER.to_vec();
    assert_eq!(keys, header);
    assert_eq!((&shown["verified"], &shown["role_title"]), (&json!(false), &json!("Enabler")));
    assert_eq!(shown["role_profile"]["type"], json!("enabler"));
    let orgs = shown["organizations"].as_array().unwrap();
    assert_eq!((orgs.len(), &orgs[0]["org_id"], &orgs[0]["graduation_year"]), (1, &json!(org), &json!("2027")));
    let ig_name: String =
        sqlx::query_scalar("SELECT name FROM interest_group WHERE id = ?").bind(&ig).fetch_one(&t.pool).await.unwrap();
    let held: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_ig_link WHERE user_id = ?")
        .bind(&enabler.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let groups = shown["interest_groups"].as_array().unwrap();
    assert_eq!(i64::try_from(groups.len()).unwrap(), held, "every interest group of the user");
    assert!(groups.contains(&json!(ig_name)), "{groups:?}");
    let res = t.get(&format!("{U}/verification/?perPage=1000"), Some(&tok)).await;
    let ids: Vec<&str> = res.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    let at = |id: &str| ids.iter().position(|x| *x == id).unwrap();
    assert!(at(&mentoring) < at(&newer) && at(&newer) < at(&older), "newest first");
    assert_eq!(row(res.ok(), &mentoring).unwrap()["role_profile"], json!({"type": "mentor"}));
    assert_eq!(row(res.ok(), &newer).unwrap()["role_profile"], Value::Null);

    let res = t.get(&format!("{U}/verification/csv/?role=Mentor"), Some(&tok)).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["content-encoding"], "gzip");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&res.bytes[..]).read_to_string(&mut text).unwrap();
    let mut lines = text.split("\r\n");
    assert_eq!(lines.next(), Some(header.join(",").as_str()));
    let mine = lines.find(|l| l.starts_with(&mentoring)).expect("the Mentor request");
    // No organisations; the interest groups and the profile as Python writes them.
    assert!(mine.contains(",False,") && mine.contains(",Mentor,[],"), "{mine}");
    assert!(mine.ends_with(",{'type': 'mentor'}"), "{mine}");
    assert!(!text.contains(&older), "the role filter applies to the export");
    let logged: (String, String) = sqlx::query_as(
        "SELECT actor_user_id, CAST(new_data AS CHAR) FROM system_action_log WHERE action_type = 'USER_EXPORT'
          AND entity_id = 'verification/csv/' ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(logged.0, admin.id);
    assert!(logged.1.contains(r#""role": "Mentor""#), "{}", logged.1);
    let res = t.get(&format!("{U}/verification/"), Some(&token(&enabler))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    sqlx::query("DELETE FROM user_ig_link WHERE id = ?").bind(&ig_link).execute(&t.pool).await.unwrap();
    sqlx::query("DELETE FROM system_action_log WHERE action_type = 'USER_EXPORT' AND actor_user_id = ? AND entity_id = 'verification/csv/'")
        .bind(&admin.id)
        .execute(&t.pool)
        .await
        .unwrap();
    for user in [&enabler, &mentor, &other] {
        strip(&t.pool, user).await;
    }
}

#[tokio::test]
async fn each_request_of_one_user_shows_its_own_profile() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let both = bare(&t.pool, 25).await;
    let tok = token(&admin(&t.pool).await);
    let mentoring = request(&t.pool, &both, "Mentor", false, 0).await;
    let pitching = request(&t.pool, &both, "Company", false, 0).await;
    let company = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO company (id, company_user_id, name, description, slug, tax_id) VALUES (?, ?, ?, '', ?, 'T-1')",
    )
    .bind(&company)
    .bind(&both.id)
    .bind(format!("rs-co-{company}"))
    .bind(format!("rs-co-{company}"))
    .execute(&t.pool)
    .await
    .unwrap();
    let res = t.get(&format!("{U}/verification/?perPage=1000"), Some(&tok)).await;
    sqlx::query("DELETE FROM company WHERE id = ?").bind(&company).execute(&t.pool).await.unwrap();
    forget(&t.pool, &[&mentoring, &pitching]).await;
    strip(&t.pool, &both).await;
    // W2-USR-37: the Mentor row never shows the company's profile.
    assert_eq!(row(res.ok(), &mentoring).unwrap()["role_profile"], json!({"type": "mentor"}));
    let pitched = &row(res.ok(), &pitching).unwrap()["role_profile"];
    assert_eq!((&pitched["type"], &pitched["name"]), (&json!("company"), &json!(format!("rs-co-{company}"))));
}

#[tokio::test]
async fn a_request_is_verified_once_and_other_flows_are_refused() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let (asker, mentor) = (bare(&t.pool, 15).await, bare(&t.pool, 16).await);
    let link = request(&t.pool, &asker, "Enabler", false, 0).await;
    let mentoring = request(&t.pool, &mentor, "Mentor", false, 0).await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let path = |id: &str| format!("{U}/verification/{id}/");
    let own: String = sqlx::query_scalar("SELECT id FROM user_role_link WHERE user_id = ? LIMIT 1")
        .bind(&admin.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();

    let res = t.json("PATCH", &path(&link), Some(&token(&asker)), &json!({"verified": true})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = t.json("PATCH", &path(&own), Some(&tok), &json!({"verified": true})).await;
    assert_eq!(
        (res.status, res.general()),
        (StatusCode::FORBIDDEN, Some("You can't change your own roles. Ask another admin."))
    );
    t.json("PATCH", &path(&mentoring), Some(&tok), &json!({"verified": true}))
        .await
        .assert_bad("Mentor roles are approved through mentor applications, not here.");
    let res = t.json("PATCH", &path(&link), Some(&tok), &json!({"verified": "maybe"})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json["message"]["general"][0], json!({"verified": ["Must be a valid boolean."]}));
    t.json("PATCH", &path("no-such-link"), Some(&tok), &json!({"verified": true}))
        .await
        .assert_bad("Role link not found.");
    // The account goes while the write waits for its row: nothing is set or removed (W2-USR-35).
    let _adding = adding_accounts().await;
    let gone = throwaway(&t.pool, "verify").await;
    let theirs = request(&t.pool, &gone, "Enabler", false, 0).await;
    let body = json!({"verified": true});
    let set = t.gone_once_locked(&gone.id, "PATCH", &path(&theirs), Some(&tok), &body).await;
    let removed = t.gone_once_locked(&gone.id, "DELETE", &path(&theirs), Some(&tok), &json!({})).await;
    let left: Vec<bool> = sqlx::query_scalar("SELECT verified FROM user_role_link WHERE id = ?")
        .bind(&theirs)
        .fetch_all(&t.pool)
        .await
        .unwrap();
    strip(&t.pool, &gone).await;
    drop_account(&t.pool, &gone).await;
    set.assert_bad("Role link not found.");
    removed.assert_bad("Role link not found.");
    assert_eq!(left, [false], "the link stays as it was");

    let res = t.json("PATCH", &path(&link), Some(&tok), &json!({"verified": true, "id": "taken-over"})).await;
    let shown = &res.ok()["user_role_link"];
    assert_eq!(
        (&shown["id"], &shown["verified"]),
        (&json!(link), &json!(true)),
        "the id in a body is ignored (W2-USR-4)"
    );
    let verified: bool = sqlx::query_scalar("SELECT verified FROM user_role_link WHERE id = ?")
        .bind(&link)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert!(verified);
    t.json("PATCH", &path(&link), Some(&tok), &json!({"verified": true})).await.ok();
    let logged = audits(&t.pool, "ROLE_LINK_VERIFY", &link).await;
    assert_eq!(logged, [(admin.id.clone(), r#"{"role": "Enabler", "verified": true}"#.to_owned())], "once");

    let res = t.json("DELETE", &path(&link), Some(&tok), &json!({})).await;
    assert_eq!(res.general(), Some("Link deleted successfully"), "{}", res.json);
    t.json("DELETE", &path(&link), Some(&tok), &json!({})).await.assert_bad("Role link not found.");
    let logged = audits(&t.pool, "ROLE_LINK_DELETE", &link).await;
    assert_eq!(logged, [(admin.id.clone(), r#"{"role": "Enabler", "verified": true}"#.to_owned())]);
    assert_eq!(t.get(&path(&mentoring), Some(&tok)).await.status, StatusCode::METHOD_NOT_ALLOWED);
    let res = t.json("PATCH", &format!("{U}/verification/"), Some(&tok), &json!({})).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);

    forget(&t.pool, &[&link, &mentoring]).await;
    for user in [&asker, &mentor] {
        strip(&t.pool, user).await;
    }
}

/// A current membership of `user` in the first team; its id.
async fn member(pool: &MySqlPool, user: &Fixture) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_intern_team_link (id, user_id, team_id, intern_status, is_current, join_date, end_date,
                                            created_by, created_at, updated_by, updated_at)
         SELECT ?, ?, id, 'ACTIVE', 1, CURDATE() - INTERVAL 10 DAY, CURDATE() + INTERVAL 30 DAY, ?, UTC_TIMESTAMP(), ?,
                UTC_TIMESTAMP() FROM intern_teams ORDER BY id LIMIT 1",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn removing_an_intern_role_moves_the_membership() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let (intern, lead) = (bare(&t.pool, 17).await, bare(&t.pool, 18).await);
    let intern_link = request(&t.pool, &intern, "Intern", true, 0).await;
    request(&t.pool, &intern, "Intern Lead", true, 0).await;
    let lead_link = request(&t.pool, &lead, "Intern Lead", true, 0).await;
    request(&t.pool, &lead, "Intern", true, 0).await;
    let spare = request(&t.pool, &lead, "Intern", true, 0).await;
    let (ended, kept) = (member(&t.pool, &intern).await, member(&t.pool, &lead).await);
    let tok = token(&admin(&t.pool).await);
    let state = |id: String| {
        let pool = t.pool.clone();
        async move {
            sqlx::query_as::<_, (String, bool, Option<String>, bool)>(
                "SELECT intern_status, is_current, exit_reason, end_date <= CURDATE() + INTERVAL 1 DAY
                   FROM user_intern_team_link WHERE id = ?",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let history = |id: String| {
        let pool = t.pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT action FROM intern_history WHERE entity_id = ? ORDER BY created_at")
                .bind(id)
                .fetch_all(&pool)
                .await
                .unwrap()
        }
    };
    let titles = |user: String| {
        let pool = t.pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT r.title FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? ORDER BY r.title",
            )
            .bind(user)
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };

    t.json("DELETE", &format!("{U}/verification/{intern_link}/"), Some(&tok), &json!({})).await.ok();
    t.upstream.wait_for_hook(&format!("user-role<|=|>update<|=|>{}", intern.id)).await;
    assert_eq!(
        state(ended.clone()).await,
        ("INACTIVE".to_owned(), false, Some("Intern role removed".to_owned()), true)
    );
    assert_eq!(history(ended.clone()).await, ["DEACTIVATED"]);
    assert_eq!(titles(intern.id.clone()).await, Vec::<String>::new(), "Intern Lead goes with Intern");
    t.json("DELETE", &format!("{U}/verification/{lead_link}/"), Some(&tok), &json!({})).await.ok();
    assert_eq!(state(kept.clone()).await.0, "ACTIVE");
    assert_eq!(history(kept.clone()).await, ["LEAD_REMOVED"]);
    assert_eq!(titles(lead.id.clone()).await, ["Intern", "Intern"]);
    // One of two Intern links goes: the role is still held, the membership stays.
    t.json("DELETE", &format!("{U}/verification/{spare}/"), Some(&tok), &json!({})).await.ok();
    assert_eq!(state(kept.clone()).await.0, "ACTIVE");
    assert_eq!(history(kept.clone()).await, ["LEAD_REMOVED"]);
    assert_eq!(titles(lead.id.clone()).await, ["Intern"]);

    for (user, link) in [(&intern, &ended), (&lead, &kept)] {
        sqlx::query("DELETE FROM intern_history WHERE entity_id = ?").bind(link).execute(&t.pool).await.unwrap();
        sqlx::query("DELETE FROM user_intern_team_link WHERE id = ?").bind(link).execute(&t.pool).await.unwrap();
        strip(&t.pool, user).await;
    }
    forget(&t.pool, &[&intern_link, &lead_link, &spare]).await;
}

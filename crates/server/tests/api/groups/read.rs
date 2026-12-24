//! The admin list (`ig/`), one group's page (`ig/get/{pk}/`) and the active
//! list (`ig/list/`): who sees which group, and whose emails.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{IG, LONE, drop_igs, insert_ig, serial};
use crate::common::{Fixture, TestApp, adding_accounts, admin, drop_account, grant, pick, suspended, throwaway, token};

const MARK: &str = "W2G read ";
const TITLES: [&str; 3] = ["WGI IGLead", "AI IGLead", "maker ClusterIGLead"];

async fn tidy(pool: &MySqlPool, users: &[&Fixture]) {
    drop_igs(pool, MARK).await;
    for user in users {
        sqlx::query(
            "DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id
             WHERE l.user_id = ? AND l.created_by = l.user_id AND r.title IN (?, ?, ?)",
        )
        .bind(&user.id)
        .bind(TITLES[0])
        .bind(TITLES[1])
        .bind(TITLES[2])
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "DELETE FROM role WHERE title = ? AND NOT EXISTS (SELECT 1 FROM user_role_link l WHERE l.role_id = role.id)",
    )
    .bind(TITLES[0])
    .execute(pool)
    .await
    .unwrap();
}

async fn email(pool: &MySqlPool, user: &Fixture) -> String {
    sqlx::query_scalar("SELECT email FROM `user` WHERE id = ?").bind(&user.id).fetch_one(pool).await.unwrap()
}

fn names(res: &Value) -> Vec<&str> {
    res["data"].as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap()).collect()
}

/// The admin list under `search` for this caller.
async fn listed(t: &TestApp, user: &Fixture) -> Value {
    let res = t.get(&format!("{IG}/?search={}&perPage=50", MARK.trim().replace(' ', "+")), Some(&token(user))).await;
    res.ok().clone()
}

#[tokio::test]
async fn the_admin_list_shows_other_statuses_to_managers_and_requesters() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (viewer, lead, other) = (pick(pool, LONE, 0).await, pick(pool, LONE, 1).await, pick(pool, LONE, 2).await);
    tidy(pool, &[&viewer, &lead, &other]).await;
    let leads = json!([{"muid": lead.muid}]);
    insert_ig(pool, &format!("{MARK}requested"), "WGR", "requested", &viewer.id, &leads).await;
    insert_ig(pool, &format!("{MARK}inactive"), "WGI", "inactive", &admin.id, &leads).await;
    grant(pool, &lead, TITLES[0], true, true).await;
    grant(pool, &other, TITLES[1], true, true).await;
    let lead_email = email(pool, &lead).await;

    let all = listed(&t, &admin).await;
    let mut both = names(&all);
    both.sort_unstable();
    assert_eq!(both, [format!("{MARK}inactive"), format!("{MARK}requested")]);
    assert_eq!(all["pagination"]["count"], json!(2));
    for g in all["data"].as_array().unwrap() {
        assert_eq!(g["leads"][0]["email"], json!(lead_email), "Admins see emails");
    }
    let own = listed(&t, &viewer).await;
    assert_eq!(names(&own), [format!("{MARK}requested").as_str()]);
    assert!(own["data"][0]["leads"][0].get("email").is_none(), "a requester is no manager");
    let led = listed(&t, &lead).await;
    assert_eq!(names(&led), [format!("{MARK}inactive").as_str()]);
    assert_eq!(led["data"][0]["leads"][0]["email"], json!(lead_email));
    assert_eq!(listed(&t, &other).await["pagination"]["count"], json!(0));

    let everyone: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM interest_group WHERE status = 'active' OR created_by = ?")
            .bind(&viewer.id)
            .fetch_one(pool)
            .await
            .unwrap();
    let res = t.get(&format!("{IG}/?perPage=1"), Some(&token(&viewer))).await;
    assert_eq!(res.ok()["pagination"]["count"], json!(everyone));
    let keys: Vec<&str> = res.ok()["data"][0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, groups::card::FIELDS);

    let scope = async |user: &Fixture| t.get(&format!("{IG}/?scope=lead"), Some(&token(user))).await;
    let res = scope(&viewer).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.general(), Some("You do not have the required role to access this page."));
    let res = scope(&lead).await;
    assert_eq!((res.ok()["data"].clone(), res.ok()["pagination"]["count"].clone()), (json!([]), json!(0)));
    let res = scope(&other).await;
    let ai = &res.ok()["data"][0];
    assert_eq!(ai["code"], json!("AI"));
    let keys: Vec<&str> = ai.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["id", "name", "code", "category", "status", "created_by", "created_at", "updated_by", "updated_at"]
    );
    t.get(&format!("{IG}/?scope=x"), Some(&token(&other)))
        .await
        .assert_bad("Invalid scope parameter. Allowed value: 'lead'.");
    tidy(pool, &[&viewer, &lead, &other]).await;
}

#[tokio::test]
async fn a_group_page_is_for_its_managers_ig_leads_and_cluster_leads() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (viewer, lead, cluster) = (pick(pool, LONE, 3).await, pick(pool, LONE, 4).await, pick(pool, LONE, 5).await);
    tidy(pool, &[&viewer, &lead, &cluster]).await;
    let id = insert_ig(pool, &format!("{MARK}page"), "WGI", "inactive", &admin.id, &json!([{"muid": lead.muid}])).await;
    grant(pool, &lead, TITLES[0], true, true).await;
    grant(pool, &cluster, TITLES[2], true, true).await;
    let page = format!("{IG}/get/{id}/");

    t.get(&format!("{IG}/get/{}/", uuid::Uuid::new_v4()), Some(&token(&viewer)))
        .await
        .assert_bad("Interest Group Does Not Exist");
    let res = t.get(&page, Some(&token(&viewer))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    assert_eq!(res.general(), Some("You do not have permission to view this Interest Group"));

    let res = t.get(&page, Some(&token(&cluster))).await;
    let card = &res.ok()["interestGroup"];
    assert_eq!(card["status"], json!("inactive"));
    assert!(card["leads"][0].get("email").is_none(), "a cluster lead is no manager");
    let ai: String =
        sqlx::query_scalar("SELECT id FROM interest_group WHERE code = 'AI'").fetch_one(pool).await.unwrap();
    let res = t.get(&format!("{IG}/get/{ai}/"), Some(&token(&cluster))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "AI is a coder group: {}", res.json);
    let res = t.get(&format!("{IG}/get/{ai}/"), Some(&token(&lead))).await;
    assert_eq!(res.ok()["interestGroup"]["code"], json!("AI"), "any IG lead reads any group");

    let lead_email = email(pool, &lead).await;
    for caller in [&lead, &admin] {
        let res = t.get(&page, Some(&token(caller))).await;
        assert_eq!(res.ok()["interestGroup"]["leads"][0]["email"], json!(lead_email));
    }
    tidy(pool, &[&viewer, &lead, &cluster]).await;
}

#[tokio::test]
async fn the_active_list_shows_active_groups_by_name_without_emails() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    drop_igs(pool, MARK).await;
    insert_ig(pool, &format!("{MARK}closed"), "WGC", "inactive", &admin.id, &json!([])).await;
    for caller in [None, Some(token(&admin))] {
        let res = t.get(&format!("{IG}/list/"), caller.as_deref()).await;
        let body = std::str::from_utf8(&res.bytes).unwrap();
        assert!(!body.contains("\"email\""), "emails leak");
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM interest_group WHERE status = 'active' ORDER BY name, id")
                .fetch_all(pool)
                .await
                .unwrap();
        let shown: Vec<&str> =
            res.ok()["interestGroup"].as_array().unwrap().iter().map(|g| g["id"].as_str().unwrap()).collect();
        assert_eq!(shown, ids);
    }
    drop_igs(pool, MARK).await;
}

#[tokio::test]
async fn a_suspended_lead_is_listed_by_muid_alone() {
    // Suspends an account: no other test may count accounts meanwhile.
    let _accounts = adding_accounts().await;
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let lead = throwaway(pool, "ig-lead").await;
    drop_igs(pool, MARK).await;
    let id = insert_ig(pool, &format!("{MARK}lead"), "WGL", "inactive", &admin.id, &json!([{"muid": lead.muid}])).await;
    let page = format!("{IG}/get/{id}/");

    let res = t.get(&page, Some(&token(&admin))).await;
    let shown = &res.ok()["interestGroup"]["leads"][0];
    assert_eq!(shown["full_name"], json!("Throwaway"), "{shown}");
    assert!(shown.get("socials").is_some());

    suspended(pool, &lead.id, true).await;
    let res = t.get(&page, Some(&token(&admin))).await;
    assert_eq!(
        res.ok()["interestGroup"]["leads"][0],
        json!({"muid": lead.muid, "full_name": null, "email": null, "profile_pic": null}),
        "a suspended account names no one, as Django's User.objects"
    );
    drop_igs(pool, MARK).await;
    drop_account(pool, &lead).await;
}

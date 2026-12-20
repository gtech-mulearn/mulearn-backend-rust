//! Requests for new groups (`ig/request/`) and a group's status
//! (`activate/`, `deactivate/`): who may act, the one state machine (Q5) and
//! the roles an approval creates.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{IG, LONE, drop_igs, insert_ig, serial};
use crate::common::{Fixture, TestApp, admin, grant, pick, token};

const MARK: &str = "W2G req ";
const SEARCH: &str = "W2G%20req";
const HELD: [&str; 2] = ["Company", "IG Lead"];
/// A company the requesters work for, and a group named after a fixed role
/// that no role row holds in the test database.
const ORG: &str = "W2GREQORG";
const FIXED_NAME: (&str, &str) = ("comic ADMIN", "WRF");

/// The codes of the test groups: approving or activating one (or a mutant
/// of the code) may have made its roles.
const CODES: [&str; 13] = ["WRA", "WRB", "WRC", "WRR", "WRT", "WRZ", "WRM", "WRO", "WRL", "WRS", "WRQ", "WRF", "WRJ"];

/// The roles the test groups may have: titled with the mark, the fixed
/// name, or a code's lead titles.
fn made_roles() -> Vec<String> {
    let mut titles = vec![FIXED_NAME.0.to_owned()];
    for code in CODES {
        titles.push(format!("{code} CampusIGLead"));
        titles.push(format!("{code} IGLead"));
    }
    titles
}

async fn tidy(pool: &MySqlPool, users: &[&Fixture]) {
    drop_igs(pool, MARK).await;
    for sql in [
        "DELETE FROM interest_group WHERE code = BINARY ?",
        "DELETE FROM notification WHERE title LIKE 'Interest Group %' AND description LIKE CONCAT('%', ?, '%')",
    ] {
        let arg = if sql.contains("code") { FIXED_NAME.1 } else { MARK };
        sqlx::query(sql).bind(arg).execute(pool).await.unwrap();
    }
    sqlx::query("DELETE l FROM user_organization_link l JOIN organization o ON o.id = l.org_id WHERE o.code = ?")
        .bind(ORG)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM organization WHERE code = ?").bind(ORG).execute(pool).await.unwrap();
    for user in users {
        sqlx::query(
            "DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id
             WHERE l.user_id = ? AND l.created_by = l.user_id AND r.title IN (?, ?)",
        )
        .bind(&user.id)
        .bind(HELD[0])
        .bind(HELD[1])
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("DELETE FROM notification WHERE user_id = ? AND title LIKE 'Interest Group %'")
            .bind(&user.id)
            .execute(pool)
            .await
            .unwrap();
    }
    for title in made_roles() {
        sqlx::query("DELETE FROM role WHERE title = BINARY ?").bind(title).execute(pool).await.unwrap();
    }
    sqlx::query("DELETE FROM role WHERE title LIKE CONCAT(?, '%')").bind(MARK).execute(pool).await.unwrap();
}

/// Links the users to a company the test creates.
async fn works_for(pool: &MySqlPool, users: &[&Fixture], admin: &Fixture) {
    let org = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO organization (id, title, code, org_type, updated_by, updated_at, created_by, created_at)
         VALUES (?, 'W2G req Org', ?, 'Company', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&org)
    .bind(ORG)
    .bind(&admin.id)
    .bind(&admin.id)
    .execute(pool)
    .await
    .unwrap();
    for user in users {
        sqlx::query(
            "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
             VALUES (UUID(), ?, ?, 1, ?, UTC_TIMESTAMP())",
        )
        .bind(&user.id)
        .bind(&org)
        .bind(&user.id)
        .execute(pool)
        .await
        .unwrap();
    }
}

fn names(res: &Value) -> Vec<&str> {
    res["data"].as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap()).collect()
}

async fn status(pool: &MySqlPool, id: &str) -> String {
    sqlx::query_scalar("SELECT status FROM interest_group WHERE id = ?").bind(id).fetch_one(pool).await.unwrap()
}

/// `(title, description, execom)` of the roles with these titles, by title.
async fn roles(pool: &MySqlPool, name: &str, code: &str) -> Vec<(String, Option<String>, bool)> {
    sqlx::query_as(
        "SELECT title, description, is_execom_role FROM role WHERE title IN (?, ?, ?) ORDER BY title COLLATE utf8mb4_bin",
    )
    .bind(name)
    .bind(format!("{code} CampusIGLead"))
    .bind(format!("{code} IGLead"))
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn requesters_list_their_own_requests() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (company, other, learner) = (pick(pool, LONE, 0).await, pick(pool, LONE, 1).await, pick(pool, LONE, 2).await);
    tidy(pool, &[&company, &other, &learner]).await;
    grant(pool, &company, HELD[0], true, true).await;
    grant(pool, &other, HELD[0], false, true).await;
    works_for(pool, &[&company, &other], &admin).await;
    let leads = json!([{"muid": admin.muid}]);
    insert_ig(pool, &format!("{MARK}a"), "WRA", "requested", &company.id, &leads).await;
    insert_ig(pool, &format!("{MARK}b"), "WRB", "cancelled", &company.id, &leads).await;
    insert_ig(pool, &format!("{MARK}c"), "WRC", "requested", &other.id, &leads).await;
    let list = format!("{IG}/request/?search={SEARCH}");

    let res = t.get(&list, Some(&token(&company))).await;
    assert_eq!(names(res.ok()), [format!("{MARK}a")]);
    let mine = &res.ok()["data"][0];
    let name: String = sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?")
        .bind(&company.id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!((&mine["requester_muid"], &mine["requester_name"]), (&json!(company.muid), &json!(name)));
    assert_eq!(mine["company_name"], json!("W2G req Org"), "a verified Company with a company link");
    assert!(mine["leads"][0].get("email").is_none(), "a requester is no manager");
    let res = t.get(&format!("{list}&status=cancelled"), Some(&token(&company))).await;
    assert_eq!(names(res.ok()), [format!("{MARK}b")]);
    t.get(&format!("{list}&status=inactive"), Some(&token(&company)))
        .await
        .assert_bad("Invalid status. Must be one of: active, requested, cancelled, rejected");
    let res = t.get(&format!("{list}&user_id={}", other.id), Some(&token(&company))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    assert_eq!(res.general(), Some("You can only view your own IG requests"));
    let res = t.get(&format!("{list}&user_id={}", company.id), Some(&token(&company))).await;
    assert_eq!(names(res.ok()), [format!("{MARK}a")]);
    assert_eq!(t.get(&list, Some(&token(&learner))).await.status, StatusCode::FORBIDDEN);

    let res = t.get(&format!("{list}&sortBy=-ig_name"), Some(&token(&admin))).await;
    assert_eq!(names(res.ok()), [format!("{MARK}c"), format!("{MARK}a")]);
    assert!(res.ok()["data"][0]["leads"][0]["email"].is_string(), "Admins see emails");
    assert_eq!(res.ok()["data"][0]["company_name"], Value::Null, "the Company role is not verified");
    let res = t.get(&format!("{list}&user_id={}", other.id), Some(&token(&admin))).await;
    assert_eq!(names(res.ok()), [format!("{MARK}c")]);
    tidy(pool, &[&company, &other, &learner]).await;
}

#[tokio::test]
async fn an_admin_reviews_each_request_once() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (company, learner) = (pick(pool, LONE, 0).await, pick(pool, LONE, 2).await);
    tidy(pool, &[&company, &learner]).await;
    grant(pool, &company, HELD[0], true, true).await;
    let none = json!([]);
    let approved = insert_ig(pool, &format!("{MARK}approved"), "WRA", "requested", &company.id, &none).await;
    let rejected = insert_ig(pool, &format!("{MARK}rejected"), "WRR", "requested", &company.id, &none).await;
    let taken = insert_ig(pool, &format!("{MARK}taken"), "WRT", "requested", &company.id, &none).await;
    let own = insert_ig(pool, &format!("{MARK}self"), "WRZ", "requested", &admin.id, &none).await;
    let fixed = insert_ig(pool, FIXED_NAME.0, FIXED_NAME.1, "requested", &company.id, &none).await;
    sqlx::query(
        "INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at, is_execom_role)
         VALUES (UUID(), ?, 'not a member label', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP(), 0)",
    )
    .bind(format!("{MARK}taken"))
    .bind(&admin.id)
    .bind(&admin.id)
    .execute(pool)
    .await
    .unwrap();
    let (tok, path) = (token(&admin), |id: &str| format!("{IG}/request/{id}/"));
    let review = async |id: &str, body: Value| t.json("PATCH", &path(id), Some(&tok), &body).await;

    let res = t.json("PATCH", &path(&approved), Some(&token(&learner)), &json!({"status": "active"})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    review(&uuid::Uuid::new_v4().to_string(), json!({"status": "active"})).await.assert_bad("Interest Group not found");
    review(&approved, json!({})).await.assert_bad("Status field is required");
    review(&approved, json!({"status": ""})).await.assert_bad("Status field is required");
    review(&approved, json!({"status": "inactive"}))
        .await
        .assert_bad("Invalid status. Must be one of: active, requested, cancelled, rejected");
    review(&approved, json!({"status": "requested"})).await.assert_bad("Interest Group is already requested");

    let res = review(&approved, json!({"status": "active"})).await;
    assert_eq!(res.general(), Some("Interest Group status updated to 'active'"), "{}", res.json);
    assert_eq!(res.ok()["interestGroup"]["status"], json!("active"));
    let saved = res.ok()["interestGroup"]["updated_at"].as_str().unwrap();
    assert!(saved.contains('.') && saved.ends_with('Z'), "the saved time keeps its fraction: {saved}");
    t.upstream.wait_for_hook(&format!("ig<|=|>create<|=|>{MARK}approved<|=|>WRA")).await;
    assert_eq!(status(pool, &approved).await, "active");
    let name = format!("{MARK}approved");
    let want = [
        (name.clone(), Some(format!("{name} Interest Group Member")), false),
        ("WRA CampusIGLead".to_owned(), Some(format!("{name} Interest Group Campus Lead")), true),
        ("WRA IGLead".to_owned(), Some(format!("{name} Interest Group Lead")), false),
    ];
    assert_eq!(roles(pool, &name, "WRA").await, want);
    review(&approved, json!({"status": "rejected"}))
        .await
        .assert_bad("Interest Group is 'active': only a requested Interest Group can be reviewed");
    review(&rejected, json!({"status": "rejected"})).await.ok();
    assert_eq!(roles(pool, &format!("{MARK}rejected"), "WRR").await, []);

    let notes: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT title, button, url FROM notification WHERE user_id = ? AND title LIKE 'Interest Group %' ORDER BY title",
    )
    .bind(&company.id)
    .fetch_all(pool)
    .await
    .unwrap();
    let link = format!("/interest-groups/{approved}/");
    assert_eq!(
        notes,
        [
            ("Interest Group Approved".to_owned(), Some("View".to_owned()), Some(link)),
            ("Interest Group Rejected".to_owned(), None, None),
        ]
    );

    let res = review(&taken, json!({"status": "active"})).await;
    res.assert_bad(&format!("The name '{MARK}taken' is already used by a role. Choose another name."));
    assert_eq!(status(pool, &taken).await, "requested");
    assert_eq!(roles(pool, "-", "WRT").await, [], "nothing was created");
    let res = review(&fixed, json!({"status": "active"})).await;
    res.assert_bad(&format!("The name '{}' is already used by a role. Choose another name.", FIXED_NAME.0));
    assert_eq!(
        roles(pool, FIXED_NAME.0, FIXED_NAME.1).await,
        [],
        "no role row holds the title: only the list refuses it"
    );

    review(&own, json!({"status": "active"})).await.ok();
    let notes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notification WHERE user_id = ? AND description LIKE ?")
        .bind(&admin.id)
        .bind(format!("%{MARK}self%"))
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(notes, 0, "no notice for one's own request");
    tidy(pool, &[&company, &learner]).await;
}

#[tokio::test]
async fn requesters_cancel_their_requests_while_requested() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (company, other, learner) = (pick(pool, LONE, 0).await, pick(pool, LONE, 1).await, pick(pool, LONE, 2).await);
    tidy(pool, &[&company, &other, &learner]).await;
    grant(pool, &company, HELD[0], true, true).await;
    grant(pool, &other, HELD[0], true, true).await;
    let none = json!([]);
    let mine = insert_ig(pool, &format!("{MARK}mine"), "WRM", "requested", &company.id, &none).await;
    let theirs = insert_ig(pool, &format!("{MARK}theirs"), "WRO", "requested", &other.id, &none).await;
    let live = insert_ig(pool, &format!("{MARK}live"), "WRL", "inactive", &company.id, &none).await;
    let cancel = async |who: &Fixture, id: &str| {
        t.json("DELETE", &format!("{IG}/request/{id}/"), Some(&token(who)), &Value::Null).await
    };

    let res = cancel(&other, &mine).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.general(), Some("You can only cancel your own IG requests."));
    assert_eq!(cancel(&learner, &mine).await.status, StatusCode::FORBIDDEN);
    assert_eq!(cancel(&company, &mine).await.general(), Some("Interest Group request cancelled successfully."));
    assert_eq!(status(pool, &mine).await, "cancelled");
    cancel(&company, &mine)
        .await
        .assert_bad("Cannot cancel a request that is already 'cancelled'. Only 'requested' status can be cancelled.");
    cancel(&admin, &theirs).await.ok();
    assert_eq!(status(pool, &theirs).await, "cancelled");
    cancel(&admin, &live)
        .await
        .assert_bad("Cannot cancel a request that is already 'inactive'. Only 'requested' status can be cancelled.");
    cancel(&admin, &uuid::Uuid::new_v4().to_string()).await.assert_bad("Interest Group request not found.");
    assert_eq!(
        t.get(&format!("{IG}/request/{mine}/"), Some(&token(&admin))).await.status,
        StatusCode::METHOD_NOT_ALLOWED
    );
    tidy(pool, &[&company, &other, &learner]).await;
}

#[tokio::test]
async fn groups_switch_between_active_and_inactive() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (lead, learner) = (pick(pool, LONE, 3).await, pick(pool, LONE, 2).await);
    tidy(pool, &[&lead, &learner]).await;
    grant(pool, &lead, HELD[1], true, true).await;
    let none = json!([]);
    let name = format!("{MARK}switch");
    let group = insert_ig(pool, &name, "WRS", "inactive", &admin.id, &none).await;
    let asked = insert_ig(pool, &format!("{MARK}asked"), "WRQ", "requested", &admin.id, &none).await;
    let switch = async |who: &Fixture, id: &str, to: &str| {
        t.json("POST", &format!("{IG}/{id}/{to}/"), Some(&token(who)), &Value::Null).await
    };

    let listed = async || -> bool {
        let res = t.get(&format!("{IG}/list/"), None).await;
        res.ok()["interestGroup"].as_array().unwrap().iter().any(|g| g["name"] == json!(name))
    };
    assert!(!listed().await, "the list is cached before the switch");
    assert_eq!(switch(&learner, &group, "activate").await.status, StatusCode::FORBIDDEN);
    assert_eq!(switch(&lead, &group, "activate").await.general(), Some(format!("{name} activated").as_str()));
    assert_eq!(status(pool, &group).await, "active");
    assert!(listed().await, "an activation moves the list version on");
    assert_eq!(roles(pool, &name, "WRS").await.len(), 3, "the first activation creates the roles");
    t.upstream.wait_for_hook(&format!("ig<|=|>create<|=|>{name}<|=|>WRS")).await;
    switch(&lead, &group, "activate").await.assert_bad("Interest Group is already active");
    assert_eq!(switch(&admin, &group, "deactivate").await.general(), Some(format!("{name} deactivated").as_str()));
    assert_eq!(status(pool, &group).await, "inactive");
    assert!(!listed().await, "so does a deactivation");
    switch(&admin, &group, "deactivate").await.assert_bad("Interest Group is already inactive");
    switch(&admin, &group, "activate").await.ok();
    assert_eq!(roles(pool, &name, "WRS").await.len(), 3, "a later activation reuses them");
    switch(&admin, &group, "deactivate").await.ok();
    switch(&admin, &asked, "activate")
        .await
        .assert_bad("Interest Group is 'requested': only an inactive Interest Group can be activated");
    switch(&admin, &asked, "deactivate")
        .await
        .assert_bad("Interest Group is 'requested': only an active Interest Group can be deactivated");
    assert_eq!(status(pool, &asked).await, "requested");
    switch(&admin, &uuid::Uuid::new_v4().to_string(), "activate").await.assert_bad("Interest Group not found");
    let res = t.get(&format!("{IG}/{group}/activate/"), Some(&token(&admin))).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
    tidy(pool, &[&lead, &learner]).await;
}

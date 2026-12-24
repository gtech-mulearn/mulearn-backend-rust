//! `organization/` (and `organization/list/`): the caller's memberships.

use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{U, bare, lock, strip};
use crate::common::{TestApp, token};

async fn first(pool: &MySqlPool, org_type: &str, offset: u32) -> (String, String) {
    let sql =
        format!("SELECT id, title FROM organization WHERE org_type = '{org_type}' ORDER BY id LIMIT 1 OFFSET {offset}");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap()
}

async fn links(pool: &MySqlPool, user: &str) -> Vec<(String, bool, Option<String>)> {
    sqlx::query_as(
        "SELECT org_id, verified, graduation_year FROM user_organization_link WHERE user_id = ? ORDER BY created_at, id",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn roles(pool: &MySqlPool, user: &str) -> Vec<(String, bool)> {
    sqlx::query_as(
        "SELECT r.title, l.verified FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ?",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn the_body_is_checked_as_django_checks_it() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let user = bare(&t.pool, 3).await;
    let tok = token(&user);
    let path = format!("{U}/organization/");
    let bad = |res: &crate::common::Res| {
        assert_eq!(res.status, 400, "{}", res.json);
        res.response().clone()
    };
    let res = t.json("POST", &path, Some(&tok), &json!({})).await;
    assert_eq!(bad(&res), json!({"organization": ["This field is required."]}));
    let res = t
        .json(
            "POST",
            &path,
            Some(&tok),
            &json!({"organization": "no-such-org", "department": "no-such-dept", "graduation_year": "12345678901",
                    "is_alumni": "maybe", "is_student": []}),
        )
        .await;
    let errors = bad(&res);
    assert_eq!(errors["department"], json!(["Invalid pk \"no-such-dept\" - object does not exist."]));
    assert_eq!(errors["graduation_year"], json!(["Ensure this field has no more than 10 characters."]));
    assert_eq!(errors["organization"], json!(["Invalid pk \"no-such-org\" - object does not exist."]));
    assert_eq!(errors["is_alumni"], json!(["Must be a valid boolean."]));
    assert!(errors["is_student"].is_array(), "{errors}");
    let keys: Vec<&str> = errors.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["department", "graduation_year", "organization", "is_alumni", "is_student"]);
    let res = t.json("POST", &path, Some(&tok), &json!({"organization": null, "department": null})).await;
    assert_eq!(res.ok(), &json!({}));
    assert_eq!(res.general(), Some("organisation linked successfully"));
    assert_eq!(links(&t.pool, &user.id).await, [], "null links nothing");
    strip(&t.pool, &user).await;
}

#[tokio::test]
async fn a_college_replaces_the_last_and_brings_the_student_role() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let user = bare(&t.pool, 4).await;
    let tok = token(&user);
    let path = format!("{U}/organization/");
    let (a, _) = first(&t.pool, "College", 0).await;
    let (b, b_title) = first(&t.pool, "College", 1).await;
    let (community, community_title) = first(&t.pool, "Community", 0).await;

    let res = t.json("POST", &path, Some(&tok), &json!({"organization": a, "graduation_year": "2001"})).await;
    let shown = &res.ok()["organization_link"];
    assert_eq!(shown["org_id"], a);
    assert_eq!(shown["is_alumni"], true, "a past year is an alumnus's");
    assert_eq!(roles(&t.pool, &user.id).await, [("Student".to_owned(), true)]);

    // Older college memberships are removed, the newest moves.
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
         VALUES (UUID(), ?, ?, 0, ?, UTC_TIMESTAMP() - INTERVAL 1 DAY),
                (UUID(), ?, ?, 0, ?, UTC_TIMESTAMP() - INTERVAL 2 DAY)",
    )
    .bind(&user.id)
    .bind(&b)
    .bind(&user.id)
    .bind(&user.id)
    .bind(&b)
    .bind(&user.id)
    .execute(&t.pool)
    .await
    .unwrap();
    let res = t.json("POST", &format!("{U}/organization/list/"), Some(&tok), &json!({"organization": b})).await;
    assert_eq!(res.ok()["organization_link"]["org_title"], b_title);
    assert_eq!(links(&t.pool, &user.id).await, [(b.clone(), true, None)], "one college, verified");
    assert_eq!(roles(&t.pool, &user.id).await.len(), 1, "the Student role is given once");

    // A community twice is one membership.
    for _ in 0..2 {
        let res = t.json("POST", &path, Some(&tok), &json!({"organization": community, "is_student": false})).await;
        assert_eq!(res.ok()["organization_link"]["org_title"], community_title);
        assert_eq!(res.ok()["organization_link"]["is_alumni"], Value::Null, "a community link has no alumni flag");
    }
    assert_eq!(links(&t.pool, &user.id).await.len(), 2);

    let college = t.get(&path, Some(&tok)).await.ok().clone();
    assert_eq!(college.as_array().map(Vec::len), Some(1));
    assert_eq!(college[0]["org_id"], b);
    assert_eq!(college[0]["dept_id"], Value::Null);
    assert_eq!(t.get(&path, None).await.status, 403, "login only");
    strip(&t.pool, &user).await;
}

//! The onboarding writes: chosen domains and end goals, and requests for an
//! organisation the lists do not have.

use accounts::choices::{DOMAINS, ENDGOALS, MAX_ITEMS, NO_USER};
use accounts::org_request::{BAD_TYPE, RATE, SUBMITTED};
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::R;
use crate::common::{Fixture, Res, TestApp, adding_accounts, drop_account, throwaway, token};
use crate::users::{bare, lock};

/// A login-only route's answer without a token.
fn assert_login_only(res: &Res) {
    assert_eq!((res.status, &res.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)), "{}", res.json);
}

async fn names(pool: &MySqlPool, table: &str, column: &str, user: &str) -> Vec<String> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT {column} FROM {table} WHERE user_id = ? ORDER BY id")))
        .bind(user)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// Puts back `user`'s rows of `table` as `rows` held them.
async fn restore(pool: &MySqlPool, table: &str, column: &str, user: &Fixture, rows: &[(String, String)]) {
    let delete = format!("DELETE FROM {table} WHERE user_id = ?");
    sqlx::query(sqlx::AssertSqlSafe(delete)).bind(&user.id).execute(pool).await.unwrap();
    for (id, name) in rows {
        let insert = format!(
            "INSERT INTO {table} (id, user_id, {column}, created_at, updated_at) VALUES (?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())"
        );
        sqlx::query(sqlx::AssertSqlSafe(insert)).bind(id).bind(&user.id).bind(name).execute(pool).await.unwrap();
    }
}

async fn held(pool: &MySqlPool, table: &str, column: &str, user: &Fixture) -> Vec<(String, String)> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT id, {column} FROM {table} WHERE user_id = ? ORDER BY id")))
        .bind(&user.id)
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn choose(t: &TestApp, tok: &str, key: &str, body: Value) -> Res {
    t.json("POST", &format!("{R}/select-{key}/"), Some(tok), &body).await
}

#[tokio::test]
async fn a_choice_replaces_the_whole_list_in_the_order_chosen() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let user = bare(&t.pool, 27).await;
    let (domains, goals) = (
        held(&t.pool, "user_domains", "domain_name", &user).await,
        held(&t.pool, "user_endgoals", "endgoal_name", &user).await,
    );
    let tok = token(&user);
    let post = |key: &'static str, body: Value| choose(&t, &tok, key, body);
    assert_login_only(&t.json("POST", &format!("{R}/select-domains/"), None, &json!({"domains": ["AI"]})).await);

    let res = post("domains", json!({"domains": [" Web ", "AI", "web", 5, "", "Ài"]})).await;
    assert_eq!(res.general(), Some(DOMAINS.done));
    assert_eq!(names(&t.pool, "user_domains", "domain_name", &user.id).await, ["Web", "AI", "5"]);
    let res = post("endgoals", json!({"endgoals": ["Job", " job"]})).await;
    assert_eq!(res.general(), Some(ENDGOALS.done));
    // The profile reads them back in the order chosen.
    let info = t.get("dashboard/user/info/", Some(&tok)).await;
    assert_eq!(
        (&info.ok()["user_domains"], &info.ok()["user_endgoals"]),
        (&json!(["Web", "AI", "5"]), &json!(["Job"]))
    );

    assert_eq!(post("domains", json!({"domains": ["Data"]})).await.general(), Some(DOMAINS.done));
    let eleven: Vec<String> = (0..=MAX_ITEMS).map(|i| format!("d{i}")).collect();
    for (body, message) in [
        (json!({}), DOMAINS.required),
        (json!({"domains": []}), DOMAINS.required),
        (json!({"domains": "AI"}), DOMAINS.required),
        (json!({"domains": [" "]}), DOMAINS.required),
        (json!({"domains": ["x".repeat(101)]}), DOMAINS.bad_item),
        (json!({"domains": ["ok", true]}), DOMAINS.bad_item),
        (json!({"domains": eleven}), DOMAINS.too_many),
        (json!({"endgoals": ["Job"]}), DOMAINS.required),
    ] {
        post("domains", body).await.assert_bad(message);
    }
    let form = t.form("POST", &format!("{R}/select-domains/"), Some(&tok), "domains=AI&domains=Web").await;
    form.assert_bad(DOMAINS.required);
    let res = t.json("POST", &format!("{R}/select-endgoals/"), Some(&tok), &json!([["Job"]])).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "W2-REG-16: Django's 500");
    post("endgoals", json!({"endgoals": []})).await.assert_bad(ENDGOALS.required);
    assert_eq!(names(&t.pool, "user_domains", "domain_name", &user.id).await, ["Data"], "a refusal keeps the list");
    assert_eq!(names(&t.pool, "user_endgoals", "endgoal_name", &user.id).await, ["Job"]);

    let path = format!("{R}/select-domains/");
    let res = t.waits_for_user(&user.id, "POST", &path, Some(&tok), &json!({"domains": ["Ops"]})).await;
    assert_eq!(res.general(), Some(DOMAINS.done));
    let _adding = adding_accounts().await;
    let gone = throwaway(&t.pool, "choices").await;
    let late = json!({"domains": ["Late"]});
    t.gone_once_locked(&gone.id, "POST", &path, Some(&token(&gone)), &late).await.assert_bad(NO_USER);
    let kept = names(&t.pool, "user_domains", "domain_name", &gone.id).await;
    drop_account(&t.pool, &gone).await;
    assert!(kept.is_empty(), "an account gone meanwhile gets no list");

    restore(&t.pool, "user_domains", "domain_name", &user, &domains).await;
    restore(&t.pool, "user_endgoals", "endgoal_name", &user, &goals).await;
}

/// `user`'s requests: `(title, org_type, graduation_year, department_id, verified)`.
type Row = (String, String, Option<i32>, Option<String>, Option<bool>);

async fn requests(pool: &MySqlPool, user: &str) -> Vec<Row> {
    sqlx::query_as(
        "SELECT title, org_type, graduation_year, department_id, verified FROM unverified_organization
          WHERE created_by = ? ORDER BY title",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn an_organisation_request_is_a_row_for_the_admins() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let user = bare(&t.pool, 28).await;
    sqlx::query("DELETE FROM unverified_organization WHERE created_by = ?")
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    let dept: String =
        sqlx::query_scalar("SELECT id FROM department ORDER BY id LIMIT 1").fetch_one(&t.pool).await.unwrap();
    let path = format!("{R}/organization/create/");
    let tok = token(&user);
    assert_login_only(&t.json("POST", &path, None, &json!({"title": "x", "org_type": "College"})).await);

    let general = |res: Res| {
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
        res.json["message"]["general"][0].clone()
    };
    let required = json!(["This field is required."]);
    assert_eq!(
        general(t.json("POST", &path, Some(&tok), &json!({})).await),
        json!({"title": required, "org_type": required})
    );
    let res = t
        .json(
            "POST",
            &path,
            Some(&tok),
            &json!({"title": " ", "org_type": "University", "graduation_year": "soon", "department": "nope"}),
        )
        .await;
    let errors = general(res);
    assert_eq!(
        errors,
        json!({"title": ["This field may not be blank."], "org_type": [BAD_TYPE], "graduation_year": ["A valid integer is required."],
               "department": ["Invalid pk \"nope\" - object does not exist."]})
    );
    let keys: Vec<&String> = errors.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["title", "org_type", "graduation_year", "department"], "the serializer's field order");
    // W2-REG-34: Django passed this year to MySQL, which refused it (500).
    let res = t
        .json(
            "POST",
            &path,
            Some(&tok),
            &json!({"title": "x", "org_type": "School", "graduation_year": 3_000_000_000_i64}),
        )
        .await;
    assert_eq!(general(res), json!({"graduation_year": ["Ensure this value is less than or equal to 2147483647."]}));
    assert_eq!(requests(&t.pool, &user.id).await, Vec::<Row>::new(), "a refusal writes nothing");

    let body = json!({"title": " W2R College ", "org_type": "College", "graduation_year": "2027", "department": dept, "extra": 1});
    assert_eq!(t.json("POST", &path, Some(&tok), &body).await.general(), Some(SUBMITTED));
    let form = "title=W2R+Form+School&org_type=School&graduation_year=&department=";
    assert_eq!(t.form("POST", &path, Some(&tok), form).await.general(), Some(SUBMITTED));
    assert_eq!(
        requests(&t.pool, &user.id).await,
        [
            ("W2R College".to_owned(), "College".to_owned(), Some(2027), Some(dept), None),
            ("W2R Form School".to_owned(), "School".to_owned(), None, None, None),
        ]
    );

    // Each request so far counts toward the hourly limit.
    for _ in 5..RATE.limit {
        assert_eq!(t.json("POST", &path, Some(&tok), &json!({})).await.status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(t.json("POST", &path, Some(&tok), &json!({})).await.status, StatusCode::TOO_MANY_REQUESTS);
    sqlx::query("DELETE FROM unverified_organization WHERE created_by = ?")
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
}

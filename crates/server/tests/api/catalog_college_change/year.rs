//! The graduation year a college change may carry (Django PR #3494): the
//! kept or new membership takes it with its alumni flag, a move without one
//! carries the old year, and the edit form shows the newest membership's
//! year and department.

use chrono::Datelike;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{PATH, add, cleanup, fields, newcomer, places};
use crate::common::{Fixture, TestApp, token};

const FORM: &str = "dashboard/profile/";
const PATTERN: &str = "This value does not match the required pattern.";
const RANGE: &str = "Graduation year must be between 2000 and 2040.";

/// The newest college membership: `(org_id, graduation_year, is_alumni)`.
async fn newest(pool: &MySqlPool, user: &Fixture) -> (String, Option<String>, Option<bool>) {
    sqlx::query_as(
        "SELECT l.org_id, l.graduation_year, l.is_alumni FROM user_organization_link l
         JOIN organization o ON o.id = l.org_id WHERE l.user_id = ? AND o.org_type = 'College'
         ORDER BY l.created_at DESC, l.id DESC LIMIT 1",
    )
    .bind(&user.id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn the_year_goes_on_the_membership_with_its_alumni_flag() {
    let Some(t) = TestApp::start().await else { return };
    let user = newcomer(&t.pool, 53).await;
    let tok = token(&user);
    let ([(a, _), (b, _)], [(dept, dept_title), _]) = places(&t.pool).await;
    let send = |body: Value| {
        let (t, tok) = (&t, &tok);
        async move { t.json("PATCH", PATH, Some(tok), &body).await }
    };
    let year_shown = || async { t.get(FORM, Some(&tok)).await.ok()["graduation_year"].clone() };
    assert_eq!(year_shown().await, Value::Null);

    assert_eq!(send(json!({"org_id": a, "graduation_year": 2000})).await.ok()["action"], "created");
    assert_eq!(newest(&t.pool, &user).await, (a.clone(), Some("2000".into()), Some(true)), "a first college");
    assert_eq!(year_shown().await, "2000");
    send(json!({"org_id": b})).await.ok();
    assert_eq!(newest(&t.pool, &user).await, (b.clone(), Some("2000".into()), Some(true)), "a move carries it");

    let this_year = chrono::Utc::now().year().to_string();
    for year in [this_year.as_str(), " 2040 "] {
        assert_eq!(send(json!({"org_id": b, "graduation_year": year})).await.ok()["action"], "updated");
        let year = year.trim();
        assert_eq!(newest(&t.pool, &user).await, (b.clone(), Some(year.into()), Some(false)), "kept, not alumni");
        assert_eq!(year_shown().await, year);
    }
    send(json!({"org_id": b, "department_id": dept})).await.ok();
    assert_eq!(newest(&t.pool, &user).await, (b.clone(), Some("2040".into()), Some(false)), "no year: kept");
    assert_eq!(t.get(FORM, Some(&tok)).await.ok()["department"], json!({"id": dept, "title": dept_title}));

    for (value, message) in [
        (json!(1999), RANGE),
        (json!(2041), RANGE),
        (json!("20XX"), PATTERN),
        (json!("02024"), PATTERN),
        (json!(2024.5), PATTERN),
        (json!(""), "This field may not be blank."),
        (Value::Null, "This field may not be null."),
    ] {
        fields(&send(json!({"org_id": a, "graduation_year": value})).await, &json!({"graduation_year": [message]}));
    }
    let both = send(json!({"graduation_year": "x", "org_id": "nope"})).await;
    fields(&both, &json!({"org_id": ["Invalid organization ID provided"], "graduation_year": [PATTERN]}));
    let keys: Vec<&String> = both.json["message"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["general", "org_id", "graduation_year"], "declared order");
    assert_eq!(newest(&t.pool, &user).await, (b.clone(), Some("2040".into()), Some(false)), "nothing changed");
    cleanup(&t.pool, &user).await;
}

#[tokio::test]
async fn the_edit_form_shows_the_newest_membership() {
    let Some(t) = TestApp::start().await else { return };
    let user = newcomer(&t.pool, 54).await;
    let tok = token(&user);
    let ([(a, _), (b, _)], [(d1, _), (d2, d2_title)]) = places(&t.pool).await;
    let shown = || async {
        let form = t.get(FORM, Some(&tok)).await;
        let form = form.ok();
        (form["graduation_year"].clone(), form["department"].clone())
    };
    assert_eq!(shown().await, (Value::Null, Value::Null), "no college");
    add(&t.pool, &user, &a, Some(&d1), true, 5).await;
    add(&t.pool, &user, &b, Some(&d2), true, 1).await;
    // The older link gets the lower id: the form used to read the lowest id.
    for (org, year, prefix) in [(&a, "2020", "0000"), (&b, "2030", "ffff")] {
        sqlx::query(
            "UPDATE user_organization_link SET graduation_year = ?, id = CONCAT(?, SUBSTRING(UUID(), 5))
             WHERE user_id = ? AND org_id = ?",
        )
        .bind(year)
        .bind(prefix)
        .bind(&user.id)
        .bind(org)
        .execute(&t.pool)
        .await
        .unwrap();
    }
    assert_eq!(
        shown().await,
        (json!("2030"), json!({"id": d2, "title": d2_title})),
        "the newer link, not the lower id"
    );
    sqlx::query("UPDATE user_organization_link SET graduation_year = '' WHERE user_id = ? AND org_id = ?")
        .bind(&user.id)
        .bind(&b)
        .execute(&t.pool)
        .await
        .unwrap();
    assert_eq!(shown().await.0, Value::Null, "an empty year is none");
    let keys: Vec<String> = t.get(FORM, Some(&tok)).await.ok().as_object().unwrap().keys().cloned().collect();
    let want =
        ["full_name", "email", "mobile", "gender", "dob", "graduation_year", "communities", "district", "department"];
    assert_eq!(keys, want);
    cleanup(&t.pool, &user).await;
}

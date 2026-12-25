//! The second paths Django serves every method of a pair on: each answers
//! as its twin, the same request on both giving the same answer.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{I, ORG, department, drop_marked, mark, org, place};
use crate::common::{Res, TestApp, admin, token};

/// The answer with `from` written as `to` (the title each request named).
fn as_if(res: &Res, from: &str, to: &str) -> (StatusCode, Value) {
    (res.status, serde_json::from_str(&res.json.to_string().replace(from, to)).unwrap())
}

/// The status and body.
fn answer(res: &Res) -> (StatusCode, Value) {
    (res.status, res.json.clone())
}

async fn count(t: &TestApp, table: &str, id: &str) -> i64 {
    let sql = format!("SELECT COUNT(*) FROM `{table}` WHERE id = ?");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(&t.pool).await.unwrap()
}

#[tokio::test]
async fn the_institute_aliases_answer_as_their_twins() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let district = place(&t.pool, 0).await[0].0.clone();
    let (first, a_code) = org(&t.pool, &format!("{m} a"), "School", None, &by).await;
    let (second, b_code) = org(&t.pool, &format!("{m} b"), "School", None, &by).await;
    let twin = t.json("DELETE", &format!("{I}/delete/{a_code}/"), Some(&tok), &json!({})).await;
    let alias = t.json("DELETE", &format!("{I}/edit/{b_code}/"), Some(&tok), &json!({})).await;
    twin.ok();
    assert_eq!(answer(&alias), answer(&twin), "DELETE edit/ deletes");
    assert_eq!((count(&t, "organization", &first).await, count(&t, "organization", &second).await), (0, 0));

    let (third, c_code) = org(&t.pool, &format!("{m} c"), "School", None, &by).await;
    let (fourth, d_code) = org(&t.pool, &format!("{m} d"), "School", None, &by).await;
    let body =
        |title: &str, code: &str| json!({"title": title, "code": code, "org_type": "School", "district": district});
    let twin = t.json("PUT", &format!("{I}/edit/{c_code}/"), Some(&tok), &body(&format!("{m} c2"), &c_code)).await;
    let alias = t.json("PUT", &format!("{I}/delete/{d_code}/"), Some(&tok), &body(&format!("{m} d2"), &d_code)).await;
    twin.ok();
    assert_eq!(answer(&alias), answer(&twin), "PUT delete/ edits");
    let title = |id: String| {
        let pool = t.pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT title FROM organization WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!((title(third).await, title(fourth).await), (format!("{m} c2"), format!("{m} d2")));
    let twin = t.json("PUT", &format!("{I}/edit/{m}/"), Some(&tok), &json!({})).await;
    let alias = t.json("PUT", &format!("{I}/delete/{m}/"), Some(&tok), &json!({})).await;
    twin.assert_bad("Invalid organization code");
    assert_eq!(answer(&alias), answer(&twin));
    drop_marked(&t.pool, &m, &[&first, &second]).await;
}

#[tokio::test]
async fn the_department_aliases_answer_as_their_twins() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let dept = format!("{ORG}/departments");
    let (x_title, y_title) = (format!("{m} x"), format!("{m} y"));
    let twin = t.json("POST", &format!("{dept}/create/"), Some(&tok), &json!({"title": x_title})).await;
    let alias = t.json("POST", &format!("{dept}/"), Some(&tok), &json!({"title": y_title})).await;
    twin.ok();
    assert_eq!(as_if(&alias, &y_title, &x_title), answer(&twin), "POST departments/ creates");

    let twin = t.get(&format!("{dept}/?search={m}&sortBy=-title"), Some(&tok)).await;
    let alias = t.get(&format!("{dept}/create/?search={m}&sortBy=-title"), Some(&tok)).await;
    assert_eq!(twin.ok()["data"].as_array().map(Vec::len), Some(2));
    assert_eq!(answer(&alias), answer(&twin), "GET departments/create/ lists");

    let (one, two) =
        (department(&t.pool, &format!("{m} one"), &by).await, department(&t.pool, &format!("{m} two"), &by).await);
    let twin = t.json("PUT", &format!("{dept}/edit/{one}/"), Some(&tok), &json!({"title": format!("{m} one 2")})).await;
    let alias =
        t.json("PUT", &format!("{dept}/delete/{two}/"), Some(&tok), &json!({"title": format!("{m} two 2")})).await;
    twin.ok();
    assert_eq!(as_if(&alias, "two", "one"), answer(&twin), "PUT departments/delete/ edits");

    let twin = t.json("DELETE", &format!("{dept}/delete/{one}/"), Some(&tok), &json!({})).await;
    let alias = t.json("DELETE", &format!("{dept}/edit/{two}/"), Some(&tok), &json!({})).await;
    twin.ok();
    assert_eq!(as_if(&alias, "two", "one"), answer(&twin), "DELETE departments/edit/ deletes");
    assert_eq!((count(&t, "department", &one).await, count(&t, "department", &two).await), (0, 0));
    drop_marked(&t.pool, &m, &[&one, &two]).await;
}

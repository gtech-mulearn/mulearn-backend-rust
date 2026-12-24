//! Departments: the list, creates, edits and deletes.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{ORG, audits, behind_a_commit, department, drop_marked, mark, member, org};
use crate::common::{TestApp, adding_accounts, admin, drop_account, json_request, someone, throwaway, token};

/// The id of the department titled `title`.
async fn id_of(pool: &sqlx::MySqlPool, title: &str) -> String {
    sqlx::query_scalar("SELECT id FROM department WHERE title = ?").bind(title).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn the_list_is_searched_and_sorted_by_title_for_admins() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let b = department(&t.pool, &format!("{m} b"), &by).await;
    let a = department(&t.pool, &format!("{m} a"), &by).await;
    let path = |q: &str| format!("{ORG}/departments/?search={m}{q}");
    let res = t.get(&path("&sortBy=-title"), Some(&tok)).await;
    let page = res.ok();
    assert_eq!(page["data"], json!([{"id": b, "title": format!("{m} b")}, {"id": a, "title": format!("{m} a")}]));
    assert_eq!(page["pagination"]["count"], 2);
    let mut by_id = [a.as_str(), b.as_str()];
    by_id.sort_unstable();
    let res = t.get(&path(""), Some(&tok)).await;
    let got: Vec<&str> = res.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(got, by_id, "id order by default");
    let res = t.get(&path(""), Some(&token(&someone(&t.pool).await))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn creates_and_edits_take_a_title_and_answer_errors_in_response() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let create = format!("{ORG}/departments/create/");

    let res = t.json("POST", &create, Some(&tok), &json!({"id": ""})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json["response"], json!({"title": ["This field is required."]}), "errors in response");
    let res = t.json("POST", &create, Some(&tok), &json!(["x"])).await;
    assert_eq!(
        res.json["response"],
        json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]})
    );
    let res = t.json("POST", &create, Some(&tok), &json!({"title": "x".repeat(101)})).await;
    assert_eq!(
        res.json["response"],
        json!({"title": ["Ensure this field has no more than 100 characters."]}),
        "W3-ORG-12"
    );
    let signup = || t.get("register/department/list/", None);
    assert!(!signup().await.ok().to_string().contains(&m), "the signup list, read before the create");
    let res = t.json("POST", &create, Some(&tok), &json!({"id": "", "title": format!(" {m} cse ")})).await;
    res.ok();
    assert_eq!(res.general(), Some(format!("{m} cse created successfully").as_str()));
    assert!(signup().await.ok().to_string().contains(&format!("{m} cse")), "and read again after it");
    let id = id_of(&t.pool, &format!("{m} cse")).await;
    assert_eq!(id.len(), 36, "the body's id is ignored (W3-ORG-12)");

    let edit = format!("{ORG}/departments/edit/{id}/");
    t.json("PUT", &format!("{ORG}/departments/edit/{m}/"), Some(&tok), &json!({"title": "x"}))
        .await
        .assert_bad("Invalid department id");
    let res = t.json("PUT", &edit, Some(&tok), &json!({"title": ""})).await;
    assert_eq!(res.json["response"], json!({"title": ["This field may not be blank."]}));
    let res = t.json("PUT", &edit, Some(&tok), &json!({"title": format!("{m} it")})).await;
    res.ok();
    assert_eq!(res.general(), Some(format!("{m} it updated successfully").as_str()));
    t.json("PUT", &edit, Some(&tok), &json!({"title": format!("{m} it")})).await.ok();
    let trail = audits(&t.pool, "department", &id).await;
    assert_eq!(
        trail,
        [
            ("ORG_CREATE".into(), by.id.clone(), None, Value::Null, json!({"title": format!("{m} cse")})),
            (
                "ORG_UPDATE".into(),
                by.id.clone(),
                None,
                json!({"title": format!("{m} cse")}),
                json!({"title": format!("{m} it")})
            ),
        ],
        "an unchanged title writes no row"
    );
    let plain = token(&someone(&t.pool).await);
    assert_eq!(t.json("POST", &create, Some(&plain), &json!({"title": "x"})).await.status, StatusCode::FORBIDDEN);
    assert_eq!(t.json("PUT", &edit, Some(&plain), &json!({"title": "x"})).await.status, StatusCode::FORBIDDEN);
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn deletes_are_refused_while_a_membership_or_a_request_names_the_department() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let user = throwaway(&t.pool, "w3dep").await;
    let id = department(&t.pool, &format!("{m} mech"), &by).await;
    let (company, _) = org(&t.pool, &format!("{m} company"), "W3T Test", None, &by).await;
    let link = member(&t.pool, &user, &company, Some(&id), 0).await;
    sqlx::query(
        "INSERT INTO unverified_organization (id, title, org_type, department_id, created_by, created_at)
         VALUES (UUID(), ?, 'College', ?, ?, UTC_TIMESTAMP())",
    )
    .bind(format!("{m} request"))
    .bind(&id)
    .bind(&user.id)
    .execute(&t.pool)
    .await
    .unwrap();
    let path = format!("{ORG}/departments/delete/{id}/");

    let res = t.json("DELETE", &path, Some(&tok), &json!({})).await;
    res.assert_bad("This department is in use (memberships: 1, organisation requests: 1) and cannot be deleted.");
    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_organization_link WHERE id = ?")
        .bind(&link)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(kept, 1, "W3-ORG-8: no membership goes with it");
    sqlx::query("DELETE FROM user_organization_link WHERE id = ?").bind(&link).execute(&t.pool).await.unwrap();
    sqlx::query("DELETE FROM unverified_organization WHERE department_id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = t.json("DELETE", &path, Some(&token(&someone(&t.pool).await)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = t.json("DELETE", &path, Some(&tok), &json!({})).await;
    res.ok();
    assert_eq!(res.general(), Some(format!("{m} mech deleted successfully").as_str()));
    assert_eq!(
        audits(&t.pool, "department", &id).await,
        [("ORG_DELETE".into(), by.id.clone(), None, json!({"title": format!("{m} mech")}), Value::Null)]
    );
    t.json("DELETE", &path, Some(&tok), &json!({})).await.assert_bad("Invalid department id");
    drop_marked(&t.pool, &m, &[&id]).await;
    drop_account(&t.pool, &user).await;
}

#[tokio::test]
async fn edits_and_deletes_wait_for_the_department_row() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let id = department(&t.pool, &format!("{m} civil"), &by).await;
    let held = "SELECT id FROM department WHERE id = ? FOR UPDATE";
    let edit = json_request(
        "PUT",
        &format!("{ORG}/departments/edit/{id}/"),
        Some(&tok),
        &json!({"title": format!("{m} eee")}),
    );
    t.behind_rows(held, &id, edit, async {}).await.ok();
    let delete = json_request("DELETE", &format!("{ORG}/departments/delete/{id}/"), Some(&tok), &json!({}));
    t.behind_rows(held, &id, delete, async {}).await.ok();
    drop_marked(&t.pool, &m, &[&id]).await;
}

/// An edit locks the department before it reads it: one that waited for a
/// rename records the renamed title as the old one.
#[tokio::test]
async fn an_edit_reads_the_department_once_it_holds_the_row() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let m = mark();
    let id = department(&t.pool, &format!("{m} civil"), &by).await;
    let path = format!("{ORG}/departments/edit/{id}/");
    let edit = json_request("PUT", &path, Some(&token(&by)), &json!({"title": format!("{m} eee")}));
    let rename = format!("UPDATE department SET title = '{m} mech' WHERE id = ?");
    behind_a_commit(&t, &rename, &id, edit).await.ok();
    let trail = audits(&t.pool, "department", &id).await;
    assert_eq!(trail.len(), 1, "{trail:?}");
    assert_eq!(trail[0].3["title"], format!("{m} mech"));
    assert_eq!(trail[0].4["title"], format!("{m} eee"));
    drop_marked(&t.pool, &m, &[&id]).await;
}

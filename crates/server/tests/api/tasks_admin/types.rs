//! Task types and the reference lists.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{Staff, T, cleanup};

const MARK: &str = "#w2-types";

/// The id of the type titled `title`.
async fn type_id(pool: &sqlx::MySqlPool, title: &str) -> String {
    sqlx::query_scalar("SELECT id FROM task_type WHERE title = ?").bind(title).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn task_types_are_listed_written_and_kept_while_in_use() {
    let Some(s) = Staff::start(0).await else { return };
    let pool = &s.t.pool;
    cleanup(pool, MARK).await;
    let (admin, plain) = (Some(s.admin_token.as_str()), Some(s.plain_token.as_str()));
    let list = format!("{T}/list-task-type/");

    assert_eq!(s.t.get(&list, None).await.json["statusCode"], 1000, "login needed");
    let res = s.t.json("POST", &list, Some(&s.plain_token), &json!({"title": format!("{MARK} a")})).await;
    assert_eq!(
        (res.status, res.general()),
        (StatusCode::FORBIDDEN, Some("You do not have the required role to access this page."))
    );

    let res = s.t.json("POST", &list, admin, &json!({"title": ""})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json["message"]["general"], json!([{"title": ["This field may not be blank."]}]));
    let res = s.t.json("POST", &list, admin, &json!({"title": format!("  {MARK} quiz ")})).await;
    assert_eq!((res.status, res.general()), (StatusCode::OK, Some("Task type added successfully")));
    let id = type_id(pool, &format!("{MARK} quiz")).await;

    let res = s.t.get(&format!("{list}?search={}&sortBy=-title", "w2-types"), plain).await;
    let rows = res.ok()["data"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let keys: Vec<&str> = rows[0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["id", "title", "updated_by", "updated_at", "created_by", "created_at"]);
    let name: String =
        sqlx::query_scalar("SELECT full_name FROM user WHERE id = ?").bind(&s.admin.id).fetch_one(pool).await.unwrap();
    assert_eq!((&rows[0]["id"], &rows[0]["created_by"]), (&json!(id), &json!(name)));

    let one = format!("{T}/task-type/{id}/");
    s.t.json("PUT", &format!("{T}/task-type/missing/"), admin, &json!({"title": "x"}))
        .await
        .assert_bad("task type not found");
    let res = s.t.json("PUT", &one, admin, &json!({})).await;
    assert_eq!((res.status, &res.json["message"]["general"]), (StatusCode::BAD_REQUEST, &json!([])));
    assert_eq!(res.response(), &json!({"title": ["This field is required."]}));
    let res = s.t.json("PUT", &one, admin, &json!({"title": format!("{MARK} test")})).await;
    assert_eq!(res.general(), Some(format!("{MARK} test updated successfully").as_str()), "{}", res.json);

    let now = "UTC_TIMESTAMP()";
    let insert = format!(
        "INSERT INTO task_list (id, hashtag, title, type_id, updated_by, updated_at, created_by, created_at)
         VALUES (UUID(), ?, 'w2 in use', ?, ?, {now}, ?, {now})"
    );
    sqlx::query(sqlx::AssertSqlSafe(insert))
        .bind(format!("{MARK}-t"))
        .bind(&id)
        .bind(&s.admin.id)
        .bind(&s.admin.id)
        .execute(pool)
        .await
        .unwrap();
    s.t.json("DELETE", &one, admin, &Value::Null)
        .await
        .assert_bad("This task type is in use (tasks: 1) and cannot be deleted.");
    sqlx::query("DELETE FROM task_list WHERE hashtag = ?").bind(format!("{MARK}-t")).execute(pool).await.unwrap();
    let res = s.t.json("DELETE", &one, Some(&s.plain_token), &Value::Null).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = s.t.json("DELETE", &one, admin, &Value::Null).await;
    assert_eq!(res.general(), Some(format!("{MARK} test Deleted Successfully").as_str()), "{}", res.json);
    s.t.json("DELETE", &one, admin, &Value::Null).await.assert_bad("task type doesnt exist");

    for (method, path) in [("PUT", list.clone()), ("DELETE", list.clone()), ("GET", one.clone()), ("POST", one.clone())]
    {
        let res = s.t.json(method, &path, admin, &json!({})).await;
        assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path} (W2-TSK-1)");
    }
    cleanup(pool, MARK).await;
}

#[tokio::test]
async fn reference_lists_need_a_login_and_come_sorted() {
    let _channels = crate::catalog::channel_lock().await;
    let Some(s) = Staff::start(1).await else { return };
    let plain = Some(s.plain_token.as_str());
    let cases = [
        ("channel", "SELECT id, name FROM channel ORDER BY name, id", "name"),
        ("ig", "SELECT id, name FROM interest_group ORDER BY name, id", "name"),
        ("organization", "SELECT id, title FROM organization ORDER BY title, id", "title"),
        ("task-types", "SELECT id, title FROM task_type ORDER BY title, id", "title"),
    ];
    for (path, sql, label) in cases {
        let path = format!("{T}/{path}/");
        assert_eq!(s.t.get(&path, None).await.json["statusCode"], 1000, "{path}");
        let res = s.t.get(&path, plain).await;
        let got = res.ok().as_array().unwrap().clone();
        let want: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(&s.t.pool).await.unwrap();
        let want: Vec<Value> = want.into_iter().map(|(id, l)| json!({"id": id, label: l})).collect();
        assert_eq!(got, want, "{path}");
    }
    let res = s.t.get(&format!("{T}/level/"), plain).await;
    let got = res.ok().as_array().unwrap().clone();
    let want: Vec<(String, String, i32)> =
        sqlx::query_as("SELECT id, name, level_order FROM level ORDER BY level_order, id")
            .fetch_all(&s.t.pool)
            .await
            .unwrap();
    let want: Vec<Value> =
        want.into_iter().map(|(id, name, o)| json!({"id": id, "name": name, "level_order": o})).collect();
    assert_eq!(got, want);

    let res = s.t.get(&format!("{T}/events/"), plain).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = s.t.get(&format!("{T}/events/"), Some(&s.admin_token)).await;
    assert_eq!(res.ok(), &json!(["LearningFest", "Top100"]));
}

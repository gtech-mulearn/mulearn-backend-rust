//! Categories (`dashboard/category/`): Django's paged rows with the users'
//! names, the writes and their errors in `message.general`, the audit
//! rows, the refusal while an event uses one (W4-CAT-5) and 405 for the
//! combinations Django answered with a 500 (W4-CAT-1).

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{assert_405, audits, drop_audits, late_id, mark};
use crate::common::{Fixture, TestApp, admin, someone, token};

const P: &str = "dashboard/category";

/// The categories `WHERE filter` by id, as `CategoryListSerializer` writes them.
async fn expected(pool: &MySqlPool, filter: &str, bind: &str) -> Vec<Value> {
    type Row = (
        String,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
        String,
        String,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<chrono::DateTime<chrono::Utc>>,
    );
    let sql = format!(
        "SELECT c.id, cu.full_name, uu.full_name, c.name, c.description, c.entity_id, c.entity_type, c.updated_at, c.created_at
           FROM categories c LEFT JOIN user cu ON cu.id = c.created_by LEFT JOIN user uu ON uu.id = c.updated_by
          WHERE {filter} ORDER BY c.id"
    );
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(bind).fetch_all(pool).await.unwrap();
    rows.into_iter()
        .map(|(id, cb, ub, name, d, eid, et, u, c)| {
            json!({"id": id, "created_by": cb, "updated_by": ub, "name": name, "description": d, "entity_id": eid,
                   "entity_type": et, "updated_at": u.map(|t| drf_datetime(t.naive_utc())), "created_at": c.map(|t| drf_datetime(t.naive_utc()))})
        })
        .collect()
}

/// Removes the marked categories and their audit rows.
async fn cleanup(pool: &MySqlPool, mark: &str) {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM categories WHERE name LIKE CONCAT(?, '%')")
        .bind(mark)
        .fetch_all(pool)
        .await
        .unwrap();
    drop_audits(pool, &ids).await;
    sqlx::query("DELETE FROM categories WHERE name LIKE CONCAT(?, '%')").bind(mark).execute(pool).await.unwrap();
}

/// A category of the test's own; its id.
async fn insert(pool: &MySqlPool, by: &Fixture, name: &str) -> String {
    let id = late_id();
    sqlx::query(
        "INSERT INTO categories (id, name, description, entity_id, entity_type, created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, NULL, 'e1', 'event', ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(name)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn reads_page_rows_with_the_users_names() {
    let Some(t) = TestApp::start().await else { return };
    let (pool, m) = (&t.pool, mark("cr"));
    let by = admin(pool).await;
    let tok = token(&someone(pool).await);
    let ids = [insert(pool, &by, &format!("{m}a")).await, insert(pool, &by, &format!("{m}b")).await];
    let like = format!("%{m}%");
    let res = t.get(&format!("{P}/?search={m}&perPage=1&sortBy=name"), Some(&tok)).await;
    let want = expected(pool, "c.name LIKE ?", &like).await;
    assert_eq!(res.ok()["data"], json!(want[..1]));
    assert_eq!(
        res.ok()["pagination"],
        json!({"count": 2, "totalPages": 2, "isNext": true, "isPrev": false, "nextPage": 2})
    );
    let res = t.get(&format!("{P}/{}/", ids[1]), Some(&tok)).await;
    assert_eq!(Some(res.ok()), want.iter().find(|w| w["id"] == ids[1]));
    t.get(&format!("{P}/nope/"), Some(&tok)).await.assert_bad("Invalid Category id");
    assert_eq!(t.get(&format!("{P}/"), None).await.json["statusCode"], 1000);
    let combos = [
        ("PUT", format!("{P}/")),
        ("PATCH", format!("{P}/")),
        ("DELETE", format!("{P}/")),
        ("POST", format!("{P}/{}/", ids[0])),
    ];
    assert_405(&t, &token(&by), &combos).await;
    cleanup(pool, &m).await;
}

#[tokio::test]
async fn writes_check_fields_audit_and_refuse_a_delete_while_events_use_it() {
    let Some(t) = TestApp::start().await else { return };
    let (pool, m) = (&t.pool, mark("cw"));
    let by = admin(pool).await;
    let (tok, plain) = (token(&by), token(&someone(pool).await));
    let body = json!({"name": format!("{m}x"), "entity_id": "e", "entity_type": "event"});
    let res = t.json("POST", &format!("{P}/"), Some(&plain), &body).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(ROLE_REQUIRED_MESSAGE)));
    let res = t.json("POST", &format!("{P}/"), Some(&tok), &json!({"name": "", "entity_type": "Event"})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        res.json["message"]["general"],
        json!([{"name": ["This field may not be blank."], "entity_id": ["This field is required."],
                "entity_type": ["\"Event\" is not a valid choice."]}])
    );

    let res = t.json("POST", &format!("{P}/"), Some(&tok), &body).await;
    assert_eq!(res.general(), Some("Category created successfully"), "{}", res.json);
    assert_eq!(
        res.ok(),
        &json!({"name": format!("{m}x"), "description": null, "entity_id": "e", "entity_type": "event"})
    );
    let made: String = sqlx::query_scalar("SELECT id FROM categories WHERE name = ?")
        .bind(format!("{m}x"))
        .fetch_one(pool)
        .await
        .unwrap();
    let (action, actor, old, new) = audits(pool, "categories", &made).await.remove(0);
    assert_eq!(
        (action.as_str(), actor, old, new.clone()),
        ("CATEGORY_CREATE", by.id.clone(), Value::Null, res.ok().clone())
    );
    let one = format!("{P}/{made}/");

    // PUT needs every field; PATCH only what it changes.
    let res = t.json("PUT", &one, Some(&tok), &json!({"name": format!("{m}y")})).await;
    assert_eq!(
        res.json["message"]["general"],
        json!([{"entity_id": ["This field is required."], "entity_type": ["This field is required."]}])
    );
    let res = t.json("PATCH", &one, Some(&tok), &json!({"description": "about"})).await;
    assert_eq!(res.general(), Some("Category updated successfully"));
    assert_eq!(res.ok()["description"], "about");
    let res = t
        .json("PUT", &one, Some(&tok), &json!({"name": format!("{m}y"), "entity_id": "f", "entity_type": "event"}))
        .await;
    assert_eq!(
        res.ok(),
        &json!({"name": format!("{m}y"), "description": "about", "entity_id": "f", "entity_type": "event"})
    );
    // Audit rows of one second come in id order, so the edits are compared as a set.
    let mut edits: Vec<(Value, Value)> = audits(pool, "categories", &made)
        .await
        .into_iter()
        .filter(|r| r.0 == "CATEGORY_UPDATE")
        .map(|r| (r.2, r.3))
        .collect();
    edits.sort_by_key(|e| e.1.to_string());
    assert_eq!(
        edits,
        [
            (json!({"description": null}), json!({"description": "about"})),
            (json!({"name": format!("{m}x"), "entity_id": "e"}), json!({"name": format!("{m}y"), "entity_id": "f"})),
        ]
    );
    assert_eq!(expected(pool, "c.id = ?", &made).await[0]["description"], "about");
    t.json("PATCH", &format!("{P}/nope/"), Some(&tok), &json!({})).await.assert_bad("Invalid Category id");

    // An event of the test's own (a deleted draft no list shows) holds it.
    let event = late_id();
    sqlx::query(
        "INSERT INTO events (id, name, title, start_datetime, end_datetime, organiser_type, category_id, deleted_at,
                             created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP() + INTERVAL 1 HOUR, 'admin', ?, UTC_TIMESTAMP(), ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&event)
    .bind(&m)
    .bind(&m)
    .bind(&made)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    let res = t.json("DELETE", &one, Some(&tok), &Value::Null).await;
    sqlx::query("DELETE FROM events WHERE id = ?").bind(&event).execute(pool).await.unwrap();
    res.assert_bad("This category is in use (events: 1) and cannot be deleted.");
    let res = t.json("DELETE", &one, Some(&tok), &Value::Null).await;
    assert_eq!(res.general(), Some("Category deleted successfully"), "{}", res.json);
    let last = audits(pool, "categories", &made).await.pop().unwrap();
    assert_eq!(
        (last.0.as_str(), last.2["name"].clone(), last.3),
        ("CATEGORY_DELETE", json!(format!("{m}y")), Value::Null)
    );
    t.json("DELETE", &one, Some(&tok), &Value::Null).await.assert_bad("Invalid Category id");
    drop_audits(pool, &[made]).await;
    cleanup(pool, &m).await;
}

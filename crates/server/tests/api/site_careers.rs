//! Public career lab: ongoing and previous hiring posts against SQL, the
//! filters, search and sort, and the keys DRF leaves out without a creator.

use serde_json::Value;
use sqlx::MySqlPool;

use crate::common::{TestApp, pick};

async fn ids(pool: &MySqlPool, filter: &str, order: &str) -> Vec<String> {
    let sql = format!("SELECT h.id FROM hiring h WHERE {filter} ORDER BY {order}");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_all(pool).await.unwrap()
}

fn shown(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|j| j["id"].as_str().unwrap().to_owned()).collect()
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

const ON: &str = "h.lastdate >= UTC_DATE()";
const OFF: &str = "h.lastdate < UTC_DATE()";
const NEWEST: &str = "h.posted_date DESC, h.id";

/// One test: the last step adds a post the other steps would otherwise see.
#[tokio::test]
async fn career_lab_lists() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;

    let res = t.get("public/career-lab/ongoing/?perPage=1000", None).await;
    assert_eq!(shown(res.ok()), ids(pool, ON, NEWEST).await);
    let first = &res.ok()["data"][0];
    assert_eq!(
        keys(first),
        [
            "id",
            "posted_date",
            "role",
            "organization",
            "title",
            "location",
            "lastdate",
            "applylink",
            "jdlink",
            "duration",
            "remuneration",
            "vacancies",
            "created_by",
            "created_at",
            "updated_by",
            "updated_at",
        ]
    );
    let name: String =
        sqlx::query_scalar("SELECT u.full_name FROM hiring h JOIN `user` u ON u.id = h.created_by_id WHERE h.id = ?")
            .bind(first["id"].as_str())
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(first["created_by"], name.as_str());

    let res = t.get("public/career-lab/previous/?perPage=1000", None).await;
    assert_eq!(shown(res.ok()), ids(pool, OFF, NEWEST).await);
    assert_eq!(
        keys(&res.ok()["data"][0]),
        [
            "id",
            "role",
            "organization",
            "title",
            "location",
            "lastdate",
            "remuneration",
            "vacancies",
            "duration",
            "extracontent",
            "created_by",
            "created_at",
            "updated_by",
            "updated_at",
        ]
    );

    // Filters, search and sort.
    let cases = [
        ("status=previous", format!("{ON} AND {OFF}"), NEWEST),
        ("role=intern", format!("{ON} AND h.role LIKE '%intern%'"), NEWEST),
        ("min_vacancies=3&max_vacancies=nope", format!("{ON} AND h.vacancies >= 3"), NEWEST),
        ("lastdate_to=2099-1-1&posted_date_from=2026-02-30", format!("{ON} AND h.lastdate <= '2099-01-01'"), NEWEST),
        (
            "search=data",
            format!(
                "{ON} AND (h.role LIKE '%data%' OR h.organization LIKE '%data%' OR h.title LIKE '%data%' OR h.location LIKE '%data%')"
            ),
            NEWEST,
        ),
        ("sortBy=organization", ON.to_owned(), "h.organization, h.id"),
        ("sortBy=-lastdate", ON.to_owned(), "h.lastdate DESC, h.id"),
        ("sortBy=nothing", ON.to_owned(), NEWEST),
    ];
    for (query, filter, order) in cases {
        let res = t.get(&format!("public/career-lab/ongoing/?perPage=1000&{query}"), None).await;
        assert_eq!(shown(res.ok()), ids(pool, &filter, order).await, "{query}");
    }

    // A post without a creator: the key is left out; the editor stays.
    let editor = pick(pool, "1 = 1", 350).await;
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..20];
    let id = format!("w1t-{tag}");
    sqlx::query(
        "INSERT INTO hiring (id, posted_date, role, organization, lastdate, created_by_id, created_at, updated_by_id, updated_at)
         VALUES (?, NULL, ?, 'W1 Test Org', '2099-12-31', NULL, UTC_TIMESTAMP(6), ?, UTC_TIMESTAMP(6))",
    )
    .bind(&id)
    .bind(format!("Role {tag}"))
    .bind(&editor.id)
    .execute(pool)
    .await
    .unwrap();
    let res = t.get(&format!("public/career-lab/ongoing/?search={tag}"), None).await;
    sqlx::query("DELETE FROM hiring WHERE id = ?").bind(&id).execute(pool).await.unwrap();
    let post = &res.ok()["data"][0];
    assert_eq!(post["id"], id.as_str());
    assert!(post.get("created_by").is_none(), "{post}");
    assert!(post.get("updated_by").is_some_and(Value::is_string), "{post}");
    assert_eq!(post["posted_date"], Value::Null);
}

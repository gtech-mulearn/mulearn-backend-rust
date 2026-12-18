//! Community partners (`dashboard/community-partner/`): the public reads
//! against SQL written here, the writes and their DRF errors, per-IG leads
//! (ADR 0032) and link edits at once.
//!
//! Rows a test writes are named with its mark (`w1-cp-…`) and removed by
//! name, links with them. Writes link only groups no other test reads
//! partners of (IOT, MOB, PM, UIUX); the IG detail test reads HW's.

mod races;
mod reads;
mod scope;
mod writes;

use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{Res, TestApp, settled};

const P: &str = "dashboard/community-partner";

/// Removes the partners named with `mark` and their links.
async fn cleanup(pool: &MySqlPool, mark: &str) {
    sqlx::query("DELETE FROM community_partner WHERE name LIKE CONCAT(?, '%')").bind(mark).execute(pool).await.unwrap();
}

/// The id of the group with this exact code.
async fn group(pool: &MySqlPool, code: &str) -> String {
    sqlx::query_scalar("SELECT id FROM interest_group WHERE code = BINARY ?").bind(code).fetch_one(pool).await.unwrap()
}

/// The id of the partner named `name`.
async fn partner_named(pool: &MySqlPool, name: &str) -> String {
    sqlx::query_scalar("SELECT id FROM community_partner WHERE name = ?").bind(name).fetch_one(pool).await.unwrap()
}

/// The partner's linked group ids, sorted.
async fn links(pool: &MySqlPool, partner: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT ig_id FROM ig_community_partner_link WHERE community_partner_id = ? ORDER BY ig_id")
        .bind(partner)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[derive(sqlx::FromRow)]
struct Expected {
    id: String,
    name: String,
    logo_key: Option<String>,
    description: Option<String>,
    linkedin: Option<String>,
    github: Option<String>,
    website: Option<String>,
    instagram: Option<String>,
    created_at: chrono::NaiveDateTime,
    updated_at: chrono::NaiveDateTime,
}

/// The partners `WHERE filter ORDER BY order` as the read serializer writes
/// them, each with its groups from a query of its own.
async fn expected(pool: &MySqlPool, filter: &str, order: &str, binds: &[&str]) -> Vec<Value> {
    let sql = format!("SELECT * FROM community_partner p WHERE {filter} ORDER BY {order}");
    let mut query = sqlx::query_as::<_, Expected>(sqlx::AssertSqlSafe(sql));
    for b in binds {
        query = query.bind(b);
    }
    let mut items = Vec::new();
    for p in query.fetch_all(pool).await.unwrap() {
        let groups: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT g.id, g.name, g.code FROM ig_community_partner_link l JOIN interest_group g ON g.id = l.ig_id
             WHERE l.community_partner_id = ? ORDER BY g.id",
        )
        .bind(&p.id)
        .fetch_all(pool)
        .await
        .unwrap();
        let groups: Vec<Value> =
            groups.into_iter().map(|(id, name, code)| json!({"id": id, "name": name, "code": code})).collect();
        items.push(json!({
            "id": p.id, "name": p.name, "logo_key": p.logo_key, "description": p.description,
            "linkedin": p.linkedin, "github": p.github, "website": p.website, "instagram": p.instagram,
            "interest_groups": groups,
            "created_at": platform::time::drf_datetime(p.created_at),
            "updated_at": platform::time::drf_datetime(p.updated_at),
        }));
    }
    items
}

/// The other partner tests' rows: the list checks leave them out, as they
/// change while a list is read.
const OTHERS: &str = "w1-cp-";

/// The list at `query` (one page of up to 1000) and its count, without the
/// other tests' rows, equal the oracle's rows.
async fn same_list(t: &TestApp, query: &str, filter: &str, order: &str, binds: &[&str]) {
    let path = format!("{P}/?perPage=1000&{query}");
    let filter = format!("({filter}) AND p.name NOT LIKE '{OTHERS}%'");
    settled(
        || async {
            let rows = expected(&t.pool, &filter, order, binds).await;
            let count = rows.len();
            json!({"data": rows, "count": count})
        },
        || async {
            let res = t.get(&path, None).await;
            let body = res.ok();
            let all = body["data"].as_array().unwrap();
            let rows: Vec<&Value> = all.iter().filter(|p| !p["name"].as_str().unwrap().starts_with(OTHERS)).collect();
            let count = body["pagination"]["count"].as_u64().unwrap() - (all.len() - rows.len()) as u64;
            ((), json!({"data": rows, "count": count}))
        },
    )
    .await;
}

/// A failed write: `general` is "Invalid data." and the field errors sit beside it.
#[track_caller]
fn invalid(res: &Res, fields: &Value) {
    assert_eq!(res.status, 400, "{}", res.json);
    let mut want = json!({"general": ["Invalid data."]});
    for (k, v) in fields.as_object().unwrap() {
        want[k] = v.clone();
    }
    assert_eq!(res.json["message"], want);
}

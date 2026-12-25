//! Organisation routes: affiliations on both route sets, organisation
//! records and their lists, departments, organisation requests, merges,
//! transfers, the import, the partner lists and the alias paths.
//!
//! Each test titles what it makes with a fresh [`mark`]; list tests give
//! their organisations a type of their own ([`kind_of`]), which no other
//! list shows. [`drop_marked`] removes all of it, its audit rows too, when
//! the test ends.

mod affiliation;
mod aliases;
mod departments;
mod imports;
mod institute_deletes;
mod institute_writes;
mod institutes;
mod merges;
mod partner;
mod requests;
mod transfers;

use axum::body::Body;
use axum::http::Request;
use serde_json::Value;
use sqlx::MySqlPool;

use crate::common::{Fixture, Res, TestApp};

/// `dashboard/affiliation/` (under `/api/v1/`).
pub const A: &str = "dashboard/affiliation";
/// The organisation set's affiliation routes.
pub const O: &str = "dashboard/organisation/institutes/org/affiliation";
/// `dashboard/organisation/institutes/`.
pub const I: &str = "dashboard/organisation/institutes";
/// `dashboard/organisation/` (departments and requests).
pub const ORG: &str = "dashboard/organisation";

/// A title prefix no other test or seed row uses.
pub fn mark() -> String {
    format!("W3A{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// An organisation type of `mark`'s own (it fits the 25 characters).
pub fn kind_of(mark: &str) -> String {
    format!("W3T{}", &mark[3..])
}

/// A fresh organisation code (12 characters).
pub fn code() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_owned()
}

/// An affiliation titled `title`, made by `by`; its id.
pub async fn affiliation(pool: &MySqlPool, title: &str, by: &Fixture) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO org_affiliation (id, title, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(title)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// An organisation of affiliation `affiliation`, titled `title`.
pub async fn organisation(pool: &MySqlPool, title: &str, affiliation: &str, by: &Fixture) {
    let id = org(pool, title, "W3T Test", None, by).await.0;
    sqlx::query("UPDATE organization SET affiliation_id = ? WHERE id = ?")
        .bind(affiliation)
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

/// An organisation titled `title` of type `kind`, maybe in `district`:
/// `(id, code)`.
pub async fn org(pool: &MySqlPool, title: &str, kind: &str, district: Option<&str>, by: &Fixture) -> (String, String) {
    let (id, code) = (uuid::Uuid::new_v4().to_string(), code());
    sqlx::query(
        "INSERT INTO organization (id, title, code, org_type, district_id, updated_by, updated_at, created_by,
                                   created_at)
         VALUES (?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(title)
    .bind(&code)
    .bind(kind)
    .bind(district)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    (id, code)
}

/// The `n`-th seeded district by id with its zone, state and country:
/// `[district, zone, state, country]`, each `(id, name)`.
pub async fn place(pool: &MySqlPool, n: u32) -> [(String, String); 4] {
    type Chain = (String, String, String, String, String, String, String, String);
    let chain: Chain = sqlx::query_as(
        "SELECT d.id, d.name, z.id, z.name, s.id, s.name, c.id, c.name FROM district d
           JOIN zone z ON z.id = d.zone_id JOIN state s ON s.id = z.state_id JOIN country c ON c.id = s.country_id
          ORDER BY d.id LIMIT 1 OFFSET ?",
    )
    .bind(n)
    .fetch_one(pool)
    .await
    .unwrap();
    [(chain.0, chain.1), (chain.2, chain.3), (chain.4, chain.5), (chain.6, chain.7)]
}

/// A department titled `title`; its id.
pub async fn department(pool: &MySqlPool, title: &str, by: &Fixture) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO department (id, title, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(title)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// `user`'s membership of `org`, made at `minutes` ago; its id.
pub async fn member(pool: &MySqlPool, user: &Fixture, org: &str, department: Option<&str>, minutes: i64) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, department_id, verified, is_alumni, created_by,
                                             created_at)
         VALUES (?, ?, ?, ?, 1, 0, ?, UTC_TIMESTAMP() - INTERVAL ? MINUTE)",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(org)
    .bind(department)
    .bind(&user.id)
    .bind(minutes)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Sends `req` while another transaction makes `change` (its one `?` bound
/// to `key`) and commits it 300 ms later. A request that locks the row before
/// it reads it sees the change; one that reads it unlocked sees the row as
/// it was.
pub async fn behind_a_commit(t: &TestApp, change: &str, key: &str, req: Request<Body>) -> Res {
    let mut holder = t.pool.begin().await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(change)).bind(key).execute(&mut *holder).await.unwrap();
    let (res, ()) = tokio::join!(t.call(req), async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        holder.commit().await.unwrap();
    });
    res
}

/// One audit row: `(action, actor, subject, old_data, new_data)`.
pub type Audit = (String, String, Option<String>, Value, Value);

/// The audit rows about row `id` of `entity`, oldest first (by the second:
/// rows of one second come by action, so a create comes before its edit).
pub async fn audits(pool: &MySqlPool, entity: &str, id: &str) -> Vec<Audit> {
    type Stored = (String, String, Option<String>, Option<String>, Option<String>);
    let rows: Vec<Stored> = sqlx::query_as(
        "SELECT action_type, actor_user_id, subject_user_id, CAST(old_data AS CHAR), CAST(new_data AS CHAR)
           FROM system_action_log WHERE entity_name = ? AND entity_id = ?
          ORDER BY created_at, action_type, id",
    )
    .bind(entity)
    .bind(id)
    .fetch_all(pool)
    .await
    .unwrap();
    let parse = |t: Option<String>| t.map_or(Value::Null, |t| serde_json::from_str(&t).unwrap());
    rows.into_iter().map(|(a, b, s, o, n)| (a, b, s, parse(o), parse(n))).collect()
}

/// The ids `sql` selects, its one `?` bound to `like`.
async fn ids(pool: &MySqlPool, sql: &str, like: &str) -> Vec<String> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(like).fetch_all(pool).await.unwrap()
}

/// Everything titled `mark...` (organisation requests, organisations,
/// departments, affiliations), the requests mapped onto those
/// organisations, and the audit rows about them and about the ids in `gone`
/// (rows a test deleted). Read first, then deleted by id: a filtered delete
/// locks every row it scans.
pub async fn drop_marked(pool: &MySqlPool, mark: &str, gone: &[&str]) {
    let like = format!("{mark}%");
    let orgs = ids(pool, "SELECT id FROM organization WHERE title LIKE ?", &like).await;
    let mut requests = ids(pool, "SELECT id FROM unverified_organization WHERE title LIKE ?", &like).await;
    if !orgs.is_empty() {
        let sql = "SELECT id FROM unverified_organization WHERE org_id IN ({ids})";
        let mapped = platform::sql::fetch_in::<(String,), _>(pool, sql, &[], &orgs).await.unwrap();
        requests.extend(mapped.into_iter().map(|(id,)| id));
    }
    let departments = ids(pool, "SELECT id FROM department WHERE title LIKE ?", &like).await;
    let affiliations = ids(pool, "SELECT id FROM org_affiliation WHERE title LIKE ?", &like).await;
    let mut every: Vec<String> =
        [&orgs, &requests, &departments, &affiliations].into_iter().flatten().cloned().collect();
    every.extend(gone.iter().map(|g| (*g).to_owned()));
    for (sql, keys) in [
        ("DELETE FROM system_action_log WHERE entity_id IN ({ids})", &every),
        ("DELETE FROM unverified_organization WHERE id IN ({ids})", &requests),
        ("DELETE FROM organization WHERE id IN ({ids})", &orgs),
        ("DELETE FROM department WHERE id IN ({ids})", &departments),
        ("DELETE FROM org_affiliation WHERE id IN ({ids})", &affiliations),
    ] {
        if !keys.is_empty() {
            platform::sql::query_in(sql, &[], keys).execute(pool).await.unwrap();
        }
    }
}

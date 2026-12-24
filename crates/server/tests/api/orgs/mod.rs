//! Organisation routes: affiliations, on both route sets.
//!
//! Each test makes its own affiliations, titled with a fresh [`mark`], and
//! the organisations that use them (of a type no list shows), and removes
//! them and their audit rows when it ends.

mod affiliation;

use sqlx::MySqlPool;

use crate::common::Fixture;

/// `dashboard/affiliation/` (under `/api/v1/`).
pub const A: &str = "dashboard/affiliation";
/// The organisation set's affiliation routes.
pub const O: &str = "dashboard/organisation/institutes/org/affiliation";

/// A title prefix no other test or seed row uses.
pub fn mark() -> String {
    format!("W3A{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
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
    let code = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
    sqlx::query(
        "INSERT INTO organization (id, title, code, org_type, affiliation_id, updated_by, updated_at, created_by,
                                   created_at)
         VALUES (UUID(), ?, ?, 'W3T Test', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(title)
    .bind(code)
    .bind(affiliation)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
}

/// The affiliations and organisations titled `mark...`, the audit rows
/// about them and about the ids in `gone` (affiliations a test deleted).
pub async fn drop_marked(pool: &MySqlPool, mark: &str, gone: &[&str]) {
    let like = format!("{mark}%");
    sqlx::query("DELETE FROM organization WHERE title LIKE ?").bind(&like).execute(pool).await.unwrap();
    let mut ids: Vec<String> = sqlx::query_scalar("SELECT id FROM org_affiliation WHERE title LIKE ?")
        .bind(&like)
        .fetch_all(pool)
        .await
        .unwrap();
    ids.extend(gone.iter().map(|g| (*g).to_owned()));
    if ids.is_empty() {
        return;
    }
    for sql in [
        "DELETE FROM system_action_log WHERE entity_name = 'org_affiliation' AND entity_id IN ({ids})",
        "DELETE FROM org_affiliation WHERE id IN ({ids})",
    ] {
        platform::sql::query_in(sql, &[], &ids).execute(pool).await.unwrap();
    }
}

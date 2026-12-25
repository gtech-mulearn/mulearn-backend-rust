//! Merges (`merge_organizations/{organisation_id}/`): the preview, the
//! merge, their refusals, and the list of columns a merge moves.

use std::collections::BTreeSet;

use axum::http::StatusCode;
use orgs::institute::write::Stored;
use orgs::merge::relations::RELATIONS;
use orgs::merge::run::lock_pair;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{ORG, audits, drop_marked, mark, member, org};
use crate::common::{Fixture, TestApp, adding_accounts, admin, drop_account, someone, throwaway, token};

/// The tables these tests fill, children first.
pub const FILLED: [&str; 6] =
    ["orgbot_tasks", "orgbot_channel", "campus_ig_chapter", "org_discord_link", "college", "user_organization_link"];

/// Runs `sql` with its `?` bound to a new id and then `values`; the id.
pub async fn add(pool: &MySqlPool, sql: &str, values: &[&str]) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let q = values.iter().fold(sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id.clone()), |q, v| q.bind(v.to_string()));
    q.execute(pool).await.unwrap();
    id
}

/// `org`'s `college` row.
pub async fn college(pool: &MySqlPool, org: &str, by: &Fixture) -> String {
    let sql = "INSERT INTO college (id, level, org_id, updated_by, updated_at, created_by, created_at)
               VALUES (?, 0, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())";
    add(pool, sql, &[org, &by.id, &by.id]).await
}

/// `org`'s Discord link.
pub async fn discord(pool: &MySqlPool, org: &str, by: &Fixture) -> String {
    let sql = "INSERT INTO org_discord_link (id, discord_id, org_id, updated_by, updated_at, created_by, created_at)
               VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())";
    add(pool, sql, &[&mark(), org, &by.id, &by.id]).await
}

/// `org`'s chapter of interest group `ig`.
pub async fn chapter(pool: &MySqlPool, org: &str, ig: &str, by: &Fixture) -> String {
    let sql = "INSERT INTO campus_ig_chapter (id, org_id, ig_id, created_by, created_at, updated_by, updated_at)
               VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())";
    add(pool, sql, &[org, ig, &by.id, &by.id]).await
}

/// `org`'s bot channel and bot task (a table with no key to `organization`).
pub async fn bot(pool: &MySqlPool, org: &str, by: &Fixture) -> (String, String) {
    let sql =
        "INSERT INTO orgbot_channel (id, name, discord_id, org_id, updated_by, updated_at, created_by, created_at)
               VALUES (?, 'W3A bot', ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())";
    let channel = add(pool, sql, &[&mark(), org, &by.id, &by.id]).await;
    let sql = "INSERT INTO orgbot_tasks (id, title, hashtag, description, org_id, updated_by, updated_at, created_by,
                                        created_at)
               VALUES (?, 'W3A task', '#w3a', 'd', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())";
    (channel, add(pool, sql, &[org, &by.id, &by.id]).await)
}

/// The ids of `table`'s rows naming `org`, by id.
pub async fn ids_in(pool: &MySqlPool, table: &str, org: &str) -> Vec<String> {
    let sql = format!("SELECT id FROM `{table}` WHERE org_id = ? ORDER BY id");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(org).fetch_all(pool).await.unwrap()
}

/// Removes the [`FILLED`] rows naming `orgs`.
pub async fn clean(pool: &MySqlPool, orgs: &[&str]) {
    for table in FILLED {
        let sql = format!("DELETE FROM `{table}` WHERE org_id IN ({{ids}})");
        platform::sql::query_in(&sql, &[], orgs).execute(pool).await.unwrap();
    }
}

/// Two interest group ids.
pub async fn two_igs(pool: &MySqlPool) -> (String, String) {
    let igs: Vec<String> =
        sqlx::query_scalar("SELECT id FROM interest_group ORDER BY id LIMIT 2").fetch_all(pool).await.unwrap();
    (igs[0].clone(), igs[1].clone())
}

/// Whether organisation `id` still exists.
pub async fn exists(pool: &MySqlPool, id: &str) -> bool {
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organization WHERE id = ?").bind(id).fetch_one(pool).await.unwrap();
    n == 1
}

/// `(user_id, verified)` of `org`'s memberships, by user.
async fn links(pool: &MySqlPool, org: &str) -> Vec<(String, bool)> {
    sqlx::query_as("SELECT user_id, verified FROM user_organization_link WHERE org_id = ? ORDER BY user_id")
        .bind(org)
        .fetch_all(pool)
        .await
        .unwrap()
}

fn line(model: &str, field: &str, action: &str, ids: &[&String]) -> Value {
    json!({"model": model, "field_name": field, "count": ids.len(), "action": action, "instance_ids": ids})
}

#[tokio::test]
async fn a_merge_moves_every_row_once_and_the_destination_keeps_its_own() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let (both, only) = (throwaway(&t.pool, "w4mrg").await, throwaway(&t.pool, "w4mrg").await);
    let (dest, _) = org(&t.pool, &format!("{m} dest"), "College", None, &by).await;
    let (source, source_code) = org(&t.pool, &format!("{m} source"), "college", None, &by).await;
    let (ig1, ig2) = two_igs(&t.pool).await;
    sqlx::query("UPDATE user_organization_link SET verified = 0 WHERE id = ?")
        .bind(member(&t.pool, &both, &dest, None, 5).await)
        .execute(&t.pool)
        .await
        .unwrap();
    let both_source = member(&t.pool, &both, &source, None, 4).await;
    let only_source = member(&t.pool, &only, &source, None, 3).await;
    let dest_college = college(&t.pool, &dest, &by).await;
    let source_college = college(&t.pool, &source, &by).await;
    let dest_discord = discord(&t.pool, &dest, &by).await;
    let source_discord = discord(&t.pool, &source, &by).await;
    let dest_chapter = chapter(&t.pool, &dest, &ig1, &by).await;
    let (same_ig, other_ig) = (chapter(&t.pool, &source, &ig1, &by).await, chapter(&t.pool, &source, &ig2, &by).await);
    let (channel, task) = bot(&t.pool, &source, &by).await;

    let path = format!("{ORG}/merge_organizations/{dest}/");
    let res = t.get(&format!("{path}?source_org={}", source_code.to_uppercase()), Some(&tok)).await;
    let summary = json!([
        line("userorganizationlink", "org", "update", &[&only_source]),
        line("userorganizationlink", "org", "delete", &[&both_source]),
        line("college", "org", "delete", &[&source_college]),
        line("orgdiscordlink", "org", "delete", &[&source_discord]),
        line("campusigchapter", "org", "update", &[&other_ig]),
        line("campusigchapter", "org", "delete", &[&same_ig]),
        line("orgbot_channel", "org_id", "update", &[&channel]),
        line("orgbot_tasks", "org_id", "update", &[&task]),
    ]);
    assert_eq!(res.ok(), &json!({"update_summary": summary, "source_org": source_code}), "the source's rows (Q4)");

    let res = t.json("PATCH", &path, Some(&tok), &json!({"source_org": source_code})).await;
    assert_eq!(res.ok(), &json!({}));
    assert_eq!(res.general(), Some(format!("Organizations merged successfully into {m} dest.").as_str()));
    assert!(!exists(&t.pool, &source).await, "the source is gone");
    let mut want = vec![(both.id.clone(), true), (only.id.clone(), true)];
    want.sort();
    assert_eq!(links(&t.pool, &dest).await, want, "one verified link each (W3-ORG-6)");
    assert_eq!(ids_in(&t.pool, "college", &dest).await, [dest_college], "the destination's own (Q3)");
    assert_eq!(ids_in(&t.pool, "org_discord_link", &dest).await, [dest_discord]);
    let mut chapters = vec![dest_chapter, other_ig];
    chapters.sort();
    assert_eq!(ids_in(&t.pool, "campus_ig_chapter", &dest).await, chapters, "one chapter per group");
    assert_eq!(ids_in(&t.pool, "orgbot_channel", &dest).await, [channel], "tables with no key move too");
    assert_eq!(ids_in(&t.pool, "orgbot_tasks", &dest).await, [task]);
    let audit = audits(&t.pool, "organization", &source).await;
    assert_eq!(audit.len(), 1);
    assert_eq!((audit[0].0.as_str(), audit[0].1.as_str()), ("ORG_MERGE", by.id.as_str()));
    assert_eq!(audit[0].3["code"], json!(source_code));
    assert_eq!(
        audit[0].4,
        json!({"into": dest, "moved": {"user_organization_link.org_id": 1, "campus_ig_chapter.org_id": 1,
                "orgbot_channel.org_id": 1, "orgbot_tasks.org_id": 1},
               "deleted": {"user_organization_link.org_id": 1, "college.org_id": 1, "org_discord_link.org_id": 1,
                "campus_ig_chapter.org_id": 1}})
    );
    clean(&t.pool, &[&dest, &source]).await;
    drop_marked(&t.pool, &m, &[&source]).await;
    drop_account(&t.pool, &both).await;
    drop_account(&t.pool, &only).await;
}

#[tokio::test]
async fn only_a_college_keeps_a_college_row_and_one_without_gains_it() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let (dest, _) = org(&t.pool, &format!("{m} dest"), "School", None, &by).await;
    let (source, source_code) = org(&t.pool, &format!("{m} source"), "School", None, &by).await;
    let stray = college(&t.pool, &source, &by).await;
    let source_discord = discord(&t.pool, &source, &by).await;
    let path = format!("{ORG}/merge_organizations/{dest}/");
    let res = t.get(&format!("{path}?source_org={source_code}"), Some(&tok)).await;
    let summary = json!([
        line("college", "org", "delete", &[&stray]),
        line("orgdiscordlink", "org", "update", &[&source_discord])
    ]);
    assert_eq!(res.ok()["update_summary"], summary);
    t.json("PATCH", &path, Some(&tok), &json!({"source_org": source_code})).await.ok();
    assert_eq!(ids_in(&t.pool, "college", &dest).await, Vec::<String>::new(), "a School keeps none");
    assert_eq!(ids_in(&t.pool, "college", &source).await, Vec::<String>::new());
    assert_eq!(ids_in(&t.pool, "org_discord_link", &dest).await, [source_discord], "moved: the destination had none");
    let audit = audits(&t.pool, "organization", &source).await;
    let counts = (&audit[0].4["moved"], &audit[0].4["deleted"]);
    assert_eq!(counts, (&json!({"org_discord_link.org_id": 1}), &json!({"college.org_id": 1})), "deleted, not moved");

    let (into, _) = org(&t.pool, &format!("{m} college"), "College", None, &by).await;
    let (from, from_code) = org(&t.pool, &format!("{m} other college"), "College", None, &by).await;
    let path = format!("{ORG}/merge_organizations/{into}/");
    t.json("PATCH", &path, Some(&tok), &json!({"source_org": from_code})).await.ok();
    assert_eq!(ids_in(&t.pool, "college", &into).await.len(), 1, "a College without one gains its college row");
    clean(&t.pool, &[&dest, &source, &into, &from]).await;
    drop_marked(&t.pool, &m, &[&source, &from]).await;
}

#[tokio::test]
async fn a_pair_locked_after_one_went_holds_only_the_other() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let m = mark();
    let (dest, _) = org(&t.pool, &format!("{m} dest"), "School", None, &by).await;
    let (source, _) = org(&t.pool, &format!("{m} source"), "School", None, &by).await;
    let mut tx = t.pool.begin().await.unwrap();
    let ids = |(d, s): (Option<Stored>, Option<Stored>)| (d.map(|o| o.id), s.map(|o| o.id));
    let both = lock_pair(&mut tx, &dest, &source).await.unwrap();
    assert_eq!(ids(both), (Some(dest.clone()), Some(source.clone())));
    let gone_source = lock_pair(&mut tx, &dest, "nope").await.unwrap();
    assert_eq!(ids(gone_source), (Some(dest.clone()), None), "the source went");
    let gone_dest = lock_pair(&mut tx, "nope", &source).await.unwrap();
    assert_eq!(ids(gone_dest), (None, Some(source.clone())), "the destination went");
    tx.rollback().await.unwrap();
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn merges_refuse_unknown_and_identical_organisations_and_strangers() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let (dest, dest_code) = org(&t.pool, &format!("{m} dest"), "School", None, &by).await;
    let (other, other_code) = org(&t.pool, &format!("{m} company"), "Company", None, &by).await;
    let link = discord(&t.pool, &dest, &by).await;
    let path = format!("{ORG}/merge_organizations/{dest}/");
    let field =
        |res: &crate::common::Res| res.json["message"]["general"][0]["source_org"][0].as_str().map(str::to_owned);
    t.get(&format!("{ORG}/merge_organizations/nope/?source_org={dest_code}"), Some(&tok))
        .await
        .assert_bad("An organization with the given id doesn't exist");
    let res = t.json("PATCH", &format!("{ORG}/merge_organizations/nope/"), Some(&tok), &json!({})).await;
    res.assert_bad("An organization with the given id doesn't exist");
    for (query, want) in [
        ("", "This field is required."),
        ("?source_org=", "This field may not be null."),
        ("?source_org=nope-code", "An organization with the given code doesn't exist"),
        (&format!("?source_org={}", dest_code.to_uppercase())[..], "You can't merge an organization into itself."),
        (&format!("?source_org={other_code}")[..], "You can't merge organizations of different types."),
    ] {
        let res = t.get(&format!("{path}{query}"), Some(&tok)).await;
        assert_eq!((res.status, field(&res).as_deref()), (StatusCode::BAD_REQUEST, Some(want)), "{query}");
    }
    for (body, want) in [
        (json!({}), "This field is required."),
        (json!({"source_org": null}), "This field may not be null."),
        (json!({"source_org": dest_code}), "You can't merge an organization into itself."),
        (json!({"source_org": other_code}), "You can't merge organizations of different types."),
    ] {
        let res = t.json("PATCH", &path, Some(&tok), &body).await;
        assert_eq!((res.status, field(&res).as_deref()), (StatusCode::BAD_REQUEST, Some(want)), "{body}");
    }
    let res = t.json("PATCH", &path, Some(&tok), &json!(["x"])).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(res.json["message"]["general"][0]["non_field_errors"].is_array(), "{}", res.json);
    let stranger = token(&someone(&t.pool).await);
    for (method, body) in [("GET", Value::Null), ("PATCH", json!({"source_org": "x"}))] {
        let res = t.json(method, &path, Some(&stranger), &body).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{method}");
        assert_eq!(res.general(), Some("You do not have the required role to access this page."));
        let res = t.json(method, &path, None, &body).await;
        assert!(matches!(res.status.as_u16(), 401 | 403) && res.json["hasError"] == true, "{method}: {}", res.json);
    }
    let res = t.json("POST", &path, Some(&tok), &json!({})).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(exists(&t.pool, &dest).await && exists(&t.pool, &other).await, "nothing was merged (W4-ORG-8)");
    assert_eq!(ids_in(&t.pool, "org_discord_link", &dest).await, [link]);
    assert_eq!(audits(&t.pool, "organization", &dest).await.len(), 0);
    clean(&t.pool, &[&dest]).await;
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn every_column_naming_an_organisation_is_merged() {
    let Some(t) = TestApp::start().await else { return };
    let keyed: Vec<(String, String)> = sqlx::query_as(
        "SELECT CAST(table_name AS CHAR), CAST(column_name AS CHAR) FROM information_schema.key_column_usage
          WHERE table_schema = DATABASE() AND referenced_table_name = 'organization'",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    // Columns naming an organisation with no key to it.
    let unkeyed = [("company", "org_id"), ("company_collaboration", "target_org_id"), ("orgbot_tasks", "org_id")];
    let mut want: BTreeSet<(String, String)> = keyed.into_iter().collect();
    want.extend(unkeyed.iter().map(|(t, c)| ((*t).to_owned(), (*c).to_owned())));
    let listed: BTreeSet<(String, String)> =
        RELATIONS.iter().map(|r| (r.table.to_owned(), r.column.to_owned())).collect();
    assert_eq!(listed, want, "a new column naming an organisation needs its place in RELATIONS");
    for (table, column) in unkeyed {
        let sql = "SELECT COUNT(*) FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = ?
                    AND column_name = ?";
        let n: i64 = sqlx::query_scalar(sql).bind(table).bind(column).fetch_one(&t.pool).await.unwrap();
        assert_eq!(n, 1, "{table}.{column} exists");
    }
}

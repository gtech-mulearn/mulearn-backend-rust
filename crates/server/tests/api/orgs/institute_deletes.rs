//! Organisation deletes, and the routes Rust leaves to Django or refuses.

use axum::http::StatusCode;
use orgs::institute::remove::{OWN, USES};
use serde_json::{Value, json};

use super::{I, ORG, audits, behind_a_commit, drop_marked, mark, member, org};
use crate::common::{TestApp, adding_accounts, admin, drop_account, json_request, someone, throwaway, token};

#[tokio::test]
async fn deletes_are_refused_while_anything_uses_the_organisation() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let user = throwaway(&t.pool, "w3org").await;
    let (id, code) = org(&t.pool, &format!("{m} college"), "College", None, &by).await;
    sqlx::query(
        "INSERT INTO college (id, level, org_id, updated_by, updated_at, created_by, created_at)
         VALUES (UUID(), 2, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(&by.id)
    .bind(&by.id)
    .execute(&t.pool)
    .await
    .unwrap();
    let link = member(&t.pool, &user, &id, None, 0).await;
    sqlx::query(
        "INSERT INTO unverified_organization (id, title, org_type, org_id, verified, created_by, created_at)
         VALUES (UUID(), ?, 'College', ?, 1, ?, UTC_TIMESTAMP())",
    )
    .bind(format!("{m} request"))
    .bind(&id)
    .bind(&user.id)
    .execute(&t.pool)
    .await
    .unwrap();
    let path = format!("{I}/delete/{}/", code.to_uppercase());

    let res = t.json("DELETE", &path, Some(&tok), &json!({})).await;
    res.assert_bad("This organisation is in use (members: 1, organisation requests: 1) and cannot be deleted.");
    sqlx::query("DELETE FROM user_organization_link WHERE id = ?").bind(&link).execute(&t.pool).await.unwrap();
    sqlx::query("DELETE FROM unverified_organization WHERE org_id = ?").bind(&id).execute(&t.pool).await.unwrap();
    let res = t.json("DELETE", &path, Some(&token(&someone(&t.pool).await)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let res = t.json("DELETE", &path, Some(&tok), &json!({})).await;
    res.ok();
    assert_eq!(res.general(), Some("Organization deleted successfully"));
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM college WHERE org_id = ?").bind(&id).fetch_one(&t.pool).await.unwrap();
    assert_eq!(left, 0, "its own college row goes with it");
    assert_eq!(
        audits(&t.pool, "organization", &id).await,
        [(
            "ORG_DELETE".into(),
            by.id.clone(),
            None,
            json!({"title": format!("{m} college"), "code": code, "org_type": "College", "affiliation_id": null,
                   "district_id": null}),
            Value::Null
        )],
        "W3-ORG-26"
    );
    let res = t.json("DELETE", &path, Some(&tok), &json!({})).await;
    res.assert_bad(&format!("Org with code '{}', does not exist", code.to_uppercase()));

    let (club, club_code) = org(&t.pool, &format!("{m} club"), "community", None, &by).await;
    t.json("DELETE", &format!("{I}/delete/{club_code}/"), Some(&tok), &json!({})).await.ok();
    t.upstream.wait_for_hook(&format!("community<|=|>delete<|=|>{m} club")).await;
    drop_marked(&t.pool, &m, &[&id, &club]).await;
    drop_account(&t.pool, &user).await;
}

#[tokio::test]
async fn edits_and_deletes_wait_for_the_organisation_row() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let district = super::place(&t.pool, 2).await[0].0.clone();
    let (id, code) = org(&t.pool, &format!("{m} school"), "School", None, &by).await;
    let held = "SELECT id FROM organization WHERE id = ? FOR UPDATE";
    let body = json!({"title": format!("{m} school 2"), "code": code, "org_type": "School", "district": district});
    let edit = json_request("PUT", &format!("{I}/edit/{code}/"), Some(&tok), &body);
    t.behind_rows(held, &id, edit, async {}).await.ok();
    let delete = json_request("DELETE", &format!("{I}/delete/{code}/"), Some(&tok), &json!({}));
    t.behind_rows(held, &id, delete, async {}).await.ok();
    drop_marked(&t.pool, &m, &[&id]).await;
}

/// An edit locks the organisation before it reads it: one that waited for
/// a rename records the renamed title as the old one.
#[tokio::test]
async fn an_edit_reads_the_organisation_once_it_holds_the_row() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let m = mark();
    let district = super::place(&t.pool, 2).await[0].0.clone();
    let (id, code) = org(&t.pool, &format!("{m} school"), "School", None, &by).await;
    let body = json!({"title": format!("{m} school 2"), "code": code, "org_type": "School", "district": district});
    let edit = json_request("PUT", &format!("{I}/edit/{code}/"), Some(&token(&by)), &body);
    let rename = format!("UPDATE organization SET title = '{m} renamed' WHERE id = ?");
    behind_a_commit(&t, &rename, &id, edit).await.ok();
    let trail = audits(&t.pool, "organization", &id).await;
    assert_eq!(trail.len(), 1, "{trail:?}");
    assert_eq!(trail[0].3["title"], format!("{m} renamed"));
    assert_eq!(trail[0].4["title"], format!("{m} school 2"));
    drop_marked(&t.pool, &m, &[&id]).await;
}

/// Every column naming an organisation, with or without a foreign key, is
/// counted before a delete or deleted with it (ADR 0023): a later alter
/// cannot bring back the cascade unnoticed. The same for departments.
#[tokio::test]
async fn every_column_naming_an_organisation_or_a_department_is_counted() {
    let Some(t) = TestApp::start().await else { return };
    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT CAST(table_name AS CHAR), CAST(column_name AS CHAR) FROM information_schema.columns
          WHERE table_schema = DATABASE() AND column_name IN ('org_id', 'target_org_id', 'organiser_org_id', 'scope_org_id')",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let keyed: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT CAST(table_name AS CHAR), CAST(column_name AS CHAR), CAST(referenced_table_name AS CHAR)
           FROM information_schema.key_column_usage
          WHERE table_schema = DATABASE() AND referenced_table_name IN ('organization', 'department')",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let org_counted = |table: &str, column: &str| {
        USES.iter().any(|u| u.table == table && u.column == column) || OWN.contains(&(table, column))
    };
    for (table, column) in &columns {
        assert!(org_counted(table, column), "{table}.{column} is not counted");
    }
    for (table, column, referenced) in &keyed {
        let counted = if referenced == "organization" {
            org_counted(table, column)
        } else {
            orgs::department::USES.iter().any(|u| u.table == table && u.column == column)
        };
        assert!(counted, "{table}.{column} -> {referenced} is not counted");
    }
    let exists = |table: &str, column: &str| {
        let sql = "SELECT COUNT(*) FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = ?
                    AND column_name = ?";
        let (table, column, pool) = (table.to_owned(), column.to_owned(), t.pool.clone());
        async move { sqlx::query_scalar::<_, i64>(sql).bind(table).bind(column).fetch_one(&pool).await.unwrap() }
    };
    for u in USES.iter().chain(orgs::department::USES.iter()) {
        assert_eq!(exists(u.table, u.column).await, 1, "{}.{} exists", u.table, u.column);
    }
}

#[tokio::test]
async fn pairs_django_could_not_serve_answer_405_and_its_own_answer_404() {
    let Some(t) = TestApp::start().await else { return };
    let tok = token(&admin(&t.pool).await);
    let refused = [
        ("GET", format!("{I}/create/")),
        ("PUT", format!("{I}/create/")),
        ("POST", format!("{I}/edit/x/")),
        ("GET", format!("{I}/edit/x/")),
        ("POST", format!("{I}/delete/x/")),
        ("GET", format!("{I}/delete/x/")),
        ("POST", format!("{I}/info/x/")),
        ("DELETE", format!("{I}/prefill/x/")),
        ("POST", format!("{I}/College/")),
        ("POST", format!("{I}/College/csv/")),
        ("PUT", format!("{ORG}/departments/")),
        ("DELETE", format!("{ORG}/departments/create/")),
        ("GET", format!("{ORG}/departments/edit/x/")),
        ("POST", format!("{ORG}/departments/delete/x/")),
        ("POST", format!("{ORG}/verify/list/")),
        ("GET", format!("{ORG}/verify/x/")),
    ];
    for (method, path) in refused {
        let res = t.json(method, &path, Some(&tok), &json!({})).await;
        assert_eq!(
            (res.status.as_u16(), res.general()),
            (405, Some(format!("Method \"{method}\" not allowed.").as_str())),
            "{method} {path} (W3-ORG-1)"
        );
    }
    let on_django = [
        ("DELETE", format!("{I}/edit/x/")),
        ("PUT", format!("{I}/delete/x/")),
        ("POST", format!("{ORG}/departments/")),
        ("GET", format!("{ORG}/departments/create/")),
        ("DELETE", format!("{ORG}/departments/edit/x/")),
        ("PUT", format!("{ORG}/departments/delete/x/")),
        ("POST", format!("{ORG}/merge_organizations/x/")),
        ("POST", format!("{ORG}/transfer/")),
        ("POST", format!("{ORG}/import/")),
        ("GET", format!("{ORG}/base-template/")),
        ("POST", format!("{ORG}/karma-type/create/")),
        ("POST", format!("{ORG}/karma-log/create/")),
    ];
    for (method, path) in on_django {
        let res = t.json(method, &path, Some(&tok), &json!({})).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{method} {path} stays on Django: {}", res.json);
    }
}

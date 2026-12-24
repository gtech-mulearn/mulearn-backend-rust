//! Editing a group (PUT `ig/{pk}/`, PATCH `ig/get/{pk}/`): who may change
//! what, role renames, leads, mentors and images.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::writes::{MARK, id_of, leads, path, tidy, titles};
use super::{IG, LONE, serial};
use crate::common::{Fixture, TestApp, admin, pick, token};

/// A mentor application of `user` in `status`.
pub(super) async fn apply(pool: &MySqlPool, user: &Fixture, admin: &Fixture, status: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO mentor_application (id, user_id, mentor_tier, status, reason, created_by_id, updated_by_id,
                                         created_at, updated_at)
         VALUES (?, ?, 'IG_MENTOR', ?, 'W2G wr', ?, ?, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(status)
    .bind(&admin.id)
    .bind(&admin.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A finished upload of `owner` for `purpose`.
async fn upload(pool: &MySqlPool, owner: &Fixture, purpose: &str, n: u8) -> String {
    let kind = if purpose == "ig_cover" { "Cv" } else { "Ic" };
    let id = format!("med_W2Gwr{kind}{n:0>15}");
    sqlx::query(
        "INSERT INTO media_asset (id, upload_id, owner_id, purpose, storage_key, status, created_by, updated_by)
         VALUES (?, ?, ?, ?, ?, 'READY', ?, ?)",
    )
    .bind(&id)
    .bind(&id[4..])
    .bind(&owner.id)
    .bind(purpose)
    .bind(format!("w2g-wr/{id}"))
    .bind(&owner.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn column(pool: &MySqlPool, id: &str, column: &str) -> Option<String> {
    let sql = format!("SELECT {column} FROM interest_group WHERE id = ?");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(pool).await.unwrap()
}

/// A group's stored `leads` text.
async fn stored_leads(pool: &MySqlPool, id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT leads FROM interest_group WHERE id = ?").bind(id).fetch_one(pool).await.unwrap()
}

/// Creates the group `name` (code WWF, led by `lead`) as `tok`: its id,
/// PUT path and PATCH path.
async fn made(t: &TestApp, tok: &str, name: &str, lead: Option<&Fixture>) -> (String, String, String) {
    let mut body = json!({"name": name, "code": "WWF", "status": "active", "category": "coder"});
    if let Some(lead) = lead {
        body["leads"] = json!([{"muid": lead.muid}]);
    }
    t.json("POST", &format!("{IG}/"), Some(tok), &body).await.ok();
    let id = id_of(&t.pool, "WWF").await;
    let (put, patch) = (path(&id), format!("{IG}/get/{id}/"));
    (id, put, patch)
}

#[tokio::test]
async fn a_group_lead_edits_content_only() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (lead, other, next) = (pick(pool, LONE, 0).await, pick(pool, LONE, 1).await, pick(pool, LONE, 2).await);
    tidy(pool, &[&lead, &other, &next]).await;
    let tok = token(&admin);
    let name = format!("{MARK}edit");
    let (id, put, patch) = made(&t, &tok, &name, Some(&lead)).await;
    let lead_tok = token(&lead);

    let res = t.json("PATCH", &patch, Some(&token(&other)), &json!({"about": "x"})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.general(), Some("You do not have permission to update this Interest Group"));
    t.json("PUT", &path("w2g-nope"), Some(&tok), &json!({})).await.assert_bad("Interest Group not found");
    t.json("PATCH", &format!("{IG}/get/w2g-nope/"), Some(&tok), &json!({}))
        .await
        .assert_bad("Interest Group Does Not Exist");

    let res = t.json("PUT", &put, Some(&lead_tok), &json!({"about": " Lead text ", "name": name, "code": "WWF"})).await;
    assert_eq!(res.ok()["interestGroup"]["about"], json!("Lead text"), "a lead edits content through PUT too");
    for (field, value) in [("name", json!(format!("{MARK}lead"))), ("code", json!("WWG")), ("category", json!("maker"))]
    {
        let res = t.json("PATCH", &patch, Some(&lead_tok), &json!({ field: value })).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{field}");
        assert_eq!(
            res.general(),
            Some(format!("Only Admins and IG Lead can change the {field} of an Interest Group").as_str())
        );
    }
    let res = t.json("PATCH", &patch, Some(&lead_tok), &json!({"leads": [{"muid": next.muid}]})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    t.json("PATCH", &patch, Some(&lead_tok), &json!({"leads": [{"muid": lead.muid}]})).await.ok();
    let before = stored_leads(pool, &id).await;
    let resent = json!({"leads": [lead.muid.to_uppercase()], "about": "z"});
    t.json("PATCH", &patch, Some(&lead_tok), &resent).await.ok();
    assert_eq!(stored_leads(pool, &id).await, before, "a lead's resent list is not written");
    sqlx::query(
        "INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at, is_execom_role)
         VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP(), 0)",
    )
    .bind(format!("{MARK}orphan"))
    .bind(format!("{MARK}orphan Interest Group Member"))
    .bind(&admin.id)
    .bind(&admin.id)
    .execute(pool)
    .await
    .unwrap();
    t.json("PATCH", &patch, Some(&tok), &json!({"name": format!("{MARK}orphan")}))
        .await
        .assert_bad(&format!("The name '{MARK}orphan' is already used by a role. Choose another name."));
    let res = t.json("PATCH", &patch, Some(&tok), &json!({"name": format!("{MARK}zz IGLead")})).await;
    res.assert_bad(&format!("The name '{MARK}zz IGLead' ends like a lead role's title. Choose another name."));
    let res = t.json("PATCH", &patch, Some(&tok), &json!({"status": "inactive"})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        res.json["message"]["status"],
        json!(["The status changes only through review, activate or deactivate."])
    );
    let res = t.json("PATCH", &patch, Some(&tok), &json!({"bogus": 1})).await;
    assert_eq!(res.json["message"]["bogus"], json!(["Unknown field."]), "edits answer field errors as `message`");
    tidy(pool, &[&lead, &other, &next]).await;
}

#[tokio::test]
async fn admins_rename_a_groups_roles_and_its_lead_keeps_up() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (lead, other, next) = (pick(pool, LONE, 0).await, pick(pool, LONE, 1).await, pick(pool, LONE, 2).await);
    tidy(pool, &[&lead, &other, &next]).await;
    let tok = token(&admin);
    let name = format!("{MARK}edit");
    let (_, put, patch) = made(&t, &tok, &name, Some(&lead)).await;
    let lead_tok = token(&lead);
    sqlx::query(
        "INSERT INTO campus_execom_role (id, title, created_by, created_at, updated_by, updated_at)
         VALUES (UUID(), 'WWF CampusIGLead', ?, UTC_TIMESTAMP(6), ?, UTC_TIMESTAMP(6))",
    )
    .bind(&admin.id)
    .bind(&admin.id)
    .execute(pool)
    .await
    .unwrap();
    let renamed = format!("{MARK}renamed");
    let res =
        t.json("PUT", &put, Some(&tok), &json!({"name": renamed, "code": "WWG", "leads": [{"muid": next.muid}]})).await;
    assert_eq!(res.ok()["interestGroup"]["code"], json!("WWG"));
    assert_eq!(
        titles(pool, &renamed, "WWG").await,
        [
            (renamed.clone(), Some(format!("{renamed} Interest Group Member"))),
            ("WWG CampusIGLead".to_owned(), Some(format!("{renamed} Interest Group Campus Lead"))),
            ("WWG IGLead".to_owned(), Some(format!("{renamed} Interest Group Lead"))),
        ]
    );
    assert!(titles(pool, &name, "WWF").await.is_empty(), "no role keeps the old name or code");
    let catalog: Vec<String> = sqlx::query_scalar(
        "SELECT title FROM campus_execom_role WHERE title IN ('WWF CampusIGLead', 'WWG CampusIGLead')",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(catalog, ["WWG CampusIGLead"], "the campus catalog row follows the code");
    assert_eq!(leads(pool, "WWG").await, std::slice::from_ref(&next.id), "the lead list moved the role");
    t.upstream.wait_for_hook(&format!("ig<|=|>edit<|=|>{renamed}<|=|>WWG<|=|>{name}<|=|>WWF")).await;
    let res = t.json("PATCH", &patch, Some(&lead_tok), &json!({"about": "y"})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "the old lead lost the group");

    let next_tok = token(&next);
    t.json("PATCH", &patch, Some(&next_tok), &json!({"about": "next"})).await.ok();
    let res = t.json("PUT", &put, Some(&tok), &json!({"code": "wwg"})).await;
    assert_eq!(res.ok()["interestGroup"]["code"], json!("wwg"), "a change of case alone is the group's own titles");
    let catalog: Vec<String> =
        sqlx::query_scalar("SELECT title FROM campus_execom_role WHERE title COLLATE utf8mb4_bin = 'wwg CampusIGLead'")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(catalog.len(), 1, "the catalog row is renamed, not dropped");
    t.json("PATCH", &patch, Some(&next_tok), &json!({"about": "cased"})).await.ok();
    t.json("PUT", &put, Some(&tok), &json!({"code": "WWG"})).await.ok();
    tidy(pool, &[&lead, &other, &next]).await;
}

#[tokio::test]
async fn mentors_follow_the_list_sent() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (mentor, plain) = (pick(pool, LONE, 2).await, pick(pool, LONE, 3).await);
    tidy(pool, &[&mentor, &plain]).await;
    let tok = token(&admin);
    let (id, _, patch) = made(&t, &tok, &format!("{MARK}people"), None).await;
    let application = apply(pool, &mentor, &admin, "APPROVED").await;
    apply(pool, &plain, &admin, "PENDING").await;
    let had_profile: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_mentor WHERE user_id = ?")
        .bind(&mentor.id)
        .fetch_one(pool)
        .await
        .unwrap();

    t.json("PATCH", &patch, Some(&tok), &json!({"mentors": [{"muid": plain.muid}]}))
        .await
        .assert_bad(&format!("Not approved mentors in 'mentors': ['{}']", plain.muid));
    let res = t.json("PATCH", &patch, Some(&tok), &json!({"mentors": [{"muid": mentor.muid}]})).await;
    if had_profile == 0 {
        // The profile the edit made goes in `tidy`; a seeded one stays.
        sqlx::query("UPDATE user_mentor SET about = 'W2G wr' WHERE user_id = ?")
            .bind(&mentor.id)
            .execute(pool)
            .await
            .unwrap();
    }
    res.ok();
    let link: Vec<(bool,)> = sqlx::query_as(
        "SELECT is_active FROM user_ig_link WHERE user_id = ? AND ig_id = ? AND assignment_type = 'MENTOR'",
    )
    .bind(&mentor.id)
    .bind(&id)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(link, [(true,)]);
    let grant_row: (bool, String) = sqlx::query_as(
        "SELECT g.is_active, g.application_id FROM mentor_scope_grant g JOIN user_mentor m ON m.id = g.mentor_id
         WHERE m.user_id = ? AND g.scope_type = 'IG_MENTOR' AND g.scope_id = ?",
    )
    .bind(&mentor.id)
    .bind(&id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(grant_row, (true, application.clone()));
    let global: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = 'Mentor'",
    )
    .bind(&mentor.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(global, 0, "an IG edit never grants the global Mentor role (W2-IGA-42)");
    let page = t.get(&patch, Some(&tok)).await;
    assert_eq!(page.ok()["interestGroup"]["mentors"][0]["muid"], json!(mentor.muid));

    t.json("PATCH", &patch, Some(&tok), &json!({"mentors": []})).await.ok();
    let state: (bool, bool) = sqlx::query_as(
        "SELECT l.is_active, g.is_active FROM user_ig_link l JOIN user_mentor m ON m.user_id = l.user_id
         JOIN mentor_scope_grant g ON g.mentor_id = m.id AND g.scope_id = l.ig_id
         WHERE l.user_id = ? AND l.ig_id = ? AND l.assignment_type = 'MENTOR'",
    )
    .bind(&mentor.id)
    .bind(&id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(state, (false, false), "a mentor left out loses the link and the grant (W2-IGA-7)");

    sqlx::query(
        "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active)
         VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), 'MENTOR', 1)",
    )
    .bind(&plain.id)
    .bind(&id)
    .bind(&admin.id)
    .execute(pool)
    .await
    .unwrap();
    let both = json!({"about": "kept", "mentors": [{"muid": plain.muid}, {"muid": mentor.muid}]});
    t.json("PATCH", &patch, Some(&tok), &both).await.ok();
    let active: Vec<(String,)> = sqlx::query_as(
        "SELECT user_id FROM user_ig_link WHERE ig_id = ? AND assignment_type = 'MENTOR' AND is_active = 1
         ORDER BY user_id = ?",
    )
    .bind(&id)
    .bind(&mentor.id)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(active, [(plain.id.clone(),), (mentor.id.clone(),)], "a mentor Django appointed stays (W2-IGA-57)");
    let unapproved: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM mentor_scope_grant g JOIN user_mentor m ON m.id = g.mentor_id WHERE m.user_id = ?",
    )
    .bind(&plain.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(unapproved, 0, "and gets no grant without an approved application");
    t.json("PATCH", &patch, Some(&tok), &json!({"mentors": []})).await.ok();
    tidy(pool, &[&mentor, &plain]).await;
}

#[tokio::test]
async fn images_follow_the_ids_sent() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let mentor = pick(pool, LONE, 2).await;
    tidy(pool, &[&mentor]).await;
    let tok = token(&admin);
    let (id, _, patch) = made(&t, &tok, &format!("{MARK}people"), None).await;
    let cover = upload(pool, &admin, "ig_cover", 1).await;
    let foreign = upload(pool, &mentor, "ig_cover", 2).await;
    t.json("PATCH", &patch, Some(&tok), &json!({"cover_media_id": foreign}))
        .await
        .assert_bad("This image was uploaded by another user");
    let legacy = t.media.join(format!("interest_group/cover/{id}.png"));
    std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    std::fs::write(&legacy, b"legacy").unwrap();
    let res = t.json("PATCH", &patch, Some(&tok), &json!({"cover_media_id": cover})).await;
    assert_eq!(res.ok()["interestGroup"]["cover_media_id"], json!(cover));
    assert!(!legacy.exists(), "the cover's file from before media assets goes");
    let status: String = sqlx::query_scalar("SELECT CAST(status AS CHAR) FROM media_asset WHERE id = ?")
        .bind(&cover)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(status, "ATTACHED");
    let res = t.json("PATCH", &patch, Some(&tok), &json!({"cover_media_id": null})).await;
    assert_eq!(res.ok()["interestGroup"]["cover_media_id"], Value::Null);
    let status: String = sqlx::query_scalar("SELECT CAST(status AS CHAR) FROM media_asset WHERE id = ?")
        .bind(&cover)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(status, "DELETING", "an image no group uses goes to the cleanup job");
    assert_eq!(column(pool, &id, "about").await, None);
    tidy(pool, &[&mentor]).await;
}

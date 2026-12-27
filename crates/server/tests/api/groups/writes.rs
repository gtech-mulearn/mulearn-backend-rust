//! Group writes: creating (`POST ig/`), requesting (`POST ig/request/`),
//! editing (PUT `ig/{pk}/`, PATCH `ig/get/{pk}/`) and deleting.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{IG, LONE, drop_igs, insert_ig, serial};
use crate::common::{Fixture, TestApp, admin, grant, pick, token};

pub const MARK: &str = "W2G wr ";
/// Codes the tests use; their roles go in `tidy`.
pub const CODES: [&str; 8] = ["WWA", "WWB", "WWC", "WWD", "WWE", "WWF", "WWG", "WWR"];

pub async fn tidy(pool: &MySqlPool, users: &[&Fixture]) {
    for sql in [
        "DELETE FROM media_attachment WHERE media_id IN (SELECT id FROM media_asset WHERE storage_key LIKE 'w2g-wr/%')",
        "DELETE FROM media_asset WHERE storage_key LIKE 'w2g-wr/%'",
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }
    drop_igs(pool, MARK).await;
    for code in CODES.into_iter().flat_map(|c| [c.to_owned(), c.to_lowercase()]) {
        let code = code.as_str();
        for suffix in [" CampusIGLead", " CampusIGCoLead", " IGLead"] {
            let title = format!("{code}{suffix}");
            sqlx::query("DELETE FROM role WHERE title = BINARY ?").bind(&title).execute(pool).await.unwrap();
            sqlx::query("DELETE FROM campus_execom_role WHERE title = BINARY ?")
                .bind(&title)
                .execute(pool)
                .await
                .unwrap();
        }
        sqlx::query("DELETE FROM interest_group WHERE code = BINARY ? AND name LIKE CONCAT(?, '%')")
            .bind(code)
            .bind(MARK)
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query("DELETE FROM role WHERE title LIKE CONCAT(?, '%')").bind(MARK).execute(pool).await.unwrap();
    for user in users {
        sqlx::query(
            "DELETE FROM notification WHERE user_id = ?
             AND (title LIKE CONCAT('IG Lead: ', ?, '%') OR title LIKE CONCAT('IG Mentor: ', ?, '%'))",
        )
        .bind(&user.id)
        .bind(MARK)
        .bind(MARK)
        .execute(pool)
        .await
        .unwrap();
        for sql in [
            "DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id
             WHERE l.user_id = ? AND l.created_by = l.user_id AND r.title IN ('Company', 'IG Lead')",
            "DELETE g FROM mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id
             WHERE a.user_id = ? AND a.reason = 'W2G wr'",
            "DELETE FROM user_mentor WHERE user_id = ? AND about = 'W2G wr'",
            "DELETE FROM mentor_application WHERE user_id = ? AND reason = 'W2G wr'",
        ] {
            sqlx::query(sql).bind(&user.id).execute(pool).await.unwrap();
        }
    }
}

pub fn path(id: &str) -> String {
    format!("{IG}/{id}/")
}

/// The roles titled like a group and its code, as `(title, description)`.
pub async fn titles(pool: &MySqlPool, name: &str, code: &str) -> Vec<(String, Option<String>)> {
    sqlx::query_as("SELECT title, description FROM role WHERE title IN (?, ?, ?, ?) ORDER BY title COLLATE utf8mb4_bin")
        .bind(name)
        .bind(format!("{code} CampusIGLead"))
        .bind(format!("{code} CampusIGCoLead"))
        .bind(format!("{code} IGLead"))
        .fetch_all(pool)
        .await
        .unwrap()
}

/// `"{kind} {scope_kind} {is_locked}"` of group `name`'s member label,
/// campus lead and lead roles, in the order of [`titles`].
pub async fn shapes(pool: &MySqlPool, name: &str, code: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT CONCAT_WS(' ', kind, scope_kind, is_locked) FROM role WHERE title IN (?, ?, ?)
         ORDER BY title COLLATE utf8mb4_bin",
    )
    .bind(name)
    .bind(format!("{code} CampusIGLead"))
    .bind(format!("{code} IGLead"))
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Asserts the roles a created group made: titles and descriptions, then
/// kinds (the member label takes no grants).
async fn assert_made(pool: &MySqlPool, name: &str, code: &str, want: &[(String, Option<String>)]) {
    assert_eq!(titles(pool, name, code).await, want);
    assert_eq!(shapes(pool, name, code).await, ["label none 0", "system ig_campus 1", "system ig 1"]);
}

/// The users holding a group's lead role, verified and active.
pub async fn leads(pool: &MySqlPool, code: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT l.user_id FROM user_role_link l JOIN role r ON r.id = l.role_id
         WHERE r.title = BINARY ? AND l.verified = 1 AND l.is_active = 1 ORDER BY l.user_id",
    )
    .bind(format!("{code} IGLead"))
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The id of the group created with this code.
pub async fn id_of(pool: &MySqlPool, code: &str) -> String {
    sqlx::query_scalar("SELECT id FROM interest_group WHERE code = BINARY ?").bind(code).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn admins_create_groups_with_their_roles_and_leads() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (lead, learner) = (pick(pool, LONE, 0).await, pick(pool, LONE, 1).await);
    tidy(pool, &[&lead, &learner]).await;
    let tok = token(&admin);
    let create = async |body: Value| t.json("POST", &format!("{IG}/"), Some(&tok), &body).await;
    let name = format!("{MARK}made");

    let res = t.json("POST", &format!("{IG}/"), Some(&token(&learner)), &json!({"name": name, "code": "WWA"})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = create(json!({"about": "x"})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        res.json["message"]["general"][0],
        json!({"name": ["This field is required."], "code": ["This field is required."]})
    );
    let res = create(json!({"name": name, "code": "WWA", "is_admin": true})).await;
    assert_eq!(res.json["message"]["general"][0], json!({"is_admin": ["Unknown field."]}));
    create(json!({"name": name, "code": "WWA", "leads": [{"muid": "w2g-nobody@x"}]}))
        .await
        .assert_bad("Invalid MUIDs in 'leads': ['w2g-nobody@x']");
    create(json!({"name": name, "code": "WWA", "cover_media_id": "x"}))
        .await
        .assert_bad("cover_media_id: Invalid media id");
    create(json!({"name": format!("{MARK}ZZ IGLead"), "code": "WWA"}))
        .await
        .assert_bad(&format!("The name '{MARK}ZZ IGLead' ends like a lead role's title. Choose another name."));
    let res = create(json!({"name": name, "code": "WWA", "category": "Coder"})).await;
    assert_eq!(res.json["message"]["general"][0], json!({"category": ["\"Coder\" is not a valid choice."]}));
    create(json!({"name": name, "code": "WWA", "mentors": [{"muid": learner.muid}]}))
        .await
        .assert_bad(&format!("Not approved mentors in 'mentors': ['{}']", learner.muid));
    assert!(titles(pool, &name, "WWA").await.is_empty(), "a refused create makes no role");

    let typed = lead.muid.to_uppercase();
    let body = json!({
        "name": name, "code": "WWA", "category": "coder", "status": "active", "about": "  About ",
        "leads": [{"muid": typed}], "top_blogs": [{"title": "Blog", "url": "https://b.example"}], "created_by": learner.id,
    });
    let res = create(body).await;
    let made = &res.ok()["interestGroup"];
    let keys: Vec<&str> = made.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "name",
            "code",
            "category",
            "status",
            "about",
            "prerequisites",
            "career_opportunities",
            "resource",
            "top_blogs",
            "people_to_follow",
            "leads",
            "mentors",
            "thinktank",
            "office_hours",
            "created_by",
            "updated_by",
            "cover_media_id",
            "icon_media_id",
            "cover_image",
            "icon_image",
        ]
    );
    assert_eq!((&made["about"], &made["status"]), (&json!("About"), &json!("active")));
    assert_eq!(made["leads"], json!(format!(r#"[{{"muid": "{}"}}]"#, lead.muid)), "stored as the user table spells it");
    assert_eq!(made["top_blogs"], json!(r#"[{"title": "Blog", "url": "https://b.example"}]"#), "Python's json.dumps");
    assert_eq!((&made["created_by"], &made["updated_by"]), (&json!(admin.id), &json!(admin.id)));
    let want = [
        (name.clone(), Some(format!("{name} Interest Group Member"))),
        ("WWA CampusIGLead".to_owned(), Some(format!("{name} Interest Group Campus Lead"))),
        ("WWA IGLead".to_owned(), Some(format!("{name} Interest Group Lead"))),
    ];
    assert_made(pool, &name, "WWA", &want).await;
    assert_eq!(leads(pool, "WWA").await, std::slice::from_ref(&lead.id), "the listed lead holds the lead role");
    let notes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notification WHERE user_id = ? AND title = ?")
        .bind(&lead.id)
        .bind(format!("IG Lead: {name}"))
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(notes, 1);
    t.upstream.wait_for_hook(&format!("ig<|=|>create<|=|>{name}<|=|>WWA")).await;

    let res = create(json!({"name": name.to_uppercase(), "code": "wwa"})).await;
    assert_eq!(
        res.json["message"]["general"][0],
        json!({"name": ["interest group with this name already exists."], "code": ["interest group with this code already exists."]})
    );
    grant(pool, &learner, "WWB IGLead", true, true).await;
    create(json!({"name": format!("{MARK}leftover"), "code": "WWB"}))
        .await
        .assert_bad("The code 'WWB' is already used by a role. Choose another code.");
    create(json!({"name": "mentor", "code": "WWC"}))
        .await
        .assert_bad("The name 'mentor' is already used by a role. Choose another name.");
    tidy(pool, &[&lead, &learner]).await;
}

#[tokio::test]
async fn companies_request_groups_for_review() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let company = pick(pool, LONE, 3).await;
    tidy(pool, &[&company]).await;
    grant(pool, &company, "Company", true, true).await;
    let tok = token(&company);
    let ask = async |body: Value| t.json("POST", &format!("{IG}/request/"), Some(&tok), &body).await;
    let name = format!("{MARK}asked");

    let res = ask(json!({"name": name, "code": "WWR"})).await;
    assert_eq!(res.json["message"]["general"][0], json!({"category": ["This field is required."]}));
    let res = ask(json!({"name": name, "code": "WWR", "category": "maker", "status": "active"})).await;
    assert_eq!(res.json["message"]["general"][0], json!({"status": ["Unknown field."]}));
    ask(json!({"name": format!("{MARK}x  ClusterIGLead"), "code": "WWR", "category": "maker"}))
        .await
        .assert_bad(&format!("The name '{MARK}x  ClusterIGLead' ends like a lead role's title. Choose another name."));
    let res = ask(json!({"name": name, "code": "WWR", "category": "maker", "leads": [{"muid": company.muid}]})).await;
    assert_eq!(res.ok()["interestGroup"]["name"], json!(name));
    assert_eq!(res.general(), Some("Interest Group request submitted successfully. It will be reviewed by admins."));
    assert!(res.ok()["interestGroup"]["leads"][0].get("email").is_none(), "a requester is no manager");
    let (status, by): (String, String) =
        sqlx::query_as("SELECT status, created_by FROM interest_group WHERE code = 'WWR'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!((status.as_str(), by.as_str()), ("requested", company.id.as_str()));
    assert!(titles(pool, &name, "WWR").await.is_empty(), "roles wait for the approval");
    assert_eq!(leads(pool, "WWR").await, Vec::<String>::new());
    tidy(pool, &[&company]).await;
}

#[tokio::test]
async fn deleting_needs_an_admin_and_an_unused_group() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (platform_lead, member) = (pick(pool, LONE, 1).await, pick(pool, LONE, 2).await);
    tidy(pool, &[&platform_lead, &member]).await;
    grant(pool, &platform_lead, "IG Lead", true, true).await;
    let tok = token(&admin);
    let name = format!("{MARK}gone");
    t.json("POST", &format!("{IG}/"), Some(&tok), &json!({"name": name, "code": "WWD"})).await.ok();
    let id = id_of(pool, "WWD").await;
    sqlx::query(
        "INSERT INTO campus_execom_role (id, title, created_by, created_at, updated_by, updated_at)
         VALUES (UUID(), 'WWD CampusIGLead', ?, UTC_TIMESTAMP(6), ?, UTC_TIMESTAMP(6))",
    )
    .bind(&admin.id)
    .bind(&admin.id)
    .execute(pool)
    .await
    .unwrap();
    let used = insert_ig(pool, &format!("{MARK}used"), "WWE", "active", &admin.id, &json!([])).await;
    sqlx::query(
        "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active)
         VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), 'LEARNER', 1)",
    )
    .bind(&member.id)
    .bind(&used)
    .bind(&member.id)
    .execute(pool)
    .await
    .unwrap();

    let res = t.json("DELETE", &path(&id), Some(&token(&platform_lead)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "Admins only (Q4)");
    t.json("DELETE", &path("w2g-nope"), Some(&tok), &json!({})).await.assert_bad("Interest Group not found");
    t.json("DELETE", &path(&used), Some(&tok), &json!({}))
        .await
        .assert_bad("This Interest Group is in use (members: 1) and cannot be deleted.");
    let files = ["cover", "icon"].map(|kind| t.media.join(format!("interest_group/{kind}/{id}.png")));
    for file in &files {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"legacy").unwrap();
    }
    let res = t.json("DELETE", &path(&id), Some(&tok), &json!({})).await;
    res.ok();
    assert_eq!(res.general(), Some("ig deleted successfully"));
    assert!(files.iter().all(|f| !f.exists()), "W2-IGA-64");
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM interest_group WHERE id = ?").bind(&id).fetch_one(pool).await.unwrap();
    assert_eq!(left, 0);
    assert!(titles(pool, &name, "WWD").await.is_empty(), "every role of the group goes");
    let catalog: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM campus_execom_role WHERE title = 'WWD CampusIGLead'")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(catalog, 0);
    t.upstream.wait_for_hook(&format!("ig<|=|>delete<|=|>{name}<|=|>WWD")).await;
    let res = t.get(&path(&used), Some(&tok)).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED, "GET ig/{{pk}}/ crashed on Django (W2-IGA-1)");
    tidy(pool, &[&platform_lead, &member]).await;
}

/// Every key to a group is counted before a delete, or is the group's own
/// setting, a log or a preference that may lose it: a later alter cannot
/// bring back a silent cascade.
#[tokio::test]
async fn every_key_to_a_group_is_counted_or_its_own() {
    const OWN: [(&str, &str); 4] = [
        ("ig_community_partner_link", "ig_id"),
        ("ig_media_content_link", "ig_id"),
        ("system_action_log", "ig_id"),
        ("user_settings", "active_ig_id"),
    ];
    let Some(t) = TestApp::start().await else { return };
    let keyed: Vec<(String, String)> = sqlx::query_as(
        "SELECT CAST(table_name AS CHAR), CAST(column_name AS CHAR) FROM information_schema.key_column_usage
         WHERE table_schema = DATABASE() AND referenced_table_name = 'interest_group'",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let counted =
        |table: &str, column: &str| groups::write::remove::USES.iter().any(|u| u.table == table && u.column == column);
    for (table, column) in &keyed {
        let own = OWN.contains(&(table.as_str(), column.as_str()));
        assert!(counted(table, column) != own, "{table}.{column} must be counted or its own, not both");
    }
    assert_eq!(keyed.len(), groups::write::remove::USES.len() + OWN.len(), "every counted column is a key");
}

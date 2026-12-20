//! Public interest-group pages: the full list and one group's page.
//! Expectations come from SQL on the seeded database (`tools/seed_w1.py`:
//! "Hardware Hacking" has leads with a ghost μID, a think tank, a sponsor,
//! two active mentors and two projects; DS has an unfinished cover).

use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{PNG, Pending, TestApp, put_picture};

const HW: &str = "Hardware Hacking";

async fn ig_id(pool: &MySqlPool, name: &str) -> Option<String> {
    sqlx::query_scalar("SELECT id FROM interest_group WHERE name = ? AND status = 'active'")
        .bind(name)
        .fetch_optional(pool)
        .await
        .unwrap()
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

/// `{muid, full_name, profile_pic, socials}` of the listed users, `null` details for unknown μIDs.
async fn expected_people(pool: &MySqlPool, column: &str, ig: &str) -> Value {
    let sql = format!("SELECT {column} FROM interest_group WHERE id = ?");
    let raw: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(ig).fetch_one(pool).await.unwrap();
    let listed: Vec<Value> = serde_json::from_str(&raw.unwrap()).unwrap();
    let mut out = Vec::new();
    for item in listed {
        let muid = item["muid"].as_str().unwrap().to_owned();
        let name: Option<String> = sqlx::query_scalar("SELECT full_name FROM `user` WHERE BINARY muid = ?")
            .bind(&muid)
            .fetch_optional(pool)
            .await
            .unwrap();
        out.push(match name {
            Some(n) => json!({"muid": muid, "full_name": n, "profile_pic": null}),
            None => json!({"muid": muid, "full_name": null, "profile_pic": null}),
        });
    }
    Value::Array(out)
}

fn without_socials(list: &Value) -> Value {
    let mut list = list.clone();
    for item in list.as_array_mut().unwrap() {
        let socials = item.as_object_mut().unwrap().shift_remove("socials");
        if let Some(s) = socials {
            assert_eq!(keys(&s).len(), 9, "{s}");
        }
    }
    list
}

#[tokio::test]
async fn ig_list_shows_active_groups_by_name_without_emails() {
    // Group tests add and activate groups; hold their lock while comparing.
    let _groups = crate::groups::serial().await;
    let Some(t) = TestApp::start().await else { return };
    let res = t.get("public/ig/list/", None).await;
    let body = std::str::from_utf8(&res.bytes).unwrap();
    assert!(!body.contains("\"email\""), "emails leak: {body}");
    let groups = res.ok()["interestGroups"].as_array().unwrap();
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM interest_group WHERE status = 'active' ORDER BY name, id")
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_eq!(groups.iter().map(|g| g["id"].as_str().unwrap()).collect::<Vec<_>>(), ids);
    for g in groups {
        assert_eq!(keys(g), ["id", "name", "leads", "mentors", "thinktank", "impact_projects"]);
        let mentors: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_ig_link l JOIN `user` u ON u.id = l.user_id
             WHERE l.ig_id = ? AND l.assignment_type = 'MENTOR' AND l.is_active = 1",
        )
        .bind(g["id"].as_str())
        .fetch_one(&t.pool)
        .await
        .unwrap();
        assert_eq!(g["mentors"].as_array().unwrap().len() as i64, mentors, "{}", g["name"]);
        let projects: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM impact_project WHERE ig_id = ?")
            .bind(g["id"].as_str())
            .fetch_one(&t.pool)
            .await
            .unwrap();
        assert_eq!(g["impact_projects"].as_array().unwrap().len() as i64, projects, "{}", g["name"]);
    }
    let Some(hw) = ig_id(&t.pool, HW).await else { return };
    let g = groups.iter().find(|g| g["id"] == hw.as_str()).unwrap();
    assert_eq!(without_socials(&g["leads"]), expected_people(&t.pool, "leads", &hw).await);
    assert_eq!(without_socials(&g["thinktank"]), expected_people(&t.pool, "thinktank", &hw).await);
    assert!(
        g["leads"]
            .as_array()
            .unwrap()
            .contains(&json!({"muid": "ghost-lead@mulearn", "full_name": null, "profile_pic": null}))
    );
    // The cached copy is served again.
    assert_eq!(t.get("public/ig/list/", None).await.bytes, res.bytes);
}

/// Each mentor's company: the approved application's organisation, else the
/// first company link; none without an approved application.
async fn expected_company(pool: &MySqlPool, muid: &str) -> Option<String> {
    let app: Option<(Option<String>, Option<String>, String)> = sqlx::query_as(
        "SELECT a.org_id, o.title, a.user_id FROM mentor_application a JOIN `user` u ON u.id = a.user_id
         LEFT JOIN organization o ON o.id = a.org_id
         WHERE BINARY u.muid = ? AND a.status = 'APPROVED' ORDER BY a.created_at DESC, a.id DESC LIMIT 1",
    )
    .bind(muid)
    .fetch_optional(pool)
    .await
    .unwrap();
    let (org, title, user) = app?;
    if org.is_some() {
        return title;
    }
    sqlx::query_scalar(
        "SELECT o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         WHERE l.user_id = ? AND o.org_type = 'Company' ORDER BY l.id LIMIT 1",
    )
    .bind(user)
    .fetch_optional(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn ig_detail_has_djangos_fields() {
    let Some(t) = TestApp::start().await else { return };
    let Some(hw) = ig_id(&t.pool, HW).await else { return };
    let res = t.get(&format!("public/ig/{hw}/"), None).await;
    let body = std::str::from_utf8(&res.bytes).unwrap();
    assert!(!body.contains("\"email\""), "emails leak: {body}");
    let ig = &res.ok()["interestGroup"];
    assert_eq!(
        keys(ig),
        [
            "id",
            "name",
            "resource",
            "about",
            "prerequisites",
            "career_opportunities",
            "top_blogs",
            "people_to_follow",
            "leads",
            "mentors",
            "thinktank",
            "office_hours",
            "icon_media_id",
            "cover_media_id",
            "icon_image",
            "cover_image",
            "code",
            "category",
            "status",
            "members",
            "media_content_links",
            "is_sponsored",
            "sponsor_company_name",
            "sponsor_company_logo",
            "community_partners",
            "updated_by",
            "updated_at",
            "created_by",
            "created_at",
            "impact_projects",
        ]
    );
    assert_eq!(ig["prerequisites"], json!(["Basic electronics", "Curiosity"]));
    assert_eq!(ig["people_to_follow"], json!(["@makers"]));
    assert_eq!(without_socials(&ig["leads"]), expected_people(&t.pool, "leads", &hw).await);
    assert!(ig["updated_at"].as_str().unwrap().ends_with('Z'));

    let (sponsor, logo): (String, Option<String>) = sqlx::query_as(
        "SELECT c.name, c.logo FROM interest_group ig JOIN company c ON c.id = ig.sponsor_company_id WHERE ig.id = ?",
    )
    .bind(&hw)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!((&ig["is_sponsored"], &ig["sponsor_company_name"]), (&json!(true), &json!(sponsor)));
    assert_eq!(ig["sponsor_company_logo"], json!(logo));

    let members: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_ig_link WHERE ig_id = ? AND assignment_type = 'LEARNER' AND is_active = 1",
    )
    .bind(&hw)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(ig["members"], json!(members));

    let mentors = ig["mentors"].as_array().unwrap();
    assert_eq!(mentors.len(), 2, "two active mentor links");
    assert!(mentors.iter().any(|m| m["company"].is_null()), "the mentor without an application has no company");
    for m in mentors {
        assert_eq!(keys(m), ["muid", "full_name", "profile_pic", "company", "socials"]);
        assert_eq!(m["company"], json!(expected_company(&t.pool, m["muid"].as_str().unwrap()).await));
    }

    let media: Vec<(String, String)> = sqlx::query_as(
        "SELECT l.id, CAST(m.date AS CHAR) FROM ig_media_content_link l JOIN media_content m ON m.id = l.media_content_id
         WHERE l.ig_id = ? AND m.deleted_at IS NULL AND m.date >= UTC_DATE() ORDER BY m.date, l.id",
    )
    .bind(&hw)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let shown: Vec<(&str, &str)> = ig["media_content_links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["id"].as_str().unwrap(), m["date"].as_str().unwrap()))
        .collect();
    assert_eq!(shown, media.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect::<Vec<_>>());
    let today = chrono::Utc::now().date_naive().to_string();
    for m in ig["media_content_links"].as_array().unwrap() {
        let want = if m["date"] == today.as_str() { "ongoing" } else { "upcoming" };
        assert_eq!(m["status"], want);
    }

    let partners: Vec<String> = sqlx::query_scalar(
        "SELECT p.name FROM ig_community_partner_link l JOIN community_partner p ON p.id = l.community_partner_id
         WHERE l.ig_id = ? ORDER BY l.created_at, l.id",
    )
    .bind(&hw)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let shown: Vec<&str> =
        ig["community_partners"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(shown, partners);
}

#[tokio::test]
async fn ig_detail_images_follow_attached_assets() {
    // Group tests add and activate groups; hold their lock while comparing.
    let _groups = crate::groups::serial().await;
    let Some(t) = TestApp::start().await else { return };
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT ig.id, (SELECT a.media_id FROM media_attachment a JOIN media_asset m ON m.id = a.media_id
                        WHERE a.target_type = 'interest_group' AND a.target_id = ig.id AND a.role = 'cover'
                          AND m.status = 'ATTACHED' ORDER BY a.sort_order, a.created_at, a.id LIMIT 1)
         FROM interest_group ig WHERE ig.status = 'active' ORDER BY ig.name LIMIT 8",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    for (id, cover) in rows {
        let ig = t.get(&format!("public/ig/{id}/"), None).await.ok()["interestGroup"].clone();
        assert_eq!(ig["cover_media_id"], json!(cover));
        assert_eq!(ig["cover_image"], json!(cover.map(|c| format!("http://img.test/v1/media/{c}"))));
    }
    // DS: the cover never finished uploading, so it is not shown.
    if let Some(ds) = sqlx::query_scalar::<_, String>("SELECT id FROM interest_group WHERE code = 'DS'")
        .fetch_optional(&t.pool)
        .await
        .unwrap()
    {
        let ig = t.get(&format!("public/ig/{ds}/"), None).await.ok()["interestGroup"].clone();
        assert_eq!((&ig["cover_media_id"], &ig["cover_image"]), (&Value::Null, &Value::Null));
    }
}

#[tokio::test]
async fn ig_detail_missing_or_inactive_is_not_found() {
    // Group tests add and activate groups; hold their lock while comparing.
    let _groups = crate::groups::serial().await;
    let Some(t) = TestApp::start().await else { return };
    t.get("public/ig/00000000-0000-0000-0000-000000000000/", None).await.assert_bad("Interest Group Not Found");
    let inactive: Option<String> = sqlx::query_scalar("SELECT id FROM interest_group WHERE status <> 'active' LIMIT 1")
        .fetch_optional(&t.pool)
        .await
        .unwrap();
    if let Some(id) = inactive {
        t.get(&format!("public/ig/{id}/"), None).await.assert_bad("Interest Group Not Found");
    }
}

#[tokio::test]
async fn impact_project_team_links_and_image() {
    let Some(pending) = Pending::new(&[]).await else { return };
    let pool = pending.pool.clone();
    let Some(hw) = ig_id(&pool, HW).await else { return };
    let project: String =
        sqlx::query_scalar("SELECT id FROM impact_project WHERE ig_id = ? ORDER BY created_at, id LIMIT 1")
            .bind(&hw)
            .fetch_one(&pool)
            .await
            .unwrap();
    let users: Vec<(String, String, String)> =
        sqlx::query_as("SELECT id, muid, full_name FROM `user` ORDER BY id LIMIT 2 OFFSET 330")
            .fetch_all(&pool)
            .await
            .unwrap();
    let tag = uuid::Uuid::new_v4().simple().to_string();
    for (i, (user, ..)) in users.iter().enumerate() {
        sqlx::query(
            "INSERT INTO impact_project_user_link (id, project_id, user_id, is_lead, created_at)
             VALUES (?, ?, ?, ?, UTC_TIMESTAMP())",
        )
        .bind(format!("w1t-{}-{i}", &tag[..28]))
        .bind(&project)
        .bind(user)
        .bind(i == 1)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO impact_project_link (id, project_id, label, url, created_at)
         VALUES (?, ?, 'Repo', 'https://git.example.test/hw', UTC_TIMESTAMP())",
    )
    .bind(format!("w1t-{}-l", &tag[..28]))
    .bind(&project)
    .execute(&pool)
    .await
    .unwrap();
    put_picture(&pending.media, "profile", &users[0].0);
    let dir = pending.media.join("impact_project").join("image");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{project}.png")), PNG).unwrap();

    let t = pending.start().await;
    let res = t.get(&format!("public/ig/{hw}/"), None).await;
    for table in ["impact_project_user_link", "impact_project_link"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table} WHERE id LIKE ?")))
            .bind(format!("w1t-{}-%", &tag[..28]))
            .execute(&pool)
            .await
            .unwrap();
    }

    let projects = res.ok()["interestGroup"]["impact_projects"].as_array().unwrap().clone();
    let p = projects.iter().find(|p| p["id"] == project.as_str()).unwrap();
    assert_eq!(
        keys(p),
        [
            "id",
            "ig_id",
            "title",
            "image",
            "description",
            "team",
            "links",
            "created_by",
            "updated_by",
            "created_at",
            "updated_at"
        ]
    );
    assert_eq!(p["ig_id"], hw.as_str());
    assert_eq!(p["image"], format!("http://media.test/muback-media/impact_project/image/{project}.png"));
    let pic = format!("http://media.test/muback-media/user/profile/{}.png", users[0].0);
    assert_eq!(
        p["team"],
        json!([
            {"muid": users[0].1, "name": users[0].2, "avatar": pic, "is_lead": false},
            {"muid": users[1].1, "name": users[1].2, "avatar": null, "is_lead": true},
        ])
    );
    assert_eq!(p["links"], json!([{"label": "Repo", "url": "https://git.example.test/hw"}]));
}

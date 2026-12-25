//! Public job postings: what is listed, search and sort, and eligibility
//! for a logged-in viewer. Expectations come from SQL on the seeded database.

use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{TestApp, form_encode, pick, token};

const LISTED: &str = "FROM company_jobs j JOIN company c ON c.id = j.company_id
    WHERE j.status = 'Active' AND j.is_deleted = 0 AND c.status = 'verified'
      AND (j.expires_at IS NULL OR j.expires_at >= UTC_TIMESTAMP(6))";

async fn ids(pool: &MySqlPool, extra: &str, order: &str) -> Vec<String> {
    let sql = format!("SELECT j.id {LISTED} {extra} ORDER BY {order}");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_all(pool).await.unwrap()
}

fn shown(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|j| j["id"].as_str().unwrap().to_owned()).collect()
}

/// One test, so the posting the eligibility check adds never shows in the
/// whole-list checks running beside it; no other test adds accounts (and
/// with them postings) meanwhile.
#[tokio::test]
async fn jobs_list_search_sort_and_eligibility() {
    let _all = crate::common::every_account().await;
    let Some(t) = TestApp::start().await else { return };
    lists_active_unexpired_postings_newest_first(&t).await;
    search_and_sort(&t).await;
    eligibility_for_a_logged_in_viewer(&t).await;
}

async fn lists_active_unexpired_postings_newest_first(t: &TestApp) {
    let want = ids(&t.pool, "", "j.created_at DESC, j.id").await;
    let res = t.get("public/jobs/?perPage=1000", None).await;
    let body = res.ok();
    assert_eq!(shown(body), want);
    assert_eq!(body["pagination"]["count"], json!(want.len()));
    let expired: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM company_jobs WHERE status = 'Active' AND is_deleted = 0 AND expires_at < UTC_TIMESTAMP(6)",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert!(expired.iter().all(|id| !want.contains(id)), "expired postings are not listed (W1-B12)");
    for j in body["data"].as_array().unwrap() {
        let keys: Vec<&str> = j.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "id",
                "company_name",
                "company_logo",
                "title",
                "experience",
                "job_description",
                "location",
                "salary_range",
                "job_type",
                "status",
                "duration_value",
                "duration_unit",
                "hourly_rate",
                "deliverables",
                "stipend",
                "certificate_provided",
                "rules",
                "eligibility",
                "created_at",
                "created_by_name",
                "rejection_reason",
                "approved_at",
                "approved_by_name",
                "expires_at",
            ]
        );
        assert_eq!(j["eligibility"], Value::Null);
        assert_eq!(j["status"], "Active");
        assert_eq!(j["rejection_reason"], Value::Null, "public lists never show the reason (W4-COM-4)");
    }
    // Django's second mount of the same list.
    let alias = t.get("dashboard/company/jobs/all/?perPage=1000", None).await;
    assert_eq!(alias.ok(), body);
    // Paging: the second page of five.
    let page = t.get("public/jobs/?perPage=5&pageIndex=2", None).await;
    assert_eq!(shown(page.ok()), want.iter().skip(5).take(5).cloned().collect::<Vec<_>>());
}

async fn search_and_sort(t: &TestApp) {
    let name: Option<String> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT c.name {LISTED} ORDER BY j.id LIMIT 1")))
            .fetch_optional(&t.pool)
            .await
            .unwrap();
    let Some(name) = name else { return };
    let part: String = name.chars().skip(1).take(5).collect();
    let pattern = format!("%{}%", part.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let search = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(format!(
        "SELECT j.id {LISTED} AND (j.title LIKE ? OR j.location LIKE ? OR j.job_type LIKE ? OR c.name LIKE ?)
         ORDER BY j.created_at DESC, j.id"
    )))
    .bind(&pattern)
    .bind(&pattern)
    .bind(&pattern)
    .bind(&pattern)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let q: String = form_encode(&part);
    let res = t.get(&format!("public/jobs/?perPage=1000&search={q}"), None).await;
    assert_eq!(shown(res.ok()), search);

    let res = t.get("public/jobs/?perPage=1000&sortBy=title", None).await;
    assert_eq!(shown(res.ok()), ids(&t.pool, "", "j.title, j.id").await);
    let res = t.get("public/jobs/?perPage=1000&sortBy=-created_at", None).await;
    assert_eq!(shown(res.ok()), ids(&t.pool, "", "j.created_at DESC, j.id").await);
    let res = t.get("public/jobs/?perPage=1000&sortBy=salary", None).await;
    assert_eq!(shown(res.ok()), ids(&t.pool, "", "j.created_at DESC, j.id").await, "unknown keys keep the default");
}

async fn eligibility_for_a_logged_in_viewer(t: &TestApp) {
    let pool = &t.pool;
    let user = pick(
        pool,
        "u.suspended_at IS NULL AND EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id)
         AND EXISTS (SELECT 1 FROM user_lvl_link l WHERE l.user_id = u.id)",
        345,
    )
    .await;
    let karma: i64 = sqlx::query_scalar("SELECT karma FROM wallet WHERE user_id = ? ORDER BY id LIMIT 1")
        .bind(&user.id)
        .fetch_one(pool)
        .await
        .unwrap();
    let missing: Option<(String, String)> = sqlx::query_as(
        "SELECT s.id, s.name FROM skill s WHERE NOT EXISTS
           (SELECT 1 FROM user_skill_progress p WHERE p.user_id = ? AND p.skill_id = s.id) ORDER BY s.id LIMIT 1",
    )
    .bind(&user.id)
    .fetch_optional(pool)
    .await
    .unwrap();
    let Some((skill, skill_name)) = missing else { return };
    let company: String = sqlx::query_scalar("SELECT id FROM company WHERE status = 'verified' ORDER BY id LIMIT 1")
        .fetch_one(pool)
        .await
        .unwrap();
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..20];
    let job = format!("w1t-{tag}-job");
    let title = format!("W1T{tag}");
    sqlx::query(
        "INSERT INTO company_jobs (id, company_id, title, job_type, created_at, updated_at, status, is_deleted,
                                   total_views, hourly_rate, deliverables, rejection_reason)
         VALUES (?, ?, ?, 'Gig', UTC_TIMESTAMP(), UTC_TIMESTAMP(), 'Active', 0, 0, 12.5, '{\"items\": [\"a\"]}',
                 'Internal note')",
    )
    .bind(&job)
    .bind(&company)
    .bind(&title)
    .execute(pool)
    .await
    .unwrap();
    let rules = [
        ("min_karma", (karma + 1).to_string()),
        ("max_karma", karma.to_string()),
        ("min_level", "abc".to_owned()),
        ("skill", skill.clone()),
        ("degree", "B.Tech".to_owned()),
    ];
    for (i, (kind, value)) in rules.iter().enumerate() {
        sqlx::query(
            "INSERT INTO company_job_rules (id, job_id, rule_type, rule_value, created_at, updated_at)
             VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
        )
        .bind(format!("w1t-{tag}-r{i}"))
        .bind(&job)
        .bind(kind)
        .bind(value)
        .execute(pool)
        .await
        .unwrap();
    }
    let path = format!("public/jobs/?search={title}");
    let mine = t.get(&path, Some(&token(&user))).await;
    let anonymous = t.get(&path, None).await;
    let refused = t.get(&path, Some("not-a-token")).await;
    sqlx::query("DELETE FROM company_job_rules WHERE job_id = ?").bind(&job).execute(pool).await.unwrap();
    sqlx::query("DELETE FROM company_jobs WHERE id = ?").bind(&job).execute(pool).await.unwrap();

    let j = &mine.ok()["data"][0];
    assert_eq!(j["id"], job.as_str());
    assert_eq!((&j["hourly_rate"], &j["deliverables"]), (&json!("12.50"), &json!({"items": ["a"]})));
    assert_eq!(j["rejection_reason"], Value::Null, "a stored revision note stays hidden (W4-COM-4)");
    let ids: Vec<&str> = j["rules"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, (0..5).map(|i| format!("w1t-{tag}-r{i}")).collect::<Vec<_>>());
    let k1 = (karma + 1).to_string();
    assert_eq!(
        j["eligibility"],
        json!({"eligible": false, "rules": [
            {"rule_type": "min_karma", "rule_value": k1, "met": false,
             "message": format!("Insufficient Karma. Minimum {k1} required.")},
            {"rule_type": "max_karma", "rule_value": karma.to_string(), "met": true, "message": null},
            {"rule_type": "min_level", "rule_value": "abc", "met": false,
             "message": "Insufficient Level. Minimum Level abc required."},
            {"rule_type": "skill", "rule_value": skill, "met": false,
             "message": format!("Requires the '{skill_name}' skill.")},
            {"rule_type": "degree", "rule_value": "B.Tech", "met": true, "message": null},
        ]})
    );
    assert_eq!(anonymous.ok()["data"][0]["eligibility"], Value::Null);
    assert_eq!(refused.ok()["data"][0]["eligibility"], Value::Null, "a refused token is anonymous here");
}

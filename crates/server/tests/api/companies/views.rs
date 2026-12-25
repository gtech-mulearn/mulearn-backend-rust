//! `jobs/{id}/view/` and `jobs/{id}/analytics/`: one view an hour per
//! client under Django's cache key (owner ruling Q9), listed postings only
//! (W4-COM-8), no count when the cache is down (W4-COM-32); the analytics
//! for the people who act for the job's company (Q1), the company checked
//! before the job as in Django.

use axum::body::Body;
use companies::actor::MENTOR_INACTIVE;
use companies::jobs::stats::{NOT_FOUND, dedupe_key};
use companies::profile;
use platform::django_cache::DjangoCache;
use serde_json::{Value, json};

use super::{C, Crew, application, coded, company, job, link, mark, mentor};
use crate::common::{Pending, Res, TestApp, adding_accounts, request};

async fn view(t: &TestApp, id: &str, ip: &str) -> Res {
    let path = format!("{C}/jobs/{id}/view/");
    t.call(request("POST", &path, None).header("x-forwarded-for", ip).body(Body::empty()).unwrap()).await
}

fn tracked(res: &Res, text: &str) {
    assert_eq!(res.ok(), &json!({}), "{}", res.json);
    assert_eq!(res.general(), Some(text));
}

/// The job-not-found answer, with Django's `error_code`.
fn missing(res: &Res) {
    coded(res, 404, NOT_FOUND);
    assert_eq!(res.json["message"]["error_code"], json!("JOB_NOT_FOUND"), "{}", res.json);
}

async fn views(t: &TestApp, id: &str) -> i64 {
    sqlx::query_scalar("SELECT total_views FROM company_jobs WHERE id = ?").bind(id).fetch_one(&t.pool).await.unwrap()
}

#[tokio::test]
async fn views_are_counted_once_an_hour_per_client() {
    let _accounts = adding_accounts().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let crew = Crew::new(&t.pool, "view", 1).await;
    let mk = mark("view");
    let (id, _) = company(&t.pool, &crew.users[0], "verified", &mk).await;
    let open = job(&t.pool, &id, &crew.users[0], "Active", &mk).await;
    let draft = job(&t.pool, &id, &crew.users[0], "Draft", &mk).await;
    let expired = job(&t.pool, &id, &crew.users[0], "Active", &mk).await;
    sqlx::query("UPDATE company_jobs SET expires_at = UTC_TIMESTAMP(6) - INTERVAL 1 MINUTE WHERE id = ?")
        .bind(&expired)
        .execute(&t.pool)
        .await
        .unwrap();
    let (a, b) = ("198.51.100.81", "198.51.100.82");
    tracked(&view(&t, &open, a).await, "Job view tracked successfully.");
    assert_eq!(views(&t, &open).await, 1);
    tracked(&view(&t, &open, a).await, "Job view already tracked recently.");
    assert_eq!(views(&t, &open).await, 1);
    tracked(&view(&t, &open, b).await, "Job view tracked successfully.");
    assert_eq!(views(&t, &open).await, 2);
    let mut redis = core.django_cache.connection().expect("tests need Django's Redis on 6390");
    let key = DjangoCache::key(&dedupe_key(&open, a));
    assert_eq!(key, format!(":1:job_view_dedup:{open}:{a}"), "Django's key");
    let ttl: i64 = redis::cmd("TTL").arg(&key).query_async(&mut redis).await.unwrap();
    assert!(ttl > 3540 && ttl <= 3600, "an hour, as Django's dedupe: {ttl}");
    for other in [&draft, &expired] {
        missing(&view(&t, other, a).await);
        assert_eq!(views(&t, other).await, 0);
    }
    missing(&view(&t, "no-such-job", a).await);
    let down = Pending::new(&[("MULEARN_RS_DJANGO_CACHE_REDIS", "redis://127.0.0.1:1/1")]).await.unwrap().start().await;
    tracked(&view(&down, &open, "198.51.100.83").await, "Job view already tracked recently.");
    assert_eq!(views(&t, &open).await, 2, "not counted without the cache (W4-COM-32)");
    for ip in [a, b] {
        let (): () =
            redis::cmd("DEL").arg(DjangoCache::key(&dedupe_key(&open, ip))).query_async(&mut redis).await.unwrap();
    }
    crate::projects::assert_405(&t, None, &[("GET", format!("{C}/jobs/{open}/view/"))]).await;
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn analytics_for_the_company() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "anl", 8).await;
    let m = mark("anl");
    let (id, org) = company(&t.pool, &crew.users[0], "verified", &m).await;
    company(&t.pool, &crew.users[7], "verified", &format!("{m} other")).await;
    link(&t.pool, &id, &crew.users[1], &crew.users[0], "Accepted").await;
    mentor(&t.pool, &crew.users[2], &org, true).await;
    mentor(&t.pool, &crew.users[3], &org, false).await;
    let open = job(&t.pool, &id, &crew.users[0], "Active", &format!("{m} open")).await;
    let draft = job(&t.pool, &id, &crew.users[0], "Draft", &format!("{m} draft")).await;
    let own = job(&t.pool, &id, &crew.users[2], "Draft", &format!("{m} own")).await;
    sqlx::query("UPDATE company_jobs SET total_views = 3 WHERE id = ?").bind(&open).execute(&t.pool).await.unwrap();
    application(&t.pool, &open, &crew.users[5], "Selected").await;
    let get = |i: usize, job: &str| {
        let (t, tok, path) = (&t, crew.tok(i).to_owned(), format!("{C}/jobs/{job}/analytics/"));
        async move { t.get(&path, Some(&tok)).await }
    };
    let figures = |job: &str, title: String, views: i64, apps: i64, hired: i64, rate: f64| -> Value {
        json!({"job_id": job, "job_title": title, "total_views": views, "total_applications": apps,
               "total_hired": hired, "conversion_rate_percentage": rate})
    };
    let want = figures(&open, format!("{m} open"), 3, 1, 1, 33.33);
    for i in [0, 1, 2] {
        let res = get(i, &open).await;
        assert_eq!((res.ok(), res.general()), (&want, Some("Job analytics fetched successfully")));
    }
    application(&t.pool, &open, &crew.users[6], "Pending").await;
    let res = get(0, &open).await;
    assert_eq!(res.ok()["conversion_rate_percentage"], json!(66.67));
    assert_eq!(get(2, &own).await.ok(), &figures(&own, format!("{m} own"), 0, 0, 0, 0.0));
    assert_eq!(get(1, &draft).await.ok()["job_title"], json!(format!("{m} draft")));
    missing(&get(2, &draft).await);
    missing(&get(7, &open).await);
    for job in [open.as_str(), "no-such-job"] {
        let res = get(4, job).await;
        coded(&res, 404, profile::NOT_FOUND);
        assert!(res.json["message"].get("error_code").is_none(), "no company first, no code: {}", res.json);
    }
    coded(&get(3, &open).await, 403, MENTOR_INACTIVE);
    missing(&get(0, "no-such-job").await);
    crate::projects::assert_405(&t, Some(crew.tok(0)), &[("POST", format!("{C}/jobs/{open}/analytics/"))]).await;
    crew.drop(&t.pool).await;
}

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::OnceLock;

use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use platform::media::{MediaStore, Resolver};
use serde_json::{Map, json};

use super::*;
use crate::jobs::mail::card::{Card, draw};
use crate::jobs::test_ctx::{ctx, some_user};
use crate::registry::{ArgsRefused, bind};
use crate::testing::{Env, Lines};

/// A real PNG the poster check takes.
fn png() -> &'static [u8] {
    static PNG: OnceLock<Vec<u8>> = OnceLock::new();
    PNG.get_or_init(|| draw(&Card { name: "P", hashtag: "#p", karma: "1", code: "C", month: "M" }))
}

/// An image host on 127.0.0.1, named `posters.test`.
async fn host() -> (u16, FetchPoster) {
    let app = axum::Router::new()
        .route(
            "/a.png",
            axum::routing::get(|| async { ([(header::CONTENT_TYPE, "image/png")], png()).into_response() }),
        )
        .route("/busy", axum::routing::get(|| async { StatusCode::SERVICE_UNAVAILABLE }))
        .route("/page", axum::routing::get(|| async { ([(header::CONTENT_TYPE, "text/html")], "<html>") }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let fixed = Resolver::Fixed(vec![("posters.test".into(), IpAddr::V4(Ipv4Addr::LOCALHOST))]);
    (port, FetchPoster { fetch: Fetch::new(fixed, |_| true) })
}

fn args(record: &str, url: String, old: Option<&str>) -> PosterArgs {
    PosterArgs {
        record_id: record.into(),
        url,
        subdir: "posters".into(),
        field: "poster_thumbnail".into(),
        old_path: old.map(Into::into),
    }
}

#[test]
fn only_the_producer_s_fields_bind() {
    let call =
        |a: serde_json::Value| bind::<PosterArgs>(FetchPoster::PARAMS, a.as_array().unwrap().clone(), Map::new());
    let four = call(json!(["r", "https://x/a.png", "posters", "poster_thumbnail"])).unwrap();
    assert_eq!((four.field.as_str(), four.old_path), ("poster_thumbnail", None));
    assert_eq!(call(json!(["r", "u", "posters"])).unwrap().field, "poster_thumbnail", "Django's default field");
    assert_eq!(call(json!(["r", "u", "posters", "poster_thumbnail", null])).unwrap().old_path, None);
    assert_eq!(call(json!(["r", "u", "posters", "poster_thumbnail", "k", 1])).unwrap_err(), ArgsRefused::TooMany);
    assert_eq!(call(json!(["r", 5, "posters"])).unwrap_err(), ArgsRefused::Shape);
}

#[test]
fn only_failures_that_may_pass_are_retried() {
    for e in [FetchError::Connection, FetchError::Status(503), FetchError::Status(429), FetchError::Status(408)] {
        assert!(fetch_error(e).retryable());
    }
    for e in [
        FetchError::NotAllowed,
        FetchError::Status(404),
        FetchError::NotImage,
        FetchError::Invalid,
        FetchError::TooLarge,
    ] {
        assert!(!fetch_error(e).retryable());
    }
    assert_eq!(RETRY, Retry::times(3, Duration::from_secs(30)));
}

#[test]
fn the_last_attempt_says_it_gave_up() {
    let transient = || fetch_error(FetchError::Connection);
    assert!(!gives_up(&transient(), 0));
    assert!(!gives_up(&transient(), 2), "the third retry is still to come");
    assert!(gives_up(&transient(), 3), "retries spent");
    assert!(gives_up(&fetch_error(FetchError::NotImage), 0), "not worth retrying");
}

/// A live media record with `poster`; [`forget`] removes it.
async fn record(env: &Env, poster: Option<&str>) -> String {
    let (id, admin) = (uuid::Uuid::new_v4().to_string(), some_user(env).await);
    sqlx::query(
        "INSERT INTO media_content (id, content_type, title, date, poster_thumbnail, created_by, updated_by, created_at, \
         updated_at) VALUES (?, 'office_hours', 'Lane Y poster', '2026-12-26', ?, ?, ?, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
    )
    .bind(&id)
    .bind(poster)
    .bind(&admin)
    .bind(&admin)
    .execute(&env.core.pool)
    .await
    .unwrap();
    id
}

async fn poster_of(env: &Env, id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT poster_thumbnail FROM media_content WHERE id = ?")
        .bind(id)
        .fetch_one(&env.core.pool)
        .await
        .unwrap()
}

async fn forget(env: &Env, ids: &[&str]) {
    for id in ids {
        sqlx::query("DELETE FROM media_content WHERE id = ?").bind(id).execute(&env.core.pool).await.unwrap();
    }
}

fn files(root: &std::path::Path) -> usize {
    std::fs::read_dir(root.join("media_content/posters")).map_or(0, Iterator::count)
}

#[tokio::test]
async fn the_poster_replaces_the_old_one_only_after_the_download() {
    let Some(env) = Env::new().await else { return };
    let root: PathBuf = std::env::temp_dir().join(format!("mulearn-lane-y-{}", env.prefix));
    std::fs::create_dir_all(root.join("media_content/posters")).unwrap();
    let old = "media_content/posters/0b7c3f0e-1a2b-4c3d-9e8f-001122334455.png";
    std::fs::write(root.join(old), png()).unwrap();
    std::fs::write(root.join("outside.png"), b"keep").unwrap();
    let mut c = ctx(&env, 0, |_| {});
    c.core.media = MediaStore::new(&root, "https://api.mulearn.test");
    let (port, job) = host().await;
    let url = |path: &str| format!("http://posters.test:{port}{path}");
    let live = record(&env, Some(old)).await;

    let busy = job.run(&c, args(&live, url("/busy"), Some(old))).await.unwrap_err();
    assert!(busy.retryable() && busy.to_string().contains("503"));
    assert!(!job.run(&c, args(&live, url("/page"), Some(old))).await.unwrap_err().retryable(), "not an image");
    assert!(
        job.run(&c, args(&live, "http://127.0.0.1:9/a.png".into(), None)).await.unwrap_err().retryable(),
        "no answer"
    );
    assert!(!job.run(&c, args(&live, "ftp://posters.test/a.png".into(), None)).await.unwrap_err().retryable());
    assert_eq!(poster_of(&env, &live).await.as_deref(), Some(old), "the record keeps its poster meanwhile");
    assert_eq!(files(&root), 1);

    job.run(&c, args(&live, url("/a.png"), Some(old))).await.unwrap();
    let new = poster_of(&env, &live).await.unwrap();
    assert!(new.starts_with("media_content/posters/") && new != old);
    assert_eq!(std::fs::read(root.join(&new)).unwrap(), png());
    assert!(!root.join(old).exists(), "the replaced poster is deleted");
    job.run(&c, args(&live, url("/a.png"), Some("../outside.png"))).await.unwrap();
    assert!(root.join("outside.png").exists(), "nothing outside the poster folder is deleted");
    assert!(root.join(&new).exists(), "an old path that is not the poster's own key keeps the file");

    let gone = uuid::Uuid::new_v4().to_string();
    let deleted = record(&env, None).await;
    sqlx::query("UPDATE media_content SET deleted_at = UTC_TIMESTAMP(6) WHERE id = ?")
        .bind(&deleted)
        .execute(&env.core.pool)
        .await
        .unwrap();
    let before = files(&root);
    job.run(&c, args(&gone, url("/a.png"), None)).await.unwrap();
    job.run(&c, args(&deleted, url("/a.png"), None)).await.unwrap();
    assert_eq!((files(&root), poster_of(&env, &deleted).await), (before, None), "no file for a record gone or deleted");
    forget(&env, &[&live, &deleted]).await;
    std::fs::remove_dir_all(&root).unwrap();
}

#[tokio::test]
async fn refused_fields_and_the_last_attempt_log() {
    let Some(env) = Env::new().await else { return };
    let lines = Lines::global();
    let (port, job) = host().await;
    let url = format!("http://posters.test:{port}/busy");
    let first = ctx(&env, 0, |_| {});
    let last = ctx(&env, 3, |_| {});
    let other = PosterArgs { subdir: "events".into(), ..args("r", url.clone(), None) };
    assert!(!job.run(&first, other).await.unwrap_err().retryable());
    let title = PosterArgs { field: "title".into(), ..args("r", url.clone(), None) };
    assert!(!job.run(&first, title).await.unwrap_err().retryable());
    let record = format!("lane-y-{}", env.prefix);
    let _ = job.run(&first, args(&record, url.clone(), None)).await.unwrap_err();
    let said = |l: &Lines| l.text().lines().any(|line| line.contains("gave up") && line.contains(&record));
    assert!(!said(lines), "a retried attempt does not give up");
    assert!(job.run(&last, args(&record, url, None)).await.unwrap_err().retryable());
    assert!(said(lines), "the last attempt says it gave up");
}

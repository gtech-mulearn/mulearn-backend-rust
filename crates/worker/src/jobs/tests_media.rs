//! The media cleanup on committed rows and a local fake media worker
//! ([`fake`]): the expiry rule, confirmed keys only, attachments, a failing
//! worker, the batch limits, dry runs and the settings switch.

use std::sync::Arc;

use chrono::{NaiveDateTime, TimeDelta};
use serde_json::json;

use super::authserver::Remote;
use super::fixtures::db;
use super::media_cleanup::{MediaCleanup, cleanup};
use super::sweep::Mode;

#[path = "media_fake.rs"]
mod fake;

use fake::*;

#[tokio::test]
async fn expiry_moves_only_unfinished_uploads_past_their_expiry() {
    let Some(t) = db().await else { return };
    let pool = &t.env.core.pool;
    let me = owner(pool).await;
    let (old, later, start) = (Some(at(1, 0)), Some(at(3, 0)), at(1, 0));
    let pending = upload(pool, &me, "PENDING", old, start).await;
    let ready = upload(pool, &me, "READY", old, start).await;
    let failed = upload(pool, &me, "FAILED", old, start).await;
    let attached = upload(pool, &me, "ATTACHED", old, start).await;
    let fresh = upload(pool, &me, "PENDING", later, start).await;
    let open = upload(pool, &me, "READY", None, start).await;
    let gone = upload(pool, &me, "DELETING", old, start - TimeDelta::days(1)).await;
    let edge = upload(pool, &me, "PENDING", Some(now()), start).await;
    let fake = Fake { status: Some(200), ..Fake::default() };
    let core = serve(&t.env.core, &fake, false).await;
    let counts = cleanup(&core, Mode::Apply, now()).await.unwrap();
    let mut states = Vec::new();
    for up in [&pending, &ready, &failed, &attached, &fresh, &open, &gone, &edge] {
        states.push(row(pool, up).await.unwrap());
    }
    let seen = fake.seen.lock().unwrap().clone();
    wipe(pool, Some(&me)).await;
    assert_eq!(counts.to_string(), "expired=3 deleted=0");
    let state = |s: &str, t: NaiveDateTime| (s.to_owned(), t);
    let expired = state("DELETING", now());
    assert_eq!(states[..3], [expired.clone(), expired.clone(), expired], "changed now");
    assert_eq!(states[3], state("ATTACHED", start));
    assert_eq!((&states[4], &states[5]), (&state("PENDING", start), &state("READY", start)));
    assert_eq!(states[6], state("DELETING", start - TimeDelta::days(1)), "already DELETING: untouched");
    assert_eq!(states[7], state("PENDING", start), "expiring now is not past expiry");
    assert_eq!(seen.len(), 1, "one batch, to a worker that handled nothing");
    let (key, body) = &seen[0];
    assert_eq!(key, "wjx-svc");
    assert_eq!((&body["keys"][0], &body["media_ids"][0]), (&json!(gone.key), &json!(gone.id)), "oldest first");
    let mut next: Vec<&str> = (1..4).map(|i| body["keys"][i].as_str().unwrap()).collect();
    next.sort_unstable();
    let mut want = [pending.key.as_str(), ready.key.as_str(), failed.key.as_str()];
    want.sort_unstable();
    assert_eq!(next, want);
}

#[tokio::test]
async fn only_confirmed_keys_are_removed_and_attached_uploads_stay() {
    let Some(t) = db().await else { return };
    let pool = &t.env.core.pool;
    let me = owner(pool).await;
    let ups = uploads(pool, &me, 4, "DELETING", None, at(1, 0)).await;
    let used = upload(pool, &me, "DELETING", None, at(1, 0)).await;
    let kept = upload(pool, &me, "ATTACHED", None, at(1, 0)).await;
    sqlx::query(ATTACH).bind(&used.id).execute(pool).await.unwrap();
    let fake =
        Fake { skip: vec![ups[1].key.clone()], extra: vec![used.key.clone(), kept.key.clone()], ..Fake::default() };
    let core = serve(&t.env.core, &fake, false).await;
    let counts = cleanup(&core, Mode::Apply, now()).await.unwrap();
    let mut rows = Vec::new();
    for up in ups.iter().chain([&used, &kept]) {
        rows.push(row(pool, up).await.map(|r| r.0));
    }
    let seen = calls(&fake);
    wipe(pool, Some(&me)).await;
    assert_eq!(counts.to_string(), "expired=0 deleted=3");
    let deleting = Some("DELETING".to_owned());
    assert_eq!(rows[..4], [None, deleting.clone(), None, None], "the key the worker did not handle stays");
    assert_eq!(rows[4..], [deleting, Some("ATTACHED".to_owned())], "keys nobody asked about are ignored");
    assert_eq!(seen.len(), 1);
    let keys: Vec<String> = ups.iter().map(|u| u.key.clone()).collect();
    assert_eq!(seen[0][..4], keys[..]);
    assert!(!seen[0].contains(&used.key), "an attached upload is never sent");
}

#[tokio::test]
async fn a_failing_worker_removes_nothing_and_ends_the_run() {
    let Some(t) = db().await else { return };
    let pool = &t.env.core.pool;
    let me = owner(pool).await;
    uploads(pool, &me, 150, "DELETING", None, at(1, 0)).await;
    let mut runs = Vec::new();
    for status in [500, 302, 404] {
        let fake = Fake { status: Some(status), ..Fake::default() };
        let core = serve(&t.env.core, &fake, false).await;
        runs.push((status, cleanup(&core, Mode::Apply, now()).await.unwrap().to_string(), calls(&fake).len()));
    }
    let down = with_worker(&t.env.core, "http://127.0.0.1:9", false);
    runs.push((0, cleanup(&down, Mode::Apply, now()).await.unwrap().to_string(), 1));
    let n = left(pool).await;
    wipe(pool, Some(&me)).await;
    for (status, counts, calls) in runs {
        assert_eq!(counts, "expired=0 deleted=0 unavailable=1", "{status}");
        assert_eq!(calls, 1, "{status}: the run ends at the first failure");
    }
    assert_eq!(n, 150, "nothing was removed");
}

#[tokio::test]
async fn a_run_sends_at_most_20_batches_of_100_keys_oldest_first() {
    let Some(t) = db().await else { return };
    let pool = &t.env.core.pool;
    let me = owner(pool).await;
    let ups = uploads(pool, &me, 2005, "DELETING", None, at(1, 0)).await;
    let fake = Fake::default();
    let core = serve(&t.env.core, &fake, false).await;
    let counts = cleanup(&core, Mode::Apply, now()).await.unwrap();
    let seen = calls(&fake);
    let first_ids = fake.seen.lock().unwrap()[0].1["media_ids"].clone();
    let like = format!("{KEYS}%");
    let rest: Vec<String> =
        sqlx::query_scalar("SELECT id FROM media_asset WHERE storage_key LIKE ? ORDER BY updated_at")
            .bind(like)
            .fetch_all(pool)
            .await
            .unwrap();
    wipe(pool, Some(&me)).await;
    assert_eq!(counts.to_string(), "expired=0 deleted=2000");
    assert_eq!(seen.len(), 20);
    assert!(seen.iter().all(|call| call.len() == 100));
    let sent: Vec<&String> = seen.iter().flatten().collect();
    assert_eq!(sent, ups[..2000].iter().map(|u| &u.key).collect::<Vec<_>>(), "oldest change first, each once");
    assert_eq!(first_ids, json!(ups[..100].iter().map(|u| &u.id).collect::<Vec<_>>()));
    assert_eq!(rest, ups[2000..].iter().map(|u| u.id.clone()).collect::<Vec<_>>());
}

#[tokio::test]
async fn an_upload_attached_or_changed_meanwhile_stays() {
    let Some(t) = db().await else { return };
    let pool = &t.env.core.pool;
    let me = owner(pool).await;
    let ups = uploads(pool, &me, 3, "DELETING", None, at(1, 0)).await;
    let fake = Fake::default();
    let changes = vec![
        (ATTACH, ups[0].id.clone()),
        ("UPDATE media_asset SET status = 'ATTACHED' WHERE id = ?", ups[1].id.clone()),
    ];
    *fake.meanwhile.lock().unwrap() = Some((pool.clone(), changes));
    let core = serve(&t.env.core, &fake, false).await;
    let counts = cleanup(&core, Mode::Apply, now()).await.map(|c| c.to_string());
    let mut rows = Vec::new();
    for up in &ups {
        rows.push(row(pool, up).await.map(|r| r.0));
    }
    wipe(pool, Some(&me)).await;
    assert_eq!(counts.unwrap(), "expired=0 deleted=1");
    assert_eq!(rows, [Some("DELETING".to_owned()), Some("ATTACHED".to_owned()), None]);
}

#[tokio::test]
async fn a_dry_run_counts_and_changes_or_calls_nothing() {
    let Some(t) = db().await else { return };
    let pool = &t.env.core.pool;
    let me = owner(pool).await;
    let mut expired = Vec::new();
    for status in ["PENDING", "READY", "FAILED", "ATTACHED"] {
        expired.push(upload(pool, &me, status, Some(at(1, 0)), at(1, 0)).await);
    }
    uploads(pool, &me, 150, "DELETING", None, at(1, 0)).await;
    let would = 150 + others(pool).await.min(1850);
    let fake = Fake::default();
    let dry = serve(&t.env.core, &fake, true).await;
    let live = serve(&t.env.core, &fake, false).await;
    let direct = cleanup(&live, Mode::DryRun, now()).await.unwrap().to_string();
    let mut runs = vec![MediaCleanup.sweep(&dry).await.unwrap(), MediaCleanup.rehearse(&live).await.unwrap()];
    runs.push(super::once(&live, MediaCleanup::NAME, Mode::DryRun).await.unwrap());
    let mut states = Vec::new();
    for up in &expired {
        states.push(row(pool, up).await.unwrap());
    }
    let (n, called) = (left(pool).await, calls(&fake).len());
    wipe(pool, Some(&me)).await;
    assert_eq!(direct, format!("would_expire=3 would_delete={would}"));
    for counts in runs {
        assert_eq!((counts.get("would_delete"), counts.get("deleted")), (would, 0), "{counts}");
    }
    let unchanged: Vec<(String, NaiveDateTime)> =
        ["PENDING", "READY", "FAILED", "ATTACHED"].iter().map(|s| ((*s).to_owned(), at(1, 0))).collect();
    assert_eq!(states, unchanged);
    assert_eq!((n, called), (154, 0), "nothing changed, nothing called");
}

#[tokio::test]
async fn without_the_media_settings_the_job_does_nothing() {
    let Some(t) = db().await else { return };
    let pool = &t.env.core.pool;
    let me = owner(pool).await;
    let expired = upload(pool, &me, "PENDING", Some(at(1, 0)), at(1, 0)).await;
    let gone = upload(pool, &me, "DELETING", None, at(1, 0)).await;
    let mut settings = (*t.env.core.settings).clone();
    settings.media_cleanup_dry_run = false;
    let mut core = t.env.core.clone();
    core.settings = Arc::new(settings);
    let off = core.media_worker.is_none();
    let applied = cleanup(&core, Mode::Apply, now()).await.unwrap().to_string();
    let swept = MediaCleanup.sweep(&core).await.unwrap().to_string();
    let rows = (row(pool, &expired).await.map(|r| r.0), row(pool, &gone).await.map(|r| r.0));
    wipe(pool, Some(&me)).await;
    assert!(off, "the tests' settings leave the media worker off");
    assert_eq!((applied.as_str(), swept.as_str()), ("nothing", "nothing"));
    assert_eq!(rows, (Some("PENDING".to_owned()), Some("DELETING".to_owned())));
}

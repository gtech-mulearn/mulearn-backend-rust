//! The job list, the schedule switch, `run` and what every database job
//! shares.

use std::time::Duration;

use chrono::TimeDelta;
use platform::time::now_micros;

use super::fixtures::{MARK, db, id, user, with_system};
use super::sweep::{Counts, Mode, Run, Sweep, recent};
use super::*;
use crate::registry::JobError;

const EVENTS: &str = "mu_celery.event_cron.transition_event_statuses_task";

#[test]
fn every_job_is_registered_once_and_the_schedule_checks() {
    let registry = registry().unwrap();
    let names = registry.names();
    let plans = plans();
    assert_eq!(plans.len(), 16);
    for plan in &plans {
        assert_eq!(names.iter().filter(|n| **n == plan.entry.job).count(), 1, "{}", plan.entry.job);
    }
    assert!(names.contains(&::achievements::bulk_claim::TASK));
    let schedule = schedule();
    assert_eq!(schedule.len(), plans.len() + push::SCHEDULE.len());
    registry.check(&schedule).unwrap();
    for entry in &schedule {
        assert!(names.contains(&entry.job), "{}", entry.job);
    }
    let only = |name: &str| plans.iter().find(|p| p.entry.job == name).copied().unwrap();
    let org = only(aggregates::OrgAggregates::NAME);
    assert!(org.exclusive && org.dry_run && org.entry.every == Every::Minutes(15));
    let clear = only(authserver::ClearTokens::NAME);
    assert!(clear.exclusive && !clear.dry_run && clear.entry.every == Every::Hourly { minute: 50 });
    let media = only(media_cleanup::MediaCleanup::NAME);
    assert!(media.exclusive && media.dry_run && media.entry.every == Every::Minutes(30));
    assert!(!only(EVENTS).exclusive);
    assert_eq!(only(interns::TenureEnd::NAME).entry.every, Every::Daily { hour: 18, minute: 30 });
}

#[test]
fn every_task_rust_queues_has_a_handler() {
    let names = registry().unwrap().names();
    for task in [
        ::achievements::bulk_claim::TASK,
        ::accounts::discord::TASK,
        ::notify::dispatch::TASK,
        ::notify::push::campaigns::step::CHUNK_TASK,
        ::media_content::poster::TASK,
        ::donate::mail::TASK,
        ::vouchers::mail::TASK,
        ::integrations::kkem::mail::TASK,
        push::engine::RUN_ENGAGEMENT,
        push::engine::CHUNK,
        push::campaign::DISPATCH,
    ] {
        assert!(names.contains(&task), "{task}");
    }
}

#[test]
fn the_schedule_switch_enables_only_named_jobs_and_refuses_unknown_ones() {
    let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    assert!(enabled(&[]).unwrap().is_empty(), "an empty list enables nothing");
    let on = enabled(&names(&[EVENTS, push_logs::PurgePushLogs::NAME])).unwrap();
    assert_eq!(on.iter().map(|e| e.job).collect::<Vec<_>>(), [EVENTS, push_logs::PurgePushLogs::NAME]);
    assert_eq!(on[0].every, Every::Daily { hour: 0, minute: 35 });
    let unknown = enabled(&names(&[EVENTS, "mu_celery.nope"])).unwrap_err().to_string();
    assert!(unknown.contains("mu_celery.nope is not a scheduled job"), "{unknown}");
    let bulk = enabled(&names(&[::achievements::bulk_claim::TASK])).unwrap_err().to_string();
    assert!(bulk.contains("is not a scheduled job"), "{bulk}");
    let push = enabled(&names(&[push::campaign::DISPATCH])).unwrap();
    assert_eq!(push[0].every, Every::Minutes(1), "the push family's beat entries can be enabled");
    let twice = enabled(&names(&[EVENTS, EVENTS])).unwrap_err().to_string();
    assert!(twice.contains("names mu_celery.event_cron.transition_event_statuses_task twice"), "{twice}");
}

#[test]
fn the_bulk_check_handler_takes_the_message_the_route_queues() {
    let day = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let task = ::achievements::bulk_claim::task(day, day);
    assert!(registry().unwrap().names().contains(&task.name));
    let args: super::achievements::BulkArgs = serde_json::from_value(serde_json::Value::Object(task.kwargs)).unwrap();
    assert_eq!((args.date_from_str.as_str(), args.performed_by_id), ("2026-01-01", None));
    let extra = serde_json::json!({"date_from_str": "a", "date_to_str": "b", "other": 1});
    assert!(
        serde_json::from_value::<super::achievements::BulkArgs>(extra).is_err(),
        "unknown keyword arguments are refused"
    );
}

#[test]
fn recent_is_the_last_two_days() {
    let now = now_micros();
    assert!(recent(now - TimeDelta::hours(47), now) && recent(now, now));
    assert!(!recent(now - TimeDelta::hours(48), now) && !recent(now - TimeDelta::days(9), now));
}

#[test]
fn counts_add_up_by_label_in_order() {
    let mut c = Counts::default();
    assert_eq!(c.to_string(), "nothing");
    c.add("b", 2_u64);
    c.add("a", 0_usize);
    c.add("b", 3_i64);
    c.add("c", -1_i64);
    assert_eq!((c.get("a"), c.get("b"), c.get("c"), c.get("z")), (0, 5, u64::MAX, 0));
    assert_eq!(c.to_string(), format!("b=5 a=0 c={}", u64::MAX));
}

/// A job that writes one account, for what [`Run`] does with it.
#[derive(Default)]
struct Probe;

const PROBE: &str = "wjx-probe-account";

impl Sweep for Probe {
    const NAME: &'static str = "worker_test.probe";
    const DEADLINE: Duration = Duration::from_secs(5);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        sqlx::query(
            "INSERT INTO `user` (id, full_name, muid, email, created_at) VALUES (?, 'P', ?, ?, UTC_TIMESTAMP())",
        )
        .bind(PROBE)
        .bind(format!("{PROBE}@mulearn"))
        .bind(format!("{PROBE}@wjx.test"))
        .execute(&mut *run.tx)
        .await?;
        run.counts.add("written", 1_u64);
        Ok(())
    }
}

#[tokio::test]
async fn a_dry_run_rolls_back_and_an_applied_run_commits() {
    let Some(t) = db().await else { return };
    let pool = &t.env.core.pool;
    let exists = || async {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM `user` WHERE id = ?")
            .bind(PROBE)
            .fetch_one(pool)
            .await
            .unwrap()
    };
    sqlx::query("DELETE FROM `user` WHERE id = ?").bind(PROBE).execute(pool).await.unwrap();
    let counts = sweep::once(&Probe, &t.env.core, Mode::DryRun).await.unwrap();
    assert_eq!((counts.get("written"), exists().await), (1, 0));
    let counts = sweep::once(&Probe, &t.env.core, Mode::Apply).await.unwrap();
    let kept = exists().await;
    sqlx::query("DELETE FROM `user` WHERE id = ?").bind(PROBE).execute(pool).await.unwrap();
    assert_eq!((counts.get("written"), kept), (1, 1));
}

#[tokio::test]
async fn the_system_user_must_be_set_and_exist() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    assert!(run.system_user().await.unwrap_err().to_string().contains("SYSTEM_ADMIN_ID is not set"));
    run.core = with_system(&t.env.core, Some("wjx-nobody"));
    assert!(run.system_user().await.unwrap_err().to_string().contains("names no account"));
    let me = user(&mut run.tx, "System").await;
    run.core = with_system(&t.env.core, Some(&me));
    assert_eq!(run.system_user().await.unwrap(), me);
    assert!(run.today() >= (run.now - TimeDelta::hours(1)).date());
}

#[tokio::test]
async fn run_once_by_hand_dry_runs_locks_and_refuses_what_it_cannot_do() {
    let Some(t) = db().await else { return };
    let core = &t.env.core;
    let pool = &core.pool;
    let event = id();
    let by: String = sqlx::query_scalar("SELECT id FROM `user` ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    let past = now_micros() - TimeDelta::days(2);
    sqlx::query(
        "INSERT INTO events (id, title, status, start_datetime, end_datetime, organiser_type, updated_by, updated_at, \
         created_by, created_at) VALUES (?, ?, 'published', ?, ?, 'admin', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&event)
    .bind(format!("{MARK}event"))
    .bind(past)
    .bind(past + TimeDelta::hours(1))
    .bind(&by)
    .bind(&by)
    .execute(pool)
    .await
    .unwrap();
    let counts = once(core, EVENTS, Mode::DryRun).await;
    let status: String =
        sqlx::query_scalar("SELECT status FROM events WHERE id = ?").bind(&event).fetch_one(pool).await.unwrap();
    sqlx::query("DELETE FROM events WHERE id = ?").bind(&event).execute(pool).await.unwrap();
    assert!(counts.unwrap().get("completed") >= 1);
    assert_eq!(status, "published", "the dry run changed nothing");

    let org = aggregates::OrgAggregates::NAME;
    once(core, org, Mode::DryRun).await.unwrap();
    let held = crate::lock::try_lock(pool, &job_lock(org)).await.unwrap().expect("the lock was released");
    let busy = once(core, org, Mode::DryRun).await.unwrap_err().to_string();
    held.release().await;
    assert!(busy.contains("is running elsewhere"), "{busy}");

    let remote = once(core, authserver::ClearTokens::NAME, Mode::DryRun).await.unwrap_err().to_string();
    assert!(remote.contains("has no dry run"), "{remote}");
    let unknown = once(core, "mu_celery.nope", Mode::Apply).await.unwrap_err().to_string();
    assert!(unknown.contains("is not a scheduled job"), "{unknown}");
    let bulk = once(core, ::achievements::bulk_claim::TASK, Mode::DryRun).await.unwrap_err().to_string();
    assert!(bulk.contains("is not a scheduled job"), "{bulk}");
    let queued = once(core, push::campaign::DISPATCH, Mode::Apply).await.unwrap_err().to_string();
    assert!(queued.contains("runs from the queue only"), "{queued}");
}

#[tokio::test]
async fn every_dry_run_job_runs_and_rolls_back() {
    let Some(t) = db().await else { return };
    let core = with_system(&t.env.core, None);
    for plan in plans().into_iter().filter(|p| p.dry_run) {
        let name = plan.entry.job;
        match once(&core, name, Mode::DryRun).await {
            Ok(_) => {}
            // Jobs that write as the system user refuse to run without one,
            // and only when they have work.
            Err(e) => assert!(e.to_string().contains("SYSTEM_ADMIN_ID"), "{name}: {e}"),
        }
    }
}

#[test]
fn the_server_settings_example_runs_every_job() {
    let text = include_str!("../../../../deploy/mulearn.env.example");
    let vars: std::collections::HashMap<String, String> =
        dotenvy::from_read_iter(text.as_bytes()).collect::<Result<_, _>>().unwrap();
    let sorted = |mut names: Vec<String>| {
        names.sort();
        names
    };
    let list = |key: &str| sorted(platform::config::worker::names(&vars[key]));

    let registry = registry().unwrap();
    let served = registry.names().iter().filter(|n| n.starts_with("mu_celery.")).map(|n| (*n).to_owned()).collect();
    assert_eq!(list("MULEARN_RS_WORKER_TASKS"), sorted(served));

    let mut started = list("MULEARN_RS_WORKER_SCHEDULE");
    enabled(&started).unwrap();
    // Named in a comment until the authserver's internal API is live.
    for job in [authserver::ClearTokens::NAME, authserver::Revocations::NAME] {
        assert!(text.contains(&format!("#   {job}\n")) && !started.iter().any(|n| n == job), "{job}");
        started.push(job.to_owned());
    }
    assert_eq!(sorted(started), sorted(schedule().iter().map(|e| e.job.to_owned()).collect()));
}

//! Tests of [`super`] on Redis 6390/14 and `mu_test`: one leader, one run
//! per slot across instances, the daily catch-up and seeding.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use chrono::TimeDelta;

use super::*;
use crate::schedule::Every;
use crate::stop::{self, Trigger};
use crate::testing::Env;

const JOB: &str = "worker_test.tick";

fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text).unwrap().to_utc()
}

fn fixed(now: DateTime<Utc>) -> Clock {
    Arc::new(move || now)
}

/// A scheduler of `env`'s keys and lock for `every`, ticking every 20 ms.
fn scheduler(env: &Env, name: &str, every: Every, clock: Clock) -> Scheduler {
    Scheduler {
        entries: vec![Entry { job: JOB, every }],
        redis: env.redis.clone(),
        pool: env.core.pool.clone(),
        queue: env.prefix.clone(),
        name: name.to_owned(),
        lock: format!("{}-lock", env.prefix),
        prefix: format!("{}:", env.prefix),
        tick: Duration::from_millis(20),
        retry: Duration::from_millis(20),
        clock,
    }
}

fn start(s: Scheduler) -> (Trigger, tokio::task::JoinHandle<()>) {
    let (trigger, stop) = stop::channel();
    (trigger, tokio::spawn(s.run(stop)))
}

async fn last(env: &Env) -> Option<i64> {
    let mut conn = env.redis.clone();
    redis::cmd("GET").arg(format!("{}:sched:{JOB}:last", env.prefix)).query_async(&mut conn).await.unwrap()
}

async fn queued(env: &Env) -> u64 {
    env.len(&env.prefix).await
}

#[tokio::test]
async fn two_instances_queue_a_slot_once() {
    let Some(env) = Env::new().await else { return };
    let now = at("2026-12-26T10:00:10Z");
    let (a, b) =
        (scheduler(&env, "a", Every::Minutes(5), fixed(now)), scheduler(&env, "b", Every::Minutes(5), fixed(now)));
    let (one, two) = tokio::join!(a.tick(now), b.tick(now));
    assert_eq!(one.unwrap() + two.unwrap(), 1);
    assert_eq!(queued(&env).await, 1);
    assert_eq!(last(&env).await, Some(at("2026-12-26T10:00:00Z").timestamp()));
    assert_eq!(a.tick(now + TimeDelta::seconds(30)).await.unwrap(), 0, "the slot is recorded");
    let mut conn = env.redis.clone();
    let ttl: i64 = redis::cmd("TTL")
        .arg(format!("{}:sched:{JOB}:2026-12-26T10:00Z", env.prefix))
        .query_async(&mut conn)
        .await
        .unwrap();
    assert!((1..=600).contains(&ttl), "{ttl}");
    let raw: Vec<u8> = redis::cmd("RPOP").arg(&env.prefix).query_async(&mut conn).await.unwrap();
    let message = crate::message::decode(raw).unwrap();
    assert_eq!((message.task.as_str(), message.args.len(), message.kwargs.len()), (JOB, 0, 0));
    env.cleanup().await;
}

#[tokio::test]
async fn only_the_leader_schedules_and_another_takes_over_when_it_stops() {
    let Some(env) = Env::new().await else { return };
    let (a, a_task) = start(scheduler(&env, "a", Every::Minutes(5), fixed(at("2026-12-26T10:00:10Z"))));
    let b = scheduler(&env, "b", Every::Minutes(5), fixed(at("2026-12-26T10:05:10Z")));
    for _ in 0..250 {
        if queued(&env).await == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (b, b_task) = start(b);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(queued(&env).await, 1, "b does not lead while a does");
    a.raise();
    a_task.await.unwrap();
    for _ in 0..250 {
        if queued(&env).await == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(queued(&env).await, 2, "b leads once a released the lock");
    b.raise();
    b_task.await.unwrap();
    assert!(lock::try_lock(&env.core.pool, &format!("{}-lock", env.prefix)).await.unwrap().is_some(), "released");
    env.cleanup().await;
}

#[tokio::test]
async fn a_leader_that_lost_its_lock_stops_scheduling() {
    let Some(env) = Env::new().await else { return };
    let calls = Arc::new(AtomicI64::new(0));
    let counter = Arc::clone(&calls);
    let start_at = at("2026-12-26T10:00:10Z");
    // Every call is five minutes later: every tick of a leader queues a slot.
    let moving: Clock = Arc::new(move || start_at + TimeDelta::minutes(5 * counter.fetch_add(1, Ordering::SeqCst)));
    let mut a = scheduler(&env, "a", Every::Minutes(5), moving);
    a.retry = Duration::from_secs(30);
    let (a, a_task) = start(a);
    let name = format!("{}-lock", env.prefix);
    let mut holder = None;
    for _ in 0..250 {
        holder = sqlx::query_scalar::<_, Option<u64>>("SELECT IS_USED_LOCK(?)")
            .bind(&name)
            .fetch_one(&env.core.pool)
            .await
            .unwrap();
        if holder.is_some() && queued(&env).await > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let holder = holder.expect("a leads");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("KILL {holder}"))).execute(&env.core.pool).await.unwrap();
    let mut mine = None;
    for _ in 0..100 {
        mine = lock::try_lock(&env.core.pool, &name).await.unwrap();
        if mine.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mine = mine.expect("the lock is free once its connection is gone");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let settled = queued(&env).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(queued(&env).await, settled, "a stopped scheduling");
    a.raise();
    a_task.await.unwrap();
    mine.release().await;
    env.cleanup().await;
}

#[tokio::test]
async fn a_missed_daily_slot_runs_once_and_a_first_start_only_seeds() {
    let Some(env) = Env::new().await else { return };
    let now = at("2026-12-26T10:00:00Z");
    let s = scheduler(&env, "a", Every::Daily { hour: 3, minute: 0 }, fixed(now));
    assert_eq!(s.tick(now).await.unwrap(), 0, "a first start does not run the past slot");
    assert_eq!(last(&env).await, Some(at("2026-12-26T03:00:00Z").timestamp()));
    let mut conn = env.redis.clone();
    let three_days_ago = at("2026-12-23T03:00:00Z").timestamp();
    redis::cmd("SET")
        .arg(format!("{}:sched:{JOB}:last", env.prefix))
        .arg(three_days_ago)
        .query_async::<()>(&mut conn)
        .await
        .unwrap();
    assert_eq!(s.tick(now).await.unwrap(), 1, "three missed slots run once");
    assert_eq!(s.tick(now + TimeDelta::hours(5)).await.unwrap(), 0);
    assert_eq!(s.tick(now + TimeDelta::hours(17)).await.unwrap(), 1, "the next day's slot");
    assert_eq!(queued(&env).await, 2);
    assert_eq!(last(&env).await, Some(at("2026-12-27T03:00:00Z").timestamp()));
    env.cleanup().await;
}

#[tokio::test]
async fn a_stale_minute_slot_is_recorded_without_running() {
    let Some(env) = Env::new().await else { return };
    let s = scheduler(&env, "a", Every::Minutes(10), fixed(at("2026-12-26T10:07:00Z")));
    assert_eq!(s.tick(at("2026-12-26T10:07:00Z")).await.unwrap(), 0);
    assert_eq!(last(&env).await, Some(at("2026-12-26T10:00:00Z").timestamp()));
    assert_eq!(s.tick(at("2026-12-26T10:10:30Z")).await.unwrap(), 1);
    assert_eq!(s.tick(at("2026-12-26T10:00:30Z")).await.unwrap(), 0, "an older slot never runs again");
    assert_eq!(last(&env).await, Some(at("2026-12-26T10:10:00Z").timestamp()), "nor moves the record back");
    let empty = Scheduler {
        entries: Vec::new(),
        ..scheduler(&env, "b", Every::Minutes(10), fixed(at("2026-12-26T10:20:00Z")))
    };
    assert_eq!(empty.tick(at("2026-12-26T10:20:00Z")).await.unwrap(), 0);
    assert_eq!(queued(&env).await, 1);
    env.cleanup().await;
}

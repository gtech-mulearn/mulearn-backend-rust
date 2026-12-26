use chrono::TimeZone;
use serde_json::json;

use super::*;
use crate::jobs::push::fake_fcm::Fake;
use crate::jobs::push::test_rows::{device, logged, prefs, push_ctx, queued, token};
use crate::jobs::test_ctx::{drop_user, new_user};
use crate::registry::bind;
use crate::testing::Env;

fn args(users: &[&str]) -> ActivityArgs {
    ActivityArgs {
        notif_type: "LC_INVITE".into(),
        category: Some("LC".into()),
        user_ids: users.iter().map(|u| (*u).to_owned()).collect(),
        title: "T".into(),
        body: "B".into(),
        route: None,
        dedupe_key: "K".into(),
        data: Some(json!({"type": "LC_INVITE"}).as_object().unwrap().clone()),
        variant: Some("LC_INVITE:join".into()),
    }
}

fn utc(h: u32, m: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 2, h, m, 0).unwrap()
}

#[test]
fn the_producer_s_message_binds_and_comes_back_the_same() {
    let task = args(&["u1", "u2"]).task(&["u2".into()]);
    assert_eq!(task.name, notify::dispatch::TASK);
    let back: ActivityArgs = bind(SendActivityPush::PARAMS, task.args.clone(), task.kwargs.clone()).unwrap();
    assert_eq!(
        (back.user_ids, back.variant.as_deref(), back.data.unwrap()["type"].as_str()),
        (vec!["u2".to_owned()], Some("LC_INVITE:join"), Some("LC_INVITE"))
    );
    let positional = json!(["LC_INVITE", "LC", ["u1"], "T", "B", null, "K"]).as_array().unwrap().clone();
    assert!(bind::<ActivityArgs>(SendActivityPush::PARAMS, positional, Map::new()).is_ok(), "data and variant default");
}

#[test]
fn deferred_users_are_grouped_by_the_hour_rounded_up() {
    let groups = by_hour(vec![
        ("a".into(), utc(2, 30)),
        ("b".into(), utc(2, 30)),
        ("c".into(), utc(3, 0)),
        ("d".into(), utc(3, 1)),
    ]);
    assert_eq!(
        groups.into_iter().collect::<Vec<_>>(),
        vec![(utc(3, 0), vec!["a".into(), "b".into(), "c".into()]), (utc(4, 0), vec!["d".into()])]
    );
}

#[test]
fn a_spent_budget_queues_the_whole_chunk_again() {
    let a = args(&["u1", "u2", "u3"]);
    let chunk = ["u1".to_owned(), "u2".to_owned()];
    let wait = Delivered { retry_after: 12, deferred: vec![("u1".into(), utc(2, 30))], ..Delivered::default() };
    let ups = follow_ups(&a, &chunk, wait, utc(1, 0));
    assert_eq!(ups.len(), 1);
    assert_eq!((ups[0].0.args[2].clone(), ups[0].1), (json!(["u1", "u2"]), utc(1, 0) + chrono::Duration::seconds(12)));
    let deferred = Delivered { deferred: vec![("u2".into(), utc(2, 30))], ..Delivered::default() };
    let ups = follow_ups(&a, &chunk, deferred, utc(1, 0));
    assert_eq!((ups[0].0.args[2].clone(), ups[0].1), (json!(["u2"]), utc(3, 0)));
    assert!(follow_ups(&a, &chunk, Delivered::default(), utc(1, 0)).is_empty());
}

#[tokio::test]
async fn the_job_sends_and_defers_quiet_users_to_their_hour() {
    let Some(env) = Env::new().await else { return };
    let fake = Fake::start().await;
    let ctx = push_ctx(&env, &fake);
    let (awake, asleep) = (new_user(&env, "pa-awake").await, new_user(&env, "pa-asleep").await);
    prefs(&env, &awake, 0, 0, "Asia/Kolkata", "[]").await;
    let hour: i16 = Utc::now().with_timezone(&chrono_tz::Asia::Kolkata).format("%H").to_string().parse().unwrap();
    prefs(&env, &asleep, hour, (hour + 1) % 24, "Asia/Kolkata", "[]").await;
    device(&env, &awake, &token("ok"), None).await;
    device(&env, &asleep, &token("ok"), None).await;
    let mut a = args(&[&awake, &asleep]);
    a.dedupe_key = format!("LC_INVITE:{}", env.prefix);
    let job = SendActivityPush { fcm: SharedFcm::default() };
    job.run(&ctx, a.clone()).await.unwrap();
    assert_eq!(fake.got().len(), 1);
    assert_eq!(logged(&env, &awake).await[0].1, "sent");
    let later = queued(&env, notify::dispatch::TASK).await;
    assert_eq!(later.len(), 1, "one deferral");
    assert_eq!(later[0].args[2], json!([asleep]));
    let eta = later[0].eta.unwrap();
    assert!(
        eta > Utc::now() && eta.format("%M:%S").to_string() == "00:00",
        "the hour after the quiet end, rounded up: {eta}"
    );
    job.run(&ctx, a).await.unwrap();
    assert_eq!(fake.got().len(), 1, "a re-run sends nobody twice");
    env.cleanup().await;
    drop_user(&env, &awake).await;
    drop_user(&env, &asleep).await;
}

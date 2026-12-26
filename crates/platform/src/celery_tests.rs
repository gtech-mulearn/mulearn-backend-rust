//! Unit tests of [`super`]: the message, routing by name, hand-offs.

use super::*;

fn body_of(m: &Value) -> Value {
    let raw = base64::engine::general_purpose::STANDARD.decode(m["body"].as_str().unwrap()).unwrap();
    serde_json::from_slice(&raw).unwrap()
}

#[test]
fn message_matches_what_celery_writes() {
    // Fields and values captured from Celery 5.4 / kombu 5.7 `send_task` on Redis.
    let task = Task::new("mu_celery.task.send_email", vec![json!({"k": "é"}), json!("Subj"), json!(["a@x.org"])]);
    let m = message(&task, "id-1", "gen1@h");
    assert_eq!(
        body_of(&m),
        json!([[{"k": "é"}, "Subj", ["a@x.org"]], {}, {"callbacks": null, "errbacks": null, "chain": null, "chord": null}])
    );
    let h = &m["headers"];
    assert_eq!(
        (h["task"].as_str(), h["id"].as_str(), h["root_id"].as_str()),
        (Some(task.name), Some("id-1"), Some("id-1"))
    );
    assert_eq!(h["argsrepr"], "[{'k': 'é'}, 'Subj', ['a@x.org']]");
    assert_eq!(h["kwargsrepr"], "{}");
    assert_eq!((h["lang"].as_str(), h["retries"].as_i64()), (Some("py"), Some(0)));
    let p = &m["properties"];
    assert_eq!(p["delivery_info"], json!({"exchange": "", "routing_key": "celery"}));
    assert_eq!((p["correlation_id"].as_str(), p["body_encoding"].as_str()), (Some("id-1"), Some("base64")));
    assert_eq!((m["content-type"].as_str(), m["content-encoding"].as_str()), (Some("application/json"), Some("utf-8")));
}

#[test]
fn hidden_arguments_stay_in_the_body_only() {
    let m = message(&Task::new("t", vec![json!("token-123")]).hidden(), "i", "o");
    assert_eq!(
        (m["headers"]["argsrepr"].as_str(), m["headers"]["kwargsrepr"].as_str()),
        (Some("(hidden)"), Some("(hidden)"))
    );
    assert_eq!(body_of(&m)[0], json!(["token-123"]));
}

#[test]
fn rust_worker_jobs_are_routed_to_its_own_list() {
    let rust = Task::new("mulearn_rs.t", vec![json!(1)]);
    assert_eq!(rust.queue, RUST_QUEUE);
    let m = message(&rust, "i", "o");
    assert_eq!(m["properties"]["delivery_info"], json!({"exchange": "", "routing_key": "mulearn-rs"}));
    assert_eq!(body_of(&m)[0], json!([1]));
    assert_eq!(Task::new("mulearn_rsx.t", vec![]).queue, QUEUE, "the prefix ends with its dot");
    assert_eq!(Task::new("mu_celery.push_tasks.run_engagement", vec![]).for_rust_worker().queue, RUST_QUEUE);
}

#[tokio::test]
async fn django_tasks_move_only_when_listed() {
    let listed = Broker::connect(None, &["mu_celery.task.send_email".to_owned()]).await.unwrap();
    let none = Broker::connect(None, &[]).await.unwrap();
    let mail = Task::new("mu_celery.task.send_email", vec![]);
    let push = Task::new("mu_celery.push_tasks.send_activity_push", vec![]);
    let job = Task::new("mulearn_rs.donate.send_receipt_mail", vec![]);
    assert_eq!(
        (listed.queue_for(&mail), listed.queue_for(&push), listed.queue_for(&job)),
        (RUST_QUEUE, QUEUE, RUST_QUEUE)
    );
    assert_eq!((none.queue_for(&mail), none.queue_for(&push), none.queue_for(&job)), (QUEUE, QUEUE, RUST_QUEUE));
    let prefix = Broker::connect(None, &["mu_celery.task".to_owned()]).await.unwrap();
    assert_eq!(prefix.queue_for(&mail), QUEUE, "names match whole");
}

/// The broker of the routing test: the bench Redis, database 8.
const TEST_BROKER: &str = "redis://127.0.0.1:6390/8";

async fn drain(conn: &mut ConnectionManager, list: &str, id: &str) -> Option<Value> {
    let raw: Vec<String> = redis::cmd("LRANGE").arg(list).arg(0).arg(-1).query_async(conn).await.unwrap();
    let found = raw.iter().map(|r| serde_json::from_str::<Value>(r).unwrap()).find(|m| m["headers"]["id"] == id);
    if let Some(m) = &found {
        let _: i64 = redis::cmd("LREM").arg(list).arg(0).arg(m.to_string()).query_async(conn).await.unwrap();
    }
    found
}

#[tokio::test]
async fn send_pushes_onto_the_routed_list() {
    if std::env::var_os("MULEARN_RS_TEST_ENV_FILE").is_none() {
        return; // needs the bench Redis
    }
    let broker = Broker::connect(Some(TEST_BROKER), &["mu_celery.task.onboard_user".to_owned()]).await.unwrap();
    let mut conn = broker.connection().expect("the bench Redis on 6390");
    let moved = broker.send(&Task::new("mu_celery.task.onboard_user", vec![json!("u")])).await.unwrap();
    let stays = broker.send(&Task::new("mu_celery.task.send_email", vec![json!("e")])).await.unwrap();
    let m = drain(&mut conn, RUST_QUEUE, &moved).await.expect("a listed task on the Rust list");
    assert_eq!(m["properties"]["delivery_info"]["routing_key"], RUST_QUEUE);
    assert!(drain(&mut conn, QUEUE, &moved).await.is_none());
    let m = drain(&mut conn, QUEUE, &stays).await.expect("any other Django task on celery");
    assert_eq!(m["properties"]["delivery_info"]["routing_key"], QUEUE);
    assert!(drain(&mut conn, RUST_QUEUE, &stays).await.is_none());
}

#[test]
fn display_copies_are_capped() {
    let m = message(&Task::new("t", vec![json!("x".repeat(5000))]), "i", "o");
    assert_eq!(m["headers"]["argsrepr"].as_str().unwrap().chars().count(), REPR_MAX);
}

#[tokio::test]
async fn without_a_broker_sending_fails_and_hand_off_is_quiet() {
    let broker = Broker::connect(None, &[]).await.unwrap();
    assert!(matches!(broker.send(&Task::new("t", vec![])).await, Err(SendError::NotConfigured)));
    broker.hand_off(Task::new("t", vec![]), "test");
}

#[tokio::test]
async fn one_hand_off_holds_one_slot_for_all_its_tasks() {
    let broker = Broker::connect(None, &[]).await.unwrap();
    broker.hand_off_all(Vec::new(), "test");
    assert_eq!(broker.pending.available_permits(), MAX_PENDING, "nothing to queue takes no slot");
    broker.hand_off_all(vec![Task::new("a", vec![]), Task::new("b", vec![]), Task::new("c", vec![])], "test");
    assert_eq!(broker.pending.available_permits(), MAX_PENDING - 1);
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(broker.pending.available_permits(), MAX_PENDING, "the slot is given back");
    let held = broker.pending.clone().acquire_many_owned(MAX_PENDING as u32).await.unwrap();
    broker.hand_off_all(vec![Task::new("d", vec![])], "test");
    assert_eq!(broker.pending.available_permits(), 0, "dropped while every slot is taken");
    drop(held);
}

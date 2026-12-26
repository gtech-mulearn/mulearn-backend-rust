//! Unit tests of [`super`]: Celery's own messages, `platform::celery`'s,
//! every refusal, retries and the log guard.

use platform::celery::{Task, message};
use serde_json::json;

use super::*;

/// `app.send_task("worker_test.echo", args=["m-1", {"n": 1, "s": "é"}, [1, 2]], kwargs={"flag": True},
/// queue=..., countdown=2)` as Celery 5.4.0 / kombu 5.4.2 wrote it to Redis on 2026-12-26 (the origin's
/// host name and the queue name replaced).
const CELERY: &str = r#"{"body": "W1sibS0xIiwgeyJuIjogMSwgInMiOiAiXHUwMGU5In0sIFsxLCAyXV0sIHsiZmxhZyI6IHRydWV9LCB7ImNhbGxiYWNrcyI6IG51bGwsICJlcnJiYWNrcyI6IG51bGwsICJjaGFpbiI6IG51bGwsICJjaG9yZCI6IG51bGx9XQ==", "content-encoding": "utf-8", "content-type": "application/json", "headers": {"lang": "py", "task": "worker_test.echo", "id": "0843cf6f-d9e4-4c90-ae54-bf86c65025cb", "shadow": null, "eta": "2026-12-26T10:02:42.981706+00:00", "expires": null, "group": null, "group_index": null, "retries": 0, "timelimit": [null, null], "root_id": "0843cf6f-d9e4-4c90-ae54-bf86c65025cb", "parent_id": null, "argsrepr": "['m-1', {'n': 1, 's': '\u00e9'}, [1, 2]]", "kwargsrepr": "{'flag': True}", "origin": "gen1@host", "ignore_result": false, "replaced_task_nesting": 0, "stamped_headers": null, "stamps": {}}, "properties": {"correlation_id": "0843cf6f-d9e4-4c90-ae54-bf86c65025cb", "reply_to": "8dca872d-6bda-3a73-8e28-0b99f4a6867b", "delivery_mode": 2, "delivery_info": {"exchange": "", "routing_key": "mulearn-rs"}, "priority": 0, "body_encoding": "base64", "delivery_tag": "753465c6-4e74-4d4e-87e6-3bfd00116824"}}"#;

fn refusal(raw: &str) -> Refusal {
    decode(raw.as_bytes().to_vec()).unwrap_err().why
}

/// `CELERY` with `edit` applied to its JSON.
fn edited(edit: impl FnOnce(&mut Value)) -> String {
    let mut m: Value = serde_json::from_str(CELERY).unwrap();
    edit(&mut m);
    m.to_string()
}

/// `CELERY` with `body` as its body.
fn with_body(body: &Value) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(body.to_string());
    edited(|m| m["body"] = json!(b64))
}

#[test]
fn celery_messages_decode() {
    let m = decode(CELERY.as_bytes().to_vec()).unwrap();
    assert_eq!((m.task.as_str(), m.id.as_str()), ("worker_test.echo", "0843cf6f-d9e4-4c90-ae54-bf86c65025cb"));
    assert_eq!(m.args, vec![json!("m-1"), json!({"n": 1, "s": "é"}), json!([1, 2])]);
    assert_eq!(Value::Object(m.kwargs.clone()), json!({"flag": true}));
    assert_eq!(m.eta, parse_time("2026-12-26T10:02:42.981706+00:00"));
    assert_eq!((m.expires, m.retries), (None, 0));
    assert_eq!(m.raw, CELERY, "kept byte for byte for the acknowledgement");
}

#[test]
fn platform_celery_messages_decode() {
    let mut task = Task::new("mulearn_rs.vouchers.send_voucher_mail", vec![json!("v-1"), json!("create")]);
    task.kwargs.insert("variant".into(), json!("B"));
    let raw = message(&task.hidden().for_rust_worker(), "id-9", "gen1@mulearn-rs").to_string();
    let m = decode(raw.into_bytes()).unwrap();
    assert_eq!((m.task.as_str(), m.id.as_str()), ("mulearn_rs.vouchers.send_voucher_mail", "id-9"));
    assert_eq!((m.args, Value::Object(m.kwargs)), (vec![json!("v-1"), json!("create")], json!({"variant": "B"})));
    assert_eq!((m.eta, m.expires, m.retries), (None, None, 0));
}

#[test]
fn headers_and_envelope_are_checked() {
    assert_eq!(refusal("not json"), Refusal::NotJson);
    assert_eq!(refusal("[1, 2]"), Refusal::NotJson);
    assert_eq!(decode(vec![0xff, 0xfe]).unwrap_err().why, Refusal::NotJson);
    assert_eq!(refusal(&edited(|m| m["headers"] = json!(null))), Refusal::NotProtocol2);
    assert_eq!(refusal(&edited(|m| m["headers"]["task"] = json!(null))), Refusal::NotProtocol2);
    assert_eq!(refusal(&edited(|m| m["headers"]["id"] = json!(7))), Refusal::NotProtocol2);
    assert_eq!(refusal(&edited(|m| m["content-type"] = json!("application/x-python-serialize"))), Refusal::Encoding);
    assert_eq!(refusal(&edited(|m| m["content-encoding"] = json!("binary"))), Refusal::Encoding);
    assert_eq!(refusal(&edited(|m| m["headers"]["compression"] = json!("application/x-gzip"))), Refusal::Encoding);
    assert_eq!(refusal(&edited(|m| m["properties"]["body_encoding"] = json!("utf-8"))), Refusal::Encoding);
    assert_eq!(refusal(&edited(|m| m["properties"] = json!("x"))), Refusal::Header("properties"));
    assert_eq!(refusal(&edited(|m| m["headers"]["retries"] = json!(-1))), Refusal::Header("retries"));
    assert_eq!(refusal(&edited(|m| m["headers"]["eta"] = json!("soon"))), Refusal::Header("eta"));
    assert_eq!(refusal(&edited(|m| m["headers"]["expires"] = json!(5))), Refusal::Header("expires"));
    assert_eq!(refusal(&edited(|m| m["body"] = json!("%%%"))), Refusal::Encoding);
    let big = edited(|m| m["headers"]["argsrepr"] = json!("x".repeat(MAX_BYTES)));
    let refused = decode(big.clone().into_bytes()).unwrap_err();
    assert_eq!((refused.why, refused.raw.len()), (Refusal::TooLarge, big.len()), "kept to be acknowledged");
}

#[test]
fn a_refused_message_keeps_its_id_and_name_for_the_log() {
    let refused = decode(edited(|m| m["properties"]["priority"] = json!(5)).into_bytes()).unwrap_err();
    assert_eq!(refused.why, Refusal::Priority);
    assert_eq!(refused.id.as_deref(), Some("0843cf6f-d9e4-4c90-ae54-bf86c65025cb"));
    assert_eq!(refused.task.as_deref(), Some("worker_test.echo"));
}

#[test]
fn priorities_above_zero_are_refused() {
    for priority in [json!(1), json!(9), json!(-1), json!("0"), json!(0.5)] {
        assert_eq!(
            refusal(&edited(|m| m["properties"]["priority"] = priority.clone())),
            Refusal::Priority,
            "{priority}"
        );
    }
    for priority in [json!(0), json!(null)] {
        assert!(decode(edited(|m| m["properties"]["priority"] = priority.clone()).into_bytes()).is_ok(), "{priority}");
    }
    assert!(decode(edited(|m| m["properties"].as_object_mut().unwrap().clear()).into_bytes()).is_err(), "no encoding");
}

#[test]
fn bodies_are_checked() {
    let embed = json!({"callbacks": null, "errbacks": null, "chain": null, "chord": null});
    assert!(decode(with_body(&json!([[], {}, embed])).into_bytes()).is_ok());
    assert!(decode(with_body(&json!([[], {}, {"chain": []}])).into_bytes()).is_ok(), "an empty chain is none");
    assert_eq!(refusal(&with_body(&json!([[], {}]))), Refusal::Body);
    assert_eq!(refusal(&with_body(&json!([{}, {}, embed]))), Refusal::Body);
    assert_eq!(refusal(&with_body(&json!([[], [], embed]))), Refusal::Body);
    assert_eq!(refusal(&with_body(&json!({"args": []}))), Refusal::Body);
    for workflow in ["callbacks", "errbacks", "chain", "chord"] {
        let body = json!([[], {}, {workflow: [{"task": "x"}]}]);
        assert_eq!(refusal(&with_body(&body)), Refusal::Workflow, "{workflow}");
    }
}

#[test]
fn kombu_typed_values_are_refused_anywhere() {
    let typed = json!({"__type__": "datetime", "__value__": "2026-12-26T10:00:00"});
    for (args, kwargs) in
        [(json!([typed]), json!({})), (json!([[1, {"deep": typed}]]), json!({})), (json!([]), json!({"when": typed}))]
    {
        assert_eq!(refusal(&with_body(&json!([args, kwargs, {}]))), Refusal::KombuType);
    }
    assert!(decode(with_body(&json!([["__type__"], {"type": "x"}, {}])).into_bytes()).is_ok(), "only as a key");
}

#[test]
fn naive_and_offset_times_are_read_as_utc() {
    let m = decode(edited(|m| m["headers"]["eta"] = json!("2026-12-26T10:00:00")).into_bytes()).unwrap();
    assert_eq!(m.eta.map(isoformat).as_deref(), Some("2026-12-26T10:00:00.000000+00:00"));
    let m = decode(edited(|m| m["headers"]["expires"] = json!("2026-12-26T15:30:00+05:30")).into_bytes()).unwrap();
    assert_eq!(m.expires.map(isoformat).as_deref(), Some("2026-12-26T10:00:00.000000+00:00"));
}

#[test]
fn due_and_expiry() {
    let m = decode(CELERY.as_bytes().to_vec()).unwrap();
    let eta = m.eta.unwrap();
    assert!(!m.is_due(eta - chrono::TimeDelta::milliseconds(1)));
    assert!(m.is_due(eta) && m.is_due(eta + chrono::TimeDelta::seconds(1)));
    assert!(!m.is_expired(eta), "no expiry");
    let m = decode(edited(|m| m["headers"]["expires"] = json!(isoformat(eta))).into_bytes()).unwrap();
    assert!(!m.is_expired(eta - chrono::TimeDelta::milliseconds(1)) && m.is_expired(eta));
    let now = decode(message(&Task::new("t", vec![]), "i", "o").to_string().into_bytes()).unwrap();
    assert!(now.is_due(eta), "no eta is due at once");
}

#[test]
fn a_retry_counts_up_and_sets_the_eta() {
    let m = decode(CELERY.as_bytes().to_vec()).unwrap();
    let when = parse_time("2026-12-27T00:00:00.5+00:00").unwrap();
    let again = decode(m.retried(when).into_bytes()).unwrap();
    assert_eq!((again.retries, again.eta, again.id.as_str()), (1, Some(when), m.id.as_str()));
    assert_eq!((&again.args, &again.kwargs), (&m.args, &m.kwargs));
    let third = decode(again.retried(when).into_bytes()).unwrap();
    assert_eq!(third.retries, 2);
    let raw: Value = serde_json::from_str(&m.retried(when)).unwrap();
    assert_eq!(raw["headers"]["eta"], "2026-12-27T00:00:00.500000+00:00");
    assert_eq!(raw["headers"]["argsrepr"], "['m-1', {'n': 1, 's': 'é'}, [1, 2]]", "everything else kept");
}

#[test]
fn reasons_label_the_dropped_metric() {
    assert_eq!(Refusal::TooLarge.reason(), "too_large");
    assert_eq!(Refusal::Header("eta").reason(), "undecodable");
    assert_eq!(Refusal::Body.reason(), "undecodable");
    assert_eq!(Refusal::Priority.reason(), "priority");
    assert_eq!(Refusal::KombuType.reason(), "kombu_type");
    assert_eq!(Refusal::Workflow.reason(), "workflow");
}

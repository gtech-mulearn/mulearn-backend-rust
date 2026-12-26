//! Unit tests of [`super::check`]: Django's order of checks and texts, and
//! W5-MDA-2, -3 and -4.

use chrono::TimeDelta;

use super::*;

const MEDIA: &str = "med_AAAAAAAAAAAAAAAAAAAAAA";
const KEY: &str = "user/cover/7f3c9e2a-1b4d-4c8e-9a10-5d2e6b7c8f90.webp";

fn upload(status: &str, expires_in: i64) -> Upload {
    Upload {
        id: MEDIA.into(),
        upload_id: "upl_AAAAAAAAAAAAAAAAAAAAAA".into(),
        storage_key: KEY.into(),
        status: status.into(),
        expires_at: Some(now_micros() + TimeDelta::seconds(expires_in)),
    }
}

fn body(changes: &[(&str, Value)]) -> Body {
    let mut v = json!({"media_id": MEDIA, "storage_key": KEY, "mime_type": "image/webp",
                       "size_bytes": 1000, "width": 800, "height": 70_000, "etag": "e-1"});
    for (k, x) in changes {
        v[*k] = x.clone();
    }
    Body::from_json(v.as_object().unwrap().clone())
}

fn run(u: &Upload, b: &Body) -> Result<Option<Stored>, String> {
    check(u, b, now_micros())
}

#[test]
fn a_pending_upload_becomes_ready_with_clamped_sides() {
    let got = run(&upload("PENDING", 60), &body(&[])).unwrap().unwrap();
    assert_eq!(got, Stored { size_bytes: 1000, width: 800, height: 65_535, etag: Some("e-1".into()) });
    let no_etag = run(&upload("PENDING", 60), &body(&[("etag", Value::Null)])).unwrap().unwrap();
    assert_eq!(no_etag.etag, None);
}

#[test]
fn repeats_change_nothing_and_details_must_match_first() {
    assert_eq!(run(&upload("READY", 60), &body(&[])), Ok(None));
    assert_eq!(run(&upload("ATTACHED", -60), &body(&[("size_bytes", json!(0))])), Ok(None));
    let mismatch = Err("Upload details do not match".to_owned());
    assert_eq!(run(&upload("READY", 60), &body(&[("media_id", json!("med_BBBBBBBBBBBBBBBBBBBBBB"))])), mismatch);
    assert_eq!(run(&upload("PENDING", 60), &body(&[("storage_key", json!("x"))])), mismatch);
    assert_eq!(run(&upload("PENDING", 60), &Body::default()), mismatch, "a body that is not an object");
}

#[test]
fn finished_or_expired_uploads_can_no_longer_complete() {
    assert_eq!(run(&upload("DELETING", 60), &body(&[])), Err("Upload can no longer be completed (DELETING)".into()));
    assert_eq!(run(&upload("FAILED", 60), &body(&[])), Err("Upload can no longer be completed (FAILED)".into()));
    assert_eq!(run(&upload("PENDING", -1), &body(&[])), Err("Upload can no longer be completed (PENDING)".into()));
    let mut open = upload("PENDING", 0);
    open.expires_at = None;
    assert!(run(&open, &body(&[])).unwrap().is_some());
}

#[test]
fn reported_values_are_checked_in_order() {
    let u = upload("PENDING", 60);
    let size = Err("'size_bytes' must be a positive whole number".to_owned());
    for bad in [json!(0), json!(-5), json!(2.5), json!(true), json!("10"), json!(4_294_967_296_u64)] {
        assert_eq!(run(&u, &body(&[("size_bytes", bad.clone())])), size, "{bad}");
    }
    assert!(run(&u, &body(&[("size_bytes", json!(4_294_967_295_u64))])).is_ok());
    assert_eq!(run(&u, &body(&[("width", json!(0))])), Err("'width' must be a positive whole number".into()));
    assert_eq!(run(&u, &body(&[("height", Value::Null)])), Err("'height' must be a positive whole number".into()));
    assert_eq!(run(&u, &body(&[("mime_type", json!("image/png"))])), Err("'mime_type' must be image/webp".into()));
    assert_eq!(run(&u, &body(&[("etag", json!(5))])), Err("'etag' is invalid".into()));
    assert_eq!(run(&u, &body(&[("etag", json!("e".repeat(129)))])), Err("'etag' is invalid".into()));
    assert!(run(&u, &body(&[("etag", json!("e".repeat(128)))])).is_ok());
}

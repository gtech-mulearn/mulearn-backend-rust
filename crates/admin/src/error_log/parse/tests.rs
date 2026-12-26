use proptest::prelude::*;
use serde_json::json;

use super::*;

/// One entry as `log_request_exception` writes it.
fn logged(at: &str, id: &str, path: &str, auth: &str, body: &str) -> String {
    format!(
        "{at} ERROR EXCEPTION INFO:\nID: {id}\nTYPE: KeyError\nMESSAGE: 'x'\nMETHOD: POST\nPATH: {path}\n\
         AUTH: \n{auth}\nBODY: \n{body}\nTRACEBACK: Traceback (most recent call last):\n  File \"a.py\"\nKeyError: 'x'\n"
    )
}

#[test]
fn entries_group_by_id_newest_first_with_patched_ones_left_out() {
    let log = [
        logged(
            "2026-12-20 09:00:00,000",
            "aa",
            "/api/v1/a/",
            "{\n    \"muid\": \"u1@mulearn\",\n    \"token\": \"t\"\n}",
            "{\n    \"password\": \"p\"\n}",
        ),
        logged("2026-12-20 10:00:00,500", "bb", "/api/v1/b/", "No Auth data", "a=1&otp=99"),
        "2026-12-20 10:30:00,000 ERROR PATCHED : aa\n".to_owned(),
        logged("2026-12-20 11:00:00,000", "aa", "/api/v1/a/", "{}", "{\"n\": 1}"),
        logged("2026-12-20 12:00:00,000", "bb", "/api/v1/b/", "No Auth data", "a=1&otp=99"),
    ]
    .concat();
    let parsed = read(&log);
    assert_eq!(parsed.entries.len(), 4);
    assert_eq!(parsed.muids, 1);
    let grouped = parsed.grouped();
    let tb = "Traceback (most recent call last):\n  File \"a.py\"\nKeyError: 'x'\n";
    assert_eq!(
        serde_json::Value::Array(grouped),
        json!([
            {"id": "bb", "timestamp": ["2026-12-20T12:00:00", "2026-12-20T10:00:00.500000"], "type": ["KeyError"],
             "message": ["'x'"], "method": ["POST"], "path": ["/api/v1/b/"], "auth": ["No Auth data"],
             "body": ["a=1&otp=********"], "traceback": [tb]},
            {"id": "aa", "timestamp": ["2026-12-20T11:00:00"], "type": ["KeyError"], "message": ["'x'"],
             "method": ["POST"], "path": ["/api/v1/a/"], "auth": [], "body": [{"n": 1}], "traceback": [tb]},
        ])
    );
    assert_eq!(parsed.heatmap(), json!({"/api/v1/a/": 2, "/api/v1/b/": 2}).as_object().unwrap().clone());
    assert_eq!(parsed.last_incident().unwrap().to_string(), "2026-12-20 12:00:00");
}

#[test]
fn headers_and_patches_count_only_at_the_start_of_a_line() {
    let forged = "x 2026-12-20 13:00:00,000 ERROR EXCEPTION INFO:\nID: forged";
    let log = [
        logged("2026-12-20 09:00:00,000", "aa", "/a/", "{}", forged),
        logged("2026-12-20 09:30:00,000", "cc", "/c/", "{}", "x 2026-12-20 23:00:00,000 ERROR PATCHED : aa"),
    ]
    .concat();
    let parsed = read(&log);
    assert_eq!(parsed.entries.len(), 2);
    assert!(parsed.patches.is_empty());
    let ids: Vec<_> = parsed.grouped().iter().map(|g| g["id"].clone()).collect();
    assert_eq!(ids, [json!("cc"), json!("aa")]);
}

#[test]
fn a_later_patch_wins_and_a_later_occurrence_survives_it() {
    let log = [
        logged("2026-12-20 09:00:00,000", "aa", "/a/", "{}", "{}"),
        "2026-12-20 09:10:00,000 ERROR PATCHED : aa\n".to_owned(),
        "2026-12-20 08:00:00,000 ERROR PATCHED : aa\n".to_owned(),
    ]
    .concat();
    assert_eq!(read(&log).grouped().len(), 1, "the last PATCHED line (08:00) is older than the entry");
    let patched = format!("{log}2026-12-20 09:00:00,001 ERROR PATCHED : aa\n");
    assert_eq!(read(&patched).grouped(), Vec::<serde_json::Value>::new());
}

#[test]
fn missing_fields_leave_their_lists_empty_and_the_id_null() {
    let parsed = read("2026-12-20 09:00:00,000 ERROR EXCEPTION INFO:\nsomething else\n");
    assert_eq!(
        serde_json::Value::Array(parsed.grouped()),
        json!([{"id": null, "timestamp": ["2026-12-20T09:00:00"], "type": [], "message": [], "method": [],
                "path": [], "auth": [], "body": [], "traceback": []}])
    );
    assert!(parsed.heatmap().is_empty());
    assert!(read("").last_incident().is_none());
}

#[test]
fn a_field_is_read_after_the_one_before_it() {
    let e = entry(
        "2026-12-20 09:00:00,000 ERROR EXCEPTION INFO:\nID: a\nTYPE: T\nMESSAGE: says PATH: /fake/\nAUTH: x\nMETHOD: GET\nPATH: /real/\nAUTH: \n{}\nBODY: \n{}\nTRACEBACK: t",
    );
    assert_eq!(e.path(), Some("/real/"));
    assert_eq!(e.text[1].as_deref(), Some("says PATH: /fake/\nAUTH: x"));
}

proptest! {
    #[test]
    fn reading_any_text_never_panics(text in "(\\PC|\n){0,300}") {
        let log = read(&text);
        let _ = log.grouped();
        prop_assert!(log.entries.is_empty() || log.last_incident().is_some());
    }

    #[test]
    fn every_header_line_starts_one_entry(n in 0usize..6, junk in "[a-z \n]{0,40}") {
        let one = logged("2026-12-20 09:00:00,000", "aa", "/a/", "{}", &junk);
        let log = one.repeat(n);
        prop_assert_eq!(read(&log).entries.len(), n);
    }
}

#[test]
fn an_entry_ends_at_the_next_log_record() {
    let log = [
        logged("2026-12-20 09:00:00,000", "aa", "/a/", "{}", "{}"),
        "2026-12-20 09:00:00,001 ERROR Internal Server Error: /a/\n  detail line\n".to_owned(),
        "2026-12-20 09:00:01,000 INFO \"POST /a/ HTTP/1.1\" 500 12\n".to_owned(),
    ]
    .concat();
    let parsed = read(&log);
    assert_eq!(parsed.entries.len(), 1);
    assert_eq!(
        parsed.entries[0].traceback.as_deref(),
        Some("Traceback (most recent call last):\n  File \"a.py\"\nKeyError: 'x'\n")
    );
}

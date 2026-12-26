//! The error log viewer over a temporary log folder: the grouped list with
//! secrets masked, patches, the graph, and the file routes (allow-listed,
//! masked, cleared by Admins only with an audit row).

use std::path::{Path, PathBuf};

use axum::http::{StatusCode, header};
use serde_json::json;

use super::Staff;

const BASE: &str = "/api/v1/dashboard/error-log";

/// A fresh log folder, removed on drop.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("mulearn-rs-logs-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One entry as Django's middleware logs it.
fn entry(at: &str, id: &str, path: &str, auth: &str, body: &str) -> String {
    format!(
        "{at} ERROR EXCEPTION INFO:\nID: {id}\nTYPE: ValueError\nMESSAGE: bad\nMETHOD: POST\nPATH: {path}\n\
         AUTH: \n{auth}\nBODY: \n{body}\nTRACEBACK: Traceback\nValueError: bad\n"
    )
}

fn id(c: char) -> String {
    c.to_string().repeat(64)
}

#[tokio::test]
async fn the_list_groups_masked_entries_and_a_patch_hides_older_ones() {
    let logs = Folder::new();
    let Some(s) = Staff::with_logs(logs.path()).await else { return };
    let auth = "{\n    \"id\": \"u1\",\n    \"muid\": \"a@mulearn\",\n    \"refresh_token\": \"r\"\n}";
    logs.write(
        "error.log",
        [
            entry("2026-12-20 09:00:00,000", &id('a'), "/api/v1/x/", auth, "{\n    \"password\": \"hunter2\"\n}"),
            entry("2026-12-20 10:00:00,123", &id('b'), "/api/v1/y/", "No Auth data", "email=e&otp=1234"),
        ]
        .concat(),
    );
    let tb = "Traceback\nValueError: bad\n";
    let a = json!({"id": id('a'), "timestamp": ["2026-12-20T09:00:00"], "type": ["ValueError"], "message": ["bad"],
                   "method": ["POST"], "path": ["/api/v1/x/"],
                   "auth": [{"id": "u1", "muid": "a@mulearn", "refresh_token": "********"}],
                   "body": [{"password": "********"}], "traceback": [tb]});
    let b = json!({"id": id('b'), "timestamp": ["2026-12-20T10:00:00.123000"], "type": ["ValueError"], "message": ["bad"],
                   "method": ["POST"], "path": ["/api/v1/y/"], "auth": ["No Auth data"], "body": ["email=e&otp=********"],
                   "traceback": [tb]});
    assert_eq!(s.get(&format!("{BASE}/")).await.ok(), &json!([b, a]));
    assert_eq!(s.get(&format!("{BASE}/tab/")).await.ok(), &json!([b, a]));

    // The dashboard sends it without the slash (W5-ERR-8); upper case is the same id.
    let res = s.send("PATCH", &format!("{BASE}/patch/{}", id('A')), &json!({})).await;
    assert_eq!(res.ok(), &json!("Updated patch list"));
    assert!(logs.read("error.log").contains(&format!(" ERROR PATCHED : {}\n", id('a'))));
    assert!(logs.read("root.log").ends_with(&format!(" ERROR PATCHED : {}\n", id('a'))));
    assert_eq!(s.get(&format!("{BASE}/")).await.ok(), &json!([b]));
    s.send("PATCH", &format!("{BASE}/patch/{}/", id('b')), &json!({})).await.ok();
    assert_eq!(s.get(&format!("{BASE}/")).await.ok(), &json!([]));
    // W5-ERR-2.
    for bad in ["abc", &format!("{}g", "a".repeat(63)), &"a".repeat(65)] {
        s.send("PATCH", &format!("{BASE}/patch/{bad}/"), &json!({})).await.assert_bad("Invalid error id");
    }
    // W5-ERR-5.
    assert_eq!(s.send("PATCH", &format!("{BASE}/"), &json!({})).await.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(s.get(&format!("{BASE}/patch/{}/", id('a'))).await.status, StatusCode::METHOD_NOT_ALLOWED);
    s.finish().await;
}

#[tokio::test]
async fn the_graph_counts_paths_the_last_incident_and_named_accounts() {
    let logs = Folder::new();
    let Some(s) = Staff::counting_with_logs(logs.path()).await else { return };
    s.get(&format!("{BASE}/graph/")).await.assert_bad("Could not read the log file.");
    s.get(&format!("{BASE}/")).await.assert_bad("Could not read the log file.");
    logs.write("error.log", "");
    let empty = s.get(&format!("{BASE}/graph/")).await.ok().clone();
    assert_eq!(
        empty,
        json!({"heatmap": {}, "incident_info": {"last_incident": null, "time_since_then": null}, "affected_users": 0.0})
    );

    let auth = |muid: &str| format!("{{\n    \"muid\": \"{muid}\",\n    \"x\": 1\n}}");
    logs.write(
        "error.log",
        [
            entry("2026-12-20 09:00:00,000", &id('a'), "/api/v1/x/", &auth("a@mulearn"), "{}"),
            entry("2026-12-20 09:30:00,000", &id('b'), "/api/v1/y/", &auth("b@mulearn"), "{}"),
            entry("2026-12-20 10:00:00,500", &id('a'), "/api/v1/x/", &auth("a@mulearn"), "{}"),
        ]
        .concat(),
    );
    let graph = s.get(&format!("{BASE}/graph/")).await.ok().clone();
    assert_eq!(graph["heatmap"], json!({"/api/v1/x/": 2, "/api/v1/y/": 1}));
    assert_eq!(graph["incident_info"]["last_incident"], "2026-12-20T10:00:00.500000Z");
    let since = graph["incident_info"]["time_since_then"].as_f64().unwrap();
    let now = chrono::Utc::now().naive_utc();
    let expected = (now
        - chrono::NaiveDate::from_ymd_opt(2026, 12, 20).unwrap().and_hms_milli_opt(10, 0, 0, 500).unwrap())
    .num_milliseconds() as f64
        / 1000.0;
    assert!((since - expected).abs() < 5.0 && (since.fract() - 0.5).abs() < 1e-9, "{since} vs {expected}");
    let active: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM `user` u WHERE u.suspended_at IS NULL AND u.suspended_by IS NULL")
            .fetch_one(s.pool())
            .await
            .unwrap();
    let share = graph["affected_users"].as_f64().unwrap();
    let want = 2.0 / active as f64 * 100.0;
    assert!((share - want).abs() < 1e-9, "{share} vs {want}");
    s.finish().await;
}

#[tokio::test]
async fn files_are_allow_listed_masked_and_shown_up_to_a_size() {
    let logs = Folder::new();
    let Some(mut s) = Staff::with_logs(logs.path()).await else { return };
    let text =
        "INFO GET /x?token=abc&page=2\n{\n    \"secret\": {\n        \"a\": \"b\"\n    },\n    \"ok\": \"yes\"\n}\r\n";
    let masked = "INFO GET /x?token=********&page=2\n{\n    \"secret\": {\n        \"a\": \"********\"\n    },\n    \"ok\": \"yes\"\n}";
    logs.write("request.log", text);
    logs.write("sql.log", "secret sql");

    let res = s.get(&format!("{BASE}/request/")).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers[header::CONTENT_TYPE], "application/octet-stream");
    assert_eq!(res.headers[header::CONTENT_DISPOSITION], "attachment; filename=\"request\"");
    assert_eq!(std::str::from_utf8(&res.bytes).unwrap(), format!("{masked}\r\n"));
    assert_eq!(s.get(&format!("{BASE}/view/request/")).await.ok(), &json!(format!("{masked}\n")));
    // W5-ERR-4: only error, request and root.
    for name in ["sql", "Request", "request.log", "..%2Frequest"] {
        let shown = name.replace("%2F", "/");
        s.get(&format!("{BASE}/{name}/")).await.assert_bad(&format!("{shown} Not Found"));
        s.get(&format!("{BASE}/view/{name}/")).await.assert_bad(&format!("{shown} Not Found"));
    }
    s.get(&format!("{BASE}/root/")).await.assert_bad("root Not Found");
    logs.write("root.log", [b'o', b'k', 0xff]);
    s.get(&format!("{BASE}/view/root/")).await.assert_bad("Error reading log file");
    assert_eq!(&s.get(&format!("{BASE}/root/")).await.bytes[..], "ok\u{fffd}".as_bytes());
    logs.write("root.log", "x".repeat(4 * 1024 * 1024 + 1));
    s.get(&format!("{BASE}/view/root/")).await.assert_bad("root is too large to view; download it instead.");
    assert_eq!(s.get(&format!("{BASE}/root/")).await.bytes.len(), 4 * 1024 * 1024 + 1, "downloads are not capped");

    let fellow = s.user("elf", "Fellow", Some("Fellow")).await;
    let plain = s.user("elp", "Plain", None).await;
    let (ft, pt) = (crate::common::token(&fellow), crate::common::token(&plain));
    s.t.get(&format!("{BASE}/view/request/"), Some(&ft)).await.ok();
    assert_eq!(s.t.get(&format!("{BASE}/view/request/"), Some(&pt)).await.status, StatusCode::FORBIDDEN);
    assert_eq!(s.t.get(&format!("{BASE}/graph/"), Some(&pt)).await.status, StatusCode::FORBIDDEN);
    s.finish().await;
}

#[tokio::test]
async fn only_admins_clear_a_log_and_each_clear_is_recorded() {
    let logs = Folder::new();
    let Some(mut s) = Staff::with_logs(logs.path()).await else { return };
    logs.write("request.log", "0123456789");
    let fellow = s.user("elc", "Fellow", Some("Fellow")).await;
    let res =
        s.t.json("POST", &format!("{BASE}/clear/request/"), Some(&crate::common::token(&fellow)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "W5-ERR-3");
    assert_eq!(logs.read("request.log"), "0123456789");

    let res = s.send("POST", &format!("{BASE}/clear/request/"), &json!({})).await;
    assert_eq!(res.general(), Some("request log cleared successfully"));
    res.ok();
    assert_eq!(logs.read("request.log"), "");
    s.send("POST", &format!("{BASE}/clear/sql/"), &json!({})).await.assert_bad("sql Not Found");
    s.send("POST", &format!("{BASE}/clear/error/"), &json!({})).await.assert_bad("error Not Found");
    let audits: Vec<_> = s
        .audits("ERROR_LOG_CLEAR", "request.log")
        .await
        .into_iter()
        .filter(|(actor, ..)| *actor == s.admin.id)
        .collect();
    assert_eq!(audits, [(s.admin.id.clone(), None, json!({"size": 10}), json!({"size": 0}))]);
    s.finish().await;
}

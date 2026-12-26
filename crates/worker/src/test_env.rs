//! The local services the worker's tests use, shared by the unit tests and
//! the binary test (`tests/binary.rs` includes this file).
//!
//! Redis is the bench one, database 14 only (the capabilities tests use 7),
//! or the database a lane names at build time in
//! `MULEARN_RS_WORKER_TEST_REDIS`, so two lanes never share one; MySQL is
//! `mu_test` (or `MULEARN_RS_TEST_DB`). Every outside service the settings
//! name is replaced by a dead local address or turned off (the media
//! worker), so no test can reach a real one.

use std::collections::HashMap;

/// The broker of every worker test.
pub const REDIS: &str = match option_env!("MULEARN_RS_WORKER_TEST_REDIS") {
    Some(url) => url,
    None => "redis://127.0.0.1:6390/14",
};

/// What tests set over the env file.
pub fn overrides() -> Vec<(&'static str, String)> {
    let db = std::env::var("MULEARN_RS_TEST_DB").unwrap_or_else(|_| "mu_test".into());
    let dead = "http://127.0.0.1:9";
    [
        ("DATABASE_NAME", db.as_str()),
        ("SECRET_KEY", "worker-test-secret"),
        ("REDIS_HOST", "127.0.0.1"),
        ("REDIS_PORT", "6390"),
        ("MULEARN_RS_CELERY_BROKER", REDIS),
        ("MULEARN_RS_DJANGO_CACHE_REDIS", REDIS),
        ("MULEARN_RS_DB_MAX_CONNECTIONS", "4"),
        ("DISCORD_WEBHOOK_LINK", ""),
        ("DISCORD_CLIENT_ID", ""),
        ("DISCORD_CLIENT_SECRET", ""),
        ("MULEARN_RS_DISCORD_API", dead),
        ("FIREBASE_CREDENTIALS", "/nonexistent/mulearn-rs-test-firebase.json"),
        ("MULEARN_RS_FCM_BASE_URL", dead),
        ("RAZORPAY_ID", ""),
        ("RAZORPAY_SECRET", ""),
        ("MULEARN_RS_RAZORPAY_BASE_URL", dead),
        ("PROTECTED_API_KEY", ""),
        ("BACKEND_API_KEY", ""),
        ("AUTH_DOMAIN", dead),
        ("MEDIA_GRANT_PRIVATE_KEY", ""),
        ("MEDIA_GRANT_KEY_ID", ""),
        ("MEDIA_WORKER_URL", ""),
        ("MEDIA_PUBLIC_BASE_URL", ""),
        ("MEDIA_SERVICE_SECRET", ""),
        // Mail and Discord go to fakes a test starts, never to the file's.
        ("EMAIL_HOST", ""),
        ("EMAIL_HOST_USER", ""),
        ("EMAIL_HOST_PASSWORD", ""),
        ("EMAIL_USE_TLS", "False"),
        ("EMAIL_USE_SSL", "False"),
        ("FROM_MAIL", ""),
        ("DISCORD_GUILD_ID", ""),
        ("DISCORD_BOT_TOKEN", ""),
        ("FR_DOMAIN_NAME", "https://app.mulearn.test"),
        ("MULEARN_RS_WORKER_TASKS", ""),
    ]
    .into_iter()
    .map(|(k, v)| (k, v.to_owned()))
    .collect()
}

/// The env file named by `MULEARN_RS_TEST_ENV_FILE` with [`overrides`]
/// applied; `None` (the test is skipped) when it is not set. Panics unless
/// the database is the local `mu_test*`.
pub fn vars() -> Option<HashMap<String, String>> {
    let Ok(path) = std::env::var("MULEARN_RS_TEST_ENV_FILE") else {
        eprintln!("skipped: set MULEARN_RS_TEST_ENV_FILE (and build mu_test with scripts/local_db.sh)");
        return None;
    };
    let file = dotenvy::from_path_iter(&path).unwrap_or_else(|e| panic!("reading {path}: {e}"));
    let mut vars: HashMap<String, String> = file.filter_map(Result::ok).collect();
    vars.extend(overrides().into_iter().map(|(k, v)| (k.to_owned(), v)));
    let host = vars.get("DATABASE_HOST").map_or("127.0.0.1", String::as_str);
    assert!(matches!(host, "127.0.0.1" | "localhost"), "worker tests only run against the local MySQL, not {host}");
    let db = &vars["DATABASE_NAME"];
    assert!(db.starts_with("mu_test"), "worker tests only run on mu_test*, not {db}");
    Some(vars)
}

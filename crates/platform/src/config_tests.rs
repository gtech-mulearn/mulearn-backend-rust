//! Unit tests of [`super`]: defaults, overrides, refused values and redacted secrets.

use super::*;

#[test]
fn secret_is_redacted_in_debug() {
    let s = Secret::new("hunter2");
    assert_eq!(format!("{s:?}"), "<redacted>");
    assert_eq!(s.expose(), "hunter2");
}

fn settings(pairs: &[(&str, &str)]) -> Result<Settings> {
    let base = [("SECRET_KEY", "k"), ("DATABASE_USER", "u"), ("DATABASE_NAME", "d")];
    let map: std::collections::HashMap<&str, &str> = base.into_iter().chain(pairs.iter().copied()).collect();
    Settings::from_lookup(|k| map.get(k).map(|v| (*v).to_owned()))
}

#[test]
fn defaults_and_redis_follow_django_names() {
    let s = settings(&[]).unwrap();
    assert_eq!(s.bind, SocketAddr::from(([127, 0, 0, 1], 8200)));
    assert_eq!((s.db_max_connections, s.db_statement_timeout_ms), (32, 10_000));
    assert_eq!(s.request_timeout, Duration::from_secs(30));
    assert_eq!(s.trusted_proxies, 1);
    assert_eq!(settings(&[("MULEARN_RS_TRUSTED_PROXIES", "2")]).unwrap().trusted_proxies, 2);
    assert_eq!(s.throttle_factor, 1);
    assert_eq!(settings(&[("MULEARN_RS_THROTTLE_FACTOR", "1000")]).unwrap().throttle_factor, 1000);
    assert_eq!(settings(&[("MULEARN_RS_THROTTLE_FACTOR", "0")]).unwrap().throttle_factor, 1, "never below 1");
    assert!(s.discord_webhook.is_none() && s.django_cache_redis.is_none() && s.celery_broker_redis.is_none());
    assert!(s.system_admin_id.is_none() && settings(&[("SYSTEM_ADMIN_ID", "")]).unwrap().system_admin_id.is_none());
    assert!(s.logger_dir.is_none() && settings(&[("LOGGER_DIR_PATH", "")]).unwrap().logger_dir.is_none());
    assert_eq!(settings(&[("LOGGER_DIR_PATH", "/l")]).unwrap().logger_dir, Some(PathBuf::from("/l")));
    assert_eq!(settings(&[("SYSTEM_ADMIN_ID", "sys-1")]).unwrap().system_admin_id.as_deref(), Some("sys-1"));
    let s = settings(&[("REDIS_HOST", "r"), ("REDIS_PORT", "6379"), ("DISCORD_WEBHOOK_LINK", "")]).unwrap();
    assert_eq!(s.django_cache_redis.as_deref(), Some("redis://r:6379/1"));
    assert_eq!(s.celery_broker_redis.as_deref(), Some("redis://r:6379/2"));
    assert!(s.discord_webhook.is_none());
    let s = settings(&[("REDIS_HOST", "r"), ("REDIS_PORT", "1"), ("MULEARN_RS_DJANGO_CACHE_REDIS", "redis://x/1")])
        .unwrap();
    assert_eq!(s.django_cache_redis.as_deref(), Some("redis://x/1"));
}

#[test]
fn the_credential_issuer_is_optional() {
    assert_eq!(settings(&[]).unwrap().qseverse_base_url, None);
    assert_eq!(settings(&[("QSEVERSE_BASE_URL", "")]).unwrap().qseverse_base_url, None);
    let issuer = settings(&[("QSEVERSE_BASE_URL", "https://vc.example")]).unwrap().qseverse_base_url;
    assert_eq!(issuer.as_deref(), Some("https://vc.example"));
    assert!(settings(&[("QSEVERSE_API_KEY", "")]).unwrap().qseverse_api_key.is_none());
    let key = settings(&[("QSEVERSE_API_KEY", "qs-1")]).unwrap().qseverse_api_key;
    assert_eq!(key.as_ref().map(Secret::expose), Some("qs-1"));
}

#[test]
fn the_discord_app_needs_both_halves() {
    let s = settings(&[]).unwrap();
    assert!(s.discord_app.is_none());
    assert_eq!(s.discord_api, "https://discord.com/api");
    assert!(settings(&[("DISCORD_CLIENT_ID", "1")]).unwrap().discord_app.is_none());
    assert!(settings(&[("DISCORD_CLIENT_ID", "1"), ("DISCORD_CLIENT_SECRET", "")]).unwrap().discord_app.is_none());
    let s = settings(&[
        ("DISCORD_CLIENT_ID", "1"),
        ("DISCORD_CLIENT_SECRET", "s3"),
        ("MULEARN_RS_DISCORD_API", "http://f"),
    ])
    .unwrap();
    let app = s.discord_app.unwrap();
    assert_eq!((app.client_id.as_str(), app.client_secret.expose()), ("1", "s3"));
    assert!(!format!("{app:?}").contains("s3"), "the secret is redacted");
    assert_eq!(s.discord_api, "http://f");
}

#[test]
fn the_protected_key_is_optional_and_redacted() {
    assert!(settings(&[]).unwrap().protected_api_key.is_none());
    assert!(settings(&[("PROTECTED_API_KEY", "")]).unwrap().protected_api_key.is_none());
    let s = settings(&[("PROTECTED_API_KEY", "pk-9")]).unwrap();
    assert_eq!(s.protected_api_key.as_ref().map(Secret::expose), Some("pk-9"));
    assert!(!format!("{s:?}").contains("pk-9"), "the key is redacted");
}

#[test]
fn the_partner_key_is_its_own_optional_secret() {
    assert!(settings(&[]).unwrap().org_partner_api_key.is_none());
    assert!(settings(&[("ORG_PARTNER_API_KEY", "")]).unwrap().org_partner_api_key.is_none());
    let authserver = settings(&[("PROTECTED_API_KEY", "pk-9")]).unwrap();
    assert!(authserver.org_partner_api_key.is_none(), "never the authserver's key");
    let s = settings(&[("ORG_PARTNER_API_KEY", "op-7"), ("PROTECTED_API_KEY", "pk-9")]).unwrap();
    let key = s.org_partner_api_key.as_ref().unwrap();
    assert!(key.matches("op-7") && !key.matches("pk-9") && !key.matches("op-"));
    assert!(!format!("{s:?}").contains("op-7"), "the key is redacted");
}

#[test]
fn the_backend_key_is_its_own_optional_secret() {
    assert!(settings(&[("BACKEND_API_KEY", "")]).unwrap().backend_api_key.is_none());
    assert!(settings(&[("PROTECTED_API_KEY", "pk-9")]).unwrap().backend_api_key.is_none());
    let s = settings(&[("BACKEND_API_KEY", "bk-3")]).unwrap();
    assert!(s.backend_api_key.as_ref().is_some_and(|k| k.matches("bk-3")));
    assert!(!format!("{s:?}").contains("bk-3"), "the key is redacted");
}

#[test]
fn push_is_configured_like_django() {
    assert!(!settings(&[]).unwrap().push_configured);
    assert!(!settings(&[("FIREBASE_CREDENTIALS", "  ")]).unwrap().push_configured);
    assert!(settings(&[("FIREBASE_CREDENTIALS", "/x.json")]).unwrap().push_configured);
    let off = [("FIREBASE_CREDENTIALS", "/x.json"), ("PUSH_ENABLED", "Off")];
    assert!(!settings(&off).unwrap().push_configured);
    let bad = [("FIREBASE_CREDENTIALS", "/x.json"), ("PUSH_ENABLED", "maybe")];
    assert!(settings(&bad).unwrap_err().to_string().contains("PUSH_ENABLED"));
    let s = settings(&[("FIREBASE_CREDENTIALS", "/x.json")]).unwrap();
    assert_eq!(s.firebase_credentials.as_ref().map(Secret::expose), Some("/x.json"));
    assert!(!format!("{s:?}").contains("/x.json"), "the credentials are redacted");
    assert_eq!(s.fcm_base_url, "https://fcm.googleapis.com");
    assert!(settings(&[]).unwrap().firebase_credentials.is_none());
    let fake = settings(&[("MULEARN_RS_FCM_BASE_URL", "http://127.0.0.1:1/fcm")]).unwrap();
    assert_eq!(fake.fcm_base_url, "http://127.0.0.1:1/fcm");
}

#[test]
fn media_cleanup_is_a_dry_run_unless_turned_off() {
    let dry = |value: &str| settings(&[("MEDIA_CLEANUP_DRY_RUN", value)]).map(|s| s.media_cleanup_dry_run);
    assert!(settings(&[]).unwrap().media_cleanup_dry_run, "Django's default");
    assert!(dry("True").unwrap() && dry("1").unwrap());
    assert!(!dry("False").unwrap() && !dry("off").unwrap());
    assert!(dry("maybe").unwrap_err().to_string().contains("MEDIA_CLEANUP_DRY_RUN"));
}

#[test]
fn the_api_description_is_served_only_when_turned_on() {
    let on = |value: &str| settings(&[("MULEARN_RS_OPENAPI", value)]).map(|s| s.serve_openapi);
    assert!(!settings(&[]).unwrap().serve_openapi, "off by default");
    assert!(on("true").unwrap() && on("1").unwrap());
    assert!(!on("False").unwrap());
    assert!(on("perhaps").unwrap_err().to_string().contains("MULEARN_RS_OPENAPI"));
}

#[test]
fn razorpay_needs_both_keys_and_hides_the_secret() {
    assert!(settings(&[("RAZORPAY_ID", "rzp")]).unwrap().razorpay.is_none());
    let pairs = [("RAZORPAY_ID", "rzp"), ("RAZORPAY_SECRET", "rs-5"), ("MULEARN_RS_RAZORPAY_BASE_URL", "http://f")];
    let s = settings(&pairs).unwrap();
    assert!(s.razorpay.as_ref().is_some_and(|(id, key)| id == "rzp" && key.matches("rs-5")));
    assert_eq!(s.razorpay_base_url, "http://f");
    assert_eq!(settings(&[]).unwrap().razorpay_base_url, "https://api.razorpay.com");
    assert!(!format!("{s:?}").contains("rs-5"), "the secret is redacted");
}

#[test]
fn bad_values_are_refused() {
    assert!(settings(&[("SECRET_KEY", "")]).unwrap_err().to_string().contains("SECRET_KEY is empty"));
    assert!(settings(&[("DATABASE_PORT", "x")]).unwrap_err().to_string().contains("DATABASE_PORT"));
    let missing = Settings::from_lookup(|k| (k == "SECRET_KEY").then(|| "k".to_owned())).unwrap_err();
    assert!(missing.to_string().contains("DATABASE_USER"));
}

#[test]
fn worker_settings_come_from_django_names() {
    let s = settings(&[]).unwrap();
    assert!(s.worker_tasks.is_empty() && s.smtp.is_none() && s.discord_bot.is_none());
    let s = settings(&[
        ("MULEARN_RS_WORKER_TASKS", "mu_celery.task.send_email, mu_celery.task.onboard_user"),
        ("EMAIL_HOST", "smtp.example"),
        ("FROM_MAIL", "noreply@example.org"),
        ("DISCORD_GUILD_ID", "1"),
        ("DISCORD_BOT_TOKEN", "t"),
    ])
    .unwrap();
    assert_eq!(s.worker_tasks, ["mu_celery.task.send_email", "mu_celery.task.onboard_user"]);
    assert_eq!(s.smtp.map(|m| m.from).as_deref(), Some("noreply@example.org"));
    assert_eq!(s.discord_bot.map(|b| b.guild_id).as_deref(), Some("1"));
    assert!(settings(&[("EMAIL_USE_TLS", "yes"), ("EMAIL_USE_SSL", "on")]).is_err());
}

#[test]
fn the_access_source_is_read_and_checked() {
    use crate::permission::{AccessSource, Permission};
    assert_eq!(settings(&[]).unwrap().access.source, AccessSource::Code);
    let s = settings(&[("MULEARN_RS_ACCESS_SOURCE", "grants"), ("MULEARN_RS_ACCESS_GRANT_AREAS", "voucher")]).unwrap();
    assert!(s.access.grants_decide(Permission::VoucherEdit) && !s.access.grants_decide(Permission::EventCreate));
    assert_eq!(settings(&[("MULEARN_RS_ACCESS_SOURCE", "shadow")]).unwrap().access.source, AccessSource::Shadow);
    let refused = settings(&[("MULEARN_RS_ACCESS_SOURCE", "rows")]).unwrap_err().to_string();
    assert!(refused.contains("MULEARN_RS_ACCESS_SOURCE"), "{refused}");
    assert!(settings(&[("MULEARN_RS_ACCESS_GRANT_AREAS", "voucher")]).is_err(), "areas need the grants source");
}

/// `.env.example`: the variables it sets, and those it shows commented out.
fn example() -> [std::collections::BTreeMap<String, String>; 2] {
    let text = include_str!("../../../.env.example");
    let is_setting = |l: &str| {
        l.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'))
    };
    let parse = |lines: Vec<&str>| {
        dotenvy::from_read_iter(lines.join("\n").as_bytes()).collect::<Result<_, _>>().expect(".env.example parses")
    };
    [
        parse(text.lines().filter(|l| is_setting(l)).collect()),
        parse(text.lines().filter_map(|l| l.strip_prefix("# ")).filter(|l| is_setting(l)).collect()),
    ]
}

#[test]
fn env_example_lists_every_setting_and_only_those() {
    let asked = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let get = |k: &str| {
        asked.borrow_mut().insert(k.to_owned());
        // Values that make the reader look at the settings that depend on them.
        let set = ["SECRET_KEY", "DATABASE_USER", "DATABASE_NAME", "EMAIL_HOST", "FROM_MAIL", "EMAIL_HOST_USER"];
        (set.contains(&k) || k == "DISCORD_GUILD_ID").then(|| "x".to_owned())
    };
    Settings::from_lookup(get).unwrap();
    worker::WorkerSettings::from_lookup(get).unwrap();
    let [set, shown] = example();
    let listed: std::collections::BTreeSet<String> = set.into_keys().chain(shown.into_keys()).collect();
    assert_eq!(listed, asked.into_inner());
}

#[test]
fn env_example_shows_the_real_defaults_and_no_secret() {
    let [mut set, shown] = example();
    let read = |vars: &std::collections::BTreeMap<String, String>| Settings::from_lookup(|k| vars.get(k).cloned());
    assert!(read(&set).unwrap_err().to_string().contains("SECRET_KEY is empty"), "a plain copy must not start");
    set.insert("SECRET_KEY".into(), "k".into());
    let plain = read(&set).unwrap();
    assert!(
        plain.discord_webhook.is_none() && plain.smtp.is_none() && plain.razorpay.is_none() && plain.media.is_none()
    );
    let worker = |vars: &std::collections::BTreeMap<String, String>| {
        format!("{:?}", worker::WorkerSettings::from_lookup(|k| vars.get(k).cloned()).unwrap())
    };
    let mut all = set.clone();
    all.extend(shown.clone());
    // Mail and push on, so their ports and switches are read and compared too.
    for vars in [&mut set, &mut all] {
        vars.extend(["EMAIL_HOST", "FROM_MAIL", "FIREBASE_CREDENTIALS"].map(|k| (k.to_owned(), "x".to_owned())));
    }
    let (with_defaults, with_shown) = (read(&set).unwrap(), read(&all).unwrap());
    assert!(with_defaults.smtp.is_some() && with_defaults.push_configured);
    assert_eq!(format!("{with_shown:?}"), format!("{with_defaults:?}"), "a commented value is not the default");
    assert_eq!(worker(&all), worker(&set));
    for (name, value) in example().iter().flatten() {
        let secret = ["PASSWORD", "SECRET", "TOKEN", "API_KEY", "PRIVATE_KEY", "CREDENTIALS"];
        assert!(value.is_empty() || !secret.iter().any(|s| name.contains(s)), "{name} has a value");
    }
}

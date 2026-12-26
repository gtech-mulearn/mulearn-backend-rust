use chrono::TimeZone;
use serde_json::json;

use super::*;

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
}

fn global() -> Value {
    notify::push::config::defaults::GLOBAL.clone()
}

fn facts() -> Facts {
    Facts { active_devices: 1, ..Facts::defaults(&global()) }
}

const OPEN: Checks<'static> = Checks { category: None, respect_quiet_hours: true, defer_in_quiet_hours: false };

#[test]
fn quiet_hours_wrap_midnight_and_equal_means_never() {
    assert!(in_quiet_hours(22, 22, 8) && in_quiet_hours(3, 22, 8) && !in_quiet_hours(8, 22, 8));
    assert!(in_quiet_hours(13, 13, 15) && !in_quiet_hours(15, 13, 15) && !in_quiet_hours(12, 13, 15));
    assert!(!in_quiet_hours(5, 5, 5));
}

#[test]
fn the_quiet_end_is_the_next_local_end_hour() {
    let kolkata = zone(Some("Asia/Kolkata"));
    // 23:30 IST on the 1st: quiet until 08:00 IST on the 2nd = 02:30 UTC.
    assert_eq!(quiet_ends_at(utc(2026, 1, 1, 18, 0), kolkata, 22, 8), utc(2026, 1, 2, 2, 30));
    // 03:00 IST: the same morning.
    assert_eq!(quiet_ends_at(utc(2026, 1, 1, 21, 30), kolkata, 22, 8), utc(2026, 1, 2, 2, 30));
    let noon = utc(2026, 1, 1, 6, 30);
    assert_eq!(quiet_ends_at(noon, kolkata, 22, 8), noon, "not quiet: now");
    assert_eq!(zone(Some("Mars/Base")), kolkata);
    assert_eq!(zone(None), kolkata);
    // A DST gap: New York skips 02:00-03:00 on 2026-03-08; quiet 23-2 ends at 03:00 EDT.
    let ny = zone(Some("America/New_York"));
    assert_eq!(quiet_ends_at(utc(2026, 3, 8, 5, 30), ny, 23, 2), utc(2026, 3, 8, 7, 0));
}

#[test]
fn a_deferral_is_rounded_up_to_the_hour() {
    assert_eq!(defer_hour(utc(2026, 1, 2, 2, 30)), utc(2026, 1, 2, 3, 0));
    assert_eq!(defer_hour(utc(2026, 1, 2, 2, 0)), utc(2026, 1, 2, 2, 0));
    assert_eq!(defer_hour(utc(2026, 1, 2, 23, 1)), utc(2026, 1, 3, 0, 0));
}

#[test]
fn nudge_hours_and_fatigue_match_python() {
    // zlib.crc32(b"user-1") == 0x7E264614 == 2116437524; % 10 == 4.
    assert_eq!(platform::png::crc32(b"user-1"), 2_116_437_524);
    assert_eq!(nudge_hour("user-1", 10, 20), 14);
    assert_eq!(nudge_hour("user-1", 10, 10), 10, "an empty window is one hour");
    assert_eq!((fatigue_multiplier(0, 14), fatigue_multiplier(3, 14), fatigue_multiplier(4, 14)), (1, 8, 14));
    assert_eq!(fatigue_multiplier(200, 0), 1);
}

#[test]
fn decide_checks_in_django_s_order() {
    let noon = utc(2026, 1, 1, 6, 30);
    let night = utc(2026, 1, 1, 18, 0);
    let g = global();
    assert_eq!(decide(&facts(), Source::Activity, &g, noon, OPEN), Decision::Send);
    let mut off = g.clone();
    off["kill_switch"] = json!(true);
    assert_eq!(decide(&facts(), Source::Activity, &off, noon, OPEN), Decision::Skip("skipped_disabled"));
    let no_push = Facts { push_enabled: false, ..facts() };
    assert_eq!(decide(&no_push, Source::Campaign, &g, noon, OPEN), Decision::Skip("skipped_pref"));
    let no_nudge = Facts { engagement_enabled: false, ..facts() };
    assert_eq!(decide(&no_nudge, Source::Engagement, &g, noon, OPEN), Decision::Skip("skipped_pref"));
    assert_eq!(decide(&no_nudge, Source::Activity, &g, noon, OPEN), Decision::Send);
    let muted = Facts { muted: vec!["events".into()], ..facts() };
    let events = Checks { category: Some("events"), ..OPEN };
    assert_eq!(decide(&muted, Source::Activity, &g, noon, events), Decision::Skip("skipped_pref"));
    assert_eq!(decide(&muted, Source::Activity, &g, noon, OPEN), Decision::Send);
    let none = Facts { active_devices: 0, ..facts() };
    assert_eq!(decide(&none, Source::Activity, &g, night, OPEN), Decision::Skip("no_device"));
    assert_eq!(decide(&facts(), Source::Campaign, &g, night, OPEN), Decision::Skip("skipped_quiet"));
    let deferring = Checks { defer_in_quiet_hours: true, ..OPEN };
    assert_eq!(decide(&facts(), Source::Activity, &g, night, deferring), Decision::Deferred(utc(2026, 1, 2, 2, 30)));
    let ignoring = Checks { respect_quiet_hours: false, ..OPEN };
    assert_eq!(decide(&facts(), Source::Campaign, &g, night, ignoring), Decision::Send);
    let capped = Facts { sent_today: 6, ..facts() };
    assert_eq!(decide(&capped, Source::Activity, &g, noon, OPEN), Decision::Skip("skipped_cap"));
    let nudged = Facts { engagement_sent_today: 1, ..facts() };
    assert_eq!(decide(&nudged, Source::Engagement, &g, noon, OPEN), Decision::Skip("skipped_cap"));
    assert_eq!(decide(&nudged, Source::Activity, &g, noon, OPEN), Decision::Send);
    assert_eq!(
        (Source::Activity.as_str(), Source::Engagement.as_str(), Source::Campaign.as_str()),
        ("activity", "engagement", "campaign")
    );
}

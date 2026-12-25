//! Meetings: scheduling by a lead (durations at the bound, the members'
//! notification), partial edits, deletes on both paths, one meeting, and
//! the three feeds with the link shown to members only.

use serde_json::{Value, json};

use super::circle::refused;
use super::{World, empty};

const REQ: &str = "This field is required.";

/// A start `days` from now, as a client sends it.
fn at(days: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::days(days)).format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// A valid online meeting, `extra` laid over it.
fn online(extra: &Value) -> Value {
    let mut body = json!({
        "title": "RS meet", "description": "Agenda", "mode": "online", "platform": "Zoom",
        "meet_link": "https://meet.test/a", "meet_time": at(2), "duration": 2, "is_report_needed": false,
    });
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    body
}

/// Renames meeting `m`, so a search finds it alone.
async fn title(w: &World, m: &str, title: &str) {
    sqlx::query("UPDATE circle_meeting_log SET title = ? WHERE id = ?")
        .bind(title)
        .bind(m)
        .execute(w.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn leads_schedule_meetings_with_durations_inside_the_bound() {
    let Some(w) = World::start(3).await else { return };
    let lc = w.circle(0, "RS sched").await;
    w.member(&lc, 1, true).await;
    w.member(&lc, 2, false).await;
    let path = format!("meeting/create/{lc}/");
    refused(&w.call("POST", &path, None, &online(&json!({}))).await);
    let r = w.call("POST", &path, Some(2), &online(&json!({}))).await;
    r.assert_bad("Only the circle lead or creator can create meetings");
    w.call("POST", "meeting/create/nope/", Some(0), &online(&json!({}))).await.assert_bad("Learning Circle not found");

    let refusals = [
        (
            json!({}),
            json!({"title": [REQ], "description": [REQ], "mode": [REQ], "meet_time": [REQ], "duration": [REQ]}),
        ),
        (online(&json!({"duration": 0})), json!({"duration": ["Ensure this value is greater than or equal to 1."]})),
        (online(&json!({"duration": 25})), json!({"duration": ["Ensure this value is less than or equal to 24."]})),
        (online(&json!({"meet_time": at(-1)})), json!({"meet_time": ["Meeting time must be in the future."]})),
        (online(&json!({"meet_link": "ftp://x"})), json!({"meet_link": ["Enter a valid URL."]})),
        (
            online(&json!({"platform": null})),
            json!({"non_field_errors": [
                "platform is required for online meetings. Choices: Zoom, Google Meet, Microsoft Teams, Discord, Other"
            ]}),
        ),
        (
            online(&json!({"is_recurring": true, "recurrence_type": "weekly", "recurrence": 8})),
            json!({"non_field_errors": ["recurrence must be between 1-7 for weekly meetings (day of week)."]}),
        ),
    ];
    for (body, errors) in refusals {
        let r = w.call("POST", &path, Some(0), &body).await;
        r.assert_bad("Circle Meeting creation failed");
        assert_eq!(r.response(), &errors, "{body}");
    }
    for hours in [24, 1] {
        let r =
            w.call("POST", &path, Some(1), &online(&json!({"duration": hours, "title": format!("RS {hours}h")}))).await;
        assert_eq!(r.general(), Some("Circle Meeting created successfully"));
        assert_eq!(r.ok(), &json!({}));
    }
    let rows: Vec<(String, String, f32, i32, String, String)> = sqlx::query_as(
        "SELECT id, meet_place, coord_x, duration, meet_code, created_by FROM circle_meeting_log
         WHERE circle_id = ? ORDER BY duration DESC",
    )
    .bind(&lc)
    .fetch_all(w.pool())
    .await
    .unwrap();
    assert_eq!(
        rows.iter().map(|r| (r.1.as_str(), r.2, r.3)).collect::<Vec<_>>(),
        [("Zoom", 0.0, 24), ("Zoom", 0.0, 1)]
    );
    assert!(rows.iter().all(|r| r.4.len() == 6 && r.5 == w.id(1)));
    let joined: i64 =
        w.one("SELECT COUNT(*) FROM circle_meet_attendees WHERE meet_id = ? AND is_joined = 1", &rows[0].0).await;
    assert_eq!(joined, 1, "the creator attends");
    let sched = w.notes(2).await;
    assert_eq!(sched.len(), 2, "one per meeting");
    assert_eq!((sched[0].0.as_str(), sched[0].1.as_str()), ("LC_MEETING_SCHEDULED", "New Meeting Scheduled"));
    assert!(sched[0].2.starts_with("A new meeting for RS sched has been scheduled on "), "{}", sched[0].2);
    assert_eq!(w.notes(0).await.len(), 2, "the other lead too");
    assert!(w.notes(1).await.is_empty(), "not the one who scheduled it");

    let offline = json!({"mode": "offline", "platform": null, "meet_link": null, "meet_place": "Hall 1",
                         "coord_x": 10.5, "coord_y": 76.25, "title": "RS off"});
    w.call("POST", &path, Some(0), &online(&offline)).await.ok();
    let (place, link, x, y): (String, Option<String>, f32, f32) = w
        .row("SELECT meet_place, meet_link, coord_x, coord_y FROM circle_meeting_log WHERE circle_id = ? AND title = 'RS off'", &lc)
        .await;
    assert_eq!((place.as_str(), link, x, y), ("Hall 1", None, 10.5, 76.25));
    w.finish().await;
}

#[tokio::test]
async fn edits_keep_what_is_not_sent_and_deletes_belong_to_leads() {
    let Some(w) = World::start(2).await else { return };
    let c = w.circle(0, "RS edit m").await;
    w.member(&c, 1, false).await;
    let m = w.meeting(&c, 0, 600, 2).await;
    let edit = format!("meeting/edit/{m}/");
    w.call("PUT", &edit, Some(1), &json!({"title": "x"}))
        .await
        .assert_bad("You do not have permission to edit this Circle Meeting");
    w.call("PUT", "meeting/edit/nope/", Some(0), &json!({})).await.assert_bad("Meeting not found");
    let r = w.call("PUT", &edit, Some(0), &json!({"title": "Renamed"})).await;
    assert_eq!(r.general(), Some("Circle Meeting updated successfully"));
    let kept: (String, String, String, Option<String>, i32) =
        w.row("SELECT title, mode, meet_place, meet_link, duration FROM circle_meeting_log WHERE id = ?", &m).await;
    assert_eq!(kept, ("Renamed".into(), "online".into(), "Zoom".into(), Some("https://meet.test/x".into()), 2));
    let r = w.call("PUT", &format!("meeting/delete/{m}/"), Some(0), &json!({"duration": 25})).await;
    r.assert_bad("Circle Meeting update failed");
    assert_eq!(r.response(), &json!({"duration": ["Ensure this value is less than or equal to 24."]}));
    let r = w.call("PUT", &edit, Some(0), &json!({"mode": "offline"})).await;
    r.assert_bad("Circle Meeting update failed");
    assert_eq!(
        r.response(),
        &json!({"non_field_errors": ["meet_place (venue address) is required for offline meetings."]})
    );
    w.call("PUT", &edit, Some(0), &json!({"duration": 24})).await.ok();

    for path in ["delete", "edit"] {
        let m = w.meeting(&c, 0, 600, 2).await;
        let r = w.call("DELETE", &format!("meeting/{path}/{m}/"), Some(1), &empty()).await;
        r.assert_bad("You do not have permission to delete this Circle Meeting");
        let r = w.call("DELETE", &format!("meeting/{path}/{m}/"), Some(0), &empty()).await;
        assert_eq!(r.general(), Some("Circle Meeting deleted successfully"));
        let left: i64 = w.one("SELECT COUNT(*) FROM circle_meet_attendees WHERE meet_id = ?", &m).await;
        assert_eq!(left, 0);
    }
    w.finish().await;
}

#[tokio::test]
async fn one_meeting_shows_its_link_to_members_and_its_code_to_its_creator() {
    let Some(w) = World::start(3).await else { return };
    let c = w.circle(0, "RS info").await;
    w.member(&c, 1, false).await;
    let m = w.meeting(&c, 0, -30, 2).await;
    w.attendee(&m, 1, false).await;
    w.org_link(2, &w.org, false).await;
    let path = format!("meeting/info/{m}/");
    refused(&w.call("GET", &path, None, &empty()).await);
    w.call("GET", "meeting/info/nope/", Some(2), &empty()).await.assert_bad("Meeting not found");
    let r = w.call("GET", &path, Some(2), &empty()).await;
    assert_eq!(r.general(), Some("Meeting fetched successfully"));
    let body = r.ok();
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "title",
            "description",
            "mode",
            "meet_place",
            "meet_link",
            "meet_time",
            "ig",
            "is_report_needed",
            "report_description",
            "coord_x",
            "coord_y",
            "duration",
            "is_started",
            "is_ended",
            "attendees",
            "is_member",
            "meet_code",
            "created_by_id"
        ]
    );
    assert_eq!(
        (body["meet_link"].clone(), body["meet_code"].clone(), body["is_member"].clone()),
        (json!(null), json!(null), json!(false))
    );
    assert_eq!((body["is_started"].clone(), body["is_ended"].clone()), (json!(true), json!(false)));
    assert_eq!(
        body["attendees"],
        json!([
            {"user_id": w.id(0), "full_name": "Throwaway", "is_joined": true, "is_creator": true,
             "is_report_submitted": false, "profile_pic": null, "is_same_org": true},
            {"user_id": w.id(1), "full_name": "Throwaway", "is_joined": false, "is_creator": false,
             "is_report_submitted": false, "profile_pic": null, "is_same_org": false},
        ])
    );
    let member = w.call("GET", &path, Some(1), &empty()).await;
    assert_eq!(member.ok()["meet_link"], "https://meet.test/x");
    assert_eq!((member.ok()["meet_code"].clone(), member.ok()["is_member"].clone()), (json!(null), json!(true)));
    assert_eq!(w.call("GET", &path, Some(0), &empty()).await.ok()["meet_code"], "AB12CD");
    w.finish().await;
}

/// The keys of a circle feed row, in Django's order.
const MIN_KEYS: [&str; 24] = [
    "id",
    "title",
    "description",
    "org",
    "ig_id",
    "ig_name",
    "mode",
    "is_recurring",
    "recurrence_type",
    "recurrence",
    "meet_place",
    "is_rsvp",
    "can_remove_rsvp",
    "circle_id",
    "coord_x",
    "coord_y",
    "meet_time",
    "meet_link",
    "is_started",
    "is_ended",
    "is_joined",
    "attendees_count",
    "created_by",
    "created_by_id",
];

/// The keys of a public feed row, in Django's order.
const PUBLIC_KEYS: [&str; 17] = [
    "id",
    "title",
    "description",
    "org",
    "ig_id",
    "ig_name",
    "mode",
    "is_recurring",
    "recurrence_type",
    "recurrence",
    "meet_place",
    "circle_id",
    "meet_time",
    "meet_link",
    "is_started",
    "is_ended",
    "created_by",
];

/// The keys of a JSON object, in order.
fn keys(row: &Value) -> Vec<&str> {
    row.as_object().unwrap().keys().map(String::as_str).collect()
}

#[tokio::test]
async fn the_feeds_show_the_link_to_members_only() {
    let Some(w) = World::start(3).await else { return };
    let c = w.circle(0, "RS feeds").await;
    w.member(&c, 1, false).await;
    let soon = w.meeting(&c, 0, 600, 2).await;
    let past = w.meeting(&c, 0, -600, 1).await;
    title(&w, &soon, "RS feed qx soon").await;
    title(&w, &past, "RS feed qx past").await;
    w.attendee(&soon, 1, false).await;
    w.attendee(&past, 1, true).await;
    let link = |r: &Value| r["meet_link"].clone();

    let list = format!("meeting/list/{c}/");
    for (who, sees) in [(None, false), (Some(2), false), (Some(1), true), (Some(0), true)] {
        let r = w.call("GET", &list, who, &empty()).await;
        let rows = r.ok()["data"].as_array().unwrap().clone();
        assert_eq!(rows.iter().map(|r| r["id"].as_str().unwrap()).collect::<Vec<_>>(), [soon.as_str(), past.as_str()]);
        let shown = if sees { json!("https://meet.test/x") } else { json!(null) };
        assert_eq!(link(&rows[0]), shown, "{who:?}");
    }
    let rows = w.call("GET", &list, Some(1), &empty()).await.ok()["data"].clone();
    assert_eq!(keys(&rows[0]), MIN_KEYS);
    assert_eq!(
        (rows[0]["is_rsvp"].clone(), rows[0]["can_remove_rsvp"].clone(), rows[0]["is_joined"].clone()),
        (json!(true), json!(true), json!(false))
    );
    assert_eq!(
        (rows[1]["is_joined"].clone(), rows[1]["is_ended"].clone(), rows[1]["attendees_count"].clone()),
        (json!(true), json!(true), json!(2))
    );
    w.call("GET", "meeting/list/nope/", None, &empty()).await.assert_bad("Learning Circle not found");

    let public = "meeting/list-public/?search=feed%20qx";
    for (who, sees) in [(None, false), (Some(2), false), (Some(1), true)] {
        let r = w.call("GET", public, who, &empty()).await;
        let rows = r.ok()["data"].as_array().unwrap().clone();
        assert_eq!(rows.len(), 2);
        assert_eq!(link(&rows[0]), if sees { json!("https://meet.test/x") } else { json!(null) }, "{who:?}");
        assert_eq!(keys(&rows[0]), PUBLIC_KEYS);
    }
    let r = w.call("GET", &format!("{public}&ig_id=nope"), None, &empty()).await;
    assert_eq!(r.ok()["pagination"]["count"], 0);

    refused(&w.call("GET", "meeting/list/", None, &empty()).await);
    let feed = |q: &str| {
        let (w, q) = (&w, q.to_owned());
        async move {
            let r = w.call("GET", &format!("meeting/list/?search=feed%20qx&{q}"), Some(1), &empty()).await;
            r.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
        }
    };
    assert_eq!(feed("saved=true").await, std::slice::from_ref(&soon), "RSVPs not joined");
    assert_eq!(feed("participated=1").await, std::slice::from_ref(&past), "joined");
    assert_eq!(feed("").await, [past.clone(), soon.clone()], "every meeting, oldest first");
    let category: String = w.one("SELECT category FROM interest_group WHERE id = ?", &w.ig).await;
    assert_eq!(feed(&format!("category={category}")).await.len(), 2);
    assert_eq!(feed("category=rs-none").await, Vec::<String>::new());
    assert_eq!(feed("category=all").await.len(), 2);
    let r = w.call("GET", "meeting/list/?saved=true&participated=TRUE", Some(1), &empty()).await;
    r.assert_bad("Please provide either saved or participated");
    w.finish().await;
}

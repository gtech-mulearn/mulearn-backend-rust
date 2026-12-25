//! Reports: an attendee's report (+2, back on withdrawal), the minutes
//! with the attendees' approval (+5 each, back on withdrawal) and the
//! gzip CSV export, byte for byte.

use std::io::Read;

use serde_json::json;

use super::{World, empty};

/// Marks user `i`'s attendee row of `meet` reported.
async fn reported(w: &World, meet: &str, i: usize, text: &str, link: &str) {
    sqlx::query(
        "UPDATE circle_meet_attendees SET is_report_submitted = 1, report_text = ?, report_link = ?
         WHERE meet_id = ? AND user_id = ?",
    )
    .bind(text)
    .bind(link)
    .bind(meet)
    .bind(w.id(i))
    .execute(w.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn an_attendee_reports_and_withdraws_with_the_karma() {
    let Some(w) = World::start(3).await else { return };
    let c = w.circle(0, "RS areport").await;
    w.member(&c, 1, false).await;
    w.member(&c, 2, false).await;
    let m = w.meeting(&c, 0, -30, 2).await;
    w.attendee(&m, 1, true).await;
    w.attendee(&m, 2, false).await;
    let path = format!("meeting/attendee-report/{m}/");
    w.call("GET", &path, Some(2), &empty()).await.assert_bad("You have not joined the Circle Meeting");
    w.call("GET", &path, Some(1), &empty()).await.assert_bad("You have not submitted the report");
    w.call("POST", &path, Some(2), &json!({"report": "x"})).await.assert_bad("You have not joined the Circle Meeting");
    let refusals = [
        (json!({}), "Please provide the report or report link"),
        (json!({"report": "", "report_link": null}), "Please provide the report or report link"),
        (json!({"report": "x".repeat(1001)}), "report: Ensure this field has no more than 1000 characters."),
        (
            json!({"report": "ok", "report_link": "y".repeat(201)}),
            "report_link: Ensure this field has no more than 200 characters.",
        ),
        (json!({"report": "ok", "report_link": 5}), "report_link: Not a valid string."),
    ];
    for (body, text) in refusals {
        w.call("POST", &path, Some(1), &body).await.assert_bad(text);
    }
    let r = w.call("POST", &path, Some(1), &json!({"report": "Learned", "report_link": "https://r.test"})).await;
    assert_eq!(r.general(), Some("You have successfully submitted the report"));
    assert_eq!(w.karma(1, "#lc-attendee-report").await, (1, 2));
    w.call("POST", &path, Some(1), &json!({"report": "again"}))
        .await
        .assert_bad("You have already submitted the report");
    let r = w.call("GET", &path, Some(1), &empty()).await;
    assert_eq!(r.general(), Some("Report fetched successfully"));
    assert_eq!(r.ok(), &json!({"report": "Learned", "report_link": "https://r.test"}));

    let r = w.call("DELETE", &path, Some(1), &empty()).await;
    assert_eq!(r.general(), Some("You have successfully deleted the report"));
    assert_eq!(w.karma(1, "#lc-attendee-report").await, (0, 0));
    assert_eq!(w.wallet(1).await, 0);
    w.call("DELETE", &path, Some(1), &empty()).await.assert_bad("You have not submitted the report");
    w.call("POST", &path, Some(1), &json!({"report_link": "https://r.test"})).await.ok();
    sqlx::query("UPDATE circle_meeting_log SET is_report_submitted = 1 WHERE id = ?")
        .bind(&m)
        .execute(w.pool())
        .await
        .unwrap();
    let r = w.call("DELETE", &path, Some(1), &empty()).await;
    r.assert_bad("The report has already been submitted by the Circle Meeting organizer");
    w.finish().await;
}

#[tokio::test]
async fn the_minutes_approve_attendees_and_withdrawing_them_takes_the_karma_back() {
    let Some(w) = World::start(5).await else { return };
    let c = w.circle(0, "RS minutes").await;
    w.member(&c, 1, false).await;
    w.member(&c, 2, false).await;
    w.member(&c, 3, true).await;
    let m = w.meeting(&c, 0, -30, 2).await;
    w.attendee(&m, 1, true).await;
    w.attendee(&m, 2, true).await;
    reported(&w, &m, 0, "Mine", "https://0.test").await;
    reported(&w, &m, 1, "Theirs", "https://1.test").await;
    let path = format!("meeting/report/{m}/");
    w.call("GET", &path, Some(4), &empty()).await.assert_bad("You do not have permission to view the report");
    let r = w.call("GET", &path, Some(3), &empty()).await;
    assert_eq!(r.general(), Some("Report fetched successfully"));
    let body = r.ok();
    assert_eq!((body["is_report_submitted"].clone(), body["report"].clone()), (json!(false), json!(null)));
    let ids: Vec<&str> = body["attendees"].as_array().unwrap().iter().map(|a| a["user_id"].as_str().unwrap()).collect();
    assert_eq!(ids, [w.id(0), w.id(1), w.id(2)], "every joined attendee");
    assert_eq!(
        body["attendees"][1],
        json!({"user_id": w.id(1), "full_name": "Throwaway", "muid": w.u[1].muid,
        "is_lc_approved": false, "report": "Theirs", "report_link": "https://1.test"})
    );

    let two = |a: bool, b: serde_json::Value| json!({"report": "Minutes", "attendees": {w.id(0): a, w.id(1): b}});
    w.call("POST", &path, Some(3), &two(true, json!(true)))
        .await
        .assert_bad("You do not have permission to submit the report");
    let refusals = [
        (json!({"report": "Minutes", "attendees": {w.id(1): true}}), "Need minimum of 2 attendees."),
        (json!({"report": "Minutes"}), "Need minimum of 2 attendees."),
        (
            json!({"report": "Minutes", "attendees": [w.id(0), w.id(1)]}),
            "attendees must map each attendee's user id to true or false.",
        ),
        (two(true, json!("false")), "attendees must map each attendee's user id to true or false."),
        (json!({"attendees": {w.id(0): true, w.id(1): true}}), "Please provide the report"),
        (
            json!({"report": "Minutes", "attendees": {w.id(0): true, w.id(2): true}}),
            "Attendee has not submitted the report",
        ),
        (
            json!({"report": "Minutes", "attendees": {w.id(0): true, w.id(4): true}}),
            "Attendee has not joined the Circle Meeting",
        ),
        (
            json!({"report": "y".repeat(1001), "attendees": {w.id(0): true, w.id(1): true}}),
            "report: Ensure this field has no more than 1000 characters.",
        ),
    ];
    for (body, text) in refusals {
        w.call("POST", &path, Some(0), &body).await.assert_bad(text);
    }
    let r = w.call("POST", &path, Some(0), &two(true, json!(false))).await;
    assert_eq!(r.general(), Some("The report has been submitted successfully"));
    assert_eq!(w.karma(0, "#lc-meet-report").await, (1, 5));
    assert_eq!(w.karma(1, "#lc-meet-report").await, (0, 0), "not approved");
    w.call("POST", &path, Some(0), &two(true, json!(true))).await.assert_bad("The report has already been submitted");
    let body = w.call("GET", &path, Some(0), &empty()).await.ok().clone();
    assert_eq!((body["is_report_submitted"].clone(), body["report"].clone()), (json!(true), json!("Minutes")));
    let approved: Vec<bool> =
        body["attendees"].as_array().unwrap().iter().map(|a| a["is_lc_approved"].as_bool().unwrap()).collect();
    assert_eq!(approved, [true, false, false]);

    w.call("DELETE", &path, Some(3), &empty()).await.assert_bad("You do not have permission to delete the report");
    let r = w.call("DELETE", &path, Some(0), &empty()).await;
    assert_eq!(r.general(), Some("The report has been deleted successfully"));
    assert_eq!(w.karma(0, "#lc-meet-report").await, (0, 0));
    let (submitted, text): (bool, Option<String>) =
        w.row("SELECT is_report_submitted, report_text FROM circle_meeting_log WHERE id = ?", &m).await;
    assert_eq!((submitted, text), (false, None));
    let still: i64 =
        w.one("SELECT COUNT(*) FROM circle_meet_attendees WHERE meet_id = ? AND is_lc_approved = 1", &m).await;
    assert_eq!(still, 0);
    w.call("DELETE", &path, Some(0), &empty()).await.assert_bad("The report has not been submitted");
    sqlx::query("UPDATE circle_meeting_log SET is_report_submitted = 1, is_approved = 1 WHERE id = ?")
        .bind(&m)
        .execute(w.pool())
        .await
        .unwrap();
    let r = w.call("DELETE", &path, Some(0), &empty()).await;
    r.assert_bad("The report has been approved by the Learning Circle organizer");
    w.finish().await;
}

#[tokio::test]
async fn the_export_is_djangos_csv_gzipped() {
    let Some(w) = World::start(4).await else { return };
    let c = w.circle(0, "RS export").await;
    w.member(&c, 1, false).await;
    w.member(&c, 3, true).await;
    let m = w.meeting(&c, 0, -30, 2).await;
    w.attendee(&m, 1, true).await;
    reported(&w, &m, 1, "Did, it\nwell", "@x").await;
    sqlx::query(
        "UPDATE circle_meeting_log SET title = 'Week =1, intro', description = 'Line1\r\nLine2 ',
         is_report_submitted = 1, report_text = '=cmd' WHERE id = ?",
    )
    .bind(&m)
    .execute(w.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE circle_meet_attendees SET is_lc_approved = 1 WHERE meet_id = ? AND user_id = ?")
        .bind(&m)
        .bind(w.id(1))
        .execute(w.pool())
        .await
        .unwrap();
    for (i, name) in [(0, "Zed Zero"), (1, "Aaa One")] {
        sqlx::query("UPDATE `user` SET full_name = ? WHERE id = ?")
            .bind(name)
            .bind(w.id(i))
            .execute(w.pool())
            .await
            .unwrap();
    }
    let path = format!("meeting/report/export/{m}/");
    w.call("GET", &path, Some(2), &empty()).await.assert_bad("You do not have permission to export the report");
    let r = w.call("GET", &path, Some(3), &empty()).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.headers["content-type"], "text/csv");
    assert_eq!(r.headers["content-encoding"], "gzip");
    assert_eq!(r.headers["content-disposition"], "attachment; filename=\"meeting_report_Week__1__intro_AB12CD.csv\"");
    let mut csv = String::new();
    flate2::read::GzDecoder::new(&r.bytes[..]).read_to_string(&mut csv).unwrap();
    let ig: String = w.one("SELECT name FROM interest_group WHERE id = ?", &w.ig).await;
    let time: chrono::NaiveDateTime = w.one("SELECT meet_time FROM circle_meeting_log WHERE id = ?", &m).await;
    let expected = format!(
        "Meeting Report\nLearning Circle,RS export\nInterest Group,{ig}\nMeeting Title,\"Week =1, intro\"\n\
         Description,Line1 Line2\nMode,online\nMeeting Time,{}\nDuration (hours),2\nPlace,Zoom\n\
         Meet Link,https://meet.test/x\nMeet Code,AB12CD\nReport Submitted,Yes\nLC Approved,No\nTotal Attendees,2\n\n\
         Minutes of Meeting\n'=cmd\n\nAttendee Reports\nMuID,Full Name,Report Submitted,LC Approved,Report,Report Link\n\
         {},Aaa One,Yes,Yes,\"Did, it well\",'@x\n{},Zed Zero,No,No,,\n",
        time.format("%Y-%m-%d %H:%M:%S"),
        w.u[1].muid,
        w.u[0].muid,
    );
    assert_eq!(csv, expected);

    sqlx::query("UPDATE circle_meeting_log SET title = 'മലയാളം', report_text = NULL WHERE id = ?")
        .bind(&m)
        .execute(w.pool())
        .await
        .unwrap();
    let r = w.call("GET", &path, Some(0), &empty()).await;
    let header = r.headers["content-disposition"].to_str().unwrap().to_owned();
    let b64 = header.strip_prefix("=?utf-8?b?").and_then(|h| h.strip_suffix("?=")).unwrap();
    let raw = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).unwrap();
    assert_eq!(String::from_utf8(raw).unwrap(), "attachment; filename=\"meeting_report_മലയാളം_AB12CD.csv\"");
    let mut csv = String::new();
    flate2::read::GzDecoder::new(&r.bytes[..]).read_to_string(&mut csv).unwrap();
    assert!(csv.contains("\nMinutes of Meeting\n\"\"\n\n"), "an empty single cell is written \"\"");
    w.finish().await;
}

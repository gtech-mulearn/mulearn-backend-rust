//! Attendance: RSVPs and their 30-minute rule, joining with the code
//! (karma once per meeting) and leaving, which a joined attendee may not.

use serde_json::json;

use super::{World, empty};

/// User `i`'s attendee rows of `meet`: `(is_joined, joined_at set)`.
async fn rows(w: &World, meet: &str, i: usize) -> Vec<(bool, bool)> {
    sqlx::query_as(
        "SELECT is_joined, joined_at IS NOT NULL FROM circle_meet_attendees WHERE meet_id = ? AND user_id = ?",
    )
    .bind(meet)
    .bind(w.id(i))
    .fetch_all(w.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn an_rsvp_is_made_before_the_start_and_withdrawn_up_to_30_minutes_before() {
    let Some(w) = World::start(3).await else { return };
    let c = w.circle(0, "RS rsvp").await;
    w.member(&c, 1, false).await;
    let soon = w.meeting(&c, 0, 600, 2).await;
    let close = w.meeting(&c, 0, 20, 2).await;
    let started = w.meeting(&c, 0, -10, 2).await;
    let rsvp = |m: &str| format!("meeting/rsvp/{m}/");
    w.call("POST", &rsvp("nope"), Some(1), &empty()).await.assert_bad("Meeting not found");
    w.call("POST", &rsvp(&soon), Some(2), &empty()).await.assert_bad("Only circle members can RSVP to this meeting");
    let r = w.call("POST", &rsvp(&soon), Some(1), &empty()).await;
    assert_eq!(r.general(), Some("You have successfully RSVP'd for the Circle Meeting"));
    assert_eq!(rows(&w, &soon, 1).await, [(false, false)]);
    w.call("POST", &rsvp(&soon), Some(1), &empty()).await.assert_bad("You have already RSVP'd for the Circle Meeting");
    w.call("POST", &rsvp(&started), Some(1), &empty()).await.assert_bad("Meeting has already started");

    let r = w.call("DELETE", &rsvp(&soon), Some(2), &empty()).await;
    r.assert_bad("Only circle members can modify RSVP for this meeting");
    w.call("DELETE", &rsvp(&soon), Some(0), &empty()).await.assert_bad("Cannot remove RSVP after joining the meeting");
    let r = w.call("DELETE", &rsvp(&soon), Some(1), &empty()).await;
    assert_eq!(r.general(), Some("Your RSVP has been successfully removed"));
    assert_eq!(rows(&w, &soon, 1).await, []);
    w.call("DELETE", &rsvp(&soon), Some(1), &empty()).await.assert_bad("You have not RSVP'd for this meeting");
    w.call("POST", &rsvp(&close), Some(1), &empty()).await.ok();
    let r = w.call("DELETE", &rsvp(&close), Some(1), &empty()).await;
    r.assert_bad("Cannot remove RSVP within 30 minutes of the meeting start time");
    w.finish().await;
}

#[tokio::test]
async fn joining_needs_the_code_and_gives_karma_once_and_a_joined_attendee_stays() {
    let Some(w) = World::start(3).await else { return };
    let c = w.circle(0, "RS attend").await;
    w.member(&c, 1, false).await;
    let live = w.meeting(&c, 0, -10, 2).await;
    let other = w.meeting(&c, 0, -5, 2).await;
    let later = w.meeting(&c, 0, 600, 2).await;
    let ended = w.meeting(&c, 0, -600, 1).await;
    let join = |m: &str| format!("meeting/join/{m}/");
    let code = json!({"meet_code": "ab12cd"});
    w.call("POST", &join(&live), Some(2), &code).await.assert_bad("Only circle members can join this meeting");
    let r = w.call("POST", &join(&later), Some(1), &code).await;
    r.assert_bad("You can only join the Circle Meeting after it has started");
    w.call("POST", &join(&ended), Some(1), &code).await.assert_bad("The Circle Meeting has already ended");
    for bad in [json!({}), json!({"meet_code": ""}), json!({"meet_code": "AB12CE"}), json!({"meet_code": 7})] {
        w.call("POST", &join(&live), Some(1), &bad).await.assert_bad("Invalid Circle Meeting code");
    }
    w.attendee(&live, 1, false).await;
    let r = w.call("POST", &join(&live), Some(1), &code).await;
    assert_eq!(r.general(), Some("You have successfully joined the Circle Meeting"), "the code, case aside");
    assert_eq!(rows(&w, &live, 1).await, [(true, true)], "the RSVP row becomes the join");
    assert_eq!(w.karma(1, "#lc-meet-join").await, (1, 1));
    assert_eq!(w.wallet(1).await, 1);
    w.call("POST", &join(&live), Some(1), &code).await.assert_bad("You have already joined the Circle Meeting");

    for path in ["leave", "join"] {
        let r = w.call("DELETE", &format!("meeting/{path}/{live}/"), Some(1), &empty()).await;
        r.assert_bad("You cannot leave the Circle Meeting after joining it");
    }
    assert_eq!(w.karma(1, "#lc-meet-join").await, (1, 1), "the karma stays with the join");
    let r = w.call("POST", &format!("meeting/leave/{other}/"), Some(1), &json!({"meet_code": "AB12CD"})).await;
    assert_eq!(r.general(), Some("You have successfully joined the Circle Meeting"), "POST leave/ joins");
    assert_eq!(w.karma(1, "#lc-meet-join").await, (2, 2), "once per meeting");

    let leave = |m: &str| format!("meeting/leave/{m}/");
    w.call("DELETE", &leave(&later), Some(2), &empty()).await.assert_bad("You have not joined the Circle Meeting");
    w.call("POST", &format!("meeting/rsvp/{later}/"), Some(1), &empty()).await.ok();
    let r = w.call("DELETE", &leave(&later), Some(1), &empty()).await;
    assert_eq!(r.general(), Some("Removed for meetup attendee list."));
    assert_eq!(rows(&w, &later, 1).await, []);
    let close = w.meeting(&c, 0, 20, 2).await;
    w.attendee(&close, 1, false).await;
    let r = w.call("DELETE", &format!("meeting/join/{close}/"), Some(1), &empty()).await;
    r.assert_bad("Cannot remove RSVP within 30 minutes of the meeting start time");
    sqlx::query("UPDATE circle_meet_attendees SET is_report_submitted = 1 WHERE meet_id = ? AND user_id = ?")
        .bind(&live)
        .bind(w.id(1))
        .execute(w.pool())
        .await
        .unwrap();
    w.call("DELETE", &leave(&live), Some(1), &empty()).await.assert_bad("You have already submitted the report");
    w.finish().await;
}

//! `dashboard/campus/sessions/list/`: any login with a college sees its scheduled campus sessions (stored
//! case of the type aside, W3-CMP-12) and only its own meeting links; staff and the college's campus mentors
//! see every status and every link; without a college the answer is Django's 400 with `statusCode` 404.

use campus::sessions::NO_CAMPUS;
use platform::permission::role;
use platform::time::drf_datetime;
use serde_json::{Value, json};

use super::World;
use super::activity::one_page;
use super::staff_kit::{at, attend, campus, campus_mentor, not_allowed, session, staff};
use crate::common::{TestApp, token};

/// `(id, meeting_link)` of each row.
fn links(v: &Value) -> Vec<(String, Value)> {
    v["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap().to_owned(), s["meeting_link"].clone()))
        .collect()
}

#[tokio::test]
async fn members_see_scheduled_sessions_and_only_their_own_links() {
    let Some(t) = TestApp::start().await else { return };
    let path = at("sessions/list/");
    not_allowed(&t.json("POST", &path, None, &json!({})).await, "POST");
    let mut w = World::new(&t.pool, "ss").await;
    let college = campus(&w, "c", "W3ZDSS").await;
    let other = campus(&w, "o", "W3ZDSSO").await;
    let (cl, lead) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let (_, enabler) = staff(&mut w, "W3ZD Enabler", &college, role::ENABLER).await;
    let me = w.member("W3ZD Me", &college).await;
    let mentor = w.member("W3ZD Mentor", &college).await;
    campus_mentor(&w, &mentor, &college, true).await;
    let at_ = w.ago(1);
    let mine = session(&w, &me, "s1", &college, "CAMPUS_SESSION", "SCHEDULED", None, at_).await;
    let asked = session(&w, &cl, "s2", &college, "campus_session", "SCHEDULED", Some(&me), at_).await;
    let joined = session(&w, &cl, "s3", &college, "CAMPUS_SESSION", "SCHEDULED", None, at_).await;
    attend(&w, &me, &joined).await;
    let open = session(&w, &cl, "s4", &college, "CAMPUS_SESSION", "SCHEDULED", None, at_).await;
    let done_ = session(&w, &cl, "s5", &college, "CAMPUS_SESSION", "COMPLETED", None, at_).await;
    session(&w, &cl, "s6", &college, "ig_session", "SCHEDULED", None, at_).await;
    session(&w, &cl, "s7", &other, "CAMPUS_SESSION", "SCHEDULED", None, at_).await;
    let deleted = session(&w, &cl, "s8", &college, "CAMPUS_SESSION", "SCHEDULED", None, at_).await;
    sqlx::query("UPDATE mentorship_session SET is_deleted = 1 WHERE id = ?")
        .bind(&deleted)
        .execute(&t.pool)
        .await
        .unwrap();
    let link = |local: &str| json!(format!("https://meet.test/{local}"));
    let res = t.get(&path, Some(&token(&me))).await;
    assert_eq!(
        links(res.ok()),
        [
            (mine.clone(), link("s1")),
            (asked.clone(), link("s2")),
            (joined.clone(), link("s3")),
            (open.clone(), Value::Null)
        ]
    );
    assert_eq!(res.ok()["pagination"], one_page(4));
    assert_eq!(
        res.ok()["data"][1],
        json!({"id": asked, "entity_id": college, "entity_name": "W3ZD W3ZDSS", "session_type": "CAMPUS_SESSION",
               "title": "W3ZD Session s2", "description": null, "mode": "ONLINE", "starts_at": drf_datetime(at_),
               "ends_at": drf_datetime(at_ + chrono::Duration::hours(1)), "status": "SCHEDULED",
               "created_by_id": cl.id, "created_by_name": "W3ZD Campus Lead", "created_at": drf_datetime(at_),
               "max_participants": null, "meeting_link": link("s2"), "venue": null, "is_recurring": false,
               "parent_session_id": null, "recurrence_type": null, "recurrence_interval": null,
               "recurrence_end_date": null})
    );
    let res = t.get(&format!("{path}?status=COMPLETED"), Some(&token(&me))).await;
    assert_eq!(res.ok()["pagination"]["count"], 4);
    let every = [mine.clone(), asked.clone(), joined.clone(), open.clone(), done_.clone()];
    for tok in [&lead, &token(&mentor)] {
        let res = t.get(&path, Some(tok)).await;
        let rows = links(res.ok());
        assert_eq!(rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>(), every);
        assert!(rows.iter().all(|r| r.1.is_string()));
        let res = t.get(&format!("{path}?status=COMPLETED"), Some(tok)).await;
        assert_eq!(links(res.ok()), [(done_.clone(), link("s5"))]);
    }
    let res = t.get(&path, Some(&enabler)).await;
    assert_eq!(res.ok()["pagination"]["count"], 4);
    let res = t.get(&format!("{path}?search=s4"), Some(&token(&me))).await;
    assert_eq!(links(res.ok()), [(open, Value::Null)]);
    let homeless = w.person("W3ZD Homeless").await;
    w.role(&homeless, role::CAMPUS_LEAD, super::Link::Held, w.ago(5)).await;
    let res = t.get(&path, Some(&token(&homeless))).await;
    assert_eq!(
        (res.status.as_u16(), &res.json),
        (400, &json!({"hasError": true, "statusCode": 404, "message": {"general": [NO_CAMPUS]}, "response": {}}))
    );
    w.finish().await;
}

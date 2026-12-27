//! The manager's routes (`manage/…`): create, list, detail, PUT and PATCH,
//! publish, cancel and analytics; who may use them and what each logs.

use serde_json::{Value, json};

use super::{E, Suite, audited, cleanup, event, logged, lone_campus};

const MARK: &str = "rs-w4-manage-";

/// The ids a paged list returned.
fn listed(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect()
}

/// The first general message: a DRF error object for a form refusal.
fn form_error(res: &crate::common::Res) -> &Value {
    assert_eq!(res.status.as_u16(), 400, "{}", res.json);
    &res.json["message"]["general"][0]
}

/// The creates refused before anything is written: a caller with no event
/// role, a non-Admin organising as μLearn, and the form's refusals.
async fn refused_creates<F, Fut>(
    pool: &sqlx::MySqlPool,
    create: &F,
    body: &Value,
    (btok, ctok, atok): (&str, &str, &str),
) where
    F: Fn(String, Value) -> Fut,
    Fut: std::future::Future<Output = crate::common::Res>,
{
    create(btok.to_owned(), body.clone()).await.assert_bad("You do not have permission to create events.");
    let refused = create(ctok.to_owned(), body.clone()).await;
    assert_eq!(
        (refused.status.as_u16(), refused.general()),
        (403, Some("You are not authorized to create events as muLearn."))
    );
    let mut no_title = body.clone();
    no_title.as_object_mut().unwrap().remove("title");
    assert_eq!(form_error(&create(atok.to_owned(), no_title).await), &json!({"title": ["This field is required."]}));
    let mut backwards = body.clone();
    backwards["end_datetime"] = json!("2030-01-09T10:00:00Z");
    assert_eq!(
        form_error(&create(atok.to_owned(), backwards).await),
        &json!({"end_datetime": ["End date cannot be before the start date."]})
    );
    let mut no_scope = body.clone();
    no_scope.as_object_mut().unwrap().remove("event_scope");
    assert_eq!(
        form_error(&create(atok.to_owned(), no_scope).await),
        &json!({"event_scope": ["This field is required. Allowed values: maker, coder, manager, creative."]})
    );
    let mut negative = body.clone();
    negative["min_karma"] = json!(-1);
    assert_eq!(
        form_error(&create(atok.to_owned(), negative).await),
        &json!({"min_karma": ["Ensure this value is greater than or equal to 0."]})
    );
    let none: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE title LIKE CONCAT(?, '%')")
        .bind(MARK)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(none, 0, "refusals write nothing");
}

/// Analytics answer the event's managers alone; a new event reads all 0.
async fn analytics_are_for_managers(s: &Suite, id: &str, btok: &str, atok: &str) {
    let stats = format!("{E}/manage/{id}/analytics/");
    s.t.get(&stats, Some(btok)).await.assert_bad("You do not have permission to view analytics for this event.");
    let res = s.t.get(&stats, Some(atok)).await;
    assert_eq!(res.general(), Some("Event analytics retrieved."));
    assert_eq!(
        res.ok(),
        &json!({
            "summary": {"total_interests": 0, "total_tasks": 0, "approved_tasks": 0, "pending_tasks": 0,
                        "total_task_completions": 0, "total_karma_awarded": 0, "total_rsvps": 0, "total_attendance": 0,
                        "attendance_rate": "0.00%", "repeat_attendees": 0,
                        "learner_satisfaction": {"average_rating": null, "rating_count": 0}},
            "interest_trend": [], "task_breakdown": [],
        })
    );
}

#[tokio::test]
async fn managers_create_edit_publish_and_cancel_their_events() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    cleanup(pool, MARK).await;
    let (bare, btok) = s.user(20).await;
    let (company, ctok) = s.user(21).await;
    let (admin, atok) = s.user(22).await;
    s.give(&company, "Company").await;
    s.give(&admin, "Admins").await;
    let (campus, _, _) = lone_campus(pool, 2).await;
    let title = format!("{MARK}Made");
    let body = json!({
        "title": title, "description": "All day", "start_datetime": "2030-01-10T10:00:00Z",
        "end_datetime": "2030-01-11T10:00:00Z", "event_scope": "coder", "scope": "campus", "scope_org": campus,
        "is_featured": true,
    });
    let create = |tok: String, body: Value| {
        let app = &s.t;
        async move { app.json("POST", &format!("{E}/manage/"), Some(&tok), &body).await }
    };

    refused_creates(pool, &create, &body, (&btok, &ctok, &atok)).await;

    let res = create(atok.clone(), body.clone()).await;
    assert_eq!(res.general(), Some("Event created successfully."));
    let made = res.ok().clone();
    let id = made["id"].as_str().unwrap().to_owned();
    assert_eq!(
        (&made["title"], &made["status"], &made["is_featured"], &made["scope"]),
        (&json!(title), &json!("draft"), &json!(true), &json!("campus"))
    );
    assert_eq!(logged(pool, &id).await, [json!({"action": "EVENT_CREATED"})]);
    assert_eq!(audited(pool, &id).await, ["EVENT_CREATE"]);

    // Each list holds the caller's own drafts: an Admin sees no one else's.
    let theirs = event(pool, MARK, "Theirs", &bare, &[]).await;
    let mine = s.t.get(&format!("{E}/manage/?search={MARK}&perPage=100"), Some(&atok)).await;
    assert_eq!(listed(mine.ok()), std::slice::from_ref(&id));
    assert_eq!(listed(s.t.get(&format!("{E}/manage/?search={MARK}"), Some(&btok)).await.ok()), [theirs]);

    let detail = format!("{E}/manage/{id}/");
    s.t.get(&detail, Some(&btok)).await.assert_bad("You do not have permission to manage this event.");
    let seen = s.t.get(&detail, Some(&atok)).await;
    assert_eq!(seen.ok()["id"], json!(id));
    assert_eq!(seen.ok()["edit_history"].as_array().unwrap().len(), 1);

    // PATCH changes what it is sent; PUT needs the whole form.
    s.t.json("PATCH", &detail, Some(&btok), &json!({"title": "x"}))
        .await
        .assert_bad("You do not have permission to manage this event.");
    let renamed = format!("{MARK}Renamed");
    let res = s.t.json("PATCH", &detail, Some(&atok), &json!({"title": renamed})).await;
    assert_eq!(res.general(), Some("Event updated successfully."));
    assert_eq!((&res.ok()["title"], &res.ok()["status"]), (&json!(renamed), &json!("draft")));
    let log = logged(pool, &id).await;
    let update = log.iter().find(|l| l["action"] == "EVENT_UPDATED").expect("logged");
    let changes: Vec<&Value> = update["changes"].as_object().unwrap().values().collect();
    assert_eq!(changes, [&json!({"from": title, "to": renamed})]);
    assert_eq!(audited(pool, &id).await, ["EVENT_CREATE", "EVENT_UPDATE"]);
    let put = s.t.json("PUT", &detail, Some(&atok), &json!({"description": "only"})).await;
    assert_eq!(form_error(&put)["title"], json!(["This field is required."]));
    let same = s.t.json("PATCH", &detail, Some(&atok), &json!({"title": renamed})).await;
    same.ok();
    assert_eq!(audited(pool, &id).await, ["EVENT_CREATE", "EVENT_UPDATE"], "no change, no audit row");

    // Publish: an Admin's admin event goes live.
    let publish = format!("{E}/manage/{id}/publish/");
    s.t.json("POST", &publish, Some(&btok), &json!({}))
        .await
        .assert_bad("You do not have permission to manage this event.");
    let res = s.t.json("POST", &publish, Some(&atok), &json!({})).await;
    assert_eq!(
        (res.ok(), res.general()),
        (&json!({"id": id, "status": "published"}), Some("Event submitted: status is now \"published\"."))
    );
    s.t.json("POST", &publish, Some(&atok), &json!({}))
        .await
        .assert_bad("Only draft or rejected events can be published (current: published).");
    assert!(logged(pool, &id).await.contains(&json!({
        "action": "EVENT_PUBLISHED", "changes": {"Status": {"from": "draft", "to": "published"}},
        "details": {"new_status": "published"}
    })));

    analytics_are_for_managers(&s, &id, &btok, &atok).await;

    // Cancel: soft, once; a cancelled event is not edited.
    s.t.json("DELETE", &detail, Some(&btok), &json!({}))
        .await
        .assert_bad("You do not have permission to manage this event.");
    let res = s.t.json("DELETE", &detail, Some(&atok), &json!({})).await;
    assert_eq!(
        (res.ok(), res.general()),
        (&json!({"id": id, "status": "cancelled"}), Some("Event has been cancelled."))
    );
    s.t.json("DELETE", &detail, Some(&atok), &json!({})).await.assert_bad("Event is already cancelled.");
    s.t.json("PATCH", &detail, Some(&atok), &json!({"title": "x"})).await.assert_bad("Cannot edit a cancelled event.");
    let deleted: bool = sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM events WHERE id = ?")
        .bind(&id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert!(deleted);
    assert!(logged(pool, &id).await.iter().any(|l| l["action"] == "EVENT_CANCELLED"));
    // The cancel writes no audit row, as Django's does not.
    assert_eq!(audited(pool, &id).await, ["EVENT_CREATE", "EVENT_UPDATE", "EVENT_UPDATE"]);

    cleanup(pool, MARK).await;
    s.take_all(&[&bare, &company, &admin]).await;
}

#[tokio::test]
async fn publishing_needs_the_required_fields_and_others_keep_their_featuring_out() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    let mark = "rs-w4-publish-";
    cleanup(pool, mark).await;
    let (owner, otok) = s.user(23).await;
    let ev = event(pool, mark, "Bare", &owner, &[("description", "")]).await;
    s.t.json("POST", &format!("{E}/manage/{ev}/publish/"), Some(&otok), &json!({}))
        .await
        .assert_bad("Cannot publish: missing fields: description.");
    // PUT takes the whole form.
    let full = json!({"title": format!("{mark}Full"), "start_datetime": "2030-02-01T10:00:00Z",
                      "end_datetime": "2030-02-01T12:00:00Z"});
    let res = s.t.json("PUT", &format!("{E}/manage/{ev}/"), Some(&otok), &full).await;
    assert_eq!(res.general(), Some("Event updated successfully."));
    assert_eq!(
        (&res.ok()["title"], &res.ok()["start_datetime"]),
        (&json!(format!("{mark}Full")), &json!("2030-02-01T10:00:00Z"))
    );
    // A non-Admin's is_featured is dropped.
    let res = s.t.json("PATCH", &format!("{E}/manage/{ev}/"), Some(&otok), &json!({"is_featured": true})).await;
    assert_eq!(res.ok()["is_featured"], false);
    assert_eq!(logged(pool, &ev).await.len(), 1, "only the PUT changed anything");
    cleanup(pool, mark).await;
    s.take(&owner).await;
}

#[tokio::test]
async fn covers_are_uploaded_kept_and_cleared() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    let mark = "rs-w4-covers-";
    cleanup(pool, mark).await;
    let (owner, otok) = s.user(24).await;
    let ev = event(pool, mark, "Pic", &owner, &[]).await;
    let path = format!("{E}/manage/{ev}/");
    let upload = |data: &'static [u8]| {
        let (app, path, tok) = (&s.t, path.clone(), otok.clone());
        async move {
            let (content_type, body) = crate::common::multipart("cover_image", Some("c.png"), "image/png", data);
            let req = crate::common::request("PATCH", &path, Some(&tok))
                .header("content-type", content_type)
                .body(axum::body::Body::from(body))
                .unwrap();
            app.call(req).await
        }
    };
    let stored = || async {
        sqlx::query_scalar::<_, Option<String>>("SELECT cover_image FROM events WHERE id = ?")
            .bind(&ev)
            .fetch_one(pool)
            .await
            .unwrap()
    };

    upload(b"not an image").await.assert_bad("Invalid or corrupted image file");
    assert_eq!(stored().await, None);
    let res = upload(crate::common::PNG).await;
    let key = stored().await.expect("stored");
    assert_eq!(res.ok()["cover_image"], json!(format!("http://media.test/muback-media/{key}")));
    assert!(s.t.media.join(&key).is_file(), "the file is written");

    // Resending the stored URL keeps the file; clearing deletes it.
    let url = res.ok()["cover_image"].clone();
    s.t.json("PATCH", &path, Some(&otok), &json!({"cover_image": url})).await.ok();
    assert_eq!(stored().await.as_deref(), Some(key.as_str()));
    assert!(s.t.media.join(&key).is_file());
    let res = s.t.json("PATCH", &path, Some(&otok), &json!({"cover_image": ""})).await;
    assert_eq!(res.ok()["cover_image"], Value::Null);
    assert_eq!(stored().await, None);
    assert!(!s.t.media.join(&key).exists(), "the replaced file is deleted");

    cleanup(pool, mark).await;
    s.take(&owner).await;
}

/// An Admin reaches events it does not manage: the list holds others' live
/// events but not their drafts (`event.view_any`, W4-EVT-5), their analytics
/// open (`event.view_any`), and an Admin's edit keeps its featuring
/// (`event.review`).
#[tokio::test]
async fn admins_reach_events_they_do_not_manage() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    let mark = "rs-w4-reach-";
    cleanup(pool, mark).await;
    let (owner, _) = s.user(25).await;
    let (admin, atok) = s.user(26).await;
    s.give(&admin, "Admins").await;
    let draft = event(pool, mark, "Draft", &owner, &[]).await;
    let live = event(pool, mark, "Live", &owner, &[("status", "published")]).await;
    let list = s.t.get(&format!("{E}/manage/?search={mark}&perPage=100"), Some(&atok)).await;
    assert_eq!(listed(list.ok()), std::slice::from_ref(&live), "others' live events, not their drafts");
    let stats = s.t.get(&format!("{E}/manage/{live}/analytics/"), Some(&atok)).await;
    assert_eq!(stats.general(), Some("Event analytics retrieved."));
    let res = s.t.json("PATCH", &format!("{E}/manage/{draft}/"), Some(&atok), &json!({"is_featured": true})).await;
    assert_eq!(res.ok()["is_featured"], true, "an Admin's featuring is kept");
    cleanup(pool, mark).await;
    s.take_all(&[&owner, &admin]).await;
}

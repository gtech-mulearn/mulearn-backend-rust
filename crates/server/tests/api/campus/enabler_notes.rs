//! The enabler's notes (`dashboard/enabler/campuses/<campus_id>/notes/`) on a [`Desk`]: the round trip
//! (W3-ENH-1, W3-ENH-8), DRF's body checks (W3-ENH-6, W3-ENH-7), other people's notes, campuses that are
//! not the caller's (owner default E-Q2), the order (W3-ENH-9) and the caller's row lock (ADR 0017).

use chrono::{Duration, NaiveDateTime, Utc};
use platform::permission::role;
use serde_json::{Value, json};

use super::enabler::{Desk, enabler, note, notes};
use crate::common::{TestApp, json_request};

/// The stored row of note `id`: campus, text, status, priority, day, author, editor and both times.
async fn stored(t: &TestApp, id: &str) -> Option<(String, String, String, String, Option<String>, String, String)> {
    sqlx::query_as(
        "SELECT campus_id, note, status, priority, CAST(follow_up_date AS CHAR), created_by, updated_by
           FROM enabler_campus_note WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&t.pool)
    .await
    .unwrap()
}

/// The stored times of note `id`, as DRF writes them.
async fn times(t: &TestApp, id: &str) -> (String, String) {
    let (c, u): (NaiveDateTime, NaiveDateTime) =
        sqlx::query_as("SELECT created_at, updated_at FROM enabler_campus_note WHERE id = ?")
            .bind(id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    (platform::time::drf_datetime(c), platform::time::drf_datetime(u))
}

/// A 400 with `errors` in `response`, as `CustomResponse(response=serializer.errors)` answers.
fn refused(errors: &Value) -> Value {
    json!({"hasError": true, "statusCode": 400, "message": {"general": []}, "response": errors})
}

/// A 400 with one general line.
fn bad(text: &str) -> Value {
    json!({"hasError": true, "statusCode": 400, "message": {"general": [text]}, "response": {}})
}

#[tokio::test]
async fn a_note_is_added_edited_and_deleted_w3_enh_1() {
    let Some(t) = TestApp::start().await else { return };
    let d = Desk::new(&t, "rtr").await;
    let day = (Utc::now() + Duration::days(3)).date_naive().to_string();
    let body = json!({"note": "  W3ZD visit  ", "priority": "HIGH", "follow_up_date": day, "id": "ignored"});
    let res = t.json("POST", &notes(&d.zoned), Some(&d.tok), &body).await;
    let id = res.ok()["id"].as_str().unwrap().to_owned();
    let (created, updated) = times(&t, &id).await;
    let row = json!({"id": id, "enabler_name": "W3ZD rtr Enabler", "note": "W3ZD visit", "status": "open",
                     "priority": "high", "follow_up_date": day, "created_at": created, "updated_at": updated});
    assert_eq!(
        res.json,
        json!({"hasError": false, "statusCode": 200, "message": {"general": ["Note added successfully"]}, "response": row})
    );
    let (me, campus) = (d.me.id.clone(), d.zoned.clone());
    let want =
        (campus.clone(), "W3ZD visit".into(), "open".into(), "high".into(), Some(day.clone()), me.clone(), me.clone());
    assert_eq!(stored(&t, &id).await, Some(want));
    let list = t.get(&notes(&d.zoned), Some(&d.tok)).await;
    assert_eq!(list.ok()["data"], json!([row]));
    // An edit writes what it sends and answers the note (Django refused every edit).
    let res = t
        .json(
            "PATCH",
            &notes(&d.zoned),
            Some(&d.tok),
            &json!({"note_id": id, "status": "Closed", "follow_up_date": null}),
        )
        .await;
    assert_eq!(res.general(), Some("Note updated successfully"));
    let edited = res.ok().clone();
    assert_eq!(
        (&edited["status"], &edited["follow_up_date"], &edited["note"]),
        (&json!("closed"), &Value::Null, &json!("W3ZD visit"))
    );
    assert_eq!(edited["updated_at"], json!(times(&t, &id).await.1));
    let want = (campus, "W3ZD visit".into(), "closed".into(), "high".into(), None, me.clone(), me);
    assert_eq!(stored(&t, &id).await, Some(want));
    let res = t.json("DELETE", &notes(&d.zoned), Some(&d.tok), &json!({"note_id": id})).await;
    assert_eq!(
        res.json,
        json!({"hasError": false, "statusCode": 200, "message": {"general": ["Note deleted successfully"]}, "response": {}})
    );
    assert_eq!(stored(&t, &id).await, None);
    assert_eq!(t.get(&notes(&d.zoned), Some(&d.tok)).await.ok()["pagination"]["count"], 0);
    // A form body: an empty day is no day.
    let res = t.form("POST", &notes(&d.bare), Some(&d.tok), "note=W3ZD+form&follow_up_date=&status=closed").await;
    assert_eq!((&res.ok()["follow_up_date"], &res.ok()["status"]), (&Value::Null, &json!("closed")));
    d.w.finish().await;
}

#[tokio::test]
async fn bodies_are_checked_like_drf_w3_enh_6_w3_enh_7() {
    let Some(t) = TestApp::start().await else { return };
    let d = Desk::new(&t, "bod").await;
    let mine = note(&d.w, &d.me, &d.zoned, "W3ZD mine", "open", d.w.ago(1)).await;
    let path = notes(&d.zoned);
    let cases = [
        (json!({"note": "x", "colour": "red"}), json!({"colour": ["Unknown field."]})),
        (
            json!({"note": "x", "follow_up_date": "2020-01-01"}),
            json!({"follow_up_date": ["Follow-up date cannot be in the past."]}),
        ),
        (json!({"priority": "high"}), json!({"note": ["This field is required."]})),
        (
            json!({"note": "x", "status": "done", "priority": "urgent"}),
            json!({"status": ["\"done\" is not a valid choice."], "priority": ["\"urgent\" is not a valid choice."]}),
        ),
        (json!({"note": "x".repeat(65_536)}), json!({"note": ["Ensure this field has no more than 65535 bytes."]})),
        (json!([1]), json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]})),
    ];
    for (body, errors) in cases {
        let res = t.json("POST", &path, Some(&d.tok), &body).await;
        assert_eq!(res.json, refused(&errors), "{body}");
    }
    let patches = [
        (json!({"note_id": mine, "id": mine}), refused(&json!({"id": ["Unknown field."]}))),
        (json!({"note_id": mine, "note": "  "}), refused(&json!({"note": ["This field may not be blank."]}))),
        (json!({"note_id": mine, "priority": null}), refused(&json!({"priority": ["This field may not be null."]}))),
        (json!({"note_id": ""}), bad("note_id is required")),
        (json!({"note": "x"}), bad("note_id is required")),
        (json!([mine]), refused(&json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]}))),
    ];
    for (body, want) in patches {
        assert_eq!(t.json("PATCH", &path, Some(&d.tok), &body).await.json, want, "{body}");
    }
    assert_eq!(t.json("DELETE", &path, Some(&d.tok), &json!({})).await.json, bad("note_id is required"));
    let res = t.json("DELETE", &path, Some(&d.tok), &json!([mine])).await;
    assert_eq!(res.json, refused(&json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]})));
    // Nothing was written.
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM enabler_campus_note WHERE enabler_id = ?")
        .bind(&d.me.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let (_, text, status, priority, ..) = stored(&t, &mine).await.unwrap();
    assert_eq!((text.as_str(), status.as_str(), priority.as_str()), ("W3ZD mine", "open", "medium"));
    d.w.finish().await;
}

#[tokio::test]
async fn another_enablers_notes_stay_theirs() {
    let Some(t) = TestApp::start().await else { return };
    let mut d = Desk::new(&t, "oth").await;
    let (other, other_tok) = enabler(&mut d.w, "W3ZD Other Enabler", role::ENABLER).await;
    d.w.link(&other, &d.zoned, true, d.w.ago(2)).await;
    let theirs = note(&d.w, &other, &d.zoned, "W3ZD theirs", "open", d.w.ago(1)).await;
    let mine_elsewhere = note(&d.w, &d.me, &d.bare, "W3ZD mine on bare", "open", d.w.ago(1)).await;
    let path = notes(&d.zoned);
    assert_eq!(t.get(&path, Some(&d.tok)).await.ok()["data"], json!([]));
    for id in [&theirs, &mine_elsewhere] {
        let res = t.json("PATCH", &path, Some(&d.tok), &json!({"note_id": id, "note": "W3ZD hijack"})).await;
        assert_eq!(res.json, bad("Note not found"), "{id}");
        let res = t.json("DELETE", &path, Some(&d.tok), &json!({"note_id": id})).await;
        assert_eq!(res.json, bad("Note not found"), "{id}");
    }
    assert_eq!(stored(&t, &theirs).await.unwrap().1, "W3ZD theirs");
    assert_eq!(stored(&t, &mine_elsewhere).await.unwrap().1, "W3ZD mine on bare");
    let theirs_listed = t.get(&path, Some(&other_tok)).await;
    assert_eq!(theirs_listed.ok()["data"][0]["enabler_name"], "W3ZD Other Enabler");
    d.w.finish().await;
}

#[tokio::test]
async fn notes_of_a_campus_not_assigned_stay_readable_and_deletable() {
    let Some(t) = TestApp::start().await else { return };
    let d = Desk::new(&t, "una").await;
    let old = note(&d.w, &d.me, &d.pending, "W3ZD before the link went", "open", d.w.ago(1)).await;
    let listed = t.get(&notes(&d.pending), Some(&d.tok)).await;
    assert_eq!(listed.ok()["data"][0]["id"], json!(old));
    for campus in [&d.pending, &d.far, &d.club, &"not-a-campus".to_owned()] {
        let res = t.json("POST", &notes(campus), Some(&d.tok), &json!({"note": "W3ZD nope"})).await;
        assert_eq!(res.json, bad("Not assigned to this campus"), "{campus}");
    }
    let res = t.json("PATCH", &notes(&d.pending), Some(&d.tok), &json!({"note_id": old, "note": "W3ZD edit"})).await;
    assert_eq!(res.json, bad("Not assigned to this campus"));
    assert_eq!(stored(&t, &old).await.unwrap().1, "W3ZD before the link went");
    let res = t.json("DELETE", &notes(&d.pending), Some(&d.tok), &json!({"note_id": old})).await;
    assert_eq!(res.general(), Some("Note deleted successfully"));
    assert_eq!(stored(&t, &old).await, None);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM enabler_campus_note WHERE enabler_id = ?")
        .bind(&d.me.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(count, 0, "no note was added");
    d.w.finish().await;
}

#[tokio::test]
async fn notes_come_newest_first_then_by_id_w3_enh_9() {
    let Some(t) = TestApp::start().await else { return };
    let d = Desk::new(&t, "ord").await;
    let same = d.w.ago(1);
    let mut tied = Vec::new();
    for text in ["W3ZD alpha", "W3ZD beta", "W3ZD gamma"] {
        tied.push(note(&d.w, &d.me, &d.zoned, text, "open", same).await);
    }
    let older = note(&d.w, &d.me, &d.zoned, "W3ZD beta older", "open", d.w.ago(2)).await;
    tied.sort_unstable_by(|a, b| b.cmp(a));
    let ids = |res: &crate::common::Res| -> Vec<String> {
        res.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect()
    };
    let all = t.get(&format!("{}?sortBy=created_at", notes(&d.zoned)), Some(&d.tok)).await;
    assert_eq!(ids(&all), [tied.clone(), vec![older.clone()]].concat());
    let page = t.get(&format!("{}?perPage=2&pageIndex=2", notes(&d.zoned)), Some(&d.tok)).await;
    assert_eq!(ids(&page), [tied[2].clone(), older.clone()]);
    let found = t.get(&format!("{}?search=BETA", notes(&d.zoned)), Some(&d.tok)).await;
    assert_eq!(found.ok()["pagination"]["count"], 2);
    assert_eq!(ids(&found).last(), Some(&older));
    d.w.finish().await;
}

#[tokio::test]
async fn a_write_waits_for_the_callers_row() {
    let Some(t) = TestApp::start().await else { return };
    let d = Desk::new(&t, "lck").await;
    let path = notes(&d.zoned);
    let res = t.waits_for_user(&d.me.id, "POST", &path, Some(&d.tok), &json!({"note": "W3ZD waited"})).await;
    let id = res.ok()["id"].as_str().unwrap().to_owned();
    for (method, body) in [
        ("POST", json!({"note": "W3ZD gone"})),
        ("PATCH", json!({"note_id": id, "note": "W3ZD gone"})),
        ("DELETE", json!({"note_id": id})),
    ] {
        let res = t.behind_user_lock(&d.me.id, true, json_request(method, &path, Some(&d.tok), &body)).await;
        assert_eq!(res.json, bad("User not found"), "{method}");
    }
    assert_eq!(stored(&t, &id).await.unwrap().1, "W3ZD waited");
    d.w.finish().await;
}

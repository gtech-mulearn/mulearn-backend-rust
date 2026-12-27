//! The dashboard reads: the form lists, the feeds, the calendar, the
//! detail and interest. A campus event shows only to the campus.

use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{E, Suite, cleanup, event, group, link, lone_campus};

const MARK: &str = "rs-w4-reads-";

/// The ids a paged list returned.
fn listed(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect()
}

/// The `(id, title, org_type)` rows `sql` selects.
async fn orgs(pool: &MySqlPool, sql: &str) -> Value {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned())).fetch_all(pool).await.unwrap();
    rows.into_iter().map(|(id, title, org_type)| json!({"id": id, "title": title, "org_type": org_type})).collect()
}

#[tokio::test]
async fn the_form_lists_answer_with_their_rows() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    let (bare, btok) = s.user(40).await;
    let (lead, ltok) = s.user(41).await;
    let (admin, atok) = s.user(42).await;
    let (ig, ig_name, code) = group(pool, 2).await;
    s.give(&lead, &format!("{code} IGLead")).await;
    s.give(&admin, "Admins").await;

    let rows: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT id, name, description FROM categories WHERE entity_type = 'event' ORDER BY name, id")
            .fetch_all(pool)
            .await
            .unwrap();
    let want: Vec<Value> =
        rows.into_iter().map(|(id, name, d)| json!({"id": id, "name": name, "description": d})).collect();
    let res = s.t.get(&format!("{E}/meta/categories/"), None).await;
    assert_eq!((res.ok(), res.general()), (&json!(want), Some("Event categories retrieved.")));

    let res = s.t.get(&format!("{E}/meta/event-type-scope/"), None).await;
    assert_eq!(res.general(), Some("Event types and scopes retrieved."));
    let values =
        |k: &str| -> Vec<Value> { res.ok()[k].as_array().unwrap().iter().map(|c| c["value"].clone()).collect() };
    assert_eq!(values("event_scope"), ["maker", "coder", "manager", "creative"]);
    assert_eq!(values("event_type").len(), 16);
    assert_eq!(values("event_type")[0], "hackathon");

    // Organiser options: what each caller may create as.
    let options = |tok: String| {
        let app = &s.t;
        async move { app.get(&format!("{E}/meta/organizer-options/"), Some(&tok)).await }
    };
    let none = options(btok.clone()).await;
    assert_eq!(none.general(), Some("Organiser options retrieved."));
    for key in ["can_create_as_ig", "can_create_as_campus_ig", "can_create_as_campus", "can_create_as_company"] {
        assert_eq!(none.ok()[key], json!([]), "{key}");
    }
    assert_eq!(none.ok()["can_create_as_admin"], false);
    let as_lead = options(ltok.clone()).await;
    let igs: Vec<(Value, Value, Value)> = as_lead.ok()["can_create_as_ig"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| (o["id"].clone(), o["name"].clone(), o["code"].clone()))
        .collect();
    assert_eq!(igs, [(json!(ig), json!(ig_name), json!(code))]);
    assert_eq!(options(atok.clone()).await.ok()["can_create_as_admin"], true);

    // Collaboration targets: one kind, or all four.
    let only = s.t.get(&format!("{E}/meta/collaboration-targets/?type=company"), Some(&btok)).await;
    assert_eq!(only.general(), Some("Collaboration targets retrieved."));
    let companies = orgs(
        pool,
        "SELECT id, title, org_type FROM organization WHERE org_type = 'Company' ORDER BY title, id LIMIT 20",
    )
    .await;
    assert_eq!(only.ok(), &json!({"ig": [], "campus": [], "company": companies, "campus_ig": []}));
    let all = s.t.get(&format!("{E}/meta/collaboration-targets/"), Some(&btok)).await;
    let colleges = orgs(
        pool,
        "SELECT id, title, org_type FROM organization WHERE org_type = 'College' ORDER BY title, id LIMIT 20",
    )
    .await;
    assert_eq!(all.ok()["campus"], colleges);
    assert_ne!(all.ok()["ig"], json!([]));
    let anon = s.t.get(&format!("{E}/meta/collaboration-targets/"), None).await;
    assert_eq!(anon.status.as_u16(), 403);

    s.take_all(&[&bare, &lead, &admin]).await;
}

#[tokio::test]
async fn a_campus_event_shows_and_takes_interest_only_at_its_campus() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    cleanup(pool, MARK).await;
    let (owner, otok) = s.user(43).await;
    let (member, mtok) = s.user(44).await;
    let (outsider, xtok) = s.user(45).await;
    let (school, _, _) = lone_campus(pool, 2).await;
    link(pool, &member, &school).await;
    let set = [("status", "published"), ("scope", "campus"), ("scope_org_id", school.as_str()), ("is_featured", "1")];
    let ev = event(pool, MARK, "Open", &owner, &set).await;
    let draft = event(pool, MARK, "Draft", &owner, &[("scope", "campus"), ("scope_org_id", school.as_str())]).await;

    let detail = format!("{E}/{ev}/");
    s.t.get(&detail, Some(&xtok)).await.assert_bad("Event not found.");
    let seen = s.t.get(&detail, Some(&mtok)).await;
    assert_eq!(seen.general(), Some("Event detail retrieved."));
    assert_eq!((&seen.ok()["id"], &seen.ok()["title"]), (&json!(ev), &json!(format!("{MARK}Open"))));
    s.t.get(&format!("{E}/{draft}/"), Some(&mtok)).await.assert_bad("Event not found.");

    // The feeds: the campus sees the event, no one else does.
    for path in [
        format!("{E}/?search={MARK}"),
        format!("{E}/featured/?search={MARK}"),
        format!("{E}/is-featured/?search={MARK}"),
    ] {
        assert_eq!(listed(s.t.get(&path, Some(&mtok)).await.ok()), std::slice::from_ref(&ev), "{path}");
        assert_eq!(listed(s.t.get(&path, Some(&xtok)).await.ok()), Vec::<String>::new(), "{path}");
    }
    let feed = format!("{E}/campus/{school}/?search={MARK}");
    assert_eq!(listed(s.t.get(&feed, Some(&mtok)).await.ok()), std::slice::from_ref(&ev));
    assert_eq!(listed(s.t.get(&feed, Some(&xtok)).await.ok()), Vec::<String>::new());
    let unknown = uuid::Uuid::new_v4();
    s.t.get(&format!("{E}/campus/{unknown}/"), Some(&mtok)).await.assert_bad("Campus not found.");
    s.t.get(&format!("{E}/company/{unknown}/"), Some(&mtok)).await.assert_bad("Company not found.");
    s.t.get(&format!("{E}/ig/{unknown}/"), Some(&mtok)).await.assert_bad("Interest Group not found.");
    let empty = s.t.get(&format!("{E}/ig/cluster/no-such-cluster/"), Some(&mtok)).await;
    assert_eq!(
        empty.ok(),
        &json!({"data": [], "pagination": {"count": 0, "totalPages": 0, "isNext": false, "isPrev": false, "nextPage": null}})
    );
    assert_eq!(listed(s.t.get(&format!("{E}/campus-ig/{unknown}/"), Some(&mtok)).await.ok()), Vec::<String>::new());

    // The calendar: the window, then the campus's view.
    let start: String = sqlx::query_scalar("SELECT DATE_FORMAT(start_datetime, '%Y-%m-%d') FROM events WHERE id = ?")
        .bind(&ev)
        .fetch_one(pool)
        .await
        .unwrap();
    let calendar = format!("{E}/calendar/?start_date={start}&end_date={start}");
    let ids = |res: &Value| -> Vec<String> {
        res.as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect()
    };
    assert!(ids(s.t.get(&calendar, Some(&mtok)).await.ok()).contains(&ev));
    assert!(!ids(s.t.get(&calendar, Some(&xtok)).await.ok()).contains(&ev));
    assert!(!ids(s.t.get(&calendar, None).await.ok()).contains(&ev));
    s.t.get(&format!("{E}/calendar/?start_date={start}"), None)
        .await
        .assert_bad("Both start_date and end_date query parameters are required.");

    // Linkable events: the campus sees it.
    let linkable = |tok: Option<String>| {
        let app = &s.t;
        async move { ids(app.get(&format!("{E}/meta/linkable-events/?search={MARK}"), tok.as_deref()).await.ok()) }
    };
    assert_eq!(linkable(Some(mtok.clone())).await, std::slice::from_ref(&ev));
    assert_eq!(linkable(Some(xtok.clone())).await, Vec::<String>::new());
    assert_eq!(linkable(None).await, Vec::<String>::new());

    // Interest: once, counted, removable; refused where hidden or closed.
    let interest = format!("{E}/{ev}/interest/");
    s.t.json("POST", &interest, Some(&xtok), &json!({})).await.assert_bad("Event not found.");
    let res = s.t.json("POST", &interest, Some(&mtok), &json!({})).await;
    assert_eq!(
        (res.ok(), res.general()),
        (
            &json!({"event_id": ev, "user_id": member.id, "status": "interested"}),
            Some("You're now marked as interested in this event.")
        )
    );
    let again = s.t.json("POST", &interest, Some(&mtok), &json!({})).await;
    assert_eq!(again.general(), Some("You have already expressed interest in this event."));
    let count = || async {
        sqlx::query_scalar::<_, i64>("SELECT CAST(interest_count AS SIGNED) FROM events WHERE id = ?")
            .bind(&ev)
            .fetch_one(pool)
            .await
            .unwrap()
    };
    assert_eq!(count().await, 1);
    let gone = s.t.json("DELETE", &interest, Some(&mtok), &json!({})).await;
    assert_eq!((gone.ok(), gone.general()), (&json!({}), Some("Your interest has been removed.")));
    s.t.json("DELETE", &interest, Some(&mtok), &json!({}))
        .await
        .assert_bad("You have not expressed interest in this event.");
    assert_eq!(count().await, 0);
    s.t.json("POST", &format!("{E}/{draft}/interest/"), Some(&otok), &json!({}))
        .await
        .assert_bad("Cannot express interest in an unpublished event.");
    sqlx::query("UPDATE events SET min_karma = 1000000 WHERE id = ?").bind(&ev).execute(pool).await.unwrap();
    s.t.json("POST", &interest, Some(&mtok), &json!({}))
        .await
        .assert_bad("You need 1,000,000 karma to access this event.");

    cleanup(pool, MARK).await;
    s.take_all(&[&owner, &member, &outsider]).await;
}

/// The title mark of the IG test's events. Not under [`MARK`]: the campus
/// test's cleanup removes every title starting with `MARK`, and the two run
/// at the same time.
const IG_MARK: &str = "rs-w4-igreads-";

/// The `created_at` that marks the IG links this file adds.
const IG_LINK_MARK: &str = "2001-01-01 00:00:00";

/// Removes the IG links this file added.
async fn unlink_igs(pool: &MySqlPool) {
    sqlx::query("DELETE FROM user_ig_link WHERE created_at = ?").bind(IG_LINK_MARK).execute(pool).await.unwrap();
}

#[tokio::test]
async fn an_ig_event_shows_only_to_active_members() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    cleanup(pool, IG_MARK).await;
    unlink_igs(pool).await;
    let (owner, _) = s.user(46).await;
    let (member, mtok) = s.user(47).await;
    let ig: String = sqlx::query_scalar(
        "SELECT id FROM interest_group WHERE id NOT IN (SELECT ig_id FROM user_ig_link WHERE user_id = ?)
          ORDER BY id LIMIT 1",
    )
    .bind(&member.id)
    .fetch_one(pool)
    .await
    .unwrap();
    // A draft: visibility answers first, and no public list shows it.
    let ev = event(pool, IG_MARK, "Club", &owner, &[("scope", "ig"), ("scope_ig_id", &ig)]).await;
    sqlx::query(
        "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, is_active)
         VALUES (UUID(), ?, ?, ?, ?, 0)",
    )
    .bind(&member.id)
    .bind(&ig)
    .bind(&member.id)
    .bind(IG_LINK_MARK)
    .execute(pool)
    .await
    .unwrap();
    let interest = format!("{E}/{ev}/interest/");
    s.t.json("POST", &interest, Some(&mtok), &json!({})).await.assert_bad("Event not found.");
    sqlx::query("UPDATE user_ig_link SET is_active = 1 WHERE created_at = ?")
        .bind(IG_LINK_MARK)
        .execute(pool)
        .await
        .unwrap();
    s.t.json("POST", &interest, Some(&mtok), &json!({}))
        .await
        .assert_bad("Cannot express interest in an unpublished event.");

    unlink_igs(pool).await;
    cleanup(pool, IG_MARK).await;
    s.take_all(&[&owner, &member]).await;
}

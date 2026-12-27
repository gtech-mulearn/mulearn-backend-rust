//! Public event list, featured list and detail: lifecycle, visibility
//! (ADR 0030), filters, sorting and the detail's parts.

use std::collections::BTreeSet;

use serde_json::Value;
use sqlx::MySqlPool;

use crate::common::{Fixture, TestApp, run_start, token};

/// Active events of the seed. Only those are compared: other tests add and
/// remove global and campus events while these run.
const ACTIVE: &str =
    "e.deleted_at IS NULL AND e.status IN ('published', 'ongoing') AND e.end_datetime >= UTC_TIMESTAMP()
    AND e.created_at < ?";

/// The test app, after [`fresh_featured`].
async fn app() -> Option<TestApp> {
    let t = TestApp::start().await?;
    fresh_featured(&t.pool).await;
    Some(t)
}

/// The seed dates its events from the day it ran (`--today`): once that day
/// is three days gone, the featured event is moved ahead again. Every test
/// here runs this before it reads the active set: a move made by a test
/// running beside it could otherwise turn the event active between that
/// test's expected set and its request.
async fn fresh_featured(pool: &MySqlPool) {
    sqlx::query(
        "UPDATE events SET start_datetime = UTC_TIMESTAMP() + INTERVAL 3 DAY,
                           end_datetime = UTC_TIMESTAMP() + INTERVAL 3 DAY + INTERVAL 3 HOUR
          WHERE slug = 'w1-upcoming-featured' AND end_datetime < UTC_TIMESTAMP()",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// The seed's active events matching `filter`, in the list's order.
async fn ids(pool: &MySqlPool, filter: &str) -> Vec<String> {
    let sql = format!("SELECT e.id FROM events e WHERE {ACTIVE} AND {filter} ORDER BY e.start_datetime DESC, e.id");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(run_start()).fetch_all(pool).await.unwrap()
}

/// Every event id of the seed.
async fn seeded(pool: &MySqlPool) -> BTreeSet<String> {
    let all: Vec<String> = sqlx::query_scalar("SELECT id FROM events WHERE created_at < ?")
        .bind(run_start())
        .fetch_all(pool)
        .await
        .unwrap();
    all.into_iter().collect()
}

/// A list answer's event ids.
fn listed(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect()
}

/// `list` without the events other tests made.
fn only(list: Vec<String>, seeded: &BTreeSet<String>) -> Vec<String> {
    list.into_iter().filter(|id| seeded.contains(id)).collect()
}

/// A user with a verified link to the organisation of an active campus event.
async fn campus_member(pool: &MySqlPool) -> Fixture {
    let (id, muid): (String, String) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT u.id, u.muid FROM events e
         JOIN user_organization_link l ON l.org_id = e.scope_org_id AND l.verified = 1
         JOIN `user` u ON u.id = l.user_id
         WHERE {ACTIVE} AND e.scope = 'campus' AND u.suspended_at IS NULL
         ORDER BY u.id LIMIT 1"
    )))
    .bind(run_start())
    .fetch_one(pool)
    .await
    .unwrap();
    Fixture { id, muid }
}

#[tokio::test]
async fn anonymous_viewers_see_active_global_events() {
    let Some(t) = app().await else { return };
    let seed = seeded(&t.pool).await;
    let want = ids(&t.pool, "e.scope = 'global'").await;
    assert!(want.len() > 10, "the seed has active global events");
    let res = t.get("public/events/?perPage=1000", None).await;
    let all = listed(res.ok());
    assert_eq!(only(all.clone(), &seed), want);
    assert_eq!(res.ok()["pagination"]["count"], all.len());

    let page2 = t.get("public/events/?perPage=5&pageIndex=2", None).await;
    assert_eq!(listed(page2.ok()), all[5..10]);
    assert_eq!(page2.ok()["pagination"]["isPrev"], true);

    let featured = ids(&t.pool, "e.scope = 'global' AND e.is_featured = 1").await;
    assert!(!featured.is_empty(), "the seed has active featured global events");
    let res = t.get("public/events/featured/?perPage=1000&is_featured=false", None).await;
    assert_eq!(only(listed(res.ok()), &seed), featured);

    // A bad token is ignored on these public routes.
    assert_eq!(only(listed(t.get("public/events/?perPage=1000", Some("bad")).await.ok()), &seed), want);
}

#[tokio::test]
async fn logged_in_viewers_also_see_their_scoped_events() {
    let Some(t) = app().await else { return };
    let user = campus_member(&t.pool).await;
    let id = &user.id;
    let orgs = format!("SELECT org_id FROM user_organization_link WHERE user_id = '{id}' AND verified = 1");
    let igs = format!("SELECT ig_id FROM user_ig_link WHERE user_id = '{id}'");
    let want = ids(
        &t.pool,
        &format!(
            "(e.scope = 'global' OR (e.scope IN ('campus', 'company') AND e.scope_org_id IN ({orgs}))
              OR (e.scope = 'ig' AND e.scope_ig_id IN ({igs}))
              OR (e.scope = 'campus_ig' AND e.scope_org_id IN ({orgs}) AND e.scope_ig_id IN ({igs})))"
        ),
    )
    .await;
    let res = t.get("public/events/?perPage=1000", Some(&token(&user))).await;
    let got = only(listed(res.ok()), &seeded(&t.pool).await);
    assert_eq!(got, want);
    let global = ids(&t.pool, "e.scope = 'global'").await;
    assert!(got.len() > global.len(), "the member sees a campus event too");

    // Scoped events never show their joining links on public routes.
    for e in res.ok()["data"].as_array().unwrap() {
        if e["scope"] != "global" {
            assert_eq!(e["venue"]["venue_online_link"], Value::Null, "{}", e["slug"]);
        }
    }

    // The detail follows the same rule.
    let campus: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT e.id FROM events e WHERE {ACTIVE} AND e.scope = 'campus' AND e.scope_org_id IN ({orgs}) ORDER BY e.id LIMIT 1"
    )))
    .bind(run_start())
    .fetch_one(&t.pool)
    .await
    .unwrap();
    t.get(&format!("public/events/{campus}/"), None).await.assert_bad("Event not found.");
    let res = t.get(&format!("public/events/{campus}/"), Some(&token(&user))).await;
    assert_eq!(res.ok()["id"], campus.as_str());
}

#[tokio::test]
async fn filters_and_sorting() {
    let Some(t) = app().await else { return };
    let seed = seeded(&t.pool).await;
    let get = |q: String| {
        let (t, seed) = (&t, &seed);
        async move { only(listed(t.get(&format!("public/events/?perPage=1000&{q}"), None).await.ok()), seed) }
    };
    let set = |v: Vec<String>| v.into_iter().collect::<BTreeSet<_>>();
    let g = "e.scope = 'global'";

    assert_eq!(
        get("status=upcoming".into()).await,
        ids(&t.pool, &format!("{g} AND e.start_datetime > UTC_TIMESTAMP()")).await
    );
    assert_eq!(
        get("status=Ongoing,%20nonsense".into()).await,
        ids(&t.pool, &format!("{g} AND e.start_datetime <= UTC_TIMESTAMP()")).await
    );
    assert_eq!(get("status=ongoing&status=upcoming".into()).await, ids(&t.pool, g).await);
    assert_eq!(get("status=completed".into()).await, ids(&t.pool, g).await, "unknown words do not filter");
    assert_eq!(
        get("event_type=workshop".into()).await,
        ids(&t.pool, &format!("{g} AND e.event_type = 'workshop'")).await
    );
    assert_eq!(get("scope=campus".into()).await, Vec::<String>::new(), "anonymous: no campus events");
    assert_eq!(
        get("start_date=2026-12-20&end_date=2027-01-31".into()).await,
        ids(
            &t.pool,
            &format!("{g} AND DATE(e.start_datetime) >= '2026-12-20' AND DATE(e.end_datetime) <= '2027-01-31'")
        )
        .await
    );
    // A bad date is ignored, as Django does for malformed ones (W1-B39 for impossible ones).
    assert_eq!(get("start_date=2026-02-30&end_date=soon".into()).await, ids(&t.pool, g).await);
    assert_eq!(
        get("cluster=maker".into()).await,
        ids(&t.pool, &format!("{g} AND e.organiser_ig_id IN (SELECT id FROM interest_group WHERE category = 'maker')"))
            .await
    );
    assert_eq!(get("is_featured=TRUE".into()).await, ids(&t.pool, &format!("{g} AND e.is_featured = 1")).await);
    assert_eq!(
        get("tags=AI".into()).await,
        ids(&t.pool, &format!("{g} AND LOWER(e.tags) LIKE '%ai%'")).await,
        "tags match without case"
    );
    let search = get("search=caf%C3%A9".into()).await;
    assert_eq!(
        search,
        ids(
            &t.pool,
            &format!("{g} AND (e.title LIKE '%cafe%' OR e.description LIKE '%cafe%' OR e.venue_city LIKE '%cafe%')")
        )
        .await
    );
    assert!(!search.is_empty(), "the seed has a Café event; the match ignores accents");

    // sortBy: interest count is always descending, ties by id; an unknown key keeps the default.
    let by_interest = get("sortBy=-interest_count".into()).await;
    assert_eq!(by_interest, get("sortBy=interest_count".into()).await);
    let sql = format!("SELECT e.id FROM events e WHERE {ACTIVE} AND {g} ORDER BY e.interest_count DESC, e.id");
    let want: Vec<String> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(run_start()).fetch_all(&t.pool).await.unwrap();
    assert_eq!(by_interest, want);
    let sql = format!("SELECT e.id FROM events e WHERE {ACTIVE} AND {g} ORDER BY e.start_datetime ASC, e.id");
    let want: Vec<String> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(run_start()).fetch_all(&t.pool).await.unwrap();
    assert_eq!(get("sortBy=start_datetime".into()).await, want);
    assert_eq!(get("sortBy=nope".into()).await, ids(&t.pool, g).await);
    assert_eq!(set(get("sortBy=-created_at".into()).await), set(ids(&t.pool, g).await));
}

#[tokio::test]
async fn list_items_have_djangos_shape() {
    let Some(t) = app().await else { return };
    let res = t.get("public/events/?perPage=1000", None).await;
    let body = std::str::from_utf8(&res.bytes).unwrap();
    assert!(body.contains(r#"{"data":[{"id":"#), "{body}");
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>().join(",");
    let first = &res.ok()["data"][0];
    assert_eq!(
        keys(first),
        "id,title,slug,cover_image,status,scope,event_scope,event_type,start_datetime,end_datetime,venue,organizer,\
         is_featured,is_collaboration,interest_count,min_karma,tags,user_limit,category_id,category_name,viewer_interest_status"
    );
    assert_eq!(
        keys(&first["venue"]),
        "venue_type,venue_address,venue_city,venue_maps_url,venue_online_link,venue_platform"
    );
    assert_eq!(
        keys(&first["organizer"]),
        "organiser_type,organiser_ig,organiser_campus,organiser_company,organiser_ci_id"
    );
    for e in res.ok()["data"].as_array().unwrap() {
        assert_eq!(e["viewer_interest_status"], Value::Null);
        let gated = e["min_karma"].as_u64().unwrap_or(0) > 0;
        if gated {
            assert_eq!(e["venue"]["venue_online_link"], Value::Null, "{}", e["slug"]);
        }
        if let Some(url) = e["cover_image"].as_str() {
            assert!(url.starts_with("http://media.test/muback-media/events/") || url.starts_with("https://"), "{url}");
        }
        if let Some(ig) = e["organizer"]["organiser_ig"].as_object() {
            assert_eq!(
                ig.keys().cloned().collect::<Vec<_>>().join(","),
                "id,name,cover_media_id,icon_media_id,cover_image,icon_image"
            );
            if let Some(m) = ig["cover_media_id"].as_str() {
                assert_eq!(ig["cover_image"], format!("http://img.test/v1/media/{m}"));
            }
        }
        assert!(e["start_datetime"].as_str().unwrap().ends_with('Z'));
    }
    let ungated: Vec<&Value> = res.ok()["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["min_karma"].as_u64().unwrap_or(0) == 0 && e["venue"]["venue_online_link"].is_string())
        .collect();
    assert!(!ungated.is_empty(), "open global events show their link");
}

#[tokio::test]
async fn detail_shows_accepted_collaborators_and_live_tasks() {
    let Some(t) = app().await else { return };
    let id: String = sqlx::query_scalar("SELECT id FROM events WHERE slug = 'w1-upcoming-featured'")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let res = t.get(&format!("public/events/{id}/"), None).await;
    let d = res.ok();
    let keys = d.as_object().unwrap().keys().cloned().collect::<Vec<_>>().join(",");
    assert_eq!(
        keys,
        "id,title,slug,description,cover_image,banner_image,category_id,category_name,status,scope,event_scope,\
         event_type,scope_org,scope_ig,scope_ci_id,organizer,venue,start_datetime,end_datetime,registration_url,\
         registration_deadline,min_karma,is_featured,is_collaboration,interest_count,tags,user_limit,linked_tasks,\
         collaborators,viewer_interest_status,viewer_can_access_registration,viewer_access_blocked_reason,created_at,updated_at"
    );
    // A karma gate hides the joining details from the public page.
    assert_eq!(d["viewer_can_access_registration"], false);
    assert_eq!(d["registration_url"], Value::Null);
    assert_eq!(d["venue"]["venue_online_link"], Value::Null);
    assert_eq!(d["viewer_access_blocked_reason"], Value::Null);

    let accepted: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM events_connection WHERE event_id = ? AND invite_status = 'accepted'
         AND entity_type IN ('collab_ig', 'collab_campus', 'collab_campus_ig', 'collab_company') ORDER BY created_at, id",
    )
    .bind(&id)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let got: Vec<&str> = d["collaborators"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(got, accepted);
    assert!(
        got.len() >= 2,
        "accepted IG and campus-IG collaborators; pending, rejected, partner and co-owner rows are left out"
    );
    for c in d["collaborators"].as_array().unwrap() {
        let detail = &c["entity_detail"];
        match c["entity_type"].as_str().unwrap() {
            "collab_ig" => assert!(detail["cover_image"].is_string() || detail["cover_image"].is_null()),
            "collab_campus" | "collab_company" => assert!(detail["org_type"].is_string()),
            "collab_campus_ig" => assert_eq!(detail["campus_ig_id"], c["entity_id"]),
            other => panic!("{other}"),
        }
    }
    let tasks: Vec<String> =
        sqlx::query_scalar("SELECT id FROM task_list WHERE event_id = ? AND is_deleted = 0 ORDER BY id")
            .bind(&id)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    let got: Vec<&str> = d["linked_tasks"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert_eq!(got, tasks);

    // Organisation collaborators carry the short organisation object.
    let with_org: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT e.id FROM events e JOIN events_connection c ON c.event_id = e.id
         WHERE {ACTIVE} AND e.scope = 'global' AND c.invite_status = 'accepted'
           AND c.entity_type IN ('collab_campus', 'collab_company')"
    )))
    .bind(run_start())
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert!(!with_org.is_empty(), "the seed has an accepted organisation collaborator");
    for id in with_org {
        let res = t.get(&format!("public/events/{id}/"), None).await;
        let orgs: Vec<&Value> = res.ok()["collaborators"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["entity_type"] == "collab_campus" || c["entity_type"] == "collab_company")
            .collect();
        assert!(!orgs.is_empty(), "{id} lists its organisation collaborator");
        for c in orgs {
            let keys = c["entity_detail"].as_object().unwrap().keys().cloned().collect::<Vec<_>>().join(",");
            assert_eq!(keys, "id,title,org_type");
            assert_eq!(c["entity_detail"]["id"], c["entity_id"]);
        }
    }

    // Inactive, deleted and unknown events are "not found".
    for slug in ["w1-draft", "w1-deleted", "w1-completed", "w1-published-past", "w1-cancelled"] {
        let id: String =
            sqlx::query_scalar("SELECT id FROM events WHERE slug = ?").bind(slug).fetch_one(&t.pool).await.unwrap();
        t.get(&format!("public/events/{id}/"), None).await.assert_bad("Event not found.");
    }
    t.get("public/events/no-such-event/", None).await.assert_bad("Event not found.");
}

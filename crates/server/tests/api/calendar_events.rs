//! Public event calendars: the one visibility rule (ADR 0030), buckets by
//! status, the answer's fields, filters, unknown ids and the anonymous cache.

use std::collections::BTreeMap;

use serde_json::Value;
use sqlx::MySqlPool;

use crate::common::{Fixture, TestApp, token, visible_events};

type Buckets = BTreeMap<String, Vec<String>>;

const LISTED: &str = "e.deleted_at IS NULL AND e.status IN ('published', 'ongoing', 'completed')";

async fn expected(pool: &MySqlPool, user: Option<&str>, extra: &str) -> Buckets {
    let sql = format!(
        "SELECT CASE e.status WHEN 'published' THEN 'upcoming' ELSE e.status END, e.id FROM events e
         WHERE {LISTED} AND {} {extra} ORDER BY e.start_datetime, e.id",
        visible_events(user)
    );
    let rows: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(pool).await.unwrap();
    let mut out: Buckets = ["upcoming", "ongoing", "completed"].iter().map(|b| ((*b).to_owned(), Vec::new())).collect();
    for (bucket, id) in rows {
        out.get_mut(&bucket).unwrap().push(id);
    }
    out
}

fn got(res: &Value) -> Buckets {
    ["upcoming", "ongoing", "completed"]
        .iter()
        .map(|b| {
            ((*b).to_owned(), res[b].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect())
        })
        .collect()
}

fn count(b: &Buckets) -> usize {
    b.values().map(Vec::len).sum()
}

#[tokio::test]
async fn anonymous_visitors_see_global_events_by_status() {
    let Some(t) = TestApp::start().await else { return };
    let res = t.get("calendar/events/", None).await;
    let body = res.ok().clone();
    let want = expected(&t.pool, None, "").await;
    assert_eq!(got(&body), want);
    assert!(want.values().all(|b| !b.is_empty()), "the seed has events in every bucket");
    let scoped: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM events e WHERE {LISTED} AND e.scope <> 'global'"
    )))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(scoped > 0, "scoped events exist and stay hidden (W1-B33)");

    // Fields and the organiser name.
    let names: Vec<(String, String, Option<String>, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT e.id,
                CASE WHEN e.organiser_type IN ('campus', 'company') THEN COALESCE(o.title, 'muLearn')
                     WHEN e.organiser_type IN ('global_ig', 'campus_ig') THEN COALESCE(ig.name, 'muLearn')
                     ELSE 'muLearn' END,
                c.name, DATE_FORMAT(e.start_datetime, '%Y-%m-%dT%H:%i:%sZ'), DATE_FORMAT(e.end_datetime, '%Y-%m-%dT%H:%i:%sZ')
         FROM events e LEFT JOIN organization o ON o.id = e.organiser_org_id
         LEFT JOIN interest_group ig ON ig.id = e.organiser_ig_id LEFT JOIN categories c ON c.id = e.category_id
         WHERE {LISTED} AND e.scope = 'global'"
    )))
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let names: BTreeMap<String, _> = names.into_iter().map(|n| (n.0.clone(), n)).collect();
    let mut organisers = std::collections::BTreeSet::new();
    for b in ["upcoming", "ongoing", "completed"] {
        for e in body[b].as_array().unwrap() {
            let keys: Vec<&str> = e.as_object().unwrap().keys().map(String::as_str).collect();
            assert_eq!(
                keys,
                [
                    "id",
                    "title",
                    "slug",
                    "status",
                    "start",
                    "end",
                    "venue_type",
                    "organiser_name",
                    "category_name",
                    "is_featured"
                ]
            );
            let n = &names[e["id"].as_str().unwrap()];
            assert_eq!(e["organiser_name"], n.1.as_str());
            assert_eq!(e["category_name"].as_str(), n.2.as_deref());
            assert_eq!((e["start"].as_str().unwrap(), e["end"].as_str().unwrap()), (n.3.as_str(), n.4.as_str()));
            assert!(e["is_featured"].is_boolean());
            organisers.insert(n.1.clone());
        }
    }
    assert!(organisers.len() > 1 && organisers.contains("muLearn"), "{organisers:?}");

    // The cached answer is the same bytes; a refused token is anonymous.
    assert_eq!(t.get("calendar/events/", None).await.bytes, res.bytes);
    assert_eq!(t.get("calendar/events/", Some("bad")).await.bytes, res.bytes);
}

#[tokio::test]
async fn filters_on_the_all_events_calendar() {
    let Some(t) = TestApp::start().await else { return };
    let (year, month): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT CAST(YEAR(e.start_datetime) AS SIGNED), CAST(MONTH(e.start_datetime) AS SIGNED) FROM events e WHERE {LISTED} AND e.scope = 'global'
         GROUP BY 1, 2 ORDER BY COUNT(*) DESC, 1, 2 LIMIT 1"
    )))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let in_month = format!("AND DATE_FORMAT(e.start_datetime, '%Y-%m') = '{year:04}-{month:02}'");
    let by_month = got(t.get(&format!("calendar/events/?month={year}-{month}"), None).await.ok());
    assert_eq!(by_month, expected(&t.pool, None, &in_month).await);
    assert!(count(&by_month) > 0 && count(&by_month) < count(&expected(&t.pool, None, "").await));

    let ongoing = got(t.get("calendar/events/?status=Ongoing", None).await.ok());
    assert_eq!(ongoing, expected(&t.pool, None, "AND e.status = 'ongoing'").await);
    assert!(ongoing["upcoming"].is_empty() && !ongoing["ongoing"].is_empty());
    // An unknown status keeps every bucket; scope is lower-cased.
    let all = expected(&t.pool, None, "").await;
    assert_eq!(got(t.get("calendar/events/?status=live", None).await.ok()), all);
    assert_eq!(got(t.get("calendar/events/?scope=GLOBAL", None).await.ok()), all);
    assert_eq!(count(&got(t.get("calendar/events/?scope=ig", None).await.ok())), 0);

    t.get("calendar/events/?month=2026-13", None).await.assert_bad("Invalid month provided.");
    t.get("calendar/events/?month=Dec", None).await.assert_bad("Invalid month provided.");
}

/// A member of an organisation with listed campus events, and that organisation.
async fn campus_member(pool: &MySqlPool) -> (Fixture, String) {
    let (id, muid, org): (String, String, String) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT u.id, u.muid, e.scope_org_id FROM events e
         JOIN organization o ON o.id = e.scope_org_id AND o.org_type = 'College'
         JOIN user_organization_link l ON l.org_id = e.scope_org_id AND l.verified = 1
         JOIN `user` u ON u.id = l.user_id
         WHERE {LISTED} AND e.scope = 'campus' AND u.suspended_at IS NULL
         ORDER BY u.id LIMIT 1"
    )))
    .fetch_one(pool)
    .await
    .unwrap();
    (Fixture { id, muid }, org)
}

#[tokio::test]
async fn members_see_their_scoped_events_on_entity_calendars() {
    let Some(t) = TestApp::start().await else { return };
    let (user, org) = campus_member(&t.pool).await;
    let tok = token(&user);
    let of_org = format!("AND (e.scope_org_id = '{org}' OR e.organiser_org_id = '{org}')");
    let path = format!("calendar/campus/{org}/events/");
    let member = got(t.get(&path, Some(&tok)).await.ok());
    assert_eq!(member, expected(&t.pool, Some(&user.id), &of_org).await);
    let anonymous = got(t.get(&path, None).await.ok());
    assert_eq!(anonymous, expected(&t.pool, None, &of_org).await);
    assert!(count(&member) > count(&anonymous), "the member sees the campus events");
    // The member's answer is never served to the next anonymous caller.
    assert_eq!(got(t.get(&path, None).await.ok()), anonymous);

    // An IG calendar: events scoped to or organised by the IG.
    let (ig, id, muid): (String, String, String) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT e.scope_ig_id, u.id, u.muid FROM events e
         JOIN user_ig_link l ON l.ig_id = e.scope_ig_id JOIN `user` u ON u.id = l.user_id
         WHERE {LISTED} AND e.scope = 'ig' AND u.suspended_at IS NULL ORDER BY u.id LIMIT 1"
    )))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let of_ig = format!("AND (e.scope_ig_id = '{ig}' OR e.organiser_ig_id = '{ig}')");
    let ig_member =
        got(t.get(&format!("calendar/ig/{ig}/events/"), Some(&token(&Fixture { id: id.clone(), muid }))).await.ok());
    assert_eq!(ig_member, expected(&t.pool, Some(&id), &of_ig).await);
    assert!(count(&ig_member) > count(&got(t.get(&format!("calendar/ig/{ig}/events/"), None).await.ok())));

    // A company calendar, anonymous: global events the company organises.
    let company: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT o.id FROM events e JOIN organization o ON o.id = e.organiser_org_id AND o.org_type = 'Company'
         WHERE {LISTED} ORDER BY o.id LIMIT 1"
    )))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let of_company = format!("AND (e.scope_org_id = '{company}' OR e.organiser_org_id = '{company}')");
    let res = t.get(&format!("calendar/company/%20{company}%20/events/?month="), None).await;
    assert_eq!(got(res.ok()), expected(&t.pool, None, &of_company).await);
}

#[tokio::test]
async fn unknown_event_calendars_are_400() {
    let Some(t) = TestApp::start().await else { return };
    t.get("calendar/ig/nope/events/", None).await.assert_bad("Interest Group not found");
    t.get("calendar/campus/nope/events/", None).await.assert_bad("Campus not found");
    t.get("calendar/company/nope/events/", None).await.assert_bad("Company not found");
    t.get("calendar/company/nope/events/?month=x", None).await.assert_bad("Company not found");
    let college: String =
        sqlx::query_scalar("SELECT id FROM organization WHERE org_type = 'College' ORDER BY id LIMIT 1")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    t.get(&format!("calendar/company/{college}/events/"), None).await.assert_bad("Company not found");
    t.get(&format!("calendar/campus/{college}/events/?month=x"), None).await.assert_bad("Invalid month provided.");
}

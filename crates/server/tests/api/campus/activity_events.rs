//! `dashboard/campus/events/`, `events/distribution/` (drafts left out, W3-CMP-17; unreadable dates,
//! W3-CMP-25), `analytics/karma-trend/` and `analytics/growth/` (each member once, W3-CMP-9; empty answers
//! cached too, W3-CMP-14).

use campus::activity::events::BAD_DATE;
use campus::staff::NO_ORG_HAS;
use platform::permission::role;
use platform::time::drf_datetime;
use serde_json::{Value, json};

use super::World;
use super::activity::one_page;
use super::staff_kit::{at, campus, circle, event, group, not_linked, refused, staff};
use crate::common::{TestApp, token};

/// The ids of a page of events.
fn ids(v: &Value) -> Vec<String> {
    v["data"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn events_are_the_colleges_live_ones_without_drafts() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "ae").await;
    let college = campus(&w, "c", "W3ZDAE").await;
    let other = campus(&w, "o", "W3ZDAEO").await;
    let (cl, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let (d1, d3, d10) = (w.ago(1), w.ago(3), w.ago(10));
    let e1 = event(&w, &cl, "e1", &college, "campus", "published", d3, Some(r#"["ai", "web"]"#)).await;
    let e2 = event(&w, &cl, "e2", &college, "campus_ig", "completed", d1, Some(r#"["web"]"#)).await;
    let e3 = event(&w, &cl, "e3", &college, "campus", "draft", d1, Some(r#"["draft-only"]"#)).await;
    event(&w, &cl, "e4", &college, "global", "published", d1, Some(r#"["global"]"#)).await;
    event(&w, &cl, "e5", &other, "campus", "published", d1, Some(r#"["theirs"]"#)).await;
    let e6 = event(&w, &cl, "e6", &college, "campus", "published", d1, Some(r#"["deleted"]"#)).await;
    sqlx::query("UPDATE events SET deleted_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(&e6)
        .execute(&t.pool)
        .await
        .unwrap();
    let e7 = event(&w, &cl, "e7", &college, "campus", "ongoing", d10, Some(r#"{"x": 1}"#)).await;
    let res = t.get(&at("events/"), Some(&tok)).await;
    assert_eq!(ids(res.ok()), [e1.clone(), e2.clone(), e7.clone()]);
    assert_eq!(res.ok()["pagination"], one_page(3));
    assert_eq!(
        res.ok()["data"][0],
        json!({"id": e1, "title": "W3ZD Event e1", "status": "published", "scope": "campus", "organiser_type": "campus",
               "start_datetime": drf_datetime(d3), "end_datetime": drf_datetime(d3 + chrono::Duration::hours(2)),
               "venue_type": "online", "venue_city": null, "interest_count": 4, "cover_image": null,
               "tags": ["ai", "web"]})
    );
    assert_eq!(res.ok()["data"][2]["tags"], json!({"x": 1}));
    let day = |t: chrono::NaiveDateTime| t.date().to_string();
    for (query, want) in [
        ("status=draft".to_owned(), vec![e3.clone()]),
        ("scope=campus_ig".to_owned(), vec![e2.clone()]),
        ("event_type=workshop".to_owned(), vec![]),
        (format!("date_from={}", day(d1)), vec![e2.clone()]),
        (format!("date_to={}", day(d3)), vec![e1.clone(), e7.clone()]),
        ("sortBy=-start_datetime".to_owned(), vec![e2.clone(), e1.clone(), e7.clone()]),
        ("search=event e7".to_owned(), vec![e7.clone()]),
    ] {
        let res = t.get(&at(&format!("events/?{}", query.replace(' ', "%20"))), Some(&tok)).await;
        assert_eq!(ids(res.ok()), want, "{query}");
    }
    for query in ["date_from=03-01-2026", "date_to=2026-13-01"] {
        t.get(&at(&format!("events/?{query}")), Some(&tok)).await.assert_bad(BAD_DATE);
    }
    let res = t.get(&at("events/distribution/"), Some(&tok)).await;
    assert_eq!(res.ok(), &json!({"data": [{"tag": "web", "event_count": 2}, {"tag": "ai", "event_count": 1}]}));
    let plain = token(&w.member("W3ZD Plain", &college).await);
    let homeless = w.person("W3ZD Homeless").await;
    w.role(&homeless, role::CAMPUS_LEAD, super::Link::Held, w.ago(5)).await;
    for path in ["events/", "events/distribution/"].map(at) {
        refused(&t.get(&path, Some(&plain)).await);
        t.get(&path, Some(&token(&homeless))).await.assert_bad(NO_ORG_HAS);
    }
    w.finish().await;
}

#[tokio::test]
async fn the_karma_trend_sums_approved_karma_per_day_and_keeps_its_answer() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "ak").await;
    let college = campus(&w, "c", "W3ZDAK").await;
    let quiet = campus(&w, "q", "W3ZDAKQ").await;
    let other = campus(&w, "o", "W3ZDAKO").await;
    let (_, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let (_, quiet_tok) = staff(&mut w, "W3ZD Quiet Lead", &quiet, role::ENABLER).await;
    let ann = w.member("W3ZD Ann", &college).await;
    w.link(&ann, &college, true, w.ago(4)).await;
    let bob = w.member("W3ZD Bob", &college).await;
    let out = w.member("W3ZD Out", &other).await;
    let (d1, d2, d10) = (w.ago(1), w.ago(2), w.ago(10));
    for (f, approved, at) in
        [(&ann, true, d1), (&ann, true, d1), (&ann, false, d1), (&bob, true, d2), (&ann, true, d10)]
    {
        w.log(f, approved, at).await;
    }
    w.log(&out, true, d1).await;
    let day = |t: chrono::NaiveDateTime| t.date().to_string();
    let week = json!([{"date": day(d2), "total_karma": 10}, {"date": day(d1), "total_karma": 20}]);
    assert_eq!(t.get(&at("analytics/karma-trend/"), Some(&tok)).await.ok(), &week);
    w.log(&bob, true, d1).await;
    assert_eq!(t.get(&at("analytics/karma-trend/?days=7"), Some(&tok)).await.ok(), &week);
    let month = t.get(&at("analytics/karma-trend/?days=30"), Some(&tok)).await;
    assert_eq!(
        month.ok(),
        &json!([{"date": day(d10), "total_karma": 10}, {"date": day(d2), "total_karma": 10},
                {"date": day(d1), "total_karma": 30}])
    );
    assert_eq!(t.get(&at("analytics/karma-trend/"), Some(&quiet_tok)).await.ok(), &json!([]));
    let lone = w.member("W3ZD Lone", &quiet).await;
    w.log(&lone, true, d1).await;
    assert_eq!(t.get(&at("analytics/karma-trend/"), Some(&quiet_tok)).await.ok(), &json!([]));
    w.finish().await;
}

#[tokio::test]
async fn growth_counts_joined_members_once_and_new_circles() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "aw").await;
    let college = campus(&w, "c", "W3ZDAW").await;
    let (cl, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let ig = group(&w, &cl, "g", "W3ZD AW Group", "W3ZDAW1", "active").await;
    for (name, verified, at) in [
        ("W3ZD New A", true, w.ago(5)),
        ("W3ZD New B", true, w.ago(6)),
        ("W3ZD New C", true, w.ago(7)),
        ("W3ZD Old", true, w.ago(40)),
        ("W3ZD Unverified", false, w.ago(5)),
    ] {
        let f = w.person(name).await;
        w.link(&f, &college, verified, at).await;
        if name.ends_with('A') {
            w.link(&f, &college, true, w.ago(4)).await;
        }
    }
    let alumnus = w.person("W3ZD Alumnus").await;
    w.link(&alumnus, &college, true, w.ago(5)).await;
    sqlx::query("UPDATE user_organization_link SET is_alumni = 1 WHERE user_id = ?")
        .bind(&alumnus.id)
        .execute(&t.pool)
        .await
        .unwrap();
    let gone = w.person("W3ZD Gone").await;
    w.link(&gone, &college, true, w.ago(5)).await;
    w.suspend(&gone).await;
    for (local, days) in [("lc1", 3), ("lc2", 45), ("lc3", 70)] {
        circle(&w, &cl, local, "W3ZD Circle", &college, &ig, w.ago(days)).await;
    }
    let cards = json!([
        {"key": "members", "label": "Members joined", "value": 3, "delta": 1, "delta_type": "increase", "period": "30d"},
        {"key": "learning_circles", "label": "Learning Circles formed", "value": 1, "delta": 0, "delta_type": "increase",
         "period": "30d"},
    ]);
    assert_eq!(t.get(&at("analytics/growth/"), Some(&tok)).await.ok(), &cards);
    let late = w.person("W3ZD Late").await;
    w.link(&late, &college, true, w.ago(1)).await;
    assert_eq!(t.get(&at("analytics/growth/"), Some(&tok)).await.ok(), &cards);
    let homeless = w.person("W3ZD Homeless").await;
    w.role(&homeless, role::CAMPUS_LEAD, super::Link::Held, w.ago(5)).await;
    for path in ["analytics/growth/", "analytics/karma-trend/"].map(at) {
        not_linked(&t.get(&path, Some(&token(&homeless))).await);
        refused(&t.get(&path, Some(&token(&late))).await);
    }
    w.finish().await;
}

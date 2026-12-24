//! `dashboard/campus/igs/`, `igs/<ig_id>/members/`, `learning-circles/` and
//! `learning-circles/<circle_id>/members/`: the college's groups and circles with their members, each
//! person once (W3-CMP-9), the circle counts each over its own table (W3-CMP-13), and the gate's answers.

use platform::permission::role;
use serde_json::{Value, json};

use super::World;
use super::staff_kit::{
    at, campus, campus_mentor, circle, group, in_circle, learn, meeting, not_linked, refused, staff,
};
use crate::common::{Fixture, TestApp, token};

/// The pagination of a single page of `count` rows.
pub fn one_page(count: usize) -> Value {
    json!({"count": count, "totalPages": 1, "isNext": false, "isPrev": false, "nextPage": null})
}

/// A member row: no wallet is karma 0, no level is null.
fn person(f: &Fixture, name: &str, karma: i64, level: Option<&str>) -> Value {
    json!({"user_id": f.id, "full_name": name, "muid": f.muid, "karma": karma, "level": level})
}

/// The rows in the lists' default order (user id).
fn by_id(mut rows: Vec<(String, Value)>) -> Value {
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    Value::Array(rows.into_iter().map(|r| r.1).collect())
}

async fn level_name(w: &World, order: i32) -> String {
    sqlx::query_scalar("SELECT name FROM level WHERE level_order = ? ORDER BY id LIMIT 1")
        .bind(order)
        .fetch_one(&w.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_reads_need_a_staff_role_or_a_mentor_grant_and_a_college() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "ag").await;
    let college = campus(&w, "c", "W3ZDAG").await;
    let plain = token(&w.member("W3ZD Plain", &college).await);
    let mentor = w.member("W3ZD Mentor", &college).await;
    campus_mentor(&w, &mentor, &college, true).await;
    let (_, enabler) = staff(&mut w, "W3ZD Enabler", &college, role::ENABLER).await;
    let homeless = w.person("W3ZD Homeless").await;
    w.role(&homeless, role::LEAD_ENABLER, super::Link::Held, w.ago(5)).await;
    let homeless = token(&homeless);
    let paths = ["igs/", "igs/x/members/", "learning-circles/", "learning-circles/x/members/"];
    for path in paths.map(at) {
        refused(&t.get(&path, Some(&plain)).await);
        not_linked(&t.get(&path, Some(&homeless)).await);
        for tok in [&enabler, &token(&mentor)] {
            assert_eq!(t.get(&path, Some(tok)).await.ok(), &json!({"data": [], "pagination": one_page(0)}), "{path}");
        }
        for method in ["POST", "PATCH", "DELETE"] {
            super::staff_kit::not_allowed(&t.json(method, &path, Some(&enabler), &json!({})).await, method);
        }
    }
    w.finish().await;
}

#[tokio::test]
async fn groups_list_the_colleges_learners_once_each() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "ai").await;
    let college = campus(&w, "c", "W3ZDAI").await;
    let other = campus(&w, "o", "W3ZDAIO").await;
    let (cl, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let web = group(&w, &cl, "g1", "W3ZD AI Web", "W3ZDAI1", "active").await;
    let ml = group(&w, &cl, "g2", "W3ZD AI ML", "W3ZDAI2", "active").await;
    let idle = group(&w, &cl, "g3", "W3ZD AI Idle", "W3ZDAI3", "active").await;
    let ann = w.member("W3ZD Ann", &college).await;
    w.link(&ann, &college, true, w.ago(4)).await;
    w.wallet(&ann, 40).await;
    w.at_level(&ann, 2).await;
    let bob = w.member("W3ZD Bob", &college).await;
    let out = w.member("W3ZD Out", &other).await;
    let gone = w.member("W3ZD Gone", &college).await;
    w.suspend(&gone).await;
    for f in [&ann, &bob, &out, &gone] {
        learn(&w, f, &web, "LEARNER", true).await;
    }
    learn(&w, &bob, &ml, "LEARNER", true).await;
    learn(&w, &ann, &ml, "LEARNER", false).await;
    learn(&w, &ann, &idle, "MENTOR", true).await;
    let row = |id: &str, name: &str, code: &str, n: i64| json!({"id": id, "name": name, "code": code, "campus_member_count": n, "cover_image": null, "icon_image": null});
    let res = t.get(&at("igs/"), Some(&tok)).await;
    let all = json!([row(&web, "W3ZD AI Web", "W3ZDAI1", 2), row(&ml, "W3ZD AI ML", "W3ZDAI2", 1)]);
    assert_eq!(res.ok(), &json!({"data": all, "pagination": one_page(2)}));
    let res = t.get(&at("igs/?search=ai2&sortBy=-member_count"), Some(&tok)).await;
    assert_eq!(res.ok()["data"], json!([row(&ml, "W3ZD AI ML", "W3ZDAI2", 1)]));
    let res = t.get(&at("igs/?sortBy=member_count"), Some(&tok)).await;
    assert_eq!(res.ok()["data"][0]["id"], json!(ml));
    let level = level_name(&w, 2).await;
    let res = t.get(&at(&format!("igs/{web}/members/")), Some(&tok)).await;
    let people = by_id(vec![
        (ann.id.clone(), person(&ann, "W3ZD Ann", 40, Some(&level))),
        (bob.id.clone(), person(&bob, "W3ZD Bob", 0, None)),
    ]);
    assert_eq!(res.ok(), &json!({"data": people, "pagination": one_page(2)}));
    let res = t.get(&at(&format!("igs/{web}/members/?search=bob")), Some(&tok)).await;
    assert_eq!(res.ok()["data"], json!([person(&bob, "W3ZD Bob", 0, None)]));
    let res = t.get(&at(&format!("igs/{web}/members/?sortBy=-karma")), Some(&tok)).await;
    assert_eq!(res.ok()["data"][0]["user_id"], json!(ann.id));
    assert_eq!(t.get(&at(&format!("igs/{ml}/members/")), Some(&tok)).await.ok()["data"].as_array().unwrap().len(), 1);
    let mentors = t.get(&at(&format!("igs/{idle}/members/")), Some(&tok)).await;
    assert_eq!(mentors.ok(), &json!({"data": [], "pagination": one_page(0)}));
    w.finish().await;
}

#[tokio::test]
async fn circles_count_members_and_meetings_each_on_their_own() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "ac").await;
    let college = campus(&w, "c", "W3ZDAC").await;
    let other = campus(&w, "o", "W3ZDACO").await;
    let (cl, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let ig = group(&w, &cl, "g", "W3ZD AC Group", "W3ZDAC1", "active").await;
    let busy = circle(&w, &cl, "lc1", "W3ZD Busy Circle", &college, &ig, w.ago(3)).await;
    let quiet = circle(&w, &cl, "lc2", "W3ZD Quiet Circle", &college, &ig, w.ago(2)).await;
    let theirs = circle(&w, &cl, "lc3", "W3ZD Their Circle", &other, &ig, w.ago(2)).await;
    let (ann, bob, cid) = (
        w.member("W3ZD Ann", &college).await,
        w.member("W3ZD Bob", &college).await,
        w.member("W3ZD Cid", &college).await,
    );
    in_circle(&w, &ann, &busy, Some(true)).await;
    in_circle(&w, &ann, &busy, Some(true)).await;
    in_circle(&w, &bob, &busy, Some(true)).await;
    in_circle(&w, &cid, &busy, None).await;
    in_circle(&w, &cid, &quiet, Some(false)).await;
    in_circle(&w, &cid, &theirs, Some(true)).await;
    let last = w.ago(1);
    for at in [w.ago(5), last, w.ago(2)] {
        meeting(&w, &cl, &busy, at).await;
    }
    let iso = |t: chrono::NaiveDateTime| platform::time::drf_datetime(t);
    let res = t.get(&at("learning-circles/"), Some(&tok)).await;
    let rows = json!([
        {"id": busy, "name": "W3ZD Busy Circle", "ig_name": "W3ZD AC Group", "member_count": 2, "meeting_count": 3,
         "last_meeting_time": iso(last)},
        {"id": quiet, "name": "W3ZD Quiet Circle", "ig_name": "W3ZD AC Group", "member_count": 0, "meeting_count": 0,
         "last_meeting_time": null},
    ]);
    assert_eq!(res.ok(), &json!({"data": rows, "pagination": one_page(2)}));
    let res = t.get(&at("learning-circles/?search=quiet"), Some(&tok)).await;
    assert_eq!(res.ok()["data"].as_array().unwrap().len(), 1);
    let res = t.get(&at("learning-circles/?sortBy=member_count"), Some(&tok)).await;
    assert_eq!(res.ok()["data"][0]["id"], json!(quiet));
    let res = t.get(&at(&format!("learning-circles/{busy}/members/")), Some(&tok)).await;
    let people = by_id(vec![
        (ann.id.clone(), person(&ann, "W3ZD Ann", 0, None)),
        (bob.id.clone(), person(&bob, "W3ZD Bob", 0, None)),
    ]);
    assert_eq!(res.ok(), &json!({"data": people, "pagination": one_page(2)}));
    let res = t.get(&at(&format!("learning-circles/{theirs}/members/")), Some(&tok)).await;
    assert_eq!(res.ok()["data"], json!([]));
    w.finish().await;
}

//! The member lists: `student-details/` and its file for staff, `<org_id>/leaderboard/` for any login with
//! staff fields for the college's staff only (B-Q3), and `students/<muid>/activity/`. Members only, once
//! each on their newest verified link (W3-CMP-9), with `user_id` (W3-CMP-3), ranks among the filters (the
//! list) or all members (the leaderboard), counts that skip inactive, mentor and unaccepted links, and the
//! file's bytes and record.

use campus::college::activity::{NO_STUDENT, NOT_HERE};
use campus::college::students::ROUTE;
use platform::time::{drf_datetime, py_str_datetime};
use serde_json::{Value, json};

use super::{Link, World, csv_lines, exports};
use crate::common::{Fixture, TestApp, token};

/// A member as the tests expect them.
struct Who {
    f: Fixture,
    name: &'static str,
    karma: Option<i64>,
    rank: Option<u64>,
    level: Option<String>,
    last: Option<i64>,
    year: Option<&'static str>,
    department: Option<&'static str>,
    alumni: bool,
    counts: (i64, i64),
}

struct Students {
    w: World,
    college: String,
    lead: Fixture,
    who: Vec<Who>,
    outsider: Fixture,
    other_lead: Fixture,
    refused: Vec<Fixture>,
    igs: (String, String),
}

async fn level_name(w: &World, order: i32) -> String {
    sqlx::query_scalar("SELECT name FROM level WHERE level_order = ? ORDER BY id LIMIT 1")
        .bind(order)
        .fetch_one(&w.pool)
        .await
        .unwrap()
}

/// Chitra: a member through two verified links, the older one an alumna's of 2020, the newer (the one the
/// pages read) of 2027.
async fn two_links(w: &mut World, college: &str) -> Fixture {
    let chitra = w.member("W3ZD Chitra", college).await;
    w.link(&chitra, college, true, w.ago(60)).await;
    sqlx::query(
        "UPDATE user_organization_link SET is_alumni = (created_at < ?), graduation_year = IF(created_at < ?, '2020', '2027')
          WHERE user_id = ?",
    )
    .bind(w.ago(45))
    .bind(w.ago(45))
    .bind(&chitra.id)
    .execute(&w.pool)
    .await
    .unwrap();
    chitra
}

/// Those the pages leave out: a suspended member and one with an unverified link to `college` (both with
/// more karma than anyone), a member of `other` and a campus lead of `other`.
async fn bystanders(w: &mut World, college: &str, other: &str) -> (Vec<Fixture>, Fixture, Fixture) {
    let gone = w.member("W3ZD Suspended", college).await;
    w.wallet(&gone, 900).await;
    w.suspend(&gone).await;
    let unverified = w.person("W3ZD Unverified").await;
    w.link(&unverified, college, false, w.ago(30)).await;
    w.wallet(&unverified, 800).await;
    let outsider = w.member("W3ZD Outsider", other).await;
    w.wallet(&outsider, 1000).await;
    let other_lead = w.member("W3ZD Other Lead", other).await;
    w.role(&other_lead, platform::permission::role::CAMPUS_LEAD, Link::Held, w.ago(5)).await;
    (vec![gone, unverified], outsider, other_lead)
}

async fn setup(t: &TestApp) -> Students {
    let mut w = World::new(&t.pool, "stu").await;
    let zone = w.zone("z", "W3ZD Student Zone").await;
    let district = w.district("d", "W3ZD Student District", &zone).await;
    let college = w.college("c", "W3ZDSTU", &district).await;
    let other = w.college("o", "W3ZDSTO", &district).await;
    let dept = w.department("dp", "W3ZD Mechanical").await;
    let coder = w.ig("g1", "W3ZD Student Coders", "ZSTU1", "coder").await;
    let maker = w.ig("g2", "W3ZD Student Makers", "ZSTU2", "maker").await;
    let lead = w.member("W3ZD Lead", &college).await;
    w.role(&lead, platform::permission::role::CAMPUS_LEAD, Link::Held, w.ago(5)).await;
    w.wallet(&lead, 50).await;
    let asha = w.member("W3ZD Asha", &college).await;
    w.wallet_at(&asha, 300, w.ago(1), w.ago(100)).await;
    w.at_level(&asha, 2).await;
    w.details(&asha, &college, Some(&dept), Some("2026"), false).await;
    w.ig_link(&asha, &coder, true, "LEARNER", w.ago(20)).await;
    let lc = w.circle("lc", "W3ZD Student Circle", &college, &coder, &asha, w.ago(9)).await;
    w.in_circle(&asha, &lc, false, true).await;
    let binu = w.member("W3ZD Binu", &college).await;
    w.wallet_at(&binu, 300, w.ago(2), w.ago(100)).await;
    w.at_level(&binu, 1).await;
    w.details(&binu, &college, None, Some("2025"), true).await;
    w.ig_link(&binu, &maker, true, "LEARNER", w.ago(20)).await;
    w.in_circle(&binu, &lc, false, false).await;
    let chitra = two_links(&mut w, &college).await;
    let (left, mentoring) = (
        w.ig("g3", "W3ZD Student Painters", "ZSTU3", "painter").await,
        w.ig("g4", "W3ZD Student Singers", "ZSTU4", "singer").await,
    );
    w.ig_link(&chitra, &left, false, "LEARNER", w.ago(20)).await;
    w.ig_link(&chitra, &mentoring, true, "MENTOR", w.ago(10)).await;
    let (refused, outsider, other_lead) = bystanders(&mut w, &college, &other).await;
    sqlx::query(
        "UPDATE wallet w JOIN `user` u ON u.id = w.user_id SET w.karma_last_updated_at = w.updated_at
          WHERE u.muid LIKE 'rs-tmp-w3zd-%'",
    )
    .execute(&t.pool)
    .await
    .unwrap();
    let (l1, l2) = (level_name(&w, 1).await, level_name(&w, 2).await);
    let who = vec![
        Who {
            f: asha,
            name: "W3ZD Asha",
            karma: Some(300),
            rank: Some(1),
            level: Some(l2),
            last: Some(1),
            year: Some("2026"),
            department: Some("W3ZD Mechanical"),
            alumni: false,
            counts: (1, 1),
        },
        Who {
            f: binu,
            name: "W3ZD Binu",
            karma: Some(300),
            rank: Some(2),
            level: Some(l1),
            last: Some(2),
            year: Some("2025"),
            department: None,
            alumni: true,
            counts: (1, 0),
        },
        Who {
            f: chitra,
            name: "W3ZD Chitra",
            karma: None,
            rank: None,
            level: None,
            last: None,
            year: Some("2027"),
            department: None,
            alumni: false,
            counts: (0, 0),
        },
        Who {
            f: lead.clone(),
            name: "W3ZD Lead",
            karma: Some(50),
            rank: Some(3),
            level: None,
            last: Some(1),
            year: None,
            department: None,
            alumni: false,
            counts: (0, 0),
        },
    ];
    Students { w, college, lead, who, outsider, other_lead, refused, igs: (coder, maker) }
}

impl Students {
    fn by(&self, name: &str) -> &Who {
        self.who.iter().find(|w| w.name.ends_with(name)).unwrap()
    }

    /// `who`'s row with `rank`; staff fields only for `staff`, `profile_pic` on the leaderboard.
    fn row(&self, who: &Who, rank: Option<u64>, staff: bool, board: bool) -> Value {
        let only = |v: Value| if staff { v } else { Value::Null };
        let mut row = json!({
            "user_id": who.f.id, "full_name": who.name, "muid": who.f.muid, "karma": who.karma, "rank": rank,
            "level": who.level,
            "join_date": only(json!(py_str_datetime(self.w.ago(30)))),
            "last_karma_gained": only(json!(who.last.map(|d| py_str_datetime(self.w.ago(d))))),
            "graduation_year": only(json!(who.year)), "department": only(json!(who.department)),
            "is_alumni": only(json!(who.alumni)), "ig_count": who.counts.0, "lc_count": who.counts.1,
        });
        if board {
            row["profile_pic"] = Value::Null;
        }
        row
    }

    async fn list(&self, t: &TestApp, query: &str) -> Value {
        let res = t.get(&format!("dashboard/campus/student-details/?{query}"), Some(&token(&self.lead))).await;
        res.ok()["data"].clone()
    }

    async fn board(&self, t: &TestApp, caller: &Fixture, query: &str) -> Value {
        let path = format!("dashboard/campus/{}/leaderboard/?{query}", self.college);
        t.get(&path, Some(&token(caller))).await.ok()["data"].clone()
    }

    /// `rows` as rows of the list: each member's own rank unless `ranks` says otherwise.
    fn rows(&self, names: &[&str], ranks: Option<&[Option<u64>]>, staff: bool, board: bool) -> Value {
        let rows: Vec<Value> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let who = self.by(n);
                self.row(who, ranks.map_or(who.rank, |r| r[i]), staff, board)
            })
            .collect();
        json!(rows)
    }
}

#[tokio::test]
async fn the_student_list_ranks_within_its_filters() {
    let Some(t) = TestApp::start().await else { return };
    let s = setup(&t).await;
    let all = s.rows(&["Asha", "Binu", "Chitra", "Lead"], None, true, false);
    assert_eq!(s.list(&t, "sortBy=full_name").await, all);
    assert_eq!(s.list(&t, "is_alumni=TRUE").await, s.rows(&["Binu"], Some(&[Some(1)]), true, false));
    let not_alumni = s.list(&t, "is_alumni=&sortBy=full_name").await;
    assert_eq!(not_alumni, s.rows(&["Asha", "Chitra", "Lead"], Some(&[Some(1), None, Some(2)]), true, false));
    let (coder, maker) = &s.igs;
    assert_eq!(s.list(&t, &format!("ig={coder}")).await, s.rows(&["Asha"], Some(&[Some(1)]), true, false));
    assert_eq!(s.list(&t, "category=maker").await, s.rows(&["Binu"], Some(&[Some(1)]), true, false));
    assert_eq!(s.list(&t, &format!("ig={coder}&category=maker")).await, json!([]));
    assert_eq!(
        s.list(&t, &format!("ig={maker}&category=maker")).await,
        s.rows(&["Binu"], Some(&[Some(1)]), true, false)
    );
    assert_eq!(s.list(&t, "search=Binu").await, s.rows(&["Binu"], None, true, false), "the search keeps ranks");
    let mut tied = [&s.by("Asha").f.id, &s.by("Binu").f.id];
    tied.sort();
    let names: Vec<&str> = tied.iter().map(|id| s.who.iter().find(|w| &&w.f.id == id).unwrap().name).collect();
    let by_karma = s.list(&t, "sortBy=-karma").await;
    let got: Vec<&str> = by_karma.as_array().unwrap().iter().map(|r| r["full_name"].as_str().unwrap()).collect();
    assert_eq!(got, [names[0], names[1], "W3ZD Lead", "W3ZD Chitra"]);
    s.w.tidy().await;
    s.w.finish().await;
}

fn line(row: &Value) -> String {
    let cells: Vec<String> = row
        .as_object()
        .unwrap()
        .iter()
        .skip(1)
        .map(|(_, v)| match v {
            Value::Null => String::new(),
            Value::Bool(b) => {
                if *b {
                    "True".into()
                } else {
                    "False".into()
                }
            }
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .collect();
    cells.join(",")
}

#[tokio::test]
async fn the_file_streams_kept_members_by_id_and_is_recorded() {
    let Some(t) = TestApp::start().await else { return };
    let s = setup(&t).await;
    let tok = token(&s.lead);
    let res = t.get("dashboard/campus/student-details/csv/", Some(&tok)).await;
    assert_eq!(res.status, 200);
    let lines = csv_lines(&res);
    assert_eq!(
        lines[0],
        "full_name,muid,karma,rank,level,join_date,last_karma_gained,graduation_year,department,is_alumni,ig_count,lc_count"
    );
    let mut by_id: Vec<&Who> = s.who.iter().collect();
    by_id.sort_by(|a, b| a.f.id.cmp(&b.f.id));
    let want: Vec<String> = by_id.iter().map(|w| line(&s.row(w, w.rank, true, false))).collect();
    assert_eq!(lines[1..], want[..]);
    let alumni = csv_lines(&t.get("dashboard/campus/student-details/csv/?is_alumni=true", Some(&tok)).await);
    assert_eq!(alumni[1..], [line(&s.row(s.by("Binu"), Some(1), true, false))]);
    let mut records = exports(&t.pool, &s.lead.id, ROUTE).await;
    records.sort_by_key(|r| r["rows"].as_i64()); // both in one second: their order is the random ids'
    let record = |rows: i64| json!({"rows": rows, "college": s.college, "entity_name": "user"});
    assert_eq!(records, [record(1), record(4)]);
    s.w.tidy().await;
    s.w.finish().await;
}

#[tokio::test]
async fn the_leaderboard_shows_staff_fields_to_the_colleges_staff_only() {
    let Some(t) = TestApp::start().await else { return };
    let s = setup(&t).await;
    let ranked = ["Asha", "Binu", "Lead", "Chitra"];
    for caller in [&s.outsider, &s.other_lead, &s.by("Asha").f] {
        assert_eq!(s.board(&t, caller, "").await, s.rows(&ranked, None, false, true));
        for ignored in ["pass_out_year=2026", "is_alumni=true", "sortBy=-join_date", "sortBy=graduation_year"] {
            assert_eq!(s.board(&t, caller, ignored).await, s.rows(&ranked, None, false, true), "{ignored}");
        }
        assert_eq!(s.board(&t, caller, "category=maker").await, s.rows(&["Binu"], None, false, true));
        let muid = &s.by("Chitra").f.muid;
        assert_eq!(s.board(&t, caller, &format!("search={muid}")).await, s.rows(&["Chitra"], None, false, true));
    }
    assert_eq!(s.board(&t, &s.lead, "").await, s.rows(&ranked, None, true, true));
    assert_eq!(s.board(&t, &s.lead, "pass_out_year=2025").await, s.rows(&["Binu"], None, true, true));
    assert_eq!(s.board(&t, &s.lead, "is_alumni=true").await, s.rows(&["Binu"], None, true, true));
    assert_eq!(
        s.board(&t, &s.lead, "pass_out_year=&is_alumni=&ig_id=&category=").await,
        s.rows(&ranked, None, true, true)
    );
    let (coder, _) = &s.igs;
    assert_eq!(s.board(&t, &s.lead, &format!("ig_id={coder}")).await, s.rows(&["Asha"], None, true, true));
    let by_year = s.board(&t, &s.lead, "sortBy=-graduation_year").await;
    let years: Vec<&Value> = by_year.as_array().unwrap().iter().map(|r| &r["graduation_year"]).collect();
    assert_eq!(years, [&json!("2027"), &json!("2026"), &json!("2025"), &Value::Null]);
    s.w.tidy().await;
    s.w.finish().await;
}

#[tokio::test]
async fn the_activity_of_a_member_newest_first() {
    let Some(t) = TestApp::start().await else { return };
    let s = setup(&t).await;
    let asha = &s.by("Asha").f;
    s.w.log(asha, true, s.w.ago(5)).await;
    s.w.log(asha, false, s.w.ago(4)).await;
    s.w.pending_log(asha, s.w.ago(3)).await;
    let (title, ig): (String, Option<String>) = sqlx::query_as(
        "SELECT t.title, ig.name FROM task_list t LEFT JOIN interest_group ig ON ig.id = t.ig_id WHERE t.id = ?",
    )
    .bind(&s.w.task)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM karma_activity_log WHERE user_id = ? ORDER BY created_at DESC")
            .bind(&asha.id)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    let want: Vec<Value> = ids
        .iter()
        .zip([("Pending", 3), ("Rejected", 4), ("Approved", 5)])
        .map(|(id, (status, days))| {
            let mut e = json!({"id": id, "task_name": title});
            if let Some(ig) = &ig {
                e["ig_name"] = json!(ig);
            }
            e["karma"] = json!(10);
            e["status"] = json!(status);
            e["created_at"] = json!(drf_datetime(s.w.ago(days)));
            e
        })
        .collect();
    let tok = token(&s.lead);
    let path = |muid: &str, q: &str| format!("dashboard/campus/students/{muid}/activity/?{q}");
    let res = t.get(&path(&asha.muid, ""), Some(&tok)).await;
    assert_eq!(res.ok()["data"], json!(want));
    let found = t.get(&path(&asha.muid, &format!("search={}", urlencoding(&title))), Some(&tok)).await;
    assert_eq!(found.ok()["data"].as_array().unwrap().len(), 3);
    let none = t.get(&path(&asha.muid, "search=w3zd-nothing-here"), Some(&tok)).await;
    assert_eq!(none.ok()["data"], json!([]));
    t.get(&path("rs-tmp-w3zd-nobody@mulearn", ""), Some(&tok)).await.assert_bad(NO_STUDENT);
    for f in s.refused.iter().chain([&s.outsider]) {
        t.get(&path(&f.muid, ""), Some(&tok)).await.assert_bad(NOT_HERE);
    }
    s.w.tidy().await;
    s.w.finish().await;
}

/// `text` for a query string.
fn urlencoding(text: &str) -> String {
    form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

//! The college pages: `campus-details/` for staff, the public `<org_id>/` page and `<org_id>/karma-by-cluster/`
//! for any login, the level and week charts and the campus list: exact bodies over members only, held
//! office links only (W3-CMP-8), active meaning karma in 30 days (W3-CMP-10).

use chrono::{Duration, Utc};
use serde_json::{Value, json};

use super::{Link, World};
use crate::common::{Fixture, TestApp, token};

/// A college with a lead, a Lead Enabler, an execom holder, a pending lead request, a plain member, a
/// suspended member and a member of another college.
struct Pages {
    w: World,
    college: String,
    lead: Fixture,
    enabler: Fixture,
    execom: Fixture,
    plain: Fixture,
    outsider: Fixture,
    socials: [String; 2],
}

const EXECOM: &str = "W3ZDP CampusIGLead";

async fn setup(t: &TestApp) -> Pages {
    let mut w = World::new(&t.pool, "pag").await;
    let zone = w.zone("z", "W3ZD Page Zone").await;
    let district = w.district("d", "W3ZD Page District", &zone).await;
    let college = w.college("c", "W3ZDPAG", &district).await;
    let other = w.college("o", "W3ZDPAO", &district).await;
    w.college_level(&college, 3).await;
    sqlx::query("UPDATE organization SET cached_member_count = 5, cached_total_karma = 2000000000 WHERE id = ?")
        .bind(&college)
        .execute(&t.pool)
        .await
        .unwrap();
    let coder = w.ig("g1", "W3ZD Page Coders", "ZPAG1", "coder").await;
    let maker = w.ig("g2", "W3ZD Page Makers", "ZPAG2", "maker").await;
    let lead = w.member("W3ZD Lead", &college).await;
    w.role(&lead, platform::permission::role::CAMPUS_LEAD, Link::Held, w.ago(20)).await;
    w.wallet(&lead, 300).await;
    w.at_level(&lead, 2).await;
    w.ig_link(&lead, &coder, false, "LEARNER", w.ago(50)).await;
    let enabler = w.member("W3ZD Enabler", &college).await;
    w.role(&enabler, platform::permission::role::LEAD_ENABLER, Link::Held, w.ago(20)).await;
    w.wallet(&enabler, 200).await;
    w.at_level(&enabler, 1).await;
    w.log(&enabler, true, w.ago(40)).await;
    w.ig_link(&enabler, &maker, true, "LEARNER", w.ago(30)).await;
    let execom = w.member("W3ZD Execom", &college).await;
    w.role(&execom, EXECOM, Link::Held, w.ago(10)).await;
    sqlx::query("UPDATE role SET is_execom_role = 1 WHERE title = ?").bind(EXECOM).execute(&t.pool).await.unwrap();
    let pending = w.member("W3ZD Pending Lead", &college).await;
    w.role(&pending, platform::permission::role::CAMPUS_LEAD, Link::Pending, w.ago(30)).await;
    w.role(&pending, EXECOM, Link::Revoked, w.ago(30)).await;
    let plain = w.member("W3ZD Plain", &college).await;
    w.wallet(&plain, 100).await;
    w.at_level(&plain, 2).await;
    w.log(&plain, true, w.ago(3)).await;
    w.log(&plain, true, w.ago(20)).await;
    w.log(&plain, false, w.ago(2)).await;
    w.ig_link(&plain, &coder, true, "LEARNER", w.ago(30)).await;
    w.ig_link(&plain, &maker, true, "LEARNER", w.ago(10)).await;
    let gone = w.member("W3ZD Suspended", &college).await;
    w.wallet(&gone, 900).await;
    w.ig_link(&gone, &coder, true, "LEARNER", w.ago(30)).await;
    w.log(&gone, true, w.ago(1)).await;
    w.suspend(&gone).await;
    let outsider = w.member("W3ZD Outsider", &other).await;
    w.wallet(&outsider, 5000).await;
    w.ig_link(&outsider, &coder, true, "LEARNER", w.ago(30)).await;
    w.log(&outsider, true, w.ago(1)).await;
    w.chapter("ch1", &college, &coder, Some(&lead), true, w.ago(10)).await;
    w.chapter("ch2", &college, &maker, None, false, w.ago(9)).await;
    let late = w.social("s1", &college, "instagram", "https://instagram.test/w3zd", w.ago(2)).await;
    let early = w.social("s2", &college, "linkedin", "https://linkedin.test/w3zd", w.ago(5)).await;
    Pages { w, college, lead, enabler, execom, plain, outsider, socials: [early, late] }
}

impl Pages {
    fn socials(&self) -> Value {
        json!([
            {"id": self.socials[0], "platform": "linkedin", "url": "https://linkedin.test/w3zd"},
            {"id": self.socials[1], "platform": "instagram", "url": "https://instagram.test/w3zd"},
        ])
    }

    fn head(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("org_id", json!(self.college)),
            ("college_name", json!("W3ZD W3ZDPAG")),
            ("campus_code", json!("W3ZDPAG")),
            ("campus_zone", json!("W3ZD Page Zone")),
        ]
    }

    /// The role link ids of `who` with `title`, oldest first.
    async fn links(&self, who: &Fixture, title: &str) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT rl.id FROM user_role_link rl JOIN role r ON r.id = rl.role_id
              WHERE rl.user_id = ? AND r.title = ? ORDER BY rl.id",
        )
        .bind(&who.id)
        .bind(title)
        .fetch_all(&self.w.pool)
        .await
        .unwrap()
    }
}

fn object(pairs: Vec<(&'static str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

#[tokio::test]
async fn the_details_page_reads_members_and_held_offices() {
    let Some(t) = TestApp::start().await else { return };
    let p = setup(&t).await;
    let res = t.get("dashboard/campus/campus-details/", Some(&token(&p.lead))).await;
    let mut want = p.head();
    want.extend([
        ("campus_level", json!(3)),
        ("total_karma", json!(600)),
        ("total_members", json!(5)),
        ("active_members", json!(1)),
        ("rank", json!(1)),
        ("lead", json!({"campus_lead": "W3ZD Lead", "enabler": "W3ZD Enabler"})),
        ("karma_last_7_days", json!(10)),
        ("karma_last_30_days", json!(20)),
        ("active_ig_count", json!(1)),
        ("social_links", p.socials()),
    ]);
    let want = object(want);
    assert_eq!(res.ok(), &want);
    assert_eq!(keys(res.ok()), keys(&want));
    p.w.tidy().await;
    p.w.finish().await;
}

#[tokio::test]
async fn the_public_page_shows_names_karma_and_held_offices() {
    let Some(t) = TestApp::start().await else { return };
    let p = setup(&t).await;
    let (cl, le) = (platform::permission::role::CAMPUS_LEAD, platform::permission::role::LEAD_ENABLER);
    let flagged: Vec<String> =
        sqlx::query_scalar("SELECT title FROM role WHERE title IN (?, ?) AND is_execom_role = 1")
            .bind(cl)
            .bind(le)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    let person = |f: &Fixture, name: &str| json!({"user_id": f.id, "full_name": name, "muid": f.muid});
    let entry = |f: &Fixture, name: &str, id: &str, title: &str, ig: Option<&str>| json!({"id": id, "user_id": f.id, "full_name": name, "muid": f.muid, "profile_pic": null, "role_title": title, "ig_name": ig});
    let execom_link = p.links(&p.execom, EXECOM).await.remove(0);
    let mut execom = vec![(execom_link.clone(), entry(&p.execom, "W3ZD Execom", &execom_link, EXECOM, Some("W3ZDP")))];
    for (who, name, title) in [(&p.lead, "W3ZD Lead", cl), (&p.enabler, "W3ZD Enabler", le)] {
        if flagged.iter().any(|f| f.eq_ignore_ascii_case(title)) {
            let link = p.links(who, title).await.remove(0);
            execom.push((link.clone(), entry(who, name, &link, title, None)));
        }
    }
    execom.sort_by(|a, b| a.0.cmp(&b.0));
    let mut lead = person(&p.lead, "W3ZD Lead");
    lead["profile_pic"] = Value::Null;
    lead["role"] = json!(platform::permission::role::CAMPUS_LEAD);
    let top = [(&p.lead, "W3ZD Lead", 300), (&p.enabler, "W3ZD Enabler", 200), (&p.plain, "W3ZD Plain", 100)];
    let top: Vec<Value> = top
        .iter()
        .zip(1..)
        .map(|((f, name, karma), rank): (&(&Fixture, &str, i64), i64)| {
            json!({"rank": rank, "user_id": f.id, "full_name": name, "muid": f.muid, "profile_pic": null, "karma": karma})
        })
        .collect();
    let clusters = json!({
        "coder": {"total_karma": 100, "member_count": 1},
        "maker": {"total_karma": 200, "member_count": 1},
        "unclustered": {"total_karma": 300, "member_count": 3},
    });
    let mut want = p.head();
    want.extend([
        ("total_karma", json!(600)),
        ("total_members", json!(5)),
        ("active_members", json!(1)),
        ("rank", json!(1)),
        ("social_links", p.socials()),
        ("campus_lead", lead),
        ("execom", Value::Array(execom.into_iter().map(|(_, v)| v).collect())),
        ("top_10_campus_leaderboard", json!(top)),
        (
            "active_ig_chapters",
            json!([{"ig_chapter_id": p.w.id("ch1"), "ig_name": "W3ZD Page Coders", "ig_code": "ZPAG1",
                    "lead": person(&p.lead, "W3ZD Lead"), "member_count": 1}]),
        ),
        ("karma_by_cluster", clusters.clone()),
    ]);
    let want = object(want);
    let res = t.get(&format!("dashboard/campus/{}/", p.college), Some(&token(&p.outsider))).await;
    assert_eq!(res.ok(), &want);
    assert_eq!(keys(res.ok()), keys(&want));
    let res = t.get(&format!("dashboard/campus/{}/karma-by-cluster/", p.college), Some(&token(&p.outsider))).await;
    assert_eq!(res.ok(), &clusters);
    assert_eq!(keys(res.ok()), ["coder", "maker", "unclustered"]);
    p.w.tidy().await;
    p.w.finish().await;
}

#[tokio::test]
async fn the_charts_count_members_by_level_and_day() {
    let Some(t) = TestApp::start().await else { return };
    let p = setup(&t).await;
    p.w.log(&p.plain, true, p.w.now).await;
    let orders: Vec<i32> =
        sqlx::query_scalar("SELECT level_order FROM level ORDER BY level_order, id").fetch_all(&t.pool).await.unwrap();
    let levels: Vec<Value> =
        orders.iter().map(|o| json!({"level": o, "students": match o { 1 => 1, 2 => 2, _ => 0 }})).collect();
    let own = t.get("dashboard/campus/student-level/", Some(&token(&p.plain))).await;
    assert_eq!(own.ok(), &json!(levels));
    let any = t.get(&format!("dashboard/campus/student-level/{}/", p.college), Some(&token(&p.outsider))).await;
    assert_eq!(any.ok(), &json!(levels));
    let today = Utc::now().date_naive();
    let mut week = vec![("college_name".to_owned(), json!("W3ZD W3ZDPAG"))];
    for day in (0..7).map(|i| today - Duration::days(i)) {
        let karma = [p.w.now, p.w.ago(3)].iter().filter(|at| at.date() == day).count() * 10;
        week.push((day.to_string(), json!(karma)));
    }
    let week = Value::Object(week.into_iter().collect());
    let own = t.get("dashboard/campus/weekly-karma/", Some(&token(&p.plain))).await;
    assert_eq!((own.ok(), keys(own.ok())), (&week, keys(&week)));
    let any = t.get(&format!("dashboard/campus/weekly-karma/{}/", p.college), Some(&token(&p.outsider))).await;
    assert_eq!(any.ok(), &week);
    p.w.tidy().await;
    p.w.finish().await;
}

#[tokio::test]
async fn the_campus_list_pages_colleges_only() {
    let Some(t) = TestApp::start().await else { return };
    let p = setup(&t).await;
    p.w.org("k", "W3ZD W3ZDPAK", "W3ZDPAK", "Community", None).await;
    let tok = token(&p.plain);
    let res = t.get("dashboard/campus/campus-list/?search=W3ZDPA&sortBy=-code", Some(&tok)).await;
    let rows = &res.ok()["data"];
    assert_eq!(
        rows,
        &json!([
            {"id": p.w.id("o"), "title": "W3ZD W3ZDPAO", "code": "W3ZDPAO"},
            {"id": p.college, "title": "W3ZD W3ZDPAG", "code": "W3ZDPAG"},
        ])
    );
    assert_eq!(res.ok()["pagination"]["count"], 2);
    p.w.tidy().await;
    p.w.finish().await;
}

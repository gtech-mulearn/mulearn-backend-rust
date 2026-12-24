//! The campus home (`home-summary/`, `member-funnel/`, `circle-health/`, `recent-activity/`): exact bodies
//! over members only, the period's cards with real deltas and rank (W3-CMP-10), circle health by meetings,
//! and the activity limit (W3-CMP-11).

use platform::time::py_isoformat_utc;
use serde_json::{Value, json};

use super::World;
use crate::common::{Fixture, TestApp, token};

/// A college with four members, a pending link, a suspended member, three circles and a circle elsewhere.
struct Home {
    w: World,
    college: String,
    asha: Fixture,
    binu: Fixture,
    ig_name: String,
    circles: [String; 3],
}

async fn setup(t: &TestApp) -> Home {
    let mut w = World::new(&t.pool, "hom").await;
    let zone = w.zone("z", "W3ZD Home Zone").await;
    let district = w.district("d", "W3ZD Home District", &zone).await;
    let college = w.college("c", "W3ZDHOM", &district).await;
    let other = w.college("o", "W3ZDHOO", &district).await;
    sqlx::query("UPDATE organization SET cached_member_count = 4, cached_total_karma = 2000000000 WHERE id = ?")
        .bind(&college)
        .execute(&t.pool)
        .await
        .unwrap();
    let ig = w.ig("g", "W3ZD Home Group", "ZHOMG", "coder").await;
    let asha = w.member("W3ZD Asha", &college).await;
    w.wallet(&asha, 100).await;
    w.at_level(&asha, 2).await;
    w.log(&asha, true, w.ago(3)).await;
    let binu = w.member("W3ZD Binu", &college).await;
    w.wallet(&binu, 50).await;
    w.at_level(&binu, 1).await;
    w.log(&binu, true, w.ago(40)).await;
    let late = w.member("W3ZD Late", &college).await;
    w.log(&late, true, w.ago(50)).await;
    w.log(&late, false, w.ago(2)).await;
    let pending = w.person("W3ZD Pending").await;
    w.link(&pending, &college, false, w.ago(1)).await;
    let gone = w.member("W3ZD Suspended", &college).await;
    w.wallet(&gone, 1000).await;
    w.log(&gone, true, w.ago(1)).await;
    w.suspend(&gone).await;
    let away = w.member("W3ZD Away", &other).await;
    w.log(&away, true, w.ago(1)).await;
    let lc1 = w.circle("lc1", "W3ZD Rust", &college, &ig, &asha, w.ago(10)).await;
    w.in_circle(&asha, &lc1, true, true).await;
    w.in_circle(&binu, &lc1, false, true).await;
    w.in_circle(&late, &lc1, false, false).await;
    for days in [5, 20, 40] {
        w.meeting(&lc1, w.ago(days)).await;
    }
    let lc2 = w.circle("lc2", "W3ZD Go", &college, &ig, &binu, w.ago(5)).await;
    w.meeting(&lc2, w.ago(2)).await;
    let lc3 = w.circle("lc3", "W3ZD Zig", &college, &ig, &asha, w.ago(1)).await;
    let elsewhere = w.circle("lc4", "W3ZD Elsewhere", &other, &ig, &away, w.ago(1)).await;
    w.in_circle(&gone, &elsewhere, true, true).await;
    Home { w, college, asha, binu, ig_name: "W3ZD Home Group".into(), circles: [lc1, lc2, lc3] }
}

impl Home {
    fn health(&self) -> Value {
        let [lc1, lc2, lc3] = &self.circles;
        let ig = self.w.id("g");
        json!([
            {"circle_id": lc1, "circle_name": "W3ZD Rust", "ig_id": ig, "ig_name": self.ig_name, "member_count": 2,
             "sessions_per_month": 2, "last_session_at": py_isoformat_utc(self.w.ago(5)), "status": "active"},
            {"circle_id": lc2, "circle_name": "W3ZD Go", "ig_id": ig, "ig_name": self.ig_name, "member_count": 0,
             "sessions_per_month": 1, "last_session_at": py_isoformat_utc(self.w.ago(2)), "status": "slow"},
            {"circle_id": lc3, "circle_name": "W3ZD Zig", "ig_id": ig, "ig_name": self.ig_name, "member_count": 0,
             "sessions_per_month": 0, "last_session_at": null, "status": "inactive"},
        ])
    }

    fn activity(&self) -> Vec<Value> {
        let [lc1, lc2, lc3] = &self.circles;
        [
            (lc3, "W3ZD Zig", &self.asha, "W3ZD Asha", 1),
            (lc2, "W3ZD Go", &self.binu, "W3ZD Binu", 5),
            (lc1, "W3ZD Rust", &self.asha, "W3ZD Asha", 10),
        ]
        .map(|(id, title, who, name, days)| {
            json!({
                "id": id, "type": "circle_created", "title": format!("{title} created"),
                "description": format!("{title} was created"), "created_at": py_isoformat_utc(self.w.ago(days)),
                "actor": {"id": who.id, "full_name": name, "muid": who.muid, "profile_pic": null},
                "metadata": {"circle_id": id, "circle_name": title},
            })
        })
        .into()
    }
}

fn funnel() -> Value {
    let stage = |key: &str, label: &str, count: i64, pct: f64| json!({"key": key, "label": label, "count": count, "percentage": pct});
    json!({"max": 4, "stages": [
        stage("registered", "Registered", 4, 100.0),
        stage("onboarded", "Onboarded", 3, 75.0),
        stage("active", "Active", 1, 25.0),
        stage("level_2_plus", "Level 2+", 1, 25.0),
        stage("circle_lead", "Circle Lead", 1, 25.0),
    ]})
}

fn cards(period: &str, active_delta: i64, active_type: &str) -> Value {
    json!([
        {"key": "active_members", "label": "Active members", "value": 1, "delta": active_delta, "delta_type": active_type, "period": period},
        {"key": "total_karma", "label": "Karma", "value": 150, "delta": 10, "delta_type": "increase", "period": period},
        {"key": "active_circles", "label": "Circles", "value": 3, "delta": 0, "delta_type": "neutral", "period": period},
        {"key": "rank", "label": "Campus rank", "value": 1, "delta": 0, "delta_type": "neutral", "period": period},
    ])
}

#[tokio::test]
async fn the_summary_counts_members_over_the_period() {
    let Some(t) = TestApp::start().await else { return };
    let h = setup(&t).await;
    let tok = token(&h.binu);
    let res = t.get("dashboard/campus/home-summary/", Some(&tok)).await;
    assert_eq!(res.general(), Some("Campus dashboard summary fetched successfully"));
    let mut recent = h.activity();
    recent.truncate(10);
    let expected = json!({
        "campus": {"org_id": h.college, "college_name": "W3ZD W3ZDHOM", "campus_code": "W3ZDHOM", "campus_zone": "W3ZD Home Zone"},
        "stat_cards": cards("30d", -1, "decrease"),
        "member_funnel": funnel(),
        "circle_health": h.health(),
        "recent_activity": recent,
    });
    assert_eq!(res.ok(), &expected);
    let keys: Vec<&String> = res.ok().as_object().unwrap().keys().collect();
    assert_eq!(keys, ["campus", "stat_cards", "member_funnel", "circle_health", "recent_activity"]);
    let week = t.get("dashboard/campus/home-summary/?period=7d", Some(&tok)).await;
    assert_eq!(week.ok()["stat_cards"], cards("7d", 1, "increase"));
    let odd = t.get("dashboard/campus/home-summary/?period=1y", Some(&tok)).await;
    assert_eq!(odd.ok()["stat_cards"], cards("30d", -1, "decrease"));
    h.w.finish().await;
}

#[tokio::test]
async fn the_funnel_health_and_activity_stand_alone() {
    let Some(t) = TestApp::start().await else { return };
    let h = setup(&t).await;
    let tok = token(&h.asha);
    let res = t.get("dashboard/campus/member-funnel/", Some(&tok)).await;
    assert_eq!((res.general(), res.ok()), (Some("Campus member funnel fetched successfully"), &funnel()));
    let res = t.get("dashboard/campus/circle-health/", Some(&tok)).await;
    assert_eq!(
        (res.general(), res.ok()),
        (Some("Campus circle health fetched successfully"), &json!({"data": h.health()}))
    );
    let short = t.get("dashboard/campus/circle-health/?period=7d", Some(&tok)).await;
    let sessions: Vec<&Value> =
        short.ok()["data"].as_array().unwrap().iter().map(|c| &c["sessions_per_month"]).collect();
    assert_eq!(sessions, [&json!(1), &json!(1), &json!(0)]);
    let res = t.get("dashboard/campus/recent-activity/", Some(&tok)).await;
    assert_eq!(res.general(), Some("Campus recent activity fetched successfully"));
    assert_eq!(res.ok(), &json!({"data": h.activity()}));
    let two = t.get("dashboard/campus/recent-activity/?limit=2", Some(&tok)).await;
    assert_eq!(two.ok()["data"], json!(h.activity()[..2]));
    for low in ["0", "-3"] {
        let one = t.get(&format!("dashboard/campus/recent-activity/?limit={low}"), Some(&tok)).await;
        assert_eq!(one.ok()["data"], json!(h.activity()[..1]), "limit={low}");
    }
    for bad in ["ten", "", "2.5"] {
        let res = t.get(&format!("dashboard/campus/recent-activity/?limit={bad}"), Some(&tok)).await;
        res.assert_bad(campus::college::circles::BAD_LIMIT);
    }
    h.w.finish().await;
}

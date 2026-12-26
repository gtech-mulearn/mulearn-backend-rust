//! The announcement list's `search`, `status` and `source` filters (Django
//! PR #3538): each source filter finds exactly the rows the list labels
//! with that source, the seed's included.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::Team;
use crate::notify_feed::hex_id;

const PATH: &str = "notification/broadcast/list/all/";

/// `(title, notif_type, target_type, hours until it expires)`; the label
/// each gets is in the last column. Two rows differ from a known source
/// only in letter case: the collation ignores case, the label does not.
const ROWS: [(&str, Option<&str>, &str, i64, &str); 11] = [
    ("NTF Hackathon tonight", Some("ADMIN_BROADCAST"), "global", 24, "team"),
    ("NTF Old team note", None, "global", -24, "team"),
    ("NTF Circle meets", Some("LC_MEETING_SOON"), "campus", 24, "learning_circle"),
    ("NTF Campus circle", None, "campus", 24, "learning_circle"),
    ("NTF Event soon", Some("EVENT_STARTING"), "event_interest", -1, "event"),
    ("NTF IG project", None, "interest_group", 24, "project"),
    ("NTF Karma landed", Some("KARMA_AWARDED"), "global", 24, "system"),
    ("NTF Chapter note", None, "campus_ig", 24, "system"),
    ("NTF lower circle", Some("lc_meeting"), "campus", 24, "system"),
    ("NTF lower admin", Some("admin_broadcast"), "global", 24, "system"),
    ("NTF 50% off_sale", Some("EVENTS"), "global", 24, "system"),
];

async fn drop_rows(team: &Team) {
    crate::common::drop_broadcasts(&team.t.pool, "b.category = 'NTF'", &[]).await;
}

/// The list's rows for `query`, unpaged; the paged count must agree.
async fn listed(team: &Team, query: &str) -> Vec<Value> {
    let rows = team.holder("GET", &format!("{PATH}?{query}"), &json!({})).await.ok().as_array().unwrap().clone();
    let paged = team.holder("GET", &format!("{PATH}?{query}&page=1&page_size=1"), &json!({})).await;
    assert_eq!(paged.ok()["count"], json!(rows.len()), "{query}: the count is filtered too");
    rows
}

/// The titles of this test's rows among `rows`.
fn ours(rows: &[Value]) -> BTreeSet<String> {
    rows.iter().filter_map(|r| r["title"].as_str()).filter(|t| t.starts_with("NTF ")).map(str::to_owned).collect()
}

fn titles(pick: impl Fn(&(&str, Option<&str>, &str, i64, &str)) -> bool) -> BTreeSet<String> {
    ROWS.iter().filter(|r| pick(r)).map(|r| r.0.to_owned()).collect()
}

#[tokio::test]
async fn filters_narrow_the_list_and_its_count() {
    let Some(team) = Team::start(6).await else { return };
    drop_rows(&team).await;
    for (i, (title, notif_type, target_type, hours, _)) in ROWS.iter().enumerate() {
        sqlx::query(
            "INSERT INTO broadcast_notification (id, title, description, target_type, created_by, created_at,
                 expires_at, notif_type, category)
             VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP() - INTERVAL ? MINUTE, UTC_TIMESTAMP() + INTERVAL ? HOUR, ?, 'NTF')",
        )
        .bind(hex_id())
        .bind(title)
        .bind(format!("Message {i}"))
        .bind(target_type)
        .bind(&team.admin.id)
        .bind(i64::try_from(i).unwrap())
        .bind(hours)
        .bind(notif_type)
        .execute(&team.t.pool)
        .await
        .unwrap();
    }
    for source in ["team", "learning_circle", "event", "project", "system"] {
        let rows = listed(&team, &format!("source={source}")).await;
        assert!(rows.iter().all(|r| r["source"] == json!(source)), "{source}: every row carries its label");
        assert_eq!(ours(&rows), titles(|r| r.4 == source), "{source}");
    }
    assert_eq!(ours(&listed(&team, "search=%20hackathon%20").await), titles(|r| r.0.contains("Hackathon")));
    assert_eq!(ours(&listed(&team, "search=MESSAGE%202").await), titles(|r| r.0 == "NTF Circle meets"), "description");
    assert_eq!(ours(&listed(&team, "search=50%25").await), titles(|r| r.0.contains('%')));
    assert!(ours(&listed(&team, "search=%25_").await).is_empty(), "% and _ are matched as typed");
    assert_eq!(ours(&listed(&team, "status=expired").await), titles(|r| r.3 < 0));
    let live = listed(&team, "status=live").await;
    assert_eq!(ours(&live), titles(|r| r.3 > 0));
    let combined = listed(&team, "status=live&source=team&search=ntf").await;
    assert_eq!(ours(&combined), titles(|r| r.0 == "NTF Hackathon tonight"));
    assert_eq!(listed(&team, "status=&source=%20").await.len(), listed(&team, "").await.len(), "blank: no filter");

    for (query, message) in [
        ("status=soon", "status must be live or expired"),
        ("source=everyone", "source must be one of team, learning_circle, event, project, system"),
        ("status=soon&source=everyone&page=1", "status must be live or expired"),
    ] {
        team.holder("GET", &format!("{PATH}?{query}"), &json!({})).await.assert_bad(message);
    }
    let page =
        team.holder("GET", &format!("{PATH}?source=event&search=NTF%20Event&page=1&page_size=50"), &json!({})).await;
    let page = page.ok();
    assert_eq!((&page["count"], &page["results"][0]["title"]), (&json!(1), &json!("NTF Event soon")));
    drop_rows(&team).await;
}

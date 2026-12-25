//! The public reads: lists and single records, with or without a token.

use axum::http::StatusCode;
use chrono::{Duration, Utc};
use serde_json::{Value, json};

use super::{Crew, MC, mark};

/// The `field` of every row of a list answer.
fn column<'a>(res: &'a Value, field: &str) -> Vec<&'a str> {
    res["data"].as_array().unwrap().iter().map(|r| r[field].as_str().unwrap()).collect()
}

#[tokio::test]
async fn lists_are_public_newest_first_and_filter_by_status_zone_and_search() {
    let Some(c) = Crew::start(&[], &[&[]]).await else { return };
    let m = mark();
    let today = Utc::now().date_naive();
    let past = c.record(0, "salt_mango_tree", &format!("{m} past"), today - Duration::days(3)).await;
    let now = c.record(0, "salt_mango_tree", &format!("{m} now"), today).await;
    let next = c.record(0, "salt_mango_tree", &format!("{m} next"), today + Duration::days(3)).await;
    sqlx::query("UPDATE media_content SET zone = 'NORTH' WHERE id = ?").bind(&next).execute(c.pool()).await.unwrap();
    // Another show's record with the mark never shows in this one.
    c.record(0, "inspiration_station", &format!("{m} other show"), today).await;

    let path = format!("{MC}/salt-mango-tree/?search={m}");
    let anonymous = c.t.get(&path, None).await;
    let page = anonymous.ok();
    assert_eq!(column(page, "id"), [next.as_str(), &now, &past], "newest date first");
    assert_eq!(column(page, "status"), ["upcoming", "ongoing", "completed"]);
    assert_eq!(page["pagination"]["count"], 3);
    let row = &page["data"][2];
    let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
    let want =
        ["id", "topic", "campus", "zone", "date", "time", "description", "link", "status", "created_at", "updated_at"];
    assert_eq!(keys, want, "the episode serializer's fields, in order");
    assert_eq!((row["topic"].as_str(), row["time"].as_str()), (Some(format!("{m} past").as_str()), Some("10:00:00")));
    // A token is never read: a bad one changes nothing.
    assert_eq!(c.t.get(&path, Some("not-a-token")).await.ok(), page);
    assert_eq!(c.t.get(&path, c.tok(0)).await.ok(), page);

    let only = |q: &str| format!("{path}&{q}");
    assert_eq!(column(c.t.get(&only("status=Upcoming,ongoing"), None).await.ok(), "id"), [next.as_str(), &now]);
    assert_eq!(column(c.t.get(&only("status=completed&status=x"), None).await.ok(), "id"), [past.as_str()]);
    assert_eq!(column(c.t.get(&only("zone=NORTH"), None).await.ok(), "id"), [next.as_str()]);
    assert_eq!(column(c.t.get(&only("sortBy=date"), None).await.ok(), "id"), [past.as_str(), &now, &next]);
    let second = c.t.get(&only("perPage=1&pageIndex=2"), None).await;
    assert_eq!(column(second.ok(), "id"), [now.as_str()]);
    assert_eq!(second.ok()["pagination"]["totalPages"], 3);
    c.finish().await;
}

#[tokio::test]
async fn equal_dates_keep_one_order_and_office_hours_ignore_zone() {
    let Some(c) = Crew::start(&[], &[&[]]).await else { return };
    let m = mark();
    let day = Utc::now().date_naive() + Duration::days(9);
    let mut ids = Vec::new();
    for n in 0..3 {
        let id = c.record(0, "office_hours", &format!("{m} {n}"), day).await;
        sqlx::query("UPDATE media_content SET created_at = '2025-01-01 00:00:00' WHERE id = ?")
            .bind(&id)
            .execute(c.pool())
            .await
            .unwrap();
        ids.push(id);
    }
    ids.sort();
    let page = c.t.get(&format!("{MC}/office-hours/?search={m}&zone=NORTH"), None).await;
    assert_eq!(column(page.ok(), "id"), ids.iter().map(String::as_str).collect::<Vec<_>>(), "ties by id (W4-MED-9)");
    let keys: Vec<&str> = page.ok()["data"][0].as_object().unwrap().keys().map(String::as_str).collect();
    let want = [
        "id",
        "title",
        "performer",
        "designation",
        "description",
        "date",
        "time",
        "link",
        "interest_groups",
        "poster_thumbnail",
        "status",
        "created_at",
        "updated_at",
    ];
    assert_eq!(keys, want);
    assert_eq!(page.ok()["data"][0]["interest_groups"], json!([]));
    c.finish().await;
}

#[tokio::test]
async fn one_record_reads_in_its_own_show_until_deleted() {
    let Some(c) = Crew::start(&[], &[&[]]).await else { return };
    let m = mark();
    let id = c.record(0, "grab_your_superpowers", &format!("{m} gys"), Utc::now().date_naive()).await;

    let res = c.t.get(&format!("{MC}/grab-your-superpowers/{id}/"), Some("not-a-token")).await;
    assert_eq!(res.general(), Some("Grab Your Superpowers session retrieved."));
    assert_eq!(res.ok()["title"], format!("{m} gys"));
    assert_eq!(res.ok()["campus"], "CET");
    assert_eq!(res.ok()["status"], "ongoing");
    c.t.get(&format!("{MC}/salt-mango-tree/{id}/"), None).await.assert_bad("Salt Mango Tree episode not found.");
    c.t.get(&format!("{MC}/office-hours/no-such-id/"), None).await.assert_bad("Office Hours session not found.");
    sqlx::query("UPDATE media_content SET deleted_at = UTC_TIMESTAMP(6) WHERE id = ?")
        .bind(&id)
        .execute(c.pool())
        .await
        .unwrap();
    let gone = c.t.get(&format!("{MC}/grab-your-superpowers/{id}/"), None).await;
    gone.assert_bad("Grab Your Superpowers session not found.");
    let list = c.t.get(&format!("{MC}/grab-your-superpowers/?search={m}"), None).await;
    assert_eq!(list.ok()["pagination"]["count"], 0, "a deleted record leaves the list");
    c.finish().await;
}

#[tokio::test]
async fn other_methods_are_405() {
    let Some(c) = Crew::start(&[], &[&["Admins"]]).await else { return };
    let one = format!("{MC}/inspiration-station/x/");
    let combos = [
        ("PUT", format!("{MC}/inspiration-station/")),
        ("PATCH", format!("{MC}/office-hours/")),
        ("POST", one.clone()),
        ("PUT", one),
        ("GET", format!("{MC}/bulk/import/")),
        ("POST", format!("{MC}/bulk/export/office_hours/")),
    ];
    crate::projects::assert_405(&c.t, c.tok(0), &combos).await;
    let res = c.t.get(&format!("{MC}/no-such-show/"), None).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    c.finish().await;
}

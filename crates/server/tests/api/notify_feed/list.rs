//! `GET notification/`: what the feed holds, its filters, order and pages.

use axum::http::StatusCode;
use chrono::Duration;
use serde_json::json;

use super::{Feed, shown};

/// The tests' offsets into [`super::LONER`]: one user per test.
pub const SHAPE: u32 = 0;
pub const FILTERS: u32 = 1;
pub const ORDER: u32 = 2;

#[tokio::test]
async fn the_feed_merges_own_rows_and_visible_broadcasts() {
    let Some(f) = Feed::start(SHAPE, "T-SHAPE").await else { return };
    let unread = f.insert(&f.own(10)).await;
    let read = f.insert(&super::Own { read: true, ..f.own(20) }).await;
    f.insert(&super::Own { archived: true, ..f.own(30) }).await;
    f.insert(&super::Own { expires: Some(f.base), ..f.own(40) }).await;
    let lasting = f.insert(&super::Own { expires: Some(f.base + Duration::days(9)), ..f.own(50) }).await;
    let shared = f.mine(60).await;
    let seen = f.mine(70).await;
    f.receipt(&seen, "read_at").await;
    let hidden = f.mine(80).await;
    f.receipt(&hidden, "archived_at").await;
    f.broadcast(("event_coowners", &f.event.clone()), 90, true).await;
    f.broadcast(("event_coowners", "ntf-nobody"), 100, false).await;

    let res = f.feed("").await;
    let page = res.ok();
    let order = [&seen, &shared, &lasting, &read, &unread].map(|id| shown(id));
    assert_eq!(page["count"], 5, "{page}");
    assert_eq!((page["page"].clone(), page["page_size"].clone()), (json!(1), json!(20)));
    let ids: Vec<&str> = page["results"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, order, "newest first; archived, expired, hidden and other audiences left out");

    let first = &page["results"][0];
    let at = |secs: i64| (f.base + Duration::seconds(secs)).format("%Y-%m-%dT%H:%M:%SZ").to_string();
    assert_eq!(
        first,
        &json!({
            "id": shown(&seen), "type": "TEST_KIND", "category": "T-SHAPE", "title": "T broadcast",
            "description": "shared row", "entity_type": null, "entity_id": null, "is_read": true,
            "is_archived": false, "created_at": at(70), "read_at": at(0), "source": "broadcast", "redirect_url": "/b"
        })
    );
    let own = &page["results"][4];
    assert_eq!(
        own,
        &json!({
            "id": shown(&unread), "type": "TEST_KIND", "category": "T-SHAPE", "title": "T own",
            "description": "own row", "entity_type": "event", "entity_id": "e1", "is_read": false,
            "is_archived": false, "created_at": at(10), "read_at": null, "source": "personal", "redirect_url": "/x"
        })
    );
    assert_eq!(page["results"][3]["read_at"], at(20));

    let res = f.t.get("notification/", None).await;
    assert_eq!((res.status, res.json["statusCode"].clone()), (StatusCode::FORBIDDEN, json!(1000)));
}

#[tokio::test]
async fn filters_read_like_django() {
    let Some(f) = Feed::start(FILTERS, "T-FILTERS").await else { return };
    let a = f.insert(&super::Own { kind: "KIND_A", ..f.own(10) }).await;
    let b = f.insert(&super::Own { kind: "KIND_B", read: true, ..f.own(86_400 + 10) }).await;
    let c = f.mine(2 * 86_400 + 10).await;
    let (a, b, c) = (shown(&a), shown(&b), shown(&c));
    f.receipt(&f.mine(30).await, "archived_at").await;

    assert_eq!(f.ids("isRead=TRUE").await, std::slice::from_ref(&b));
    assert_eq!(f.ids("is_read=false").await, [c.clone(), a.clone()]);
    assert_eq!(f.ids("isRead=yes").await, [c.clone(), a.clone()], "anything but \"true\" means unread");
    assert_eq!(f.ids("isRead=true&is_read=false").await, std::slice::from_ref(&b), "isRead wins over is_read");
    assert_eq!(f.ids("type=KIND_A&type=TEST_KIND").await, [c.clone(), a.clone()]);
    assert_eq!(f.ids("type=").await, Vec::<String>::new(), "an empty type matches nothing");

    let day = |d: i64| (f.base + Duration::days(d)).date().format("%Y-%m-%d").to_string();
    assert_eq!(f.ids(&format!("fromDate={}", day(1))).await, [c.clone(), b.clone()]);
    assert_eq!(f.ids(&format!("from_date={}", day(2))).await, std::slice::from_ref(&c));
    assert_eq!(
        f.ids(&format!("toDate={}", day(1))).await,
        [b.clone(), a.clone()],
        "a bare date covers the whole day (INTENDED: Django read it as midnight)"
    );
    let exact = (f.base + Duration::seconds(86_400 + 10)).format("%Y-%m-%dT%H:%M:%S");
    assert_eq!(f.ids(&format!("toDate={exact}Z")).await, [b.clone(), a.clone()], "a datetime bound is inclusive");
    let shifted = (f.base + Duration::seconds(86_400 + 10) + Duration::hours(1)).format("%Y-%m-%dT%H:%M:%S");
    assert_eq!(f.ids(&format!("to_date={shifted}%2B01:00")).await, [b.clone(), a.clone()], "+01:00 is an hour ahead");
    assert_eq!(f.ids("fromDate=2026-02-30&toDate=soon").await.len(), 3, "an unreadable date is ignored");

    let page = f.feed("sortBy=created_at&page_size=2&page=2").await;
    let page = page.ok();
    assert_eq!(
        (page["count"].clone(), page["page"].clone(), page["page_size"].clone()),
        (json!(3), json!(2), json!(2))
    );
    assert_eq!(page["results"][0]["id"], c, "oldest first, second page");
    let page = f.feed("page=2&page_size=x").await;
    assert_eq!((page.ok()["page"].clone(), page.ok()["page_size"].clone()), (json!(1), json!(20)), "both reset");
    let page = f.feed("page=-4&page_size=500&sort_by=title").await;
    assert_eq!((page.ok()["page"].clone(), page.ok()["page_size"].clone()), (json!(1), json!(100)));
    assert_eq!(page.ok()["results"][0]["id"], c, "an unknown sort is newest first");
    let far = f.feed("page=99999999999999999999").await;
    assert_eq!((far.ok()["count"].clone(), far.ok()["results"].clone()), (json!(3), json!([])));
}

#[tokio::test]
async fn rows_of_one_second_keep_one_order() {
    let Some(f) = Feed::start(ORDER, "T-ORDER").await else { return };
    let mut own = Vec::new();
    let mut shared = Vec::new();
    for _ in 0..3 {
        own.push(shown(&f.insert(&f.own(5)).await));
        shared.push(shown(&f.mine(5).await));
    }
    own.sort();
    shared.sort();
    let mut newest: Vec<String> = own.iter().rev().cloned().collect();
    newest.extend(shared.iter().rev().cloned());
    assert_eq!(f.ids("").await, newest, "personal before broadcast, then id, both descending (W2-NTF-5)");
    let mut pages = Vec::new();
    for page in 1..=3 {
        pages.extend(f.ids(&format!("page_size=2&page={page}")).await);
    }
    assert_eq!(pages, newest, "pages never repeat or skip a row");
    let oldest: Vec<String> = newest.iter().rev().cloned().collect();
    assert_eq!(f.ids("sortBy=created_at").await, oldest);
}

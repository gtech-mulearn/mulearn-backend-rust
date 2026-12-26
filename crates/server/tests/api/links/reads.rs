//! Short link reads: the list (empty table, order, search, sort keys,
//! pages, row shape) and the click analytics.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{BASE, click, start, stored};

/// The listed links' titles.
fn titles(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn the_list_is_newest_first_searched_sorted_and_paged() {
    let Some((_turn, mut s)) = start().await else { return };
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM url_shortener").fetch_one(s.pool()).await.unwrap();
    assert_eq!(rows, 0, "url_shortener holds rows another run left");
    s.get(&format!("{BASE}/list/")).await.assert_bad("No URL related data available");
    s.get(&format!("{BASE}/list/?search=x")).await.assert_bad("No URL related data available");

    let tag = s.admin.id[..8].to_owned();
    let alpha = s.user("lra", "Alpha", None).await;
    let beta = s.user("lrb", "Beta", None).await;
    let c = stored(
        s.pool(),
        &alpha.id,
        ("Charlie", &format!("rs-lr-c-{tag}"), "https://x.org/1"),
        ("2026-01-01 10:00:00", "2026-03-01 00:00:00"),
    )
    .await;
    let a = stored(
        s.pool(),
        &beta.id,
        ("Alpha", &format!("rs-lr-a-{tag}"), "https://x.org/2"),
        ("2026-01-03 10:00:00", "2026-02-01 00:00:00"),
    )
    .await;
    stored(
        s.pool(),
        &alpha.id,
        ("Bravo", &format!("rs-lr-b-{tag}"), "https://x.org/3"),
        ("2026-01-02 10:00:00", "2026-01-15 00:00:00"),
    )
    .await;

    let list = |query: &'static str| {
        let s = &s;
        async move { s.get(&format!("{BASE}/list/{query}")).await.ok().clone() }
    };
    let all = list("").await;
    assert_eq!(titles(&all), ["Alpha", "Bravo", "Charlie"]);
    assert_eq!(
        all["data"][0],
        json!({"id": a, "title": "Alpha", "long_url": "https://x.org/2", "short_url": format!("rs-lr-a-{tag}"),
               "created_by": "Beta", "updated_by": "Beta", "created_at": "2026-01-03T10:00:00Z",
               "updated_at": "2026-02-01T00:00:00Z"})
    );
    assert_eq!(all["pagination"]["count"], 3);
    for (query, expected) in [
        ("?sortBy=title", ["Alpha", "Bravo", "Charlie"]),
        ("?sortBy=-title", ["Charlie", "Bravo", "Alpha"]),
        ("?sortBy=created_at", ["Charlie", "Bravo", "Alpha"]),
        ("?sortBy=short_url", ["Alpha", "Bravo", "Charlie"]),
        ("?sortBy=updated_at", ["Bravo", "Alpha", "Charlie"]),
        ("?sortBy=-updated_at", ["Charlie", "Alpha", "Bravo"]),
        ("?sortBy=count", ["Alpha", "Bravo", "Charlie"]),
    ] {
        assert_eq!(titles(&list(query).await), expected, "{query}");
    }
    assert_eq!(titles(&list("?sortBy=-created_by").await)[0], "Alpha");
    assert_eq!(titles(&list("?sortBy=created_by").await)[2], "Alpha");
    assert_eq!(titles(&list("?sortBy=updated_by").await)[2], "Alpha");
    assert_eq!(titles(&list("?search=RS-LR-B").await), ["Bravo"]);
    assert_eq!(titles(&list("?search=x.org/1").await), ["Charlie"]);
    assert_eq!(titles(&list("?search=chArl").await), ["Charlie"]);
    assert_eq!(list("?search=nothing-like-it").await["data"], json!([]));
    let page = list("?perPage=2").await;
    assert_eq!(
        (titles(&page), page["pagination"]["totalPages"].clone()),
        (vec!["Alpha".to_owned(), "Bravo".to_owned()], json!(2))
    );
    let last = list("?perPage=2&pageIndex=2").await;
    assert_eq!(last["data"][0]["id"], c);
    s.finish().await;
}

#[tokio::test]
async fn analytics_count_each_value_and_list_clicks_oldest_first() {
    let Some((_turn, s)) = start().await else { return };
    let tag = s.admin.id[..8].to_owned();
    let short = format!("rs-ls-{tag}");
    let id = stored(
        s.pool(),
        &s.admin.id,
        ("Stats", &short, "https://x.org/s"),
        ("2026-01-05 08:00:00", "2026-02-01 09:00:00"),
    )
    .await;
    let name: String = sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?")
        .bind(&s.admin.id)
        .fetch_one(s.pool())
        .await
        .unwrap();
    let path = format!("{BASE}/get-analytics/{id}/");

    let missing = s.get(&format!("{BASE}/get-analytics/{}/", uuid::Uuid::new_v4())).await;
    assert_eq!((missing.status, missing.json["statusCode"].clone()), (StatusCode::BAD_REQUEST, json!(404)));
    assert_eq!(missing.general(), Some("Short URL not found"));

    let empty = s.get(&path).await.ok().clone();
    assert_eq!(
        empty,
        json!({"total_clicks": 0, "created_on": "2026-01-05", "browsers": {}, "platforms": {}, "devices": {},
               "sources": {}, "ip_address": {}, "city": {}, "region": {}, "countries": {},
               "time_based_data": {"all_time": []}, "long_url": "https://x.org/s", "short_url": short, "title": "Stats",
               "created_by": name, "updated_by": name, "updated_at": "2026-02-01"})
    );

    let pc = [Some("Chrome"), Some("Windows"), Some("desktop"), Some("google"), Some("10.0.0.1")];
    click(
        s.pool(),
        &id,
        [pc[0], pc[1], pc[2], pc[3], pc[4], Some("Kochi"), Some("Kerala"), Some("IN")],
        "2026-12-20 10:00:02",
    )
    .await;
    click(
        s.pool(),
        &id,
        [Some("chrome"), Some("Android"), Some("mobile"), None, Some("10.0.0.2"), Some("Kochi"), Some("Kerala"), None],
        "2026-12-20 10:00:01",
    )
    .await;
    click(s.pool(), &id, [pc[0], pc[1], pc[2], pc[3], pc[4], None, Some("Kerala"), Some("IN")], "2026-12-20 10:00:03")
        .await;
    let got = s.get(&path).await.ok().clone();
    let expected = json!({
        "total_clicks": 3, "created_on": "2026-01-05",
        "browsers": {"chrome": 1, "Chrome": 2}, "platforms": {"Android": 1, "Windows": 2},
        "devices": {"mobile": 1, "desktop": 2}, "sources": {"null": 1, "google": 2},
        "ip_address": {"10.0.0.2": 1, "10.0.0.1": 2}, "city": {"Kochi": 2, "null": 1}, "region": {"Kerala": 3},
        "countries": {"null": 1, "IN": 2},
        "time_based_data": {"all_time": [["2026-12-20T10:00:01.000Z", 1], ["2026-12-20T10:00:02.000Z", 1],
                                         ["2026-12-20T10:00:03.000Z", 1]]},
        "long_url": "https://x.org/s", "short_url": short, "title": "Stats", "created_by": name, "updated_by": name,
        "updated_at": "2026-02-01"
    });
    assert_eq!(got, expected);
    // Keys keep the order of each value's first click.
    for key in ["browsers", "sources", "ip_address", "city"] {
        let order = |v: &Value| v[key].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(order(&got), order(&expected), "{key}");
    }
    // The id may come in any case.
    s.get(&format!("{BASE}/get-analytics/{}/", id.to_uppercase())).await.ok();
    s.finish().await;
}

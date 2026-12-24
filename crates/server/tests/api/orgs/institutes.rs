//! Organisation reads: the public lists, `info/`, `prefill/` and the CSV.

use std::io::Read as _;

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{I, affiliation, drop_marked, kind_of, mark, org, place};
use crate::common::{TestApp, admin, request, settled, someone, token};

/// The `id`s of a list page.
fn ids(page: &Value) -> Vec<&str> {
    page["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect()
}

/// Sets an organisation's cached karma and member count.
async fn counts(pool: &sqlx::MySqlPool, id: &str, karma: i32, members: i32) {
    sqlx::query("UPDATE organization SET cached_total_karma = ?, cached_member_count = ? WHERE id = ?")
        .bind(karma)
        .bind(members)
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_public_lists_filter_by_type_place_and_affiliation() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let m = mark();
    let kind = kind_of(&m);
    let near = place(&t.pool, 0).await;
    let mut next = 1;
    let far = loop {
        let p = place(&t.pool, next).await;
        if p[1].0 != near[1].0 && p[2].0 != near[2].0 {
            break p;
        }
        next += 1;
    };
    let aff = affiliation(&t.pool, &format!("{m} aff"), &by).await;
    let (alpha, a_code) = org(&t.pool, &format!("{m} A"), &kind, Some(&near[0].0), &by).await;
    sqlx::query("UPDATE organization SET affiliation_id = ? WHERE id = ?")
        .bind(&aff)
        .bind(&alpha)
        .execute(&t.pool)
        .await
        .unwrap();
    let (beta, _) = org(&t.pool, &format!("{m} B"), &kind, Some(&far[0].0), &by).await;
    let (gamma, c_code) = org(&t.pool, &format!("{m} C"), &kind, None, &by).await;
    counts(&t.pool, &alpha, 5, 2).await;
    counts(&t.pool, &beta, 9, 1).await;
    counts(&t.pool, &gamma, 5, 0).await;
    let mut tied = [alpha.as_str(), gamma.as_str()];
    tied.sort_unstable();

    let all = t.get(&format!("{I}/{kind}/"), None).await;
    let page = all.ok();
    assert_eq!(ids(page), [beta.as_str(), tied[0], tied[1]], "karma, highest first, then id (W3-ORG-17)");
    assert_eq!(page["pagination"]["count"], 3, "the one without a district is counted and listed");
    let row = |id: &str| page["data"].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap().clone();
    assert_eq!(
        row(&alpha),
        json!({"id": alpha, "title": format!("{m} A"), "code": a_code, "affiliation": format!("{m} aff"),
               "district": near[0].1, "zone": near[1].1, "state": near[2].1, "country": near[3].1,
               "user_count": 2, "total_karma": 5})
    );
    assert_eq!(
        row(&gamma),
        json!({"id": gamma, "title": format!("{m} C"), "code": c_code, "affiliation": null, "district": null,
               "zone": null, "state": null, "country": null, "user_count": 0, "total_karma": 5})
    );
    let upper = t.get(&format!("{I}/{}/", kind.to_uppercase()), None).await;
    assert_eq!(ids(upper.ok()), ids(page), "the type is compared folded");

    for (query, want) in [
        (format!("zone_id={}", far[1].0), vec![beta.as_str()]),
        (format!("state_id={}", near[2].0), vec![alpha.as_str()]),
        (format!("country_id={}&sortBy=title", near[3].0), {
            let mut v = vec![alpha.as_str()];
            if far[3].0 == near[3].0 {
                v.push(beta.as_str());
            }
            v
        }),
        (format!("affiliation_id={aff}"), vec![alpha.as_str()]),
        (format!("search={m}%20aff"), vec![alpha.as_str()]),
        (format!("search={}", near[2].1.replace(' ', "%20")), vec![alpha.as_str()]),
        ("sortBy=title".to_owned(), vec![alpha.as_str(), beta.as_str(), gamma.as_str()]),
        ("sortBy=-karma".to_owned(), vec![beta.as_str(), tied[0], tied[1]]),
        ("sortBy=user_count".to_owned(), vec![gamma.as_str(), beta.as_str(), alpha.as_str()]),
        ("zone_id=&affiliation_id=".to_owned(), vec![beta.as_str(), tied[0], tied[1]]),
    ] {
        let res = t.get(&format!("{I}/{kind}/?{query}"), None).await;
        let page = res.ok();
        assert_eq!(ids(page), want, "{query}");
        assert_eq!(page["pagination"]["count"], want.len(), "{query}: the count matches the rows");
    }
    let in_district = t.get(&format!("{I}/{kind}/{}/", near[0].0), None).await;
    assert_eq!(ids(in_district.ok()), [alpha.as_str()]);
    assert_eq!(in_district.ok()["pagination"]["count"], 1);
    let res = t.get(&format!("{I}/{kind}/{}/?affiliation_id=nope", near[0].0), None).await;
    assert_eq!(res.ok()["pagination"]["count"], 0);
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn info_and_prefill_find_one_code_folded() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let spot = place(&t.pool, 3).await;
    let aff = affiliation(&t.pool, &format!("{m} aff"), &by).await;
    let (id, code) = org(&t.pool, &format!("{m} info"), &kind_of(&m), Some(&spot[0].0), &by).await;
    sqlx::query("UPDATE organization SET affiliation_id = ? WHERE id = ?")
        .bind(&aff)
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    counts(&t.pool, &id, 12, 4).await;

    let res = t.get(&format!("{I}/info/{}/", code.to_uppercase()), Some(&tok)).await;
    assert_eq!(
        res.ok(),
        &json!([{"id": id, "title": format!("{m} info"), "code": code, "affiliation_uuid": aff,
                 "affiliation_name": format!("{m} aff"), "district_uuid": spot[0].0, "district_name": spot[0].1,
                 "zone_uuid": spot[1].0, "zone_name": spot[1].1, "state_uuid": spot[2].0, "state_name": spot[2].1,
                 "country_uuid": spot[3].0, "country_name": spot[3].1, "karma": 12, "user_count": 4}])
    );
    assert_eq!(t.get(&format!("{I}/info/{m}/"), Some(&tok)).await.ok(), &json!([]), "unknown: an empty list");
    let res = t.get(&format!("{I}/prefill/{code}/"), Some(&tok)).await;
    assert_eq!(
        res.ok(),
        &json!({"id": id, "title": format!("{m} info"), "code": code, "affiliation_id": aff,
                "affiliation_name": format!("{m} aff"), "district_id": spot[0].0, "district_name": spot[0].1,
                "zone_id": spot[1].0, "zone_name": spot[1].1, "state_id": spot[2].0, "state_name": spot[2].1,
                "country_id": spot[3].0, "country_name": spot[3].1}),
        "the affiliation's title (W3-ORG-15)"
    );
    t.get(&format!("{I}/prefill/{m}/"), Some(&tok)).await.assert_bad("Invalid organization code");
    let plain = token(&someone(&t.pool).await);
    for path in [format!("{I}/info/{code}/"), format!("{I}/prefill/{code}/")] {
        assert_eq!(t.get(&path, Some(&plain)).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn the_csv_is_every_organisation_of_a_type_by_id_for_admins() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let (id, code) = org(&t.pool, &format!("{m}, school"), "School", None, &by).await;
    let ((), lines) = settled(
        || async {
            let ids: Vec<String> =
                sqlx::query_scalar("SELECT id FROM organization WHERE org_type = 'School' ORDER BY id")
                    .fetch_all(&t.pool)
                    .await
                    .unwrap();
            ids
        },
        || async {
            let res = t.get(&format!("{I}/school/csv/"), Some(&tok)).await;
            assert_eq!(res.status, StatusCode::OK);
            assert_eq!(res.headers["content-disposition"], "attachment; filename=\"School data.csv\"");
            let mut text = String::new();
            flate2::read::GzDecoder::new(&res.bytes[..]).read_to_string(&mut text).unwrap();
            let lines: Vec<String> = text.split_terminator("\r\n").map(str::to_owned).collect();
            assert_eq!(lines[0], orgs::institute::list::HEADER.join(","));
            let mine = lines.iter().find(|l| l.starts_with(&id)).cloned();
            assert_eq!(mine, Some(format!("{id},\"{m}, school\",{code},,,,,,0,0")));
            ((), lines[1..].iter().map(|l| l.split(',').next().unwrap().to_owned()).collect::<Vec<_>>())
        },
    )
    .await;
    assert!(lines.len() > 1);
    let res = t.get(&format!("{I}/University/csv/"), Some(&tok)).await;
    res.assert_bad("Invalid organization type");
    t.get(&format!("{I}/sch%22ool/csv/"), Some(&tok)).await.assert_bad("Invalid organization type");
    let res = t.get(&format!("{I}/school/csv/"), Some(&token(&someone(&t.pool).await))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "Admins only");
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn the_public_lists_are_limited_per_client() {
    let Some(t) = TestApp::start().await else { return };
    let from = |ip: &str| {
        request("GET", &format!("{I}/W3T-nobody/"), None).header("x-forwarded-for", ip).body(Body::empty()).unwrap()
    };
    // 600 a minute; the limit refills while the loop runs, so a few more pass.
    let rate = 600;
    let mut passed = 0;
    while t.call(from("198.51.100.31")).await.status == StatusCode::OK {
        passed += 1;
        assert!(passed < rate * 3 / 2, "W3-ORG-24: no limit after {passed}");
    }
    assert!(passed >= rate, "only {passed} passed");
    assert_eq!(t.call(from("198.51.100.32")).await.status, StatusCode::OK, "per client");
}

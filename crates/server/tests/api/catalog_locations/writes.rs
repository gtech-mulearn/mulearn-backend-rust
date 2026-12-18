//! Writes at every level, DRF's field errors, and deletes refused while a
//! location is in use (ADR 0023).

use axum::http::StatusCode;
use catalog::locations::Level;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{L, admin, cleanup, fields, id_named, keys, seeded, someone};
use crate::common::{Fixture, TestApp, settled, token};

#[tokio::test]
async fn writes_at_every_level() {
    let Some(pending) = crate::common::Pending::new(&[]).await else { return };
    let core = pending.core().await;
    let t = pending.start().await;
    let pool = &t.pool;
    let mark = "w1-loc-w-";
    cleanup(pool, mark).await;
    let admin = admin(pool).await;
    let tok = token(&admin);
    let other = someone(pool).await;
    let Some(mut redis) = core.django_cache.connection() else { panic!("tests need Django's Redis on 6390") };

    // A write drops Rust's dropdown and Django's cached copy.
    t.get(&format!("{L}/countries/list/"), None).await.ok();
    let django_key = platform::django_cache::DjangoCache::key("location_countries_list");
    let (): () = redis::cmd("SET").arg(&django_key).arg("stale").query_async(&mut redis).await.unwrap();
    let res = t
        .json(
            "POST",
            &format!("{L}/countries/"),
            Some(&tok),
            &json!({"label": format!(" {mark}land "), "created_by": other.id}),
        )
        .await;
    let land = format!("{mark}land");
    assert_eq!(res.ok(), &json!({"label": land, "updated_by": admin.id, "created_by": admin.id}));
    assert_eq!(keys(res.ok()), ["label", "updated_by", "created_by"]);
    let country = id_named(pool, Level::Country, &land).await;
    let dropdown = t.get(&format!("{L}/countries/list/"), None).await;
    assert!(dropdown.ok().as_array().unwrap().contains(&json!({"id": country, "name": land})), "dropdown refreshed");
    let left: i64 = redis::cmd("EXISTS").arg(&django_key).query_async(&mut redis).await.unwrap();
    assert_eq!(left, 0, "Django's copy is gone");

    // A state from a form body, a zone and a district from JSON.
    let res =
        t.form("POST", &format!("{L}/states/"), Some(&tok), &format!("label={mark}state&country={country}")).await;
    assert_eq!(keys(res.ok()), ["label", "country", "created_by", "updated_by"]);
    assert_eq!(res.ok()["country"], country.as_str());
    let state = id_named(pool, Level::State, &format!("{mark}state")).await;
    let mut zones = Vec::new();
    for n in 1..=2 {
        let body = json!({"label": format!("{mark}zone{n}"), "state": state});
        assert_eq!(t.json("POST", &format!("{L}/zones/"), Some(&tok), &body).await.ok()["state"], state.as_str());
        zones.push(id_named(pool, Level::Zone, &format!("{mark}zone{n}")).await);
    }
    let body = json!({"label": format!("{mark}district"), "zone": zones[0]});
    t.json("POST", &format!("{L}/districts/"), Some(&tok), &body).await.ok();
    let district = id_named(pool, Level::District, &format!("{mark}district")).await;
    let one = t.get(&format!("{L}/districts/{district}/"), Some(&tok)).await;
    let row = &one.ok()["data"][0];
    assert_eq!(
        (&row["country"], &row["state"], &row["zone"], &row["created_by"]),
        (
            &json!(land),
            &json!(format!("{mark}state")),
            &json!(format!("{mark}zone1")),
            &json!(admin_name(pool, &admin).await)
        )
    );

    // An edit renames and moves. The creator stays, whatever the body says;
    // the editor comes from the token (W1-B5). Another admin made this row.
    sqlx::query("UPDATE district SET created_by = ? WHERE id = ?")
        .bind(&other.id)
        .bind(&district)
        .execute(pool)
        .await
        .unwrap();
    let path = format!("{L}/districts/{district}/");
    let body =
        json!({"label": format!("{mark}district2"), "zone": zones[1], "created_by": admin.id, "updated_by": other.id});
    let res = t.json("PATCH", &path, Some(&tok), &body).await;
    let want =
        json!({"label": format!("{mark}district2"), "zone": zones[1], "created_by": other.id, "updated_by": admin.id});
    assert_eq!(res.ok(), &want);
    assert_eq!(keys(res.ok()), ["label", "zone", "created_by", "updated_by"]);
    let users: (String, String) = sqlx::query_as("SELECT created_by, updated_by FROM district WHERE id = ?")
        .bind(&district)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(users, (other.id.clone(), admin.id.clone()));
    // An empty edit keeps every value.
    assert_eq!(t.json("PATCH", &path, Some(&tok), &json!({})).await.ok(), &want);
    let res = t.form("PATCH", &format!("{L}/countries/{country}/"), Some(&tok), &format!("label={mark}LAND")).await;
    assert_eq!(res.ok()["label"], format!("{mark}LAND"), "a country may change its own name's case");
    let land = format!("{mark}LAND");

    // Deletes: refused while in use, then lowest level first.
    let refused = t.json("DELETE", &format!("{L}/countries/{country}/"), Some(&tok), &json!({})).await;
    refused.assert_bad("This country is in use (states: 1) and cannot be deleted.");
    let refused = t.get(&format!("{L}/zones/{}/", zones[1]), Some(&tok)).await;
    assert_eq!(refused.ok()["pagination"]["count"], 1);
    t.json("DELETE", &format!("{L}/zones/{}/", zones[1]), Some(&tok), &json!({}))
        .await
        .assert_bad("This zone is in use (districts: 1) and cannot be deleted.");
    for (level, id) in [
        (Level::District, &district),
        (Level::Zone, &zones[1]),
        (Level::Zone, &zones[0]),
        (Level::State, &state),
        (Level::Country, &country),
    ] {
        let res = t.json("DELETE", &format!("{L}/{}/{id}/", level.path()), Some(&tok), &json!({})).await;
        assert_eq!(res.general(), Some(format!("{} deleted successfully", level.entity()).as_str()));
        assert_eq!(res.ok(), &json!({}));
    }
    let dropdown = t.get(&format!("{L}/countries/list/"), None).await;
    assert!(!dropdown.ok().as_array().unwrap().iter().any(|c| c["name"] == land.as_str()), "dropdown refreshed");
    cleanup(pool, mark).await;
}

/// What the delete of `district` should answer, from the test's own counts.
async fn district_refusal(pool: &MySqlPool, district: &str) -> String {
    let counts: (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM organization WHERE district_id = ?), (SELECT COUNT(*) FROM `user` WHERE district_id = ?),
                (SELECT COUNT(*) FROM hackathon WHERE district_id = ?), (SELECT COUNT(*) FROM user_partner WHERE district_id = ?),
                (SELECT COUNT(*) FROM company WHERE district_id = ?)",
    )
    .bind(district)
    .bind(district)
    .bind(district)
    .bind(district)
    .bind(district)
    .fetch_one(pool)
    .await
    .unwrap();
    let (organizations, users, hackathons, partners, companies) = counts;
    let parts: Vec<String> = [
        ("organizations", organizations),
        ("users", users),
        ("hackathons", hackathons),
        ("partners", partners),
        ("companies", companies),
    ]
    .into_iter()
    .filter(|&(_, n)| n > 0)
    .map(|(label, n)| format!("{label}: {n}"))
    .collect();
    format!("This district is in use ({}) and cannot be deleted.", parts.join(", "))
}

async fn admin_name(pool: &MySqlPool, user: &Fixture) -> Option<String> {
    sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?").bind(&user.id).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn fields_fail_like_drf() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let mark = "w1-loc-f-";
    cleanup(pool, mark).await;
    let tok = token(&admin(pool).await);
    let countries = format!("{L}/countries/");
    let post = |path: &str, body: Value| {
        let (t, tok, path) = (&t, &tok, path.to_owned());
        async move { t.json("POST", &path, Some(tok), &body).await }
    };
    fields(&post(&countries, json!({})).await, &json!({"label": ["This field is required."]}));
    fields(&post(&countries, json!({"label": "  "})).await, &json!({"label": ["This field may not be blank."]}));
    fields(&post(&countries, json!({"label": null})).await, &json!({"label": ["This field may not be null."]}));
    fields(
        &post(&countries, json!({"label": "x".repeat(76)})).await,
        &json!({"label": ["Ensure this field has no more than 75 characters."]}),
    );
    // A used name, ignoring case. The countries are the test's own, so what
    // a broken check lets through is still found by the cleanup.
    let land = format!("{mark}land");
    post(&countries, json!({"label": land})).await.ok();
    let taken = json!({"label": ["country with this name already exists."]});
    fields(&post(&countries, json!({"label": land.to_uppercase()})).await, &taken);
    fields(
        &post(&countries, json!([1])).await,
        &json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]}),
    );

    let states = format!("{L}/states/");
    let label = format!("{mark}state");
    fields(&post(&states, json!({"label": label})).await, &json!({"country": ["This field is required."]}));
    fields(
        &post(&states, json!({"label": label, "country": null})).await,
        &json!({"country": ["This field may not be null."]}),
    );
    let form = t.form("POST", &states, Some(&tok), &format!("label={label}&country=")).await;
    fields(&form, &json!({"country": ["This field may not be null."]}));
    fields(
        &post(&states, json!({"label": label, "country": "nope"})).await,
        &json!({"country": ["Invalid pk \"nope\" - object does not exist."]}),
    );
    fields(
        &post(&states, json!({"label": label, "country": true})).await,
        &json!({"country": ["Incorrect type. Expected pk value, received bool."]}),
    );
    fields(
        &post(&states, json!({"label": label, "country": 5})).await,
        &json!({"country": ["Invalid pk \"5\" - object does not exist."]}),
    );
    let both = post(&states, json!({"country": "nope"})).await;
    fields(
        &both,
        &json!({"label": ["This field is required."], "country": ["Invalid pk \"nope\" - object does not exist."]}),
    );
    assert_eq!(keys(&both.json["message"]["general"][0]), ["label", "country"]);

    // An unknown id (W1-B3).
    for level in Level::ALL {
        let path = format!("{L}/{}/nope/", level.path());
        let want = format!("{} not found", level.entity());
        t.json("PATCH", &path, Some(&tok), &json!({"label": "x"})).await.assert_bad(&want);
        t.json("DELETE", &path, Some(&tok), &json!({})).await.assert_bad(&want);
    }
    // An edit checks the same rules.
    post(&countries, json!({"label": format!("{mark}other")})).await.ok();
    let other = id_named(pool, Level::Country, &format!("{mark}other")).await;
    let path = format!("{L}/countries/{other}/");
    fields(&t.json("PATCH", &path, Some(&tok), &json!({"label": land})).await, &taken);
    fields(
        &t.json("PATCH", &path, Some(&tok), &json!({"label": ""})).await,
        &json!({"label": ["This field may not be blank."]}),
    );
    let written: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM country WHERE name LIKE CONCAT(?, '%')),
                (SELECT COUNT(*) FROM state WHERE name LIKE CONCAT(?, '%'))",
    )
    .bind(mark)
    .bind(mark)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(written, (2, 0), "no failed write saved anything");
    cleanup(pool, mark).await;
}

#[tokio::test]
async fn locations_in_use_are_kept() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let tok = token(&admin(pool).await);
    // A district with colleges and users; the profile tests move users
    // meanwhile, so the counts are compared as they settle.
    let district = seeded(
        pool,
        "id",
        Level::District,
        "EXISTS (SELECT 1 FROM organization o WHERE o.district_id = t.id)
         AND EXISTS (SELECT 1 FROM `user` u WHERE u.district_id = t.id)",
    )
    .await;
    let path = format!("{L}/districts/{district}/");
    let ((), refusal) = settled(
        || district_refusal(pool, &district),
        || async {
            let res = t.json("DELETE", &path, Some(&tok), &json!({})).await;
            assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
            ((), res.general().unwrap().to_owned())
        },
    )
    .await;
    assert!(refusal.contains("organizations: ") && refusal.contains("users: "), "{refusal}");
    let country = seeded(pool, "id", Level::Country, "TRUE").await;
    let states: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM state WHERE country_id = ?")
        .bind(&country)
        .fetch_one(pool)
        .await
        .unwrap();
    let res = t.json("DELETE", &format!("{L}/countries/{country}/"), Some(&tok), &json!({})).await;
    res.assert_bad(&format!("This country is in use (states: {states}) and cannot be deleted."));
    for (table, id) in [("district", &district), ("country", &country)] {
        let sql = format!("SELECT COUNT(*) FROM `{table}` WHERE id = ?");
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(pool).await.unwrap();
        assert_eq!(n, 1, "{table} kept");
    }
}

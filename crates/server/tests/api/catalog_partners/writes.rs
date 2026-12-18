//! Writes by an Admin: a partner and its links through create, edit and
//! delete, Django's IG-list version bumped after each; who may write; and
//! DRF's errors for every field.

use axum::body::Body;
use axum::http::{StatusCode, header};
use platform::django_cache::{DjangoCache, IG_LIST_VERSION};
use platform::permission::ROLE_REQUIRED_MESSAGE;
use platform::token::INVALID_HEADER_MESSAGE;
use serde_json::{Value, json};

use super::{P, cleanup, expected, group, invalid, links, partner_named};
use crate::common::{Pending, TestApp, admin, request, someone, token};

#[tokio::test]
async fn only_writers_get_in() {
    let Some(t) = TestApp::start().await else { return };
    let mark = "w1-cp-a-";
    cleanup(&t.pool, mark).await;
    let tok = token(&someone(&t.pool).await);
    // A partner of the test's own, so a broken guard deletes no seed row.
    let target = format!("{mark}target");
    t.json("POST", &format!("{P}/"), Some(&token(&admin(&t.pool).await)), &json!({"name": target})).await.ok();
    let target_id = partner_named(&t.pool, &target).await;
    let before = expected(&t.pool, "p.id = ?", "p.id", &[&target_id]).await;
    // Refused before the body is read: a valid, an empty and a broken body.
    let res = t.json("POST", &format!("{P}/"), Some(&tok), &json!({"name": format!("{mark}x")})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(ROLE_REQUIRED_MESSAGE)));
    assert_eq!(t.json("POST", &format!("{P}/"), Some(&tok), &json!({})).await.status, StatusCode::FORBIDDEN);
    let broken = request("POST", &format!("{P}/"), Some(&tok))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{"))
        .unwrap();
    assert_eq!(t.call(broken).await.general(), Some(ROLE_REQUIRED_MESSAGE));
    for method in ["PATCH", "DELETE"] {
        let res = t.json(method, &format!("{P}/{target_id}/"), Some(&tok), &json!({"name": format!("{mark}x")})).await;
        assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(ROLE_REQUIRED_MESSAGE)));
        let none = t.json(method, &format!("{P}/{target_id}/"), None, &json!({})).await;
        assert_eq!((none.status, none.json["statusCode"].clone()), (StatusCode::FORBIDDEN, json!(1000)));
        assert_eq!(none.general(), Some(INVALID_HEADER_MESSAGE));
    }
    assert_eq!(expected(&t.pool, "p.id = ?", "p.id", &[&target_id]).await, before);
    let made: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM community_partner WHERE name LIKE CONCAT(?, '%')")
        .bind(mark)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(made, 1, "nothing created");
    cleanup(&t.pool, mark).await;
}

#[tokio::test]
async fn writes_a_partner_and_its_links() {
    // Django's cache in a Redis database of this test's own, so the version
    // counts only this test's writes.
    let Some(pending) = Pending::new(&[("MULEARN_RS_DJANGO_CACHE_REDIS", "redis://127.0.0.1:6390/2")]).await else {
        return;
    };
    let core = pending.core().await;
    let t = pending.start().await;
    let pool = &t.pool;
    let mark = "w1-cp-w-";
    cleanup(pool, mark).await;
    let admin = admin(pool).await;
    let tok = token(&admin);
    let (iot, mob, pm, uiux) =
        (group(pool, "IOT").await, group(pool, "MOB").await, group(pool, "PM").await, group(pool, "UIUX").await);
    // Django creates the version key on its first IG list; each saved write
    // adds one, a refused one nothing.
    let Some(mut redis) = core.django_cache.connection() else { panic!("tests need Django's Redis on 6390") };
    let key = DjangoCache::key(IG_LIST_VERSION);
    let (): () = redis::cmd("SET").arg(&key).arg(41).query_async(&mut redis).await.unwrap();
    let version = || {
        let (mut redis, key) = (redis.clone(), key.clone());
        async move { redis::cmd("GET").arg(&key).query_async::<i64>(&mut redis).await.unwrap() }
    };

    // A create: trimmed text, a repeated group once, the groups by id.
    let body = json!({
        "name": format!(" {mark}one "), "logo_key": "partners/one.png", "description": "",
        "linkedin": "https://linkedin.com/company/one", "website": "HTTPS://one.example.org", "instagram": null,
        "interest_groups": [iot, iot, mob],
    });
    let res = t.json("POST", &format!("{P}/"), Some(&tok), &body).await;
    assert_eq!(res.general(), Some("Community partner created successfully."));
    let made = res.ok().clone();
    let id = partner_named(pool, &format!("{mark}one")).await;
    let mut want_groups = vec![iot.clone(), mob.clone()];
    want_groups.sort();
    assert_eq!(links(pool, &id).await, want_groups);
    let stored = expected(pool, "p.id = ?", "p.id", &[&id]).await.remove(0);
    let without_times = |v: &Value| {
        let mut v = v.clone();
        v.as_object_mut().unwrap().retain(|k, _| k != "created_at" && k != "updated_at");
        v
    };
    assert_eq!(without_times(&made), without_times(&stored));
    assert_eq!((made["description"].clone(), made["github"].clone()), (json!(""), Value::Null));
    assert_eq!(made["created_at"], made["updated_at"]);
    let users: (String, String) = sqlx::query_as("SELECT created_by, updated_by FROM community_partner WHERE id = ?")
        .bind(&id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(users, (admin.id.clone(), admin.id.clone()));
    assert_eq!(version().await, 42, "Django's IG list rebuilds");

    // An edit changes only what it sends; the links stay, rows and all.
    let link_rows = |pool: &sqlx::MySqlPool, id: &str| {
        let (pool, id) = (pool.clone(), id.to_owned());
        async move {
            sqlx::query_as::<_, (String, String)>(
                "SELECT ig_id, id FROM ig_community_partner_link WHERE community_partner_id = ? ORDER BY ig_id",
            )
            .bind(id)
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    let first = link_rows(pool, &id).await;
    let path = format!("{P}/{id}/");
    let res = t.json("PATCH", &path, Some(&tok), &json!({"name": format!("{mark}two")})).await;
    assert_eq!(res.general(), Some("Community partner updated."));
    assert_ne!(res.ok()["updated_at"], stored["updated_at"], "the edit time is new");
    assert_eq!(res.ok()["created_at"], stored["created_at"], "read back from the row");
    assert_eq!((res.ok()["name"].clone(), res.ok()["description"].clone()), (json!(format!("{mark}two")), json!("")));
    assert_eq!(link_rows(pool, &id).await, first);
    assert_eq!(version().await, 43);

    // New groups: the one that stays keeps its row.
    let res = t.json("PATCH", &path, Some(&tok), &json!({"interest_groups": [mob, pm]})).await;
    let shown: Vec<&str> =
        res.ok()["interest_groups"].as_array().unwrap().iter().map(|g| g["id"].as_str().unwrap()).collect();
    let mut want = vec![mob.as_str(), pm.as_str()];
    want.sort_unstable();
    assert_eq!(shown, want);
    let now = link_rows(pool, &id).await;
    let kept = |rows: &[(String, String)]| rows.iter().find(|(g, _)| *g == mob).cloned();
    assert_eq!(kept(&now), kept(&first), "the MOB link is the same row");
    // `null` and a form body.
    t.json("PATCH", &path, Some(&tok), &json!({"interest_groups": null})).await.ok();
    assert_eq!(links(pool, &id).await, Vec::<String>::new());
    let res = t.form("PATCH", &path, Some(&tok), "website=&linkedin=http%3A%2F%2Fl.example").await;
    assert_eq!((res.ok()["website"].clone(), res.ok()["linkedin"].clone()), (json!(""), json!("http://l.example")));
    let res = t.form("POST", &format!("{P}/"), Some(&tok), &format!("name={mark}form&interest_groups={uiux}")).await;
    assert_eq!(res.ok()["interest_groups"][0]["code"], "UIUX");

    // A delete takes the links with it; the id is then unknown.
    let res = t.json("DELETE", &path, Some(&tok), &json!({})).await;
    assert_eq!((res.general(), res.ok()), (Some("Community partner deleted."), &json!({})));
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM community_partner WHERE id = ?) + (SELECT COUNT(*) FROM ig_community_partner_link WHERE community_partner_id = ?)",
    )
    .bind(&id)
    .bind(&id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
    t.json("DELETE", &path, Some(&tok), &json!({})).await.assert_bad("Community partner not found.");
    t.json("PATCH", &path, Some(&tok), &json!({"name": "x"})).await.assert_bad("Community partner not found.");
    assert_eq!(version().await, 48, "one bump per saved write, none for a refused one");
    let (): () = redis::cmd("DEL").arg(&key).query_async(&mut redis).await.unwrap();
    cleanup(pool, mark).await;
}

#[tokio::test]
async fn fields_fail_like_drf() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let mark = "w1-cp-f-";
    cleanup(pool, mark).await;
    let tok = token(&admin(pool).await);
    let post = |body: Value| {
        let (t, tok) = (&t, &tok);
        async move { t.json("POST", &format!("{P}/"), Some(tok), &body).await }
    };
    let name = format!("{mark}ok");
    invalid(&post(json!({})).await, &json!({"name": ["This field is required."]}));
    invalid(&post(json!({"name": "  "})).await, &json!({"name": ["This field may not be blank."]}));
    invalid(&post(json!({"name": null})).await, &json!({"name": ["This field may not be null."]}));
    invalid(
        &post(json!({"name": "n".repeat(151)})).await,
        &json!({"name": ["Ensure this field has no more than 150 characters."]}),
    );
    invalid(
        &post(json!({"name": name, "logo_key": "k".repeat(256)})).await,
        &json!({"logo_key": ["Ensure this field has no more than 255 characters."]}),
    );
    // Links: http or https only (W1-B30).
    for (field, value) in [
        ("website", "javascript:alert(1)"),
        ("linkedin", "linkedin.com/x"),
        ("github", "https://"),
        ("instagram", "data:text/html,x"),
    ] {
        invalid(&post(json!({"name": name, field: value})).await, &json!({field: ["Enter a valid URL."]}));
    }
    // The groups field.
    invalid(
        &post(json!({"name": name, "interest_groups": "abc"})).await,
        &json!({"interest_groups": ["Expected a list of items but got type \"str\"."]}),
    );
    invalid(
        &post(json!({"name": name, "interest_groups": [" ", null, true]})).await,
        &json!({"interest_groups": {"0": ["This field may not be blank."], "1": ["This field may not be null."], "2": ["Not a valid string."]}}),
    );
    let iot = group(pool, "IOT").await;
    let upper = iot.to_uppercase();
    invalid(
        &post(json!({"name": name, "interest_groups": ["nope", iot, upper, "nope"]})).await,
        &json!({"interest_groups": [format!("Unknown interest group id(s): nope, {upper}, nope.")]}),
    );
    // Several fields at once, in the serializer's order; other shapes.
    let res = post(json!({"interest_groups": 3, "website": "ftp://x", "name": ""})).await;
    invalid(
        &res,
        &json!({"name": ["This field may not be blank."], "website": ["Enter a valid URL."], "interest_groups": ["Expected a list of items but got type \"int\"."]}),
    );
    invalid(
        &post(json!([1])).await,
        &json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]}),
    );
    invalid(&post(Value::Null).await, &json!({"non_field_errors": ["No data provided"]}));

    // A good create trims a link; an edit checks the same rules, after the id.
    let res = post(json!({"name": name, "instagram": " https://ig.example/x ", "interest_groups": [iot]})).await;
    assert_eq!(res.ok()["instagram"], "https://ig.example/x");
    let id = partner_named(pool, &name).await;
    let path = format!("{P}/{id}/");
    invalid(
        &t.json("PATCH", &path, Some(&tok), &json!({"name": null})).await,
        &json!({"name": ["This field may not be null."]}),
    );
    invalid(
        &t.json("PATCH", &path, Some(&tok), &json!({"website": "x"})).await,
        &json!({"website": ["Enter a valid URL."]}),
    );
    assert_eq!(t.json("PATCH", &path, Some(&tok), &json!({})).await.ok()["name"], name.as_str());
    let broken = request("PATCH", &format!("{P}/nope/"), Some(&tok))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{"))
        .unwrap();
    t.call(broken).await.assert_bad("Community partner not found.");
    let written: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM community_partner WHERE name LIKE CONCAT(?, '%')")
        .bind(mark)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(written, 1, "no failed write saved anything");
    assert_eq!(links(pool, &id).await, [iot]);
    cleanup(pool, mark).await;
}

#[tokio::test]
async fn links_stored_before_the_rule_may_stay() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let mark = "w1-cp-l-";
    cleanup(pool, mark).await;
    let tok = token(&admin(pool).await);
    let name = format!("{mark}old");
    t.json("POST", &format!("{P}/"), Some(&tok), &json!({"name": name})).await.ok();
    let id = partner_named(pool, &name).await;
    // A link Django stored before W1-B30 may come back unchanged, as the
    // dashboard sends every field; a new one must be a link.
    sqlx::query("UPDATE community_partner SET linkedin = 'linkedin.com/legacy' WHERE id = ?")
        .bind(&id)
        .execute(pool)
        .await
        .unwrap();
    let path = format!("{P}/{id}/");
    let mut every = json!({"name": name, "logo_key": null, "description": "d",
        "linkedin": "linkedin.com/legacy", "github": null, "website": "", "instagram": null});
    let res = t.json("PATCH", &path, Some(&tok), &every).await;
    assert_eq!((&res.ok()["linkedin"], &res.ok()["description"]), (&json!("linkedin.com/legacy"), &json!("d")));
    every["linkedin"] = json!("linkedin.com/other");
    invalid(&t.json("PATCH", &path, Some(&tok), &every).await, &json!({"linkedin": ["Enter a valid URL."]}));
    every["linkedin"] = json!("javascript:alert(1)");
    every["github"] = json!("linkedin.com/legacy");
    invalid(
        &t.json("PATCH", &path, Some(&tok), &every).await,
        &json!({"linkedin": ["Enter a valid URL."], "github": ["Enter a valid URL."]}),
    );
    // A create has nothing stored to keep.
    invalid(
        &t.json(
            "POST",
            &format!("{P}/"),
            Some(&tok),
            &json!({"name": format!("{mark}new"), "linkedin": "linkedin.com/legacy"}),
        )
        .await,
        &json!({"linkedin": ["Enter a valid URL."]}),
    );
    cleanup(pool, mark).await;
}

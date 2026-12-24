//! Affiliations on `dashboard/affiliation/` and the organisation set.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{A, O, affiliation, drop_marked, mark, organisation};
use crate::common::{Res, TestApp, admin, someone, token};

const TAKEN: &str = "Affiliation already exist";

/// `(action, actor, old_data, new_data)` of the audit rows about `id`.
async fn audits(pool: &MySqlPool, id: &str) -> Vec<(String, String, Option<Value>, Option<Value>)> {
    let rows: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT action_type, actor_user_id, CAST(old_data AS CHAR), CAST(new_data AS CHAR) FROM system_action_log
          WHERE entity_name = 'org_affiliation' AND entity_id = ? ORDER BY created_at, id",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .unwrap();
    let parse = |t: Option<String>| t.map(|t| serde_json::from_str(&t).unwrap());
    rows.into_iter().map(|(a, b, o, n)| (a, b, parse(o), parse(n))).collect()
}

/// The id of the affiliation titled `title`.
async fn id_of(pool: &MySqlPool, title: &str) -> String {
    sqlx::query_scalar("SELECT id FROM org_affiliation WHERE title = ?").bind(title).fetch_one(pool).await.unwrap()
}

#[track_caller]
fn general_errors(res: &Res) -> &Value {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    &res.json["message"]["general"][0]
}

#[tokio::test]
async fn the_dashboard_list_is_for_admins_and_counts_organisations() {
    let Some(t) = TestApp::start().await else { return };
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let a = affiliation(&t.pool, &format!("{m} a"), &admin).await;
    let b = affiliation(&t.pool, &format!("{m} b"), &admin).await;
    organisation(&t.pool, &format!("{m} college"), &a, &admin).await;
    organisation(&t.pool, &format!("{m} college 2"), &a, &admin).await;

    let res = t.get(&format!("{A}/?search={m}&sortBy=-title"), Some(&tok)).await;
    let page = res.ok();
    let at: chrono::NaiveDateTime = sqlx::query_scalar("SELECT created_at FROM org_affiliation WHERE id = ?")
        .bind(&a)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let at = at.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let who: String = sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?")
        .bind(&admin.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(page["data"][0]["id"], json!(b));
    assert_eq!(page["data"][0]["organization_count"], 0);
    assert_eq!(
        page["data"][1],
        json!({"id": a, "title": format!("{m} a"), "organization_count": 2, "created_by": who, "updated_by": who,
               "updated_at": at, "created_at": at})
    );
    assert_eq!(page["pagination"]["count"], 2);
    let res = t.get(&format!("{A}/?search={m}"), Some(&tok)).await;
    let mut ids = vec![a.clone(), b.clone()];
    ids.sort();
    let got: Vec<&str> = res.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(got, ids, "id order by default");
    let res = t.get(&format!("{A}/"), Some(&token(&someone(&t.pool).await))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "Admins only (W3-ROL-16)");
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn the_organisation_lists_show_options_and_every_name_by_title() {
    let Some(t) = TestApp::start().await else { return };
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let mut made = Vec::new();
    // Ids in the reverse of title order, so the two orders differ.
    for (i, suffix) in ["b", "a", "0"].into_iter().enumerate() {
        let (title, id) = (format!("{m} {suffix}"), format!("{m}-{i}"));
        let made_id = affiliation(&t.pool, &title, &admin).await;
        sqlx::query("UPDATE org_affiliation SET id = ? WHERE id = ?")
            .bind(&id)
            .bind(made_id)
            .execute(&t.pool)
            .await
            .unwrap();
        made.push((id, title));
    }
    let by_id = made.clone();
    for path in ["show", "create"] {
        let res = t.get(&format!("{O}/{path}/?search={m}"), Some(&tok)).await;
        let expected: Vec<Value> = by_id.iter().map(|(id, title)| json!({"value": id, "label": title})).collect();
        assert_eq!(res.ok()["data"], json!(expected), "{path}");
        let res = t.get(&format!("{O}/{path}/?search={}", made[0].0), Some(&tok)).await;
        assert_eq!(res.ok()["data"].as_array().unwrap().len(), 1, "ids are searched");
    }
    let res = t.get("dashboard/organisation/affiliation/list/", Some(&tok)).await;
    let mine: Vec<Value> =
        res.ok().as_array().unwrap().iter().filter(|r| r["title"].as_str().unwrap().starts_with(&m)).cloned().collect();
    let expected: Vec<Value> = [2, 1, 0].iter().map(|&i| json!({"id": made[i].0, "title": made[i].1})).collect();
    assert_eq!(mine, expected, "by title");
    let learner = token(&someone(&t.pool).await);
    for path in [format!("{O}/show/"), "dashboard/organisation/affiliation/list/".to_owned()] {
        assert_eq!(t.get(&path, Some(&learner)).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn creates_trim_refuse_taken_titles_and_answer_per_route_set() {
    let Some(t) = TestApp::start().await else { return };
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();

    let res = t.json("POST", &format!("{A}/"), Some(&tok), &json!({"title": format!("  {m} dash ")})).await;
    assert_eq!(*res.ok(), json!({"title": format!("{m} dash")}));
    assert_eq!(res.general(), Some(format!("{m} dash Affiliation created successfully").as_str()));
    let dash = id_of(&t.pool, &format!("{m} dash")).await;
    assert_eq!(
        audits(&t.pool, &dash).await,
        [("ORG_CREATE".to_owned(), admin.id.clone(), None, Some(json!({"title": format!("{m} dash")})))]
    );
    let res = t.json("POST", &format!("{O}/show/"), Some(&tok), &json!({"title": format!("{m} org")})).await;
    assert_eq!(*res.ok(), json!({}));
    assert_eq!(res.general(), Some(format!("{m} org added successfully").as_str()));

    for (path, title) in
        [(format!("{O}/create/"), format!("{} ORG", m.to_uppercase())), (format!("{A}/"), format!("{m} DASH"))]
    {
        let res = t.json("POST", &path, Some(&tok), &json!({"title": title})).await;
        assert_eq!(*general_errors(&res), json!({"title": [TAKEN]}), "{path}");
    }
    let post = |body: Value| {
        let (t, tok) = (&t, tok.clone());
        async move { t.json("POST", &format!("{A}/"), Some(&tok), &body).await }
    };
    assert_eq!(*general_errors(&post(json!({"title": " "})).await), json!({"title": ["This field may not be blank."]}));
    assert_eq!(*general_errors(&post(json!({})).await), json!({"title": ["This field is required."]}));
    let res = post(json!({"title": "x".repeat(76)})).await;
    assert_eq!(*general_errors(&res), json!({"title": ["Ensure this field has no more than 75 characters."]}));
    let res = post(json!(["not", "an", "object"])).await;
    assert!(general_errors(&res)["non_field_errors"].is_array(), "{}", res.json);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM org_affiliation WHERE title LIKE ?")
        .bind(format!("{m}%"))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(n, 2);
    let res =
        t.json("POST", &format!("{O}/create/"), Some(&token(&someone(&t.pool).await)), &json!({"title": m})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn edits_may_keep_their_own_title_and_spread_errors_into_the_message() {
    let Some(t) = TestApp::start().await else { return };
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let x = affiliation(&t.pool, &format!("{m} x"), &admin).await;
    affiliation(&t.pool, &format!("{m} y"), &admin).await;
    let renamed = format!("{m} x2");

    let res = t.json("PUT", &format!("{A}/{x}/"), Some(&tok), &json!({"title": format!(" {renamed} ")})).await;
    res.ok();
    assert_eq!(res.general(), Some(format!("{renamed} Edited Successfully").as_str()));
    let saved: (String, String) = sqlx::query_as("SELECT title, updated_by FROM org_affiliation WHERE id = ?")
        .bind(&x)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(saved, (renamed.clone(), admin.id.clone()));
    let expected = (
        "ORG_UPDATE".to_owned(),
        admin.id.clone(),
        Some(json!({"title": format!("{m} x")})),
        Some(json!({"title": renamed})),
    );
    assert_eq!(audits(&t.pool, &x).await, std::slice::from_ref(&expected));
    // The unchanged title is the row's own (W3-ORG-14), and changes nothing worth a row.
    for path in ["edit", "delete"] {
        let res = t.json("PUT", &format!("{O}/{path}/{x}/"), Some(&tok), &json!({"title": renamed})).await;
        res.ok();
        assert_eq!(res.general(), Some(format!("{renamed} Edited Successfully").as_str()));
    }
    assert_eq!(audits(&t.pool, &x).await, [expected]);

    let res = t
        .json("PUT", &format!("{O}/edit/{x}/"), Some(&tok), &json!({"title": format!("{} Y", m.to_uppercase())}))
        .await;
    assert_eq!((res.status, res.json["message"]["title"].clone()), (StatusCode::BAD_REQUEST, json!([TAKEN])));
    let res = t.json("PUT", &format!("{A}/{x}/"), Some(&tok), &json!({})).await;
    assert_eq!(res.json["message"]["title"], json!(["This field is required."]), "{}", res.json);
    for body in [json!({"title": "z"}), json!({})] {
        t.json("PUT", &format!("{A}/no-such-id/"), Some(&tok), &body).await.assert_bad("Invalid affiliation id");
    }
    let res = t.json("PUT", &format!("{O}/edit/no-such-id/"), Some(&tok), &json!({"title": "z"})).await;
    res.assert_bad("Invalid affiliation");
    let res = t.json("PUT", &format!("{A}/{x}/"), Some(&token(&someone(&t.pool).await)), &json!({"title": "z"})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn deletes_are_refused_while_organisations_use_the_affiliation() {
    let Some(t) = TestApp::start().await else { return };
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let used = affiliation(&t.pool, &format!("{m} used"), &admin).await;
    organisation(&t.pool, &format!("{m} college"), &used, &admin).await;
    let refusal = "This affiliation is in use (organisations: 1) and cannot be deleted.";
    for path in [format!("{A}/{used}/"), format!("{O}/edit/{used}/"), format!("{O}/delete/{used}/")] {
        t.json("DELETE", &path, Some(&tok), &json!({})).await.assert_bad(refusal);
    }
    for path in [format!("{A}/no-such-id/"), format!("{O}/delete/no-such-id/")] {
        t.json("DELETE", &path, Some(&tok), &json!({})).await.assert_bad("Invalid affiliation id");
    }
    let res = t.json("DELETE", &format!("{A}/{used}/"), Some(&token(&someone(&t.pool).await)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let mut gone = Vec::new();
    for path in [A.to_owned(), format!("{O}/delete")] {
        let title = format!("{m} free {}", gone.len());
        let free = affiliation(&t.pool, &title, &admin).await;
        let res = t.json("DELETE", &format!("{path}/{free}/"), Some(&tok), &json!({})).await;
        res.ok();
        assert_eq!(res.general(), Some(format!("{title} Deleted Successfully").as_str()));
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM org_affiliation WHERE id = ?")
            .bind(&free)
            .fetch_one(&t.pool)
            .await
            .unwrap();
        assert_eq!(left, 0);
        assert_eq!(
            audits(&t.pool, &free).await,
            [("ORG_DELETE".to_owned(), admin.id.clone(), Some(json!({"title": title})), None)]
        );
        gone.push(free);
    }
    let gone: Vec<&str> = gone.iter().map(String::as_str).collect();
    drop_marked(&t.pool, &m, &gone).await;
}

#[tokio::test]
async fn pairs_django_could_not_serve_answer_405() {
    let Some(t) = TestApp::start().await else { return };
    let tok = token(&admin(&t.pool).await);
    let pairs = [
        ("PUT", format!("{A}/")),
        ("DELETE", format!("{A}/")),
        ("GET", format!("{A}/some-id/")),
        ("POST", format!("{A}/some-id/")),
        ("PUT", format!("{O}/show/")),
        ("DELETE", format!("{O}/create/")),
        ("GET", format!("{O}/edit/some-id/")),
        ("POST", format!("{O}/delete/some-id/")),
        ("POST", "dashboard/organisation/affiliation/list/".to_owned()),
    ];
    for (method, path) in pairs {
        let res = t.json(method, &path, Some(&tok), &json!({})).await;
        assert_eq!(
            (res.status.as_u16(), res.general()),
            (405, Some(format!("Method \"{method}\" not allowed.").as_str())),
            "{method} {path}"
        );
    }
}

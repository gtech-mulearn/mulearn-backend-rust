//! The learner side of problem statements: the public feed and detail,
//! trying, submitting and withdrawing under the deadline rules, and the
//! statements of a company that is not verified (W4-PRJ-8).

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{PS, People, assert_failure, company, drop_statements, interaction, mark, statement};
use crate::common::{TestApp, adding_accounts};

/// The feed's ids for this query, and the first row.
async fn feed(t: &TestApp, query: &str, tok: Option<&str>) -> (Vec<String>, Value) {
    let res = t.get(&format!("{PS}/?{query}"), tok).await;
    let rows = res.ok()["data"].as_array().unwrap().clone();
    let mut ids: Vec<String> = rows.iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect();
    ids.sort();
    (ids, rows.first().cloned().unwrap_or_default())
}

#[tokio::test]
async fn learners_see_live_published_statements_only() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "psfeed", 2).await;
    let m = mark("feed");
    let pending = company(&t.pool, &p.users[1], "pending", &format!("{m}co")).await;
    let open = statement(&t.pool, &p.users[0], None, "Published", Some(48), &format!("{m} open")).await;
    let closed = statement(&t.pool, &p.users[0], None, "Published", Some(-1), &format!("{m} closed")).await;
    let draft = statement(&t.pool, &p.users[0], None, "Draft", None, &format!("{m} draft")).await;
    let hidden = statement(&t.pool, &p.users[1], Some(&pending), "Published", None, &format!("{m} hidden")).await;
    let mut live = vec![open.clone(), closed.clone()];
    live.sort();
    let (ids, first) = feed(&t, &format!("search={m}"), None).await;
    assert_eq!(ids, live, "no draft, no statement of an unverified company");
    let keys: Vec<&str> = first.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "title",
            "description",
            "category",
            "skills",
            "deadline",
            "status",
            "source",
            "company",
            "creator",
            "is_open",
            "interaction_counts",
            "my_interaction",
            "created_at",
            "updated_at",
            "published_at"
        ]
    );
    assert_eq!(first["my_interaction"], Value::Null);
    assert_eq!(feed(&t, &format!("search={m}&open_only=true"), None).await.0, std::slice::from_ref(&open));
    assert_eq!(
        feed(&t, &format!("search={m}&skill=%20ux%20RESEARCH%20&category=iot"), None).await.0,
        live,
        "case-insensitive"
    );
    assert_eq!(feed(&t, &format!("search={m}&source=MULEARN"), None).await.0, live, "W4-PRJ-9");
    assert_eq!(feed(&t, &format!("search={m}&source=COMPANY"), None).await.0, Vec::<String>::new(), "W4-PRJ-9");
    assert_eq!(feed(&t, &format!("search={m}&skill=python"), None).await.0, Vec::<String>::new());
    for id in [&draft, &hidden] {
        let res = t.get(&format!("{PS}/{id}/"), Some(p.tok(0))).await;
        assert_failure(&res, StatusCode::NOT_FOUND, "Problem statement not found.");
        let res = t.json("PUT", &format!("{PS}/{id}/interaction/"), Some(p.tok(0)), &json!({})).await;
        assert_failure(&res, StatusCode::NOT_FOUND, "Problem statement not found.");
    }
    sqlx::query("UPDATE company SET status = 'verified' WHERE id = ?").bind(&pending).execute(&t.pool).await.unwrap();
    let res = t.get(&format!("{PS}/{hidden}/"), None).await;
    assert_eq!(
        res.ok()["company"],
        json!({"id": pending, "name": format!("{m}co"), "logo": null}),
        "shown once verified"
    );
    let res = t.get(&format!("{PS}/{open}/"), Some("not-a-token")).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "a refused token is not anonymous: {}", res.json);
    drop_statements(&t.pool, &[open, closed, draft, hidden]).await;
    p.drop(&t.pool).await;
}

#[tokio::test]
async fn a_learner_tries_submits_and_withdraws_before_the_deadline() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "pstry", 2).await;
    let m = mark("try");
    let id = statement(&t.pool, &p.users[1], None, "Published", None, &format!("{m} open")).await;
    let base = format!("{PS}/{id}/");
    let empty =
        json!({"status": null, "submission_url": null, "submitted_at": null, "created_at": null, "updated_at": null});
    assert_eq!(t.get(&format!("{base}interaction/"), Some(p.tok(0))).await.ok(), &empty);
    let res = t.json("PUT", &format!("{base}interaction/"), Some(p.tok(0)), &json!({"status": "Submitted"})).await;
    assert_eq!(res.json["message"], json!({"general": [], "status": ["\"Submitted\" is not a valid choice."]}));
    let res = t.json("PUT", &format!("{base}interaction/"), Some(p.tok(0)), &json!({})).await;
    assert_eq!(res.general(), Some("Interaction saved."));
    assert_eq!(res.ok(), &json!({"status": "Trying", "counts": {"Trying": 1, "Submitted": 0}}));
    let (ids, row) = feed(&t, &format!("search={m}"), Some(p.tok(0))).await;
    assert_eq!((ids, row["my_interaction"].clone()), (vec![id.clone()], json!("Trying")));
    let res =
        t.json("PUT", &format!("{base}submission/"), Some(p.tok(0)), &json!({"submission_url": "ftp://x.org"})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    let res = t
        .json(
            "PUT",
            &format!("{base}submission/"),
            Some(p.tok(0)),
            &json!({"submission_url": " https://github.com/a/b "}),
        )
        .await;
    assert_eq!(res.general(), Some("Submission saved."));
    let saved = res.ok().clone();
    assert_eq!(
        (saved["status"].as_str(), saved["submission_url"].as_str()),
        (Some("Submitted"), Some("https://github.com/a/b"))
    );
    assert_eq!(saved["counts"], json!({"Trying": 0, "Submitted": 1}));
    let mine = t.get(&format!("{base}interaction/"), Some(p.tok(0))).await.ok().clone();
    for key in ["status", "submission_url", "submitted_at", "created_at", "updated_at"] {
        assert_eq!(mine[key], saved[key], "{key}");
    }
    let res = t.json("PUT", &format!("{base}interaction/"), Some(p.tok(0)), &json!({"status": "Trying"})).await;
    assert_eq!(res.ok()["status"], "Submitted", "never downgraded");
    assert_eq!(
        t.get(&format!("{base}interaction/counts/"), Some(p.tok(1))).await.ok(),
        &json!({"Trying": 0, "Submitted": 1})
    );
    assert_eq!(
        t.json("DELETE", &format!("{base}submission/"), Some(p.tok(0)), &json!({})).await.general(),
        Some("Submission withdrawn.")
    );
    let res = t.json("DELETE", &format!("{base}submission/"), Some(p.tok(0)), &json!({})).await;
    assert_failure(&res, StatusCode::NOT_FOUND, "You have no submission for this problem statement.");
    assert_eq!(t.get(&format!("{base}interaction/"), Some(p.tok(0))).await.ok()["submission_url"], Value::Null);
    sqlx::query("UPDATE problem_statement SET status = 'Unpublished' WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = t.json("DELETE", &format!("{base}interaction/"), Some(p.tok(0)), &json!({})).await;
    assert_eq!(res.general(), Some("Interaction removed."), "a learner may always leave");
    let res = t.json("DELETE", &format!("{base}interaction/"), Some(p.tok(0)), &json!({})).await;
    assert_failure(&res, StatusCode::NOT_FOUND, "You have no interaction with this problem statement.");
    drop_statements(&t.pool, &[id]).await;
    p.drop(&t.pool).await;
}

#[tokio::test]
async fn the_deadline_closes_writes_and_locks_submissions() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "psdue", 2).await;
    let id = statement(&t.pool, &p.users[1], None, "Published", Some(-1), &mark("due")).await;
    interaction(&t.pool, &id, &p.users[0], Some("https://github.com/a/b")).await;
    let base = format!("{PS}/{id}/");
    let res = t.json("PUT", &format!("{base}interaction/"), Some(p.tok(1)), &json!({})).await;
    assert_failure(&res, StatusCode::CONFLICT, "This problem statement is no longer accepting interactions.");
    let res = t
        .json(
            "PUT",
            &format!("{base}submission/"),
            Some(p.tok(1)),
            &json!({"submission_url": "https://github.com/c/d"}),
        )
        .await;
    assert_failure(&res, StatusCode::CONFLICT, "This problem statement is no longer accepting submissions.");
    for path in ["interaction/", "submission/"] {
        let res = t.json("DELETE", &format!("{base}{path}"), Some(p.tok(0)), &json!({})).await;
        assert_failure(
            &res,
            StatusCode::CONFLICT,
            "The deadline has passed; your submission can no longer be changed.",
        );
    }
    let res = t.get(&format!("{base}interaction/counts/"), None).await;
    assert!(res.status.is_client_error() && res.json["hasError"] == true, "the counts need a login: {}", res.json);
    drop_statements(&t.pool, &[id]).await;
    p.drop(&t.pool).await;
}

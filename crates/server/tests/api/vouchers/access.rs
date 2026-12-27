//! Who may call: the `voucher.*` actions (Admins, Fellow, Associate) on every
//! route; the pairs Django always failed are 405 (W5-KV-16).

use axum::http::StatusCode;
use serde_json::json;

use super::{ADMIN, Crew, HOLDER, KV, PLAIN, op, upload};
use crate::common::{Res, drop_account, grant, throwaway, token};
use crate::openapi::conforms;

#[track_caller]
fn refused(res: &Res, code: u16) {
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    assert_eq!(res.json["statusCode"], code, "{}", res.json);
}

#[tokio::test]
async fn every_route_needs_voucher_manage() {
    let Some(c) = Crew::start().await else { return };
    let (_, tag) = c.task("x", false).await;
    let body = json!({"user": c.muid(HOLDER), "task": tag, "karma": 2, "month": "May", "week": "W1"});
    for tok in [None, Some("not-a-token")] {
        let res = c.t.get(&format!("{KV}/"), tok).await;
        refused(&res, 1000);
        conforms("GET", &op(""), &res);
        refused(&c.t.json("POST", &format!("{KV}/create/"), tok, &body).await, 1000);
    }
    for path in ["", "create/", "export/", "base-template/"] {
        let res = c.get(path, PLAIN).await;
        refused(&res, 403);
        if path != "create/" {
            conforms("GET", &op(path), &res); // the documented paths; create/ lists as an alias
        }
    }
    let res = c.json("POST", "create/", PLAIN, &body).await;
    refused(&res, 403);
    conforms("POST", &op("create/"), &res);
    refused(&c.json("PATCH", "update/x/", PLAIN, &json!({"new_karma": 3})).await, 403);
    refused(&c.json("DELETE", "delete/x/", PLAIN, &json!({})).await, 403);
    refused(&upload(&c, PLAIN, "voucher_log", b"x").await, 403);
    let none: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM voucher_log WHERE user_id = ?")
        .bind(c.id(HOLDER))
        .fetch_one(c.pool())
        .await
        .unwrap();
    assert_eq!(none, 0);

    // An Associate issues; so does an Admin.
    let associate = throwaway(c.pool(), "w5v").await;
    grant(c.pool(), &associate, "Associate", true, true).await;
    let res = c.t.json("POST", &format!("{KV}/create/"), Some(&token(&associate)), &body).await;
    assert_eq!(res.general(), Some("Voucher created successfully"), "{}", res.json);
    assert_eq!(c.get("", ADMIN).await.status, StatusCode::OK);
    drop_account(c.pool(), &associate).await;
    c.finish().await;
}

#[tokio::test]
async fn the_pairs_django_always_failed_are_not_routed() {
    let Some(c) = Crew::start().await else { return };
    for (method, path) in [
        ("PATCH", ""),
        ("DELETE", ""),
        ("PATCH", "create/"),
        ("DELETE", "create/"),
        ("GET", "update/x/"),
        ("POST", "update/x/"),
        ("GET", "delete/x/"),
        ("POST", "delete/x/"),
        ("GET", "import/"),
        ("POST", "export/"),
        ("POST", "base-template/"),
    ] {
        let res = c.json(method, path, ADMIN, &json!({})).await;
        assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
    }
    c.finish().await;
}

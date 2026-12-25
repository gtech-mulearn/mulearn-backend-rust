//! `manage-interns/`: who may call each route, and what a Lead sees.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{Cast, MI, start};
use crate::common::token;

/// The ids in a page of rows keyed `user`.
fn users(v: &Value) -> Vec<String> {
    v["data"].as_array().unwrap().iter().map(|r| r["user"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn every_route_takes_intern_manage_and_a_lead_sees_only_their_team() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "mga", 5).await;
    let (a, b) = (cast.team(&t.pool, true).await, cast.team(&t.pool, true).await);
    cast.join(&t.pool, &core, 0, &a, true).await;
    cast.join(&t.pool, &core, 1, &a, false).await;
    cast.join(&t.pool, &core, 2, &b, true).await;
    cast.join(&t.pool, &core, 3, &b, false).await;
    let admin = token(&cast.admin);
    let reads = [
        "interns/",
        "interns/export/",
        "interns/import/template/",
        "status/",
        "teams/",
        "tasks/",
        "leave/",
        "reviews/timesheets/",
        "reviews/monthly/",
        "reviews/timesheets/missing/",
        "reviews/timesheets/missing/export/",
        "reviews/monthly/missing/",
        "reviews/monthly/missing/export/",
    ];
    for path in reads {
        for (who, tok, allowed) in [("admin", admin.as_str(), true), ("lead", cast.tok(0), true)] {
            let res = t.get(&format!("{MI}/{path}"), Some(tok)).await;
            assert_eq!(res.status == StatusCode::OK, allowed, "{who} {path}: {}", res.json);
        }
        for (who, tok) in [("intern", cast.tok(1)), ("learner", cast.tok(4))] {
            let res = t.get(&format!("{MI}/{path}"), Some(tok)).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN, "{who} {path}");
        }
        assert_eq!(t.get(&format!("{MI}/{path}"), None).await.status, StatusCode::FORBIDDEN, "{path}");
    }

    let lead = t.get(&format!("{MI}/interns/?team_id={b}"), Some(cast.tok(0))).await;
    let mut seen = users(lead.ok());
    seen.sort();
    let mut own = vec![cast.id(0).to_owned(), cast.id(1).to_owned()];
    own.sort();
    assert_eq!(seen, own, "a Lead's team_id filter is ignored");
    let res = t.get(&format!("{MI}/interns/?team_id={b}"), Some(&admin)).await;
    let mut seen = users(res.ok());
    seen.sort();
    let mut other = vec![cast.id(2).to_owned(), cast.id(3).to_owned()];
    other.sort();
    assert_eq!(seen, other);
    let res = t.get(&format!("{MI}/interns/{}/", cast.id(3)), Some(cast.tok(0))).await;
    res.assert_bad("Intern not found.");
    t.get(&format!("{MI}/interns/{}/", cast.id(1)), Some(cast.tok(0))).await.ok();
    let res = t.get(&format!("{MI}/status/"), Some(cast.tok(0))).await;
    assert_eq!(res.ok()["total_interns"], 2);
    let res = t.get(&format!("{MI}/teams/{b}/"), Some(cast.tok(0))).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "another team is hidden: {}", res.json);

    // Admins only.
    for (method, path) in [
        ("POST", "teams/".to_owned()),
        ("DELETE", format!("teams/{a}/")),
        ("POST", format!("teams/{a}/activate/")),
        ("POST", "interns/reassign/".to_owned()),
    ] {
        let res = t.json(method, &format!("{MI}/{path}"), Some(cast.tok(0)), &json!({})).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{method} {path}");
    }

    // The pairs Django always failed answer 405 (W4-INT-11, W4-INT-12).
    for (method, path) in [
        ("POST", "tasks/some-id/"),
        ("PATCH", "tasks/"),
        ("DELETE", "tasks/"),
        ("POST", "interns/some-id/"),
        ("PATCH", "interns/"),
        ("DELETE", "interns/"),
        ("POST", "teams/some-id/"),
        ("PATCH", "teams/"),
        ("DELETE", "teams/"),
    ] {
        let res = t.json(method, &format!("{MI}/{path}"), Some(&admin), &json!({})).await;
        assert_eq!(
            (res.status.as_u16(), res.general()),
            (405, Some(format!("Method \"{method}\" not allowed.").as_str())),
            "{method} {path}"
        );
    }
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn a_lead_without_a_team_manages_no_one() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "mgn", 2).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, true).await;
    cast.join(&t.pool, &core, 1, &team, false).await;
    // The Lead's membership ends; the role link stays.
    sqlx::query("UPDATE user_intern_team_link SET is_current = 0 WHERE user_id = ?")
        .bind(cast.id(0))
        .execute(&t.pool)
        .await
        .unwrap();
    core.permissions.invalidate_many(&[cast.id(0)]).await;
    let res = t.get(&format!("{MI}/interns/"), Some(cast.tok(0))).await;
    assert_eq!(users(res.ok()), Vec::<String>::new());
    assert_eq!(t.get(&format!("{MI}/status/"), Some(cast.tok(0))).await.ok()["total_interns"], 0);
    let res = t.get(&format!("{MI}/interns/{}/", cast.id(1)), Some(cast.tok(0))).await;
    res.assert_bad("Intern not found.");
    cast.finish(&t.pool).await;
}

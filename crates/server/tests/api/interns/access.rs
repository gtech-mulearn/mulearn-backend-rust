//! Who gets in: the token, then each route's role (`intern.self`,
//! `intern.board`, `intern.minutes_read`, `intern.manage`), and the method
//! and path combinations Django always failed on, which stay unregistered
//! (W4-INT-11, W4-INT-12).

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use serde_json::json;

use super::{Cast, I, start};
use crate::common::{TestApp, grant, suspended, token};
use crate::projects::{assert_405, assert_failure};

const X: &str = "00000000-0000-0000-0000-000000000000";

/// The routes `intern.self` gates.
fn intern_routes() -> Vec<(&'static str, String)> {
    let paths = [
        ("GET", "timesheets/".to_owned()),
        ("POST", "timesheets/".to_owned()),
        ("GET", "timesheets/prefill/".to_owned()),
        ("GET", "timesheets/today/".to_owned()),
        ("GET", "timesheets/history/".to_owned()),
        ("GET", format!("timesheets/{X}/")),
        ("PATCH", format!("timesheets/{X}/")),
        ("GET", "monthly-reviews/".to_owned()),
        ("POST", "monthly-reviews/".to_owned()),
        ("GET", "monthly-reviews/prefill/".to_owned()),
        ("GET", "monthly-reviews/current/".to_owned()),
        ("GET", "monthly-reviews/history/".to_owned()),
        ("GET", format!("monthly-reviews/{X}/")),
        ("PATCH", format!("monthly-reviews/{X}/")),
        ("GET", "overview/status/".to_owned()),
        ("GET", "overview/activity/".to_owned()),
        ("GET", "overview/leaderboard/top/".to_owned()),
        ("GET", "tasks/mine/".to_owned()),
        ("PATCH", format!("tasks/{X}/")),
        ("PATCH", format!("tasks/{X}/submit/")),
        ("GET", format!("tasks/{X}/detail/")),
        ("GET", "leave/".to_owned()),
        ("POST", "leave/".to_owned()),
        ("GET", "leave/history/".to_owned()),
        ("GET", "leave/balance/".to_owned()),
        ("GET", format!("leave/{X}/")),
        ("PATCH", format!("leave/{X}/")),
        ("GET", format!("leave/{X}/cancel/")),
        ("PATCH", format!("leave/{X}/cancel/")),
        ("GET", "team/members/".to_owned()),
    ];
    paths.into_iter().map(|(m, p)| (m, format!("{I}/{p}"))).collect()
}

/// The routes Admins share: the board, the team list, then the minutes.
fn shared_routes() -> Vec<(&'static str, String)> {
    let paths = [
        ("GET", "leaderboard/".to_owned()),
        ("GET", "leaderboard/me/".to_owned()),
        ("GET", "teams/".to_owned()),
        ("GET", "minutes/".to_owned()),
        ("GET", format!("minutes/{X}/")),
        ("POST", "minutes/".to_owned()),
        ("PUT", format!("minutes/{X}/")),
        ("DELETE", format!("minutes/{X}/")),
    ];
    paths.into_iter().map(|(m, p)| (m, format!("{I}/{p}"))).collect()
}

#[tokio::test]
async fn anonymous_callers_are_asked_for_a_token() {
    let Some(t) = TestApp::start().await else { return };
    let all = intern_routes().into_iter().chain(shared_routes());
    for (method, path) in all {
        let res = t.json(method, &path, None, &json!({})).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{method} {path}");
        assert_eq!(res.general(), Some("Invalid token header"), "{method} {path}");
    }
}

#[tokio::test]
async fn each_role_reaches_only_its_routes() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "acc", 4).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    grant(&t.pool, &cast.users[1], "Admins", true, true).await;
    grant(&t.pool, &cast.users[2], "Intern Lead", true, true).await;
    // An unverified Intern link grants nothing (F-Q3, W4-INT-7).
    grant(&t.pool, &cast.users[3], "Intern", false, true).await;

    for (method, path) in intern_routes().into_iter().chain(shared_routes()) {
        let res = t.json(method, &path, Some(cast.tok(3)), &json!({})).await;
        assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    }
    for (method, path) in intern_routes() {
        let intern = t.json(method, &path, Some(cast.tok(0)), &json!({})).await;
        assert_ne!(intern.status, StatusCode::FORBIDDEN, "{method} {path}: {}", intern.json);
        for i in [1, 2] {
            let res = t.json(method, &path, Some(cast.tok(i)), &json!({})).await;
            assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
        }
    }
    let shared = shared_routes();
    // The Intern and the Admin read the board and the teams; the Lead does not.
    for (method, path) in &shared[..3] {
        for i in [0, 1] {
            assert_ne!(
                t.json(method, path, Some(cast.tok(i)), &json!({})).await.status,
                StatusCode::FORBIDDEN,
                "{path}"
            );
        }
        assert_failure(
            &t.json(method, path, Some(cast.tok(2)), &json!({})).await,
            StatusCode::FORBIDDEN,
            ROLE_REQUIRED_MESSAGE,
        );
    }
    // All three read minutes; only the Admin and the Lead write them.
    for (method, path) in &shared[3..] {
        for i in [1, 2] {
            assert_ne!(
                t.json(method, path, Some(cast.tok(i)), &json!({})).await.status,
                StatusCode::FORBIDDEN,
                "{path}"
            );
        }
        let res = t.json(method, path, Some(cast.tok(0)), &json!({})).await;
        if *method == "GET" {
            assert_ne!(res.status, StatusCode::FORBIDDEN, "{path}");
        } else {
            assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
        }
    }
    // An Admin is not on the board.
    t.get(&format!("{I}/leaderboard/me/"), Some(cast.tok(1))).await.assert_bad("Not found in leaderboard.");
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn a_suspended_intern_is_turned_away() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "acs", 1).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    suspended(&t.pool, cast.id(0), true).await;
    let res = t.get(&format!("{I}/overview/status/"), Some(&token(&cast.users[0]))).await;
    assert_eq!((res.status, res.json["statusCode"].clone()), (StatusCode::FORBIDDEN, json!(1000)), "{}", res.json);
    assert_eq!(res.general(), Some(platform::token::TOKEN_INVALID_MESSAGE));
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn the_always_failing_combinations_stay_unregistered() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "a405", 1).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, true).await;
    let combos: Vec<(&str, String)> = [
        // W4-INT-11: TypeError on Django.
        ("PATCH", "timesheets/".to_owned()),
        ("POST", format!("timesheets/{X}/")),
        ("POST", format!("leave/{X}/")),
        ("POST", format!("leave/{X}/cancel/")),
        ("PUT", "minutes/".to_owned()),
        ("DELETE", "minutes/".to_owned()),
        ("POST", format!("minutes/{X}/")),
        // W4-INT-12: always 400 on Django.
        ("PATCH", "monthly-reviews/".to_owned()),
        ("POST", format!("monthly-reviews/{X}/")),
        ("PATCH", "leave/".to_owned()),
    ]
    .into_iter()
    .map(|(m, p)| (m, format!("{I}/{p}")))
    .collect();
    assert_405(&t, Some(cast.tok(0)), &combos).await;
    cast.finish(&t.pool).await;
}

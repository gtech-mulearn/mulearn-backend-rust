use serde_json::Value;

use crate::common::{ON_BOARD, PUBLIC, Pending, TestApp, pick, put_picture};

fn rows(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap_or_else(|| panic!("expected a list: {v}"))
}

fn karma(row: &Value) -> i64 {
    row["total_karma"].as_i64().unwrap()
}

#[tokio::test]
async fn student_boards_rank_page_and_search() {
    let Some(pending) = Pending::new(&[]).await else { return };
    // A picture for the top all-time student, present before the first build.
    let top = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(format!(
        "SELECT u.id FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id WHERE {ON_BOARD}
         ORDER BY w.karma DESC, w.updated_at DESC, w.created_at ASC, u.id ASC LIMIT 1"
    )))
    .fetch_one(&pending.pool)
    .await
    .unwrap();
    put_picture(&pending.media, "profile", &top);
    let t = pending.start().await;

    for board in ["students", "students-monthly"] {
        let res = t.get(&format!("leaderboard/{board}/"), None).await;
        let top20 = rows(res.ok()).clone();
        assert!(!top20.is_empty() && top20.len() <= 20, "{board}");
        assert!(top20.windows(2).all(|w| karma(&w[0]) >= karma(&w[1])), "{board} is not sorted");
        assert!(top20.iter().all(|r| r.get("rank").is_none()), "the default form has no rank");
        let keys: Vec<&String> = top20[0].as_object().unwrap().keys().collect();
        assert_eq!(keys, ["muid", "full_name", "total_karma", "institution", "profile_pic"]);

        let page = t.get(&format!("leaderboard/{board}/?pageIndex=1&perPage=20"), None).await;
        let page = page.ok();
        let data = rows(&page["data"]);
        assert_eq!(data.len(), top20.len());
        for (i, (a, b)) in data.iter().zip(&top20).enumerate() {
            assert_eq!(a["muid"], b["muid"]);
            assert_eq!(a["rank"], i + 1);
        }
        let count = page["pagination"]["count"].as_u64().unwrap();
        assert_eq!(page["pagination"]["isNext"].as_bool(), Some(count > 20));

        // Ranks stay full-board ranks under search.
        let probe = &data[data.len() - 1];
        let needle = probe["muid"].as_str().unwrap().split('@').next().unwrap().to_uppercase();
        let found = t.get(&format!("leaderboard/{board}/?search={needle}"), None).await;
        let found = found.ok();
        let hit = rows(&found["data"]).iter().find(|r| r["muid"] == probe["muid"]).expect("search finds the row");
        assert_eq!(hit["rank"], probe["rank"]);

        // A page past the end is the last page (Django raised 404 and the
        // view answered 500); a bad pageIndex is page 1.
        let last = t.get(&format!("leaderboard/{board}/?pageIndex=99999&perPage=5"), None).await;
        assert_eq!(last.ok()["pagination"]["isNext"], false);
        let first = t.get(&format!("leaderboard/{board}/?pageIndex=x"), None).await;
        assert_eq!(first.ok()["pagination"]["isPrev"], false);
        let none = t.get(&format!("leaderboard/{board}/?search=%0A"), None).await;
        assert_eq!(none.ok()["pagination"]["count"], 0);
    }

    let all = t.get("leaderboard/students/", None).await;
    let first = &rows(all.ok())[0];
    assert_eq!(first["profile_pic"], format!("http://media.test/muback-media/user/profile/{top}.png"));
    assert!(rows(all.response())[1..].iter().all(|r| r["profile_pic"].is_null()));
    // The prepared body is served as-is on every call.
    let again = t.get("leaderboard/students/", None).await;
    assert_eq!(again.bytes, all.bytes);
    assert_eq!(again.headers["content-type"], "application/json");
}

#[tokio::test]
async fn college_boards_use_django_key_order() {
    let Some(t) = TestApp::start().await else { return };
    let all = t.get("leaderboard/college/", None).await;
    let keys: Vec<String> = rows(all.ok())[0].as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["id", "code", "title", "total_karma", "total_students"]);
    let monthly = t.get("leaderboard/college-monthly/", None).await;
    let keys: Vec<String> = rows(monthly.ok())[0].as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["id", "code", "title", "students", "total_karma"]);

    for board in ["college", "college-monthly"] {
        let page = t.get(&format!("leaderboard/{board}/?perPage=5&pageIndex=2"), None).await;
        let page = page.ok();
        let ranks: Vec<i64> = rows(&page["data"]).iter().map(|r| r["rank"].as_i64().unwrap()).collect();
        assert_eq!(ranks, (6..6 + ranks.len() as i64).collect::<Vec<_>>());
        let code = rows(&page["data"])[0]["code"].as_str().unwrap().to_lowercase();
        let found = t.get(&format!("leaderboard/{board}/?search={code}"), None).await;
        assert!(rows(&found.ok()["data"]).iter().any(|r| r["code"].as_str().unwrap().eq_ignore_ascii_case(&code)));
    }
}

#[tokio::test]
async fn wadhwani_boards_are_cached() {
    let Some(t) = TestApp::start().await else { return };
    for board in ["wadhwani-college", "wadhwani-zonal"] {
        let a = t.get(&format!("leaderboard/{board}/"), None).await;
        assert!(a.ok().is_array(), "{board}: {}", a.json);
        let b = t.get(&format!("leaderboard/{board}/"), None).await;
        assert_eq!(a.bytes, b.bytes);
    }
}

#[tokio::test]
async fn mentor_boards_rank_by_sessions_then_karma() {
    let Some(t) = TestApp::start().await else { return };
    let ig: String = sqlx::query_scalar(
        "SELECT g.scope_id FROM mentor_scope_grant g WHERE g.scope_type = 'IG_MENTOR' AND g.is_active = 1
         GROUP BY g.scope_id ORDER BY COUNT(*) DESC, g.scope_id LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let campus: String = sqlx::query_scalar(
        "SELECT g.scope_id FROM mentor_scope_grant g JOIN organization o ON o.id = g.scope_id
         WHERE g.scope_type = 'CAMPUS_MENTOR' AND g.is_active = 1 AND o.org_type = 'College'
         GROUP BY g.scope_id ORDER BY COUNT(*) DESC, g.scope_id LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let company: String = sqlx::query_scalar(
        "SELECT c.id FROM company c JOIN mentor_scope_grant g ON g.scope_id = c.org_id AND g.scope_type = 'COMPANY_MENTOR'
         WHERE c.status = 'verified' ORDER BY c.id LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    for (route, id, key) in [
        ("ig-mentor", &ig, "ig_name"),
        ("campus-mentor", &campus, "campus_name"),
        ("company-mentor", &company, "company_name"),
    ] {
        let res = t.get(&format!("leaderboard/{route}/{id}/"), None).await;
        let board = rows(res.ok()).clone();
        assert!(!board.is_empty(), "{route}");
        let keys: Vec<&String> = board[0].as_object().unwrap().keys().collect();
        assert_eq!(keys, ["mentor_id", "mentor_name", "profile_pic", key, "total_karma", "completed_sessions", "rank"]);
        for (i, w) in board.windows(2).enumerate() {
            let (a, b) = (&w[0], &w[1]);
            let order = (a["completed_sessions"].as_i64(), a["total_karma"].as_i64())
                >= (b["completed_sessions"].as_i64(), b["total_karma"].as_i64());
            assert!(order, "{route} row {i} out of order");
            assert_eq!(a["rank"], i + 1);
        }
        let cached = t.get(&format!("leaderboard/{route}/{id}/"), None).await;
        assert_eq!(cached.bytes, res.bytes);
    }
    t.get("leaderboard/ig-mentor/missing/", None).await.assert_bad("Interest Group not found");
    t.get("leaderboard/campus-mentor/missing/", None).await.assert_bad("Campus not found");
    t.get("leaderboard/company-mentor/missing/", None).await.assert_bad("Company not found");
    // A cached "not found" answers the same.
    t.get("leaderboard/ig-mentor/missing/", None).await.assert_bad("Interest Group not found");
}

#[tokio::test]
async fn first_requests_wait_for_the_first_snapshot() {
    let Some(pending) = Pending::new(&[("MULEARN_RS_BOARD_REFRESH_SECS", "1")]).await else { return };
    let user = pick(&pending.pool, &format!("{ON_BOARD} AND {PUBLIC}"), 0).await;
    let t = pending.start().await;
    // Sent before the refresher finished: waits instead of failing.
    let profile = format!("dashboard/profile/user-profile/{}/", user.muid);
    let (a, b) = tokio::join!(t.get("leaderboard/students/", None), t.get(&profile, None));
    a.ok();
    assert_eq!(b.ok()["muid"], user.muid);
    // A second rebuild replaces the snapshot without readers noticing.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    t.boards_ready().await;
}

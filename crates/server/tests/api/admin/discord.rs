//! Discord moderation pages over the seeded karma activity log, compared
//! with SQL written here (settled, as other tests add rows).

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::Staff;
use crate::common::settled;

const BASE: &str = "/api/v1/dashboard/discord-moderator";

type TaskRow = (String, String, String, Option<String>, Option<bool>, Option<bool>);

fn status(peer: Option<bool>, appraiser: Option<bool>) -> &'static str {
    match (peer == Some(true), appraiser == Some(true)) {
        (true, true) => "Karma Awarded",
        (true, false) => "Peer Approved",
        (false, true) => "Appraiser Approved",
        (false, false) => "Pending",
    }
}

async fn tasks_sql(s: &Staff, filter: &str, arg: Option<&str>, limit: u32) -> (i64, Vec<Value>) {
    let from = "FROM karma_activity_log k JOIN `user` u ON u.id = k.user_id JOIN task_list t ON t.id = k.task_id";
    let count_sql = format!("SELECT COUNT(*) {from} WHERE {filter}");
    let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(count_sql)).bind(arg).fetch_one(s.pool()).await.unwrap();
    let sql = format!(
        "SELECT k.id, u.full_name, t.title, t.discord_link, k.peer_approved, k.appraiser_approved {from}
         WHERE {filter} ORDER BY k.id LIMIT {limit}"
    );
    let rows: Vec<TaskRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(arg).fetch_all(s.pool()).await.unwrap();
    let rows = rows
        .into_iter()
        .map(|(id, name, title, link, peer, appraiser)| {
            json!({"id": id, "full_name": name, "task_name": title, "status": status(peer, appraiser), "discordlink": link})
        })
        .collect();
    (count, rows)
}

#[tokio::test]
async fn the_task_list_pages_in_id_order_whatever_sort_is_asked() {
    let Some(s) = Staff::start().await else { return };
    for query in ["perPage=3", "perPage=3&sortBy=-id", "perPage=3&sortBy=full_name"] {
        let expected = || tasks_sql(&s, "? IS NULL", None, 3);
        let answer = || async {
            let res = s.get(&format!("{BASE}/tasklist/?{query}")).await.ok().clone();
            let count = res["pagination"]["count"].as_i64().unwrap();
            ((), (count, res["data"].as_array().unwrap().clone()))
        };
        settled(expected, answer).await;
    }
    // Search: one row by its id.
    let (_, first) = tasks_sql(&s, "? IS NULL", None, 1).await;
    let id = first[0]["id"].as_str().unwrap().to_owned();
    let res = s.get(&format!("{BASE}/tasklist/?search={id}")).await.ok().clone();
    assert_eq!((res["pagination"]["count"].clone(), res["data"].clone()), (json!(1), json!(first)));
    // ...and by task title, as Django's icontains.
    let title: String = sqlx::query_scalar(
        "SELECT t.title FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id ORDER BY k.id LIMIT 1",
    )
    .fetch_one(s.pool())
    .await
    .unwrap();
    let pattern = platform::search::like_contains(&title);
    let filter = "(k.id LIKE ? OR u.full_name LIKE ? OR t.title LIKE ? OR t.discord_link LIKE ?)";
    let expected = || async {
        let from = "FROM karma_activity_log k JOIN `user` u ON u.id = k.user_id JOIN task_list t ON t.id = k.task_id";
        let sql = format!("SELECT COUNT(*) {from} WHERE {filter}");
        let q = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql));
        q.bind(&pattern).bind(&pattern).bind(&pattern).bind(&pattern).fetch_one(s.pool()).await.unwrap()
    };
    let encoded = crate::common::form_encode(&title);
    let answer = || async {
        let res = s.get(&format!("{BASE}/tasklist/?search={encoded}&perPage=1")).await.ok().clone();
        ((), res["pagination"]["count"].as_i64().unwrap())
    };
    settled(expected, answer).await;
    s.finish().await;
}

#[tokio::test]
async fn pending_counts_cover_the_whole_log_or_one_utc_day() {
    let Some(s) = Staff::start().await else { return };
    let r = &s;
    let counts = |filter: &'static str, day: Option<String>| async move {
        let sql = format!(
            "SELECT COUNT(CASE WHEN peer_approved = 0 THEN 1 END), COUNT(CASE WHEN appraiser_approved = 0 THEN 1 END)
             FROM karma_activity_log WHERE {filter}"
        );
        let (p, a): (i64, i64) =
            sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&day).bind(&day).fetch_one(r.pool()).await.unwrap();
        json!({"peer_pending": p, "appraise_pending": a})
    };
    let answer =
        |query: String| async move { ((), r.get(&format!("{BASE}/pendingcounts/{query}")).await.ok().clone()) };
    settled(|| counts("? IS NULL OR ? IS NULL", None), || answer(String::new())).await;
    settled(|| counts("? IS NULL OR ? IS NULL", None), || answer("?date=".into())).await;
    // The busiest seeded day, so the count is not zero.
    let day: String = sqlx::query_scalar(
        "SELECT DATE_FORMAT(d, '%Y-%m-%d') FROM (SELECT DATE(created_at) AS d, COUNT(*) AS n FROM karma_activity_log
         GROUP BY d) days ORDER BY n DESC, d LIMIT 1",
    )
    .fetch_one(s.pool())
    .await
    .unwrap();
    let filter = "created_at >= ? AND created_at < DATE_ADD(?, INTERVAL 1 DAY)";
    let ((), got) = settled(|| counts(filter, Some(day.clone())), || answer(format!("?date={day}"))).await;
    let total = got["peer_pending"].as_i64().unwrap() + got["appraise_pending"].as_i64().unwrap();
    let all: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM karma_activity_log WHERE DATE(created_at) = ?")
        .bind(&day)
        .fetch_one(s.pool())
        .await
        .unwrap();
    assert!(all > 0 && total <= 2 * all, "{got} on {day}");
    s.get(&format!("{BASE}/pendingcounts/?date=20-12-2026"))
        .await
        .assert_bad("Date has wrong format. Use one of these formats instead: YYYY-MM-DD.");
    s.finish().await;
}

#[tokio::test]
async fn the_leaderboard_counts_approvals_per_approver() {
    let Some(s) = Staff::start().await else { return };
    for (option, column) in
        [("", "peer_approved_by"), ("option=peer", "peer_approved_by"), ("option=appraiser", "appraiser_approved_by")]
    {
        let expected = || async {
            let sql = format!(
                "SELECT MIN(u.full_name), COUNT(*), MIN(u.muid) FROM karma_activity_log k JOIN `user` u ON u.id = k.{column}
                 WHERE k.{column} IS NOT NULL AND k.{column} <> '' GROUP BY k.{column}
                 ORDER BY COUNT(*) DESC, MIN(u.full_name), MIN(u.muid), k.{column} LIMIT 5"
            );
            let rows: Vec<(String, i64, String)> =
                sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(s.pool()).await.unwrap();
            let rows: Vec<_> = rows
                .into_iter()
                .map(|(name, count, muid)| json!({"name": name, "count": count, "muid": muid}))
                .collect();
            let sql = format!(
                "SELECT COUNT(DISTINCT k.{column}) FROM karma_activity_log k JOIN `user` u ON u.id = k.{column}
                 WHERE k.{column} IS NOT NULL AND k.{column} <> ''"
            );
            let approvers: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(s.pool()).await.unwrap();
            json!({"data": rows, "count": approvers})
        };
        let answer = || async {
            // `search` is ignored (W5-DMO-3).
            let res = s.get(&format!("{BASE}/leaderboard/?{option}&perPage=5&search=zzz")).await.ok().clone();
            ((), json!({"data": res["data"], "count": res["pagination"]["count"]}))
        };
        let ((), got) = settled(expected, answer).await;
        assert!(!got["data"].as_array().unwrap().is_empty(), "{option}: the seed has approvals");
    }
    s.get(&format!("{BASE}/leaderboard/?option=")).await.assert_bad("option must be 'peer' or 'appraiser'");
    s.get(&format!("{BASE}/leaderboard/?option=Peer")).await.assert_bad("option must be 'peer' or 'appraiser'");
    s.finish().await;
}

#[tokio::test]
async fn only_admins_and_discord_moderators_read_the_pages() {
    let Some(mut s) = Staff::start().await else { return };
    let fellow = s.user("dmf", "Fellow", Some("Fellow")).await;
    let ft = crate::common::token(&fellow);
    let moderator = s.user("dmm", "Moderator", None).await;
    let body = json!({"type": "Discord Moderation", "user": moderator.muid});
    s.send("POST", "/api/v1/dashboard/dynamic-management/dynamic-user/", &body).await.ok();
    let mt = crate::common::token(&moderator);
    for path in ["tasklist/", "pendingcounts/", "leaderboard/"] {
        assert_eq!(s.t.get(&format!("{BASE}/{path}"), Some(&ft)).await.status, StatusCode::FORBIDDEN, "{path}");
        s.get(&format!("{BASE}/{path}")).await.ok();
        s.t.get(&format!("{BASE}/{path}"), Some(&mt)).await.ok();
    }
    s.finish().await;
}

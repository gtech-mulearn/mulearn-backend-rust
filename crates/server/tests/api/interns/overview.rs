//! The overview: the status numbers per F-Q8 (W4-INT-18) and the karma
//! activity feed.

use chrono::Duration;
use serde_json::json;

use super::{Cast, I, karma, start, task, today};

#[tokio::test]
async fn status_counts_the_team_its_join_date_and_verified_tasks() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "ova", 4).await;
    let team = cast.team(&t.pool, true).await;
    let other = cast.team(&t.pool, true).await;
    for i in 0..3 {
        cast.join(&t.pool, &core, i, &team, false).await;
    }
    cast.join(&t.pool, &core, 3, &other, false).await;
    task(&t.pool, &cast, 0, Some(&team), "COMPLETED", true).await;
    task(&t.pool, &cast, 0, Some(&team), "COMPLETED", false).await;
    task(&t.pool, &cast, 0, None, "COMPLETED", true).await;
    task(&t.pool, &cast, 0, Some(&other), "COMPLETED", true).await;
    karma(&t.pool, &cast, 0, 10, None).await;
    karma(&t.pool, &cast, 0, 5, None).await;

    let res = t.get(&format!("{I}/overview/status/"), Some(cast.tok(0))).await;
    let code: String =
        sqlx::query_scalar("SELECT code FROM intern_teams WHERE id = ?").bind(&team).fetch_one(&t.pool).await.unwrap();
    assert_eq!(
        res.ok(),
        &json!({
            "team": {"id": team, "name": cast.team_name(0), "code": code},
            "guild": cast.team_name(0),
            "status": "ACTIVE",
            "join_date": (today() - Duration::days(10)).to_string(),
            "total_intern_karma": 15,
            "completed_tasks": 1,
            "total_interns": 3,
        })
    );
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn activity_shows_a_task_title_only_while_the_task_is_theirs() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "ovb", 2).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    // Not an intern yet: no membership row.
    crate::common::grant(&t.pool, &cast.users[1], "Intern", true, true).await;
    t.get(&format!("{I}/overview/status/"), Some(cast.tok(1))).await.assert_bad("Not an intern.");

    let mine = task(&t.pool, &cast, 0, Some(&team), "COMPLETED", true).await;
    let moved = task(&t.pool, &cast, 0, Some(&team), "COMPLETED", true).await;
    karma(&t.pool, &cast, 0, 10, Some(&mine)).await;
    karma(&t.pool, &cast, 0, 20, Some(&moved)).await;
    sqlx::query("UPDATE intern_task SET assigned_to = ? WHERE id = ?")
        .bind(cast.id(1))
        .bind(&moved)
        .execute(&t.pool)
        .await
        .unwrap();

    let res = t.get(&format!("{I}/overview/activity/?sortBy=created_at"), Some(cast.tok(0))).await;
    let data = res.ok()["data"].as_array().unwrap().clone();
    let titles: Vec<(i64, String)> =
        data.iter().map(|r| (r["karma"].as_i64().unwrap(), r["task_title"].as_str().unwrap().to_owned())).collect();
    let mut titles = titles;
    titles.sort();
    assert_eq!(titles, [(10, format!("{} task {}", cast.mark, &mine[..4])), (20, "Task verified".to_owned())]);
    let keys: Vec<&str> = data[0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["id", "task_title", "hashtag", "source", "karma", "created_at"]);
    assert!(data[0]["created_at"].as_str().unwrap().ends_with('Z'));
    let found = t.get(&format!("{I}/overview/activity/?search={}", &mine[..4]), Some(cast.tok(0))).await;
    assert_eq!(found.ok()["pagination"]["count"], json!(1));
    cast.finish(&t.pool).await;
}

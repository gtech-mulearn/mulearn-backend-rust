//! The membership service, row by row: the membership row, the role links,
//! the history in the same transaction, the cached roles dropped and
//! Discord told after the commit (F-Q10, W4-INT-10), and its refusals.

use axum::http::StatusCode;
use chrono::Duration;
use interns::membership::{self, Error, Tenure};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{Cast, I, start, today};

/// The person's role links among Intern and Intern Lead: `(title, verified)`.
async fn links(pool: &MySqlPool, user: &str) -> Vec<(String, bool)> {
    sqlx::query_as(
        "SELECT r.title, l.verified FROM user_role_link l JOIN role r ON r.id = l.role_id
         WHERE l.user_id = ? AND r.title IN ('Intern', 'Intern Lead') ORDER BY r.title",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// One history row: `(action, old_data, new_data, reason, action_by, action_by_role)`.
type Row<T> = (String, Option<T>, Option<T>, Option<String>, String, String);

/// The person's history rows.
async fn history(pool: &MySqlPool, user: &str) -> Vec<Row<Value>> {
    let rows: Vec<Row<String>> = sqlx::query_as(
        "SELECT action, CAST(old_data AS CHAR), CAST(new_data AS CHAR), reason, action_by, action_by_role
         FROM intern_history WHERE user_id = ? AND entity_type = 'MEMBERSHIP' ORDER BY created_at, action",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap();
    let parse = |t: Option<String>| t.map(|t| serde_json::from_str(&t).unwrap());
    rows.into_iter().map(|(a, o, n, r, by, role)| (a, parse(o), parse(n), r, by, role)).collect()
}

/// The person's membership rows: `(team, status, is_current, end_date)`.
async fn rows(pool: &MySqlPool, user: &str) -> Vec<(String, String, Option<bool>, chrono::NaiveDate)> {
    sqlx::query_as(
        "SELECT team_id, intern_status, is_current, end_date FROM user_intern_team_link WHERE user_id = ? ORDER BY created_at",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

fn refusal<T: std::fmt::Debug>(r: Result<T, Error>) -> String {
    match r {
        Err(Error::Refused(text)) => text,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn onboarding_writes_the_row_links_history_and_syncs() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "mon", 1).await;
    let team = cast.team(&t.pool, true).await;
    let status = format!("{I}/overview/status/");
    // The app caches the refusal first: the sync must drop it.
    assert_eq!(t.get(&status, Some(cast.tok(0))).await.status, StatusCode::FORBIDDEN);
    cast.join(&t.pool, &core, 0, &team, true).await;

    let me = cast.id(0).to_owned();
    let joined = rows(&t.pool, &me).await;
    assert_eq!(joined, [(team.clone(), "ACTIVE".to_owned(), Some(true), today() + Duration::days(60))]);
    assert_eq!(links(&t.pool, &me).await, [("Intern".to_owned(), true), ("Intern Lead".to_owned(), true)]);
    let h = history(&t.pool, &me).await;
    let start_day = (today() - Duration::days(10)).to_string();
    let end_day = (today() + Duration::days(60)).to_string();
    let admin = cast.admin.id.clone();
    assert_eq!(
        h[0],
        (
            "LEAD_ADDED".to_owned(),
            Some(json!({"is_lead": false})),
            Some(json!({"is_lead": true})),
            None,
            admin.clone(),
            "ADMIN".to_owned()
        )
    );
    assert_eq!(h[1].0, "ONBOARDED");
    assert_eq!(h[1].2, Some(json!({"status": "ACTIVE", "join_date": start_day, "end_date": end_day})));
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>update<|=|>Intern<|=|>{me}")).await;
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>update<|=|>Intern Lead<|=|>{me}")).await;
    let res = t.get(&status, Some(cast.tok(0))).await;
    assert_eq!(res.ok()["team"]["id"], json!(team));

    // Onboarding again is refused, as is an inactive team.
    let tenure = Tenure { join_date: today(), end_date: today() + Duration::days(5) };
    let mut tx = t.pool.begin().await.unwrap();
    let again = refusal(membership::onboard(&mut tx, &cast.by(), &me, &team, tenure, false).await);
    assert_eq!(again, format!("This user is already an active intern in {}.", cast.team_name(0)));
    drop(tx);
    let closed = cast.team(&t.pool, false).await;
    let code: String = sqlx::query_scalar("SELECT code FROM intern_teams WHERE id = ?")
        .bind(&closed)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let mut tx = t.pool.begin().await.unwrap();
    let shut = refusal(membership::onboard(&mut tx, &cast.by(), &me, &closed, tenure, false).await);
    assert_eq!(shut, format!("{} ({code}) is inactive. Activate it first.", cast.team_name(1)));
    drop(tx);
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn lead_changes_and_deactivation_follow_the_rows() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "mch", 2).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    let me = cast.id(0).to_owned();

    // A person who never joined cannot be promoted.
    let mut tx = t.pool.begin().await.unwrap();
    assert_eq!(refusal(membership::promote(&mut tx, &cast.by(), cast.id(1)).await), "Not an active intern.");
    drop(tx);

    let mut tx = t.pool.begin().await.unwrap();
    let changed = membership::promote(&mut tx, &cast.by(), &me).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(changed.granted("Intern Lead"), [me.as_str()]);
    changed.sync(&core).await;
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>update<|=|>Intern Lead<|=|>{me}")).await;
    assert_eq!(links(&t.pool, &me).await.len(), 2);

    let mut tx = t.pool.begin().await.unwrap();
    let changed = membership::remove_lead(&mut tx, &cast.by(), &me).await.unwrap();
    tx.commit().await.unwrap();
    changed.sync(&core).await;
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>delete<|=|>Intern Lead<|=|>{me}")).await;
    assert_eq!(links(&t.pool, &me).await, [("Intern".to_owned(), true)]);
    // Removing a Lead who is none writes nothing.
    let mut tx = t.pool.begin().await.unwrap();
    let none = membership::remove_lead(&mut tx, &cast.by(), &me).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(none.users(), Vec::<&str>::new());

    let status = format!("{I}/overview/status/");
    t.get(&status, Some(cast.tok(0))).await.ok();
    let mut tx = t.pool.begin().await.unwrap();
    let changed = membership::deactivate(&mut tx, &cast.by(), &me, "Left the program").await.unwrap();
    tx.commit().await.unwrap();
    changed.sync(&core).await;
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>delete<|=|>Intern<|=|>{me}")).await;
    assert_eq!(links(&t.pool, &me).await, []);
    let ended = rows(&t.pool, &me).await;
    assert_eq!((ended[0].1.as_str(), ended[0].2, ended[0].3), ("INACTIVE", Some(false), today()));
    assert_eq!(t.get(&status, Some(cast.tok(0))).await.status, StatusCode::FORBIDDEN);

    let actions: Vec<String> = history(&t.pool, &me).await.into_iter().map(|h| h.0).collect();
    for a in ["ONBOARDED", "LEAD_ADDED", "LEAD_REMOVED", "DEACTIVATED"] {
        assert_eq!(actions.iter().filter(|x| *x == a).count(), 1, "{a} in {actions:?}");
    }
    let deactivated = history(&t.pool, &me).await.into_iter().find(|h| h.0 == "DEACTIVATED").unwrap();
    assert_eq!(deactivated.1, Some(json!({"status": "ACTIVE", "is_current": true})));
    assert_eq!(deactivated.2, Some(json!({"status": "INACTIVE", "is_current": false})));
    assert_eq!(deactivated.3.as_deref(), Some("Left the program"));
    cast.finish(&t.pool).await;
}

//! Guild minutes (F-Q4, W4-INT-28): a Lead writes only their own team's,
//! members read only their team's, Admins reach every team's.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{Cast, I, start, today};
use crate::common::token;
use crate::projects::assert_failure;

fn minute(guild: &str, date: &str, title: &str) -> Value {
    json!({"guild": guild, "date": date, "title": title, "minutes": "We met."})
}

fn ids(res: &crate::common::Res) -> Vec<String> {
    res.ok()["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn leads_write_their_team_and_members_read_theirs() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "mna", 3).await;
    let (t0, t1) = (cast.team(&t.pool, true).await, cast.team(&t.pool, true).await);
    cast.join(&t.pool, &core, 0, &t0, true).await;
    cast.join(&t.pool, &core, 1, &t0, false).await;
    cast.join(&t.pool, &core, 2, &t1, true).await;
    let (n0, n1, day) = (cast.team_name(0), cast.team_name(1), today().to_string());
    let path = format!("{I}/minutes/");

    let res = t.json("POST", &path, Some(cast.tok(0)), &minute(&n0, &day, " Weekly ")).await;
    assert_eq!(res.general(), Some("Guild minutes uploaded successfully."));
    let first = res.ok()["id"].as_str().unwrap().to_owned();
    let res = t.json("POST", &path, Some(cast.tok(0)), &minute(&n1, &day, "Theirs")).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.response(), &json!({"guild": [format!("\"{n1}\" is not a valid choice.")]}));
    let res = t.json("POST", &path, Some(cast.tok(0)), &minute(&n0, &day, "Again")).await;
    assert_eq!(res.response(), &json!({"date": [format!("Guild minutes for '{n0}' on {day} already exist.")]}));
    let res = t.json("POST", &path, Some(cast.tok(1)), &minute(&n0, &day, "Member")).await;
    assert_failure(&res, StatusCode::FORBIDDEN, platform::permission::ROLE_REQUIRED_MESSAGE);
    let res = t.json("POST", &path, Some(cast.tok(2)), &minute(&n1, &day, "Other team")).await;
    let second = res.ok()["id"].as_str().unwrap().to_owned();

    assert_eq!(ids(&t.get(&path, Some(cast.tok(1))).await), std::slice::from_ref(&first));
    assert_eq!(ids(&t.get(&format!("{path}?date={day}"), Some(cast.tok(1))).await), std::slice::from_ref(&first));
    assert_eq!(ids(&t.get(&path, Some(cast.tok(2))).await), std::slice::from_ref(&second));
    t.get(&format!("{path}{second}/"), Some(cast.tok(1))).await.assert_bad(interns::minutes::NOT_FOUND);
    t.get(&format!("{path}?date=x"), Some(cast.tok(1))).await.assert_bad("date must be a date in YYYY-MM-DD format.");

    let admin = token(&cast.admin);
    let mut all = ids(&t.get(&format!("{path}?search={}", cast.mark), Some(&admin)).await);
    all.sort();
    let mut both = vec![first.clone(), second.clone()];
    both.sort();
    assert_eq!(all, both);
    assert_eq!(
        ids(&t.get(&format!("{path}?guild={}", n0.replace(' ', "%20")), Some(&admin)).await),
        std::slice::from_ref(&first)
    );
    let one = t.get(&format!("{path}{first}/"), Some(&admin)).await;
    let keys: Vec<&str> = one.ok().as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["id", "guild", "date", "title", "minutes", "created_by_name", "created_at", "updated_at"]);
    assert_eq!(
        (one.ok()["title"].clone(), one.ok()["created_by_name"].clone()),
        (json!("Weekly"), json!(cast.name(0)))
    );

    let item = format!("{path}{second}/");
    t.json("PUT", &item, Some(cast.tok(0)), &minute(&n0, &day, "Mine now"))
        .await
        .assert_bad(interns::minutes::NOT_FOUND);
    t.json("DELETE", &item, Some(cast.tok(0)), &json!({})).await.assert_bad(interns::minutes::NOT_FOUND);
    let res = t.json("PUT", &format!("{path}{first}/"), Some(cast.tok(0)), &minute(&n0, &day, "Renamed")).await;
    assert_eq!(res.general(), Some("Guild minutes updated successfully."));
    let res = t.json("PUT", &format!("{path}{first}/"), Some(&admin), &minute(&n1, &day, "Moved")).await;
    assert_eq!(res.response(), &json!({"date": [format!("Guild minutes for '{n1}' on {day} already exist.")]}));
    assert_eq!(t.get(&format!("{path}{first}/"), Some(cast.tok(1))).await.ok()["title"], "Renamed");

    sqlx::query("UPDATE intern_teams SET is_active = 0 WHERE id = ?").bind(&t1).execute(&t.pool).await.unwrap();
    assert_eq!(ids(&t.get(&path, Some(cast.tok(2))).await), Vec::<String>::new());
    let res = t.json("POST", &path, Some(&admin), &minute(&n1, "2001-01-01", "Closed team")).await;
    assert_eq!(res.response(), &json!({"guild": [format!("\"{n1}\" is not a valid choice.")]}));
    // Admins still read an inactive team's minutes.
    assert_eq!(t.get(&format!("{path}{second}/"), Some(&admin)).await.ok()["id"], json!(second));

    let gone = t.json("DELETE", &format!("{path}{first}/"), Some(cast.tok(0)), &json!({})).await;
    assert_eq!(gone.general(), Some("Guild minutes deleted successfully."));
    t.get(&format!("{path}{first}/"), Some(cast.tok(1))).await.assert_bad(interns::minutes::NOT_FOUND);
    cast.finish(&t.pool).await;
}

/// A write locks only its own team's row (W4-INT-31): it goes through while
/// another team's row is held.
#[tokio::test]
async fn a_write_locks_only_its_own_team() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "mnl", 1).await;
    let (t0, t1) = (cast.team(&t.pool, true).await, cast.team(&t.pool, true).await);
    cast.join(&t.pool, &core, 0, &t0, true).await;
    let mut held = t.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM intern_teams WHERE id = ? FOR UPDATE").bind(&t1).execute(&mut *held).await.unwrap();

    let body = minute(&cast.team_name(0), &today().to_string(), "While held");
    let path = format!("{I}/minutes/");
    let write = t.json("POST", &path, Some(cast.tok(0)), &body);
    let res = tokio::time::timeout(std::time::Duration::from_secs(10), write)
        .await
        .expect("the write waited on another team");
    assert_eq!(res.general(), Some("Guild minutes uploaded successfully."));
    held.rollback().await.unwrap();
    cast.finish(&t.pool).await;
}

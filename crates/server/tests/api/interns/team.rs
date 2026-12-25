//! The caller's team (verified, working members only; F-Q3, W4-INT-7) and
//! the active team list.

use serde_json::json;

use super::{Cast, I, start, today};
use crate::common::{grant, put_picture, token};

#[tokio::test]
async fn members_are_the_teams_verified_working_people() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "tma", 4).await;
    let team = cast.team(&t.pool, true).await;
    let closed = cast.team(&t.pool, false).await;
    cast.join(&t.pool, &core, 0, &team, true).await;
    cast.join(&t.pool, &core, 1, &team, false).await;
    cast.join(&t.pool, &core, 2, &team, false).await;
    cast.status(&t.pool, 2, "INACTIVE").await;
    // Account 3 has a row in the team but only an unverified Intern link.
    sqlx::query(
        "INSERT INTO user_intern_team_link (id, user_id, team_id, intern_status, is_current, join_date, end_date,
                                            created_by, created_at, updated_by, updated_at)
         VALUES (UUID(), ?, ?, 'ACTIVE', 1, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(cast.id(3))
    .bind(&team)
    .bind(today())
    .bind(today())
    .bind(&cast.admin.id)
    .bind(&cast.admin.id)
    .execute(&t.pool)
    .await
    .unwrap();
    grant(&t.pool, &cast.users[3], "Intern", false, true).await;
    put_picture(&t.media, "profile", cast.id(0));

    let res = t.get(&format!("{I}/team/members/"), Some(cast.tok(1))).await;
    let body = res.ok().clone();
    let code: String =
        sqlx::query_scalar("SELECT code FROM intern_teams WHERE id = ?").bind(&team).fetch_one(&t.pool).await.unwrap();
    assert_eq!(body["team"], json!({"id": team, "name": cast.team_name(0), "code": code}));
    let names: Vec<(&str, bool)> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["full_name"].as_str().unwrap(), m["is_lead"].as_bool().unwrap()))
        .collect();
    assert_eq!(names, [(cast.name(0).as_str(), true), (cast.name(1).as_str(), false)]);
    let keys: Vec<&str> = body["data"][0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["full_name", "muid", "profile_pic", "is_lead"]);
    assert!(body["data"][0]["profile_pic"].as_str().unwrap().ends_with(&format!("{}.png", cast.id(0))));
    assert_eq!((body["data"][1]["profile_pic"].clone(), body["pagination"]["count"].clone()), (json!(null), json!(2)));
    let muid = body["data"][1]["muid"].as_str().unwrap().to_owned();
    let found = t.get(&format!("{I}/team/members/?search={muid}"), Some(cast.tok(0))).await;
    assert_eq!(found.ok()["data"].as_array().unwrap().len(), 1);
    t.get(&format!("{I}/team/members/"), Some(cast.tok(2))).await.assert_bad(interns::model::NOT_ACTIVE);

    for tok in [Some(cast.tok(1).to_owned()), Some(token(&cast.admin))] {
        let list = t.get(&format!("{I}/teams/"), tok.as_deref()).await;
        let list = list.ok().as_array().unwrap().clone();
        assert!(list.contains(&json!({"id": team, "name": cast.team_name(0), "code": code})));
        assert!(!list.iter().any(|x| x["id"] == json!(closed)));
    }
    cast.finish(&t.pool).await;
}

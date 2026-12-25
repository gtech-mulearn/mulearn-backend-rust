//! `persona/current/`, `persona/status/` and `persona/switch/`: the scopes
//! come from the grants alone (W4-MEN-9), reading writes nothing
//! (W4-MEN-29), and a switch records its time and an audit row
//! (W4-MEN-26).

use serde_json::json;

use super::{M, Team, actions, grant_row, ig, mentor};
use crate::common::{TestApp, adding_accounts};
use crate::companies::{coded, fields};

#[tokio::test]
async fn a_mentor_switches_into_a_held_scope_and_back() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "prs", 1).await;
    let ((a, _), (b, _)) = (ig(&t.pool, 6).await, ig(&t.pool, 7).await);
    let (app, _) = mentor(&t.pool, team.user(0), "IG_MENTOR", &a, Some(true)).await;
    grant_row(&t.pool, &app, "IG_MENTOR", Some(&b), team.user(0)).await;
    // An active grant on an application that is not approved is no scope.
    let (c, _) = ig(&t.pool, 9).await;
    let rejected = super::application(&t.pool, team.user(0), team.user(0), "IG_MENTOR", "REJECTED", None, &[&c]).await;
    grant_row(&t.pool, &rejected, "IG_MENTOR", Some(&c), team.user(0)).await;
    let tok = Some(team.tok(0));
    let status = format!("{M}/persona/status/");
    let learner = json!({"active_persona": "learner", "active_scope_type": null, "active_scope_id": null,
                         "active_scope_name": null});
    assert_eq!(t.get(&status, tok).await.ok(), &learner);
    let settings: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_settings WHERE user_id = ?")
        .bind(team.id(0))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(settings, 0, "reading the status writes nothing (W4-MEN-29)");
    let mut both = [a.clone(), b.clone()];
    both.sort();
    let res = t.get(&format!("{M}/persona/current/"), tok).await;
    let scopes: Vec<_> = both.iter().map(|g| json!({"scope_type": "IG_MENTOR", "scope_id": g})).collect();
    assert_eq!(res.ok()["available_scopes"], json!(scopes));
    let switch = format!("{M}/persona/switch/");
    fields(&t.json("POST", &switch, tok, &json!({})).await, json!({"persona": ["This field is required."]}));
    let res =
        t.json("POST", &switch, tok, &json!({"persona": "mentor", "scope_type": "CAMPUS_MENTOR", "scope_id": a})).await;
    coded(&res, 403, "You do not hold an active mentor grant for the requested scope.");
    let res =
        t.json("POST", &switch, tok, &json!({"persona": "mentor", "scope_type": "IG_MENTOR", "scope_id": b})).await;
    let name: String =
        sqlx::query_scalar("SELECT name FROM interest_group WHERE id = ?").bind(&b).fetch_one(&t.pool).await.unwrap();
    assert_eq!(
        res.ok(),
        &json!({"active_persona": "mentor", "active_scope_type": "IG_MENTOR", "active_scope_id": b,
                "active_scope_name": name})
    );
    let switched: bool =
        sqlx::query_scalar("SELECT last_persona_switched_at IS NOT NULL FROM user_settings WHERE user_id = ?")
            .bind(team.id(0))
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert!(switched);
    assert_eq!(t.get(&status, tok).await.ok()["active_scope_id"], json!(b));
    assert_eq!(t.json("POST", &switch, tok, &json!({"persona": "learner"})).await.ok(), &learner);
    let mut kinds: Vec<_> = actions(&t.pool, team.id(0)).await.into_iter().map(|(a, _, r)| (a, r)).collect();
    kinds.sort();
    let want = |to: &str| ("PERSONA_SWITCH".to_owned(), Some(format!("Persona switched to {to}.")));
    assert_eq!(kinds, [want("learner"), want("mentor")]);
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn without_a_scope_the_newest_grant_is_taken_and_none_is_refused() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "prn", 2).await;
    let org = team.org(&t.pool, "College", "campus").await;
    mentor(&t.pool, team.user(0), "CAMPUS_MENTOR", &org, Some(true)).await;
    let switch = format!("{M}/persona/switch/");
    let res = t.json("POST", &switch, Some(team.tok(0)), &json!({"persona": "mentor"})).await;
    assert_eq!(res.ok()["active_scope_id"], json!(org));
    assert_eq!(res.ok()["active_scope_name"], json!(format!("{} campus", team.mark)));
    // The Mentor role without a grant.
    super::role(&t.pool, team.user(1), "Mentor").await;
    let res = t.json("POST", &switch, Some(team.tok(1)), &json!({"persona": "mentor"})).await;
    coded(&res, 403, "You do not have an active mentor role to switch to.");
    team.drop(&t.pool).await;
}

//! `POST` and `DELETE user-role/`: one role for one user, each title
//! through its own flow.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{R, audits, drop_marked, link, mark, role, role_id};
use crate::common::{
    Pending, Res, TestApp, adding_accounts, admin, drop_account, someone, suspended, throwaway, token,
};
use crate::interns::{Cast, today};
use crate::mentors::{Team, apps_of, holds_mentor_role, ig, ig_links, role_sync};

const OWN: &str = "You can't change your own roles. Ask another admin.";
const ADDED: &str = "Role Added Successfully";

/// `POST user-role/` with `body`.
async fn post(t: &TestApp, tok: &str, body: &Value) -> Res {
    t.json("POST", &format!("{R}/user-role/"), Some(tok), body).await
}

/// `DELETE user-role/` with `body`.
async fn delete(t: &TestApp, tok: &str, body: &Value) -> Res {
    t.json("DELETE", &format!("{R}/user-role/"), Some(tok), body).await
}

/// The links of `user` to `role`: `(id, verified)`.
async fn links(pool: &sqlx::MySqlPool, user: &str, role: &str) -> Vec<(String, bool)> {
    sqlx::query_as("SELECT id, verified FROM user_role_link WHERE user_id = ? AND role_id = ? ORDER BY id")
        .bind(user)
        .bind(role)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_plain_grant_links_verifies_audits_and_syncs_and_a_removal_takes_every_link() {
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let _accounts = adding_accounts().await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let title = format!("{m} plain");
    let rid = role(&t.pool, &title, &admin).await;
    let (u, pending) = (throwaway(&t.pool, "rg1").await, throwaway(&t.pool, "rg2").await);

    let res = post(&t, &tok, &json!({"user_id": u.id, "role_id": rid})).await;
    assert_eq!(res.ok(), &json!({"message": ADDED, "mentor_profile_created": false, "company_created": false}));
    assert_eq!(res.general(), Some(ADDED));
    let made = links(&t.pool, &u.id, &rid).await;
    assert_eq!(made.len(), 1);
    assert!(made[0].1, "verified");
    let rows = audits(&t.pool, &made[0].0).await;
    assert_eq!((rows.len(), rows[0].0.as_str(), rows[0].1.as_str()), (1, "ROLE_LINK_VERIFY", admin.id.as_str()));
    let new: Value = serde_json::from_str(rows[0].3.as_deref().unwrap()).unwrap();
    assert_eq!(new, json!({"role_id": rid, "role": title, "verified": true}));
    t.upstream.wait_for_hook(&role_sync(&u.id)).await;
    assert!(core.permissions.roles(&u.id).await.unwrap().contains(&title));

    // An existing pending link is verified, not doubled (W3-ROL-7), and an
    // expiry it carried is cleared.
    let asked = link(&t.pool, &pending, &rid, false).await;
    let expire = "UPDATE user_role_link SET expires_at = UTC_TIMESTAMP() - INTERVAL 1 DAY WHERE id = ?";
    sqlx::query(expire).bind(&asked).execute(&t.pool).await.unwrap();
    let body = json!({"user_id": format!(" {} ", pending.id), "role_id": rid});
    post(&t, &tok, &body).await.ok();
    let expiry: Option<chrono::NaiveDateTime> =
        sqlx::query_scalar("SELECT expires_at FROM user_role_link WHERE id = ?")
            .bind(&asked)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(expiry, None, "the revived link no longer expires");
    assert_eq!(links(&t.pool, &pending.id, &rid).await, [(asked, true)]);

    // A removal takes both links of the pair (W3-ROL-2) and reaches Discord (W3-ROL-12).
    let second = link(&t.pool, &u, &rid, false).await;
    let res = delete(&t, &tok, &json!({"user_id": u.id, "role_id": rid})).await;
    res.ok();
    assert_eq!(res.general(), Some("User Role deleted successfully"));
    assert_eq!(links(&t.pool, &u.id, &rid).await.len(), 0);
    let deleted = audits(&t.pool, &second).await;
    assert_eq!(deleted[0].0, "ROLE_LINK_DELETE");
    let old: Value = serde_json::from_str(deleted[0].2.as_deref().unwrap()).unwrap();
    assert_eq!(old, json!({"role_id": rid, "role": title, "verified": false}));
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>delete<|=|>{title}<|=|>{}", u.id)).await;
    assert!(!core.permissions.roles(&u.id).await.unwrap().contains(&title), "cached roles cleared");
    let again = delete(&t, &tok, &json!({"user_id": u.id, "role_id": rid})).await;
    again.assert_bad("Role link not found.");
    delete(&t, &tok, &json!({"role_id": rid})).await.assert_bad("Role link not found.");

    drop_marked(&t.pool, &m).await;
    drop_account(&t.pool, &u).await;
    drop_account(&t.pool, &pending).await;
}

#[tokio::test]
async fn a_grant_checks_its_body_the_role_the_user_and_the_caller() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let rid = role(&t.pool, &format!("{m} checks"), &admin).await;
    let u = throwaway(&t.pool, "rg3").await;
    let general = |res: &Res| {
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
        res.json["message"]["general"][0].clone()
    };
    let res = post(&t, &tok, &json!({"user_id": u.id, "role_id": rid, "is_admin": true})).await;
    assert_eq!(general(&res), json!({"is_admin": ["Unknown field."]}));
    let res = post(&t, &tok, &json!({"role_id": " ", "join_date": "soon"})).await;
    assert_eq!(
        general(&res),
        json!({
            "user_id": ["This field is required."],
            "role_id": ["This field may not be blank."],
            "join_date": ["Date has wrong format. Use one of these formats instead: YYYY-MM-DD."]
        })
    );
    post(&t, &tok, &json!({"user_id": u.id, "role_id": "no-such-role"})).await.assert_bad("Role not found.");
    post(&t, &tok, &json!({"user_id": "no-such-user", "role_id": rid})).await.assert_bad("No user with this id.");
    suspended(&t.pool, &u.id, true).await;
    post(&t, &tok, &json!({"user_id": u.id, "role_id": rid})).await.assert_bad("No user with this id.");
    suspended(&t.pool, &u.id, false).await;
    let res = post(&t, &tok, &json!({"user_id": admin.id.to_uppercase(), "role_id": rid})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(OWN)));
    link(&t.pool, &admin, &rid, true).await;
    let res = delete(&t, &tok, &json!({"user_id": admin.id, "role_id": rid})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(OWN)));
    let learner = token(&someone(&t.pool).await);
    let res = post(&t, &learner, &json!({"user_id": u.id, "role_id": rid})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = delete(&t, &learner, &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert!(links(&t.pool, &u.id, &rid).await.is_empty(), "nothing written");

    drop_marked(&t.pool, &m).await;
    drop_account(&t.pool, &u).await;
}

#[tokio::test]
async fn intern_roles_go_through_the_team_and_their_removal_ends_the_membership() {
    let Some(t) = TestApp::start().await else { return };
    let mut cast = Cast::new(&t.pool, "rgi", 2).await;
    let tok = token(&cast.admin);
    let team = cast.team(&t.pool, true).await;
    let closed = cast.team(&t.pool, false).await;
    let (intern, lead) = (role_id(&t.pool, "Intern").await, role_id(&t.pool, "Intern Lead").await);
    let dates = |b: Value| {
        let mut b = b;
        b["join_date"] = json!((today() - chrono::Duration::days(1)).to_string());
        b["end_date"] = json!((today() + chrono::Duration::days(30)).to_string());
        b
    };
    post(&t, &tok, &json!({"user_id": cast.id(0), "role_id": intern}))
        .await
        .assert_bad("team_id is required when assigning the Intern or Intern Lead role.");
    let res = post(&t, &tok, &dates(json!({"user_id": cast.id(0), "role_id": intern, "team_id": closed}))).await;
    assert_eq!(
        res.json["message"]["general"][0],
        json!({"team_id": [format!("{} ({}) is inactive. Activate it first.", cast.team_name(1), code(&t.pool, &closed).await)]})
    );
    let res = post(&t, &tok, &dates(json!({"user_id": cast.id(0), "role_id": intern, "team_id": team}))).await;
    let team_json = json!({"id": team, "name": cast.team_name(0), "code": code(&t.pool, &team).await});
    assert_eq!(res.ok(), &json!({"message": ADDED, "intern_team_created": true, "promoted": false, "team": team_json}));
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>update<|=|>Intern<|=|>{}", cast.id(0))).await;
    let res = post(&t, &tok, &json!({"user_id": cast.id(0), "role_id": lead})).await;
    assert_eq!(res.ok()["promoted"], true, "their own team is used: {}", res.json);
    assert_eq!(links(&t.pool, cast.id(0), &lead).await.len(), 1);
    assert_eq!(audits(&t.pool, &links(&t.pool, cast.id(0), &lead).await[0].0).await[0].0, "ROLE_LINK_VERIFY");
    post(&t, &tok, &json!({"user_id": cast.id(0), "role_id": intern, "team_id": team}))
        .await
        .assert_bad(&format!("This user is already an active intern in {}.", cast.team_name(0)));

    let res = delete(&t, &tok, &json!({"user_id": cast.id(0), "role_id": intern})).await;
    res.ok();
    let state: (String, bool) =
        sqlx::query_as("SELECT intern_status, is_current FROM user_intern_team_link WHERE user_id = ? ORDER BY created_at DESC LIMIT 1")
            .bind(cast.id(0))
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(state, ("INACTIVE".to_owned(), false));
    assert!(links(&t.pool, cast.id(0), &lead).await.is_empty(), "Intern Lead goes with Intern");
    cast.finish(&t.pool).await;
}

/// The code of team `id`.
async fn code(pool: &sqlx::MySqlPool, id: &str) -> String {
    sqlx::query_scalar("SELECT code FROM intern_teams WHERE id = ?").bind(id).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn the_mentor_role_approves_an_application_and_its_removal_revokes_it() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let tok = token(&admin(&t.pool).await);
    let team = Team::new(&t.pool, "rgm", 1).await;
    let mentor = role_id(&t.pool, "Mentor").await;
    let (ig_id, _) = ig(&t.pool, 3).await;
    let general = |res: Res| res.json["message"]["general"][0].clone();
    let res = post(&t, &tok, &json!({"user_id": team.id(0), "role_id": mentor})).await;
    assert_eq!(general(res), json!({"mentor_tier": ["mentor_tier is required when assigning the Mentor role."]}));
    let res = post(&t, &tok, &json!({"user_id": team.id(0), "role_id": mentor, "mentor_tier": "IG_MENTOR"})).await;
    assert_eq!(general(res), json!({"ig_ids": ["ig_ids is required for IG_MENTOR tier."]}));
    let res = post(
        &t,
        &tok,
        &json!({"user_id": team.id(0), "role_id": mentor, "mentor_tier": "CAMPUS_MENTOR", "ig_ids": ["nope"]}),
    )
    .await;
    assert_eq!(
        general(res),
        json!({"ig_ids": ["The following IG IDs are invalid or not active: nope"], "org_id": ["org_id is required for CAMPUS_MENTOR."]})
    );
    let body = json!({"user_id": team.id(0), "role_id": mentor, "mentor_tier": "IG_MENTOR", "ig_ids": [ig_id]});
    assert_eq!(post(&t, &tok, &body).await.ok()["mentor_profile_created"], true);
    let apps = apps_of(&t.pool, team.id(0)).await;
    assert_eq!((apps.len(), apps[0].1.as_str()), (1, "APPROVED"));
    assert!(holds_mentor_role(&t.pool, team.id(0)).await);
    assert!(ig_links(&t.pool, team.id(0)).await.iter().any(|(id, _)| id.eq_ignore_ascii_case(&ig_id)));
    t.upstream.wait_for_hook(&role_sync(team.id(0))).await;
    assert_eq!(post(&t, &tok, &body).await.ok()["mentor_profile_created"], false, "the open application is reused");
    assert_eq!(apps_of(&t.pool, team.id(0)).await.len(), 1);

    let res = delete(&t, &tok, &json!({"user_id": team.id(0), "role_id": mentor})).await;
    res.ok();
    assert_eq!(apps_of(&t.pool, team.id(0)).await[0].1, "GRANT_REVOKED");
    assert!(!holds_mentor_role(&t.pool, team.id(0)).await);
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn the_company_role_verifies_a_company_and_its_removal_deactivates_it() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let tok = token(&admin(&t.pool).await);
    let team = Team::new(&t.pool, "rgc", 1).await;
    let company = role_id(&t.pool, "Company").await;
    let res = post(&t, &tok, &json!({"user_id": team.id(0), "role_id": company, "company_name": ""})).await;
    assert_eq!(res.json["message"]["general"][0], json!({"company_name": ["This field may not be blank."]}));
    let res = post(&t, &tok, &json!({"user_id": team.id(0), "role_id": company})).await;
    assert_eq!(
        res.json["message"]["general"][0],
        json!({
            "company_name": ["company_name is required when assigning the Company role."],
            "company_description": ["company_description is required when assigning the Company role."]
        })
    );
    let body = json!({"user_id": team.id(0), "role_id": company, "company_name": team.mark, "company_description": "Made by a grant."});
    assert_eq!(post(&t, &tok, &body).await.ok()["company_created"], true);
    let status = || async {
        sqlx::query_scalar::<_, String>("SELECT status FROM company WHERE company_user_id = ?")
            .bind(team.id(0))
            .fetch_one(&t.pool)
            .await
            .unwrap()
    };
    assert_eq!(status().await, "verified");
    assert_eq!(links(&t.pool, team.id(0), &company).await.len(), 1);
    assert_eq!(post(&t, &tok, &body).await.ok()["company_created"], false);
    delete(&t, &tok, &json!({"user_id": team.id(0), "role_id": company})).await.ok();
    assert_eq!(status().await, "deactivated");
    assert_eq!(links(&t.pool, team.id(0), &company).await.len(), 0);
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn removing_admins_keeps_the_system_admin_and_the_floor() {
    let _accounts = adding_accounts().await;
    let Some(pending) = Pending::new(&[]).await else { return };
    let pool = pending.pool.clone();
    let (sys, other) = (throwaway(&pool, "rga").await, throwaway(&pool, "rgb").await);
    drop(pending);
    let Some(p) = Pending::new(&[("SYSTEM_ADMIN_ID", &sys.id)]).await else { return };
    let t = p.start().await;
    let tok = token(&admin(&t.pool).await);
    let admins = role_id(&t.pool, "Admins").await;
    link(&t.pool, &sys, &admins, true).await;
    link(&t.pool, &other, &admins, true).await;
    delete(&t, &tok, &json!({"user_id": sys.id, "role_id": admins}))
        .await
        .assert_bad("The system admin keeps the Admins role.");
    assert_eq!(links(&t.pool, &sys.id, &admins).await.len(), 1);
    // The floor counts the other verified, active Admins: hide all but one.
    let mut tx = t.pool.begin().await.unwrap();
    sqlx::query("UPDATE user_role_link SET verified = 0 WHERE role_id = ? AND user_id NOT IN (?, ?)")
        .bind(&admins)
        .bind(&sys.id)
        .bind(&other.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let floor = roles::grant::admin_floor(&mut tx, &other.id, None).await.unwrap();
    assert_eq!(floor, Some("At least two Admins must remain. Make someone else an Admin first."));
    assert_eq!(roles::grant::admin_floor(&mut tx, "nobody", None).await.unwrap(), None, "two others remain");
    tx.rollback().await.unwrap();
    delete(&t, &tok, &json!({"user_id": other.id, "role_id": admins})).await.ok();
    assert_eq!(links(&t.pool, &other.id, &admins).await.len(), 0);
    drop_account(&t.pool, &sys).await;
    drop_account(&t.pool, &other).await;
}

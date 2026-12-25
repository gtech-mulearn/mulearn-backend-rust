//! `GET {id}/grants/` and `DELETE {id}/grants/{grant_id}/`: the company's
//! managers and Admins read and revoke; a revoke ends the application as
//! GRANT_REVOKED (Q3) with its effects row by row, and that application can
//! be neither edited nor approved again.

use mentors::review::grants::{NO_GRANT, NOT_ALLOWED_REVOKE, NOT_ALLOWED_VIEW, REVOKED_NOTE};
use serde_json::json;

use super::{M, Team, actions, app_state, grants, holds_mentor_role, mentor, org_links, role_sync};
use crate::common::{TestApp, adding_accounts, admin, token};
use crate::companies::{coded, link};

#[tokio::test]
async fn the_companys_managers_revoke_a_grant_and_the_application_ends_for_good() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "grv", 4).await;
    let (company, org) = team.company(&t.pool, 0, "verified", "co").await;
    link(&t.pool, &company, team.user(1), team.user(0), "Accepted").await;
    let (app, grant) = mentor(&t.pool, team.user(2), "COMPANY_MENTOR", &org, Some(true)).await;
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
         VALUES (UUID(), ?, ?, 1, ?, UTC_TIMESTAMP())",
    )
    .bind(team.id(2))
    .bind(&org)
    .bind(team.id(0))
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_settings (id, user_id, active_persona, active_scope_type, active_scope_id, created_by,
                                    updated_by, created_at, updated_at)
         VALUES (UUID(), ?, 'mentor', 'COMPANY_MENTOR', ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(team.id(2))
    .bind(&org)
    .bind(team.id(2))
    .bind(team.id(2))
    .execute(&t.pool)
    .await
    .unwrap();
    let list = format!("{M}/{app}/grants/");
    let one = format!("{M}/{app}/grants/{grant}/");
    coded(&t.get(&list, Some(team.tok(3))).await, 403, NOT_ALLOWED_VIEW);
    coded(&t.json("DELETE", &one, Some(team.tok(3)), &json!({})).await, 403, NOT_ALLOWED_REVOKE);
    let res = t.get(&list, Some(team.tok(1))).await;
    let rows = res.ok().as_array().unwrap().clone();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (
            &rows[0]["id"],
            &rows[0]["scope_type"],
            &rows[0]["scope_id"],
            &rows[0]["is_active"],
            &rows[0]["granted_by_name"]
        ),
        (&json!(grant), &json!("COMPANY_MENTOR"), &json!(org), &json!(true), &json!(team.name(2)))
    );
    let admin_tok = token(&admin(&t.pool).await);
    t.get(&list, Some(&admin_tok)).await.ok();
    let missing = format!("{M}/00000000-0000-0000-0000-000000000000/grants/");
    coded(&t.get(&missing, Some(&admin_tok)).await, 404, "Mentor application not found.");
    let res = t.json("DELETE", &one, Some(team.tok(1)), &json!({})).await;
    assert_eq!(res.general(), Some("Grant revoked successfully. The associated application has been rejected."));
    assert_eq!(app_state(&t.pool, &app).await, ("GRANT_REVOKED".to_owned(), Some(REVOKED_NOTE.to_owned())));
    assert_eq!(grants(&t.pool, &app).await, [("COMPANY_MENTOR".to_owned(), Some(org.clone()), false)]);
    let revoked_by: Option<String> = sqlx::query_scalar("SELECT revoked_by FROM mentor_scope_grant WHERE id = ?")
        .bind(&grant)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(revoked_by.as_deref(), Some(team.id(1)));
    assert!(!holds_mentor_role(&t.pool, team.id(2)).await);
    assert_eq!(org_links(&t.pool, team.id(2)).await, [(org.clone(), true)], "the membership stays");
    let persona: (String, Option<String>) =
        sqlx::query_as("SELECT active_persona, active_scope_type FROM user_settings WHERE user_id = ?")
            .bind(team.id(2))
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(persona, ("learner".to_owned(), None), "the persona falls back (W4-MEN-26)");
    let kinds: Vec<_> = actions(&t.pool, team.id(2)).await.into_iter().map(|(a, e, _)| (a, e)).collect();
    assert_eq!(kinds, [("MENTOR_REVOKE".to_owned(), app.clone())]);
    t.upstream.wait_for_hook(&role_sync(team.id(2))).await;
    coded(&t.json("DELETE", &one, Some(team.tok(0)), &json!({})).await, 404, NO_GRANT);
    // GRANT_REVOKED is final: no edit, no new decision.
    let res =
        t.json("PATCH", &format!("{M}/register/"), Some(team.tok(2)), &json!({"id": app, "reason": "Back"})).await;
    res.assert_bad("This mentor application can no longer be edited. Please submit a new application.");
    let res = t.json("PATCH", &format!("{M}/verify/{app}/"), Some(team.tok(0)), &json!({"status": "APPROVED"})).await;
    res.assert_bad(mentors::review::verify::REVOKED);
    team.drop(&t.pool).await;
}

//! `deactivate/`, `{company_id}/deactivate/` and `{company_id}/reactivate/`:
//! nobody keeps acting for a deactivated company (co-admins, invitees and
//! mentors lose it, collaborations are withdrawn and sponsorships cleared,
//! W4-COM-9), each path writes its audit row and notifications in its
//! transaction (W4-COM-10), and only Admins bring a company back.

use companies::deactivation::{DEACTIVATED, NO_DEACTIVATED, NO_OWN, NO_VERIFIED, REACTIVATED};
use serde_json::json;

use super::{C, Crew, audits, coded, column, company, done, link, mark, mentor, note, notes, remarks};
use crate::common::{TestApp, adding_accounts, admin, fraction, token};

#[tokio::test]
async fn the_owner_deactivates_and_everyone_loses_it() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "dea", 5).await;
    let (owner, co, invitee, guide) = (&crew.users[0], &crew.users[1], &crew.users[2], &crew.users[3]);
    let m = mark("dea");
    let (id, org) = company(&t.pool, owner, "verified", &m).await;
    let accepted = link(&t.pool, &id, co, owner, "Accepted").await;
    let pending = link(&t.pool, &id, invitee, owner, "Pending").await;
    let grant = mentor(&t.pool, guide, &org, true).await;
    let collab = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO company_collaboration (id, company_id, collab_type, title, status, created_by, updated_by,
                                            created_at, updated_at)
         VALUES (?, ?, 'SPONSOR', ?, 'OPEN', ?, ?, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
    )
    .bind(&collab)
    .bind(&id)
    .bind(&m)
    .bind(&owner.id)
    .bind(&owner.id)
    .execute(&t.pool)
    .await
    .unwrap();
    let ig = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO interest_group (id, name, code, created_by, updated_by, created_at, updated_at, sponsor_company_id,
                                     sponsor_status)
         VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP(), ?, 'approved')",
    )
    .bind(&ig)
    .bind(&m)
    .bind(&ig[..10])
    .bind(&owner.id)
    .bind(&owner.id)
    .bind(&id)
    .execute(&t.pool)
    .await
    .unwrap();
    let own = format!("{C}/deactivate/");
    for i in [1, 2, 3, 4] {
        coded(&t.json("POST", &own, Some(crew.tok(i)), &json!({})).await, 403, NO_OWN);
    }
    assert_eq!(column(&t.pool, "company", "status", &id).await.as_deref(), Some("verified"));
    done(&t.json("POST", &own, Some(crew.tok(0)), &json!({})).await, DEACTIVATED);
    assert_eq!(column(&t.pool, "company", "status", &id).await.as_deref(), Some("deactivated"));
    assert_eq!(column(&t.pool, "company", "deleted_by", &id).await, Some(owner.id.clone()));
    for l in [&accepted, &pending] {
        assert_eq!(column(&t.pool, "company_admin_link", "status", l).await.as_deref(), Some("Revoked"), "W4-COM-9");
        assert_eq!(column(&t.pool, "company_admin_link", "revoked_by_id", l).await, Some(owner.id.clone()));
    }
    assert_eq!(column(&t.pool, "mentor_scope_grant", "is_active", &grant).await.as_deref(), Some("0"));
    assert_eq!(column(&t.pool, "mentor_scope_grant", "revoked_by", &grant).await, Some(owner.id.clone()));
    assert_eq!(column(&t.pool, "company_collaboration", "status", &collab).await.as_deref(), Some("WITHDRAWN"));
    assert_eq!(column(&t.pool, "interest_group", "sponsor_company_id", &ig).await, None);
    assert_eq!(column(&t.pool, "interest_group", "sponsor_status", &ig).await, None);
    let to = |s: &str| json!({"status": s});
    assert_eq!(
        audits(&t.pool, &id).await,
        [("COMPANY_DEACTIVATED".to_owned(), owner.id.clone(), to("verified"), to("deactivated"))]
    );
    let why = Some("deactivated (self-service by owner)".to_owned());
    assert_eq!(remarks(&t.pool, &id).await, [("COMPANY_DEACTIVATED".to_owned(), why)]);
    let told = note("Company Deactivated", &format!("\"{m}\" has been deactivated."));
    assert_eq!(notes(&t.pool, &co.id, &id).await, std::slice::from_ref(&told), "the co-admin is told");
    assert_eq!(notes(&t.pool, &invitee.id, &id).await, [], "an invitee is not");
    assert_eq!(notes(&t.pool, &owner.id, &id).await, [], "the owner did it");
    assert_eq!(notes(&t.pool, &admin(&t.pool).await.id, &id).await, [told], "the Admins are told");
    coded(&t.json("POST", &own, Some(crew.tok(0)), &json!({})).await, 403, NO_OWN);
    let profile = t.get(&format!("{C}/profile/"), Some(crew.tok(1))).await;
    coded(&profile, 404, companies::profile::NOT_FOUND);
    sqlx::query("DELETE FROM interest_group WHERE id = ?").bind(&ig).execute(&t.pool).await.unwrap();
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn admins_deactivate_and_reactivate() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let crew = Crew::new(&t.pool, "dear", 2).await;
    let m = mark("dear");
    let (id, _) = company(&t.pool, &crew.users[0], "verified", &m).await;
    let co = link(&t.pool, &id, &crew.users[1], &crew.users[0], "Accepted").await;
    let (off, on) = (format!("{C}/{id}/deactivate/"), format!("{C}/{id}/reactivate/"));
    coded(&t.json("POST", &on, Some(&tok), &json!({})).await, 404, NO_DEACTIVATED);
    done(&t.json("POST", &off, Some(&tok), &json!({})).await, DEACTIVATED);
    assert_eq!(column(&t.pool, "company", "deleted_by", &id).await, Some(admin.id.clone()));
    assert_eq!(column(&t.pool, "company_admin_link", "status", &co).await.as_deref(), Some("Revoked"));
    assert_eq!(fraction(&t.pool, "company", "deleted_at", &id).await, Some(0), "whole seconds");
    assert_eq!(fraction(&t.pool, "company_admin_link", "revoked_at", &co).await, Some(0));
    coded(&t.json("POST", &off, Some(&tok), &json!({})).await, 404, NO_VERIFIED);
    done(&t.json("POST", &on, Some(&tok), &json!({})).await, REACTIVATED);
    assert_eq!(column(&t.pool, "company", "status", &id).await.as_deref(), Some("verified"));
    assert_eq!(column(&t.pool, "company", "deleted_at", &id).await, None);
    assert_eq!(column(&t.pool, "company", "deleted_by", &id).await, None);
    assert_eq!(column(&t.pool, "company_admin_link", "status", &co).await.as_deref(), Some("Revoked"), "stays gone");
    let to = |s: &str| json!({"status": s});
    assert_eq!(
        audits(&t.pool, &id).await,
        [
            ("COMPANY_DEACTIVATED".to_owned(), admin.id.clone(), to("verified"), to("deactivated")),
            ("COMPANY_REACTIVATED".to_owned(), admin.id.clone(), to("deactivated"), to("verified")),
        ]
    );
    assert_eq!(remarks(&t.pool, &id).await[0].1.as_deref(), Some("deactivated by platform admin"));
    let deactivated = note("Company Deactivated", &format!("\"{m}\" has been deactivated."));
    assert_eq!(
        notes(&t.pool, crew.id(0), &id).await,
        [deactivated.clone(), note("Company Reactivated", &format!("\"{m}\" has been reactivated."))]
    );
    assert_eq!(notes(&t.pool, crew.id(1), &id).await, [deactivated]);
    assert_eq!(notes(&t.pool, &admin.id, &id).await, [], "an Admin's own deactivation is not reported to Admins");
    for action in ["deactivate", "reactivate"] {
        let res = t.json("POST", &format!("{C}/no-such-company/{action}/"), Some(&tok), &json!({})).await;
        assert_eq!(res.json["statusCode"], 404, "{}", res.json);
    }
    crew.drop(&t.pool).await;
}

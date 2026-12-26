//! `Change::repoint` and `Change::revoke`: what they write and audit, and
//! what they refuse, in Django's order (W5-DYN-4).

use platform::capability::{Grantee, Refusal, kind};
use serde_json::json;

use super::{Audit, Cap, STUDENT};
use crate::common::suspended;

#[tokio::test]
async fn a_repoint_moves_the_grant_and_audits_both_roles() {
    let Some(mut c) = Cap::start().await else { return };
    let (old, old_title) = c.role("from", false).await;
    let (new, new_title) = c.role("to", false).await;
    let other = c.user("cap-other").await;
    let mut ch = c.change().await;
    let id = ch.grant(Grantee::Role, kind::COLLEGE_LEVELS, &old).await.unwrap().unwrap();
    ch.commit().await.unwrap();
    // Made by someone else, a while ago.
    let sql =
        "UPDATE dynamic_role SET created_by = ?, updated_by = ?, created_at = '2020-01-01', updated_at = '2020-01-01'
               WHERE id = ?";
    sqlx::query(sql).bind(&other.id).bind(&other.id).bind(&id).execute(&c.pool).await.unwrap();

    let mut ch = c.change().await;
    assert_eq!(ch.repoint(Grantee::Role, &id, &new.to_uppercase()).await.unwrap(), Ok(()));
    assert_eq!(c.row(Grantee::Role, &id).await.unwrap().1, old, "nothing is visible before the commit");
    ch.commit().await.unwrap();

    let a = c.actor.id.clone();
    let row = (kind::COLLEGE_LEVELS.into(), new.clone(), other.id.clone(), a.clone(), false);
    assert_eq!(c.row(Grantee::Role, &id).await, Some(row));
    let before = json!({"type": kind::COLLEGE_LEVELS, "role": old, "title": old_title});
    let after = json!({"type": kind::COLLEGE_LEVELS, "role": new, "title": new_title});
    let audit = (a, None, "dynamic_role".into(), Some(before), Some(after));
    assert_eq!(c.audits("CAPABILITY_UPDATE", &id).await, [audit]);
    c.finish().await;
}

#[tokio::test]
async fn a_user_repoint_needs_an_active_user_and_audits_the_new_one() {
    let Some(mut c) = Cap::start().await else { return };
    let (from, to, gone) = (c.user("cap-from").await, c.user("cap-to").await, c.user("cap-gone").await);
    suspended(&c.pool, &gone.id, true).await;
    let mut ch = c.change().await;
    let id = ch.grant(Grantee::User, kind::LC_REPORTS, &from.id).await.unwrap().unwrap();
    ch.commit().await.unwrap();

    let mut ch = c.change().await;
    assert_eq!(ch.repoint(Grantee::User, &id, &gone.id).await.unwrap(), Err(Refusal::UnknownUser));
    assert_eq!(ch.repoint(Grantee::User, &id, &to.id).await.unwrap(), Ok(()));
    ch.commit().await.unwrap();

    let a = c.actor.id.clone();
    assert_eq!(c.row(Grantee::User, &id).await.map(|r| (r.1, r.3)), Some((to.id.clone(), a.clone())));
    let before = json!({"type": kind::LC_REPORTS, "user_id": from.id});
    let after = json!({"type": kind::LC_REPORTS, "user_id": to.id});
    let audit = (a, Some(to.id.clone()), "dynamic_user".into(), Some(before), Some(after));
    assert_eq!(c.audits("CAPABILITY_UPDATE", &id).await, [audit]);
    c.finish().await;
}

#[tokio::test]
async fn repoint_checks_the_body_then_the_grant_then_duplicates() {
    let Some(mut c) = Cap::start().await else { return };
    let ((one, _), (two, _), (free, _)) =
        (c.role("one", false).await, c.role("two", false).await, c.role("free", false).await);
    let (label, label_title) = c.role("label", true).await;
    let user = c.user("cap-user").await;
    let mut ch = c.change().await;
    let id = ch.grant(Grantee::Role, kind::CHANNELS, &one).await.unwrap().unwrap();
    ch.grant(Grantee::Role, kind::CHANNELS, &two).await.unwrap().unwrap();
    ch.commit().await.unwrap();

    let mut ch = c.change().await;
    let missing = "no-such-grant";
    // The new role or user is checked before the grant (W5-DYN-4).
    assert_eq!(ch.repoint(Grantee::Role, missing, "no-such-role").await.unwrap(), Err(Refusal::UnknownRole));
    let student = Err(Refusal::LearnerRole("Student".into()));
    assert_eq!(ch.repoint(Grantee::Role, missing, STUDENT).await.unwrap(), student);
    assert_eq!(ch.repoint(Grantee::User, missing, "no-such-user").await.unwrap(), Err(Refusal::UnknownUser));
    assert_eq!(ch.repoint(Grantee::Role, missing, &free).await.unwrap(), Err(Refusal::NoGrant(Grantee::Role)));
    assert_eq!(ch.repoint(Grantee::User, missing, &user.id).await.unwrap(), Err(Refusal::NoGrant(Grantee::User)));
    // A role grant's id names no user grant.
    assert_eq!(ch.repoint(Grantee::User, &id, &user.id).await.unwrap(), Err(Refusal::NoGrant(Grantee::User)));
    // W5-DYN-1.
    assert_eq!(ch.repoint(Grantee::Role, &id, &label).await.unwrap(), Err(Refusal::LearnerRole(label_title)));
    assert_eq!(ch.repoint(Grantee::Role, &id, &two).await.unwrap(), Err(Refusal::Exists(Grantee::Role)));
    assert_eq!(ch.repoint(Grantee::Role, &id, &one).await.unwrap(), Err(Refusal::Exists(Grantee::Role)), "its own");
    ch.commit().await.unwrap();

    assert_eq!(c.row(Grantee::Role, &id).await.unwrap().1, one);
    assert_eq!(c.audits("CAPABILITY_UPDATE", &id).await, Vec::<Audit>::new());
    c.finish().await;
}

#[tokio::test]
async fn a_revoke_deletes_the_grant_and_audits_what_it_was() {
    let Some(mut c) = Cap::start().await else { return };
    let (role, title) = c.role("revoke", false).await;
    let user = c.user("cap-revoke").await;
    let mut ch = c.change().await;
    let by_role = ch.grant(Grantee::Role, kind::CAMPUS, &role).await.unwrap().unwrap();
    let by_user = ch.grant(Grantee::User, kind::CAMPUS, &user.id).await.unwrap().unwrap();
    ch.commit().await.unwrap();

    let mut ch = c.change().await;
    assert_eq!(ch.revoke(Grantee::User, &by_role).await.unwrap(), Err(Refusal::NoGrant(Grantee::User)));
    assert_eq!(ch.revoke(Grantee::Role, &by_role).await.unwrap(), Ok(()));
    assert_eq!(ch.revoke(Grantee::User, &by_user).await.unwrap(), Ok(()));
    assert_eq!(ch.revoke(Grantee::Role, &by_role).await.unwrap(), Err(Refusal::NoGrant(Grantee::Role)), "gone");
    assert!(c.row(Grantee::Role, &by_role).await.is_some(), "nothing is visible before the commit");
    ch.commit().await.unwrap();

    assert_eq!((c.row(Grantee::Role, &by_role).await, c.row(Grantee::User, &by_user).await), (None, None));
    let a = c.actor.id.clone();
    let was = json!({"type": kind::CAMPUS, "role": role, "title": title});
    let audit = (a.clone(), None, "dynamic_role".into(), Some(was), None);
    assert_eq!(c.audits("CAPABILITY_REVOKE", &by_role).await, [audit]);
    let was = json!({"type": kind::CAMPUS, "user_id": user.id});
    let audit = (a, Some(user.id.clone()), "dynamic_user".into(), Some(was), None);
    assert_eq!(c.audits("CAPABILITY_REVOKE", &by_user).await, [audit]);
    c.finish().await;
}

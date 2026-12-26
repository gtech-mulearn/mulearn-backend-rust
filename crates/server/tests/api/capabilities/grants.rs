//! `Change::grant` and `role_refusal`: the rows and audit rows a grant
//! writes, and what it refuses, in Django's order.

use std::time::Duration;

use platform::capability::{Grantee, Refusal, kind, role_refusal};
use serde_json::json;

use super::{Cap, STUDENT};
use crate::common::suspended;

#[tokio::test]
async fn a_role_grant_is_kept_with_its_audit_row_on_commit_only() {
    let Some(c) = Cap::start().await else { return };
    let (role, title) = c.role("grant", false).await;

    let mut ch = c.change().await;
    // Role ids compare as the column's collation compares them; the stored
    // id is the role's own.
    let id = ch.grant(Grantee::Role, kind::CAMPUS, &role.to_uppercase()).await.unwrap().unwrap();
    let parsed = uuid::Uuid::parse_str(&id).unwrap();
    assert_eq!((parsed.get_version_num(), parsed.hyphenated().to_string()), (4, id.clone()));
    assert_eq!(c.row(Grantee::Role, &id).await, None, "nothing is visible before the commit");
    // ...but the caller's own transaction sees it.
    let sql = "SELECT COUNT(*) FROM dynamic_role WHERE id = ?";
    let inside: i64 = sqlx::query_scalar(sql).bind(&id).fetch_one(ch.conn()).await.unwrap();
    assert_eq!(inside, 1);
    let shown = format!("{ch:?}");
    assert!(shown.contains(&c.actor.id) && shown.contains("wrote: true"), "{shown}");
    ch.commit().await.unwrap();

    let a = c.actor.id.clone();
    assert_eq!(c.row(Grantee::Role, &id).await, Some((kind::CAMPUS.into(), role.clone(), a.clone(), a.clone(), true)));
    let new = json!({"type": kind::CAMPUS, "role": role, "title": title});
    assert_eq!(c.audits("CAPABILITY_GRANT", &id).await, [(a, None, "dynamic_role".into(), None, Some(new))]);
    c.finish().await;
}

#[tokio::test]
async fn a_user_grant_names_the_user_as_its_audit_subject() {
    let Some(mut c) = Cap::start().await else { return };
    let user = c.user("cap-u").await;

    let mut ch = c.change().await;
    let id = ch.grant(Grantee::User, kind::HACKATHON, &user.id).await.unwrap().unwrap();
    ch.commit().await.unwrap();

    let a = c.actor.id.clone();
    let row = (kind::HACKATHON.into(), user.id.clone(), a.clone(), a.clone(), true);
    assert_eq!(c.row(Grantee::User, &id).await, Some(row));
    let new = json!({"type": kind::HACKATHON, "user_id": user.id});
    let audit = (a, Some(user.id.clone()), "dynamic_user".into(), None, Some(new));
    assert_eq!(c.audits("CAPABILITY_GRANT", &id).await, [audit]);
    c.finish().await;
}

#[tokio::test]
async fn refusals_come_in_djangos_order_and_write_nothing() {
    let Some(mut c) = Cap::start().await else { return };
    let (role, _) = c.role("refuse", false).await;
    let (label, label_title) = c.role("label", true).await;
    let gone = c.user("cap-gone").await;
    suspended(&c.pool, &gone.id, true).await;

    let mut ch = c.change().await;
    // The type first, matched exactly.
    assert_eq!(ch.grant(Grantee::Role, "campus", &role).await.unwrap(), Err(Refusal::UnknownType));
    assert_eq!(ch.grant(Grantee::Role, "Nope", "no-such-role").await.unwrap(), Err(Refusal::UnknownType));
    assert_eq!(ch.grant(Grantee::Role, kind::CAMPUS, "no-such-role").await.unwrap(), Err(Refusal::UnknownRole));
    assert_eq!(ch.grant(Grantee::User, kind::CAMPUS, "no-such-user").await.unwrap(), Err(Refusal::UnknownUser));
    assert_eq!(ch.grant(Grantee::User, kind::CAMPUS, &gone.id).await.unwrap(), Err(Refusal::UnknownUser), "suspended");
    // W5-DYN-1.
    assert_eq!(
        ch.grant(Grantee::Role, kind::CAMPUS, STUDENT).await.unwrap(),
        Err(Refusal::LearnerRole("Student".into()))
    );
    assert_eq!(ch.grant(Grantee::Role, kind::CAMPUS, &label).await.unwrap(), Err(Refusal::LearnerRole(label_title)));
    ch.commit().await.unwrap();

    for (grantee, target) in [(Grantee::Role, role.as_str()), (Grantee::Role, &label), (Grantee::User, &gone.id)] {
        assert_eq!(c.count(grantee, kind::CAMPUS, target).await, 0);
    }
    let sql = "SELECT COUNT(*) FROM system_action_log WHERE actor_user_id = ?";
    let audits: i64 = sqlx::query_scalar(sql).bind(&c.actor.id).fetch_one(&c.pool).await.unwrap();
    assert_eq!(audits, 0);
    c.finish().await;
}

#[tokio::test]
async fn the_same_grant_twice_is_refused_however_its_id_is_written() {
    let Some(mut c) = Cap::start().await else { return };
    let (role, _) = c.role("twice", false).await;
    let user = c.user("cap-twice").await;

    let mut ch = c.change().await;
    ch.grant(Grantee::Role, kind::CAMPUS, &role).await.unwrap().unwrap();
    ch.grant(Grantee::User, kind::CAMPUS, &user.id).await.unwrap().unwrap();
    ch.commit().await.unwrap();

    let mut ch = c.change().await;
    let again = ch.grant(Grantee::Role, kind::CAMPUS, &role.to_uppercase()).await.unwrap();
    assert_eq!(again, Err(Refusal::Exists(Grantee::Role)));
    let again = ch.grant(Grantee::User, kind::CAMPUS, &user.id.to_uppercase()).await.unwrap();
    assert_eq!(again, Err(Refusal::Exists(Grantee::User)));
    // Another type of the same role is a new grant.
    ch.grant(Grantee::Role, kind::CHANNELS, &role).await.unwrap().unwrap();
    ch.commit().await.unwrap();

    assert_eq!(c.count(Grantee::Role, kind::CAMPUS, &role).await, 1);
    assert_eq!(c.count(Grantee::User, kind::CAMPUS, &user.id).await, 1);
    assert_eq!(c.count(Grantee::Role, kind::CHANNELS, &role).await, 1);
    c.finish().await;
}

#[tokio::test]
async fn role_refusal_reads_the_role_without_waiting_for_its_lock() {
    let Some(c) = Cap::start().await else { return };
    let (role, _) = c.role("check", false).await;
    let (label, label_title) = c.role("check-label", true).await;

    // Another transaction holds the role's row.
    let mut holder = c.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM role WHERE id = ? FOR UPDATE").bind(&role).execute(&mut *holder).await.unwrap();
    let mut conn = c.pool.acquire().await.unwrap();
    let read = tokio::time::timeout(Duration::from_secs(3), role_refusal(&mut conn, &role)).await;
    assert_eq!(read.expect("role_refusal must not lock").unwrap(), None);
    holder.rollback().await.unwrap();

    assert_eq!(role_refusal(&mut conn, "no-such-role").await.unwrap(), Some(Refusal::UnknownRole));
    assert_eq!(role_refusal(&mut conn, STUDENT).await.unwrap(), Some(Refusal::LearnerRole("Student".into())));
    assert_eq!(role_refusal(&mut conn, &label).await.unwrap(), Some(Refusal::LearnerRole(label_title)));
    drop(conn);
    c.finish().await;
}

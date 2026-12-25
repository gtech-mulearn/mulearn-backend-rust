//! Who a typed notification reaches, and when it becomes one broadcast
//! row ([`notify::dispatch::Audience`], the 500-recipient switch).
//!
//! Audiences over the seed's own members are written in a transaction that
//! is rolled back and compared with the same audience asked of the database
//! another way; the interest audience uses throwaway accounts and commits.

use chrono::{Duration, NaiveDateTime};
use notify::dispatch::{Audience, BROADCAST_THRESHOLD, Dispatch, Kind, Outbox, Sent};
use serde_json::{Value, json};
use sqlx::{MySql, MySqlPool, Transaction};

use super::dispatch::{People, rows};

/// Active users of `from_where` (alias `u`, `?` bound to `args`) other than
/// `actor`, by id.
async fn expected(tx: &mut Transaction<'_, MySql>, from_where: &str, args: &[&str], actor: &str) -> Vec<String> {
    let sql = format!(
        "SELECT DISTINCT u.id {from_where} AND u.suspended_at IS NULL AND u.suspended_by IS NULL AND u.id <> ? ORDER BY u.id"
    );
    let q = args.iter().fold(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), |q, a| q.bind(*a));
    q.bind(actor).fetch_all(&mut **tx).await.unwrap()
}

async fn first(pool: &MySqlPool, sql: &str) -> Option<(String, String)> {
    sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned())).fetch_optional(pool).await.unwrap()
}

/// A deleted draft event by `by` (no list shows it), organised as given.
async fn event(pool: &MySqlPool, by: &str, organiser: &str, org: Option<&str>, ig: Option<&str>) -> String {
    let id = format!("ntf-{}", super::hex_id());
    sqlx::query(
        "INSERT INTO events (id, name, title, created_by, updated_by, created_at, updated_at, start_datetime,
             end_datetime, organiser_type, scope_org_id, organiser_org_id, organiser_ig_id, organiser_ci_id, status, deleted_at)
         VALUES (?, 'w4p', 'w4p audience', ?, ?, NOW(), NOW(), NOW(), NOW() + INTERVAL 1 HOUR, ?, ?, ?, ?, 'w4p-chapter',
                 'draft', NOW())",
    )
    .bind(&id)
    .bind(by)
    .bind(by)
    .bind(organiser)
    .bind(org)
    .bind(org)
    .bind(ig)
    .execute(pool)
    .await
    .unwrap();
    id
}

fn personal(sent: Sent) -> Vec<String> {
    match sent {
        Sent::Personal(users) => users,
        other => panic!("{other:?}"),
    }
}

/// `(target_type, target_id)` of a broadcast.
async fn target(tx: &mut Transaction<'_, MySql>, sent: &Sent) -> (String, Option<String>) {
    let Sent::Broadcast(id) = sent else { panic!("{sent:?}") };
    sqlx::query_as("SELECT CAST(target_type AS CHAR), target_id FROM broadcast_notification WHERE id = ?")
        .bind(id)
        .fetch_one(&mut **tx)
        .await
        .unwrap()
}

#[tokio::test]
async fn circles_admins_and_media_links_reach_their_members() {
    let Some(p) = People::start(2).await else { return };
    let circle = first(
        &p.pool,
        "SELECT l.circle_id, MIN(l.user_id) FROM user_circle_link l JOIN learning_circle c ON c.id = l.circle_id
         WHERE l.accepted = 1 AND c.org_id IS NOT NULL GROUP BY l.circle_id
         HAVING COUNT(*) >= 2 AND SUM(l.lead) >= 1 ORDER BY l.circle_id LIMIT 1",
    )
    .await
    .expect("the seed has a circle with members and a lead");
    let (lc, actor) = (circle.0.as_str(), circle.1.as_str());
    let ctx = json!({"lc_name": "W4P", "member_name": "Someone", "meet_time": "soon"});
    let mut tx = p.pool.begin().await.unwrap();
    let mut out = Outbox::new(&p.core).broadcast_from(1);
    let from = "FROM user_circle_link l JOIN `user` u ON u.id = l.user_id WHERE l.circle_id = ? AND l.accepted = 1";
    let want = expected(&mut tx, from, &[lc], actor).await;
    let d = Dispatch::new(Kind::LcMemberLeft, Audience::CircleMembers(lc), ctx.clone()).about(lc).by(actor);
    assert_eq!(personal(out.dispatch(&mut tx, &d).await.unwrap()), want, "circles never broadcast");
    assert_ne!(want.len(), 0);
    let leads = format!("{from} AND l.lead = 1");
    let want = expected(&mut tx, &leads, &[lc], actor).await;
    let d =
        Dispatch::new(Kind::LcJoinRequest, Audience::CircleLeads(lc), json!({"lc_name": "W4P", "requester_name": "R"}))
            .about(lc)
            .by(actor);
    assert_eq!(personal(out.dispatch(&mut tx, &d).await.unwrap()), want);

    let admins = "FROM user_role_link l JOIN role r ON r.id = l.role_id JOIN `user` u ON u.id = l.user_id
                  WHERE r.title = 'Admins' AND l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL";
    for (i, verified, revoked) in [(0, false, false), (1, true, true)] {
        sqlx::query(
            "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, revoked_at)
             SELECT UUID(), ?, r.id, ?, ?, UTC_TIMESTAMP(), IF(?, UTC_TIMESTAMP(), NULL) FROM role r WHERE r.title = 'Admins'",
        )
        .bind(p.id(i))
        .bind(verified)
        .bind(p.id(i))
        .bind(revoked)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    let want = expected(&mut tx, admins, &[], actor).await;
    assert!(!want.iter().any(|u| u == p.id(0) || u == p.id(1)), "unverified and revoked links hold nothing");
    let d = Dispatch::new(Kind::AdminCompanyPending, Audience::Admins, json!({"company_name": "W4P"})).about("w4p-co");
    assert_eq!(personal(out.dispatch(&mut tx, &d.by(actor)).await.unwrap()), want);
    assert!(!want.is_empty(), "the seed has a verified Admin");

    if let Some((link, _)) = first(&p.pool, "SELECT id, ig_id FROM ig_media_content_link ORDER BY id LIMIT 1").await {
        let learners =
            "FROM ig_media_content_link m JOIN user_ig_link l ON l.ig_id = m.ig_id JOIN `user` u ON u.id = l.user_id
                        WHERE m.id = ? AND l.assignment_type = 'LEARNER' AND l.is_active = 1";
        let want = expected(&mut tx, learners, &[&link], actor).await;
        let d = Dispatch::new(
            Kind::OfficeHoursAnnounced,
            Audience::MediaIgLinks(vec![&link]),
            json!({"title": "T", "performer": "P"}),
        )
        .about("w4p-mc")
        .by(actor);
        assert_eq!(personal(out.dispatch(&mut tx, &d).await.unwrap()), want);
    }
    tx.rollback().await.unwrap();
    p.finish().await;
}

#[tokio::test]
async fn events_reach_the_people_their_organiser_stands_for() {
    let Some(p) = People::start(0).await else { return };
    let by = p.writer.id.as_str();
    let pair = first(
        &p.pool,
        // Small campuses and groups counted once each (a correlated count per
        // row took about 10 s and timed out beside other suites).
        "SELECT l.org_id, g.ig_id FROM user_organization_link l JOIN user_ig_link g ON g.user_id = l.user_id AND g.is_active = 1
           JOIN (SELECT org_id FROM user_organization_link WHERE verified = 1 GROUP BY org_id HAVING COUNT(*) < 400) o
             ON o.org_id = l.org_id
           JOIN (SELECT ig_id FROM user_ig_link WHERE is_active = 1 GROUP BY ig_id HAVING COUNT(*) < 400) i ON i.ig_id = g.ig_id
         WHERE l.verified = 1 ORDER BY l.org_id, g.ig_id LIMIT 1",
    )
    .await
    .expect("the seed has campus members in an IG");
    let (org, ig) = (pair.0.as_str(), pair.1.as_str());
    let campus =
        "FROM user_organization_link l JOIN `user` u ON u.id = l.user_id WHERE l.org_id = ? AND l.verified = 1";
    let in_ig = "FROM user_ig_link l JOIN `user` u ON u.id = l.user_id WHERE l.ig_id = ? AND l.is_active = 1";
    let both = format!(
        "{campus} AND EXISTS (SELECT 1 FROM user_ig_link g WHERE g.user_id = u.id AND g.ig_id = ? AND g.is_active = 1)"
    );
    let ctx = json!({"event_title": "W4P"});
    let mut tx = p.pool.begin().await.unwrap();
    for (organiser, from, args, shared) in [
        ("campus", campus, vec![org], Some(("campus", Some(org)))),
        ("company", campus, vec![org], None),
        ("global_ig", in_ig, vec![ig], Some(("interest_group", Some(ig)))),
        ("campus_ig", both.as_str(), vec![org, ig], Some(("campus_ig", Some("w4p-chapter")))),
    ] {
        let id = event(&p.pool, by, organiser, Some(org), Some(ig)).await;
        let want = expected(&mut tx, from, &args, by).await;
        let d = Dispatch::new(Kind::EventPublished, Audience::EventScope(&id), ctx.clone()).about(&id).by(by);
        let mut out = Outbox::new(&p.core);
        assert_eq!(personal(out.dispatch(&mut tx, &d).await.unwrap()), want, "{organiser}");
        assert!(!want.is_empty(), "{organiser}");
        let mut wide = Outbox::new(&p.core).broadcast_from(1);
        let sent = wide.dispatch(&mut tx, &d.clone().occurrence("wide")).await.unwrap();
        match shared {
            Some((kind, at)) => {
                let got = target(&mut tx, &sent).await;
                assert_eq!((got.0.as_str(), got.1.as_deref()), (kind, at), "{organiser}");
            }
            None => assert!(matches!(sent, Sent::Personal(_)), "{organiser}: no shared form"),
        }
    }
    for everyone in ["admin", "partner"] {
        let id = event(&p.pool, by, everyone, None, None).await;
        let d = Dispatch::new(Kind::EventPublished, Audience::EventScope(&id), ctx.clone()).about(&id).by(by);
        let sent = Outbox::new(&p.core).dispatch(&mut tx, &d).await.unwrap();
        assert_eq!(target(&mut tx, &sent).await, ("global".to_owned(), None), "{everyone}: W4-NTF-2");
    }
    let missing = Dispatch::new(Kind::EventPublished, Audience::EventScope("ntf-no-such-event"), ctx);
    assert_eq!(Outbox::new(&p.core).dispatch(&mut tx, &missing).await.unwrap(), Sent::Nothing);
    tx.rollback().await.unwrap();
    p.finish().await;
}

#[tokio::test]
async fn everyone_is_one_global_broadcast() {
    let Some(p) = People::start(0).await else { return };
    let mut tx = p.pool.begin().await.unwrap();
    let d = Dispatch::new(Kind::SaltMangoTreeAnnounced, Audience::Everyone, json!({"title": "T", "campus": "C"}))
        .about("w4p");
    let sent = Outbox::new(&p.core).dispatch(&mut tx, &d).await.unwrap();
    let active: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM `user` WHERE suspended_at IS NULL AND suspended_by IS NULL")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert!(usize::try_from(active).unwrap() >= BROADCAST_THRESHOLD, "the seed has {active} active users");
    assert_eq!(target(&mut tx, &sent).await, ("global".to_owned(), None));
    tx.rollback().await.unwrap();
    p.finish().await;
}

/// `(title, description, url, created_by, actor_id, notif_type, category,
/// context, entity_type, entity_id, dedupe_key, created_at, expires_at)`.
type Shared = (
    String,
    String,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    NaiveDateTime,
    NaiveDateTime,
);

#[tokio::test]
async fn interest_broadcasts_from_the_threshold() {
    let Some(p) = People::start(4).await else { return };
    let ev = event(&p.pool, &p.writer.id, "admin", None, None).await;
    for i in 0..4 {
        sqlx::query("INSERT INTO events_interest (id, event_id, user_id, expressed_at) VALUES (?, ?, ?, NOW())")
            .bind(format!("ntf-{}", super::hex_id()))
            .bind(&ev)
            .bind(p.id(i))
            .execute(&p.pool)
            .await
            .unwrap();
    }
    crate::common::suspended(&p.pool, p.id(3), true).await;
    let ctx = json!({"event_title": "W4P Cancelled"});
    let d = Dispatch::new(Kind::EventCancelled, Audience::EventInterested(&ev), ctx.clone()).about(&ev).redirect("/e");
    let mut tx = p.pool.begin().await.unwrap();
    let mut out = Outbox::new(&p.core).broadcast_from(3);
    let sent = out.dispatch(&mut tx, &d).await.unwrap();
    assert_eq!(out.dispatch(&mut tx, &d).await.unwrap(), sent, "the same key finds the same row");
    let mut fewer = Outbox::new(&p.core).broadcast_from(4);
    let three: Vec<String> = (0..3).map(|i| p.id(i).to_owned()).collect();
    let mut sorted = three.clone();
    sorted.sort();
    assert_eq!(fewer.dispatch(&mut tx, &d.clone().occurrence("2")).await.unwrap(), Sent::Personal(sorted.clone()));
    let by = d.clone().occurrence("3").by(p.id(0));
    let others: Vec<String> = sorted.iter().filter(|u| *u != p.id(0)).cloned().collect();
    assert_eq!(out.dispatch(&mut tx, &by).await.unwrap(), Sent::Personal(others), "the actor is not counted");
    let led = d.clone().occurrence("4").by(&p.writer.id);
    let Sent::Broadcast(by_writer) = out.dispatch(&mut tx, &led).await.unwrap() else { panic!("an actor's broadcast") };
    out.commit(tx).await.unwrap();
    fewer.commit(p.pool.begin().await.unwrap()).await.unwrap();
    let actor: (String, Option<String>) =
        sqlx::query_as("SELECT created_by, actor_id FROM broadcast_notification WHERE id = ?")
            .bind(&by_writer)
            .fetch_one(&p.pool)
            .await
            .unwrap();
    assert_eq!(actor, (p.writer.id.clone(), Some(p.writer.id.clone())), "the actor writes and is named");

    let Sent::Broadcast(id) = &sent else { panic!("{sent:?}") };
    let row: Shared = sqlx::query_as(
        "SELECT title, description, url, created_by, actor_id, notif_type, category, CAST(context AS CHAR), entity_type,
                entity_id, dedupe_key, created_at, expires_at FROM broadcast_notification WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&p.pool)
    .await
    .unwrap();
    let w = Some(p.writer.id.clone());
    assert_eq!(
        (row.0.as_str(), row.1.as_str()),
        ("Event Cancelled", "The event \"W4P Cancelled\" has been cancelled.")
    );
    assert_eq!(
        (row.2.as_deref(), Some(row.3.clone()), row.4.clone()),
        (Some("/e"), w, None),
        "a system write names no actor"
    );
    assert_eq!((row.5.as_deref(), row.6.as_str()), (Some("EVENT_CANCELLED"), "EVENTS"));
    assert_eq!(serde_json::from_str::<Value>(row.7.as_deref().unwrap()).unwrap(), ctx);
    assert_eq!((row.8.as_deref(), row.9.as_deref()), (Some("event"), Some(ev.as_str())));
    assert_eq!(row.10, Some(format!("EVENT_CANCELLED:{ev}:1")));
    assert_eq!(row.12 - row.11, Duration::days(3), "cancellations leave the feeds after 3 days");
    assert_eq!(rows(&p.pool, p.id(1)).await.len(), 2, "occurrences 2 and 3 were personal");

    for writer in ["", p.id(3)] {
        let core = p.core_with(&[("SYSTEM_ADMIN_ID", writer)]).await;
        let mut tx = p.pool.begin().await.unwrap();
        let d = d.clone().occurrence("dropped");
        let sent = Outbox::new(&core).broadcast_from(1).dispatch(&mut tx, &d).await.unwrap();
        assert_eq!(sent, Sent::Nothing, "no active writer: {writer:?}");
        tx.rollback().await.unwrap();
    }
    p.finish().await;
}

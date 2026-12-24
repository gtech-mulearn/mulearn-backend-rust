//! What the campus staff route tests share (`dashboard/campus/` chapters, activity, social links, showcase
//! and sessions): the rows they read and write, around a [`World`].
//!
//! The routes write rows whose creator keys do not cascade (chapters, social links, showcases, the campus
//! role catalog) and the mentor grants these tests add have none either, so [`leftovers`] deletes them
//! before a world's accounts go (in its sweep and in [`World::finish`]): every such row is a `w3zd-…`
//! college's, a `W3ZD…` group's, or a throwaway's. Groups are made with `W3ZD…` codes by a world person, so they go with that
//! person.

use chrono::NaiveDateTime;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{Link, World};
use crate::common::{Fixture, Res, TestApp, token};

/// `dashboard/campus/` + `path`.
pub fn at(path: &str) -> String {
    format!("dashboard/campus/{path}")
}

/// Deletes the rows these routes write whose creator keys do not cascade; [`World`]'s sweep and
/// [`World::finish`] run it before they drop accounts.
pub async fn leftovers(pool: &MySqlPool) {
    for sql in [
        "DELETE FROM campus_ig_chapter WHERE org_id LIKE 'w3zd-%'",
        "DELETE FROM campus_social_link WHERE org_id LIKE 'w3zd-%'",
        "DELETE FROM college_showcase WHERE org_id LIKE 'w3zd-%'",
        "DELETE FROM campus_execom_role WHERE title LIKE 'W3ZD%'",
        "DELETE g FROM mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id
           JOIN `user` u ON u.id = a.user_id WHERE u.muid LIKE 'rs-tmp-w3zd-%'",
        "DELETE a FROM mentor_application a JOIN `user` u ON u.id = a.user_id WHERE u.muid LIKE 'rs-tmp-w3zd-%'",
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }
}

/// A College `W3ZD {code}` in a zone and district of its own.
pub async fn campus(w: &World, local: &str, code: &str) -> String {
    let zone = w.zone(&format!("{local}-z"), &format!("W3ZD {code} Zone")).await;
    let district = w.district(&format!("{local}-d"), &format!("W3ZD {code} District"), &zone).await;
    w.college(local, code, &district).await
}

/// A member of `org` holding `title`, and their token.
pub async fn staff(w: &mut World, name: &str, org: &str, title: &str) -> (Fixture, String) {
    let f = w.member(name, org).await;
    w.role(&f, title, Link::Held, w.ago(5)).await;
    let tok = token(&f);
    (f, tok)
}

/// An interest group made by `by` (`code` starts with `W3ZD`).
pub async fn group(w: &World, by: &Fixture, local: &str, name: &str, code: &str, status: &str) -> String {
    let id = w.id(local);
    sqlx::query(
        "INSERT INTO interest_group (id, name, code, status, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(name)
    .bind(code)
    .bind(status)
    .bind(&by.id)
    .bind(&by.id)
    .execute(&w.pool)
    .await
    .unwrap();
    id
}

/// A link of `user` to group `ig` (`kind` a link assignment type).
pub async fn learn(w: &World, user: &Fixture, ig: &str, kind: &str, active: bool) {
    sqlx::query(
        "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active)
         VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), ?, ?)",
    )
    .bind(&user.id)
    .bind(ig)
    .bind(&user.id)
    .bind(kind)
    .bind(active)
    .execute(&w.pool)
    .await
    .unwrap();
}

/// A learning circle of `org` and `ig` made by `by` at `at`.
pub async fn circle(
    w: &World,
    by: &Fixture,
    local: &str,
    title: &str,
    org: &str,
    ig: &str,
    at: NaiveDateTime,
) -> String {
    let id = w.id(local);
    sqlx::query(
        "INSERT INTO learning_circle (id, title, description, ig_id, org_id, updated_at, created_by, created_at)
         VALUES (?, ?, '', ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(title)
    .bind(ig)
    .bind(org)
    .bind(at)
    .bind(&by.id)
    .bind(at)
    .execute(&w.pool)
    .await
    .unwrap();
    id
}

/// A link of `user` to `circle`.
pub async fn in_circle(w: &World, user: &Fixture, circle: &str, accepted: Option<bool>) {
    sqlx::query(
        "INSERT INTO user_circle_link (id, user_id, circle_id, accepted, created_at) VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(circle)
    .bind(accepted)
    .execute(&w.pool)
    .await
    .unwrap();
}

/// A meeting of `circle` at `at`.
pub async fn meeting(w: &World, by: &Fixture, circle: &str, at: NaiveDateTime) {
    sqlx::query(
        "INSERT INTO circle_meeting_log (id, circle_id, meet_code, title, description, mode, coord_x, coord_y, meet_place,
                                         meet_time, duration, created_by, created_at, updated_at)
         VALUES (UUID(), ?, 'W3ZD01', 'Meet', '', 'online', 0, 0, '', ?, 60, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(circle)
    .bind(at)
    .bind(&by.id)
    .execute(&w.pool)
    .await
    .unwrap();
}

/// An event of `org` made by `by`: `scope`, `status`, its start and `tags` (JSON text); interest count 4.
#[allow(clippy::too_many_arguments)]
pub async fn event(
    w: &World,
    by: &Fixture,
    local: &str,
    org: &str,
    scope: &str,
    status: &str,
    start: NaiveDateTime,
    tags: Option<&str>,
) -> String {
    let id = w.id(local);
    sqlx::query(
        "INSERT INTO events (id, name, title, status, scope, scope_org_id, organiser_type, start_datetime, end_datetime,
                             venue_type, venue_city, interest_count, cover_image, tags, updated_by, updated_at,
                             created_by, created_at)
         VALUES (?, ?, ?, ?, ?, ?, 'campus', ?, ?, 'online', NULL, 4, NULL, CAST(? AS JSON), ?, UTC_TIMESTAMP(), ?,
                 UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(local)
    .bind(format!("W3ZD Event {local}"))
    .bind(status)
    .bind(scope)
    .bind(org)
    .bind(start)
    .bind(start + chrono::Duration::hours(2))
    .bind(tags)
    .bind(&by.id)
    .bind(&by.id)
    .execute(&w.pool)
    .await
    .unwrap();
    id
}

/// A session of `org` (`entity_id`) made by `by`: its type, status and meeting link, asked for by `asker`.
#[allow(clippy::too_many_arguments)]
pub async fn session(
    w: &World,
    by: &Fixture,
    local: &str,
    org: &str,
    kind: &str,
    status: &str,
    asker: Option<&Fixture>,
    at: NaiveDateTime,
) -> String {
    let id = w.id(local);
    sqlx::query(
        "INSERT INTO mentorship_session (id, entity_id, session_type, title, description, mode, starts_at, ends_at,
                                         meeting_link, status, requested_by, created_by, created_at, updated_by,
                                         updated_at)
         VALUES (?, ?, ?, ?, NULL, 'ONLINE', ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(org)
    .bind(kind)
    .bind(format!("W3ZD Session {local}"))
    .bind(at)
    .bind(at + chrono::Duration::hours(1))
    .bind(format!("https://meet.test/{local}"))
    .bind(status)
    .bind(asker.map(|a| a.id.clone()))
    .bind(&by.id)
    .bind(at)
    .bind(&by.id)
    .bind(at)
    .execute(&w.pool)
    .await
    .unwrap();
    id
}

/// `user` takes part in `session` as a mentee.
pub async fn attend(w: &World, user: &Fixture, session: &str) {
    sqlx::query(
        "INSERT INTO mentorship_session_user_link (id, session_id, user_id, participant_role, created_at)
         VALUES (UUID(), ?, ?, 'MENTEE', UTC_TIMESTAMP())",
    )
    .bind(session)
    .bind(&user.id)
    .execute(&w.pool)
    .await
    .unwrap();
}

/// An approved application of `user` with an active campus mentor grant for `org` (or an inactive one).
pub async fn campus_mentor(w: &World, user: &Fixture, org: &str, active: bool) {
    let app = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO mentor_application (id, user_id, mentor_tier, status, created_by_id, updated_by_id, created_at,
                                         updated_at)
         VALUES (?, ?, 'CAMPUS', 'APPROVED', ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&app)
    .bind(&user.id)
    .bind(&user.id)
    .bind(&user.id)
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO mentor_scope_grant (id, scope_type, scope_id, is_active, granted_by, granted_at, application_id)
         VALUES (UUID(), 'CAMPUS_MENTOR', ?, ?, ?, UTC_TIMESTAMP(), ?)",
    )
    .bind(org)
    .bind(active)
    .bind(&user.id)
    .bind(&app)
    .execute(&w.pool)
    .await
    .unwrap();
}

/// Creates a chapter of `ig` through the route (lead `lead`'s muid) and returns its id.
pub async fn chapter(t: &TestApp, tok: &str, org: &str, ig: &str, lead: Option<&Fixture>) -> String {
    let mut body = json!({"ig": ig, "description": "Chapter"});
    if let Some(l) = lead {
        body["lead"] = json!(l.muid);
    }
    let res = t.json("POST", &at("ig-chapters/"), Some(tok), &body).await;
    assert_eq!(res.json["message"]["general"], json!(["IG Chapter created successfully"]), "{}", res.json);
    sqlx::query_scalar("SELECT id FROM campus_ig_chapter WHERE org_id = ? AND ig_id = ?")
        .bind(org)
        .bind(ig)
        .fetch_one(&t.pool)
        .await
        .unwrap()
}

/// The users holding a verified, active link to role `title`, by id.
pub async fn holders(pool: &MySqlPool, title: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT l.user_id FROM user_role_link l JOIN role r ON r.id = l.role_id
          WHERE r.title = ? AND l.verified = 1 AND l.is_active = 1 ORDER BY l.user_id",
    )
    .bind(title)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// One audit row: action, subject, old and new data.
pub type Audit = (String, Option<String>, Value, Value);

/// Audit rows in a fixed order (their times are whole seconds, so rows of one second have none).
pub fn in_order(mut rows: Vec<Audit>) -> Vec<Audit> {
    rows.sort_by_key(|(a, s, o, n)| (a.clone(), s.clone(), o.to_string(), n.to_string()));
    rows
}

/// An audit row as stored: its JSON as text.
type Stored = (String, Option<String>, Option<String>, Option<String>);

/// The audit rows of chapter `id`, [`in_order`].
pub async fn audits(pool: &MySqlPool, id: &str) -> Vec<Audit> {
    let rows: Vec<Stored> = sqlx::query_as(
        "SELECT action_type, subject_user_id, CAST(old_data AS CHAR), CAST(new_data AS CHAR) FROM system_action_log
          WHERE entity_name = 'campus_ig_chapter' AND entity_id = ?",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .unwrap();
    let parse = |t: Option<String>| t.map_or(Value::Null, |t| serde_json::from_str(&t).unwrap());
    in_order(rows.into_iter().map(|(a, s, o, n)| (a, s, parse(o), parse(n))).collect())
}

/// Asserts a 403 with the staff refusal.
#[track_caller]
pub fn refused(res: &Res) {
    assert_eq!(
        (res.status.as_u16(), &res.json),
        (
            403,
            &json!({"hasError": true, "statusCode": 403, "message": {"general": [
                "You do not have the required role to access this page."
            ]}, "response": {}})
        )
    );
}

/// Asserts `get_campus_context`'s 404.
#[track_caller]
pub fn not_linked(res: &Res) {
    assert_eq!(
        (res.status.as_u16(), &res.json),
        (
            404,
            &json!({"hasError": true, "statusCode": 404, "message": {
                "general": ["User is not linked to a campus"], "error_code": "CAMPUS_NOT_FOUND"
            }, "response": {}})
        )
    );
}

/// Asserts a 405 for `method`.
#[track_caller]
pub fn not_allowed(res: &Res, method: &str) {
    assert_eq!((res.status.as_u16(), res.general()), (405, Some(format!("Method \"{method}\" not allowed.").as_str())));
}

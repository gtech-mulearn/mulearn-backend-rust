//! Admin user management, writes: the edit diff.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{U, bare, lock, strip};
use crate::common::{TestApp, admin, token};
use crate::email_verification::{proof, proven_with_mail, restore, save, the_move_took_the_proof};

async fn role(pool: &MySqlPool, title: &str) -> String {
    sqlx::query_scalar("SELECT id FROM role WHERE title = ?").bind(title).fetch_one(pool).await.unwrap()
}

/// `(role title, verified, link id)` of every role link of `user`.
async fn roles_of(pool: &MySqlPool, user: &str) -> Vec<(String, bool, String)> {
    sqlx::query_as(
        "SELECT r.title, l.verified, l.id FROM user_role_link l JOIN role r ON r.id = l.role_id
          WHERE l.user_id = ? ORDER BY r.title",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The PATCH answer's keys, in Django's order.
const EDITED_KEYS: [&str; 15] = [
    "id",
    "full_name",
    "email",
    "mobile",
    "gender",
    "dob",
    "discord_id",
    "district",
    "country",
    "state",
    "department",
    "graduation_year",
    "organizations",
    "roles",
    "interest_groups",
];

/// Links `user` to each `(role title, verified)`, created a day ago.
async fn give_roles(pool: &MySqlPool, user: &str, roles: &[(&str, bool)]) {
    for (title, verified) in roles {
        sqlx::query(
            "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at)
             SELECT UUID(), ?, r.id, ?, ?, UTC_TIMESTAMP() - INTERVAL 1 DAY FROM role r WHERE r.title = ?",
        )
        .bind(user)
        .bind(verified)
        .bind(user)
        .bind(title)
        .execute(pool)
        .await
        .unwrap();
    }
}

fn general_errors(res: &crate::common::Res) -> &Value {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    &res.json["message"]["general"][0]
}

#[tokio::test]
async fn an_edit_writes_only_what_changed() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let (user, other) = (bare(&t.pool, 20).await, bare(&t.pool, 21).await);
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let path = format!("{U}/{}/", user.id);
    give_roles(&t.pool, &user.id, &[("Enabler", false), ("Lead Enabler", true)]).await;
    let pending = roles_of(&t.pool, &user.id).await[0].clone();
    let (college, community, dept) = places(&t.pool).await;
    let igs: Vec<String> = sqlx::query_scalar(
        "SELECT g.id FROM interest_group g WHERE NOT EXISTS (SELECT 1 FROM user_ig_link l WHERE l.ig_id = g.id AND l.user_id = ?)
          ORDER BY g.id LIMIT 2",
    )
    .bind(&user.id)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let (email, mobile): (String, Option<String>) = sqlx::query_as("SELECT email, mobile FROM `user` WHERE id = ?")
        .bind(&user.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let held = ig_ids(&t.pool, &user.id).await;
    // Room for two more groups under the user's cap: drop held ones if needed.
    let max = usize::from(platform::ig_limits::for_user(&t.pool, &user.id).await.unwrap());
    assert!(max >= 2 && igs.len() == 2, "two free groups under a cap of at least two");
    let mut wanted_igs: Vec<String> = held.iter().take(max - 2).cloned().collect();
    wanted_igs.extend(igs.iter().cloned());
    // Repeats count once, even past the cap.
    let mut sent_igs = wanted_igs.clone();
    sent_igs.extend(std::iter::repeat_n(igs[0].clone(), max));
    let new_email = format!("edited-{}@example.test", &user.id[..8]);
    let saved = save(&t.pool, &user.id).await;
    let waiting = proven_with_mail(&t.pool, &user.id).await;

    let body = json!({
        "id": "ignored", "admin": other.id,
        "email": new_email,
        "roles": [role(&t.pool, "Enabler").await, role(&t.pool, "Campus Lead").await, role(&t.pool, "Mentor").await],
        "organizations": [college, community, college, college.to_uppercase()],
        "department": dept, "graduation_year": 2027,
        "interest_groups": sent_igs,
    });
    let res = t.json("PATCH", &path, Some(&tok), &body).await;
    assert_eq!(res.general(), Some("User Edited Successfully"), "{}", res.json);
    let got = res.ok();
    let keys: Vec<&str> = got.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, EDITED_KEYS);
    assert_eq!(
        (&got["id"], &got["email"], &got["department"], &got["graduation_year"]),
        (&json!(user.id), &json!(new_email), &json!(dept), &json!("2027"))
    );

    let now = roles_of(&t.pool, &user.id).await;
    let titles: Vec<(&str, bool)> = now.iter().map(|r| (r.0.as_str(), r.1)).collect();
    assert_eq!(
        titles,
        [("Campus Lead", true), ("Enabler", false), ("Mentor", true)],
        "the pending request stays pending"
    );
    assert_eq!(now[1].2, pending.2, "a kept link keeps its row");
    let orgs: Vec<(String, Option<String>, Option<String>, bool)> = sqlx::query_as(
        "SELECT o.org_type, l.department_id, l.graduation_year, l.verified FROM user_organization_link l
           JOIN organization o ON o.id = l.org_id WHERE l.user_id = ? ORDER BY o.org_type",
    )
    .bind(&user.id)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(
        orgs,
        [("College".into(), Some(dept.clone()), Some("2027".into()), true), ("Community".into(), None, None, true)],
        "department and year on the College only"
    );
    wanted_igs.sort();
    assert_eq!(ig_ids(&t.pool, &user.id).await, wanted_igs, "every new group is linked once");
    let logged: (String, String, String) = sqlx::query_as(
        "SELECT actor_user_id, CAST(old_data AS CHAR), CAST(new_data AS CHAR) FROM system_action_log
          WHERE action_type = 'USER_UPDATE' AND entity_id = ?",
    )
    .bind(&user.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(logged.0, admin.id);
    assert_eq!(logged.1, format!(r#"{{"email": "{email}", "roles": ["Enabler", "Lead Enabler"]}}"#));
    assert_eq!(logged.2, format!(r#"{{"email": "{new_email}", "roles": ["Campus Lead", "Enabler", "Mentor"]}}"#));

    the_move_took_the_proof(&t.pool, &user.id, (&email, &new_email), &waiting).await;

    a_second_edit_keeps_the_college(&t, &tok, &path, &user.id, [&college, &community, &dept], &held).await;

    proven_with_mail(&t.pool, &user.id).await;
    t.json("PATCH", &path, Some(&tok), &json!({"email": new_email.to_uppercase()})).await.ok();
    let same = proof(&t.pool, &user.id).await;
    assert_eq!((same.1, same.2.as_deref()), (true, Some("account")), "the same inbox in other letters keeps its proof");

    sqlx::query("UPDATE `user` SET email = ?, mobile = ? WHERE id = ?")
        .bind(&email)
        .bind(&mobile)
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    restore(&t.pool, &user.id, &saved).await;
    sqlx::query("DELETE FROM system_action_log WHERE entity_id = ?").bind(&user.id).execute(&t.pool).await.unwrap();
    strip(&t.pool, &user).await;
}

/// The groups `user` is linked to, sorted.
async fn ig_ids(pool: &MySqlPool, user: &str) -> Vec<String> {
    let mut ids: Vec<String> = sqlx::query_scalar("SELECT ig_id FROM user_ig_link WHERE user_id = ?")
        .bind(user)
        .fetch_all(pool)
        .await
        .unwrap();
    ids.sort();
    ids
}

/// `(College id, Community id, department id)`: the first of each.
async fn places(pool: &MySqlPool) -> (String, String, String) {
    sqlx::query_as(
        "SELECT (SELECT id FROM organization WHERE org_type = 'College' ORDER BY id LIMIT 1),
                (SELECT id FROM organization WHERE org_type = 'Community' ORDER BY id LIMIT 1),
                (SELECT id FROM department ORDER BY id LIMIT 1)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// `(department, year, is_alumni)` of each organisation link of `user`, by type.
async fn org_links(pool: &MySqlPool, user: &str) -> Vec<(Option<String>, Option<String>, bool)> {
    sqlx::query_as(
        "SELECT l.department_id, l.graduation_year, l.is_alumni FROM user_organization_link l
           JOIN organization o ON o.id = l.org_id WHERE l.user_id = ? ORDER BY o.org_type",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The follow-up edits: the College and Community stay; the College takes
/// the year sent and keeps its department, then takes a null department
/// (W2-USR-29); the Community takes neither; the groups go back to `held`;
/// nothing new is audited.
async fn a_second_edit_keeps_the_college(
    t: &TestApp,
    tok: &str,
    path: &str,
    user: &str,
    [college, community, dept]: [&str; 3],
    held: &[String],
) {
    let orgs = [college, community];
    let body = json!({"graduation_year": "2020", "organizations": orgs, "interest_groups": held});
    t.json("PATCH", path, Some(tok), &body).await.ok();
    assert_eq!(
        org_links(&t.pool, user).await,
        [(Some(dept.to_owned()), Some("2020".into()), true), (None, None, false)],
        "a kept College takes the year sent and keeps its department; a kept Community takes neither"
    );
    t.json("PATCH", path, Some(tok), &json!({"department": null, "organizations": orgs})).await.ok();
    assert_eq!(
        org_links(&t.pool, user).await,
        [(None, Some("2020".into()), true), (None, None, false)],
        "a null department is a department sent"
    );
    let now_igs: Vec<String> = sqlx::query_scalar("SELECT ig_id FROM user_ig_link WHERE user_id = ? ORDER BY ig_id")
        .bind(user)
        .fetch_all(&t.pool)
        .await
        .unwrap();
    let mut want = held.to_vec();
    want.sort();
    assert_eq!(now_igs, want);
    let audits: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM system_action_log WHERE action_type = 'USER_UPDATE' AND entity_id = ?",
    )
    .bind(user)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(audits, 1, "links and years are not identity changes");
}

#[tokio::test]
async fn an_edit_is_checked_before_anything_is_written() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let (user, other) = (bare(&t.pool, 22).await, bare(&t.pool, 23).await);
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let path = format!("{U}/{}/", user.id);
    let other_email: String =
        sqlx::query_scalar("SELECT email FROM `user` WHERE id = ?").bind(&other.id).fetch_one(&t.pool).await.unwrap();
    let igs: Vec<String> =
        sqlx::query_scalar("SELECT id FROM interest_group ORDER BY id LIMIT 7").fetch_all(&t.pool).await.unwrap();
    let max = platform::ig_limits::for_user(&t.pool, &user.id).await.unwrap();
    let too_many = &igs[..=usize::from(max)];
    let orgs: Vec<String> = (0..=users::admin::form::MAX_LINKS).map(|i| format!("no-such-org-{i}")).collect();
    let body = json!({
        "organizations": orgs,
        "email": other_email.to_uppercase(),
        "roles": ["no-such-role"],
        "interest_groups": too_many,
        "graduation_year": "12345678901",
        "department": "no-such-department",
        "gender": "male",
    });
    let res = t.json("PATCH", &path, Some(&tok), &body).await;
    assert_eq!(
        general_errors(&res),
        &json!({
            "email": ["user with this email already exists."],
            "gender": ["\"male\" is not a valid choice."],
            "organizations": [users::admin::form::too_long(100)],
            "roles": ["Invalid pk \"no-such-role\" - object does not exist."],
            "interest_groups": [format!("Cannot select more than {max} interest groups")],
            "department": ["Invalid pk \"no-such-department\" - object does not exist."],
            "graduation_year": ["Ensure this field has no more than 10 characters."],
        })
    );
    let res =
        t.json("PATCH", &path, Some(&tok), &json!({"organizations": orgs[..users::admin::form::MAX_LINKS]})).await;
    let first = "Invalid pk \"no-such-org-0\" - object does not exist.";
    assert_eq!(general_errors(&res), &json!({"organizations": [first]}), "the cap itself is allowed");
    let res = t.json("PATCH", &path, Some(&tok), &json!({"roles": [role(&t.pool, "Intern").await]})).await;
    assert_eq!(general_errors(&res), &json!({"roles": [users::admin::form::NO_INTERN]}));
    let res = t.json("PATCH", &path, Some(&tok), &json!({"roles": "Student"})).await;
    assert_eq!(general_errors(&res), &json!({"roles": ["Expected a list of items but got type \"str\"."]}));
    assert!(roles_of(&t.pool, &user.id).await.is_empty(), "nothing written");
    t.json("PATCH", &format!("{U}/no-such-user/"), Some(&tok), &json!({}))
        .await
        .assert_bad(users::admin::NOT_AVAILABLE);

    let own = format!("{U}/{}/", admin.id);
    let res = t.json("PATCH", &own, Some(&tok), &json!({"roles": []})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(users::verification::write::OWN)));
    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_role_link WHERE user_id = ?")
        .bind(&admin.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert!(kept > 0, "the Admin keeps their roles");
    let unchanged: Vec<String> = sqlx::query_scalar("SELECT DISTINCT role_id FROM user_role_link WHERE user_id = ?")
        .bind(&admin.id)
        .fetch_all(&t.pool)
        .await
        .unwrap();
    t.json("PATCH", &own, Some(&tok), &json!({"roles": unchanged})).await.ok();
    let email: String =
        sqlx::query_scalar("SELECT email FROM `user` WHERE id = ?").bind(&admin.id).fetch_one(&t.pool).await.unwrap();
    let res = t.json("PATCH", &own, Some(&tok), &json!({"email": format!("moved-{}@example.com", admin.id)})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(users::admin::edit::OWN_EMAIL)));
    t.json("PATCH", &own, Some(&tok), &json!({"email": email})).await.ok();
    let kept: String =
        sqlx::query_scalar("SELECT email FROM `user` WHERE id = ?").bind(&admin.id).fetch_one(&t.pool).await.unwrap();
    assert_eq!(kept, email, "an Admin's own address stays");
    let res = t.json("PATCH", &path, Some(&token(&other)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

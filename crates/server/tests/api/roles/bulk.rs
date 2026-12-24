//! `PATCH bulk-assign/{role_id}/`: bulk removal.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{R, audits, drop_marked, link, mark, role, role_id};
use crate::common::{
    Fixture, Pending, TestApp, adding_accounts, admin, drop_account, someone, suspended, throwaway, token,
};

const OWN: &str = "You can't change your own roles. Ask another admin.";

/// The users holding role `role` through any link, sorted.
async fn holders(pool: &MySqlPool, role: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT user_id FROM user_role_link WHERE role_id = ? ORDER BY user_id")
        .bind(role)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// The link ids of `user` to `role`.
async fn links(pool: &MySqlPool, user: &Fixture, role: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT id FROM user_role_link WHERE user_id = ? AND role_id = ? ORDER BY id")
        .bind(&user.id)
        .bind(role)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_bulk_removal_takes_every_link_of_the_listed_active_users() {
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let _accounts = adding_accounts().await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let title = format!("{m} bulk");
    let rid = role(&t.pool, &title, &admin).await;
    let users: Vec<Fixture> = {
        let mut made = Vec::new();
        for tag in ["rb1", "rb2", "rb3", "rb4", "rb5"] {
            made.push(throwaway(&t.pool, tag).await);
        }
        made
    };
    let (two, pending, gone, none, kept) = (&users[0], &users[1], &users[2], &users[3], &users[4]);
    let first = link(&t.pool, two, &rid, true).await;
    let second = link(&t.pool, two, &rid, true).await;
    let asked = link(&t.pool, pending, &rid, false).await;
    link(&t.pool, gone, &rid, true).await;
    suspended(&t.pool, &gone.id, true).await;
    link(&t.pool, kept, &rid, true).await;
    assert!(core.permissions.roles(&two.id).await.unwrap().contains(&title));

    let body = json!({"users": [two.id, pending.id, gone.id, none.id, two.id, null]});
    let res = t.json("PATCH", &format!("{R}/bulk-assign/{rid}/"), Some(&tok), &body).await;
    res.ok();
    assert_eq!(res.general(), Some(format!("Successfully removed the '{title}' role from 2 users").as_str()));
    let mut left = vec![gone.id.clone(), kept.id.clone()];
    left.sort();
    assert_eq!(holders(&t.pool, &rid).await, left, "suspended and unlisted users keep the role");
    for (l, verified, subject) in [(&first, true, two), (&second, true, two), (&asked, false, pending)] {
        let rows = audits(&t.pool, l).await;
        assert_eq!(rows.len(), 1, "{l}");
        assert_eq!(
            (rows[0].0.as_str(), rows[0].1.as_str(), rows[0].3.as_deref()),
            ("ROLE_LINK_DELETE", admin.id.as_str(), None)
        );
        let old: Value = serde_json::from_str(rows[0].2.as_deref().unwrap()).unwrap();
        assert_eq!(old, json!({"role": title, "verified": verified}));
        let who: String = sqlx::query_scalar("SELECT subject_user_id FROM system_action_log WHERE entity_id = ?")
            .bind(l)
            .fetch_one(&t.pool)
            .await
            .unwrap();
        assert_eq!(who, subject.id);
    }
    let mut removed = [two.id.as_str(), pending.id.as_str()];
    removed.sort_unstable();
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>delete<|=|>{title}<|=|>{}", removed.join(","))).await;
    assert!(!core.permissions.roles(&two.id).await.unwrap().contains(&title), "cached roles cleared");

    // Repeated form fields, and a single JSON value.
    let form_role = role(&t.pool, &format!("{m} form"), &admin).await;
    link(&t.pool, two, &form_role, true).await;
    link(&t.pool, pending, &form_role, true).await;
    let res = t
        .form(
            "PATCH",
            &format!("{R}/bulk-assign/{form_role}/"),
            Some(&tok),
            &format!("users={}&users={}", two.id, pending.id),
        )
        .await;
    res.ok();
    assert!(res.general().unwrap().ends_with("role from 2 users"), "{}", res.json);
    assert_eq!(holders(&t.pool, &form_role).await, Vec::<String>::new());
    let one = role(&t.pool, &format!("{m} one"), &admin).await;
    link(&t.pool, two, &one, true).await;
    let res = t.json("PATCH", &format!("{R}/bulk-assign/{one}/"), Some(&tok), &json!({"users": two.id})).await;
    assert!(res.ok().is_object() && res.general().unwrap().ends_with("role from 1 users"), "{}", res.json);
    let res = t.json("PATCH", &format!("{R}/bulk-assign/{one}/"), Some(&tok), &json!({})).await;
    assert_eq!(res.general(), Some(format!("Successfully removed the '{m} one' role from 0 users").as_str()));

    drop_marked(&t.pool, &m).await;
    for u in &users {
        drop_account(&t.pool, u).await;
    }
}

#[tokio::test]
async fn a_bulk_removal_refuses_protected_roles_the_caller_unknown_roles_and_long_lists() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let other = throwaway(&t.pool, "rbx").await;
    for title in ["Admins", "Mentor", "Company"] {
        let id = role_id(&t.pool, title).await;
        let res = t.json("PATCH", &format!("{R}/bulk-assign/{id}/"), Some(&tok), &json!({"users": [other.id]})).await;
        res.assert_bad(&format!(
            "The '{title}' role cannot be removed in bulk. Remove this role per user through user-role/."
        ));
    }
    let res = t.json("PATCH", &format!("{R}/bulk-assign/no-such-role/"), Some(&tok), &json!({"users": []})).await;
    res.assert_bad("Role not found.");

    let m = mark();
    let r = role(&t.pool, &format!("{m} self"), &admin).await;
    link(&t.pool, &admin, &r, true).await;
    link(&t.pool, &other, &r, true).await;
    let body = json!({"users": [other.id, admin.id.to_uppercase()]});
    let res = t.json("PATCH", &format!("{R}/bulk-assign/{r}/"), Some(&tok), &body).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(OWN)));
    assert_eq!(links(&t.pool, &other, &r).await.len(), 1, "nothing removed");
    assert_eq!(links(&t.pool, &admin, &r).await.len(), 1);

    let ids: Vec<String> = (0..1000).map(|i| format!("no-user-{i}")).collect();
    let mut with_repeats = ids.clone();
    with_repeats.extend(ids.iter().take(5).cloned());
    let res = t.json("PATCH", &format!("{R}/bulk-assign/{r}/"), Some(&tok), &json!({"users": with_repeats})).await;
    assert!(res.ok().is_object(), "1000 distinct ids are allowed");
    let mut long = ids;
    long.push("one-more".into());
    let res = t.json("PATCH", &format!("{R}/bulk-assign/{r}/"), Some(&tok), &json!({"users": long})).await;
    res.assert_bad("At most 1000 users per request.");
    let res =
        t.json("PATCH", &format!("{R}/bulk-assign/{r}/"), Some(&token(&someone(&t.pool).await)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    drop_marked(&t.pool, &m).await;
    drop_account(&t.pool, &other).await;
}

/// A current membership of `user` in the first team; its id.
async fn member(pool: &MySqlPool, user: &Fixture) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_intern_team_link (id, user_id, team_id, intern_status, is_current, join_date, end_date,
                                            created_by, created_at, updated_by, updated_at)
         SELECT ?, ?, id, 'ACTIVE', 1, CURDATE() - INTERVAL 10 DAY, CURDATE() + INTERVAL 30 DAY, ?, UTC_TIMESTAMP(), ?,
                UTC_TIMESTAMP() FROM intern_teams ORDER BY id LIMIT 1",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn removing_intern_roles_in_bulk_moves_the_memberships() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let tok = token(&admin(&t.pool).await);
    let (intern, lead) = (throwaway(&t.pool, "rbi").await, throwaway(&t.pool, "rbl").await);
    let (intern_role, lead_role) = (role_id(&t.pool, "Intern").await, role_id(&t.pool, "Intern Lead").await);
    link(&t.pool, &intern, &intern_role, true).await;
    link(&t.pool, &lead, &intern_role, true).await;
    link(&t.pool, &lead, &lead_role, true).await;
    let (ended, kept) = (member(&t.pool, &intern).await, member(&t.pool, &lead).await);
    let state = |id: String| {
        let pool = t.pool.clone();
        async move {
            sqlx::query_as::<_, (String, bool)>(
                "SELECT intern_status, is_current FROM user_intern_team_link WHERE id = ?",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let history = |id: String| {
        let pool = t.pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT action FROM intern_history WHERE entity_id = ? ORDER BY created_at")
                .bind(id)
                .fetch_all(&pool)
                .await
                .unwrap()
        }
    };

    let path = |role: &str| format!("{R}/bulk-assign/{role}/");
    t.json("PATCH", &path(&intern_role), Some(&tok), &json!({"users": [intern.id]})).await.ok();
    assert_eq!(state(ended.clone()).await, ("INACTIVE".to_owned(), false));
    assert_eq!(history(ended.clone()).await, ["DEACTIVATED"]);
    t.json("PATCH", &path(&lead_role), Some(&tok), &json!({"users": [lead.id]})).await.ok();
    assert_eq!(state(kept.clone()).await, ("ACTIVE".to_owned(), true));
    assert_eq!(history(kept.clone()).await, ["LEAD_REMOVED"]);

    for (user, membership) in [(&intern, &ended), (&lead, &kept)] {
        sqlx::query("DELETE FROM intern_history WHERE entity_id = ?").bind(membership).execute(&t.pool).await.unwrap();
        sqlx::query("DELETE FROM user_intern_team_link WHERE id = ?").bind(membership).execute(&t.pool).await.unwrap();
        drop_account(&t.pool, user).await;
    }
}

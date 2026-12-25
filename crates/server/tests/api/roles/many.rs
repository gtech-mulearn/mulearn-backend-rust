//! `POST` and `PUT bulk-assign/{role_id}/`: a bulk grant, and the users a
//! grant may name.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{R, audits, drop_marked, link, mark, role, role_id};
use crate::common::{
    Fixture, Pending, TestApp, adding_accounts, admin, drop_account, someone, suspended, throwaway, token,
};
use crate::interns::{Cast, today};

const OWN: &str = "You can't change your own roles. Ask another admin.";

/// The users holding `role`, sorted.
async fn holders(pool: &sqlx::MySqlPool, role: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT user_id FROM user_role_link WHERE role_id = ? ORDER BY user_id")
        .bind(role)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_bulk_grant_is_all_or_nothing_and_names_the_ids_it_refuses() {
    let Some(pending) = Pending::new(&[]).await else { return };
    let core = pending.core().await;
    let t = pending.start().await;
    let _accounts = adding_accounts().await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let marked = mark();
    let title = format!("{marked} many");
    let rid = role(&t.pool, &title, &admin).await;
    let mut users: Vec<Fixture> = Vec::new();
    for tag in ["rm1", "rm2", "rm3", "rm4"] {
        users.push(throwaway(&t.pool, tag).await);
    }
    let (a, b, holder, gone) = (&users[0], &users[1], &users[2], &users[3]);
    link(&t.pool, holder, &rid, false).await;
    suspended(&t.pool, &gone.id, true).await;
    let path = format!("{R}/bulk-assign/{rid}/");
    let missing = uuid::Uuid::new_v4().to_string();
    let body = json!({"users": [a.id, holder.id, gone.id, missing]});
    let res = t.json("POST", &path, Some(&tok), &body).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    let text = format!(
        "One or more user IDs are invalid. Not found: {}. Already hold the role: {}.",
        [gone.id.as_str(), missing.as_str()].join(", "),
        holder.id
    );
    assert_eq!(res.response(), &json!({"non_field_errors": [text]}), "W3-ROL-8");
    assert_eq!(holders(&t.pool, &rid).await, std::slice::from_ref(&holder.id), "nothing written");
    // A holder alone fails the batch too.
    let res = t.json("POST", &path, Some(&tok), &json!({"users": [a.id, holder.id]})).await;
    let text = format!("One or more user IDs are invalid. Already hold the role: {}.", holder.id);
    assert_eq!(res.response(), &json!({"non_field_errors": [text]}));
    assert_eq!(holders(&t.pool, &rid).await, std::slice::from_ref(&holder.id), "nothing written");

    let res = t.json("POST", &path, Some(&tok), &json!({"users": ["nope", a.id], "x": 1})).await;
    assert_eq!(res.response(), &json!({"x": ["Unknown field."]}));
    let res = t.json("POST", &path, Some(&tok), &json!({"users": ["nope", a.id]})).await;
    assert_eq!(res.response(), &json!({"users": {"0": ["Must be a valid UUID."]}}));
    let res = t.json("POST", &path, Some(&tok), &json!({})).await;
    assert_eq!(res.response(), &json!({"users": ["This field is required."]}));
    let res = t.json("POST", &path, Some(&tok), &json!({"users": [a.id, admin.id]})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(OWN)));

    let upper = b.id.to_uppercase().replace('-', "");
    let res = t.json("POST", &path, Some(&tok), &json!({"users": [a.id, upper, a.id]})).await;
    res.ok();
    assert_eq!(res.general(), Some(format!("Successfully gave 2 users '{title}' role").as_str()));
    let mut want = vec![a.id.clone(), b.id.clone(), holder.id.clone()];
    want.sort();
    assert_eq!(holders(&t.pool, &rid).await, want);
    let new: Vec<(String,)> = sqlx::query_as("SELECT id FROM user_role_link WHERE role_id = ? AND user_id = ?")
        .bind(&rid)
        .bind(&a.id)
        .fetch_all(&t.pool)
        .await
        .unwrap();
    assert_eq!(audits(&t.pool, &new[0].0).await[0].0, "ROLE_LINK_VERIFY");
    let mut given = [a.id.as_str(), b.id.as_str()];
    given.sort_unstable();
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>update<|=|>{title}<|=|>{}", given.join(","))).await;
    assert!(core.permissions.roles(&b.id).await.unwrap().contains(&title));
    let res = t.json("POST", &path, Some(&tok), &json!({"users": []})).await;
    assert_eq!(res.general(), Some(format!("Successfully gave 0 users '{title}' role").as_str()));

    let long: Vec<String> = (0..1001).map(|_| uuid::Uuid::new_v4().to_string()).collect();
    t.json("POST", &path, Some(&tok), &json!({"users": long})).await.assert_bad("At most 1000 users per request.");
    t.json("POST", &format!("{R}/bulk-assign/no-role/"), Some(&tok), &json!({})).await.assert_bad("Role not found.");
    let res = t.json("POST", &path, Some(&token(&someone(&t.pool).await)), &json!({"users": []})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    drop_marked(&t.pool, &marked).await;
    for u in &users {
        drop_account(&t.pool, u).await;
    }
}

#[tokio::test]
async fn admins_mentor_and_company_are_never_granted_in_bulk() {
    let Some(t) = TestApp::start().await else { return };
    let tok = token(&admin(&t.pool).await);
    for title in ["Mentor", "Company"] {
        let id = role_id(&t.pool, title).await;
        let res = t.json("POST", &format!("{R}/bulk-assign/{id}/"), Some(&tok), &json!({"users": []})).await;
        res.assert_bad(&format!(
            "The '{title}' role cannot be bulk-assigned because it requires additional provisioning. \
             Use POST /dashboard/roles/user-role/ instead."
        ));
    }
    let id = role_id(&t.pool, "Admins").await;
    let res = t.json("POST", &format!("{R}/bulk-assign/{id}/"), Some(&tok), &json!({"users": []})).await;
    res.assert_bad(
        "The 'Admins' role cannot be bulk-assigned. Grant it one user at a time with POST /dashboard/roles/user-role/.",
    );
}

#[tokio::test]
async fn intern_roles_in_bulk_join_the_team_one_user_at_a_time() {
    let Some((t, core)) = crate::interns::start().await else { return };
    let mut cast = Cast::new(&t.pool, "rmi", 3).await;
    let tok = token(&cast.admin);
    let team = cast.team(&t.pool, true).await;
    let closed = cast.team(&t.pool, false).await;
    let intern = role_id(&t.pool, "Intern").await;
    let path = format!("{R}/bulk-assign/{intern}/");
    t.json("POST", &path, Some(&tok), &json!({"users": [cast.id(0)]}))
        .await
        .assert_bad("team_id is required when assigning the 'Intern' role.");
    t.json("POST", &path, Some(&tok), &json!({"users": [cast.id(0)], "team_id": "nope"}))
        .await
        .assert_bad("No team with this id.");
    let res = t.json("POST", &path, Some(&tok), &json!({"users": [cast.id(0)], "team_id": closed})).await;
    assert!(res.general().unwrap().ends_with("is inactive. Activate it first."), "{}", res.json);
    t.json("POST", &path, Some(&tok), &json!({"users": [], "team_id": team}))
        .await
        .assert_bad("users must be a non-empty list of user ids.");
    let many: Vec<String> = (0..201).map(|i| format!("u{i}")).collect();
    t.json("POST", &path, Some(&tok), &json!({"users": many, "team_id": team}))
        .await
        .assert_bad("At most 200 users per request.");
    let res = t.json("POST", &path, Some(&tok), &json!({"users": [cast.id(0), cast.admin.id], "team_id": team})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(OWN)));

    let (join, end) = (today() - chrono::Duration::days(2), today() + chrono::Duration::days(40));
    let body = json!({
        "users": [cast.id(0), "no-such-user", cast.id(1)],
        "team_id": team,
        "join_date": join.to_string(),
        "end_date": format!("{end}T00:00:00"),
    });
    cast.join(&t.pool, &core, 1, &team, false).await;
    let res = t.json("POST", &path, Some(&tok), &body).await;
    assert_eq!(res.general(), Some(format!("Gave 1 of 3 users the 'Intern' role in {}", cast.team_name(0)).as_str()));
    let muid1: String =
        sqlx::query_scalar("SELECT muid FROM `user` WHERE id = ?").bind(cast.id(1)).fetch_one(&t.pool).await.unwrap();
    assert_eq!(
        res.ok(),
        &json!({
            "success_count": 1,
            "promoted_count": 0,
            "failed_count": 2,
            "failed": [
                {"user_id": "no-such-user", "muid": null, "reason": "No user with this id."},
                {"user_id": cast.id(1), "muid": muid1, "reason": format!("This user is already an active intern in {}.", cast.team_name(0))},
            ]
        })
    );
    let tenure: (chrono::NaiveDate, chrono::NaiveDate) =
        sqlx::query_as("SELECT join_date, end_date FROM user_intern_team_link WHERE user_id = ? AND is_current = 1")
            .bind(cast.id(0))
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(tenure, (join, end), "Django's parse_date reads the dates");
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>update<|=|>Intern<|=|>{}", cast.id(0))).await;
    let lead = role_id(&t.pool, "Intern Lead").await;
    let res = t
        .json("POST", &format!("{R}/bulk-assign/{lead}/"), Some(&tok), &json!({"users": [cast.id(0)], "team_id": team}))
        .await;
    assert_eq!(res.ok()["promoted_count"], 1);
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn put_lists_the_active_users_without_the_role() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let rid = role(&t.pool, &format!("{m} put"), &admin).await;
    let (holder, free, gone) =
        (throwaway(&t.pool, "rp1").await, throwaway(&t.pool, "rp2").await, throwaway(&t.pool, "rp3").await);
    link(&t.pool, &holder, &rid, false).await;
    suspended(&t.pool, &gone.id, true).await;
    let ids = |v: &Value| -> Vec<String> {
        v["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect()
    };
    for u in [&holder, &free, &gone] {
        let res = t.json("PUT", &format!("{R}/bulk-assign/{rid}/?search={}", u.muid), Some(&tok), &json!({})).await;
        let found = ids(res.ok());
        assert_eq!(found.contains(&u.id), u.id == free.id, "{}", res.json);
        if u.id == free.id {
            let row = &res.ok()["data"][0];
            let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
            assert_eq!(keys, ["id", "muid", "full_name", "profile_pic"]);
        }
    }
    let res =
        t.json("PUT", &format!("{R}/bulk-assign/{rid}/"), Some(&token(&someone(&t.pool).await)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    drop_marked(&t.pool, &m).await;
    for u in [&holder, &free, &gone] {
        drop_account(&t.pool, u).await;
    }
}

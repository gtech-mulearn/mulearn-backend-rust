//! Organisation requests: the undecided list and the decision.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{ORG, audits, behind_a_commit, department, drop_marked, kind_of, mark, member, org};
use crate::common::{
    Fixture, TestApp, adding_accounts, admin, drop_account, json_request, someone, suspended, throwaway, token,
};

/// A request by `user` made `minutes` ago; its id.
async fn ask(
    pool: &MySqlPool,
    user: &Fixture,
    title: &str,
    kind: &str,
    department: Option<&str>,
    year: Option<i32>,
    minutes: i64,
) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO unverified_organization (id, title, org_type, graduation_year, department_id, created_by,
                                              created_at)
         VALUES (?, ?, ?, ?, ?, ?, UTC_TIMESTAMP() - INTERVAL ? MINUTE)",
    )
    .bind(&id)
    .bind(title)
    .bind(kind)
    .bind(year)
    .bind(department)
    .bind(&user.id)
    .bind(minutes)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// `(verified, org_id, verified_by)` of request `id`.
async fn decided(pool: &MySqlPool, id: &str) -> (Option<bool>, Option<String>, Option<String>) {
    sqlx::query_as("SELECT verified, org_id, verified_by FROM unverified_organization WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// `user`'s memberships: `(id, org_id, department_id, graduation_year, verified, is_alumni, created_by)`.
type Link = (String, String, Option<String>, Option<String>, bool, Option<bool>, String);
async fn links(pool: &MySqlPool, user: &Fixture) -> Vec<Link> {
    sqlx::query_as(
        "SELECT id, org_id, department_id, graduation_year, verified, is_alumni, created_by
           FROM user_organization_link WHERE user_id = ? ORDER BY created_at, id",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Whether `user` holds the Student role, verified.
async fn student(pool: &MySqlPool, user: &Fixture) -> bool {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id
                         WHERE l.user_id = ? AND r.title = 'Student' AND l.verified = 1)",
    )
    .bind(&user.id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The `id`s of a list page.
fn ids(page: &Value) -> Vec<&str> {
    page["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn the_list_shows_undecided_requests_of_active_accounts_newest_first() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let kind = kind_of(&m);
    let (asker, gone) = (throwaway(&t.pool, "w3req").await, throwaway(&t.pool, "w3req").await);
    let dept = department(&t.pool, &format!("{m} dept"), &by).await;
    let r1 = ask(&t.pool, &asker, &format!("{m} r1"), &kind, Some(&dept), Some(2027), 2).await;
    let r2 = ask(&t.pool, &asker, &format!("{m} r2"), &kind, None, None, 1).await;
    let r3 = ask(&t.pool, &asker, &format!("{m} r3"), &kind, None, None, 1).await;
    let at: chrono::NaiveDateTime = sqlx::query_scalar("SELECT created_at FROM unverified_organization WHERE id = ?")
        .bind(&r2)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE unverified_organization SET created_at = ? WHERE id = ?")
        .bind(at)
        .bind(&r3)
        .execute(&t.pool)
        .await
        .unwrap();
    let r4 = ask(&t.pool, &asker, &format!("{m} r4"), &kind, None, None, 0).await;
    sqlx::query("UPDATE unverified_organization SET verified = 0 WHERE id = ?")
        .bind(&r4)
        .execute(&t.pool)
        .await
        .unwrap();
    ask(&t.pool, &gone, &format!("{m} r5"), &kind, None, None, 0).await;
    suspended(&t.pool, &gone.id, true).await;
    let mut tied = [r2.as_str(), r3.as_str()];
    tied.sort_unstable();
    let list = |q: &str| format!("{ORG}/verify/list/?{q}");

    let res = t.get(&list(&format!("org_type={}", kind.to_uppercase())), Some(&tok)).await;
    let page = res.ok();
    assert_eq!(ids(page), [tied[0], tied[1], r1.as_str()], "newest first, then id; decided and suspended hidden");
    assert_eq!(page["pagination"]["count"], 3);
    let (email, at): (String, chrono::NaiveDateTime) = sqlx::query_as(
        "SELECT u.email, r.created_at FROM unverified_organization r JOIN `user` u ON u.id = r.created_by
          WHERE r.id = ?",
    )
    .bind(&r1)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(
        page["data"][2],
        json!({"id": r1, "title": format!("{m} r1"), "org_type": kind, "graduation_year": 2027,
               "department": format!("{m} dept"), "created_by": "Throwaway", "created_by_muid": asker.muid,
               "created_by_email": email, "created_at": at.format("%Y-%m-%dT%H:%M:%SZ").to_string()})
    );
    assert_eq!(page["data"][0]["department"], Value::Null);
    for (q, want) in [
        (format!("search={m}%20dept"), vec![r1.as_str()]),
        (format!("search={m}%20r2"), vec![r2.as_str()]),
        (format!("org_type={kind}&sortBy=title"), vec![r1.as_str(), r2.as_str(), r3.as_str()]),
        (format!("org_type={kind}&sortBy=created_at"), vec![r1.as_str(), tied[0], tied[1]]),
        (format!("org_type={kind}&search=Throwaway&sortBy=-title"), vec![r3.as_str(), r2.as_str(), r1.as_str()]),
    ] {
        let res = t.get(&list(&q), Some(&tok)).await;
        assert_eq!(ids(res.ok()), want, "{q}");
    }
    let res = t.get(&list(""), Some(&token(&someone(&t.pool).await))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    suspended(&t.pool, &gone.id, false).await;
    drop_marked(&t.pool, &m, &[]).await;
    drop_account(&t.pool, &asker).await;
    drop_account(&t.pool, &gone).await;
}

#[tokio::test]
async fn a_college_approval_replaces_the_newest_college_and_grants_student() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let user = throwaway(&t.pool, "w3ver").await;
    let (older, _) = org(&t.pool, &format!("{m} older"), "College", None, &by).await;
    let (newest, _) = org(&t.pool, &format!("{m} newest"), "College", None, &by).await;
    // A type stored before Rust checked it (W3-ORG-9) is a College too.
    let (chosen, _) = org(&t.pool, &format!("{m} chosen"), "college", None, &by).await;
    let dept = department(&t.pool, &format!("{m} dept"), &by).await;
    member(&t.pool, &user, &older, None, 10).await;
    let kept = member(&t.pool, &user, &newest, None, 5).await;
    let id = ask(&t.pool, &user, &format!("{m} request"), "college", Some(&dept), Some(2030), 0).await;
    let path = format!("{ORG}/verify/{id}/");
    let body = json!({"verified": true, "org_id": chosen});

    let res = t.waits_for_user(&user.id, "POST", &path, Some(&tok), &body).await;
    res.ok();
    assert_eq!(res.general(), Some("Organization verified successfully"));
    assert_eq!(
        links(&t.pool, &user).await,
        [(kept.clone(), chosen.clone(), Some(dept.clone()), Some("2030".into()), true, Some(false), by.id.clone())],
        "W3-ORG-16: one College membership, the Admin's"
    );
    assert!(student(&t.pool, &user).await, "the Student role comes with it");
    assert_eq!(decided(&t.pool, &id).await, (Some(true), Some(chosen.clone()), Some(by.id.clone())));
    assert_eq!(
        audits(&t.pool, "unverified_organization", &id).await,
        [(
            "ORG_VERIFY".into(),
            by.id.clone(),
            Some(user.id.clone()),
            json!({"verified": null}),
            json!({"verified": true, "org_id": chosen, "link_id": kept})
        )],
        "W3-ORG-26"
    );
    t.json("POST", &path, Some(&tok), &json!({"verified": false})).await.assert_bad("Organization already verified");
    drop_marked(&t.pool, &m, &[]).await;
    drop_account(&t.pool, &user).await;
}

#[tokio::test]
async fn other_approvals_add_a_membership_after_every_check() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let user = throwaway(&t.pool, "w3ver").await;
    let (company, _) = org(&t.pool, &format!("{m} company"), "Company", None, &by).await;
    let (held, _) = org(&t.pool, &format!("{m} held"), "COMPANY", None, &by).await;
    let (college, _) = org(&t.pool, &format!("{m} college"), "College", None, &by).await;
    let dept = department(&t.pool, &format!("{m} dept"), &by).await;
    let membership = member(&t.pool, &user, &held, None, 5).await;
    let id = ask(&t.pool, &user, &format!("{m} request"), "Company", Some(&dept), Some(2026), 0).await;
    let path = format!("{ORG}/verify/{id}/");
    let errors = |res: &crate::common::Res| {
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
        res.json["message"]["general"][0].clone()
    };

    t.json("POST", &format!("{ORG}/verify/{m}/"), Some(&tok), &json!({}))
        .await
        .assert_bad("Organization does not exist");
    let res = t.json("POST", &path, Some(&tok), &json!({})).await;
    assert_eq!(errors(&res), json!({"verified": ["This field is required."]}));
    let res = t.json("POST", &path, Some(&tok), &json!({"verified": "maybe", "org_id": "nope"})).await;
    assert_eq!(
        errors(&res),
        json!({"verified": ["Must be a valid boolean."], "org_id": ["Invalid pk \"nope\" - object does not exist."]})
    );
    let res = t.json("POST", &path, Some(&tok), &json!({"verified": true, "org_id": null})).await;
    assert_eq!(errors(&res), json!({"org_id": ["Select the organization to map this request to."]}));
    let res = t.json("POST", &path, Some(&tok), &json!({"verified": true, "org_id": college})).await;
    res.assert_bad("The selected organization is not a Company.");
    let res = t.json("POST", &path, Some(&tok), &json!({"verified": true, "org_id": held})).await;
    res.assert_bad("Unable to assign organization to user");
    let res = t.json("POST", &path, Some(&token(&someone(&t.pool).await)), &json!({"verified": false})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(decided(&t.pool, &id).await, (None, None, None), "nothing written yet");

    // A form without `verified` rejects, as DRF reads forms.
    let res = t.form("POST", &path, Some(&tok), "org_id=").await;
    res.ok();
    assert_eq!(decided(&t.pool, &id).await, (Some(false), None, Some(by.id.clone())));
    let res = t.json("POST", &path, Some(&tok), &json!({"verified": true, "org_id": company})).await;
    res.ok();
    let added = links(&t.pool, &user).await;
    assert_eq!(added.len(), 2, "a rejected request can still be approved");
    let new = added.iter().find(|l| l.0 != membership).unwrap();
    assert_eq!((&new.1, &new.6), (&company, &by.id), "the chosen organisation; the Admin's membership");
    assert_eq!((&new.2, &new.3, new.4, new.5), (&Some(dept.clone()), &Some("2026".into()), true, Some(false)));
    assert!(!student(&t.pool, &user).await, "no Student role for a Company");
    let trail = audits(&t.pool, "unverified_organization", &id).await;
    assert_eq!(trail.len(), 2);
    for (old, new) in [
        (json!({"verified": null}), json!({"verified": false, "org_id": null, "link_id": null})),
        (json!({"verified": false}), json!({"verified": true, "org_id": company, "link_id": new.0})),
    ] {
        assert!(trail.iter().any(|r| r.3 == old && r.4 == new), "{old} -> {new}: {trail:?}");
    }

    let other = ask(&t.pool, &user, &format!("{m} second"), "Company", None, None, 0).await;
    // The request is locked before it is read: an approval committed while
    // this decision waited is seen.
    let approve = "UPDATE unverified_organization SET verified = 1 WHERE id = ?";
    let req = json_request("POST", &format!("{ORG}/verify/{other}/"), Some(&tok), &json!({"verified": false}));
    behind_a_commit(&t, approve, &other, req).await.assert_bad("Organization already verified");
    let last = ask(&t.pool, &user, &format!("{m} last"), "Company", None, None, 0).await;
    let res = t
        .gone_once_locked(&user.id, "POST", &format!("{ORG}/verify/{last}/"), Some(&tok), &json!({"verified": false}))
        .await;
    res.assert_bad("Organization does not exist");
    assert_eq!(decided(&t.pool, &last).await, (None, None, None), "a suspended requester's request waits");
    drop_marked(&t.pool, &m, &[]).await;
    drop_account(&t.pool, &user).await;
}

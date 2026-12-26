//! Dynamic management writes and dropdowns: create, re-point and revoke a
//! grant through every path Django mounts, the serializers' errors in
//! their places, and who may call them.

use axum::http::StatusCode;
use platform::capability::kind;
use serde_json::{Value, json};

use super::{STUDENT, Staff, assert_message};

const BASE: &str = "/api/v1/dashboard/dynamic-management";

async fn grant_id(s: &Staff, table: &str, column: &str, target: &str) -> Option<String> {
    let sql = format!("SELECT id FROM {table} WHERE {column} = ?");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(target).fetch_optional(s.pool()).await.unwrap()
}

#[tokio::test]
async fn a_role_grant_is_created_repointed_and_revoked_with_audit_rows() {
    let Some(s) = Staff::start().await else { return };
    let tag = &s.admin.id[..8];
    let first = s.role(&format!("rs-adm-g1-{tag}")).await;
    let second = s.role(&format!("rs-adm-g2-{tag}")).await;

    // The role id in capitals: the answer names the stored id.
    let body = json!({"type": kind::DYNAMIC_TYPE, "role": first.to_uppercase()});
    let res = s.send("POST", &format!("{BASE}/dynamic-role/create/"), &body).await;
    assert_eq!(
        res.json,
        json!({"hasError": false, "statusCode": 200, "message": {"general": ["Dynamic Role created successfully"]},
               "response": {"type": "Dynamic Type", "role": first}})
    );
    let id = grant_id(&s, "dynamic_role", "role", &first).await.unwrap();
    // The same grant again, through the other create path.
    let again =
        s.send("POST", &format!("{BASE}/dynamic-role/"), &json!({"type": kind::DYNAMIC_TYPE, "role": first})).await;
    assert_message(&again, &json!({"general": [], "non_field_errors": ["Dynamic Role already exists"]}));

    let res = s.send("PATCH", &format!("{BASE}/dynamic-role/update/{id}/"), &json!({"new_role": second})).await;
    assert_eq!(res.ok(), &json!({}));
    assert_eq!(res.general(), Some("Dynamic Role updated successfully"));
    assert_eq!(grant_id(&s, "dynamic_role", "role", &second).await.as_deref(), Some(id.as_str()));
    // Re-pointed to the role it already names: a duplicate, in `general`.
    s.send("PATCH", &format!("{BASE}/dynamic-role/delete/{id}/"), &json!({"new_role": second}))
        .await
        .assert_bad("Dynamic Role already exists");
    // W5-DYN-4: an unknown grant is a 400, after the body is checked.
    s.send("PATCH", &format!("{BASE}/dynamic-role/update/no-such-grant/"), &json!({"new_role": second}))
        .await
        .assert_bad("Invalid Dynamic Role");
    let blank = s.send("PATCH", &format!("{BASE}/dynamic-role/update/no-such-grant/"), &json!({})).await;
    assert_message(&blank, &json!({"general": [], "new_role": ["new_role field must not be left blank."]}));

    let res = s.t.json("DELETE", &format!("{BASE}/dynamic-role/delete/{id}/"), Some(&s.token), &json!({})).await;
    assert_eq!(res.general(), Some("Dynamic Role successfully deleted"));
    res.ok();
    s.send("DELETE", &format!("{BASE}/dynamic-role/update/{id}/"), &json!({})).await.assert_bad("Invalid Dynamic Role");
    assert_eq!(grant_id(&s, "dynamic_role", "role", &second).await, None);

    for action in ["CAPABILITY_GRANT", "CAPABILITY_UPDATE", "CAPABILITY_REVOKE"] {
        let actors: Vec<String> = s.audits(action, &id).await.into_iter().map(|(actor, ..)| actor).collect();
        assert_eq!(actors, std::slice::from_ref(&s.admin.id), "{action}");
    }
    s.finish().await;
}

#[tokio::test]
async fn a_create_reports_every_field_in_djangos_words_and_writes_nothing() {
    let Some(s) = Staff::start().await else { return };
    let role = s.role(&format!("rs-adm-e-{}", &s.admin.id[..8])).await;
    let path = format!("{BASE}/dynamic-role/");
    let cases = [
        (
            json!({}),
            json!({"type": ["type field must not be left blank."], "role": ["role field must not be left blank."]}),
        ),
        // The role is checked even though the type already failed.
        (
            json!({"type": "", "role": "nope"}),
            json!({"type": ["This field may not be blank."], "role": ["Enter a valid role"]}),
        ),
        (json!({"type": null, "role": role}), json!({"type": ["This field may not be null."]})),
        (json!({"type": "dynamic type", "role": role}), json!({"type": ["Enter a valid type"]})),
        (
            json!({"type": "dynamic type", "role": "nope"}),
            json!({"type": ["Enter a valid type"], "role": ["Enter a valid role"]}),
        ),
        (json!({"type": "Dynamic Type", "role": role, "is_admin": true}), json!({"is_admin": ["Unknown field."]})),
        // W5-DYN-1.
        (
            json!({"type": "Dynamic Type", "role": STUDENT}),
            json!({"role": ["'Student' is held by every learner and cannot hold a capability."]}),
        ),
    ];
    for (body, mut message) in cases {
        message.as_object_mut().unwrap().insert("general".into(), json!([]));
        let res = s.send("POST", &path, &body).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{body}: {}", res.json);
        let mut got = res.json["message"].clone();
        let mut want = message.clone();
        got.as_object_mut().unwrap().sort_keys();
        want.as_object_mut().unwrap().sort_keys();
        assert_eq!(got, want, "{body}");
    }
    let res = s.t.form("POST", &path, Some(&s.token), "type=Dynamic+Type&role=").await;
    assert_message(&res, &json!({"general": [], "role": ["This field may not be blank."]}));
    assert_eq!(grant_id(&s, "dynamic_role", "role", &role).await, None);
    s.finish().await;
}

#[tokio::test]
async fn a_user_grant_names_the_account_and_opens_its_pages_until_revoked() {
    let Some(mut s) = Staff::start().await else { return };
    let tag = &s.admin.id[..8].to_owned();
    let first = s.user("dyn1", &format!("rs-adm-dyn1-{tag}"), None).await;
    let second = s.user("dyn2", &format!("rs-adm-dyn2-{tag}"), None).await;
    let gone = s.user("dyn3", &format!("rs-adm-dyn3-{tag}"), None).await;
    crate::common::suspended(s.pool(), &gone.id, true).await;
    let pending = "/api/v1/dashboard/discord-moderator/pendingcounts/";
    let tok = |u| crate::common::token(u);
    assert_eq!(s.t.get(pending, Some(&tok(&first))).await.status, StatusCode::FORBIDDEN);

    let body = json!({"type": kind::DISCORD_MODERATION, "user": first.muid});
    let res = s.send("POST", &format!("{BASE}/dynamic-user/create/"), &body).await;
    assert_eq!(res.ok(), &json!({"type": "Discord Moderation", "user": first.id}));
    assert_eq!(res.general(), Some("Dynamic User created successfully"));
    s.t.get(pending, Some(&tok(&first))).await.ok();
    let id = grant_id(&s, "dynamic_user", "user_id", &first.id).await.unwrap();

    // By email this time: the same account, so a duplicate.
    let email: String =
        sqlx::query_scalar("SELECT email FROM `user` WHERE id = ?").bind(&first.id).fetch_one(s.pool()).await.unwrap();
    let dup = s
        .send("POST", &format!("{BASE}/dynamic-user/"), &json!({"type": kind::DISCORD_MODERATION, "user": email}))
        .await;
    assert_message(&dup, &json!({"general": [], "non_field_errors": ["Dynamic User already exists"]}));
    for user in ["nobody@nowhere.test", gone.muid.as_str()] {
        let res = s.send("POST", &format!("{BASE}/dynamic-user/"), &json!({"type": "Campus", "user": user})).await;
        assert_message(&res, &json!({"general": [], "user": ["Enter a valid user"]}));
        let res = s.send("PATCH", &format!("{BASE}/dynamic-user/update/{id}/"), &json!({"new_user": user})).await;
        assert_message(&res, &json!({"general": [], "new_user": ["Enter a valid user"]}));
        // Beside another field's error, the account is still checked.
        let res = s.send("POST", &format!("{BASE}/dynamic-user/"), &json!({"type": "nope", "user": user})).await;
        assert_message(&res, &json!({"general": [], "type": ["Enter a valid type"], "user": ["Enter a valid user"]}));
    }

    let res = s.send("PATCH", &format!("{BASE}/dynamic-user/delete/{id}/"), &json!({"new_user": second.muid})).await;
    assert_eq!(res.general(), Some("Dynamic User updated successfully"));
    assert_eq!(s.t.get(pending, Some(&tok(&first))).await.status, StatusCode::FORBIDDEN);
    s.t.get(pending, Some(&tok(&second))).await.ok();
    s.send("PATCH", &format!("{BASE}/dynamic-user/update/{id}/"), &json!({"new_user": second.muid}))
        .await
        .assert_bad("Dynamic User already exists");

    let res = s.send("DELETE", &format!("{BASE}/dynamic-user/update/{id}/"), &json!({})).await;
    assert_eq!(res.general(), Some("Dynamic User successfully deleted"));
    assert_eq!(s.t.get(pending, Some(&tok(&second))).await.status, StatusCode::FORBIDDEN);
    s.send("DELETE", &format!("{BASE}/dynamic-user/delete/{id}/"), &json!({})).await.assert_bad("Invalid Dynamic User");
    let subjects: Vec<_> =
        s.audits("CAPABILITY_GRANT", &id).await.into_iter().map(|(_, subject, ..)| subject).collect();
    assert_eq!(subjects, [Some(first.id.clone())]);
    s.finish().await;
}

#[tokio::test]
async fn only_admins_manage_grants_and_read_the_dropdowns() {
    let Some(mut s) = Staff::start().await else { return };
    let tag = s.admin.id[..8].to_owned();
    let fellow = s.user("dynf", "Fellow", Some("Fellow")).await;
    let role = s.role(&format!("rs-adm-d-{tag}")).await;
    let ft = crate::common::token(&fellow);
    for path in ["types/", "roles/", "dynamic-role/", "dynamic-user/create/"] {
        assert_eq!(s.t.get(&format!("{BASE}/{path}"), Some(&ft)).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    let res =
        s.t.json("POST", &format!("{BASE}/dynamic-role/"), Some(&ft), &json!({"type": "Campus", "role": role})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(s.t.get(&format!("{BASE}/types/"), None).await.status, StatusCode::FORBIDDEN);

    assert_eq!(s.get(&format!("{BASE}/types/")).await.ok(), &json!(kind::ALL));
    let expected = || async {
        sqlx::query_scalar::<_, String>("SELECT id FROM role ORDER BY id").fetch_all(s.pool()).await.unwrap()
    };
    let answer = || async {
        let roles = s.get(&format!("{BASE}/roles/")).await.ok().as_array().unwrap().clone();
        let ids: Vec<String> = roles.iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect();
        (roles, ids)
    };
    let (roles, _) = crate::common::settled(expected, answer).await;
    assert!(roles.contains(&json!({"id": role, "title": format!("rs-adm-d-{tag}")})));
    assert!(roles.iter().all(|r| r.as_object().unwrap().len() == 2));
    s.finish().await;
}

#[tokio::test]
async fn the_pairs_django_always_failed_on_answer_405() {
    let Some(s) = Staff::start().await else { return };
    let mut pairs: Vec<(&str, String)> = Vec::new();
    for table in ["dynamic-role", "dynamic-user"] {
        for base in ["", "create/"] {
            pairs.push(("PATCH", format!("{table}/{base}")));
            pairs.push(("DELETE", format!("{table}/{base}")));
        }
        for verb in ["update", "delete"] {
            pairs.push(("GET", format!("{table}/{verb}/x/")));
            pairs.push(("POST", format!("{table}/{verb}/x/")));
        }
    }
    assert_eq!(pairs.len(), 16);
    for (method, path) in pairs {
        let res = s.send(method, &format!("{BASE}/{path}"), &Value::Null).await;
        assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
    }
    s.finish().await;
}

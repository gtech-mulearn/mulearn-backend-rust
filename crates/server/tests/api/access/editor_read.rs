//! The access editor's reads and `me/access`: who may call them, and the
//! exact answers.

use platform::permission::{Permission, ROLE_REQUIRED_MESSAGE};
use serde_json::{Value, json};

use super::{Access, E};
use crate::common::token;

#[tokio::test]
async fn reads_need_access_view_and_writes_access_edit() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let plain = s.user("acc-plain").await;
    let t = token(&plain);
    for path in ["catalogue/", "roles/", "audit/", "check/?user=x&permission=voucher.view"] {
        let res = s.app.get(&format!("{E}/{path}"), Some(&t)).await;
        assert_eq!((res.status.as_u16(), res.general()), (403, Some(ROLE_REQUIRED_MESSAGE)), "{path}");
        assert_eq!(s.app.get(&format!("{E}/{path}"), None).await.status, 403, "{path} anonymously");
    }
    let create = s.app.json("POST", &format!("{E}/roles/"), Some(&t), &json!({"title": "x"})).await;
    assert_eq!(create.status, 403, "a write is refused before its body is read");
    let admin = s.admin().await;
    assert_eq!(s.app.get(&format!("{E}/catalogue/"), Some(&admin)).await.status, 200);
    s.finish().await;
}

#[tokio::test]
async fn me_access_answers_from_the_deciding_source() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let user = s.user("acc-me").await;
    let (ig, _) = s.ig().await;
    let role = s.role(&format!("Access test me {}", &user.id[..8]), "ig").await;
    s.grant_role(&role, "ig.edit", "assigned").await;
    s.link(&user, &role, Some(&ig)).await;
    let direct = "INSERT INTO user_grant (id, user_id, permission, scope_rule, reason, created_at)
                  VALUES (UUID(), ?, 'voucher.view', 'everywhere', 'test', UTC_TIMESTAMP())";
    s.change(&user, direct).await;
    let res = s.app.get("/api/v1/me/access", Some(&token(&user))).await;
    assert_eq!(res.status, 200, "{}", res.json);
    assert_eq!(
        res.json["response"],
        json!({"permissions": [
            {"name": "ig.edit", "scope": {"igs": [ig]}},
            {"name": "voucher.view", "scope": "everywhere"},
        ]}),
        "catalogue order"
    );
    assert_eq!(s.app.get("/api/v1/me/access", None).await.status, 403);
    s.finish().await;

    let Some(s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let res = s.app.get("/api/v1/me/access", Some(&admin)).await;
    let names: Vec<&str> =
        res.json["response"]["permissions"].as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
    assert!(names.contains(&"access.edit") && names.contains(&"voucher.create"), "the code decides: {names:?}");
    s.finish().await;
}

#[tokio::test]
async fn catalogue_roles_and_holders_answer_the_contract() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let catalogue = s.app.get(&format!("{E}/catalogue/"), Some(&admin)).await.json["response"].clone();
    assert_eq!(catalogue["permissions"].as_array().unwrap().len(), Permission::ALL.len());
    let edit = catalogue["permissions"].as_array().unwrap().iter().find(|p| p["name"] == "access.edit").cloned();
    assert_eq!(
        edit,
        Some(json!({"name": "access.edit", "area": "access", "label": "Change roles, grants and who holds them",
                    "sensitive": true, "scopes": ["none"]}))
    );

    let holder = s.user("acc-hold").await;
    let (ig, code) = s.ig().await;
    let title = format!("Access test desk {}", &holder.id[..8]);
    let role = s.role(&title, "ig").await;
    s.grant_role(&role, "event.create", "assigned").await;
    s.link(&holder, &role, Some(&ig)).await;
    let roles = s.app.get(&format!("{E}/roles/"), Some(&admin)).await.json["response"]["roles"].clone();
    let row = roles.as_array().unwrap().iter().find(|r| r["id"] == role.as_str()).cloned().unwrap();
    assert_eq!(
        (
            &row["title"],
            &row["kind"],
            &row["scope_kind"],
            &row["holders"],
            &row["grants"],
            &row["read_only"],
            &row["marks"],
            &row["key"]
        ),
        (
            &json!(title),
            &json!("access"),
            &json!("ig"),
            &json!(1),
            &json!(1),
            &json!(false),
            &json!(false),
            &Value::Null
        )
    );
    let admins = roles.as_array().unwrap().iter().find(|r| r["title"] == "Admins").cloned().unwrap();
    assert_eq!(admins["read_only"], true);

    let detail = s.app.get(&format!("{E}/roles/{role}/"), Some(&admin)).await.json["response"].clone();
    assert_eq!(detail["grants"][0]["permission"], "event.create");
    assert_eq!(detail["grants"][0]["created_by"]["id"], s.actor.id.as_str());
    assert_eq!(detail["allowed"]["event.create"], json!(["everywhere", "assigned"]));
    assert!(detail["allowed"].get("campus.read").is_none(), "a group role cannot read campuses");
    assert!(detail["allowed"].get("access.view").is_none(), "a group role takes no sensitive permission");
    let student = s.role_titled("Student").await;
    let marker = s.app.get(&format!("{E}/roles/{student}/"), Some(&admin)).await.json["response"].clone();
    assert_eq!((&marker["role"]["marks"], &marker["allowed"]), (&json!(true), &json!({})), "Student takes no grants");

    let people = s.app.get(&format!("{E}/roles/{role}/people/"), Some(&admin)).await.json["response"].clone();
    assert_eq!(people["data"].as_array().unwrap().len(), 1);
    let first = &people["data"][0];
    assert_eq!(first["user"], json!({"id": holder.id, "muid": holder.muid, "full_name": first["user"]["full_name"]}));
    assert_eq!(first["ig"]["code"], code.as_str());
    assert_eq!(people["pagination"]["count"], 1);
    s.change(&holder, "UPDATE user_role_link SET expires_at = UTC_TIMESTAMP() - INTERVAL 1 MINUTE WHERE user_id = ?")
        .await;
    let people = s.app.get(&format!("{E}/roles/{role}/people/"), Some(&admin)).await;
    assert_eq!(people.json["response"]["data"], json!([]), "an expired link holds nothing");

    let missing = s.app.get(&format!("{E}/roles/nope/"), Some(&admin)).await;
    assert_eq!((missing.status.as_u16(), missing.json["statusCode"].as_u64()), (404, Some(404)));
    assert_eq!(s.app.get(&format!("{E}/roles/nope/people/"), Some(&admin)).await.status, 404);
    s.finish().await;
}

#[tokio::test]
async fn person_check_and_permission_views_say_why() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let user = s.user("acc-why").await;
    let (ig, _) = s.ig().await;
    let (other_ig, _) = s.ig().await;
    let title = format!("Access test why {}", &user.id[..8]);
    let role = s.role(&title, "none").await;
    s.grant_role(&role, "voucher.view", "everywhere").await;
    s.link(&user, &role, None).await;
    sqlx::query(
        "INSERT INTO user_grant (id, user_id, permission, scope_rule, ig_id, reason, created_at)
         VALUES (UUID(), ?, 'ig.edit', 'assigned', ?, 'cover', UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(&ig)
    .execute(&s.pool)
    .await
    .unwrap();
    s.core.permissions.invalidate(&user.id).await;
    let direct_ig = ig.clone();

    let person = s.app.get(&format!("{E}/people/{}/", user.id), Some(&admin)).await.json["response"].clone();
    assert_eq!(person["user"]["id"], user.id.as_str());
    assert_eq!(person["links"][0]["role"]["title"], title.as_str());
    assert_eq!(person["links"][0]["state"], "held");
    assert_eq!(person["direct"][0]["permission"], "ig.edit");
    assert_eq!(person["direct"][0]["reason"], "cover");
    let effective = person["effective"].as_array().unwrap();
    let voucher = effective.iter().find(|e| e["permission"] == "voucher.view").unwrap();
    assert_eq!(voucher["scope"], "everywhere");
    assert_eq!(voucher["because"][0]["role"]["id"], role.as_str());
    assert_eq!(voucher["because"][0]["scope_rule"], "everywhere");
    let edit = effective.iter().find(|e| e["permission"] == "ig.edit").unwrap();
    assert_eq!(edit["scope"]["igs"][0]["id"], direct_ig.as_str());
    assert!(edit["because"][0]["direct"].is_string());

    let check = |q: String| {
        let path = format!("{E}/check/?user={}&{q}", user.id);
        let app = &s.app;
        let admin = admin.clone();
        async move { app.get(&path, Some(&admin)).await }
    };
    let yes = check("permission=voucher.view".into()).await.json["response"].clone();
    assert_eq!((yes["allowed"].as_bool(), &yes["scope"]), (Some(true), &json!("everywhere")));
    assert!(yes["because"][0]["link_id"].is_string());
    let here = check(format!("permission=ig.edit&ig={direct_ig}")).await.json["response"].clone();
    assert_eq!(here["allowed"], true);
    let there = check(format!("permission=ig.edit&ig={other_ig}")).await.json["response"].clone();
    assert_eq!((there["allowed"].as_bool(), there["because"].as_array().map(Vec::len)), (Some(false), Some(0)));
    let none = check("permission=voucher.create".into()).await.json["response"].clone();
    assert_eq!((none["allowed"].as_bool(), &none["scope"]), (Some(false), &Value::Null));
    check("permission=voucher.manage".into()).await.assert_bad("No permission with this name.");
    check(format!("permission=ig.edit&ig={}", "nope")).await.assert_bad("No interest group with this id.");

    let perm = s.app.get(&format!("{E}/permissions/voucher.view/"), Some(&admin)).await.json["response"].clone();
    let granted = perm["roles"].as_array().unwrap().iter().find(|r| r["role"]["id"] == role.as_str()).cloned();
    assert_eq!(granted.map(|r| (r["scope_rule"].clone(), r["holders"].clone())), Some((json!("everywhere"), json!(1))));
    let perm = s.app.get(&format!("{E}/permissions/ig.edit/"), Some(&admin)).await.json["response"].clone();
    assert!(perm["direct"].as_array().unwrap().iter().any(|d| d["user"]["id"] == user.id.as_str()));
    assert_eq!(s.app.get(&format!("{E}/permissions/voucher.manage/"), Some(&admin)).await.status, 404);
    assert_eq!(s.app.get(&format!("{E}/people/nope/"), Some(&admin)).await.status, 404);
    s.finish().await;
}

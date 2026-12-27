//! The access editor's writes: roles, grant sets, role links and direct
//! grants, each refusal, the rows and audit rows written, and decisions
//! that change at once in grants mode.

use axum::body::Body;
use serde_json::{Value, json};

use super::{Access, E, audit_actions};
use crate::common::{request, token};

#[tokio::test]
async fn roles_are_created_renamed_and_deleted_with_their_audit() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let title = format!("Access test made {}", &s.actor.id[..8]);
    let made = s
        .app
        .json("POST", &format!("{E}/roles/"), Some(&admin), &json!({"title": format!(" {title} "), "scope_kind": "ig"}))
        .await;
    assert_eq!(made.general(), Some("Role created."), "{}", made.json);
    let role = made.json["response"]["role"].clone();
    let id = role["id"].as_str().unwrap().to_owned();
    assert_eq!(
        (&role["title"], &role["kind"], &role["scope_kind"], &role["locked"], &role["holders"]),
        (&json!(title), &json!("access"), &json!("ig"), &json!(false), &json!(0))
    );
    assert_eq!(role["key"], platform::permission::seed::slug(&title));
    let again = s
        .app
        .json(
            "POST",
            &format!("{E}/roles/"),
            Some(&admin),
            &json!({"title": title.to_uppercase(), "scope_kind": "none"}),
        )
        .await;
    again.assert_bad("A role with this title already exists.");
    let system = s
        .app
        .json("POST", &format!("{E}/roles/"), Some(&admin), &json!({"title": "AI IGLead", "scope_kind": "ig"}))
        .await;
    assert_eq!(system.status, 400, "a system title: {}", system.json);
    let bad = s
        .app
        .json(
            "POST",
            &format!("{E}/roles/"),
            Some(&admin),
            &json!({"title": "x", "scope_kind": "planet", "kind": "system"}),
        )
        .await;
    assert_eq!(bad.json["message"]["general"][0], json!({"kind": ["Unknown field."]}));

    let renamed = format!("{title} two");
    let edit = s
        .app
        .json("PATCH", &format!("{E}/roles/{id}/"), Some(&admin), &json!({"title": renamed, "description": "Desk"}))
        .await;
    assert_eq!(edit.general(), Some("Role updated."), "{}", edit.json);
    assert_eq!(
        (edit.json["response"]["role"]["title"].as_str(), edit.json["response"]["role"]["key"].clone()),
        (Some(renamed.as_str()), role["key"].clone()),
        "the key stays"
    );
    let admins: String =
        sqlx::query_scalar("SELECT id FROM role WHERE title = 'Admins'").fetch_one(&s.pool).await.unwrap();
    let locked =
        s.app.json("PATCH", &format!("{E}/roles/{admins}/"), Some(&admin), &json!({"title": "Admins 2"})).await;
    assert_eq!(locked.status, 400);
    let described = s.app.json("PATCH", &format!("{E}/roles/{admins}/"), Some(&admin), &json!({})).await;
    assert_eq!(described.general(), Some("Role updated."), "an empty edit changes nothing");

    let user = s.user("acc-del").await;
    s.link(&user, &id, None).await;
    let used =
        s.app.call(request("DELETE", &format!("{E}/roles/{id}/"), Some(&admin)).body(Body::empty()).unwrap()).await;
    assert_eq!(used.status, 400, "a role in use stays: {}", used.json);
    sqlx::query("DELETE FROM user_role_link WHERE role_id = ?").bind(&id).execute(&s.pool).await.unwrap();
    let gone =
        s.app.call(request("DELETE", &format!("{E}/roles/{id}/"), Some(&admin)).body(Body::empty()).unwrap()).await;
    assert_eq!(gone.general(), Some("Role deleted."), "{}", gone.json);
    assert_eq!(audit_actions(&s.pool, Some(&id), None).await, ["role.create", "role.update", "role.delete"]);
    let missing =
        s.app.call(request("DELETE", &format!("{E}/roles/{id}/"), Some(&admin)).body(Body::empty()).unwrap()).await;
    assert_eq!(missing.status, 404);
    s.finish().await;
}

#[tokio::test]
async fn grant_saves_keep_the_rules_and_decide_at_once() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let admin = s.admin_by_grants().await;
    let holder = s.user("acc-gs").await;
    let role = s.role(&format!("Access test grants {}", &holder.id[..8]), "none").await;
    s.link(&holder, &role, None).await;
    let vouchers = "/api/v1/dashboard/karma-voucher/";
    assert_eq!(s.app.get(vouchers, Some(&token(&holder))).await.status, 403);
    let path = format!("{E}/roles/{role}/grants/");
    let set = |grants: Value| json!({"grants": grants, "reason": "desk duty"});
    let view = json!([{"permission": "voucher.view", "scope_rule": "everywhere"}]);

    let preview = s.app.json("POST", &format!("{path}preview/"), Some(&admin), &set(view.clone())).await;
    assert_eq!(
        preview.json["response"],
        json!({"added": [{"permission": "voucher.view", "scope_rule": "everywhere"}], "removed": [], "changed": [], "holders": 1})
    );
    assert_eq!(s.app.get(vouchers, Some(&token(&holder))).await.status, 403, "a preview writes nothing");
    let saved = s.app.json("PUT", &path, Some(&admin), &set(view.clone())).await;
    assert_eq!(saved.general(), Some("Grants saved."), "{}", saved.json);
    assert_eq!(saved.json["response"]["role"]["grants"], 1);
    assert_eq!(s.app.get(vouchers, Some(&token(&holder))).await.status, 200, "the holder may list at once");
    s.app.json("PUT", &path, Some(&admin), &set(view.clone())).await;
    assert_eq!(audit_actions(&s.pool, Some(&role), None).await, ["role.grants"], "an unchanged set writes nothing");
    let reason: Option<String> = sqlx::query_scalar("SELECT reason FROM access_audit WHERE role_id = ?")
        .bind(&role)
        .fetch_one(&s.pool)
        .await
        .unwrap();
    assert_eq!(reason.as_deref(), Some("desk duty"));

    let campus = json!([{"permission": "campus.read", "scope_rule": "everywhere"}]);
    s.app
        .json("PUT", &path, Some(&admin), &set(campus))
        .await
        .assert_bad("campus.read cannot be granted everywhere on a role of scope none. It may use: none.");
    s.app
        .json("PUT", &path, Some(&admin), &json!({"grants": "all"}))
        .await
        .assert_bad("grants must be a list of {permission, scope_rule}.");
    let admins: String =
        sqlx::query_scalar("SELECT id FROM role WHERE title = 'Admins'").fetch_one(&s.pool).await.unwrap();
    let res = s.app.json("PUT", &format!("{E}/roles/{admins}/grants/"), Some(&admin), &set(json!([]))).await;
    assert_eq!(res.status, 400, "the Admins role is read-only");
    let label = s.role(&format!("Access test label {}", &holder.id[..8]), "none").await;
    sqlx::query("UPDATE role SET kind = 'label' WHERE id = ?").bind(&label).execute(&s.pool).await.unwrap();
    s.app
        .json("PUT", &format!("{E}/roles/{label}/grants/"), Some(&admin), &set(view))
        .await
        .assert_bad("A label role grants nothing.");

    let cleared = s.app.json("PUT", &path, Some(&admin), &set(json!([]))).await;
    assert_eq!(cleared.json["response"]["grants"], json!([]));
    assert_eq!(s.app.get(vouchers, Some(&token(&holder))).await.status, 403, "taken away at once");
    s.finish().await;
}

#[tokio::test]
async fn roles_are_given_and_taken_back() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let user = s.user("acc-give").await;
    let role = s.role(&format!("Access test give {}", &user.id[..8]), "none").await;
    let people = format!("{E}/roles/{role}/people/");
    let given = s
        .app
        .json("POST", &people, Some(&admin), &json!({"user_id": user.id, "expires_at": "2099-01-01T00:00:00Z"}))
        .await;
    assert_eq!(given.general(), Some("Role given."), "{}", given.json);
    let link = given.json["response"]["link"].clone();
    assert_eq!(
        (&link["user"]["id"], &link["assigned_by"]["id"], &link["expires_at"]),
        (&json!(user.id), &json!(s.actor.id), &json!("2099-01-01T00:00:00Z"))
    );
    let row: (bool, bool, Option<String>) =
        sqlx::query_as("SELECT verified = 1, is_active = 1, assigned_by FROM user_role_link WHERE id = ?")
            .bind(link["link_id"].as_str())
            .fetch_one(&s.pool)
            .await
            .unwrap();
    assert_eq!(row, (true, true, Some(s.actor.id.clone())));
    s.app
        .json("POST", &people, Some(&admin), &json!({"user_id": user.id}))
        .await
        .assert_bad("This person already holds this role.");
    let own = s.app.json("POST", &people, Some(&admin), &json!({"user_id": s.actor.id})).await;
    assert_eq!(own.status, 403);
    let past = s
        .app
        .json("POST", &people, Some(&admin), &json!({"user_id": user.id, "expires_at": "2001-01-01T00:00:00Z"}))
        .await;
    assert_eq!(past.json["message"]["general"][0], json!({"expires_at": ["The expiry must be in the future."]}));
    let missing = s.app.json("POST", &people, Some(&admin), &json!({"user_id": "nope"})).await;
    assert_eq!(missing.status, 404);
    s.app
        .json("POST", &people, Some(&admin), &json!({"user_id": user.id, "ig_id": "x"}))
        .await
        .assert_bad("This role takes no interest group.");
    let mentor: String =
        sqlx::query_scalar("SELECT id FROM role WHERE title = 'Mentor'").fetch_one(&s.pool).await.unwrap();
    let res =
        s.app.json("POST", &format!("{E}/roles/{mentor}/people/"), Some(&admin), &json!({"user_id": user.id})).await;
    res.assert_bad("The Mentor role needs its own details: give it and take it back with /dashboard/roles/user-role/.");

    let (ig, _) = s.ig().await;
    let lead = s.role(&format!("Access test lead {}", &user.id[..8]), "ig").await;
    let lead_people = format!("{E}/roles/{lead}/people/");
    s.app
        .json("POST", &lead_people, Some(&admin), &json!({"user_id": user.id}))
        .await
        .assert_bad("This role needs an interest group.");
    s.app
        .json("POST", &lead_people, Some(&admin), &json!({"user_id": user.id, "ig_id": "nope"}))
        .await
        .assert_bad("No interest group with this id.");
    let in_group = s.app.json("POST", &lead_people, Some(&admin), &json!({"user_id": user.id, "ig_id": ig})).await;
    assert_eq!(in_group.json["response"]["link"]["ig"]["id"], ig.as_str());

    let link_id = link["link_id"].as_str().unwrap();
    let back = |id: &str| request("DELETE", &format!("{people}{id}/"), Some(&admin)).body(Body::empty()).unwrap();
    let taken = s.app.call(back(link_id)).await;
    assert_eq!(taken.general(), Some("Role taken back."), "{}", taken.json);
    let revoked: (bool, Option<String>) =
        sqlx::query_as("SELECT revoked_at IS NOT NULL, revoked_by FROM user_role_link WHERE id = ?")
            .bind(link_id)
            .fetch_one(&s.pool)
            .await
            .unwrap();
    assert_eq!(revoked, (true, Some(s.actor.id.clone())), "revoked, not deleted");
    s.app.call(back(link_id)).await.assert_bad("This role link is already taken back.");
    assert_eq!(s.app.call(back("nope")).await.status, 404);
    s.app.upstream.wait_for_hook(&format!("user-role<|=|>update<|=|>{}", user.id)).await;
    let again = s.app.json("POST", &people, Some(&admin), &json!({"user_id": user.id})).await;
    assert_eq!(again.general(), Some("Role given."), "a revoked link is revived");
    let revived: (bool, Option<String>) =
        sqlx::query_as("SELECT revoked_at IS NULL, expires_at FROM user_role_link WHERE id = ?")
            .bind(link_id)
            .fetch_one(&s.pool)
            .await
            .unwrap();
    assert_eq!(revived, (true, None));
    assert_eq!(
        audit_actions(&s.pool, Some(&role), Some(&user.id)).await,
        ["link.create", "link.revoke", "link.create"]
    );
    s.finish().await;
}

#[tokio::test]
async fn direct_grants_are_given_and_taken_back() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let user = s.user("acc-dir").await;
    let path = format!("{E}/people/{}/grants/", user.id);
    let body = json!({"permission": "voucher.view", "scope_rule": "everywhere", "reason": "Audit cover", "expires_at": "2099-06-01T10:00:00Z"});
    let given = s.app.json("POST", &path, Some(&admin), &body).await;
    assert_eq!(given.general(), Some("Permission given."), "{}", given.json);
    let grant = given.json["response"]["grant"].clone();
    assert_eq!(
        (&grant["permission"], &grant["reason"], &grant["expires_at"], &grant["expired"], &grant["created_by"]["id"]),
        (
            &json!("voucher.view"),
            &json!("Audit cover"),
            &json!("2099-06-01T10:00:00Z"),
            &json!(false),
            &json!(s.actor.id)
        )
    );
    s.app.json("POST", &path, Some(&admin), &body).await.assert_bad("This person already holds this grant.");
    let mut no_reason = body.clone();
    no_reason["reason"] = json!(" ");
    let res = s.app.json("POST", &path, Some(&admin), &no_reason).await;
    assert_eq!(res.json["message"]["general"][0], json!({"reason": ["This field may not be blank."]}));
    let assigned = json!({"permission": "ig.edit", "scope_rule": "assigned", "reason": "r"});
    let res = s.app.json("POST", &path, Some(&admin), &assigned).await;
    assert_eq!(res.json["message"]["general"][0], json!({"ig_id": ["An assigned grant needs an interest group."]}));
    let own = s.app.json("POST", &format!("{E}/people/{}/grants/", s.actor.id), Some(&admin), &body).await;
    assert_eq!(own.status, 403);
    assert_eq!(s.app.json("POST", &format!("{E}/people/nope/grants/"), Some(&admin), &body).await.status, 404);

    let id = grant["id"].as_str().unwrap();
    let back = |id: &str| request("DELETE", &format!("{path}{id}/"), Some(&admin)).body(Body::empty()).unwrap();
    assert_eq!(s.app.call(back(id)).await.general(), Some("Permission taken back."));
    assert_eq!(s.app.call(back(id)).await.status, 404);
    assert_eq!(audit_actions(&s.pool, None, Some(&user.id)).await, ["grant.create", "grant.delete"]);
    s.finish().await;
}

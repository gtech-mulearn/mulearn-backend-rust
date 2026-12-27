//! What undo checks before it gives anything back (ACC-7): an account
//! still active, a grant not held again, a rule and a group still valid, a
//! system role only with `role.manage`, and no granting role made a member
//! label.

use axum::body::Body;
use serde_json::{Value, json};

use super::editor_guard::{editors, last, link_of};
use super::editor_rules::system_role;
use super::{Access, E};
use crate::common::{Res, request, token};

/// `POST audit/{id}/undo/` with token `t`.
async fn undo(s: &Access, t: &str, id: &str) -> Res {
    s.app.json("POST", &format!("{E}/audit/{id}/undo/"), Some(t), &json!({})).await
}

/// A `grant.delete` entry whose trail records `before`, as if written by
/// the actor.
async fn doctored(s: &Access, user_id: &str, before: &Value) -> String {
    let entry = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO access_audit (id, actor_id, action, user_id, before_state, created_at)
         VALUES (?, ?, 'grant.delete', ?, ?, UTC_TIMESTAMP(6))",
    )
    .bind(&entry)
    .bind(&s.actor.id)
    .bind(user_id)
    .bind(before.to_string())
    .execute(&s.pool)
    .await
    .unwrap();
    entry
}

/// A recorded direct grant of `permission` with `rule` and `ig`.
fn recorded(user_id: &str, permission: &str, rule: &str, ig: Option<&str>) -> Value {
    json!({
        "id": uuid::Uuid::new_v4().to_string(), "user_id": user_id, "permission": permission, "scope_rule": rule,
        "ig_id": ig, "reason": "r", "expires_at": null, "created_by": null, "created_at": "2026-12-01T00:00:00Z",
    })
}

const SUSPEND: &str = "UPDATE `user` SET suspended_at = UTC_TIMESTAMP() WHERE id = ?";
const RESTORE: &str = "UPDATE `user` SET suspended_at = NULL, suspended_by = NULL WHERE id = ?";

#[tokio::test]
async fn undo_gives_back_only_what_a_give_would_give_today() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let user = s.user("acc-undo-today").await;
    let role = s.role(&format!("Access test undo today {}", &user.id[..8]), "none").await;
    s.app.json("POST", &format!("{E}/roles/{role}/people/"), Some(&admin), &json!({"user_id": user.id})).await;
    let link = link_of(&s, &user, &role).await;
    s.app
        .call(request("DELETE", &format!("{E}/roles/{role}/people/{link}/"), Some(&admin)).body(Body::empty()).unwrap())
        .await;
    let revoke = last(&s.pool, "link.revoke").await;
    s.change(&user, SUSPEND).await;
    undo(&s, &admin, &revoke).await.assert_bad("This person's account is no longer active.");
    s.change(&user, RESTORE).await;
    assert_eq!(undo(&s, &admin, &revoke).await.general(), Some("Undone."), "once active again");

    let path = format!("{E}/people/{}/grants/", user.id);
    let direct = json!({"permission": "voucher.view", "scope_rule": "everywhere", "reason": "r"});
    let given = s.app.json("POST", &path, Some(&admin), &direct).await;
    let id = given.json["response"]["grant"]["id"].as_str().unwrap().to_owned();
    s.app.call(request("DELETE", &format!("{path}{id}/"), Some(&admin)).body(Body::empty()).unwrap()).await;
    let deleted = last(&s.pool, "grant.delete").await;
    s.change(&user, SUSPEND).await;
    undo(&s, &admin, &deleted).await.assert_bad("This person's account is no longer active.");
    s.change(&user, RESTORE).await;
    assert_eq!(s.app.json("POST", &path, Some(&admin), &direct).await.status, 200, "given again");
    undo(&s, &admin, &deleted).await.assert_bad("This person already holds this grant.");

    let gone = "What this entry changed no longer exists.";
    let unfit = doctored(&s, &user.id, &recorded(&user.id, "voucher.view", "assigned", None)).await;
    undo(&s, &admin, &unfit).await.assert_bad(gone);
    let no_group = recorded(&user.id, "ig.edit", "assigned", Some("ffffffff-ffff-4fff-8fff-000000000000"));
    let no_group = doctored(&s, &user.id, &no_group).await;
    undo(&s, &admin, &no_group).await.assert_bad(gone);
    s.finish().await;
}

#[tokio::test]
async fn undo_of_a_system_role_link_needs_role_manage() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let (editor, user) = (s.user("acc-usys-e").await, s.user("acc-usys-u").await);
    editors(&s, "usys", &[&editor]).await;
    let admin = s.admin_by_grants().await;
    let appraiser = system_role(&s, "usys").await;
    let res =
        s.app.json("POST", &format!("{E}/roles/{appraiser}/people/"), Some(&admin), &json!({"user_id": user.id})).await;
    assert_eq!(res.status, 200, "{}", res.json);
    let given = last(&s.pool, "link.create").await;
    let res = undo(&s, &token(&editor), &given).await;
    let refused =
        "Giving or taking back a system role needs role.manage: its title carries powers its grants do not show.";
    assert_eq!((res.status.as_u16(), res.general()), (403, Some(refused)), "{}", res.json);
    assert_eq!(undo(&s, &admin, &given).await.general(), Some("Undone."));
    s.finish().await;
}

#[tokio::test]
async fn no_undo_or_edit_makes_a_granting_role_a_member_label() {
    let Some(s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let tag = s.actor.id[..8].to_owned();
    let refused = "A role that grants permissions can't become an interest group's member role.";
    let title = format!("Access test was label {tag}");
    let role = s.role(&title, "none").await;
    let member = format!("{title} Interest Group Member");
    sqlx::query("UPDATE role SET description = ? WHERE id = ?")
        .bind(&member)
        .bind(&role)
        .execute(&s.pool)
        .await
        .unwrap();
    let res =
        s.app.json("PATCH", &format!("{E}/roles/{role}/"), Some(&admin), &json!({"description": "Reviewers"})).await;
    assert_eq!(res.status, 200, "{}", res.json);
    let edit = last(&s.pool, "role.update").await;
    s.grant_role(&role, "voucher.view", "everywhere").await;
    undo(&s, &admin, &edit).await.assert_bad(refused);

    let capable_title = format!("Access test capable {tag}");
    let capable = s.role(&capable_title, "none").await;
    sqlx::query(
        "INSERT INTO dynamic_role (id, type, role, updated_by, updated_at, created_by, created_at)
         VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(format!("Access test kind {tag}"))
    .bind(&capable)
    .bind(&s.actor.id)
    .bind(&s.actor.id)
    .execute(&s.pool)
    .await
    .unwrap();
    let body = json!({"description": format!("{capable_title} Interest Group Member")});
    s.app.json("PATCH", &format!("{E}/roles/{capable}/"), Some(&admin), &body).await.assert_bad(refused);
    s.finish().await;
}

//! The editor's guards and undo: no escalation, a holder always left for
//! `access.edit`, no one's own access, and undo of one entry at a time.

use axum::body::Body;
use serde_json::json;

use super::{Access, E, audit_actions};
use crate::common::{Fixture, Res, request, token};

/// Removes every grant of `permission`, so the test decides who holds it.
pub(super) async fn clear(s: &Access, permission: &str) {
    for table in ["role_grant", "user_grant"] {
        let sql = format!("DELETE FROM {table} WHERE permission = ?");
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(permission).execute(&s.pool).await.unwrap();
    }
    s.core.permissions.grants_changed().await;
}

/// A role granting the editor (`access.view`, `access.edit`), held by `users`.
pub(super) async fn editors(s: &Access, tag: &str, users: &[&Fixture]) -> String {
    let role = s.role(&format!("Access test editors {tag} {}", &s.actor.id[..8]), "none").await;
    s.grant_role(&role, "access.view", "everywhere").await;
    s.grant_role(&role, "access.edit", "everywhere").await;
    for user in users {
        s.link(user, &role, None).await;
    }
    role
}

/// The held link of `user` to `role`.
pub(super) async fn link_of(s: &Access, user: &Fixture, role: &str) -> String {
    sqlx::query_scalar("SELECT id FROM user_role_link WHERE user_id = ? AND role_id = ?")
        .bind(&user.id)
        .bind(role)
        .fetch_one(&s.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn no_one_gives_what_they_do_not_hold_everywhere() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let editor = s.user("acc-esc").await;
    editors(&s, "esc", &[&editor]).await;
    let t = token(&editor);
    let target = s.role(&format!("Access test esc {}", &editor.id[..8]), "none").await;
    let body = json!({"grants": [{"permission": "voucher.create", "scope_rule": "everywhere"}]});
    let res = s.app.json("PUT", &format!("{E}/roles/{target}/grants/"), Some(&t), &body).await;
    assert_eq!(res.status, 403, "{}", res.json);
    assert_eq!(
        res.json["message"]["general"][0],
        "You can only give what you hold everywhere yourself: voucher.create."
    );
    let user = s.user("acc-esc-u").await;
    let direct = json!({"permission": "voucher.create", "scope_rule": "everywhere", "reason": "r"});
    let res = s.app.json("POST", &format!("{E}/people/{}/grants/", user.id), Some(&t), &direct).await;
    assert_eq!(res.status, 403);
    s.grant_role(&target, "voucher.create", "everywhere").await;
    let res = s.app.json("POST", &format!("{E}/roles/{target}/people/"), Some(&t), &json!({"user_id": user.id})).await;
    assert_eq!(res.status, 403, "nor a role granting it");
    s.finish().await;
}

#[tokio::test]
async fn a_protected_permission_always_keeps_a_holder_even_in_a_burst() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let admin = s.admin_by_grants().await;
    let (first, second) = (s.user("acc-last-x").await, s.user("acc-last-y").await);
    clear(&s, "role.manage").await;
    let role = s.role(&format!("Access test managers {}", &s.actor.id[..8]), "none").await;
    s.grant_role(&role, "role.manage", "everywhere").await;
    s.link(&first, &role, None).await;
    s.link(&second, &role, None).await;
    let (lx, ly) = (link_of(&s, &first, &role).await, link_of(&s, &second, &role).await);
    let back = |id: &str| {
        request("DELETE", &format!("{E}/roles/{role}/people/{id}/"), Some(&admin)).body(Body::empty()).unwrap()
    };
    let (one, two) = tokio::join!(s.app.call(back(&lx)), s.app.call(back(&ly)));
    let mut statuses = [one.status.as_u16(), two.status.as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400], "one revoke wins, the other keeps the last holder: {} {}", one.json, two.json);
    let refused = if one.status == 400 { one } else { two };
    refused.assert_bad("No one else would hold role.manage without an end date. Give it to someone else first.");
    let res = s.app.json("PUT", &format!("{E}/roles/{role}/grants/"), Some(&admin), &json!({"grants": []})).await;
    res.assert_bad("No one else would hold role.manage without an end date. Give it to someone else first.");
    s.finish().await;
}

#[tokio::test]
async fn a_link_revoke_and_a_direct_take_back_queue_for_the_last_holder() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let admin = s.admin_by_grants().await;
    let (first, second) = (s.user("acc-mix-x").await, s.user("acc-mix-y").await);
    clear(&s, "role.manage").await;
    let role = s.role(&format!("Access test mixed {}", &s.actor.id[..8]), "none").await;
    s.grant_role(&role, "role.manage", "everywhere").await;
    s.link(&first, &role, None).await;
    let direct = "INSERT INTO user_grant (id, user_id, permission, scope_rule, reason, created_at)
                  VALUES (UUID(), ?, 'role.manage', 'everywhere', 'test', UTC_TIMESTAMP())";
    s.change(&second, direct).await;
    let grant: String =
        sqlx::query_scalar("SELECT id FROM user_grant WHERE user_id = ? AND permission = 'role.manage'")
            .bind(&second.id)
            .fetch_one(&s.pool)
            .await
            .unwrap();
    let link = link_of(&s, &first, &role).await;
    let revoke =
        request("DELETE", &format!("{E}/roles/{role}/people/{link}/"), Some(&admin)).body(Body::empty()).unwrap();
    let take = request("DELETE", &format!("{E}/people/{}/grants/{grant}/", second.id), Some(&admin))
        .body(Body::empty())
        .unwrap();
    let (one, two) = tokio::join!(s.app.call(revoke), s.app.call(take));
    let mut statuses = [one.status.as_u16(), two.status.as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400], "one removal wins, the other keeps the last holder: {} {}", one.json, two.json);
    let refused = if one.status == 400 { one } else { two };
    refused.assert_bad("No one else would hold role.manage without an end date. Give it to someone else first.");
    s.finish().await;
}

#[tokio::test]
async fn no_one_takes_their_own_access_edit_away() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let (me, other) = (s.user("acc-own").await, s.user("acc-own-o").await);
    clear(&s, "access.edit").await;
    let role = editors(&s, "own", &[&me]).await;
    let direct = "INSERT INTO user_grant (id, user_id, permission, scope_rule, reason, created_at)
                  VALUES (UUID(), ?, 'access.edit', 'everywhere', 'test', UTC_TIMESTAMP())";
    s.change(&other, direct).await;
    let t = token(&me);
    let body = json!({"grants": [{"permission": "access.view", "scope_rule": "everywhere"}]});
    let res = s.app.json("PUT", &format!("{E}/roles/{role}/grants/"), Some(&t), &body).await;
    assert_eq!(
        (res.status.as_u16(), res.general()),
        (403, Some("You can't change your own access. Ask another admin."))
    );
    let mine = link_of(&s, &me, &role).await;
    let res = s
        .app
        .call(request("DELETE", &format!("{E}/roles/{role}/people/{mine}/"), Some(&t)).body(Body::empty()).unwrap())
        .await;
    assert_eq!(res.status, 403, "not one's own link");
    s.finish().await;
}

/// `POST audit/{id}/undo/` as `admin`.
async fn undo(s: &Access, admin: &str, id: &str) -> Res {
    s.app.json("POST", &format!("{E}/audit/{id}/undo/"), Some(admin), &json!({})).await
}

/// The newest access audit entry of `action`.
pub(super) async fn last(pool: &sqlx::MySqlPool, action: &str) -> String {
    sqlx::query_scalar("SELECT id FROM access_audit WHERE action = ? ORDER BY created_at DESC, id DESC LIMIT 1")
        .bind(action)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn undo_reverses_one_entry_while_it_still_holds() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let user = s.user("acc-undo").await;
    let role = s.role(&format!("Access test undo {}", &user.id[..8]), "none").await;
    let grants = format!("{E}/roles/{role}/grants/");
    let one = json!({"grants": [{"permission": "voucher.view", "scope_rule": "everywhere"}]});
    let two = json!({"grants": [{"permission": "voucher.view", "scope_rule": "everywhere"}, {"permission": "voucher.edit", "scope_rule": "everywhere"}]});
    s.app.json("PUT", &grants, Some(&admin), &one).await;
    let first = last(&s.pool, "role.grants").await;
    s.app.json("PUT", &grants, Some(&admin), &two).await;
    undo(&s, &admin, &first).await.assert_bad("This changed again since. Undo the later change first.");
    let second = last(&s.pool, "role.grants").await;
    let done = undo(&s, &admin, &second).await;
    assert_eq!(done.general(), Some("Undone."), "{}", done.json);
    assert_eq!(done.json["response"]["entry"]["undoes"], second.as_str());
    let left: Vec<String> = sqlx::query_scalar("SELECT permission FROM role_grant WHERE role_id = ?")
        .bind(&role)
        .fetch_all(&s.pool)
        .await
        .unwrap();
    assert_eq!(left, ["voucher.view"]);
    undo(&s, &admin, &second).await.assert_bad("This entry was already undone.");
    let undone_entry = last(&s.pool, "role.grants").await;
    undo(&s, &admin, &undone_entry).await.assert_bad("A role.grants entry cannot be undone.");

    s.app.json("POST", &format!("{E}/roles/{role}/people/"), Some(&admin), &json!({"user_id": user.id})).await;
    assert_eq!(undo(&s, &admin, &last(&s.pool, "link.create").await).await.general(), Some("Undone."));
    let held: bool =
        sqlx::query_scalar("SELECT revoked_at IS NULL FROM user_role_link WHERE user_id = ? AND role_id = ?")
            .bind(&user.id)
            .bind(&role)
            .fetch_one(&s.pool)
            .await
            .unwrap();
    assert!(!held, "the link given is taken back");
    let revoke = last(&s.pool, "link.revoke").await;
    let res = undo(&s, &admin, &revoke).await;
    res.assert_bad("A link.revoke entry cannot be undone.");

    let list = s.app.get(&format!("{E}/audit/?role={role}"), Some(&admin)).await.json["response"].clone();
    let actions: Vec<&str> = list["data"].as_array().unwrap().iter().filter_map(|e| e["action"].as_str()).collect();
    assert_eq!(actions.first(), Some(&"link.revoke"), "newest first: {actions:?}");
    assert!(list["data"].as_array().unwrap().iter().all(|e| e["role"]["id"] == role.as_str()));
    s.finish().await;
}

#[tokio::test]
async fn undo_reverses_direct_grants_and_role_edits_one_entry_at_a_time() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let user = s.user("acc-undo-d").await;
    let path = format!("{E}/people/{}/grants/", user.id);
    s.app
        .json(
            "POST",
            &path,
            Some(&admin),
            &json!({"permission": "voucher.view", "scope_rule": "everywhere", "reason": "r"}),
        )
        .await;
    assert_eq!(undo(&s, &admin, &last(&s.pool, "grant.create").await).await.general(), Some("Undone."));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_grant WHERE user_id = ?")
        .bind(&user.id)
        .fetch_one(&s.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let given = s
        .app
        .json(
            "POST",
            &path,
            Some(&admin),
            &json!({"permission": "voucher.view", "scope_rule": "everywhere", "reason": "r"}),
        )
        .await;
    let id = given.json["response"]["grant"]["id"].as_str().unwrap().to_owned();
    s.app.call(request("DELETE", &format!("{path}{id}/"), Some(&admin)).body(Body::empty()).unwrap()).await;
    assert_eq!(undo(&s, &admin, &last(&s.pool, "grant.delete").await).await.general(), Some("Undone."));
    let back: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM user_grant WHERE id = ?").bind(&id).fetch_one(&s.pool).await.unwrap();
    assert_eq!(back, 1, "the same grant, same id");

    let made = s
        .app
        .json(
            "POST",
            &format!("{E}/roles/"),
            Some(&admin),
            &json!({"title": format!("Access test undo made {}", &user.id[..8]), "scope_kind": "none"}),
        )
        .await;
    let made_id = made.json["response"]["role"]["id"].as_str().unwrap().to_owned();
    s.app.json("PATCH", &format!("{E}/roles/{made_id}/"), Some(&admin), &json!({"description": "Later"})).await;
    assert_eq!(undo(&s, &admin, &last(&s.pool, "role.update").await).await.general(), Some("Undone."));
    let description: Option<String> = sqlx::query_scalar("SELECT description FROM role WHERE id = ?")
        .bind(&made_id)
        .fetch_one(&s.pool)
        .await
        .unwrap();
    assert_eq!(description, None);
    let create =
        sqlx::query_scalar::<_, String>("SELECT id FROM access_audit WHERE action = 'role.create' AND role_id = ?")
            .bind(&made_id)
            .fetch_one(&s.pool)
            .await
            .unwrap();
    assert_eq!(undo(&s, &admin, &create).await.general(), Some("Undone."));
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM role WHERE id = ?)")
        .bind(&made_id)
        .fetch_one(&s.pool)
        .await
        .unwrap();
    assert!(!exists, "an undone create deletes the role");
    assert_eq!(
        audit_actions(&s.pool, Some(&made_id), None).await,
        ["role.create", "role.update", "role.update", "role.delete"]
    );
    assert_eq!(s.app.json("POST", &format!("{E}/audit/nope/undo/"), Some(&admin), &json!({})).await.status, 404);

    s.finish().await;
}

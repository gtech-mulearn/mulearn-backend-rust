//! The editor's rules that need more than one request to show: lock order,
//! roles that only mark accounts, system roles, the person compared by the
//! locked row, holders for good, what undo and delete check (ACC-1 to
//! ACC-7).

use std::time::Duration;

use axum::body::Body;
use serde_json::json;

use super::editor_guard::{clear, editors, last, link_of};
use super::{Access, E};
use crate::common::{request, token};

/// A new role the actor made, of kind `system` (as the seed marks fixed
/// titles), with no grants.
pub(super) async fn system_role(s: &Access, tag: &str) -> String {
    let id = s.role(&format!("Access test system {tag} {}", &s.actor.id[..8]), "none").await;
    sqlx::query("UPDATE role SET kind = 'system' WHERE id = ?").bind(&id).execute(&s.pool).await.unwrap();
    id
}

/// `id` with its first digit written full width: another string the
/// collation compares equal.
fn look_alike(id: &str) -> String {
    let at = id.find(|c: char| c.is_ascii_digit()).expect("a uuid has a digit");
    let digit = id.as_bytes()[at] - b'0';
    let wide = char::from_u32(0xFF10 + u32::from(digit)).unwrap();
    format!("{}{wide}{}", &id[..at], &id[at + 1..])
}

/// `text` percent-encoded for a path segment.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b == b'-' { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

const DIRECT_ROLE_MANAGE: &str = "INSERT INTO user_grant (id, user_id, permission, scope_rule, reason, created_at)
                                  VALUES (UUID(), ?, 'role.manage', 'everywhere', 'test', UTC_TIMESTAMP())";

#[tokio::test]
async fn a_direct_take_back_waits_at_the_guard_before_locking_its_grant() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let admin = s.admin_by_grants().await;
    let (first, second) = (s.user("acc-ord-x").await, s.user("acc-ord-y").await);
    clear(&s, "role.manage").await;
    let role = s.role(&format!("Access test order {}", &first.id[..8]), "none").await;
    s.grant_role(&role, "role.manage", "everywhere").await;
    s.link(&first, &role, None).await;
    s.change(&second, DIRECT_ROLE_MANAGE).await;
    let grant: String =
        sqlx::query_scalar("SELECT id FROM user_grant WHERE user_id = ? AND permission = 'role.manage'")
            .bind(&second.id)
            .fetch_one(&s.pool)
            .await
            .unwrap();
    // Another removal holds the guard's first lock.
    let mut held = s.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM role_grant WHERE permission = 'role.manage' FOR UPDATE")
        .execute(&mut *held)
        .await
        .unwrap();
    let take = request("DELETE", &format!("{E}/people/{}/grants/{grant}/", second.id), Some(&admin))
        .body(Body::empty())
        .unwrap();
    let probe = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let mut other = s.pool.acquire().await.unwrap();
        let free = sqlx::query("SELECT id FROM user_grant WHERE id = ? FOR UPDATE NOWAIT")
            .bind(&grant)
            .execute(&mut *other)
            .await
            .is_ok();
        held.rollback().await.unwrap();
        free
    };
    let (res, free) = tokio::join!(s.app.call(take), probe);
    assert!(free, "the take-back waits at the guard and has not locked its grant yet");
    assert_eq!(res.status, 200, "{}", res.json);
    s.finish().await;
}

#[tokio::test]
async fn holding_a_permission_in_one_group_is_not_holding_it_everywhere() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let editor = s.user("acc-igonly").await;
    editors(&s, "igonly", &[&editor]).await;
    let (ig, _) = s.ig().await;
    let assigned = format!(
        "INSERT INTO user_grant (id, user_id, permission, scope_rule, ig_id, reason, created_at)
         VALUES (UUID(), ?, 'ig.edit', 'assigned', '{ig}', 'test', UTC_TIMESTAMP())"
    );
    s.change(&editor, &assigned).await;
    let target = s.role(&format!("Access test igonly {}", &editor.id[..8]), "none").await;
    let body = json!({"grants": [{"permission": "ig.edit", "scope_rule": "everywhere"}]});
    let res = s.app.json("PUT", &format!("{E}/roles/{target}/grants/"), Some(&token(&editor)), &body).await;
    assert_eq!(res.status, 403, "{}", res.json);
    assert_eq!(res.general(), Some("You can only give what you hold everywhere yourself: ig.edit."));
    s.finish().await;
}

#[tokio::test]
async fn undo_of_a_give_is_refused_once_the_link_changed() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let user = s.user("acc-undo-chg").await;
    let role = s.role(&format!("Access test undo changed {}", &user.id[..8]), "none").await;
    s.app.json("POST", &format!("{E}/roles/{role}/people/"), Some(&admin), &json!({"user_id": user.id})).await;
    let give = last(&s.pool, "link.create").await;
    let link = link_of(&s, &user, &role).await;
    s.app
        .call(request("DELETE", &format!("{E}/roles/{role}/people/{link}/"), Some(&admin)).body(Body::empty()).unwrap())
        .await;
    let res = s.app.json("POST", &format!("{E}/audit/{give}/undo/"), Some(&admin), &json!({})).await;
    res.assert_bad("This changed again since. Undo the later change first.");
    s.finish().await;
}

#[tokio::test]
async fn marker_roles_take_no_grants_and_granting_roles_never_become_member_labels() {
    let Some(s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let tag = &s.actor.id[..8].to_owned();
    let one = json!({"grants": [{"permission": "voucher.view", "scope_rule": "everywhere"}]});
    let student = s.role_titled("Student").await;
    let res = s.app.json("PUT", &format!("{E}/roles/{student}/grants/"), Some(&admin), &one).await;
    res.assert_bad("Student only marks accounts: it takes no grants.");
    let title = format!("Access test label {tag}");
    let label = s.role(&title, "none").await;
    sqlx::query("UPDATE role SET description = ? WHERE id = ?")
        .bind(format!("{title} Interest Group Member"))
        .bind(&label)
        .execute(&s.pool)
        .await
        .unwrap();
    let res = s.app.json("PUT", &format!("{E}/roles/{label}/grants/"), Some(&admin), &one).await;
    res.assert_bad(&format!("{title} only marks accounts: it takes no grants."));
    let granting_title = format!("Access test granting {tag}");
    let granting = s.role(&granting_title, "none").await;
    s.grant_role(&granting, "voucher.view", "everywhere").await;
    let member = json!({"description": format!("{granting_title} Interest Group Member")});
    let refused = "A role that grants permissions can't become an interest group's member role.";
    s.app.json("PATCH", &format!("{E}/roles/{granting}/"), Some(&admin), &member).await.assert_bad(refused);
    s.app
        .json("PATCH", &format!("/api/v1/dashboard/roles/{granting}/"), Some(&admin), &member)
        .await
        .assert_bad(refused);
    let res = s
        .app
        .json("PATCH", &format!("{E}/roles/{granting}/"), Some(&admin), &json!({"description": "Reviewers"}))
        .await;
    assert_eq!(res.status, 200, "any other description: {}", res.json);
    s.finish().await;
}

#[tokio::test]
async fn a_system_role_is_given_and_taken_back_only_by_holders_of_role_manage() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let (editor, user) = (s.user("acc-sys-e").await, s.user("acc-sys-u").await);
    editors(&s, "sys", &[&editor]).await;
    let admin = s.admin_by_grants().await;
    let appraiser = system_role(&s, "sys").await;
    let people = format!("{E}/roles/{appraiser}/people/");
    let refused =
        "Giving or taking back a system role needs role.manage: its title carries powers its grants do not show.";
    let res = s.app.json("POST", &people, Some(&token(&editor)), &json!({"user_id": user.id})).await;
    assert_eq!((res.status.as_u16(), res.general()), (403, Some(refused)), "{}", res.json);
    let res = s.app.json("POST", &people, Some(&admin), &json!({"user_id": user.id})).await;
    assert_eq!(res.status, 200, "{}", res.json);
    let link = res.json["response"]["link"]["link_id"].as_str().unwrap().to_owned();
    let back = |t: &str| request("DELETE", &format!("{people}{link}/"), Some(t)).body(Body::empty()).unwrap();
    let res = s.app.call(back(&token(&editor))).await;
    assert_eq!((res.status.as_u16(), res.general()), (403, Some(refused)));
    assert_eq!(s.app.call(back(&admin)).await.status, 200);
    s.finish().await;
}

#[tokio::test]
async fn no_one_reaches_their_own_access_through_a_look_alike_id() {
    let Some(s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let admin = s.admin_by_grants().await;
    let alike = look_alike(&s.actor.id);
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM `user` WHERE id = ?").bind(&alike).fetch_optional(&s.pool).await.unwrap();
    assert_eq!(found.as_deref(), Some(s.actor.id.as_str()), "the collation finds the caller's row");
    let role = s.role(&format!("Access test alike {}", &s.actor.id[..8]), "none").await;
    let res = s.app.json("POST", &format!("{E}/roles/{role}/people/"), Some(&admin), &json!({"user_id": alike})).await;
    assert_eq!(res.status, 403, "{}", res.json);
    let direct = json!({"permission": "voucher.view", "scope_rule": "everywhere", "reason": "r"});
    let res = s.app.json("POST", &format!("{E}/people/{}/grants/", encoded(&alike)), Some(&admin), &direct).await;
    assert_eq!(
        (res.status.as_u16(), res.general()),
        (403, Some("You can't change your own access. Ask another admin.")),
        "{}",
        res.json
    );
    let res = s
        .app
        .json("POST", "/api/v1/dashboard/roles/user-role/", Some(&admin), &json!({"user_id": alike, "role_id": role}))
        .await;
    assert_eq!(res.status, 403, "{}", res.json);
    let mine: String =
        sqlx::query_scalar("SELECT id FROM user_grant WHERE user_id = ? AND permission = 'voucher.view' LIMIT 1")
            .bind(&s.actor.id)
            .fetch_one(&s.pool)
            .await
            .unwrap();
    let back = request("DELETE", &format!("{E}/people/{}/grants/{mine}/", encoded(&alike)), Some(&admin));
    assert_eq!(s.app.call(back.body(Body::empty()).unwrap()).await.status, 403, "nor take back one's own");
    let links: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_role_link WHERE role_id = ?")
        .bind(&role)
        .fetch_one(&s.pool)
        .await
        .unwrap();
    assert_eq!(links, 0);
    s.finish().await;
}

#[tokio::test]
async fn a_holder_whose_time_runs_out_keeps_no_protected_permission_held() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let admin = s.admin_by_grants().await;
    let (first, second, third) = (s.user("acc-end-x").await, s.user("acc-end-y").await, s.user("acc-end-z").await);
    clear(&s, "role.manage").await;
    s.change(&third, DIRECT_ROLE_MANAGE).await;
    s.change(&third, "UPDATE user_grant SET expires_at = UTC_TIMESTAMP() + INTERVAL 1 DAY WHERE user_id = ?").await;
    let role = s.role(&format!("Access test ends {}", &first.id[..8]), "none").await;
    s.grant_role(&role, "role.manage", "everywhere").await;
    s.link(&first, &role, None).await;
    s.link(&second, &role, None).await;
    s.change(&second, "UPDATE user_role_link SET expires_at = UTC_TIMESTAMP() + INTERVAL 1 DAY WHERE user_id = ?")
        .await;
    let link = link_of(&s, &first, &role).await;
    let res = s
        .app
        .call(request("DELETE", &format!("{E}/roles/{role}/people/{link}/"), Some(&admin)).body(Body::empty()).unwrap())
        .await;
    res.assert_bad("No one else would hold role.manage without an end date. Give it to someone else first.");
    s.finish().await;
}

#[tokio::test]
async fn two_direct_take_backs_queue_for_the_last_holder_when_no_role_grants_it() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let admin = s.admin_by_grants().await;
    let (first, second) = (s.user("acc-dd-x").await, s.user("acc-dd-y").await);
    clear(&s, "role.manage").await;
    let mut grants = Vec::new();
    for user in [&first, &second] {
        s.change(user, DIRECT_ROLE_MANAGE).await;
        let id: String =
            sqlx::query_scalar("SELECT id FROM user_grant WHERE user_id = ? AND permission = 'role.manage'")
                .bind(&user.id)
                .fetch_one(&s.pool)
                .await
                .unwrap();
        grants.push(
            request("DELETE", &format!("{E}/people/{}/grants/{id}/", user.id), Some(&admin))
                .body(Body::empty())
                .unwrap(),
        );
    }
    let (b, a) = (grants.pop().unwrap(), grants.pop().unwrap());
    let (one, two) = tokio::join!(s.app.call(a), s.app.call(b));
    let mut statuses = [one.status.as_u16(), two.status.as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400], "they queue on the direct grants, never deadlock: {} {}", one.json, two.json);
    s.finish().await;
}

#[tokio::test]
async fn a_role_is_deleted_once_no_link_of_it_is_in_force() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let admin = s.admin().await;
    let (user, other) = (s.user("acc-del-x").await, s.user("acc-del-y").await);
    let role = s.role(&format!("Access test delete {}", &user.id[..8]), "none").await;
    s.app.json("POST", &format!("{E}/roles/{role}/people/"), Some(&admin), &json!({"user_id": user.id})).await;
    let delete = |id: &str| request("DELETE", &format!("{E}/roles/{id}/"), Some(&admin)).body(Body::empty()).unwrap();
    s.app.call(delete(&role)).await.assert_bad("This role is in use (role links: 1) and cannot be deleted.");
    let link = link_of(&s, &user, &role).await;
    s.app
        .call(request("DELETE", &format!("{E}/roles/{role}/people/{link}/"), Some(&admin)).body(Body::empty()).unwrap())
        .await;
    let res = s.app.call(delete(&role)).await;
    assert_eq!(res.general(), Some("Role deleted."), "a link taken back goes with the role: {}", res.json);
    let expired = s.role(&format!("Access test delete ended {}", &user.id[..8]), "none").await;
    s.link(&other, &expired, None).await;
    s.change(&other, "UPDATE user_role_link SET expires_at = UTC_TIMESTAMP() - INTERVAL 1 HOUR WHERE user_id = ?")
        .await;
    assert_eq!(s.app.call(delete(&expired)).await.general(), Some("Role deleted."), "and an expired one");
    s.finish().await;
}

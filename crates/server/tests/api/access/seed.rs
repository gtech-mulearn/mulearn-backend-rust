//! `mulearn-api roles seed` and `roles check` against the test database.
//!
//! Other tests add and delete roles and capability rows while these run, so
//! they check what the seed wrote against its plan, and the check's verdict
//! only where nothing else changed.

use std::collections::BTreeSet;

use platform::permission::{Permission, seed};
use server::cli::{Command, run};

use super::Access;

/// Empties the grant tables (the seed is a first fill).
async fn empty(s: &Access) {
    for table in ["user_grant", "role_grant"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}"))).execute(&s.pool).await.unwrap();
    }
}

/// A role's key, kind, scope kind and lock.
async fn columns(s: &Access, id: &str) -> (Option<String>, String, String, bool) {
    sqlx::query_as("SELECT role_key, kind, scope_kind, is_locked FROM role WHERE id = ?")
        .bind(id)
        .fetch_one(&s.pool)
        .await
        .unwrap()
}

/// The rule role `id` holds `permission` with, if any.
async fn rule(s: &Access, id: &str, permission: &str) -> Option<String> {
    sqlx::query_scalar("SELECT scope_rule FROM role_grant WHERE role_id = ? AND permission = ?")
        .bind(id)
        .bind(permission)
        .fetch_optional(&s.pool)
        .await
        .unwrap()
}

async fn admins(s: &Access) -> String {
    sqlx::query_scalar("SELECT id FROM role WHERE title = 'Admins'").fetch_one(&s.pool).await.unwrap()
}

async fn count(s: &Access, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).fetch_one(&s.pool).await.unwrap()
}

/// The seed's system account (`tools/seed.py` `SYSTEM_ID`).
const SYSTEM: &str = "00000000-0000-4000-8000-000000000001";

#[tokio::test]
async fn the_seed_fills_once_and_the_check_names_what_differs() {
    let Some(mut s) = Access::start(&[("SYSTEM_ADMIN_ID", SYSTEM)]).await else { return };
    empty(&s).await;
    let label = s.role(&format!("Access label {}", &s.actor.id[..8]), "none").await;
    let (ig, code) = s.ig().await;
    let lead_role = s.role(&format!("{code} IGLead"), "none").await;
    let lead = s.user("acc-seed").await;
    s.link(&lead, &lead_role, None).await;

    let dry = run(Command::RolesSeed { dry_run: true }, &s.core).await.unwrap();
    assert!(dry.ends_with("dry run: nothing written\n"), "{dry}");
    assert_eq!(count(&s, "SELECT COUNT(*) FROM role_grant").await, 0);
    assert_eq!(columns(&s, &label).await.0, None, "the dry run writes nothing");

    let done = run(Command::RolesSeed { dry_run: false }, &s.core).await.unwrap();
    assert!(done.contains("\nwritten: "), "{done}");
    let (key, kind, scope, locked) = columns(&s, &label).await;
    assert!(key.is_some_and(|k| k.starts_with("access_label_")));
    assert_eq!((kind.as_str(), scope.as_str(), locked), ("label", "none", false), "no grants: a label");
    let (_, kind, scope, locked) = columns(&s, &lead_role).await;
    assert_eq!((kind.as_str(), scope.as_str(), locked), ("system", "ig", true), "a coded title: system, locked");
    assert_eq!(rule(&s, &lead_role, "ig.edit").await.as_deref(), Some("assigned"));
    assert_eq!(rule(&s, &admins(&s).await, "voucher.view").await.as_deref(), Some("everywhere"));
    let link: Option<String> = sqlx::query_scalar("SELECT ig_id FROM user_role_link WHERE user_id = ? AND role_id = ?")
        .bind(&lead.id)
        .bind(&lead_role)
        .fetch_one(&s.pool)
        .await
        .unwrap();
    assert_eq!(link, Some(ig), "the link names the title's group");
    let audit: (Option<String>, i64, i64) = sqlx::query_as(
        "SELECT actor_id, CAST(JSON_EXTRACT(after_state, '$.role_grants') AS SIGNED),
                JSON_LENGTH(after_state, '$.permissions')
           FROM access_audit WHERE action = 'seed' ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&s.pool)
    .await
    .unwrap();
    let written = count(&s, "SELECT COUNT(*) FROM role_grant").await;
    let catalogue = i64::try_from(Permission::ALL.len()).unwrap();
    assert_eq!(audit, (Some(SYSTEM.to_owned()), written, catalogue), "stamped, counted, every permission named");
    let stamps = count(&s, &format!("SELECT COUNT(*) FROM role_grant WHERE created_by = '{SYSTEM}'")).await;
    assert_eq!(stamps, written);

    let again = run(Command::RolesSeed { dry_run: false }, &s.core).await.unwrap_err().to_string();
    assert!(again.starts_with("role_grant already holds "), "{again}");

    let quiet = seed::compare(&mut s.pool.acquire().await.unwrap()).await.unwrap().is_empty();
    let check = run(Command::RolesCheck, &s.core).await;
    if quiet {
        assert!(check.unwrap().ends_with("the grant tables equal the code\n"));
    }
    sqlx::query("DELETE FROM role_grant WHERE role_id = ? AND permission = 'voucher.view'")
        .bind(admins(&s).await)
        .execute(&s.pool)
        .await
        .unwrap();
    let missing = run(Command::RolesCheck, &s.core).await.unwrap_err().to_string();
    assert!(missing.contains("missing: Admins holds voucher.view (everywhere) in the code\n"), "{missing}");
    assert!(missing.ends_with("the grant tables differ from the code\n"), "{missing}");
    empty(&s).await;
    s.finish().await;
}

#[tokio::test]
async fn the_seed_skips_roles_deleted_since_its_read() {
    let Some(s) = Access::start(&[]).await else { return };
    empty(&s).await;
    let ((_, kept_code), (_, gone_code)) = (s.ig().await, s.ig().await);
    let kept = s.role(&format!("{kept_code} IGLead"), "none").await;
    let gone = s.role(&format!("{gone_code} IGLead"), "none").await;
    let inputs = seed::read(&mut s.pool.acquire().await.unwrap()).await.unwrap();
    let plan = seed::plan(&inputs);
    let planned: BTreeSet<&String> = plan.grants.roles.keys().map(|(role, _)| role).collect();
    assert!(planned.contains(&gone) && planned.contains(&kept));
    sqlx::query("DELETE FROM role WHERE id = ?").bind(&gone).execute(&s.pool).await.unwrap();

    let applied = seed::apply(&s.pool, &plan, None).await.unwrap().unwrap();
    assert_eq!(rule(&s, &kept, "ig.edit").await.as_deref(), Some("assigned"));
    assert_eq!(count(&s, &format!("SELECT COUNT(*) FROM role_grant WHERE role_id = '{gone}'")).await, 0);
    let written = usize::try_from(count(&s, "SELECT COUNT(*) FROM role_grant").await).unwrap();
    assert_eq!(applied.role_grants, written, "the count leaves the deleted role out");
    empty(&s).await;
    s.finish().await;
}

#[tokio::test]
async fn an_unknown_system_account_stamps_nobody() {
    let unknown = "00000000-0000-4000-8000-00000000dead";
    let Some(s) = Access::start(&[("SYSTEM_ADMIN_ID", unknown)]).await else { return };
    empty(&s).await;
    run(Command::RolesSeed { dry_run: false }, &s.core).await.unwrap();
    assert_eq!(count(&s, "SELECT COUNT(*) FROM role_grant WHERE created_by IS NOT NULL").await, 0);
    let actor: Option<String> =
        sqlx::query_scalar("SELECT actor_id FROM access_audit WHERE action = 'seed' ORDER BY created_at DESC LIMIT 1")
            .fetch_one(&s.pool)
            .await
            .unwrap();
    assert_eq!(actor, None);
    empty(&s).await;
    s.finish().await;
}

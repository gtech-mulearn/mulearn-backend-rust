//! The seed's reads and writes: [`read`] gathers the [`Inputs`], [`apply`]
//! writes a [`Seed`] in one transaction, and [`compare`] lists where the
//! grant tables differ from the code.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use sqlx::{MySqlConnection, MySqlPool};

use super::{CodeGrants, Inputs, RoleRow, Seed, code_grants};
use crate::permission::audit::{AuditEntry, record};
use crate::permission::{Permission, ScopeRule};
use crate::sql::{fetch_in, marks};

/// Rows per multi-row insert.
const CHUNK: usize = 200;

/// Reads what the seed needs.
///
/// # Errors
/// A failed read.
pub async fn read(conn: &mut MySqlConnection) -> sqlx::Result<Inputs> {
    let roles: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT id, title, role_key FROM role ORDER BY title, id").fetch_all(&mut *conn).await?;
    let dynamic_roles = sqlx::query_as("SELECT type, role FROM dynamic_role ORDER BY id").fetch_all(&mut *conn).await?;
    let dynamic_users =
        sqlx::query_as("SELECT type, user_id FROM dynamic_user ORDER BY id").fetch_all(&mut *conn).await?;
    let unscoped_links = sqlx::query_as("SELECT id, role_id FROM user_role_link WHERE ig_id IS NULL ORDER BY id")
        .fetch_all(&mut *conn)
        .await?;
    let igs = sqlx::query_as("SELECT id, code FROM interest_group ORDER BY id").fetch_all(&mut *conn).await?;
    let roles = roles.into_iter().map(|(id, title, key)| RoleRow { id, title, key }).collect();
    Ok(Inputs { roles, dynamic_roles, dynamic_users, unscoped_links, igs })
}

/// What [`apply`] wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Applied {
    /// Roles given a key, kind, scope and lock.
    pub roles: usize,
    /// Links given their interest group.
    pub links: usize,
    /// Role grants written.
    pub role_grants: usize,
    /// Direct grants written.
    pub user_grants: usize,
}

/// Writes `seed` in one transaction with one audit row (the counts, and the
/// permission names it covered, which a later sync leaves alone), unless grants exist
/// already: the seed is a first fill, and running it again would bring back
/// grants an Admin has since removed. `Ok(Err(n))` names the role grants found.
///
/// The roles and people it grants to are locked against deletion first, and
/// grants to any deleted since [`read`] are skipped, so a delete while the
/// seed runs cannot fail it on a foreign key.
///
/// # Errors
/// A failed read or write; nothing is written then.
pub async fn apply(pool: &MySqlPool, seed: &Seed, actor: Option<&str>) -> sqlx::Result<Result<Applied, i64>> {
    let mut tx = pool.begin().await?;
    let existing: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM role_grant FOR UPDATE").fetch_one(&mut *tx).await?;
    if existing > 0 {
        return Ok(Err(existing));
    }
    let role_ids = seed.grants.roles.keys().map(|(role, _)| role).collect();
    let roles = live(&mut tx, "SELECT id FROM role WHERE id IN ({ids}) FOR SHARE", role_ids).await?;
    let user_ids = seed.grants.users.keys().map(|(user, _)| user).collect();
    let users = live(&mut tx, "SELECT id FROM user WHERE id IN ({ids}) FOR SHARE", user_ids).await?;
    let mut applied = Applied::default();
    for fill in &seed.roles {
        applied.roles += sqlx::query(
            "UPDATE role SET role_key = ?, kind = ?, scope_kind = ?, is_locked = ? WHERE id = ? AND role_key IS NULL",
        )
        .bind(&fill.key)
        .bind(fill.kind.name())
        .bind(fill.scope.name())
        .bind(fill.locked)
        .bind(&fill.id)
        .execute(&mut *tx)
        .await?
        .rows_affected() as usize;
    }
    for (link, ig) in &seed.link_igs {
        applied.links += sqlx::query("UPDATE user_role_link SET ig_id = ? WHERE id = ? AND ig_id IS NULL")
            .bind(ig)
            .bind(link)
            .execute(&mut *tx)
            .await?
            .rows_affected() as usize;
    }
    applied.role_grants = insert_role_grants(&mut tx, &seed.grants, &roles, actor).await?;
    applied.user_grants = insert_user_grants(&mut tx, &seed.grants, &users, actor).await?;
    let after = json!({
        "roles": applied.roles, "links": applied.links,
        "role_grants": applied.role_grants, "user_grants": applied.user_grants,
        "unread_capabilities": seed.grants.unread,
        "permissions": Permission::ALL.iter().map(|p| p.name()).collect::<Vec<_>>(),
    });
    record(&mut tx, &AuditEntry { actor, action: "seed", after: Some(after), ..AuditEntry::default() }).await?;
    tx.commit().await?;
    Ok(Ok(applied))
}

/// The ids among `ids` that `sql` (a `FOR SHARE` read with an [`IDS`](crate::sql::IDS)
/// list) still finds, locked until the transaction ends.
async fn live(conn: &mut MySqlConnection, sql: &str, ids: BTreeSet<&String>) -> sqlx::Result<BTreeSet<String>> {
    let ids: Vec<&String> = ids.into_iter().collect();
    let rows: Vec<(String,)> = fetch_in(&mut *conn, sql, &[], &ids).await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

async fn insert_role_grants(
    conn: &mut MySqlConnection,
    grants: &CodeGrants,
    live: &BTreeSet<String>,
    actor: Option<&str>,
) -> sqlx::Result<usize> {
    let rows: Vec<(&String, Permission, ScopeRule)> =
        grants.roles.iter().filter(|((r, _), _)| live.contains(r)).map(|((r, p), rule)| (r, *p, *rule)).collect();
    for chunk in rows.chunks(CHUNK) {
        let sql = format!(
            "INSERT INTO role_grant (id, role_id, permission, scope_rule, created_by, created_at) VALUES {}",
            vec![format!("({}, UTC_TIMESTAMP())", marks(5)); chunk.len()].join(", ")
        );
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
        for (role_id, permission, rule) in chunk {
            q = q
                .bind(uuid::Uuid::new_v4().to_string())
                .bind(*role_id)
                .bind(permission.name())
                .bind(rule.name())
                .bind(actor);
        }
        q.execute(&mut *conn).await?;
    }
    Ok(rows.len())
}

async fn insert_user_grants(
    conn: &mut MySqlConnection,
    grants: &CodeGrants,
    live: &BTreeSet<String>,
    actor: Option<&str>,
) -> sqlx::Result<usize> {
    let rows: Vec<(&String, Permission, String)> = grants
        .users
        .iter()
        .filter(|((u, _), _)| live.contains(u))
        .map(|((u, p), kind)| (u, *p, format!("Migrated from the {kind} capability")))
        .collect();
    for chunk in rows.chunks(CHUNK) {
        let sql = format!(
            "INSERT INTO user_grant (id, user_id, permission, scope_rule, reason, created_by, created_at) VALUES {}",
            vec![format!("({}, 'everywhere', ?, ?, UTC_TIMESTAMP())", marks(3)); chunk.len()].join(", ")
        );
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
        for (user_id, permission, reason) in chunk {
            q = q
                .bind(uuid::Uuid::new_v4().to_string())
                .bind(*user_id)
                .bind(permission.name())
                .bind(reason)
                .bind(actor);
        }
        q.execute(&mut *conn).await?;
    }
    Ok(rows.len())
}

/// Where the grant tables differ from the code table and capability rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Differences {
    /// Role grants the code gives that the table lacks or scopes otherwise:
    /// (role id, permission name) and the code's rule.
    pub roles_missing: BTreeMap<(String, String), String>,
    /// Role grants in the table the code does not give, or gives with
    /// another rule: (role id, permission name) and the table's rule.
    pub roles_extra: BTreeMap<(String, String), String>,
    /// Direct grants the code gives that the table lacks: (user id, permission name).
    pub users_missing: Vec<(String, String)>,
    /// Unexpired, unscoped direct grants the code does not give.
    pub users_extra: Vec<(String, String)>,
}

impl Differences {
    /// Whether the tables equal the code.
    pub fn is_empty(&self) -> bool {
        self.roles_missing.is_empty()
            && self.roles_extra.is_empty()
            && self.users_missing.is_empty()
            && self.users_extra.is_empty()
    }
}

/// Compares the grant tables with what the code gives today.
///
/// # Errors
/// A failed read.
pub async fn compare(conn: &mut MySqlConnection) -> sqlx::Result<Differences> {
    let inputs = read(&mut *conn).await?;
    let code = code_grants(&inputs.roles, &inputs.dynamic_roles, &inputs.dynamic_users);
    let roles: Vec<(String, String, String)> =
        sqlx::query_as("SELECT role_id, permission, scope_rule FROM role_grant").fetch_all(&mut *conn).await?;
    let users: Vec<(String, String)> = sqlx::query_as(
        "SELECT user_id, permission FROM user_grant \
         WHERE scope_rule = 'everywhere' AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP())",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(differences(&code, roles, users))
}

/// The differences between the code's grants and the table rows.
pub fn differences(
    code: &CodeGrants,
    roles: Vec<(String, String, String)>,
    users: Vec<(String, String)>,
) -> Differences {
    let wanted: BTreeMap<(String, String), String> =
        code.roles.iter().map(|((r, p), rule)| ((r.clone(), p.name().to_owned()), rule.name().to_owned())).collect();
    let stored: BTreeMap<(String, String), String> = roles.into_iter().map(|(r, p, rule)| ((r, p), rule)).collect();
    let mut out = Differences::default();
    for (key, rule) in &wanted {
        if stored.get(key) != Some(rule) {
            out.roles_missing.insert(key.clone(), rule.clone());
        }
    }
    for (key, rule) in &stored {
        if wanted.get(key) != Some(rule) {
            out.roles_extra.insert(key.clone(), rule.clone());
        }
    }
    let wanted_users: Vec<(String, String)> =
        code.users.keys().map(|(u, p)| (u.clone(), p.name().to_owned())).collect();
    out.users_missing = wanted_users.iter().filter(|w| !users.contains(w)).cloned().collect();
    out.users_extra = users.into_iter().filter(|u| !wanted_users.contains(u)).collect();
    out
}

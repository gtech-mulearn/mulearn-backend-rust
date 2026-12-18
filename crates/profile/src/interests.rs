//! `ig-edit/`: the caller's learner interest groups (GET) and replacing them (PATCH).
//!
//! A PATCH replaces every learner link (mentor, lead and moderator links
//! stay), starts new groups at level 1, keeps the IG-named roles in step
//! with the groups, and then bumps Django's cached IG-list version so the
//! member counts Django serves are rebuilt. Django ran this as many separate
//! statements; here it is one transaction.

use std::collections::BTreeSet;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::form::{Body, Errors, REQUIRED, uuid_field};
use platform::{ApiError, ApiResult, envelope};
use serde_json::{Map, Value, json};
use sqlx::{MySql, MySqlPool, Transaction};

use crate::ProfileState;
use crate::users;

/// Django's cache key for the IG-list version (django-redis key format).
pub const IG_LIST_VERSION_KEY: &str = ":1:ig:list:version";

/// `GET ig-edit/`: `[{id, name}]` of the caller's active learner groups.
pub async fn list(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT ig.id, ig.name FROM interest_group ig
         WHERE EXISTS (SELECT 1 FROM user_ig_link l WHERE l.ig_id = ig.id AND l.user_id = ?
                       AND l.is_active = 1 AND l.assignment_type = 'LEARNER')
         ORDER BY ig.name, ig.id",
    )
    .bind(user.id())
    .fetch_all(&st.core.pool)
    .await?;
    let out: Vec<Value> = rows.into_iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
    Ok(envelope::ok(&out))
}

fn field_error(msg: impl Into<String>) -> ApiError {
    let mut e = Errors::default();
    e.add("interest_group", msg);
    e.into_response_error()
}

/// Parses `interest_group` into canonical ids; DRF's list and UUID errors.
fn parse_ids(body: &Body) -> Result<Vec<String>, ApiError> {
    let items = match body.list("interest_group") {
        None => return Err(field_error(REQUIRED)),
        Some(Err(m)) => return Err(field_error(m)),
        Some(Ok(items)) => items,
    };
    let mut ids = Vec::with_capacity(items.len());
    let mut child = Map::new();
    for (i, item) in items.iter().enumerate() {
        match uuid_field(item) {
            Ok(id) => ids.push(id),
            Err(m) => {
                child.insert(i.to_string(), json!([m]));
            }
        }
    }
    if !child.is_empty() {
        let mut e = Map::new();
        e.insert("interest_group".into(), Value::Object(child));
        return Err(ApiError::bad_response(Value::Object(e)));
    }
    Ok(ids)
}

async fn check_ids(pool: &MySqlPool, user_id: &str, ids: &[String]) -> ApiResult<()> {
    let max = users::max_interest_groups(users::level_order(pool, user_id).await?);
    if ids.len() > usize::from(max) {
        return Err(field_error(format!("Cannot select more than {max} interest groups")));
    }
    let unique: BTreeSet<&String> = ids.iter().collect();
    if unique.len() != ids.len() {
        return Err(field_error("Duplicate interest groups are not allowed"));
    }
    if !ids.is_empty() {
        let marks = vec!["?"; ids.len()].join(", ");
        let mut q = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM interest_group WHERE id IN ({marks})"
        )));
        for id in ids {
            q = q.bind(id);
        }
        if q.fetch_one(pool).await? != ids.len() as i64 {
            return Err(field_error("One or more interest groups are invalid"));
        }
    }
    Ok(())
}

async fn ig_ids(tx: &mut Transaction<'_, MySql>, user_id: &str) -> sqlx::Result<BTreeSet<String>> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT DISTINCT ig_id FROM user_ig_link WHERE user_id = ?")
        .bind(user_id)
        .fetch_all(&mut **tx)
        .await?;
    Ok(ids.into_iter().collect())
}

/// The fixed role titles (`RoleType` in Django's `utils/types.py`). None of
/// them is ever an interest-group member label.
const FIXED_ROLE_TITLES: [&str; 24] = [
    "Admins",
    "Fellow",
    "Associate",
    "Tech Team",
    "Comic Admin",
    "Discord Moderator",
    "Appraiser",
    "Bot Dev",
    "Ex Official",
    "Campus Activation Team",
    "Zonal Campus Lead",
    "District Campus Lead",
    "Campus Lead",
    "Lead Enabler",
    "Enabler",
    "IG Lead",
    "Mentor",
    "Company",
    "Intern",
    "Intern Lead",
    "Mulearner",
    "Student",
    "Pre Member",
    "Suspended",
];

/// Ids of the member-label roles of the given interest groups (first per name).
///
/// A member label is the role Django creates with an interest group: titled
/// like the group, described "<name> Interest Group Member", not an execom
/// role, and not one of the fixed titles (B23). The title comparison uses the
/// column's collation, as Django's lookup does.
async fn ig_roles(tx: &mut Transaction<'_, MySql>, igs: &BTreeSet<String>) -> sqlx::Result<BTreeSet<String>> {
    if igs.is_empty() {
        return Ok(BTreeSet::new());
    }
    let marks = vec!["?"; igs.len()].join(", ");
    let fixed = vec!["?"; FIXED_ROLE_TITLES.len()].join(", ");
    let mut q = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(format!(
        "SELECT (SELECT r.id FROM role r
                 WHERE r.title = ig.name AND r.is_execom_role = 0
                   AND r.description LIKE '% Interest Group Member' AND r.title NOT IN ({fixed})
                 ORDER BY r.id LIMIT 1) AS role_id
         FROM interest_group ig WHERE ig.id IN ({marks}) HAVING role_id IS NOT NULL"
    )));
    for title in FIXED_ROLE_TITLES {
        q = q.bind(title);
    }
    for ig in igs {
        q = q.bind(ig);
    }
    Ok(q.fetch_all(&mut **tx).await?.into_iter().collect())
}

async fn replace(pool: &MySqlPool, user_id: &str, ids: &[String]) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    users::lock(&mut tx, user_id).await?;
    let old = ig_ids(&mut tx, user_id).await?;
    sqlx::query("DELETE FROM user_ig_link WHERE user_id = ? AND assignment_type = 'LEARNER'")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    for ig in ids {
        sqlx::query(
            "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active)
             VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), 'LEARNER', 1)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(user_id)
        .bind(ig)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    }
    let level_1: Option<String> = sqlx::query_scalar("SELECT id FROM level WHERE level_order = 1 ORDER BY id LIMIT 1")
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(level) = level_1 {
        for ig in ids {
            sqlx::query(
                "INSERT INTO user_ig_lvl_link (id, user_id, ig_id, level_id, updated_by, updated_at, created_by, created_at)
                 SELECT ?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP() FROM DUAL
                 WHERE NOT EXISTS (SELECT 1 FROM user_ig_lvl_link WHERE user_id = ? AND ig_id = ?)",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(user_id)
            .bind(ig)
            .bind(&level)
            .bind(user_id)
            .bind(user_id)
            .bind(user_id)
            .bind(ig)
            .execute(&mut *tx)
            .await?;
        }
    }
    let new = ig_ids(&mut tx, user_id).await?;
    let (old_roles, new_roles) = (ig_roles(&mut tx, &old).await?, ig_roles(&mut tx, &new).await?);
    for role in old_roles.difference(&new_roles) {
        sqlx::query("DELETE FROM user_role_link WHERE user_id = ? AND role_id = ?")
            .bind(user_id)
            .bind(role)
            .execute(&mut *tx)
            .await?;
    }
    for role in &new_roles {
        sqlx::query(
            "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary)
             SELECT ?, ?, ?, 1, ?, UTC_TIMESTAMP(), 1, 0 FROM DUAL
             WHERE NOT EXISTS (SELECT 1 FROM user_role_link WHERE user_id = ? AND role_id = ?)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(user_id)
        .bind(role)
        .bind(user_id)
        .bind(user_id)
        .bind(role)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Bumps Django's IG-list version if it exists (a missing version already
/// makes Django rebuild). Best effort, as in Django.
async fn bump_ig_list_version(st: &ProfileState) {
    const BUMP: &str = "if redis.call('EXISTS', KEYS[1]) == 1 then return redis.call('INCR', KEYS[1]) end return 0";
    let Some(mut conn) = st.core.django_cache.clone() else { return };
    let res: redis::RedisResult<i64> =
        redis::cmd("EVAL").arg(BUMP).arg(1).arg(IG_LIST_VERSION_KEY).query_async(&mut conn).await;
    if let Err(e) = res {
        tracing::warn!(error = %e, "could not bump Django's IG list version");
    }
}

/// `PATCH ig-edit/`: replaces the caller's learner interest groups.
pub async fn edit(
    State(st): State<ProfileState>,
    user: AuthUser,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &body)?;
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let ids = parse_ids(&body)?;
    let pool = &st.core.pool;
    check_ids(pool, user.id(), &ids).await?;
    replace(pool, user.id(), &ids).await?;
    // The member labels are role links: Django's role cache must see them
    // now, as its UserRoleLink signals would make it.
    st.core.permissions.invalidate(user.id()).await;
    bump_ig_list_version(&st).await;
    st.core.webhooks.general_update("user", "update", &[user.id()]);
    Ok(envelope::ok_message("Interest Group edited successfully"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: &Value) -> Body {
        Body::from_json(v.as_object().unwrap().clone())
    }

    #[test]
    fn id_list_errors_match_drf() {
        assert!(parse_ids(&body(&json!({}))).is_err());
        assert!(parse_ids(&body(&json!({"interest_group": "x"}))).is_err());
        let ok = parse_ids(&body(&json!({"interest_group": ["6F1C2D3E00004000800000000000000A"]}))).unwrap();
        assert_eq!(ok, vec!["6f1c2d3e-0000-4000-8000-00000000000a"]);
        assert!(parse_ids(&body(&json!({"interest_group": ["bad", 1]}))).is_err());
        assert_eq!(parse_ids(&body(&json!({"interest_group": []}))).unwrap(), Vec::<String>::new());
    }
}

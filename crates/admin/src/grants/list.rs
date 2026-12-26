//! `GET` of `DynamicRoleAPI` and `DynamicUserAPI`
//! (`dynamic_management_view.py`, `DynamicRoleListSerializer`,
//! `DynamicUserListSerializer`): one row per type that has a grant, paged
//! as `CommonUtils.get_paginated_queryset` pages it, each with the grants of
//! that type.
//!
//! Django read the grants once per listed type; here one query loads the
//! grants of every type on the page (W5-DYN-6), ordered by role title or
//! full name, then the grant id (W5-DYN-7). The user list keeps suspended
//! accounts, as Django did.

use std::collections::HashMap;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::bind_args;
use platform::envelope::ApiResult;
use platform::pagination::{PageQuery, Pagination, SortMap, page_window, query_last, sort_by};
use platform::permission::Permission;
use platform::search::fold;
use platform::sql::{Arg, Where, fetch_in};
use serde_json::{Map, Value, json};
use sqlx::{AssertSqlSafe, MySqlPool};

use crate::AdminState;

/// What a grouped list reads: `values('type').annotate(<min>)` over a grant
/// table joined to the role or account it names.
#[derive(Debug, Clone, Copy)]
pub struct Groups {
    /// `FROM` with the join.
    pub from: &'static str,
    /// The annotation, with its alias.
    pub min: &'static str,
    /// `search_fields`.
    pub search: &'static [&'static str],
    /// `sort_fields`.
    pub sort: SortMap,
}

/// `DynamicRoleAPI.get`.
pub const ROLE_GROUPS: Groups = Groups {
    from: "FROM dynamic_role d JOIN role r ON r.id = d.role",
    min: "MIN(r.title) AS role_title",
    search: &["d.type", "r.title"],
    sort: SortMap(&[("type", &["d.type"]), ("role", &["role_title", "d.type"])]),
};

/// `DynamicUserAPI.get`.
pub const USER_GROUPS: Groups = Groups {
    from: "FROM dynamic_user d JOIN `user` u ON u.id = d.user_id",
    min: "MIN(u.full_name) AS user_name",
    search: &["d.type", "u.full_name"],
    sort: SortMap(&[("type", &["d.type"]), ("user", &["user_name", "d.type"])]),
};

impl Groups {
    /// The `ORDER BY` list for `raw`'s `sortBy`: a sort field without a
    /// tiebreak (the type is unique per row), else `order_by('type')`.
    ///
    /// ```
    /// use admin::grants::list::{ROLE_GROUPS, USER_GROUPS};
    /// assert_eq!(ROLE_GROUPS.order(Some("sortBy=-role")), "role_title DESC, d.type DESC");
    /// assert_eq!(USER_GROUPS.order(Some("sortBy=user")), "user_name ASC, d.type ASC");
    /// assert_eq!(ROLE_GROUPS.order(Some("sortBy=created_at")), "d.type ASC");
    /// assert_eq!(USER_GROUPS.order(None), "d.type ASC");
    /// ```
    pub fn order(&self, raw: Option<&str>) -> String {
        self.sort.order_by(sort_by(raw).as_deref(), None).unwrap_or_else(|| "d.type ASC".to_owned())
    }

    /// The types on the requested page and the pagination object: one count
    /// and one page query.
    async fn page(
        &self,
        pool: &MySqlPool,
        raw: Option<&str>,
        filter: &Where,
    ) -> sqlx::Result<(Vec<String>, Pagination)> {
        let sql = format!("SELECT COUNT(DISTINCT d.type) {} WHERE {}", self.from, filter.sql());
        let count: i64 = bind_args!(sqlx::query_scalar(AssertSqlSafe(sql)), filter.args()).fetch_one(pool).await?;
        let (range, pagination) = page_window(usize::try_from(count).unwrap_or(0), &PageQuery::parse(raw));
        if range.is_empty() {
            return Ok((Vec::new(), pagination));
        }
        let sql = format!(
            "SELECT d.type, {} {} WHERE {} GROUP BY d.type ORDER BY {} LIMIT ? OFFSET ?",
            self.min,
            self.from,
            filter.sql(),
            self.order(raw)
        );
        let rows: Vec<(String, Option<String>)> = bind_args!(sqlx::query_as(AssertSqlSafe(sql)), filter.args())
            .bind(range.len() as u64)
            .bind(range.start as u64)
            .fetch_all(pool)
            .await?;
        Ok((rows.into_iter().map(|(kind, _)| kind).collect(), pagination))
    }
}

/// `[{"type": t, <key>: [member, ...]}, ...]` in page order. A member
/// belongs to a listed type as Django's `filter(type=obj['type'])` matched
/// it: compared as the column's collation compares ([`fold`]).
///
/// ```
/// use admin::grants::list::grouped;
/// use serde_json::json;
/// let page = vec!["Campus".to_owned(), "Events".to_owned()];
/// let members = vec![("campus".to_owned(), json!(1)), ("Campus".to_owned(), json!(2))];
/// assert_eq!(
///     grouped(&page, members, "roles"),
///     json!([{"type": "Campus", "roles": [1, 2]}, {"type": "Events", "roles": []}])
/// );
/// ```
pub fn grouped(page: &[String], members: Vec<(String, Value)>, key: &str) -> Value {
    let mut by_type: HashMap<String, Vec<Value>> = HashMap::new();
    for (kind, member) in members {
        by_type.entry(fold(&kind)).or_default().push(member);
    }
    let rows = page.iter().map(|kind| {
        let mut row = Map::new();
        row.insert("type".to_owned(), Value::String(kind.clone()));
        row.insert(key.to_owned(), Value::Array(by_type.remove(&fold(kind)).unwrap_or_default()));
        Value::Object(row)
    });
    Value::Array(rows.collect())
}

/// `DynamicRoleAPI.get`: `{type, roles: [{id, role}]}` per type.
pub async fn roles(State(st): State<AdminState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CapabilityManage).await?;
    let raw = raw.as_deref();
    let mut filter = Where::default();
    filter.search(ROLE_GROUPS.search, PageQuery::parse(raw).search.as_deref());
    let (page, pagination) = ROLE_GROUPS.page(&st.core.pool, raw, &filter).await?;
    let rows: Vec<(String, String, String)> = fetch_in(
        &st.core.pool,
        "SELECT d.type, d.id, r.title FROM dynamic_role d JOIN role r ON r.id = d.role \
         WHERE d.type IN ({ids}) ORDER BY r.title, d.id",
        &[],
        &page,
    )
    .await?;
    let members = rows.into_iter().map(|(kind, id, title)| (kind, json!({"id": id, "role": title}))).collect();
    Ok(platform::paged::respond(&grouped(&page, members, "roles"), &pagination))
}

/// One row of a user list's members query.
#[derive(sqlx::FromRow)]
struct Member {
    #[sqlx(rename = "type")]
    kind: String,
    id: String,
    user_id: String,
    full_name: String,
    muid: String,
    email: String,
}

/// `DynamicUserAPI.get`: `{type, users: [{dynamic_user_id, user_id,
/// full_name, muid, email}]}` per type; `?type=` keeps one type.
pub async fn users(State(st): State<AdminState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CapabilityManage).await?;
    let raw = raw.as_deref();
    let mut filter = Where::default();
    if let Some(kind) = query_last(raw, "type").filter(|k| !k.is_empty()) {
        filter.and("d.type = ?", [Arg::Str(kind)]);
    }
    filter.search(USER_GROUPS.search, PageQuery::parse(raw).search.as_deref());
    let (page, pagination) = USER_GROUPS.page(&st.core.pool, raw, &filter).await?;
    let rows: Vec<Member> = fetch_in(
        &st.core.pool,
        "SELECT d.type, d.id, u.id AS user_id, u.full_name, u.muid, u.email \
         FROM dynamic_user d JOIN `user` u ON u.id = d.user_id \
         WHERE d.type IN ({ids}) ORDER BY u.full_name, d.id",
        &[],
        &page,
    )
    .await?;
    let members = rows
        .into_iter()
        .map(|m| {
            let member = json!({
                "dynamic_user_id": m.id,
                "user_id": m.user_id,
                "full_name": m.full_name,
                "muid": m.muid,
                "email": m.email,
            });
            (m.kind, member)
        })
        .collect();
    Ok(platform::paged::respond(&grouped(&page, members, "users"), &pagination))
}

//! The skill reads: the list (`SkillListAPI`), the dropdown
//! (`SkillDropdownAPI`), one skill with its task count (`SkillDetailAPI.get`)
//! and its tasks (`SkillTasksAPI`). All need a login, as Django's.
//!
//! The list keeps Django's own query parameters and answer, `{skills,
//! pagination: {totalRecords, currentPage, perPage, totalPages}}`
//! (W4-CAT-9): `sortBy` takes only [`SORT`]'s keys (anything else sorts by
//! name), `perPage` is 1 to 1000 and a bad number is the default, as in
//! every paged list.

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::bind_args;
use platform::envelope::{self, ApiError, ApiResult};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::Where;
use serde::Serialize;
use serde_json::json;

use super::{Item, Skill, UNKNOWN, columns, item};
use crate::CatalogState;
use crate::lists::Dropdown;

/// The keys `sortBy` may name (W4-CAT-9).
pub const SORT: SortMap = SortMap(&[
    ("name", &["s.name"]),
    ("code", &["s.code"]),
    ("created_at", &["s.created_at"]),
    ("updated_at", &["s.updated_at"]),
    ("is_active", &["s.is_active"]),
]);

/// The list's `ORDER BY`: `sortBy` (default `name`) without a leading `-`,
/// descending when it has one or `isAsc` is anything but `true` (any
/// case); an unknown key sorts by name. Ties go by id.
///
/// ```
/// use catalog::skills::read::order;
/// assert_eq!(order(None), "s.name ASC, s.id ASC");
/// assert_eq!(order(Some("sortBy=code&isAsc=FALSE")), "s.code DESC, s.id ASC");
/// assert_eq!(order(Some("sortBy=-created_at")), "s.created_at DESC, s.id ASC");
/// assert_eq!(order(Some("sortBy=created_by__email&isAsc=false")), "s.name DESC, s.id ASC");
/// assert_eq!(order(Some("sortBy=&isAsc=1")), "s.name DESC, s.id ASC");
/// ```
pub fn order(raw: Option<&str>) -> String {
    let asked = query_last(raw, "sortBy").filter(|s| !s.is_empty()).unwrap_or_else(|| "name".to_owned());
    let ascending = query_last(raw, "isAsc").is_none_or(|v| v.to_lowercase() == "true");
    let key = asked.strip_prefix('-').unwrap_or(&asked);
    let descending = !ascending || asked.starts_with('-');
    let key = if SORT.0.iter().any(|(k, _)| *k == key) { key } else { "name" };
    let sort_by = if descending { format!("-{key}") } else { key.to_owned() };
    SORT.order_by(Some(&sort_by), Some("s.id")).unwrap_or_else(|| "s.name ASC, s.id ASC".to_owned())
}

/// The list's own `pagination` object.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Pages {
    /// Rows across every page.
    #[serde(rename = "totalRecords")]
    pub total_records: i64,
    /// The page asked for (1 at least), past the end too.
    #[serde(rename = "currentPage")]
    pub current_page: u64,
    /// Rows per page.
    #[serde(rename = "perPage")]
    pub per_page: usize,
    /// Pages, 0 when there is no row.
    #[serde(rename = "totalPages")]
    pub total_pages: i64,
}

/// The pages of `total` rows at `q`'s page size, and the first row's offset.
///
/// ```
/// use catalog::skills::read::pages;
/// use platform::pagination::PageQuery;
/// let (p, offset) = pages(21, &PageQuery::parse(Some("pageIndex=3&perPage=10")));
/// assert_eq!((p.total_pages, p.current_page, offset), (3, 3, 20));
/// assert_eq!(pages(0, &PageQuery::parse(None)).0.total_pages, 0);
/// assert_eq!(pages(5, &PageQuery::parse(Some("perPage=0"))).0.per_page, 1);
/// ```
pub fn pages(total: i64, q: &PageQuery) -> (Pages, u64) {
    let per = i64::try_from(q.per_page).unwrap_or(i64::MAX);
    let offset = (q.page - 1).saturating_mul(q.per_page as u64);
    let p = Pages {
        total_records: total,
        current_page: q.page,
        per_page: q.per_page,
        total_pages: (total + per - 1) / per,
    };
    (p, offset)
}

/// `GET dashboard/skill/`: `search` (the name), `activeOnly=true`, the
/// sort of [`order`] and Django's page parameters.
pub async fn list(State(st): State<CatalogState>, _user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let mut w = Where::default();
    if query_last(raw, "activeOnly").is_some_and(|v| v.to_lowercase() == "true") {
        w.and("s.is_active = 1", []);
    }
    w.search(&["s.name"], query_last(raw, "search").filter(|s| !s.is_empty()).as_deref());
    let (filter, args) = (w.sql(), w.args());
    let pool = &st.core.pool;
    let sql = format!("SELECT COUNT(*) FROM skill s WHERE {filter}");
    let total: i64 = bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), args).fetch_one(pool).await?;
    let (pagination, offset) = pages(total, &PageQuery::parse(raw));
    let rows: Vec<Skill> = if offset < u64::try_from(total).unwrap_or(0) {
        let sql = format!(
            concat!("SELECT ", columns!(), " FROM skill s WHERE {} ORDER BY {} LIMIT ? OFFSET ?"),
            filter,
            order(raw)
        );
        let page = bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), args);
        page.bind(pagination.per_page as u64).bind(offset).fetch_all(pool).await?
    } else {
        Vec::new()
    };
    let skills: Vec<Item<'_>> = rows.iter().map(item).collect();
    Ok(envelope::ok(&json!({"skills": skills, "pagination": pagination})))
}

/// `GET dashboard/skill/dropdown/`: `[{id, name, code}]` of the active
/// skills, kept 60 s.
pub async fn dropdown(State(st): State<CatalogState>, _user: AuthUser) -> ApiResult<Response> {
    crate::lists::dropdown(&st, Dropdown::Skills).await
}

/// `GET dashboard/skill/{skill_id}/`: the skill and how many tasks it tags.
pub async fn one(State(st): State<CatalogState>, _user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    #[derive(sqlx::FromRow)]
    struct Counted {
        #[sqlx(flatten)]
        skill: Skill,
        task_count: i64,
    }
    let sql = concat!(
        "SELECT ",
        columns!(),
        ", (SELECT COUNT(*) FROM task_skill_link k WHERE k.skill_id = s.id) AS task_count FROM skill s WHERE s.id = ?"
    );
    let found: Option<Counted> = sqlx::query_as(sql).bind(&id).fetch_optional(&st.core.pool).await?;
    let found = found.ok_or_else(|| ApiError::NotFoundText(UNKNOWN.to_owned()))?;
    Ok(envelope::ok(&Item { skill: &found.skill, task_count: Some(found.task_count) }))
}

/// A task a skill tags: `{id, title, hashtag, karma, active}`.
#[derive(Debug, Serialize, sqlx::FromRow)]
struct Tagged {
    id: String,
    title: String,
    hashtag: String,
    karma: Option<i32>,
    active: bool,
}

/// `GET dashboard/skill/{skill_id}/tasks/`: `{skill, tasks, task_count}`,
/// the tasks by title, then id (Django left them unordered). Deleted tasks
/// are listed too, as Django's: their links still name the skill.
pub async fn tasks(State(st): State<CatalogState>, _user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let found: Option<Skill> = sqlx::query_as(concat!("SELECT ", columns!(), " FROM skill s WHERE s.id = ?"))
        .bind(&id)
        .fetch_optional(pool)
        .await?;
    let skill = found.ok_or_else(|| ApiError::NotFoundText(UNKNOWN.to_owned()))?;
    let tasks: Vec<Tagged> = sqlx::query_as(
        "SELECT t.id, t.title, t.hashtag, t.karma, t.active
           FROM task_skill_link k JOIN task_list t ON t.id = k.task_id
          WHERE k.skill_id = ? ORDER BY t.title, t.id",
    )
    .bind(&skill.id)
    .fetch_all(pool)
    .await?;
    let count = tasks.len();
    Ok(envelope::ok(&json!({"skill": item(&skill), "tasks": tasks, "task_count": count})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_past_the_end_keeps_its_number_and_an_offset_past_the_rows() {
        let (p, offset) = pages(3, &PageQuery::parse(Some("pageIndex=9&perPage=2")));
        assert_eq!(p, Pages { total_records: 3, current_page: 9, per_page: 2, total_pages: 2 });
        assert_eq!(offset, 16);
        let (_, huge) = pages(3, &PageQuery::parse(Some("pageIndex=99999999999999999999&perPage=1000")));
        assert_eq!(huge, u64::MAX, "saturates instead of overflowing");
    }

    #[test]
    fn every_sort_key_is_a_column_and_unknown_keys_sort_by_name() {
        for (key, exprs) in SORT.0 {
            assert_eq!(order(Some(&format!("sortBy={key}"))), format!("{} ASC, s.id ASC", exprs[0]));
        }
        assert_eq!(order(Some("sortBy=--name")), "s.name DESC, s.id ASC");
        assert_eq!(order(Some("isAsc=True")), "s.name ASC, s.id ASC");
    }
}

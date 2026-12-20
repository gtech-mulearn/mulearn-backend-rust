//! Lists of impact projects, newest first: every active group's
//! (`impact-projects/public/`, anyone, `?ig_id=` for one group) and one
//! group's (`{ig_id}/impact-projects/`, login). Search covers the title
//! and description; `sortBy` takes `title`, `created_on` and, for one
//! group, `updated_on` (Django's maps).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::bind_args;
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};

use super::NO_GROUP;
use crate::GroupsState;
use crate::access::IgRoles;
use crate::card::projects::{ProjectRow, SELECT, render};

/// The public list.
const PUBLIC: List<'static> = List {
    count_from: "FROM impact_project p",
    select: SELECT,
    sort: SortMap(&[("title", &["p.title"]), ("created_on", &["p.created_at"])]),
    tiebreak: "p.id",
    default_order: "p.created_at DESC, p.id ASC",
};

/// One group's list.
const OF_GROUP: List<'static> = List {
    sort: SortMap(&[("title", &["p.title"]), ("created_on", &["p.created_at"]), ("updated_on", &["p.updated_at"])]),
    ..PUBLIC
};

/// Projects of active groups only (W2-IGA-58).
const ACTIVE: &str = "p.ig_id IN (SELECT ig.id FROM interest_group ig WHERE ig.status = 'active')";

/// The page `raw` asks for of `list`'s projects matching `w` and the search.
async fn page(st: &GroupsState, list: &List<'_>, raw: Option<&str>, mut w: Where) -> ApiResult<Response> {
    w.search(&["p.title", "p.description"], PageQuery::parse(raw).search.as_deref());
    let page = list.fetch::<ProjectRow>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data = render(&st.core.pool, &st.core.media, &page.rows).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET ig/impact-projects/public/`.
pub async fn public(State(st): State<GroupsState>, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let mut w = Where::default();
    w.and(ACTIVE, []);
    if let Some(ig) = query_last(raw, "ig_id").filter(|v| !v.is_empty()) {
        w.and("p.ig_id = ?", [Arg::Str(ig)]);
    }
    page(&st, &PUBLIC, raw, w).await
}

/// `GET ig/{ig_id}/impact-projects/`: a group the caller sees in the admin
/// list ([`IgRoles::list_filter`]); any other is unknown.
pub async fn list(
    State(st): State<GroupsState>,
    user: AuthUser,
    Path(ig_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let roles = IgRoles::load(&st.core.permissions, user.id()).await?;
    let (visible, args) = roles.list_filter();
    let sql = format!("SELECT ig.id FROM interest_group ig WHERE ig.id = ? AND {visible}");
    let seen: Option<String> = bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(ig_id.clone()), args)
        .fetch_optional(&st.core.pool)
        .await?;
    if seen.is_none() {
        return Err(ApiError::bad(NO_GROUP));
    }
    let mut w = Where::default();
    w.and("p.ig_id = ?", [Arg::Str(ig_id)]);
    page(&st, &OF_GROUP, raw.as_deref(), w).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_sort_by_django_keys_and_newest_first() {
        assert_eq!(PUBLIC.order(None), "p.created_at DESC, p.id ASC");
        assert_eq!(PUBLIC.order(Some("sortBy=-title")), "p.title DESC, p.id ASC");
        assert_eq!(PUBLIC.order(Some("sortBy=updated_on")), "p.created_at DESC, p.id ASC", "public: no updated_on");
        assert_eq!(OF_GROUP.order(Some("sortBy=updated_on")), "p.updated_at ASC, p.id ASC");
        assert_eq!(OF_GROUP.count_from, PUBLIC.count_from);
    }
}

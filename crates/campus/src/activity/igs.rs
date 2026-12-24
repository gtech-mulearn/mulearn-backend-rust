//! `GET igs/` and `GET igs/<ig_id>/members/`: Django's `CampusIGsAPI` and `CampusIGMembersAPI`
//! (`api/dashboard/campus/ig_views.py`, `api/dashboard/ig/services.py`).
//!
//! The groups are those with at least one member of the college ([`Scope::members`]) learning in them, each
//! with that count (`campus_member_count`) and its images; any group status, as in Django. A group's
//! members are the college's members who learn in it, each once (Django listed a member twice for two
//! verified links, W3-CMP-9).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::ig_media;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use serde::Serialize;
use sqlx::FromRow;

use super::people;
use crate::CampusState;
use crate::scope::Scope;
use crate::staff::{self, NoCollege};

/// `sortBy` keys: Django's map, the group id as tiebreak.
pub const SORT: SortMap = SortMap(&[("name", &["ig.name"]), ("member_count", &["c.n"])]);

/// The groups the members term `{members}` (over `user u`) learns in, with their member count `c.n`.
///
/// ```
/// let from = campus::activity::igs::groups_from("u.id IN (SELECT 1)");
/// assert!(from.starts_with("FROM (SELECT l.ig_id, COUNT(DISTINCT l.user_id) AS n FROM user_ig_link l"));
/// assert!(from.ends_with("GROUP BY l.ig_id) c JOIN interest_group ig ON ig.id = c.ig_id"));
/// ```
pub fn groups_from(members: &str) -> String {
    format!(
        "FROM (SELECT l.ig_id, COUNT(DISTINCT l.user_id) AS n FROM user_ig_link l JOIN `user` u ON u.id = l.user_id \
         WHERE l.is_active = 1 AND l.assignment_type = 'LEARNER' AND {members} GROUP BY l.ig_id) c \
         JOIN interest_group ig ON ig.id = c.ig_id"
    )
}

#[derive(Debug, FromRow)]
struct Row {
    id: String,
    name: String,
    code: String,
    n: i64,
}

/// One group as the list answers it (`CampusIGListSerializer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    id: String,
    name: String,
    code: String,
    campus_member_count: i64,
    cover_image: Option<String>,
    icon_image: Option<String>,
}

/// `GET igs/`.
///
/// # Errors
/// The gate's refusal, or a failed query.
pub async fn list(State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let org = staff::read(&st, &user, NoCollege::Context).await?;
    let members = Scope::College(org).members();
    let from = groups_from(&members.sql());
    let select = format!("SELECT ig.id, ig.name, ig.code, c.n {from}");
    let mut w = Where::default();
    w.search(&["ig.name", "ig.code"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let args: Vec<Arg> = members.args().iter().chain(w.args()).cloned().collect();
    let list = List { count_from: &from, select: &select, sort: SORT, tiebreak: "ig.id", default_order: "ig.id" };
    let page = list.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), &args).await?;
    let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
    let images = ig_media::load(&st.core.pool, &st.core.media, &ids).await?;
    let items: Vec<Item> = page
        .rows
        .into_iter()
        .map(|r| {
            let img = images.get(&r.id);
            Item {
                id: r.id,
                name: r.name,
                code: r.code,
                campus_member_count: r.n,
                cover_image: img.cover_image,
                icon_image: img.icon_image,
            }
        })
        .collect();
    Ok(paged::respond(&items, &page.pagination))
}

/// The college's members learning in `ig`, as a term over `user u`.
///
/// ```
/// use campus::activity::igs::learners;
/// let w = learners("org", "g");
/// assert!(w.sql().ends_with("AND u.id IN (SELECT l.user_id FROM user_ig_link l WHERE l.ig_id = ? AND l.is_active = 1 AND l.assignment_type = 'LEARNER')"));
/// ```
pub fn learners(org: &str, ig: &str) -> Where {
    let mut w = Scope::College(org.to_owned()).members();
    w.and(
        "u.id IN (SELECT l.user_id FROM user_ig_link l WHERE l.ig_id = ? AND l.is_active = 1 AND l.assignment_type = 'LEARNER')",
        [Arg::Str(ig.to_owned())],
    );
    w
}

/// `GET igs/<ig_id>/members/`.
///
/// # Errors
/// The gate's refusal, or a failed query.
pub async fn members(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(ig_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let org = staff::read(&st, &user, NoCollege::Context).await?;
    Ok(people(&st.core.pool, raw.as_deref(), learners(&org, &ig_id)).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_member_term_comes_first_then_the_group() {
        let w = learners("org", "g");
        assert_eq!(w.args().last(), Some(&Arg::Str("g".into())));
        assert_eq!(w.args().len(), Scope::College("org".into()).members().args().len() + 1);
    }

    #[test]
    fn groups_sort_by_name_or_count_then_id() {
        let list = List { count_from: "", select: "", sort: SORT, tiebreak: "ig.id", default_order: "ig.id" };
        assert_eq!(list.order(Some("sortBy=-member_count")), "c.n DESC, ig.id ASC");
        assert_eq!(list.order(Some("sortBy=name")), "ig.name ASC, ig.id ASC");
    }
}

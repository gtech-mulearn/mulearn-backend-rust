//! `GET campuses/` and `GET campuses/<campus_id>/review/`: Django's `EnablerCampusListAPI` and
//! `EnablerCampusReviewAPI` with `EnablerCampusListSerializer`.
//!
//! A campus row is `{id, college_name, campus_code, zone, org_type}`, the zone's name read in the same query
//! (Django read the district and the zone lazily, two queries per row: W3-ENH-10). The list searches title
//! and code, as Django did; Django had no sort map, so `sortBy` is still ignored, and the rows come by title,
//! then id (Django's were in id order: W3-ENH-9). The review is one row, found in one query, or 400
//! [`NOT_ASSIGNED`] for a campus outside the caller's campuses.
//!
//! [`one`] is also the assignment check of the note writes.

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use serde::Serialize;
use sqlx::FromRow;

use super::{NOT_ASSIGNED, gate};
use crate::CampusState;
use crate::scope::{Scope, colleges_from};

/// The list: no sort map (Django had none), title then id.
pub const CAMPUSES: List<'static> = List {
    count_from: concat!("FROM ", colleges_from!()),
    select: concat!(
        "SELECT mo.id, mo.title AS college_name, mo.code AS campus_code, mz.name AS zone, mo.org_type FROM ",
        colleges_from!(),
        " LEFT JOIN zone mz ON mz.id = md.zone_id"
    ),
    sort: SortMap(&[]),
    tiebreak: "mo.id",
    default_order: "mo.title, mo.id",
};

/// One campus as the list and the review show it, in the serializer's key order.
#[derive(Debug, Clone, PartialEq, Eq, FromRow, Serialize)]
pub struct Campus {
    /// `organization.id`.
    pub id: String,
    /// Its title.
    pub college_name: String,
    /// Its code.
    pub campus_code: String,
    /// Its district's zone's name; `null` for a college without a district.
    pub zone: Option<String>,
    /// Its type as stored.
    pub org_type: String,
}

/// The campuses of `scope`, searched by title and code.
///
/// ```
/// use campus::enabler::campuses::filter;
/// use campus::scope::Scope;
/// let scope = Scope::Assigned("me".into());
/// assert_eq!(filter(&scope, None), scope.colleges());
/// assert!(filter(&scope, Some("x")).sql().ends_with(" AND (mo.title LIKE ? OR mo.code LIKE ?)"));
/// ```
pub fn filter(scope: &Scope, search: Option<&str>) -> Where {
    let mut w = scope.colleges();
    w.search(&["mo.title", "mo.code"], search);
    w
}

/// The campus `campus_id` if it is one of `user_id`'s campuses ([`Scope::Assigned`]), in one query.
///
/// # Errors
/// A failed query.
pub async fn one<'e, E>(exec: E, user_id: &str, campus_id: &str) -> sqlx::Result<Option<Campus>>
where
    E: sqlx::Executor<'e, Database = sqlx::MySql>,
{
    let mut w = Scope::Assigned(user_id.to_owned()).colleges();
    w.and("mo.id = ?", [Arg::Str(campus_id.to_owned())]);
    let sql = format!("{} WHERE {}", CAMPUSES.select, w.sql());
    platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned()).fetch_optional(exec).await
}

/// `GET campuses/`: a page of the caller's campuses.
///
/// # Errors
/// The gate's refusals, or a failed query.
pub async fn list(State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let scope = gate(&st, &user).await?;
    let raw = raw.as_deref();
    let w = filter(&scope, PageQuery::parse(raw).search.as_deref());
    let page = CAMPUSES.fetch::<Campus>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    Ok(paged::respond(&page.rows, &page.pagination))
}

/// `GET campuses/<campus_id>/review/`: one of the caller's campuses; 400 [`NOT_ASSIGNED`] for any other id.
///
/// # Errors
/// The gate's refusals, the 400, or a failed query.
pub async fn review(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(campus_id): Path<String>,
) -> ApiResult<Response> {
    gate(&st, &user).await?;
    let campus = one(&st.core.pool, user.id(), &campus_id).await?.ok_or_else(|| ApiError::bad(NOT_ASSIGNED))?;
    Ok(envelope::ok(&campus))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_in_the_serializers_keys_and_order() {
        let c = Campus {
            id: "c".into(),
            college_name: "W3 College".into(),
            campus_code: "W3C".into(),
            zone: None,
            org_type: "College".into(),
        };
        assert_eq!(
            serde_json::to_string(&c).unwrap(),
            r#"{"id":"c","college_name":"W3 College","campus_code":"W3C","zone":null,"org_type":"College"}"#
        );
    }

    #[test]
    fn rows_come_by_title_then_id_whatever_the_sort() {
        assert_eq!(CAMPUSES.order(None), "mo.title, mo.id");
        assert_eq!(CAMPUSES.order(Some("sortBy=-title")), "mo.title, mo.id", "Django had no sort map");
        assert!(
            CAMPUSES
                .select
                .ends_with("LEFT JOIN district md ON md.id = mo.district_id LEFT JOIN zone mz ON mz.id = md.zone_id")
        );
        assert_eq!(CAMPUSES.count_from, concat!("FROM ", colleges_from!()));
    }
}

//! The Admin review side: `list/`, `roster/`, `change-requests/`,
//! `detail/{id}/` (Django `MentorListAPI`, `MentorRosterAPI`,
//! `MentorChangeRequestListAPI`, `MentorDetailAPI`, mentor_views.py:446-638),
//! and the deciders' routes in [`verify`] and [`grants`].
//!
//! A pending application whose user already holds an approved one of the
//! same tier is a change request: it is listed under `change-requests/`
//! and left out of `list/`.

pub mod grants;
pub mod verify;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use serde_json::Value;

use crate::profiles::{self, Audience, MentorRow};
use crate::rows::{self, APP_FROM, APP_SELECT, AppRow};
use crate::{MentorsState, model};

/// A pending application of a tier the user already holds approved.
const CHANGE_REQUEST: &str = "a.status = 'PENDING' AND EXISTS (SELECT 1 FROM mentor_application p \
     WHERE p.user_id = a.user_id AND p.mentor_tier = a.mentor_tier AND p.status = 'APPROVED')";

/// The search box's columns (`user__full_name`, `user__email`).
const SEARCH: [&str; 2] = ["u.full_name", "u.email"];

/// `list/`'s sort keys.
const LIST_SORT: SortMap =
    SortMap(&[("created_at", &["a.created_at"]), ("status", &["a.status"]), ("user_full_name", &["u.full_name"])]);
/// `change-requests/`'s sort keys.
const CHANGE_SORT: SortMap = SortMap(&[("created_at", &["a.created_at"]), ("user_full_name", &["u.full_name"])]);
/// `roster/`'s sort keys.
const ROSTER_SORT: SortMap = SortMap(&[("created_at", &["m.created_at"]), ("user_full_name", &["u.full_name"])]);

/// One page of applications as admin list rows.
async fn page(st: &MentorsState, raw: Option<&str>, w: &Where, sort: SortMap) -> ApiResult<Response> {
    let list = List {
        count_from: APP_FROM,
        select: APP_SELECT,
        sort,
        tiebreak: "a.id",
        default_order: "a.created_at DESC, a.id",
    };
    let page = list.fetch::<AppRow>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(AppRow::list_json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// The `list/` filter: no change requests, then `status`, `mentor_tier`
/// and the search box.
///
/// ```
/// let w = mentors::review::list_filter(Some("status=PENDING&search=jo"));
/// assert!(w.sql().starts_with("NOT ("));
/// assert_eq!(w.args().len(), 3);
/// ```
pub fn list_filter(raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and(format!("NOT ({CHANGE_REQUEST})"), []);
    for (key, column) in [("status", "a.status"), ("mentor_tier", "a.mentor_tier")] {
        if let Some(v) = query_last(raw, key).filter(|v| !v.is_empty()) {
            w.and(format!("{column} = ?"), [Arg::Str(v)]);
        }
    }
    w.search(&SEARCH, PageQuery::parse(raw).search.as_deref());
    w
}

/// `GET list/`: the review queue.
pub async fn list(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MentorView).await?;
    page(&st, raw.as_deref(), &list_filter(raw.as_deref()), LIST_SORT).await
}

/// `GET change-requests/`: pending applications of an already approved tier.
pub async fn change_requests(
    State(st): State<MentorsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MentorView).await?;
    let mut w = Where::default();
    w.and(CHANGE_REQUEST, []).search(&SEARCH, PageQuery::parse(raw.as_deref()).search.as_deref());
    page(&st, raw.as_deref(), &w, CHANGE_SORT).await
}

/// `GET detail/{id}/`.
pub async fn detail(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MentorView).await?;
    let mut conn = st.core.pool.acquire().await?;
    let app = rows::app_by_id(&mut conn, &id).await?.ok_or_else(|| ApiError::coded(404, model::NO_APPLICATION))?;
    Ok(ok(&app.list_json()))
}

/// Mentees' average below 3 over at least five ratings, by session creator.
const LOW_RATED: &str = "m.user_id IN (SELECT s.created_by FROM mentorship_session_user_link e \
     JOIN mentorship_session s ON s.id = e.session_id WHERE e.participant_role = 'MENTEE' AND e.rating IS NOT NULL \
     GROUP BY s.created_by HAVING AVG(e.rating) < 3.0 AND COUNT(e.id) >= 5)";

/// The `roster/` filter: active profiles holding an active grant on an
/// approved application (of `mentor_tier`), optionally low rated.
///
/// ```
/// let w = mentors::review::roster_filter(Some("mentor_tier=IG_MENTOR&low_rating=TRUE"));
/// assert!(w.sql().contains("g.scope_type = ?") && w.sql().contains("HAVING"));
/// ```
pub fn roster_filter(raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("m.is_active = 1", []);
    match query_last(raw, "mentor_tier").filter(|v| !v.is_empty()) {
        Some(tier) => w.and(
            "m.user_id IN (SELECT a.user_id FROM mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id \
             WHERE g.is_active = 1 AND a.status = 'APPROVED' AND g.scope_type = ?)",
            [Arg::Str(tier)],
        ),
        None => w.and(
            "m.user_id IN (SELECT a.user_id FROM mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id \
             WHERE g.is_active = 1 AND a.status = 'APPROVED')",
            [],
        ),
    };
    if query_last(raw, "low_rating").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        w.and(LOW_RATED, []);
    }
    w.search(&SEARCH, PageQuery::parse(raw).search.as_deref());
    w
}

/// `GET roster/`: active mentors, with their applications and ratings.
pub async fn roster(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MentorView).await?;
    let w = roster_filter(raw.as_deref());
    let list = List {
        count_from: "FROM user_mentor m JOIN `user` u ON u.id = m.user_id",
        select: profiles::MENTOR_SELECT,
        sort: ROSTER_SORT,
        tiebreak: "m.id",
        default_order: "m.created_at DESC, m.id",
    };
    let page = list.fetch::<MentorRow>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let data = profiles::details(&mut conn, &page.rows, Audience::Full).await?;
    Ok(paged::respond(&data, &page.pagination))
}

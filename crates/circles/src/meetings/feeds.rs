//! The three meeting feeds, paged and searched by title:
//! `GET meeting/list/{circle_id}/` (`LearningCircleMeetingListView`,
//! views:277-304), a circle's meetings, newest first, for anyone;
//! `GET meeting/list/` (`LearningCircleMeetingListAPI`, views:1009-1083),
//! the caller's feed, oldest first; `GET meeting/list-public/`
//! (`LearningCircleMeetingPublicListView`, views:974-1006), every meeting,
//! newest first, also searched by description and interest group name.
//!
//! The caller's feed takes `saved` (RSVPs not joined) or `participated`
//! (joined), never both, or a `category` of interest group. Without one
//! it lists every meeting: Django's default by the caller's domains never
//! reached the query, and the port keeps that (W4-LC-12).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::{AuthUser, MaybeUser, MaybeUserStrict};
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};

use super::rows::{FROM, Listed, SELECT, Viewer, min_rows, public_rows};
use crate::CirclesState;
use crate::access::{self, now};

/// `saved` and `participated` both sent.
pub const EITHER: &str = "Please provide either saved or participated";

/// `?key=` as Django reads a flag: `true` or `1`, case aside.
///
/// ```
/// use circles::meetings::feeds::flag;
/// assert!(flag(Some("saved=TRUE"), "saved"));
/// assert!(flag(Some("saved=0&saved=1"), "saved"));
/// assert!(!flag(Some("saved=yes"), "saved"));
/// assert!(!flag(None, "saved"));
/// ```
pub fn flag(raw: Option<&str>, key: &str) -> bool {
    query_last(raw, key).is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
}

/// The page of `w`'s meetings in `order`.
async fn page(st: &CirclesState, raw: Option<&str>, w: &Where, order: &str) -> ApiResult<paged::Page<Listed>> {
    let list = List { count_from: FROM, select: SELECT, sort: SortMap(&[]), tiebreak: "m.id", default_order: order };
    Ok(list.fetch::<Listed>(&st.core.pool, raw, &w.sql(), w.args()).await?)
}

/// `GET meeting/list/{circle_id}/`.
pub async fn circle(
    State(st): State<CirclesState>,
    MaybeUserStrict(user): MaybeUserStrict,
    Path(circle_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let circle = access::circle(&st.core.pool, &circle_id).await?;
    let mut w = Where::default();
    w.and("m.circle_id = ?", [Arg::Str(circle.id)]);
    w.search(&["m.title"], PageQuery::parse(raw).search.as_deref());
    let page = page(&st, raw, &w, "m.meet_time DESC, m.id DESC").await?;
    let viewer = Viewer::load(&st.core.pool, user.as_ref().map(AuthUser::id), &page.rows, true).await?;
    Ok(paged::respond(&min_rows(page.rows, &viewer, now()), &page.pagination))
}

/// `GET meeting/list/`.
pub async fn mine(State(st): State<CirclesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let (saved, participated) = (flag(raw, "saved"), flag(raw, "participated"));
    if saved && participated {
        return Err(ApiError::bad(EITHER));
    }
    let mut w = Where::default();
    if saved || participated {
        w.and(
            "m.id IN (SELECT a.meet_id FROM circle_meet_attendees a WHERE a.user_id = ? AND a.is_joined = ?)",
            [Arg::Str(user.id().to_owned()), Arg::Int(i64::from(participated))],
        );
    } else if let Some(category) = query_last(raw, "category").filter(|c| !c.is_empty() && c != "all") {
        w.and("ig.category = ?", [Arg::Str(category)]);
    }
    w.search(&["m.title"], PageQuery::parse(raw).search.as_deref());
    let page = page(&st, raw, &w, "m.meet_time, m.id").await?;
    let viewer = Viewer::load(&st.core.pool, Some(user.id()), &page.rows, true).await?;
    Ok(paged::respond(&min_rows(page.rows, &viewer, now()), &page.pagination))
}

/// `GET meeting/list-public/`.
pub async fn public(
    State(st): State<CirclesState>,
    MaybeUser(user): MaybeUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let mut w = Where::default();
    if let Some(ig) = query_last(raw, "ig_id").filter(|i| !i.is_empty()) {
        w.and("lc.ig_id = ?", [Arg::Str(ig)]);
    }
    w.search(&["m.title", "m.description", "ig.name"], PageQuery::parse(raw).search.as_deref());
    let page = page(&st, raw, &w, "m.meet_time DESC, m.id DESC").await?;
    let viewer = Viewer::load(&st.core.pool, user.as_ref().map(AuthUser::id), &page.rows, false).await?;
    Ok(paged::respond(&public_rows(page.rows, &viewer, now()), &page.pagination))
}

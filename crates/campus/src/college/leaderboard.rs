//! `GET <org_id>/leaderboard/`: Django's `CampusStudentLeaderboardAPI` with `CampusLeaderboardSerializer`,
//! for any logged-in caller and any College (400 "Campus not found" otherwise).
//!
//! The college's members ([`super::student::rows`]), each ranked among all of them ([`Scope::members`]), in rank order (then
//! by id) unless `sortBy` asks for another; filtered by `pass_out_year`, `ig_id`, `category` and
//! `is_alumni` when each is non-empty, and searched by name and μID. Rows are the student list's
//! ([`super::student::KEYS`], with `user_id`: W3-CMP-3) and `profile_pic`, the pictures in one batch.
//! `lc_count` is counted (Django always sent 0).
//!
//! Names, karma, level and pictures are for every caller; join and karma dates, graduation year,
//! department and the alumni flag only for the college's staff ([`super::staff_of`], owner default B-Q3).
//! Others read those as `null`, and cannot filter or sort by them.

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::media::Picture;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use serde_json::{Value, json};

use super::student::{self, COUNT_FROM, SELECT, Student};
use super::{NO_CAMPUS, college_named, staff_of};
use crate::CampusState;
use crate::scope::{Scope, roster};

/// The sorts every caller may ask for.
pub const PUBLIC_SORT: SortMap = SortMap(&[
    ("full_name", &["u.full_name"]),
    ("muid", &["u.muid"]),
    ("karma", &["w.karma"]),
    ("level", &["lv.level_order"]),
]);

/// The sorts of the college's staff: Django's map.
pub const STAFF_SORT: SortMap = SortMap(&[
    ("full_name", &["u.full_name"]),
    ("muid", &["u.muid"]),
    ("karma", &["w.karma"]),
    ("level", &["lv.level_order"]),
    ("join_date", &["ml.created_at"]),
    ("graduation_year", &["ml.graduation_year"]),
    ("is_alumni", &["ml.is_alumni"]),
]);

/// The default order: the rank order, then id.
pub const DEFAULT_ORDER: &str = concat!("w.karma DESC, w.updated_at DESC, w.created_at ASC", ", u.id");

/// The list for a caller who is (`staff`) or is not the college's staff.
///
/// ```
/// use campus::college::leaderboard::list;
/// assert_eq!(list(true).order(Some("sortBy=-graduation_year")), "ml.graduation_year DESC, u.id ASC");
/// assert_eq!(list(false).order(Some("sortBy=-graduation_year")), list(false).default_order);
/// assert_eq!(list(false).order(Some("sortBy=karma")), "w.karma ASC, u.id ASC");
/// ```
pub const fn list(staff: bool) -> List<'static> {
    List {
        count_from: COUNT_FROM,
        select: SELECT,
        sort: if staff { STAFF_SORT } else { PUBLIC_SORT },
        tiebreak: "u.id",
        default_order: DEFAULT_ORDER,
    }
}

/// The rows `raw` keeps of `college`'s members; the year and alumni filters only for `staff`.
///
/// ```
/// use campus::college::leaderboard::filter;
/// use campus::college::student::{LINK_ALUMNI, rows};
/// let q = Some("pass_out_year=2026&is_alumni=false&ig_id=&search=as");
/// let staff = filter("c", q, true);
/// assert_eq!(&staff.terms()[2..4], ["ml.graduation_year = ?", LINK_ALUMNI]);
/// assert!(staff.sql().ends_with(" AND (u.full_name LIKE ? OR u.muid LIKE ?)"));
/// let other = filter("c", q, false);
/// assert_eq!(other.terms().len(), rows("c").terms().len() + 1);
/// ```
pub fn filter(college: &str, raw: Option<&str>, staff: bool) -> Where {
    let mut w = student::rows(college);
    if staff {
        if let Some(year) = platform::pagination::query_last(raw, "pass_out_year").filter(|v| !v.is_empty()) {
            w.and("ml.graduation_year = ?", [Arg::Str(year)]);
        }
        student::filter_alumni(&mut w, college, raw, true);
    }
    student::filter_ig(&mut w, raw, "ig_id", true);
    w.search(&["u.full_name", "u.muid"], PageQuery::parse(raw).search.as_deref());
    w
}

/// `GET <org_id>/leaderboard/`.
pub async fn read(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(org_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let college = college_named(&st, &org_id, NO_CAMPUS).await?;
    let staff = staff_of(&st, &user, &college).await?;
    let raw = raw.as_deref();
    let shown = filter(&college, raw, staff);
    let members = Scope::College(college.clone()).members();
    let page = roster::page::<Student>(&st.core.pool, &list(staff), raw, &shown, &members).await?;
    let ids: Vec<String> = page.rows.iter().map(|(r, _)| r.id.clone()).collect();
    let pics = st.core.media.urls(Picture::Profile, ids).await;
    let data: Vec<Value> = page
        .rows
        .iter()
        .zip(pics)
        .map(|((r, rank), pic)| {
            let mut row = r.json(*rank, staff);
            row.insert("profile_pic".into(), json!(pic));
            Value::Object(row)
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::ranks::ORDER;

    #[test]
    fn the_default_order_is_the_rank_order() {
        assert!(DEFAULT_ORDER.starts_with(ORDER), "{DEFAULT_ORDER}");
        assert_eq!(list(true).order(None), DEFAULT_ORDER);
        assert_eq!(list(false).order(Some("sortBy=join_date")), DEFAULT_ORDER);
        assert_eq!(list(true).order(Some("sortBy=join_date")), "ml.created_at ASC, u.id ASC");
        assert_eq!(list(true).order(Some("sortBy=is_alumni")), "ml.is_alumni ASC, u.id ASC");
    }

    #[test]
    fn others_filter_by_group_and_name_only() {
        let q = Some("pass_out_year=2026&is_alumni=true&ig_id=g&category=k");
        let w = filter("c", q, false);
        assert!(!w.sql().contains("graduation_year") && !w.sql().contains("is_alumni"), "{}", w.sql());
        assert!(w.sql().contains("fi.ig_id = ? AND fg.category = ?"));
        let empty = filter("c", Some("pass_out_year=&is_alumni=&category="), true);
        assert_eq!(empty, student::rows("c"));
    }
}

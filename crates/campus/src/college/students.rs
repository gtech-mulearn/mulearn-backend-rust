//! `GET student-details/` and `GET student-details/csv/`: Django's `CampusStudentDetailsAPI` and
//! `CampusStudentDetailsCSVAPI`, for staff of their own college.
//!
//! The college's members ([`Scope::members`]), filtered by `is_alumni` (when present: `true` in any case
//! keeps alumni, anything else the others), `ig` and `category` (when present), as in Django. Each member's
//! rank is among the members those filters keep, search aside ([`crate::scope::ranks`]: equal wallets share
//! a rank, W3-ZD-9).
//!
//! The list searches name and level name and sorts by `full_name`, `muid`, `karma`, `level`, `join_date`,
//! `email`, `mobile` or `is_alumni`, then by id; by id otherwise. The file "Campus Student Details" has
//! Django's twelve columns, keeps the filters and the search, and is streamed by id (Django built every row
//! in memory, sorted, and ranked every wallet of the platform in Python: W3-CMP-13); it is recorded first
//! ([`users::export`], as every export since W2-USR-27).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::csv_export::{self, Page, Pages};
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::Where;
use serde_json::{Value, json};

use super::staff_college;
use super::student::{self, COUNT_FROM, KEYS, SELECT, Student};
use crate::CampusState;
use crate::scope::Scope;
use crate::scope::roster::{self, Rows};

/// The file's name (without `.csv`).
pub const FILE: &str = "Campus Student Details";
/// The export's audit `entity_id`.
pub const ROUTE: &str = "campus/student-details/csv/";

/// The list: Django's sort map plus the id tiebreak and default.
pub const STUDENTS: List<'static> = List {
    count_from: COUNT_FROM,
    select: SELECT,
    sort: SortMap(&[
        ("full_name", &["u.full_name"]),
        ("muid", &["u.muid"]),
        ("karma", &["w.karma"]),
        ("level", &["lv.level_order"]),
        ("join_date", &["ml.created_at"]),
        ("email", &["u.email"]),
        ("mobile", &["u.mobile"]),
        ("is_alumni", &["ml.is_alumni"]),
    ]),
    tiebreak: "u.id",
    default_order: "u.id",
};

/// The members of `college` that `raw`'s filters keep (the ranked set, a filter over `user u` alone), and
/// that set on each one's member link, searched (the rows).
///
/// ```
/// use campus::college::student::{LINK_ALUMNI, MEMBER_LINK};
/// use campus::college::students::filters;
/// use campus::scope::Scope;
/// let members = Scope::College("c".into()).members();
/// let (ranked, shown) = filters("c", Some("is_alumni=true&search=an"));
/// assert_eq!(ranked.terms(), [members.sql(), LINK_ALUMNI.to_owned()]);
/// assert_eq!(shown.terms()[..3], [members.sql(), LINK_ALUMNI.to_owned(), MEMBER_LINK.to_owned()]);
/// assert!(shown.sql().ends_with(" AND (u.full_name LIKE ? OR lv.name LIKE ?)"));
/// assert_eq!(filters("c", None).0, members);
/// ```
pub fn filters(college: &str, raw: Option<&str>) -> (Where, Where) {
    let mut ranked = Scope::College(college.to_owned()).members();
    student::filter_alumni(&mut ranked, college, raw, false);
    student::filter_ig(&mut ranked, raw, "ig", false);
    let mut shown = ranked.clone();
    student::on_member_link(&mut shown, college);
    shown.search(&["u.full_name", "lv.name"], PageQuery::parse(raw).search.as_deref());
    (ranked, shown)
}

/// `GET student-details/`: a page of members with their ranks (two queries for the page, one for ranks).
pub async fn list(State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let college = staff_college(&st, &user).await?;
    let (ranked, shown) = filters(&college, raw.as_deref());
    let page = roster::page::<Student>(&st.core.pool, &STUDENTS, raw.as_deref(), &shown, &ranked).await?;
    let data: Vec<Value> = page.rows.iter().map(|(r, rank)| Value::Object(r.json(*rank, true))).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// The file's columns: the list's without `user_id`.
pub fn header() -> &'static [&'static str] {
    &KEYS[1..]
}

/// The kept members, by id, a page at a time, ranked on the board loaded at the start.
struct Export(Rows<Student>);

impl Pages for Export {
    async fn next(&mut self) -> sqlx::Result<Option<Page>> {
        let Some(rows) = self.0.next().await? else { return Ok(None) };
        Ok(Some(rows.iter().map(|(r, rank)| r.values(*rank)[1..].iter().map(csv_export::cell).collect()).collect()))
    }
}

/// `GET student-details/csv/`.
pub async fn csv(State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let college = staff_college(&st, &user).await?;
    let (ranked, shown) = filters(&college, raw.as_deref());
    let detail = json!({ "college": college });
    users::export::record(&st.core.pool, user.id(), ("user", ROUTE), COUNT_FROM, &shown, detail).await?;
    let rows = Rows::new(&st.core.pool, SELECT, shown, &ranked).await?;
    Ok(csv_export::download(FILE, header(), Export(rows)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sort_map_is_djangos_with_an_id_tiebreak() {
        assert_eq!(STUDENTS.order(Some("sortBy=-karma")), "w.karma DESC, u.id ASC");
        assert_eq!(STUDENTS.order(Some("sortBy=join_date")), "ml.created_at ASC, u.id ASC");
        assert_eq!(STUDENTS.order(Some("sortBy=is_alumni")), "ml.is_alumni ASC, u.id ASC");
        assert_eq!(STUDENTS.order(Some("sortBy=email")), "u.email ASC, u.id ASC");
        assert_eq!(STUDENTS.order(Some("sortBy=rank")), "u.id");
        assert_eq!(STUDENTS.order(None), "u.id");
    }

    #[test]
    fn the_file_has_djangos_twelve_columns() {
        assert_eq!(header().len(), 12);
        assert_eq!(header()[0], "full_name");
        assert_eq!(header()[11], "lc_count");
        assert!(ROUTE.len() <= 36);
    }

    #[test]
    fn filters_rank_without_the_search() {
        let (ranked, shown) = filters("c", Some("ig=g&category=k&search=x"));
        assert_eq!(ranked.terms().len(), 2);
        assert!(!ranked.sql().contains("ml."), "the rank query has no ml: {}", ranked.sql());
        assert_eq!(shown.terms().len(), 4);
        assert_eq!(&shown.terms()[..2], ranked.terms());
    }
}

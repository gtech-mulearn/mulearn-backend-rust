//! A college's member as its student list, its file and its leaderboard show them (Django's
//! `CampusStudentDetailsSerializer` and `CampusLeaderboardSerializer`), and the filters those pages share.
//!
//! Each member is shown once, with **their member link**: their newest verified link to the college
//! ([`MEMBER_LINK`]), which gives `join_date`, `graduation_year`, `department` and `is_alumni`. Django
//! joined every link to the college, so a member with two showed twice, and the leaderboard's filters
//! could each match a different link (W3-CMP-9). The `ig` and `category` filters keep members with one IG
//! link that matches both.
//!
//! Rows carry `user_id` (W3-CMP-3); dates read as Python's `str()` of an aware datetime.

use chrono::NaiveDateTime;
use leaderboard::peers::WalletKey;
use platform::pagination::query_last;
use platform::sql::{Arg, Where};
use platform::time::py_str_datetime;
use serde_json::{Map, Value, json};
use sqlx::FromRow;

use crate::scope::Scope;
use crate::scope::roster::Ranked;

/// The member link `ml`, the member's level `ul`/`lv`, as SQL text for `concat!`.
macro_rules! joins {
    () => {
        "FROM `user` u JOIN user_organization_link ml ON ml.user_id = u.id \
         LEFT JOIN user_lvl_link ul ON ul.user_id = u.id LEFT JOIN level lv ON lv.id = ul.level_id"
    };
}

/// What a list's count reads.
pub const COUNT_FROM: &str = joins!();

/// Every column of a row.
pub const SELECT: &str = concat!(
    "SELECT u.id, u.full_name, u.muid, w.karma, w.updated_at AS wallet_updated, w.created_at AS wallet_created, ",
    "w.karma_last_updated_at AS last_karma, lv.name AS level, ml.created_at AS join_date, ml.graduation_year, ",
    "dp.title AS department, ml.is_alumni, ",
    "(SELECT COUNT(*) FROM user_ig_link i WHERE i.user_id = u.id AND i.is_active = 1 AND i.assignment_type = 'LEARNER') AS ig_count, ",
    "(SELECT COUNT(*) FROM user_circle_link c WHERE c.user_id = u.id AND c.accepted = 1) AS lc_count ",
    joins!(),
    " LEFT JOIN wallet w ON w.user_id = u.id LEFT JOIN department dp ON dp.id = ml.department_id"
);

/// `column` of the member's newest verified link to the college (`?`), as a scalar subquery over `user u`.
macro_rules! newest_link {
    ($column:literal) => {
        concat!(
            "(SELECT l.",
            $column,
            " FROM user_organization_link l WHERE l.user_id = u.id AND l.org_id = ? AND l.verified = 1 \
             ORDER BY l.created_at DESC, l.id DESC LIMIT 1)"
        )
    };
}

/// The term picking a member's link `ml`: their newest verified link to the college (`?`).
pub const MEMBER_LINK: &str = concat!("ml.id = ", newest_link!("id"));

/// The alumni filter (college `?`, flag `?`): the member link's flag, read over `user u` alone, so the
/// rank query (which has no `ml`) keeps it too.
pub const LINK_ALUMNI: &str = concat!(newest_link!("is_alumni"), " = ?");

/// The members of `college`, each on their member link.
///
/// ```
/// use campus::college::student::{MEMBER_LINK, rows};
/// let w = rows("c");
/// assert_eq!(w.terms().len(), 2);
/// assert_eq!(w.terms()[1], MEMBER_LINK);
/// ```
pub fn rows(college: &str) -> Where {
    let mut w = Scope::College(college.to_owned()).members();
    on_member_link(&mut w, college);
    w
}

/// Narrows `w` (over `user u` joined to `ml`) to each member's member link to `college`.
///
/// ```
/// use campus::college::student::{MEMBER_LINK, on_member_link};
/// use platform::sql::{Arg, Where};
/// let mut w = Where::default();
/// on_member_link(&mut w, "c");
/// assert_eq!((w.terms(), w.args()), (&[MEMBER_LINK.to_owned()][..], &[Arg::Str("c".into())][..]));
/// ```
pub fn on_member_link(w: &mut Where, college: &str) {
    w.and(MEMBER_LINK, [Arg::Str(college.to_owned())]);
}

/// The IG filter: one IG link of the member to group `ig` and/or of `category`.
///
/// ```
/// use campus::college::student::ig_term;
/// use platform::sql::Arg;
/// assert_eq!(ig_term(None, None), None);
/// let (sql, args) = ig_term(Some("g"), Some("coder")).unwrap();
/// assert!(sql.ends_with("WHERE fi.user_id = u.id AND fi.ig_id = ? AND fg.category = ?)"));
/// assert_eq!(args, [Arg::Str("g".into()), Arg::Str("coder".into())]);
/// let (sql, _) = ig_term(None, Some("coder")).unwrap();
/// assert!(sql.ends_with("WHERE fi.user_id = u.id AND fg.category = ?)"));
/// ```
pub fn ig_term(ig: Option<&str>, category: Option<&str>) -> Option<(String, Vec<Arg>)> {
    if ig.is_none() && category.is_none() {
        return None;
    }
    let mut sql = "EXISTS (SELECT 1 FROM user_ig_link fi JOIN interest_group fg ON fg.id = fi.ig_id \
                   WHERE fi.user_id = u.id"
        .to_owned();
    let mut args = Vec::new();
    for (term, value) in [(" AND fi.ig_id = ?", ig), (" AND fg.category = ?", category)] {
        if let Some(v) = value {
            sql.push_str(term);
            args.push(Arg::Str(v.to_owned()));
        }
    }
    sql.push(')');
    Some((sql, args))
}

/// Python's `str(value).lower() == "true"`, the `is_alumni` filter's reading.
///
/// ```
/// use campus::college::student::is_true;
/// assert!(is_true("True") && is_true("true"));
/// assert!(!is_true("1") && !is_true("") && !is_true("yes"));
/// ```
pub fn is_true(text: &str) -> bool {
    text.to_lowercase() == "true"
}

/// Adds `raw`'s `is_alumni` filter on the member links to `college` to `w` (a filter over `user u`): kept
/// when the parameter is present, or with `nonempty` only when it is also non-empty.
pub fn filter_alumni(w: &mut Where, college: &str, raw: Option<&str>, nonempty: bool) {
    if let Some(v) = query_last(raw, "is_alumni").filter(|v| !nonempty || !v.is_empty()) {
        w.and(LINK_ALUMNI, [Arg::Str(college.to_owned()), Arg::Bool(is_true(&v))]);
    }
}

/// Adds the IG filter of `raw`'s `ig_key` and `category` parameters (each kept when present, or when
/// present and non-empty with `nonempty`).
pub fn filter_ig(w: &mut Where, raw: Option<&str>, ig_key: &str, nonempty: bool) {
    let get = |key: &str| query_last(raw, key).filter(|v| !nonempty || !v.is_empty());
    if let Some((sql, args)) = ig_term(get(ig_key).as_deref(), get("category").as_deref()) {
        w.and(sql, args);
    }
}

/// The page's columns, in order: the student list's (the file leaves out `user_id`).
pub static KEYS: [&str; 13] = [
    "user_id",
    "full_name",
    "muid",
    "karma",
    "rank",
    "level",
    "join_date",
    "last_karma_gained",
    "graduation_year",
    "department",
    "is_alumni",
    "ig_count",
    "lc_count",
];

/// The keys only a college's staff read on its leaderboard (owner default B-Q3).
pub const STAFF_ONLY: [&str; 5] = ["join_date", "last_karma_gained", "graduation_year", "department", "is_alumni"];

/// One member's row.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Student {
    /// `user.id`.
    pub id: String,
    /// Their name.
    pub full_name: String,
    /// Their μID.
    pub muid: String,
    /// Wallet karma.
    pub karma: Option<i64>,
    /// Wallet `updated_at`.
    pub wallet_updated: Option<NaiveDateTime>,
    /// Wallet `created_at`.
    pub wallet_created: Option<NaiveDateTime>,
    /// Wallet `karma_last_updated_at`.
    pub last_karma: Option<NaiveDateTime>,
    /// Their level's name.
    pub level: Option<String>,
    /// When their member link was made.
    pub join_date: NaiveDateTime,
    /// The link's graduation year.
    pub graduation_year: Option<String>,
    /// The link's department.
    pub department: Option<String>,
    /// The link's alumni flag.
    pub is_alumni: Option<bool>,
    /// Their active LEARNER IG links.
    pub ig_count: i64,
    /// Their accepted circle links.
    pub lc_count: i64,
}

impl Ranked for Student {
    fn user_id(&self) -> &str {
        &self.id
    }

    fn wallet(&self) -> Option<WalletKey> {
        Some(WalletKey::new(self.karma?, self.wallet_updated?, self.wallet_created?))
    }
}

impl Student {
    /// The values in [`KEYS`] order, with the member's `rank`.
    pub fn values(&self, rank: Option<u64>) -> [Value; 13] {
        [
            json!(self.id),
            json!(self.full_name),
            json!(self.muid),
            json!(self.karma),
            json!(rank),
            json!(self.level),
            json!(py_str_datetime(self.join_date)),
            json!(self.last_karma.map(py_str_datetime)),
            json!(self.graduation_year),
            json!(self.department),
            json!(self.is_alumni),
            json!(self.ig_count),
            json!(self.lc_count),
        ]
    }

    /// The row in [`KEYS`]; without `staff`, the [`STAFF_ONLY`] values are `null`.
    pub fn json(&self, rank: Option<u64>, staff: bool) -> Map<String, Value> {
        KEYS.iter()
            .zip(self.values(rank))
            .map(|(k, v)| {
                let v = if staff || !STAFF_ONLY.contains(k) { v } else { Value::Null };
                ((*k).to_owned(), v)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn t(d: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap().and_hms_opt(9, 30, 0).unwrap()
    }

    fn student() -> Student {
        Student {
            id: "u".into(),
            full_name: "Asha".into(),
            muid: "asha@mulearn".into(),
            karma: Some(40),
            wallet_updated: Some(t(3)),
            wallet_created: Some(t(1)),
            last_karma: Some(t(2)),
            level: Some("Level 2".into()),
            join_date: t(1),
            graduation_year: Some("2027".into()),
            department: None,
            is_alumni: Some(false),
            ig_count: 2,
            lc_count: 1,
        }
    }

    #[test]
    fn a_staff_row_in_djangos_keys_with_user_id() {
        let row = Value::Object(student().json(Some(4), true));
        assert_eq!(
            row.to_string(),
            r#"{"user_id":"u","full_name":"Asha","muid":"asha@mulearn","karma":40,"rank":4,"level":"Level 2","join_date":"2026-12-01 09:30:00+00:00","last_karma_gained":"2026-12-02 09:30:00+00:00","graduation_year":"2027","department":null,"is_alumni":false,"ig_count":2,"lc_count":1}"#
        );
    }

    #[test]
    fn others_read_no_dates_year_department_or_alumni_flag() {
        let row = student().json(Some(4), false);
        for key in STAFF_ONLY {
            assert_eq!(row[key], Value::Null, "{key}");
        }
        assert_eq!(
            (row["karma"].as_i64(), row["level"].as_str(), row["lc_count"].as_i64()),
            (Some(40), Some("Level 2"), Some(1))
        );
    }

    #[test]
    fn the_wallet_ranks_the_row() {
        let s = student();
        assert_eq!((s.user_id(), s.wallet()), ("u", Some(WalletKey::new(40, t(3), t(1)))));
        assert_eq!(Student { karma: None, ..s }.wallet(), None);
    }

    #[test]
    fn filters_read_the_member_link() {
        let mut w = Where::default();
        filter_alumni(&mut w, "c", Some("is_alumni="), false);
        filter_alumni(&mut w, "c", Some("is_alumni="), true);
        filter_alumni(&mut w, "c", Some("is_alumni=TRUE"), true);
        assert_eq!(w.terms(), [LINK_ALUMNI, LINK_ALUMNI]);
        let c = || Arg::Str("c".into());
        assert_eq!(w.args(), [c(), Arg::Bool(false), c(), Arg::Bool(true)]);
        assert!(!LINK_ALUMNI.contains("ml."), "the rank query has no ml: {LINK_ALUMNI}");
        let body = |t: &'static str| t.split_once(" FROM ").unwrap().1;
        assert_eq!(body(LINK_ALUMNI).strip_suffix(" = ?"), Some(body(MEMBER_LINK)), "one link, both terms");
        let mut w = Where::default();
        filter_ig(&mut w, Some("ig_id=&category=c"), "ig_id", true);
        filter_ig(&mut w, Some("ig=&category="), "ig", false);
        assert_eq!(w.args(), [Arg::Str("c".into()), Arg::Str(String::new()), Arg::Str(String::new())]);
        assert!(SELECT.contains(COUNT_FROM) && COUNT_FROM.contains("JOIN user_organization_link ml"));
    }
}

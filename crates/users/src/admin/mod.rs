//! Admin user management: `GET ""` (the user list), `GET csv/` (every
//! user as a CSV file) and `GET|PATCH|DELETE {user_id}/` ([`detail`],
//! [`edit`], [`remove`]).
//!
//! Only Admins (`user.manage`) reach these routes. The list and the file
//! show active accounts only (Django's default manager); the file is
//! streamed page by page and every download is recorded (W2-USR-27).

pub mod detail;
pub mod edit;
pub mod form;
pub mod links;
pub mod remove;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::csv_export::{self, Keyset, Page, Pages};
use platform::db::ACTIVE;
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_all, query_last};
use platform::permission::Permission;
use platform::sql::{Arg, Where, marks};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use crate::UsersState;

/// An unknown or suspended user on read and edit.
pub const NOT_AVAILABLE: &str = "User Not Available";
/// A `minKarma` that is not an integer.
pub const BAD_KARMA: &str = "Invalid minKarma. It must be an integer.";
/// The columns of a list row and of the file, in order.
pub const HEADER: [&str; 9] =
    ["id", "full_name", "muid", "discord_id", "email", "mobile", "created_at", "karma", "level"];

/// The user's wallet, `w` (one row or none per user).
macro_rules! wallet_join {
    () => {
        "LEFT JOIN wallet w ON w.user_id = u.id"
    };
}

/// The user's level, `ul` and `lv` (one row or none per user).
macro_rules! level_join {
    () => {
        "LEFT JOIN user_lvl_link ul ON ul.user_id = u.id LEFT JOIN level lv ON lv.id = ul.level_id"
    };
}

/// The user with their wallet and level.
macro_rules! from {
    () => {
        concat!("FROM `user` u ", wallet_join!(), " ", level_join!())
    };
}

/// The user alone: what the count reads when no filter reads the wallet or
/// level (each one row or none per user, so they never change the count).
pub const BARE: &str = "FROM `user` u";
/// The user and wallet: the count of a karma filter.
pub const WITH_WALLET: &str = concat!("FROM `user` u ", wallet_join!());
/// The user and level: the count of a level filter or a search.
pub const WITH_LEVEL: &str = concat!("FROM `user` u ", level_join!());

/// The `FROM` a count reads: the wallet only for a karma filter, the level
/// only for a level filter or a search (Django's `count()` also leaves out
/// the `select_related` joins).
pub fn count_from(wallet: bool, level: bool) -> &'static str {
    match (wallet, level) {
        (false, false) => BARE,
        (true, false) => WITH_WALLET,
        (false, true) => WITH_LEVEL,
        (true, true) => USERS.count_from,
    }
}

/// The list: Django's search fields and sort map, `pk` when no sort is asked.
pub const USERS: List = List {
    count_from: from!(),
    select: concat!(
        "SELECT u.id, u.full_name, u.muid, u.discord_id, u.email, u.mobile, u.created_at, w.karma, lv.name AS level ",
        from!()
    ),
    sort: SortMap(&[
        ("full_name", &["u.full_name"]),
        ("karma", &["w.karma"]),
        ("level", &["lv.name"]),
        ("created_at", &["u.created_at"]),
    ]),
    tiebreak: "u.id",
    default_order: "u.id",
};

/// One user as the list and the file show them.
#[derive(Debug, FromRow)]
pub struct Row {
    id: String,
    full_name: String,
    muid: String,
    discord_id: Option<String>,
    email: String,
    mobile: Option<String>,
    created_at: NaiveDateTime,
    karma: Option<i64>,
    level: Option<String>,
}

impl Row {
    /// The values in [`HEADER`] order.
    pub fn values(&self) -> [Value; 9] {
        [
            json!(self.id),
            json!(self.full_name),
            json!(self.muid),
            json!(self.discord_id),
            json!(self.email),
            json!(self.mobile),
            json!(drf_datetime(self.created_at)),
            json!(self.karma),
            json!(self.level),
        ]
    }

    /// The row as the list answers it.
    pub fn json(&self) -> Value {
        Value::Object(HEADER.iter().map(|k| (*k).to_owned()).zip(self.values()).collect())
    }
}

/// The ids of a list parameter, repeated or comma-separated or both
/// (Django's `normalize_list_param`): blanks dropped, each one stripped.
///
/// ```
/// use users::admin::list_param;
/// assert_eq!(list_param(Some("x=a&x=b,%20c,&x="), "x"), ["a", "b", "c"]);
/// assert!(list_param(None, "x").is_empty());
/// ```
pub fn list_param(raw: Option<&str>, key: &str) -> Vec<String> {
    query_all(raw, key)
        .iter()
        .flat_map(|v| v.split(','))
        .map(|v| platform::py::strip(v).to_owned())
        .filter(|v| !v.is_empty())
        .collect()
}

/// The list's filter and the `FROM` its count needs.
#[derive(Debug)]
pub struct Filter {
    /// The `WHERE` terms and their values.
    pub w: Where,
    /// The joins its terms read ([`count_from`]).
    pub count_from: &'static str,
}

/// The list's filters (`minKarma`, `level`, `skillIds`, `interestGroupIds`,
/// `achievementIds`) and search. Every filter keeps a user at most once.
///
/// ```
/// use users::admin::{BARE, USERS, WITH_LEVEL, WITH_WALLET, filter};
/// assert_eq!(filter(None).unwrap().count_from, BARE);
/// assert_eq!(filter(Some("skillIds=a")).unwrap().count_from, BARE);
/// assert_eq!(filter(Some("minKarma=5")).unwrap().count_from, WITH_WALLET);
/// for raw in ["level=lvl1", "search=an"] {
///     assert_eq!(filter(Some(raw)).unwrap().count_from, WITH_LEVEL, "{raw}");
/// }
/// assert_eq!(filter(Some("minKarma=5&search=an")).unwrap().count_from, USERS.count_from);
/// ```
///
/// # Errors
/// 400 [`BAD_KARMA`] for a `minKarma` Python's `int()` refuses.
pub fn filter(raw: Option<&str>) -> Result<Filter, ApiError> {
    let mut w = Where::default();
    let (mut wallet, mut level) = (false, false);
    w.and(ACTIVE, []);
    if let Some(text) = query_last(raw, "minKarma").filter(|k| !k.is_empty()) {
        let min =
            platform::py::int(&text).and_then(|k| i64::try_from(k).ok()).ok_or_else(|| ApiError::bad(BAD_KARMA))?;
        w.and("w.karma >= ?", [Arg::Int(min)]);
        wallet = true;
    }
    if let Some(name) = query_last(raw, "level").filter(|l| !l.is_empty()) {
        w.and("lv.name = ?", [Arg::Str(name)]);
        level = true;
    }
    let linked = [
        ("skillIds", "user_skill_progress x WHERE x.user_id = u.id AND x.skill_id"),
        ("interestGroupIds", "user_ig_link x WHERE x.user_id = u.id AND x.ig_id"),
        ("achievementIds", "user_achievements_log x WHERE x.user_id = u.id AND x.achievement_id"),
    ];
    for (key, link) in linked {
        let ids = list_param(raw, key);
        if !ids.is_empty() {
            w.and(format!("EXISTS (SELECT 1 FROM {link} IN ({}))", marks(ids.len())), ids.into_iter().map(Arg::Str));
        }
    }
    let search = PageQuery::parse(raw).search;
    level |= search.is_some();
    w.search(&["u.muid", "u.full_name", "u.email", "u.mobile", "lv.name"], search.as_deref());
    Ok(Filter { w, count_from: count_from(wallet, level) })
}

/// `GET ""`: a page of active users.
pub async fn list(State(st): State<UsersState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::UserManage).await?;
    let raw = raw.as_deref();
    let Filter { w, count_from } = filter(raw)?;
    let page = List { count_from, ..USERS }.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Row::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// Every active user, by id, a page at a time.
struct Export {
    pool: MySqlPool,
    keys: Keyset,
}

impl Pages for Export {
    async fn next(&mut self) -> sqlx::Result<Option<Page>> {
        let Some((w, tail)) = self.keys.page() else { return Ok(None) };
        let sql = format!("{} WHERE {}{tail}", USERS.select, w.sql());
        let rows: Vec<Row> = platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
            .fetch_all(&self.pool)
            .await?;
        self.keys.advance(rows.last().map(|r| r.id.clone()), rows.len());
        Ok(Some(rows.iter().map(|r| r.values().iter().map(csv_export::cell).collect()).collect()))
    }
}

/// `GET csv/`: every active user as `User.csv` (no filters, as in Django).
pub async fn csv(State(st): State<UsersState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::UserManage).await?;
    let mut w = Where::default();
    w.and(ACTIVE, []);
    crate::export::record(&st.core.pool, user.id(), ("user", "csv/"), from!(), &w, json!({})).await?;
    let pages = Export { pool: st.core.pool.clone(), keys: Keyset::new(w, "u.id") };
    Ok(csv_export::download("User", &HEADER, pages))
}

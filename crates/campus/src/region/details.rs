//! `GET zonal-details/` and `GET district-details/`: Django's `ZonalDetailsAPI` / `DistrictDetailAPI` with
//! `ZonalDetailsSerializer` / `DistrictDetailsSerializer`.
//!
//! Every figure counts the region's members ([`Scope::members`]) in one aggregate query with the lead:
//! - `total_members`: members, each once (Django counted links, verified or not: W3-ZD-4);
//! - `karma`: their wallets' sum, 0 without any (Django sent `null`: W3-ZD-8);
//! - `active_members`: members with an appraiser-approved karma log in the current UTC calendar month
//!   ([`platform::time::month_range`]; Django counted log rows in a window that was empty every December:
//!   W3-ZD-1, W3-ZD-2);
//! - `rank`: the region's place among every zone or district by member karma, ties by name
//!   ([`crate::scope::totals`], W3-ZD-3), from a ranking kept [`crate::RANKS_TTL`] in this process (Django's
//!   ranking keys in Redis are never read or written).
//!
//! The figures are kept [`crate::RANKS_TTL`] too, per region (and per caller for a zone, whose lead is the
//! caller), built once for callers arriving together ([`kept`]): a zone's aggregate reads every member's
//! wallet and month of logs, about 150 ms of MySQL for 6,000 members, so the figures and the rank are at
//! most a minute old instead of summed on every request.
//!
//! The zonal lead is the caller, as in Django. The district lead is the district's member holding a verified,
//! active District Campus Lead link, the oldest such link first, then by name (Django took any link, by link
//! id: W3-ZD-5).

use std::sync::Arc;

use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use platform::permission::role;
use platform::sql::{Arg, Where};
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use super::{Kind, home_of};
use crate::CampusState;
use crate::scope::totals::{self, Group};
use crate::scope::{Home, Scope};

/// The region's figures, as the aggregate query reads them.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Figures {
    /// Members, each once.
    pub members: i64,
    /// Their karma; 0 without a wallet.
    pub karma: i64,
    /// Members with an approved karma log this month.
    pub active: i64,
    /// The lead's name (`lead` is a reserved word in MySQL).
    #[sqlx(rename = "lead_name")]
    pub lead: Option<String>,
}

/// The lead subquery of `kind` and its values: the caller's own name for a zone, the district's oldest
/// verified District Campus Lead among its members for a district.
///
/// ```
/// use campus::region::Kind;
/// use campus::region::details::lead;
/// use campus::scope::Scope;
/// use platform::sql::Arg;
/// let (sql, args) = lead(Kind::Zone, &Scope::Zone("z".into()), "me");
/// assert_eq!((sql.as_str(), args), ("SELECT u.full_name FROM `user` u WHERE u.id = ?", vec![Arg::Str("me".into())]));
/// let (sql, args) = lead(Kind::District, &Scope::District("d".into()), "me");
/// assert!(sql.ends_with("ORDER BY rl.created_at, u.full_name, rl.id LIMIT 1"));
/// assert_eq!(args[0], Arg::Str("District Campus Lead".into()));
/// ```
pub fn lead(kind: Kind, scope: &Scope, caller: &str) -> (String, Vec<Arg>) {
    match kind {
        Kind::Zone => ("SELECT u.full_name FROM `user` u WHERE u.id = ?".to_owned(), vec![Arg::Str(caller.to_owned())]),
        Kind::District => {
            let mut w = Where::default();
            w.and("r.title = ?", [Arg::Str(role::DISTRICT_CAMPUS_LEAD.to_owned())]).and(platform::held_link!("rl"), []);
            let members = scope.members();
            w.and(members.sql(), members.args().iter().cloned());
            let sql = format!(
                "SELECT u.full_name FROM user_role_link rl JOIN role r ON r.id = rl.role_id JOIN `user` u ON u.id = rl.user_id \
                 WHERE {} ORDER BY rl.created_at, u.full_name, rl.id LIMIT 1",
                w.sql()
            );
            (sql, w.args().to_vec())
        }
    }
}

/// The region's [`Figures`] in one query; `month` is the half-open window of "active".
///
/// # Errors
/// A failed query.
pub async fn figures(
    pool: &MySqlPool,
    kind: Kind,
    scope: &Scope,
    caller: &str,
    month: (NaiveDateTime, NaiveDateTime),
) -> sqlx::Result<Figures> {
    let (lead_sql, lead_args) = lead(kind, scope, caller);
    let members = scope.members();
    let sql = format!(
        "SELECT CAST(COUNT(*) AS SIGNED) AS members, CAST(COALESCE(SUM(w.karma), 0) AS SIGNED) AS karma,
                CAST(COALESCE(SUM(EXISTS (SELECT 1 FROM karma_activity_log k WHERE k.user_id = u.id
                    AND k.appraiser_approved = 1 AND k.created_at >= ? AND k.created_at < ?)), 0) AS SIGNED) AS active,
                ({lead_sql}) AS lead_name
           FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id WHERE {}",
        members.sql()
    );
    let args =
        [Arg::Time(month.0), Arg::Time(month.1)].into_iter().chain(lead_args).chain(members.args().iter().cloned());
    platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), args).fetch_one(pool).await
}

/// What a region's [`Figures`] are kept under: the kind, the region's id and, for a zone, the caller.
pub type Key = (Kind, String, Option<String>);

/// The key of `caller`'s figures of `kind` at `home`: a zone's lead is the caller, so a zone's figures are
/// kept per caller; a district's are shared.
///
/// ```
/// use campus::region::Kind;
/// use campus::region::details::key;
/// use campus::scope::Home;
/// let home = Home { college: "c".into(), district_id: "d".into(), district: "D".into(), zone_id: "z".into(), zone: "Z".into() };
/// assert_eq!(key(Kind::Zone, &home, "me"), (Kind::Zone, "z".to_owned(), Some("me".to_owned())));
/// assert_eq!(key(Kind::District, &home, "me"), (Kind::District, "d".to_owned(), None));
/// ```
pub fn key(kind: Kind, home: &Home, caller: &str) -> Key {
    (kind, kind.region_id(home).to_owned(), (kind == Kind::Zone).then(|| caller.to_owned()))
}

/// The region's [`Figures`] from the state's cache, summed for this month on a miss.
///
/// # Errors
/// A failed query (500).
pub async fn kept(st: &CampusState, kind: Kind, home: &Home, caller: &str) -> ApiResult<Figures> {
    let (pool, scope, me) = (st.core.pool.clone(), kind.scope(home), caller.to_owned());
    platform::memo::get_or_build(&st.figures, key(kind, home, caller), "region figures", async move {
        let month = platform::time::month_range(chrono::Utc::now().naive_utc());
        figures(&pool, kind, &scope, &me, month).await
    })
    .await
}

/// The answer's fields, in Django's order.
///
/// ```
/// use campus::region::Kind;
/// use campus::region::details::{Figures, body};
/// use campus::scope::Home;
/// let home = Home { college: "c".into(), district_id: "d".into(), district: "Kollam".into(), zone_id: "z".into(), zone: "South".into() };
/// let f = Figures { members: 3, karma: 0, active: 1, lead: Some("Asha".into()) };
/// assert_eq!(
///     body(Kind::Zone, &home, Some(2), &f).to_string(),
///     r#"{"zone":"South","rank":2,"zonal_lead":"Asha","karma":0,"total_members":3,"active_members":1}"#
/// );
/// let none = Figures { lead: None, ..f };
/// assert_eq!(
///     body(Kind::District, &home, None, &none).to_string(),
///     r#"{"district":"Kollam","zone":"South","rank":null,"district_lead":null,"karma":0,"total_members":3,"active_members":1}"#
/// );
/// ```
pub fn body(kind: Kind, home: &Home, rank: Option<u32>, f: &Figures) -> Value {
    match kind {
        Kind::Zone => json!({
            "zone": home.zone,
            "rank": rank,
            "zonal_lead": f.lead,
            "karma": f.karma,
            "total_members": f.members,
            "active_members": f.active,
        }),
        Kind::District => json!({
            "district": home.district,
            "zone": home.zone,
            "rank": rank,
            "district_lead": f.lead,
            "karma": f.karma,
            "total_members": f.members,
            "active_members": f.active,
        }),
    }
}

/// Every region of `group` on the platform, ranked, from the state's cache.
///
/// # Errors
/// A failed query (500).
pub async fn ranking(st: &CampusState, group: Group) -> ApiResult<Arc<Vec<totals::Total>>> {
    let pool = st.core.pool.clone();
    platform::memo::get_or_build(&st.ranks, group, "region ranking", async move {
        totals::totals(&pool, group, &Scope::Platform).await.map(Arc::new)
    })
    .await
}

/// `GET zonal-details/` or `GET district-details/`.
pub async fn read(kind: Kind, st: &CampusState, user: &AuthUser) -> ApiResult<Response> {
    let home = home_of(st, user, kind).await?;
    let figures = kept(st, kind, &home, user.id()).await?;
    let rank = totals::position(&ranking(st, kind.group()).await?, kind.region_id(&home));
    Ok(envelope::ok(&body(kind, &home, rank, &figures)))
}

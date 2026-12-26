//! KKEM's reads behind the partner key ([`super::partner`], W5-KKM-6):
//! `users/{muid}/` (`KKEMIndividualKarmaAPI`) and `hackathon-stats/`
//! (`HackathonStatsAPI`) here, the bulk list in [`super::bulk`].
//!
//! A member is an active account with a verified DWMS link: `{mu_id,
//! email, jsid, total_karma, interest_groups[{name, karma}]}`. `jsid` is
//! the link value as a number when it parses, else `null` (W5-KKM-16);
//! `total_karma` is the wallet's (0 without one); `interest_groups` lists
//! the member's IG links in link order, one entry per IG name, with the
//! approved karma of that name's tasks, for both reads (W5-KKM-15).

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use platform::db::ACTIVE;
use platform::sql::{IDS, fetch_in};
use platform::{ApiError, ApiResult, envelope};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::IntegrationsState;

/// `users/{muid}/` for a μID without a verified link.
pub const NO_MEMBER: &str = "User not found";

/// The columns of a member row (`u`, `a` the link, `w` the wallet).
pub const MEMBER_COLUMNS: &str =
    "u.id, u.muid, u.email, a.id AS link_id, a.integration_value, COALESCE(w.karma, 0) AS karma";

/// The joins of a member row; binds the DWMS row id.
pub const MEMBER_FROM: &str = "FROM integration_authorization a JOIN `user` u ON u.id = a.user_id
     LEFT JOIN wallet w ON w.user_id = u.id
     WHERE a.integration_id = ? AND a.verified = 1";

/// A verified link and its account.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Member {
    /// `user.id`.
    pub id: String,
    /// `user.muid`.
    pub muid: String,
    /// `user.email`.
    pub email: String,
    /// `integration_authorization.id`.
    pub link_id: String,
    /// `integration_authorization.integration_value`.
    pub integration_value: String,
    /// `wallet.karma`, 0 without a wallet.
    pub karma: i64,
}

/// A link value as Python's `int()` reads it (`null` when it does not
/// parse or does not fit 64 bits).
///
/// ```
/// use integrations::kkem::partner::jsid_value;
/// use serde_json::json;
/// assert_eq!(jsid_value("0042"), json!(42));
/// assert_eq!(jsid_value(" 7 "), json!(7));
/// assert_eq!(jsid_value("1_000"), json!(1000));
/// assert_eq!(jsid_value("DW-7"), json!(null));
/// assert_eq!(jsid_value(""), json!(null));
/// assert_eq!(jsid_value(&"9".repeat(30)), json!(null));
/// ```
pub fn jsid_value(text: &str) -> Value {
    platform::py::int(text).and_then(|n| i64::try_from(n).ok()).map_or(Value::Null, Value::from)
}

/// One member's JSON: `names` are the IG names of their links in link
/// order, `karma` their approved karma by IG name.
///
/// ```
/// use std::collections::HashMap;
/// use integrations::kkem::partner::{Member, item};
/// use serde_json::json;
/// let m = Member { id: "u".into(), muid: "a@mulearn".into(), email: "a@x.org".into(), link_id: "l".into(), integration_value: "12".into(), karma: 50 };
/// let names = vec!["Web".to_owned(), "AI".to_owned(), "Web".to_owned()];
/// let karma = HashMap::from([("AI".to_owned(), 30)]);
/// assert_eq!(item(&m, &names, &karma), json!({
///     "mu_id": "a@mulearn", "email": "a@x.org", "jsid": 12, "total_karma": 50,
///     "interest_groups": [{"name": "Web", "karma": 0}, {"name": "AI", "karma": 30}],
/// }));
/// ```
pub fn item<S: std::hash::BuildHasher>(member: &Member, names: &[String], karma: &HashMap<String, i64, S>) -> Value {
    let mut groups: Vec<Value> = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        if names[..i].contains(name) {
            continue;
        }
        groups.push(json!({"name": name, "karma": karma.get(name).copied().unwrap_or(0)}));
    }
    json!({
        "mu_id": member.muid, "email": member.email, "jsid": jsid_value(&member.integration_value),
        "total_karma": member.karma, "interest_groups": groups,
    })
}

/// The IG names of each user's links, in link order, for `user_ids` (one
/// bounded page).
///
/// # Errors
/// The query fails.
pub async fn ig_names(pool: &MySqlPool, user_ids: &[&str]) -> sqlx::Result<HashMap<String, Vec<String>>> {
    let sql = format!(
        "SELECT l.user_id, g.name FROM user_ig_link l JOIN interest_group g ON g.id = l.ig_id
         WHERE l.user_id IN ({IDS}) ORDER BY l.user_id, l.id"
    );
    let rows: Vec<(String, String)> = fetch_in(pool, &sql, &[], user_ids).await?;
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (user, name) in rows {
        out.entry(user).or_default().push(name);
    }
    Ok(out)
}

/// Each user's approved karma by IG name (IGs sharing a name add up), for
/// `user_ids` (one bounded page).
///
/// # Errors
/// The query fails.
pub async fn ig_karma(pool: &MySqlPool, user_ids: &[&str]) -> sqlx::Result<HashMap<String, HashMap<String, i64>>> {
    let sql = format!(
        "SELECT k.user_id, g.name, CAST(SUM(k.karma) AS SIGNED)
         FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id JOIN interest_group g ON g.id = t.ig_id
         WHERE k.user_id IN ({IDS}) AND k.appraiser_approved = 1
         GROUP BY k.user_id, t.ig_id, g.name"
    );
    let rows: Vec<(String, String, i64)> = fetch_in(pool, &sql, &[], user_ids).await?;
    let mut out: HashMap<String, HashMap<String, i64>> = HashMap::new();
    for (user, name, sum) in rows {
        *out.entry(user).or_default().entry(name).or_default() += sum;
    }
    Ok(out)
}

/// The JSON of `members`, with two grouped reads for the whole page.
///
/// # Errors
/// A query fails.
pub async fn items(pool: &MySqlPool, members: &[Member]) -> sqlx::Result<Vec<Value>> {
    let mut ids: Vec<&str> = members.iter().map(|m| m.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    let (names, karma) = (ig_names(pool, &ids).await?, ig_karma(pool, &ids).await?);
    let none: (Vec<String>, HashMap<String, i64>) = Default::default();
    Ok(members
        .iter()
        .map(|m| item(m, names.get(&m.id).unwrap_or(&none.0), karma.get(&m.id).unwrap_or(&none.1)))
        .collect())
}

/// `GET users/{muid}/`.
pub async fn individual(
    State(st): State<IntegrationsState>,
    headers: HeaderMap,
    Path(muid): Path<String>,
) -> ApiResult<Response> {
    let dwms = super::partner(&st.core.pool, &headers).await?;
    let sql = format!("SELECT {MEMBER_COLUMNS} {MEMBER_FROM} AND u.muid = ? AND {ACTIVE} ORDER BY u.id, a.id LIMIT 1");
    let member: Option<Member> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&dwms.id).bind(&muid).fetch_optional(&st.core.pool).await?;
    let member = member.ok_or_else(|| ApiError::bad(NO_MEMBER))?;
    let mut one = items(&st.core.pool, std::slice::from_ref(&member)).await?;
    Ok(envelope::ok(&one.pop().unwrap_or(Value::Null)))
}

/// The static answer of `hackathon-stats/` (no table holds it).
pub fn hackathon_figures() -> Value {
    let row = |name: &str, registered: u32, shortlisted: u32, criteria: &str, participants: u32, winners: u32| {
        json!({
            "hackathon": name, "registered_people": registered, "shortlisted_people": shortlisted,
            "selection_criteria": criteria, "total_participants": participants, "winning_team_members": winners,
        })
    };
    json!([
        row("GTA CodeStorm", 451, 202, "GitHub, Portfolio", 168, 30),
        row("GTA Sandshore", 1765, 150, "Phase 1 scrutiny by task submission", 110, 29),
        row(
            "Beyond Us",
            374,
            203,
            "Mainly focused on final years or 2023 Graduates. Also checked GitHub Profile and Behance",
            143,
            19
        ),
    ])
}

/// `GET hackathon-stats/`.
pub async fn hackathon_stats(State(st): State<IntegrationsState>, headers: HeaderMap) -> ApiResult<Response> {
    super::partner(&st.core.pool, &headers).await?;
    Ok(envelope::ok(&hackathon_figures()))
}

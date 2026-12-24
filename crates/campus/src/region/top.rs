//! `GET top-districts/` and `GET top-campus/`: Django's `ZonalTopThreeDistrictAPI` and
//! `DistrictTopThreeCampusAPI`.
//!
//! The region's three districts (zonal) or colleges (district) with the most member karma, in rank order,
//! ties by name then id ([`crate::scope::totals`]). Django summed every verified link's wallet (suspended
//! accounts too, and twice for two links), and sent the three in database order (W3-ZD-4, W3-ZD-7).

use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use serde_json::{Value, json};

use super::{Kind, home_of};
use crate::CampusState;
use crate::scope::totals::{self, Total};

/// How many the chart shows.
pub const TOP: usize = 3;

/// One chart entry in Django's keys: `{district, rank, karma}` (zonal) or `{rank, campus_code, karma}`
/// (district, a college's code).
///
/// ```
/// use campus::region::Kind;
/// use campus::region::top::entry;
/// use campus::scope::totals::Total;
/// let t = Total { id: "x".into(), name: "KTM".into(), karma: 7 };
/// assert_eq!(entry(Kind::Zone, 1, &t).to_string(), r#"{"district":"KTM","rank":1,"karma":7}"#);
/// assert_eq!(entry(Kind::District, 2, &t).to_string(), r#"{"rank":2,"campus_code":"KTM","karma":7}"#);
/// ```
pub fn entry(kind: Kind, rank: usize, t: &Total) -> Value {
    match kind {
        Kind::Zone => json!({"district": t.name, "rank": rank, "karma": t.karma}),
        Kind::District => json!({"rank": rank, "campus_code": t.name, "karma": t.karma}),
    }
}

/// The first [`TOP`] of `ranked`, numbered from 1.
///
/// ```
/// use campus::region::Kind;
/// use campus::region::top::chart;
/// use campus::scope::totals::Total;
/// let t = |n: &str, k| Total { id: n.into(), name: n.into(), karma: k };
/// let got = chart(Kind::Zone, &[t("a", 9), t("b", 5), t("c", 5), t("d", 1)]);
/// assert_eq!(got.len(), 3);
/// assert_eq!((got[2]["district"].as_str(), got[2]["rank"].as_u64()), (Some("c"), Some(3)));
/// ```
pub fn chart(kind: Kind, ranked: &[Total]) -> Vec<Value> {
    ranked.iter().take(TOP).enumerate().map(|(i, t)| entry(kind, i + 1, t)).collect()
}

/// `GET top-districts/` or `GET top-campus/`.
pub async fn read(kind: Kind, st: &CampusState, user: &AuthUser) -> ApiResult<Response> {
    let home = home_of(st, user, kind).await?;
    let ranked = totals::totals(&st.core.pool, kind.child(), &kind.scope(&home)).await?;
    Ok(envelope::ok(&chart(kind, &ranked)))
}

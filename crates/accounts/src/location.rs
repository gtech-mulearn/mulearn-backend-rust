//! `GET register/location/?q=`: the signup form's place search
//! (`LocationSearchView`). Public, the token ignored.
//!
//! `q` is split at commas; a district matches when its name, its state's or
//! its country's contains any of the terms (case and accents folded by the
//! collation). The answer is a bare list of at most seven
//! `{id, location: "district, state, country"}`, by district name and id.
//!
//! W2-REG-14: Django kept empty terms (`"a,,b"` matched every district),
//! took any number of them, had no order and no limit on callers. Here
//! empty terms are dropped, the first [`MAX_TERMS`] count, and a client
//! gets [`RATE`] searches a minute.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::pagination::query_last;
use platform::search::any_contains;
use platform::sql::Arg;
use platform::throttle::{Limiter, Rate};
use platform::{bind_args, py};
use serde_json::json;

use crate::AccountsState;

/// Searches allowed per client and minute.
pub const RATE: Rate = Rate::per_minute(60);
/// Terms of `q` that count.
pub const MAX_TERMS: usize = 5;
/// Districts shown at most.
pub const MAX_RESULTS: u32 = 7;
/// Django's answer to a missing `q`.
pub const REQUIRED: &str = "Query parameter 'q' is required";

/// The search limiter at `factor` times [`RATE`].
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("register_location", RATE.times(factor))
}

/// The terms of `q`: trimmed, empty ones dropped, at most [`MAX_TERMS`].
///
/// ```
/// use accounts::location::terms;
/// assert_eq!(terms(" Kochi , ,Kerala,"), ["Kochi", "Kerala"]);
/// assert_eq!(terms("a,b,c,d,e,f"), ["a", "b", "c", "d", "e"]);
/// assert!(terms(" , ").is_empty());
/// ```
pub fn terms(q: &str) -> Vec<&str> {
    q.split(',').map(py::strip).filter(|t| !t.is_empty()).take(MAX_TERMS).collect()
}

/// `GET location/`.
pub async fn search(
    State(st): State<AccountsState>,
    ClientIp(ip): ClientIp,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    st.location.check(&ip.to_string())?;
    let q = query_last(raw.as_deref(), "q").unwrap_or_default();
    let terms = terms(&q);
    if terms.is_empty() {
        return Err(ApiError::bad(REQUIRED));
    }
    let (mut ors, mut args): (Vec<String>, Vec<Arg>) = (Vec::new(), Vec::new());
    for term in terms {
        let (sql, patterns) = any_contains(&["d.name", "s.name", "c.name"], term);
        ors.push(sql);
        args.extend(patterns);
    }
    let sql = format!(
        "SELECT d.id, d.name, s.name, c.name FROM district d JOIN zone z ON z.id = d.zone_id
           JOIN state s ON s.id = z.state_id JOIN country c ON c.id = s.country_id
          WHERE {} ORDER BY d.name, d.id LIMIT {MAX_RESULTS}",
        ors.join(" OR ")
    );
    let rows: Vec<(String, String, String, String)> =
        bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args).fetch_all(&st.core.pool).await?;
    let found: Vec<_> = rows
        .into_iter()
        .map(|(id, district, state, country)| json!({"id": id, "location": format!("{district}, {state}, {country}")}))
        .collect();
    Ok(envelope::ok(&found))
}

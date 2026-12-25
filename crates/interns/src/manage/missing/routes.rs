//! `reviews/timesheets/missing/`, `reviews/monthly/missing/` and their CSV
//! exports (Django `manage/reviews/review_views.py`).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{Datelike, Duration, NaiveDate};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::pagination::{PageQuery, page_window, query_last};
use serde_json::{Value, json};

use super::{daily, missing_days, missing_months, monthly, scoped};
use crate::InternsState;
use crate::manage::Scope;
use crate::manage::csv::{Rows, download};
use crate::reviews::window::{Window, for_month, previous};

/// `DAILY_EXPORT_MAX_DAYS`.
pub const MAX_DAYS: i64 = 92;
/// `MONTHLY_EXPORT_MAX_MONTHS`.
pub const MAX_MONTHS: usize = 24;

/// `date.fromisoformat`: exactly `YYYY-MM-DD`.
///
/// ```
/// use interns::manage::missing::routes::iso_date;
/// assert!(iso_date("2026-01-05").is_some());
/// assert!(iso_date("2026-1-5").is_none());
/// assert!(iso_date("2026-02-30").is_none());
/// ```
pub fn iso_date(text: &str) -> Option<NaiveDate> {
    let b = text.as_bytes();
    let shape = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    shape.then(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()).flatten()
}

/// `_parse_month`: `YYYY-MM` (more parts ignored), years 2000–2100.
///
/// ```
/// use interns::manage::missing::routes::parse_month;
/// assert_eq!(parse_month(Some("2026-03"), (1, 1)), Some((2026, 3)));
/// assert_eq!(parse_month(Some("2026-3-x"), (1, 1)), Some((2026, 3)));
/// assert_eq!(parse_month(None, (2025, 12)), Some((2025, 12)));
/// assert_eq!(parse_month(Some("2026"), (1, 1)), None);
/// assert_eq!(parse_month(Some("1999-01"), (1, 1)), None);
/// ```
pub fn parse_month(value: Option<&str>, default: (i32, u32)) -> Option<(i32, u32)> {
    let Some(value) = value.filter(|v| !v.is_empty()) else { return Some(default) };
    let mut parts = value.split('-').map(platform::py::int);
    let (Some(Some(y)), Some(Some(m))) = (parts.next(), parts.next()) else { return None };
    let ok = (2000..=2100).contains(&y) && (1..=12).contains(&m);
    ok.then(|| (i32::try_from(y).unwrap_or(0), u32::try_from(m).unwrap_or(0)))
}

fn months(first: (i32, u32), last: (i32, u32)) -> Vec<Window> {
    let mut out = Vec::new();
    let (mut y, mut m) = first;
    while (y, m) <= last {
        out.push(for_month(y, m));
        (y, m) = if m < 12 { (y, m + 1) } else { (y + 1, 1) };
    }
    out
}

/// The page of `items` the query asks for, `search` matching name or μID.
fn paged(items: Vec<Value>, raw: Option<&str>, head: Value) -> Response {
    let q = PageQuery::parse(raw);
    let items: Vec<Value> = match q.search.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => {
            let needle = s.to_lowercase();
            let hit = |v: &Value, k: &str| v[k].as_str().is_some_and(|t| t.to_lowercase().contains(&needle));
            items.into_iter().filter(|v| hit(v, "full_name") || hit(v, "muid")).collect()
        }
        None => items,
    };
    let (range, pagination) = page_window(items.len(), &q);
    let mut body = head;
    body["data"] = Value::Array(items[range].to_vec());
    body["pagination"] = serde_json::to_value(&pagination).unwrap_or(Value::Null);
    ok(&body)
}

/// `GET reviews/timesheets/missing/`: one day's missing timesheets.
pub async fn timesheets(
    State(st): State<InternsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let raw = raw.as_deref();
    let today = st.ist_today();
    let day = match query_last(raw, "date").filter(|v| !v.is_empty()) {
        None => today,
        Some(v) => iso_date(&v).ok_or_else(|| ApiError::bad("Invalid date. Use YYYY-MM-DD."))?,
    };
    if day > today {
        return Err(ApiError::bad("That day hasn't come yet."));
    }
    let s = scoped(&st.core.pool, &scope, query_last(raw, "team_id"), (day, day)).await?;
    let (done, leave) = daily(&st.core.pool, &s, (day, day)).await?;
    let mut items = missing_days(&s.rows, s.team.as_deref(), &done, &leave, (day, day));
    items.sort_by_key(|(_, r, _)| r.name_key());
    let on_leave = query_last(raw, "on_leave").unwrap_or_default().to_lowercase();
    if on_leave == "true" || on_leave == "false" {
        items.retain(|(_, _, kind)| kind.is_some() == (on_leave == "true"));
    }
    let data = items
        .iter()
        .map(|(_, r, kind)| {
            let mut v = r.person();
            v["on_leave"] = json!(kind.is_some());
            v["leave_type"] = json!(kind);
            v
        })
        .collect();
    let head = json!({
        "date": day.to_string(),
        "is_weekend": day.weekday().num_days_from_monday() > 4,
        "can_still_submit": day >= today - Duration::days(1),
    });
    Ok(paged(data, raw, head))
}

/// `GET reviews/timesheets/missing/export/`: the CSV for `from..to`.
pub async fn timesheets_export(
    State(st): State<InternsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let raw = raw.as_deref();
    let today = st.ist_today();
    let bad = || ApiError::bad("from and to must be dates (YYYY-MM-DD).");
    let first = match query_last(raw, "from").filter(|v| !v.is_empty()) {
        Some(v) => iso_date(&v).ok_or_else(bad)?,
        None => today,
    };
    let last = match query_last(raw, "to").filter(|v| !v.is_empty()) {
        Some(v) => iso_date(&v).ok_or_else(bad)?,
        None => first,
    };
    if first > last {
        return Err(ApiError::bad("from can't be after to."));
    }
    if last > today {
        return Err(ApiError::bad("to can't be in the future."));
    }
    if (last - first).num_days() + 1 > MAX_DAYS {
        return Err(ApiError::bad(format!("At most {MAX_DAYS} days per export.")));
    }
    let s = scoped(&st.core.pool, &scope, query_last(raw, "team_id"), (first, last)).await?;
    let (done, leave) = daily(&st.core.pool, &s, (first, last)).await?;
    let mut items = missing_days(&s.rows, s.team.as_deref(), &done, &leave, (first, last));
    items.sort_by_key(|(d, r, _)| (*d, r.team_name.clone(), r.name_key()));
    let yes = |b: bool| if b { "Yes" } else { "No" }.to_owned();
    let rows = items
        .into_iter()
        .map(|(d, r, kind)| {
            vec![
                d.to_string(),
                d.format("%a").to_string(),
                yes(d.weekday().num_days_from_monday() > 4),
                r.full_name.clone().unwrap_or_default(),
                r.muid.clone(),
                r.team_name.clone(),
                r.team_code.clone(),
                r.intern_status.clone(),
                yes(kind.is_some()),
                kind.unwrap_or_default(),
            ]
        })
        .collect();
    let header =
        ["Date", "Day", "Weekend", "Full Name", "MuID", "Team", "Team Code", "Status", "On Leave", "Leave Type"];
    Ok(download(&format!("missing_timesheets_{first}_to_{last}"), &header, Rows::new(rows)))
}

/// `GET reviews/monthly/missing/`: one month's missing reviews.
pub async fn monthly_missing(
    State(st): State<InternsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let raw = raw.as_deref();
    let today = st.ist_today();
    let (ly, lm) = previous(today.year(), today.month());
    let number = |key: &str, default: i64| match query_last(raw, key).filter(|v| !v.is_empty()) {
        None => Some(i128::from(default)),
        Some(v) => platform::py::int(&v),
    };
    let (Some(year), Some(month)) = (number("year", i64::from(ly)), number("month", i64::from(lm))) else {
        return Err(ApiError::bad("year and month must be numbers."));
    };
    if !((2000..=2100).contains(&year) && (1..=12).contains(&month)) {
        return Err(ApiError::bad("Use a year from 2000 to 2100 and a month from 1 to 12."));
    }
    let (year, month) = (i32::try_from(year).unwrap_or(0), u32::try_from(month).unwrap_or(0));
    if (year, month) > (today.year(), today.month()) {
        return Err(ApiError::bad("That month hasn't started yet."));
    }
    let w = for_month(year, month);
    let s = scoped(&st.core.pool, &scope, query_last(raw, "team_id"), (w.period_start, w.closes_on)).await?;
    let (done, leave) = monthly(&st.core.pool, &s, (w.period_start, w.period_end)).await?;
    let mut items = missing_months(&s.rows, s.team.as_deref(), &done, &leave, &[w]);
    items.sort_by_key(|(_, r, _)| r.name_key());
    let data = items
        .iter()
        .map(|(_, r, days)| {
            let mut v = r.person();
            v["leave_days"] = json!(days);
            v
        })
        .collect();
    let head = json!({"year": year, "month": month, "window_open": w.opens_on <= today && today <= w.closes_on});
    Ok(paged(data, raw, head))
}

/// `GET reviews/monthly/missing/export/`: the CSV for `from..to` months.
pub async fn monthly_export(
    State(st): State<InternsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let raw = raw.as_deref();
    let today = st.ist_today();
    let default = previous(today.year(), today.month());
    let first = parse_month(query_last(raw, "from").as_deref(), default);
    let last = parse_month(query_last(raw, "to").as_deref(), first.unwrap_or(default));
    let (Some(first), Some(last)) = (first, last) else {
        return Err(ApiError::bad("from and to must be months (YYYY-MM)."));
    };
    if first > last {
        return Err(ApiError::bad("from can't be after to."));
    }
    if last > (today.year(), today.month()) {
        return Err(ApiError::bad("to can't be a month that hasn't started yet."));
    }
    let windows = months(first, last);
    if windows.len() > MAX_MONTHS {
        return Err(ApiError::bad(format!("At most {MAX_MONTHS} months per export.")));
    }
    let (start, end) = (windows[0].period_start, windows[windows.len() - 1].period_end);
    let close = windows.iter().map(|w| w.closes_on).max().unwrap_or(end);
    let s = scoped(&st.core.pool, &scope, query_last(raw, "team_id"), (start, close)).await?;
    let (done, leave) = monthly(&st.core.pool, &s, (start, end)).await?;
    let mut items = missing_months(&s.rows, s.team.as_deref(), &done, &leave, &windows);
    items.sort_by_key(|(w, r, _)| (w.year, w.month, r.team_name.clone(), r.name_key()));
    let rows = items
        .into_iter()
        .map(|(w, r, days)| {
            vec![
                format!("{}-{:02}", w.year, w.month),
                r.full_name.clone().unwrap_or_default(),
                r.muid.clone(),
                r.team_name.clone(),
                r.team_code.clone(),
                r.intern_status.clone(),
                days.to_string(),
            ]
        })
        .collect();
    let name = format!("missing_monthly_reviews_{}-{:02}_to_{}-{:02}", first.0, first.1, last.0, last.1);
    Ok(download(&name, &["Month", "Full Name", "MuID", "Team", "Team Code", "Status", "Leave Days"], Rows::new(rows)))
}

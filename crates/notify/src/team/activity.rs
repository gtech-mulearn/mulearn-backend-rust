//! `GET notification/activity-log/`: the team's announcement and push
//! changes, newest first, paged like every list (`pageIndex`, `perPage`,
//! `sortBy=created_at`).
//!
//! Filters: `action` (one of [`ACTION_LABELS`], else 400 "Unknown
//! action"), `actor` (a muid, compared exactly, not by the column's
//! case- and accent-folding collation), `from` and `to` (`YYYY-MM-DD` UTC
//! days, `to` inclusive, else 400 "Dates must be YYYY-MM-DD").
//!
//! Changes from Django:
//! - The `actor` filter finds a suspended actor's rows; Django looked the
//!   muid up among active users only, so a suspended team member's changes
//!   vanished from a filtered log (W2-NTF-30).
//! - `to=9999-12-31` means no upper bound; Django answered 500 (W2-NTF-31).

use std::collections::HashMap;
use std::fmt::Write as _;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{Datelike as _, Duration, NaiveDateTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{List, respond};
use platform::pagination::{SortMap, query_last};
use platform::py;
use platform::sql::{Arg, IDS, fetch_in};
use platform::time::{py_isoformat_utc, strptime_ymd};
use serde_json::{Map, Value, json};
use sqlx::FromRow;

use super::require;
use crate::NotifyState;

/// Every action the log shows and its label (Django's `ACTION_LABELS`).
pub const ACTION_LABELS: [(&str, &str); 10] = [
    ("NOTIF_BROADCAST_CREATE", "Created announcement"),
    ("NOTIF_BROADCAST_SEND", "Sent announcement to everyone"),
    ("NOTIF_BROADCAST_UPDATE", "Edited announcement"),
    ("NOTIF_BROADCAST_DELETE", "Deleted announcement"),
    ("NOTIF_BROADCAST_DEL_ALL", "Deleted all announcements"),
    ("PUSH_CAMPAIGN_CREATE", "Created push campaign"),
    ("PUSH_CAMPAIGN_SEND", "Sent push campaign"),
    ("PUSH_CAMPAIGN_CANCEL", "Cancelled push campaign"),
    ("PUSH_TEST_SEND", "Sent test push"),
    ("PUSH_CONFIG_UPDATE", "Changed push settings"),
];

/// The table campaign rows are logged under.
const CAMPAIGN_ENTITY: &str = "push_campaign";

/// The fixed SQL of the list (alias `l`, the actor `u`).
const LIST: List<'static> = List {
    count_from: "FROM system_action_log l",
    select: "SELECT l.id, CAST(l.action_type AS CHAR) AS action_type, u.full_name, u.muid, l.entity_name, l.entity_id, \
             CAST(l.old_data AS CHAR) AS old_data, CAST(l.new_data AS CHAR) AS new_data, l.created_at \
             FROM system_action_log l JOIN `user` u ON u.id = l.actor_user_id",
    sort: SortMap(&[("created_at", &["l.created_at"])]),
    tiebreak: "l.id",
    default_order: "l.created_at DESC, l.id DESC",
};

#[derive(FromRow)]
struct LogRow {
    id: String,
    action_type: String,
    full_name: Option<String>,
    muid: Option<String>,
    entity_name: String,
    entity_id: String,
    old_data: Option<String>,
    new_data: Option<String>,
    created_at: NaiveDateTime,
}

#[derive(FromRow)]
struct Campaign {
    id: String,
    status: String,
    target_count: i64,
    sent_count: i64,
    skipped_count: i64,
    failed_count: i64,
}

/// `GET notification/activity-log/`.
pub async fn activity_log(
    State(st): State<NotifyState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let raw = raw.as_deref();
    let actions: Vec<String> = ACTION_LABELS.iter().map(|(a, _)| format!("'{a}'")).collect();
    let mut filter = format!("l.action_type IN ({})", actions.join(", "));
    let mut args = Vec::new();
    if let Some(action) = query_last(raw, "action").filter(|a| !a.is_empty()) {
        if !ACTION_LABELS.iter().any(|(a, _)| *a == action) {
            return Err(ApiError::bad("Unknown action"));
        }
        filter.push_str(" AND l.action_type = ?");
        args.push(Arg::Str(action));
    }
    if let Some(actor) = query_last(raw, "actor").filter(|a| !a.is_empty()) {
        let ids = actor_ids(&st, &actor).await?;
        let _ = write!(filter, " AND l.actor_user_id IN ({})", platform::sql::marks(ids.len().max(1)));
        args.extend(if ids.is_empty() {
            vec![Arg::Str(String::new())]
        } else {
            ids.into_iter().map(Arg::Str).collect()
        });
    }
    let day = |key: &str| -> Result<Option<NaiveDateTime>, ApiError> {
        match query_last(raw, key).filter(|v| !v.is_empty()) {
            None => Ok(None),
            Some(v) => strptime_ymd(&v)
                .map(|d| Some(d.and_hms_opt(0, 0, 0).unwrap_or_default()))
                .ok_or_else(|| ApiError::bad("Dates must be YYYY-MM-DD")),
        }
    };
    if let Some(from) = day("from")? {
        filter.push_str(" AND l.created_at >= ?");
        args.push(Arg::Time(from));
    }
    // The day after 9999-12-31 is past Python's (and MySQL's) last year: no bound.
    let after = |to: NaiveDateTime| Some(to + Duration::days(1)).filter(|next| next.year() <= 9999);
    if let Some(next) = day("to")?.and_then(after) {
        filter.push_str(" AND l.created_at < ?");
        args.push(Arg::Time(next));
    }
    let page = LIST.fetch::<LogRow>(&st.core.pool, raw, &filter, &args).await?;
    let campaigns = campaigns(&st, &page.rows).await?;
    let data: Vec<Value> = page.rows.iter().map(|r| item(r, &campaigns)).collect();
    Ok(respond(&data, &page.pagination))
}

/// Ids of every user whose muid is exactly `muid`, suspended ones included.
async fn actor_ids(st: &NotifyState, muid: &str) -> Result<Vec<String>, ApiError> {
    let found: Vec<(String, String)> =
        sqlx::query_as("SELECT id, muid FROM `user` WHERE muid = ?").bind(muid).fetch_all(&st.core.pool).await?;
    Ok(found.into_iter().filter(|(_, m)| m == muid).map(|(id, _)| id).collect())
}

/// Live counts of the page's campaigns, by id, in one query.
async fn campaigns(st: &NotifyState, rows: &[LogRow]) -> Result<HashMap<String, Value>, ApiError> {
    let mut ids: Vec<&str> =
        rows.iter().filter(|r| r.entity_name == CAMPAIGN_ENTITY).map(|r| r.entity_id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    let sql = format!(
        "SELECT id, status, target_count, sent_count, skipped_count, failed_count FROM push_campaign WHERE id IN ({IDS})"
    );
    let found: Vec<Campaign> = fetch_in(&st.core.pool, &sql, &[], &ids).await?;
    Ok(found
        .into_iter()
        .map(|c| {
            let counts = json!({
                "status": c.status,
                "target_count": c.target_count,
                "sent_count": c.sent_count,
                "skipped_count": c.skipped_count,
                "failed_count": c.failed_count,
            });
            (c.id, counts)
        })
        .collect())
}

/// A stored JSON column; text MySQL cannot have written reads as null.
fn parse(text: Option<&str>) -> Value {
    text.and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null)
}

/// One log item.
fn item(r: &LogRow, campaigns: &HashMap<String, Value>) -> Value {
    let stored_old = parse(r.old_data.as_deref());
    let stored_new = parse(r.new_data.as_deref());
    let empty = Map::new();
    let old = stored_old.as_object().unwrap_or(&empty);
    let new_all = stored_new.as_object().unwrap_or(&empty);
    let audit = new_all.get("_audit").and_then(Value::as_object).unwrap_or(&empty);
    let new: Map<String, Value> =
        new_all.iter().filter(|(k, _)| *k != "_audit").map(|(k, v)| (k.clone(), v.clone())).collect();
    let label = ACTION_LABELS.iter().find(|(a, _)| *a == r.action_type).map_or("", |(_, l)| l);
    json!({
        "id": r.id,
        "action": r.action_type,
        "label": label,
        "actor": {"full_name": r.full_name, "muid": r.muid},
        "roles": audit.get("roles").filter(|v| v.is_array()).cloned().unwrap_or_else(|| json!([])),
        "title": title(r, &new, old, audit),
        "entity_name": r.entity_name,
        "entity_id": r.entity_id,
        "campaign": if r.entity_name == CAMPAIGN_ENTITY { campaigns.get(&r.entity_id).cloned() } else { None },
        "audience_size": audit.get("audience_size"),
        "audience_label": audit.get("audience_label"),
        "created_at": py_isoformat_utc(r.created_at),
        "old_data": stored_old,
        "new_data": if stored_new.is_null() { Value::Null } else { Value::Object(new) },
    })
}

/// Django's `_title`: the deleted count, "Push settings", or the first
/// truthy of the new title, the old one and the logged one.
fn title(r: &LogRow, new: &Map<String, Value>, old: &Map<String, Value>, audit: &Map<String, Value>) -> Value {
    if r.action_type == "NOTIF_BROADCAST_DEL_ALL" {
        let count = old.get("count").map_or_else(|| "0".to_owned(), py::to_str);
        return Value::from(format!("{count} announcements"));
    }
    if r.entity_name == "push_config" {
        return Value::from("Push settings");
    }
    [new.get("title"), old.get("title")]
        .into_iter()
        .flatten()
        .find(|v| py::truthy(v))
        .or_else(|| audit.get("title"))
        .cloned()
        .unwrap_or(Value::Null)
}

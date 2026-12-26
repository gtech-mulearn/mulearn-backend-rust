//! Django's `api/push/sender.deliver` for one chunk of users: a fixed
//! number of queries whatever the chunk's size (no N+1).
//!
//! 1. A user who already has a `sent` or `failed` row under the key is
//!    dropped.
//! 2. Their preferences, active devices and sends of the last 24 hours go
//!    through [`policy::decide`]; a skip writes a row under
//!    `<key>~<status>:<YYYYmmddHH>`, a quiet-hours deferral is returned.
//! 3. Their tokens take their share of the per-minute budget in Django's
//!    cache (`push:rate:<minute>`, shared with the Python workers); over
//!    it, nothing is sent and the wait is returned.
//! 4. W5-CEL-8: each user is claimed first with a `sent` row (the unique
//!    `(user_id, dedupe_key)` lets one delivery win), and only claimed users
//!    are sent to: two deliveries of one chunk never send twice. Django
//!    sent first and wrote the rows after, so a retry or a second worker in
//!    between sent again. A user every device failed for is then marked
//!    `failed`.
//! 5. Identical messages go together, up to 500 tokens per FCM batch; dead
//!    tokens are retired and other failures counted
//!    (`notify::push::sender::keep_books`).

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use platform::Core;
use platform::fcm::{Fcm, MAX_TOKENS_PER_CALL, TokenResult};
use platform::sql::marks;
use serde_json::{Map, Value, json};

use super::policy::{self, Checks, Decision, Facts, Source};
use crate::registry::JobError;

/// One `user_push_preference` row: user, push, engagement, muted JSON, quiet start and end, zone.
type PrefRow = (String, bool, bool, Option<String>, i16, i16, String);

/// One push to one user.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// Title (cut to 100 characters when sent).
    pub title: String,
    /// Body (cut to 240).
    pub body: String,
    /// The app route.
    pub route: Option<String>,
    /// Extra data for the app.
    pub data: Map<String, Value>,
    /// The copy version, `<RULE>:<key>`.
    pub variant: Option<String>,
}

/// What one user gets, under which dedupe key.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// `user.id`.
    pub user: String,
    /// The message.
    pub message: Message,
    /// The dedupe key.
    pub key: String,
}

/// How a delivery is made and logged.
#[derive(Debug, Clone, Copy)]
pub struct Options<'a> {
    /// `push_delivery_log.source`.
    pub source: Source,
    /// `push_delivery_log.kind`.
    pub kind: &'a str,
    /// The campaign, for its rows.
    pub campaign_id: Option<&'a str>,
    /// Quiet hours and categories.
    pub checks: Checks<'a>,
}

/// What a delivery did (`DeliveryResult`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Delivered {
    /// Users who got it on at least one device.
    pub sent: i64,
    /// Users every device failed for.
    pub failed: i64,
    /// Skips by status.
    pub skipped: BTreeMap<&'static str, i64>,
    /// Users to try again when their quiet hours end.
    pub deferred: Vec<(String, DateTime<Utc>)>,
    /// Seconds to wait when the budget was spent (nothing was sent).
    pub retry_after: i64,
}

impl Delivered {
    /// Every skip.
    pub fn skipped_total(&self) -> i64 {
        self.skipped.values().sum()
    }
}

/// One `push_delivery_log` row.
struct Row<'a> {
    id: String,
    user: &'a str,
    key: String,
    status: &'static str,
    message: &'a Message,
    devices: usize,
}

/// Sends `plans` (one chunk) at `now`.
///
/// # Errors
/// The database fails (worth a retry: claimed users are not sent twice).
pub async fn deliver(
    core: &Core,
    fcm: &Fcm,
    config: &Value,
    plans: Vec<Plan>,
    opts: &Options<'_>,
    now: DateTime<Utc>,
) -> Result<Delivered, JobError> {
    let mut out = Delivered::default();
    let mut seen = HashSet::new();
    let plans: Vec<Plan> =
        plans.into_iter().filter(|p| !p.user.is_empty() && !p.key.is_empty() && seen.insert(p.user.clone())).collect();
    if plans.is_empty() {
        return Ok(out);
    }
    if !core.settings.push_configured {
        out.skipped.insert("skipped_disabled", i64::try_from(plans.len()).unwrap_or(i64::MAX));
        return Ok(out);
    }
    let mut conn = core.pool.acquire().await?;
    let done = done(&mut conn, &plans).await?;
    let plans: Vec<Plan> = plans.into_iter().filter(|p| !done.contains(&(p.user.clone(), p.key.clone()))).collect();
    if plans.is_empty() {
        return Ok(out);
    }
    let global = &config["global"];
    let users: Vec<&str> = plans.iter().map(|p| p.user.as_str()).collect();
    let facts = facts(&mut conn, &users, global, now).await?;
    let (mut to_send, mut skips) = (Vec::new(), Vec::new());
    for plan in &plans {
        match policy::decide(&facts[plan.user.as_str()], opts.source, global, now, opts.checks) {
            Decision::Send => to_send.push(plan),
            Decision::Deferred(eta) => out.deferred.push((plan.user.clone(), eta)),
            Decision::Skip(status) => {
                *out.skipped.entry(status).or_default() += 1;
                let key = format!("{}~{status}:{}", plan.key, now.format("%Y%m%d%H"));
                skips.push(Row { id: new_id(), user: &plan.user, key, status, message: &plan.message, devices: 0 });
            }
        }
    }
    insert(&mut conn, &skips, opts, now).await?;
    if to_send.is_empty() {
        return Ok(out);
    }
    let sending: Vec<&str> = to_send.iter().map(|p| p.user.as_str()).collect();
    let tokens = tokens(&mut conn, &sending).await?;
    let total: usize = tokens.values().map(Vec::len).sum();
    if let Some(wait) = reserve(core, global, total, now).await {
        out.retry_after = wait;
        return Ok(out);
    }
    let claims: Vec<Row<'_>> = to_send
        .iter()
        .map(|p| Row {
            id: new_id(),
            user: &p.user,
            key: p.key.clone(),
            status: "sent",
            message: &p.message,
            devices: tokens.get(p.user.as_str()).map_or(0, Vec::len),
        })
        .collect();
    insert(&mut conn, &claims, opts, now).await?;
    let claimed = claimed(&mut conn, &claims).await?;
    let mut groups: BTreeMap<String, (&Message, &str, Vec<&str>)> = BTreeMap::new();
    for p in to_send.iter().filter(|p| claimed.contains(p.user.as_str())) {
        let m = &p.message;
        let group = json!([m.title, m.body, m.route.as_deref().unwrap_or(""), p.key, m.data, m.variant]).to_string();
        groups.entry(group).or_insert_with(|| (m, p.key.as_str(), Vec::new())).2.push(p.user.as_str());
    }
    let (mut ok_users, mut outcomes) = (HashSet::new(), Vec::new());
    for (m, key, users) in groups.values() {
        let owner: Vec<(&str, &str)> =
            users.iter().flat_map(|u| tokens.get(*u).into_iter().flatten().map(move |t| (t.as_str(), *u))).collect();
        for batch in owner.chunks(MAX_TOKENS_PER_CALL) {
            for o in send(fcm, batch, m, key, opts).await {
                if o.ok
                    && let Some((_, u)) = batch.iter().find(|(t, _)| *t == o.token)
                {
                    ok_users.insert(*u);
                }
                outcomes.push(o);
            }
        }
    }
    let failed: Vec<&str> = claims
        .iter()
        .filter(|r| claimed.contains(r.user) && !ok_users.contains(r.user))
        .map(|r| r.id.as_str())
        .collect();
    if !failed.is_empty() {
        let sql = format!("UPDATE push_delivery_log SET status = 'failed' WHERE id IN ({})", marks(failed.len()));
        failed.iter().fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, id| q.bind(*id)).execute(&mut *conn).await?;
    }
    out.sent = i64::try_from(claimed.len() - failed.len()).unwrap_or(0);
    out.failed = i64::try_from(failed.len()).unwrap_or(0);
    notify::push::sender::keep_books(&mut conn, &outcomes).await?;
    Ok(out)
}

/// A new row id.
fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The `(user, key)` pairs of `plans` already `sent` or `failed`.
async fn done(conn: &mut sqlx::MySqlConnection, plans: &[Plan]) -> sqlx::Result<HashSet<(String, String)>> {
    let users: Vec<&str> = plans.iter().map(|p| p.user.as_str()).collect();
    let keys: Vec<&str> = plans.iter().map(|p| p.key.as_str()).collect::<HashSet<_>>().into_iter().collect();
    let sql = format!(
        "SELECT user_id, dedupe_key FROM push_delivery_log WHERE user_id IN ({}) AND dedupe_key IN ({}) \
         AND status IN ('sent', 'failed')",
        marks(users.len()),
        marks(keys.len())
    );
    let q = users.iter().chain(&keys).fold(sqlx::query_as(sqlx::AssertSqlSafe(sql)), |q, v| q.bind(*v));
    Ok(q.fetch_all(conn).await?.into_iter().collect())
}

/// `_facts_for`: three queries for the whole chunk.
async fn facts(
    conn: &mut sqlx::MySqlConnection,
    users: &[&str],
    global: &Value,
    now: DateTime<Utc>,
) -> sqlx::Result<HashMap<String, Facts>> {
    let mut facts: HashMap<String, Facts> = users.iter().map(|u| ((*u).to_owned(), Facts::defaults(global))).collect();
    let ids = marks(users.len());
    let sql = format!(
        "SELECT user_id, push_enabled, engagement_enabled, CAST(muted_categories AS CHAR), quiet_start, quiet_end, \
         timezone FROM user_push_preference WHERE user_id IN ({ids})"
    );
    let prefs: Vec<PrefRow> =
        users.iter().fold(sqlx::query_as(sqlx::AssertSqlSafe(sql)), |q, u| q.bind(*u)).fetch_all(&mut *conn).await?;
    for (user, push, engagement, muted, start, end, tz) in prefs {
        if let Some(f) = facts.get_mut(&user) {
            let muted: Value = muted.and_then(|m| serde_json::from_str(&m).ok()).unwrap_or(Value::Null);
            f.push_enabled = push;
            f.engagement_enabled = engagement;
            f.muted = muted.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
            (f.quiet_start, f.quiet_end, f.timezone) = (start.clamp(0, 23) as u32, end.clamp(0, 23) as u32, tz);
        }
    }
    let sql = format!(
        "SELECT user_id, COUNT(*) FROM user_push_device WHERE user_id IN ({ids}) AND is_active = 1 GROUP BY user_id"
    );
    let devices: Vec<(String, i64)> =
        users.iter().fold(sqlx::query_as(sqlx::AssertSqlSafe(sql)), |q, u| q.bind(*u)).fetch_all(&mut *conn).await?;
    for (user, n) in devices {
        if let Some(f) = facts.get_mut(&user) {
            f.active_devices = n;
        }
    }
    let sql = format!(
        "SELECT user_id, COUNT(*), CAST(SUM(source = 'engagement') AS SIGNED) FROM push_delivery_log \
         WHERE user_id IN ({ids}) AND status = 'sent' AND created_at >= ? GROUP BY user_id"
    );
    let since = (now - Duration::hours(24)).naive_utc();
    let q = users.iter().fold(sqlx::query_as(sqlx::AssertSqlSafe(sql)), |q, u| q.bind(*u)).bind(since);
    let sent: Vec<(String, i64, i64)> = q.fetch_all(&mut *conn).await?;
    for (user, n, engagement) in sent {
        if let Some(f) = facts.get_mut(&user) {
            (f.sent_today, f.engagement_sent_today) = (n, engagement);
        }
    }
    Ok(facts)
}

/// The active tokens of `users`, oldest device first.
async fn tokens(conn: &mut sqlx::MySqlConnection, users: &[&str]) -> sqlx::Result<HashMap<String, Vec<String>>> {
    let sql = format!(
        "SELECT user_id, token FROM user_push_device WHERE user_id IN ({}) AND is_active = 1 ORDER BY id",
        marks(users.len())
    );
    let rows: Vec<(String, String)> =
        users.iter().fold(sqlx::query_as(sqlx::AssertSqlSafe(sql)), |q, u| q.bind(*u)).fetch_all(conn).await?;
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (user, token) in rows {
        out.entry(user).or_default().push(token);
    }
    Ok(out)
}

/// `throttle.reserve`: `None` when `count` sends fit this minute's budget
/// (or the cache is down), else the seconds to wait.
async fn reserve(core: &Core, global: &Value, count: usize, now: DateTime<Utc>) -> Option<i64> {
    if count == 0 {
        return None;
    }
    let (name, wait) = notify::push::sender::window(now.timestamp());
    let per_minute = super::int(&global["max_per_minute"], 6000);
    let args = [i64::try_from(count).unwrap_or(i64::MAX), per_minute];
    let reserved = core.django_cache.eval::<i64>("push_rate", notify::push::sender::RESERVE, &name, &args).await;
    (reserved == Some(0)).then_some(wait)
}

/// One row of [`insert`]: every column but `opened_at` bound.
const ROW: &str = "(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?)";

/// Writes `rows` in one statement, keeping any row already there.
async fn insert(
    conn: &mut sqlx::MySqlConnection,
    rows: &[Row<'_>],
    opts: &Options<'_>,
    now: DateTime<Utc>,
) -> sqlx::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let sql = format!(
        "INSERT IGNORE INTO push_delivery_log (id, user_id, source, kind, variant, campaign_id, dedupe_key, status, \
         title, body, route, device_count, opened_at, created_at) VALUES {}",
        vec![ROW; rows.len()].join(", ")
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    let created = now.naive_utc();
    for r in rows {
        let m = r.message;
        q = q
            .bind(&r.id)
            .bind(r.user)
            .bind(opts.source.as_str())
            .bind(platform::py::prefix(opts.kind, 50))
            .bind(m.variant.as_deref().map(|v| platform::py::prefix(v, 40)))
            .bind(opts.campaign_id)
            .bind(platform::py::prefix(&r.key, 160))
            .bind(r.status)
            .bind(notify::push::sender::truncate(&m.title, 100))
            .bind(notify::push::sender::truncate(&m.body, 240))
            .bind(&m.route)
            .bind(i64::try_from(r.devices).unwrap_or(i64::MAX))
            .bind(created);
    }
    q.execute(conn).await?;
    Ok(())
}

/// The users whose claim rows (by id) went in.
async fn claimed<'a>(conn: &mut sqlx::MySqlConnection, claims: &[Row<'a>]) -> sqlx::Result<HashSet<&'a str>> {
    let sql = format!("SELECT id FROM push_delivery_log WHERE id IN ({})", marks(claims.len()));
    let ids: Vec<String> =
        claims.iter().fold(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), |q, r| q.bind(&r.id)).fetch_all(conn).await?;
    let ids: HashSet<String> = ids.into_iter().collect();
    Ok(claims.iter().filter(|r| ids.contains(&r.id)).map(|r| r.user).collect())
}

/// One FCM batch of `(token, user)` pairs for `m` under `key`; a whole
/// call that failed counts as a failure of each token.
async fn send(fcm: &Fcm, batch: &[(&str, &str)], m: &Message, key: &str, opts: &Options<'_>) -> Vec<TokenResult> {
    let mut data = Map::new();
    data.insert("route".into(), json!(m.route.as_deref().unwrap_or("")));
    data.insert("kind".into(), json!(opts.kind));
    data.insert("source".into(), json!(opts.source.as_str()));
    data.insert("dedupe_key".into(), json!(key));
    data.extend(m.data.clone());
    let tokens: Vec<String> = batch.iter().map(|(t, _)| (*t).to_owned()).collect();
    let (title, body) = (notify::push::sender::truncate(&m.title, 100), notify::push::sender::truncate(&m.body, 240));
    match fcm.send_multicast(&tokens, &title, &body, &data).await {
        Ok(got) => got,
        Err(e) => {
            tracing::error!(error = %e, kind = opts.kind, tokens = tokens.len(), "push: FCM call failed");
            tokens
                .into_iter()
                .map(|token| TokenResult { token, ok: false, error_code: Some("CALL_FAILED".into()) })
                .collect()
        }
    }
}

#[cfg(test)]
#[path = "deliver_tests.rs"]
mod tests;

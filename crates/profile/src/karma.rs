//! Karma breakdown, rank and percentile of one profile.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use leaderboard::peers::WalletKey;
use leaderboard::snapshot::Snapshot;
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

use crate::users::RoleLink;

/// One grouped row of a user's approved karma.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct KarmaRow {
    /// `event`, `ig`, `intern` or `general` (in that priority).
    pub bucket: String,
    /// Task's event.
    pub event_id: Option<String>,
    /// Event title.
    pub event_title: Option<String>,
    /// Event type.
    pub event_type: Option<String>,
    /// Task's interest group.
    pub ig_id: Option<String>,
    /// IG name.
    pub ig_name: Option<String>,
    /// IG code.
    pub ig_code: Option<String>,
    /// Task type title.
    pub category: String,
    /// Task's level.
    pub level_id: Option<String>,
    /// Level name.
    pub level_name: Option<String>,
    /// Karma in this group.
    pub karma: i64,
}

const BREAKDOWN: &str = "
SELECT
  CASE
    WHEN t.event_id IS NOT NULL THEN 'event'
    WHEN t.ig_id IS NOT NULL THEN 'ig'
    WHEN t.hashtag COLLATE utf8mb4_bin LIKE '#intern-%'
      OR EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                 WHERE rl.user_id = t.created_by AND rl.is_active = 1
                   AND r.title IN ('Intern', 'Intern Lead')) THEN 'intern'
    ELSE 'general'
  END AS bucket,
  t.event_id, e.title AS event_title, CAST(e.event_type AS CHAR) AS event_type,
  t.ig_id, ig.name AS ig_name, ig.code AS ig_code,
  tt.title AS category, t.level_id, lv.name AS level_name,
  CAST(SUM(k.karma) AS SIGNED) AS karma
FROM karma_activity_log k
JOIN task_list t ON t.id = k.task_id
JOIN task_type tt ON tt.id = t.type_id
LEFT JOIN events e ON e.id = t.event_id
LEFT JOIN interest_group ig ON ig.id = t.ig_id
LEFT JOIN level lv ON lv.id = t.level_id
WHERE k.user_id = ? AND k.appraiser_approved = 1
GROUP BY bucket, t.event_id, e.title, e.event_type, t.ig_id, ig.name, ig.code, tt.title, t.level_id, lv.name
ORDER BY bucket, t.event_id, t.ig_id, tt.title, t.level_id";

/// The `karma_distribution` object: karma by event, IG, intern, task type and level.
pub async fn distribution(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Value> {
    let rows = sqlx::query_as::<_, KarmaRow>(BREAKDOWN).bind(user_id);
    let intern = sqlx::query_as::<_, (i64,)>(
        "SELECT CAST(COALESCE(SUM(karma), 0) AS SIGNED) FROM intern_karma_activity_log WHERE user_id = ?",
    )
    .bind(user_id);
    let (rows, (intern_log,)) = tokio::try_join!(rows.fetch_all(pool), intern.fetch_one(pool))?;
    Ok(breakdown(&rows, intern_log))
}

type Field = (&'static str, fn(&KarmaRow) -> Value);

fn s(v: Option<&String>) -> Value {
    v.map_or(Value::Null, |x| Value::String(x.clone()))
}

/// Sums karma grouped by `fields`, highest first (ties: first seen).
fn rollup<'a>(rows: impl Iterator<Item = &'a KarmaRow>, fields: &[Field]) -> Vec<Value> {
    let mut order: Vec<(Vec<Value>, i64)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for row in rows {
        let key: Vec<Value> = fields.iter().map(|(_, get)| get(row)).collect();
        let id = Value::Array(key.clone()).to_string();
        let i = *at.entry(id).or_insert_with(|| {
            order.push((key, 0));
            order.len() - 1
        });
        order[i].1 += row.karma;
    }
    order.sort_by_key(|(_, karma)| std::cmp::Reverse(*karma));
    order
        .into_iter()
        .map(|(key, karma)| {
            let mut m = Map::new();
            for ((name, _), v) in fields.iter().zip(key) {
                m.insert((*name).to_owned(), v);
            }
            m.insert("karma".into(), json!(karma));
            Value::Object(m)
        })
        .collect()
}

/// Builds the breakdown from grouped rows and the intern-log total.
pub fn breakdown(rows: &[KarmaRow], intern_log: i64) -> Value {
    let bucket = |name: &'static str| rows.iter().filter(move |r| r.bucket == name);
    let event: [Field; 3] = [
        ("event_id", |r| s(r.event_id.as_ref())),
        ("event_title", |r| s(r.event_title.as_ref())),
        ("event_type", |r| s(r.event_type.as_ref())),
    ];
    let ig: [Field; 3] = [
        ("ig_id", |r| s(r.ig_id.as_ref())),
        ("ig_name", |r| s(r.ig_name.as_ref())),
        ("ig_code", |r| s(r.ig_code.as_ref())),
    ];
    let general: [Field; 1] = [("category", |r| Value::String(r.category.clone()))];
    let level: [Field; 2] = [("level_id", |r| s(r.level_id.as_ref())), ("level_name", |r| s(r.level_name.as_ref()))];
    let intern: i64 = bucket("intern").map(|r| r.karma).sum::<i64>() + intern_log;
    json!({
        "events": rollup(bucket("event"), &event),
        "ig": rollup(bucket("ig"), &ig),
        "intern": {"karma": intern},
        "general": rollup(bucket("general"), &general),
        "level": rollup(rows.iter(), &level),
    })
}

/// The rank key of a wallet read through a `LEFT JOIN`: `None` when the user
/// has no wallet (any of the three columns is `NULL`).
///
/// ```
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
/// let key = profile::karma::wallet_key(Some(5), Some(t), Some(t));
/// assert_eq!(key, Some(leaderboard::peers::WalletKey::new(5, t, t)));
/// assert_eq!(profile::karma::wallet_key(None, Some(t), Some(t)), None);
/// ```
pub fn wallet_key(
    karma: Option<i64>,
    updated_at: Option<NaiveDateTime>,
    created_at: Option<NaiveDateTime>,
) -> Option<WalletKey> {
    match (karma, updated_at, created_at) {
        (Some(k), Some(up), Some(cr)) => Some(WalletKey::new(k, up, cr)),
        _ => None,
    }
}

/// Profile rank, by the first rule that applies:
/// 1. on the student board: the board position;
/// 2. holds a Mentor (then Enabler) link: position among verified holders
///    of that role, or none when the link is not verified;
/// 3. anyone else with a wallet: position among wallets of people with no
///    Mentor or Enabler link.
pub fn rank(snap: &Snapshot, user_id: &str, wallet: Option<WalletKey>, links: &[RoleLink]) -> Option<u32> {
    if let Some(r) = snap.students.rank_of(user_id) {
        return Some(r);
    }
    let key = wallet?;
    for (role, board) in [("Mentor", &snap.peers.mentors), ("Enabler", &snap.peers.enablers)] {
        if links.iter().any(|l| l.title == role) {
            return links.iter().any(|l| l.title == role && l.verified).then(|| board.rank(key));
        }
    }
    Some(snap.peers.others.rank(key))
}

/// `100 - wallets_below * 100 / active_users` (Django's float), or `0`
/// when there are no users.
///
/// ```
/// let s = leaderboard::snapshot::Snapshot { wallet_karma: vec![0, 1, 5], active_users: 4, ..Default::default() };
/// assert_eq!(profile::karma::percentile(&s, 5), serde_json::json!(50.0));
/// assert_eq!(profile::karma::percentile(&s, 0), serde_json::json!(100.0));
/// ```
pub fn percentile(snap: &Snapshot, karma: i64) -> Value {
    if snap.active_users == 0 {
        return json!(0);
    }
    let below = snap.wallets_below(karma) as f64;
    json!(100.0 - (below * 100.0) / snap.active_users as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use leaderboard::peers::{Peers, WalletRow};

    fn row(bucket: &str, ig: Option<&str>, category: &str, karma: i64) -> KarmaRow {
        KarmaRow {
            bucket: bucket.into(),
            event_id: None,
            event_title: None,
            event_type: None,
            ig_id: ig.map(Into::into),
            ig_name: ig.map(|i| format!("{i}-name")),
            ig_code: None,
            category: category.into(),
            level_id: None,
            level_name: None,
            karma,
        }
    }

    #[test]
    fn breakdown_rolls_up_by_bucket() {
        let rows = vec![
            row("ig", Some("a"), "Task", 5),
            row("ig", Some("b"), "Task", 9),
            row("ig", Some("a"), "Other", 7),
            row("intern", None, "Task", 3),
            row("general", None, "Task", 2),
        ];
        let v = breakdown(&rows, 10);
        assert_eq!(v["ig"][0], json!({"ig_id": "a", "ig_name": "a-name", "ig_code": null, "karma": 12}));
        assert_eq!(v["ig"][1]["karma"], 9);
        assert_eq!(v["intern"], json!({"karma": 13}));
        assert_eq!(v["general"], json!([{"category": "Task", "karma": 2}]));
        assert_eq!(v["level"], json!([{"level_id": null, "level_name": null, "karma": 26}]));
        assert_eq!(v["events"], json!([]));
    }

    fn link(title: &str, verified: bool) -> RoleLink {
        RoleLink { title: title.into(), verified, is_active: true }
    }

    #[test]
    fn rank_rules() {
        let t = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
        let w = |id: &str, karma| WalletRow { user_id: id.into(), karma, updated_at: t, created_at: t };
        let wallets = [w("m1", 50), w("m2", 10), w("x", 30), w("y", 5)];
        let staff = vec![("m1".into(), "Mentor".into(), true), ("m2".into(), "Mentor".into(), true)];
        let snap = Snapshot { peers: Peers::build(&wallets, &staff), ..Default::default() };
        let key = |k| Some(WalletKey::new(k, t, t));
        assert_eq!(rank(&snap, "m2", key(10), &[link("Mentor", true)]), Some(2));
        assert_eq!(rank(&snap, "u", key(10), &[link("Mentor", false)]), None);
        assert_eq!(rank(&snap, "y", key(5), &[link("Student", true)]), Some(2));
        assert_eq!(rank(&snap, "y", None, &[]), None);
        assert_eq!(wallet_key(Some(5), Some(t), None), None);
        assert_eq!(wallet_key(Some(5), None, Some(t)), None);
        assert_eq!(percentile(&Snapshot::default(), 3), json!(0));
    }
}

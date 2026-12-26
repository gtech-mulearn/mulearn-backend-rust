//! Who a campaign reaches (Django's `api/push/audience.py`):
//! `{"type": "all" | "roles" | "igs" | "colleges" | "muids", "ids": [...]}`.
//!
//! Only people with an active device can get a push, so the count starts
//! from `user_push_device`. Rust also leaves out suspended accounts,
//! unverified or revoked roles and past IG members (W2-NTF-13); the Python
//! sender applies the same filter from wave 5. Every list, not only muids,
//! holds at most [`MAX_MUIDS`] ids, checked before the repeats are dropped
//! (W2-NTF-38).

use std::collections::HashSet;

use platform::db::ACTIVE;
use platform::sql::{IDS, query_as_in};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

/// At most this many ids in one audience (Django's cap on muids).
pub const MAX_MUIDS: usize = 5000;
const TYPES: [&str; 5] = ["all", "roles", "igs", "colleges", "muids"];

/// A checked audience.
#[derive(Debug, PartialEq, Eq)]
pub struct Audience {
    /// One of the five types.
    pub kind: String,
    /// The ids, without repeats, in the order sent (empty for `all`).
    pub ids: Vec<String>,
}

impl Audience {
    /// The stored and logged form.
    pub fn to_json(&self) -> Value {
        json!({"type": self.kind, "ids": self.ids})
    }
}

/// `validate`: the audience, or Django's message.
///
/// ```
/// use notify::push::campaigns::audience::validate;
/// use serde_json::json;
/// let a = validate(&json!({"type": "roles", "ids": ["Mentor", "Student", "Mentor"]})).unwrap();
/// assert_eq!(a.to_json(), json!({"type": "roles", "ids": ["Mentor", "Student"]}));
/// assert_eq!(validate(&json!({"type": "all", "ids": 5})).unwrap().to_json(), json!({"type": "all", "ids": []}));
/// assert_eq!(validate(&json!({"type": "x"})).unwrap_err(),
///            "audience.type must be one of ['all', 'colleges', 'igs', 'muids', 'roles']");
/// assert_eq!(validate(&json!({"type": "igs", "ids": [""]})).unwrap_err(), "audience.ids must be a non-empty list of strings");
/// let many = json!({"type": "igs", "ids": vec!["g"; 5001]});
/// assert_eq!(validate(&many).unwrap_err(), "at most 5000 ids");
/// let many = json!({"type": "muids", "ids": vec!["m"; 5001]});
/// assert_eq!(validate(&many).unwrap_err(), "at most 5000 muids");
/// let full = json!({"type": "muids", "ids": vec!["m"; 5000]});
/// assert_eq!(validate(&full).unwrap().ids, ["m"]);
/// ```
///
/// # Errors
/// The audience is not an object, its type is unknown, or its ids are bad.
pub fn validate(audience: &Value) -> Result<Audience, String> {
    let Value::Object(a) = audience else { return Err("audience must be an object".into()) };
    let kind = a.get("type").and_then(Value::as_str).filter(|k| TYPES.contains(k));
    let Some(kind) = kind else {
        return Err("audience.type must be one of ['all', 'colleges', 'igs', 'muids', 'roles']".into());
    };
    if kind == "all" {
        return Ok(Audience { kind: kind.into(), ids: Vec::new() });
    }
    let bad = || "audience.ids must be a non-empty list of strings".to_owned();
    let Some(Value::Array(list)) = a.get("ids") else { return Err(bad()) };
    let texts: Vec<&str> =
        list.iter().map(|v| v.as_str().filter(|s| !s.is_empty()).ok_or_else(bad)).collect::<Result<_, _>>()?;
    if texts.is_empty() {
        return Err(bad());
    }
    if texts.len() > MAX_MUIDS {
        let what = if kind == "muids" { "muids" } else { "ids" };
        return Err(format!("at most {MAX_MUIDS} {what}"));
    }
    let mut seen = HashSet::with_capacity(texts.len());
    let ids = texts.into_iter().filter(|id| seen.insert(*id)).map(str::to_owned).collect();
    Ok(Audience { kind: kind.into(), ids })
}

/// `_filtered`: the `FROM ... WHERE` of the active, not suspended accounts
/// with an active device that `audience` reaches (`d` the device, its ids
/// at [`IDS`]).
fn reach(audience: &Audience) -> String {
    let filter = match audience.kind.as_str() {
        // A revoked link grants nothing, as everywhere else (W2-NTF-36).
        "roles" => format!(
            "AND d.user_id IN (SELECT l.user_id FROM user_role_link l JOIN role r ON r.id = l.role_id \
             WHERE r.title IN ({IDS}) AND {held})",
            held = platform::held_link!("l")
        ),
        "igs" => format!(
            "AND d.user_id IN (SELECT g.user_id FROM user_ig_link g WHERE g.ig_id IN ({IDS}) AND g.is_active = 1)"
        ),
        "colleges" => format!(
            "AND d.user_id IN (SELECT o.user_id FROM user_organization_link o WHERE o.org_id IN ({IDS}) AND o.verified = 1)"
        ),
        "muids" => format!("AND u.muid IN ({IDS})"),
        _ => String::new(),
    };
    format!("FROM user_push_device d JOIN `user` u ON u.id = d.user_id WHERE d.is_active = 1 AND {ACTIVE} {filter}")
}

/// The people `audience` reaches now (`count`): distinct active, not
/// suspended accounts with an active device.
///
/// # Errors
/// The query fails.
pub async fn count(conn: &mut MySqlConnection, audience: &Audience) -> sqlx::Result<i64> {
    let sql = format!("SELECT COUNT(DISTINCT d.user_id) {}", reach(audience));
    let (n,): (i64,) = query_as_in(&sql, &[], &audience.ids).fetch_one(conn).await?;
    Ok(n)
}

/// `next_chunk`: up to `size` of the people `audience` reaches, by user id,
/// after `after` (from the start when `None`); the campaign worker's pages.
///
/// # Errors
/// The query fails.
pub async fn next_chunk(
    conn: &mut MySqlConnection,
    audience: &Audience,
    after: Option<&str>,
    size: usize,
) -> sqlx::Result<Vec<String>> {
    let sql = format!("SELECT DISTINCT d.user_id {} AND d.user_id > ? ORDER BY d.user_id LIMIT ?", reach(audience));
    let q = query_as_in::<(String,)>(&sql, &[], &audience.ids).bind(after.unwrap_or("")).bind(size as u64);
    Ok(q.fetch_all(conn).await?.into_iter().map(|(id,)| id).collect())
}

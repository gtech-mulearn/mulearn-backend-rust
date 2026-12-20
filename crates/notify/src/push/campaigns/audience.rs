//! Who a campaign reaches (Django's `api/push/audience.py`):
//! `{"type": "all" | "roles" | "igs" | "colleges" | "muids", "ids": [...]}`.
//!
//! Only people with an active device can get a push, so the count starts
//! from `user_push_device`. Rust also leaves out suspended accounts,
//! unverified or revoked roles and past IG members (W2-NTF-13); the Python
//! sender applies the same filter from wave 5.

use platform::sql::marks;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

/// At most this many muids in one audience.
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
    let mut ids: Vec<String> = Vec::with_capacity(list.len());
    for v in list {
        let id = v.as_str().filter(|s| !s.is_empty()).ok_or_else(bad)?;
        if !ids.iter().any(|x| x == id) {
            ids.push(id.to_owned());
        }
    }
    if list.is_empty() {
        return Err(bad());
    }
    if kind == "muids" && list.len() > MAX_MUIDS {
        return Err(format!("at most {MAX_MUIDS} muids"));
    }
    Ok(Audience { kind: kind.into(), ids })
}

/// The people `audience` reaches now (`count`): distinct active, not
/// suspended accounts with an active device.
///
/// # Errors
/// The query fails.
pub async fn count(conn: &mut MySqlConnection, audience: &Audience) -> sqlx::Result<i64> {
    let ids = marks(audience.ids.len().max(1));
    let filter = match audience.kind.as_str() {
        "roles" => format!(
            "AND d.user_id IN (SELECT l.user_id FROM user_role_link l JOIN role r ON r.id = l.role_id \
             WHERE r.title IN ({ids}) AND l.verified = 1 AND l.is_active = 1)"
        ),
        "igs" => format!(
            "AND d.user_id IN (SELECT g.user_id FROM user_ig_link g WHERE g.ig_id IN ({ids}) AND g.is_active = 1)"
        ),
        "colleges" => format!(
            "AND d.user_id IN (SELECT o.user_id FROM user_organization_link o WHERE o.org_id IN ({ids}) AND o.verified = 1)"
        ),
        "muids" => format!("AND u.muid IN ({ids})"),
        _ => String::new(),
    };
    let sql = format!(
        "SELECT COUNT(DISTINCT d.user_id) FROM user_push_device d JOIN `user` u ON u.id = d.user_id \
         WHERE d.is_active = 1 AND u.suspended_at IS NULL AND u.suspended_by IS NULL {filter}"
    );
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql));
    for id in &audience.ids {
        q = q.bind(id);
    }
    q.fetch_one(conn).await
}

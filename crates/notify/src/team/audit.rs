//! The team activity log writer (Django's `api/notification/audit.py`).
//!
//! Every team change writes one `system_action_log` row. Its `new_data`
//! carries an `_audit` object (the actor's team roles, the audience size or
//! label, the subject's title) that the activity log reads back, and its
//! `remarks` sum it up: "Admins + Fellow · 1,204 people".

use platform::audit::{Action, Entry, record as write};
use platform::permission::{RoleSet, role};
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

/// Team roles in Django's `TEAM_ROLES` order.
pub const TEAM_ROLES: [&str; 3] = [role::ADMINS, role::FELLOW, role::ASSOCIATE];

/// The table announcement rows are logged under.
pub const ENTITY: &str = "broadcast_notification";

/// One log row (Django's `AuditSpec`).
#[derive(Debug)]
pub struct Spec<'a> {
    /// What happened.
    pub action: Action,
    /// Who did it.
    pub actor_id: &'a str,
    /// The actor's verified roles.
    pub roles: &'a RoleSet,
    /// The state after, without `_audit`.
    pub new_data: Option<Map<String, Value>>,
    /// The state before.
    pub old_data: Option<Value>,
    /// How many people it reached.
    pub audience_size: Option<i64>,
    /// Who it reached, when there is no count.
    pub audience_label: Option<&'a str>,
    /// The subject's title.
    pub title: Option<&'a str>,
}

/// The team roles in `roles`, in [`TEAM_ROLES`] order.
fn team_roles(roles: &RoleSet) -> Vec<&'static str> {
    TEAM_ROLES.into_iter().filter(|r| roles.contains(r)).collect()
}

/// Python `f"{n:,}"`.
///
/// ```
/// use notify::team::audit::thousands;
/// assert_eq!(thousands(1_204_000), "1,204,000");
/// assert_eq!(thousands(999), "999");
/// assert_eq!(thousands(-1_000), "-1,000");
/// ```
pub fn thousands(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// The remarks line: roles, then the size or the label.
fn remarks(roles: &[&str], spec: &Spec<'_>) -> String {
    let mut parts = Vec::new();
    if !roles.is_empty() {
        parts.push(roles.join(" + "));
    }
    if let Some(size) = spec.audience_size {
        parts.push(format!("{} people", thousands(size)));
    } else if let Some(label) = spec.audience_label.filter(|l| !l.is_empty()) {
        parts.push(label.to_owned());
    }
    parts.join(" · ")
}

/// Writes `spec` about `entity_name` row `entity_id`.
///
/// # Errors
/// A failed insert.
pub async fn record(
    conn: &mut MySqlConnection,
    spec: Spec<'_>,
    entity_name: &str,
    entity_id: &str,
) -> sqlx::Result<()> {
    let roles = team_roles(spec.roles);
    let remarks = remarks(&roles, &spec);
    let mut new_data = spec.new_data.unwrap_or_default();
    new_data.insert(
        "_audit".into(),
        json!({
            "roles": roles,
            "audience_size": spec.audience_size,
            "audience_label": spec.audience_label,
            "title": spec.title,
        }),
    );
    let entry = Entry {
        action: spec.action,
        actor_id: spec.actor_id,
        subject_id: None,
        ig_id: None,
        entity_name,
        entity_id,
        old_data: spec.old_data,
        new_data: Some(Value::Object(new_data)),
        remarks: Some(remarks),
    };
    write(conn, entry).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec<'a>(roles: &'a RoleSet, size: Option<i64>, label: Option<&'a str>) -> Spec<'a> {
        Spec {
            action: Action::NotifBroadcastSend,
            actor_id: "u",
            roles,
            new_data: None,
            old_data: None,
            audience_size: size,
            audience_label: label,
            title: None,
        }
    }

    #[test]
    fn remarks_list_team_roles_in_order_then_the_audience() {
        let roles = RoleSet::from_titles(["Associate", "Student", "Admins"]);
        let held = team_roles(&roles);
        assert_eq!(held, ["Admins", "Associate"]);
        assert_eq!(remarks(&held, &spec(&roles, Some(1_204), Some("Everyone"))), "Admins + Associate · 1,204 people");
        assert_eq!(remarks(&held, &spec(&roles, None, Some("Everyone"))), "Admins + Associate · Everyone");
        let none = RoleSet::default();
        assert_eq!(remarks(&team_roles(&none), &spec(&none, None, Some(""))), "");
    }
}

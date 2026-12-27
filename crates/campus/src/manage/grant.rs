//! Granting a role and handing an office over, inside the caller's transaction.
//!
//! [`grant`] is Django's `UserRoleLinkSerializer.create` (`get_or_create` of a verified link) with one fix:
//! a pending, inactive or revoked link of the target is verified again instead of answering "User already
//! has this role." and leaving it pending (W3-CMP-17). [`hand_over`] replaces the holders of an office at
//! the college ([`members::holders`]): Django deleted the `.first()` link of anyone with any link to the
//! college, so a transfer could take the role away from someone whose campus is elsewhere; here only the
//! college's own holder loses it, and two holders are refused as ambiguous (see the confidential list).

use platform::envelope::{ApiError, ApiResult};
use platform::sql::query_in;
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::HAS_ROLE;
use super::members::{self, Holder};

/// A role: its id and its title as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    /// `role.id`.
    pub id: String,
    /// `role.title`.
    pub title: String,
}

/// A role link of the user to the role, and whether it is held, as [`grant`] reads them.
pub const LINKS: &str = concat!(
    "SELECT id, (",
    platform::held_link!(),
    ") AS held FROM user_role_link WHERE user_id = ? AND role_id = ? ORDER BY id FOR UPDATE"
);

/// What [`grant`] does with the target's existing links to the role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// One is held already: refuse ([`HAS_ROLE`]).
    Refuse,
    /// Verify and reactivate this pending, inactive or revoked one.
    Restore(String),
    /// Insert a new verified link.
    Insert,
}

/// The [`Plan`] for the links `(id, held)`, by id.
///
/// ```
/// use campus::manage::grant::{Plan, plan};
/// assert_eq!(plan(&[]), Plan::Insert);
/// assert_eq!(plan(&[("a".into(), false), ("b".into(), false)]), Plan::Restore("a".into()));
/// assert_eq!(plan(&[("a".into(), false), ("b".into(), true)]), Plan::Refuse);
/// ```
pub fn plan(links: &[(String, bool)]) -> Plan {
    if links.iter().any(|(_, held)| *held) {
        Plan::Refuse
    } else {
        links.first().map_or(Plan::Insert, |(id, _)| Plan::Restore(id.clone()))
    }
}

/// Gives `user_id` a held link to `role_id` as `actor`; returns the link's id. Locks the user's existing
/// links to the role.
///
/// # Errors
/// 400 [`HAS_ROLE`] when the user holds it already, or a failed query.
pub async fn grant(conn: &mut MySqlConnection, user_id: &str, role_id: &str, actor: &str) -> ApiResult<String> {
    let links: Vec<(String, bool)> = sqlx::query_as(LINKS).bind(user_id).bind(role_id).fetch_all(&mut *conn).await?;
    match plan(&links) {
        Plan::Refuse => Err(ApiError::bad(HAS_ROLE)),
        Plan::Restore(id) => {
            sqlx::query(concat!("UPDATE user_role_link SET ", platform::revive_link!(), " WHERE id = ?"))
                .bind(&id)
                .execute(&mut *conn)
                .await?;
            Ok(id)
        }
        Plan::Insert => {
            let id = uuid::Uuid::new_v4().to_string();
            sqlx::query(
                "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, \
                 is_primary) VALUES (?, ?, ?, 1, ?, ?, 1, 0)",
            )
            .bind(&id)
            .bind(user_id)
            .bind(role_id)
            .bind(actor)
            .bind(now_micros())
            .execute(&mut *conn)
            .await?;
            Ok(id)
        }
    }
}

/// Deletes the role links `ids`.
///
/// # Errors
/// A failed query.
pub async fn delete_links(conn: &mut MySqlConnection, ids: &[impl AsRef<str>]) -> sqlx::Result<()> {
    if !ids.is_empty() {
        query_in("DELETE FROM user_role_link WHERE id IN ({ids})", &[], ids).execute(conn).await?;
    }
    Ok(())
}

/// The refusal of a hand-over when the college has more than one holder of `title`.
///
/// ```
/// assert_eq!(
///     campus::manage::grant::ambiguous("Lead Enabler"),
///     "Your campus has more than one Lead Enabler. Ask an admin to remove the extra role links first."
/// );
/// ```
pub fn ambiguous(title: &str) -> String {
    format!("Your campus has more than one {title}. Ask an admin to remove the extra role links first.")
}

/// Whether `holders` belong to more than one user.
///
/// ```
/// use campus::manage::grant::several;
/// use campus::manage::members::Holder;
/// let h = |id: &str, user: &str| Holder { id: id.into(), user_id: user.into() };
/// assert!(!several(&[]) && !several(&[h("1", "a"), h("2", "a")]));
/// assert!(several(&[h("1", "a"), h("2", "b")]));
/// ```
pub fn several(holders: &[Holder]) -> bool {
    holders.first().is_some_and(|first| holders.iter().any(|h| h.user_id != first.user_id))
}

/// A finished hand-over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handover {
    /// The target's held link.
    pub link: String,
    /// The links taken away: the college's previous holder's.
    pub removed: Vec<Holder>,
}

impl Handover {
    /// Everyone whose roles changed: the target, then each previous holder once.
    ///
    /// ```
    /// use campus::manage::grant::Handover;
    /// use campus::manage::members::Holder;
    /// let h = |id: &str| Holder { id: id.into(), user_id: "old".into() };
    /// let done = Handover { link: "l".into(), removed: vec![h("1"), h("2")] };
    /// assert_eq!(done.changed("new"), ["new", "old"]);
    /// ```
    pub fn changed<'a>(&'a self, target: &'a str) -> Vec<&'a str> {
        let mut users = vec![target];
        for h in &self.removed {
            if !users.contains(&h.user_id.as_str()) {
                users.push(&h.user_id);
            }
        }
        users
    }

    /// The audit `old_data`: the role and the links taken away.
    ///
    /// ```
    /// use campus::manage::grant::{Handover, Role};
    /// use campus::manage::members::Holder;
    /// let done = Handover { link: "l".into(), removed: vec![Holder { id: "1".into(), user_id: "old".into() }] };
    /// let role = Role { id: "r".into(), title: "Campus Lead".into() };
    /// assert_eq!(done.before(&role).to_string(), r#"{"role":"Campus Lead","holders":["old"],"links":["1"]}"#);
    /// ```
    pub fn before(&self, role: &Role) -> Value {
        let holders: Vec<&str> = self.removed.iter().map(|h| h.user_id.as_str()).collect();
        let links: Vec<&str> = self.removed.iter().map(|h| h.id.as_str()).collect();
        json!({"role": role.title, "holders": holders, "links": links})
    }
}

/// Hands `role` at `college` over to `target` as `actor`: locks the college's holders' links, grants the
/// role ([`grant`]), then deletes the holders' links.
///
/// # Errors
/// 400 [`HAS_ROLE`], 400 [`ambiguous`] when the college has two holders, or a failed query.
pub async fn hand_over(
    conn: &mut MySqlConnection,
    college: &str,
    role: &Role,
    target: &str,
    actor: &str,
) -> ApiResult<Handover> {
    let removed = members::holders(conn, college, &role.id).await?;
    let link = grant(conn, target, &role.id, actor).await?;
    if several(&removed) {
        return Err(ApiError::bad(ambiguous(&role.title)));
    }
    let ids: Vec<&str> = removed.iter().map(|h| h.id.as_str()).collect();
    delete_links(conn, &ids).await?;
    Ok(Handover { link, removed })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_links_are_read_with_their_state_and_locked() {
        assert!(LINKS.contains(concat!("(", platform::held_link!(), ") AS held")), "{LINKS}");
        assert!(LINKS.contains("expires_at > UTC_TIMESTAMP()"), "an expired link is not held: {LINKS}");
        assert!(LINKS.ends_with("ORDER BY id FOR UPDATE"));
    }

    #[test]
    fn several_holders_means_two_people() {
        let h = |user: &str| Holder { id: format!("l-{user}"), user_id: user.into() };
        assert!(several(&[h("a"), h("a"), h("b")]));
        assert!(several(&[h("b"), h("a"), h("a")]));
        assert!(!several(&[h("a")]));
    }
}

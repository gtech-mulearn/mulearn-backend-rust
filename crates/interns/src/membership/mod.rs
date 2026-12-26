//! The membership service: the one writer of Intern and Intern Lead role
//! links and of the membership rows they go with (Django
//! `utils/intern_permissions.py` `onboard_intern`, `promote_to_lead`,
//! `remove_lead`, `deactivate_membership`).
//!
//! Each step runs on the caller's transaction. It locks the person's user
//! row first, then every membership row of theirs (and the team row when it
//! joins one), changes the rows and the role links, and writes one
//! `intern_history` row per change in the same transaction. Refusals carry
//! Django's text ([`Error::Refused`]). The [`Changed`] it returns must be
//! synced after the commit: the people's cached roles are dropped here and
//! in Django, and Discord hears of every Intern and Intern Lead link added
//! or removed (F-Q10, W4-INT-10).
//!
//! The `manage-interns/` routes, the roles routes and the user routes call
//! these steps (the last two through [`on_roles_lost`] after they delete
//! links); nothing else writes Intern or Intern Lead links. Links are written verified and
//! active, and only such links count as held (F-Q3, W4-INT-7).

mod change;
mod edit;
mod import;
mod lost;
mod onboard;
mod reassign;
mod rows;
mod team;
pub mod tenure;

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDateTime;
use platform::Core;
use platform::envelope::ApiError;
use platform::permission::role;

pub use change::{deactivate, promote, remove_lead};
pub use edit::{Edit, edit};
pub use import::{Outcome, assign_member_role, import};
pub use lost::{lost_titles, on_roles_lost};
pub use onboard::{Tenure, onboard, validate_tenure};
pub use reassign::{Moved, Reassigned, reassign};
pub use team::{Closed, EXIT_REASON_TEAM_DEACTIVATED, close_team};

/// Django's `EXIT_REASON_ROLE_REMOVED`.
pub const EXIT_REASON_ROLE_REMOVED: &str = "Intern role removed";

/// `intern_history.action_by_role`: the actor's role at the time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorRole {
    /// An Admin.
    Admin,
    /// An Intern Lead.
    Lead,
    /// A scheduled job (`InternActorRole.SYSTEM`), acting as the system
    /// user (W4-INT-5).
    System,
}

impl ActorRole {
    /// The stored spelling.
    ///
    /// ```
    /// assert_eq!(interns::membership::ActorRole::Lead.as_str(), "LEAD");
    /// assert_eq!(interns::membership::ActorRole::System.as_str(), "SYSTEM");
    /// ```
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "ADMIN",
            Self::Lead => "LEAD",
            Self::System => "SYSTEM",
        }
    }
}

/// Who changes a membership, and when.
#[derive(Debug, Clone, Copy)]
pub struct By<'a> {
    /// The actor's user id (`action_by`, `created_by`, `updated_by`).
    pub actor: &'a str,
    /// The actor's role.
    pub role: ActorRole,
    /// The time of the change (UTC); its date in India is "today".
    pub now: NaiveDateTime,
}

impl By<'_> {
    /// Today in India.
    pub fn today(&self) -> chrono::NaiveDate {
        platform::time::ist_date(self.now)
    }
}

/// Why a step did not happen.
#[derive(Debug)]
pub enum Error {
    /// Refused, with text that is safe to show the caller (`OnboardError`).
    Refused(String),
    /// A failed query.
    Db(sqlx::Error),
}

impl From<sqlx::Error> for Error {
    fn from(err: sqlx::Error) -> Self {
        Self::Db(err)
    }
}

impl From<Error> for ApiError {
    fn from(err: Error) -> Self {
        match err {
            Error::Refused(text) => Self::bad(text),
            Error::Db(err) => err.into(),
        }
    }
}

/// A refusal.
pub(crate) fn refused<T>(text: impl Into<String>) -> Result<T, Error> {
    Err(Error::Refused(text.into()))
}

/// The role links a transaction added and removed, by title. After the
/// commit, [`Changed::sync`] tells the permission caches and Discord.
#[must_use = "call Changed::sync after the commit"]
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Changed {
    granted: BTreeMap<&'static str, BTreeSet<String>>,
    revoked: BTreeMap<&'static str, BTreeSet<String>>,
}

impl Changed {
    pub(crate) fn grant(&mut self, title: &'static str, user: &str) {
        self.granted.entry(title).or_default().insert(user.to_owned());
    }

    pub(crate) fn revoke(&mut self, title: &'static str, user: &str) {
        self.revoked.entry(title).or_default().insert(user.to_owned());
    }

    /// Adds `other`'s changes.
    pub fn merge(&mut self, other: Self) {
        for (title, users) in other.granted {
            self.granted.entry(title).or_default().extend(users);
        }
        for (title, users) in other.revoked {
            self.revoked.entry(title).or_default().extend(users);
        }
    }

    /// Users given `title`, in id order.
    pub fn granted(&self, title: &str) -> Vec<&str> {
        self.granted.get(title).map(|u| u.iter().map(String::as_str).collect()).unwrap_or_default()
    }

    /// Users whose `title` links were removed, in id order.
    pub fn revoked(&self, title: &str) -> Vec<&str> {
        self.revoked.get(title).map(|u| u.iter().map(String::as_str).collect()).unwrap_or_default()
    }

    /// Every changed user, in id order.
    ///
    /// ```
    /// use interns::membership::Changed;
    /// let mut c = Changed::default();
    /// assert!(c.users().is_empty());
    /// c.merge(Changed::default());
    /// assert!(c.users().is_empty());
    /// ```
    pub fn users(&self) -> Vec<&str> {
        let all: BTreeSet<&str> =
            self.granted.values().chain(self.revoked.values()).flatten().map(String::as_str).collect();
        all.into_iter().collect()
    }

    /// After the commit: drops the users' cached roles here and in Django,
    /// then sends Discord one `bulk-role` `update` per granted title and one
    /// `delete` per removed title.
    pub async fn sync(self, core: &Core) {
        let users = self.users();
        if users.is_empty() {
            return;
        }
        core.permissions.invalidate_many(&users).await;
        for title in [role::INTERN, role::INTERN_LEAD] {
            let added = self.granted(title);
            if !added.is_empty() {
                core.webhooks.bulk_role("update", title, &added);
            }
            let removed = self.revoked(title);
            if !removed.is_empty() {
                core.webhooks.bulk_role("delete", title, &removed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_merge_by_title() {
        let mut a = Changed::default();
        a.grant(role::INTERN, "u2");
        a.grant(role::INTERN, "u1");
        let mut b = Changed::default();
        b.revoke(role::INTERN_LEAD, "u3");
        b.grant(role::INTERN, "u1");
        a.merge(b);
        assert_eq!(a.granted(role::INTERN), ["u1", "u2"]);
        assert_eq!(a.revoked(role::INTERN_LEAD), ["u3"]);
        assert_eq!(a.revoked(role::INTERN).len(), 0);
        assert_eq!(a.users(), ["u1", "u2", "u3"]);
    }

    #[test]
    fn refusals_answer_400_with_their_text() {
        let err: ApiError = Error::Refused("No.".into()).into();
        assert!(matches!(err, ApiError::BadRequest { ref message, .. } if message.general[0] == "No."));
        let err: ApiError = Error::Db(sqlx::Error::RowNotFound).into();
        assert!(matches!(err, ApiError::Internal(_)));
        assert_eq!(ActorRole::Admin.as_str(), "ADMIN");
        let at = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(19, 0, 0).unwrap();
        assert_eq!(By { actor: "a", role: ActorRole::Admin, now: at }.today().to_string(), "2026-01-02");
    }
}

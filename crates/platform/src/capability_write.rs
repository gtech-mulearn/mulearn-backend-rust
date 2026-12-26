//! Capability writes: a dynamic management type granted to a role
//! (`dynamic_role`) or a user (`dynamic_user`), a grant re-pointed to
//! another role or user, a grant revoked (Django's dynamic management
//! serializers, `api/dashboard/dynamic_management/dynamic_management_serializer.py`).
//!
//! Every write goes through a [`Change`]: it holds the caller's transaction,
//! writes the row and its audit row (`CAPABILITY_GRANT`, `CAPABILITY_UPDATE`,
//! `CAPABILITY_REVOKE`) in it, and only [`Change::commit`] keeps them. The
//! commit is followed by [`Capabilities::invalidate`], so the cached grants,
//! here and in Django, go stale once the change is visible and not before; a
//! change dropped without a commit rolls back and bumps nothing.
//!
//! Neither table has a unique key on the type and the role or user
//! (W5-DYN-5). A grant therefore locks the row it names first (the role's,
//! or the users' rows, the caller's too, as ADR 0017 orders), then looks for
//! the same grant, then writes: two Admins granting the same thing queue,
//! and the second is refused. A re-point locks the grant's row, then the new
//! role's or user's. Transactions run at READ COMMITTED (ADR 0034), so the
//! look sees what the writer before it committed.
//!
//! No new grant names `Student` or an interest group's member label, and no
//! grant is re-pointed to one (W5-DYN-1, owner default A-Q4); grants that
//! already exist keep working.

use serde_json::{Map, Value};
use sqlx::{AssertSqlSafe, MySql, MySqlConnection, Transaction};

use super::{Capabilities, kind};
use crate::audit::{self, Action, Entry};
use crate::db::{is_active, lock_users};
use crate::permission::role;
use crate::search::fold;
use crate::time::now_micros;

/// Which table a grant lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grantee {
    /// `dynamic_role`: everyone holding the role, verified, holds the type.
    Role,
    /// `dynamic_user`: one account holds the type.
    User,
}

impl Grantee {
    /// The grant table.
    const fn table(self) -> &'static str {
        match self {
            Self::Role => "dynamic_role",
            Self::User => "dynamic_user",
        }
    }

    /// The column naming the role or the user.
    const fn column(self) -> &'static str {
        match self {
            Self::Role => "role",
            Self::User => "user_id",
        }
    }

    /// Django's name for a grant of this table.
    const fn noun(self) -> &'static str {
        match self {
            Self::Role => "Dynamic Role",
            Self::User => "Dynamic User",
        }
    }
}

/// Why a write was refused: Django's 400s and the owner's default. The
/// caller puts [`Refusal::text`] where Django does (under the field, in
/// `non_field_errors` or in `general`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The type is not one of [`kind::ALL`].
    UnknownType,
    /// No role has this id.
    UnknownRole,
    /// No active account has this id.
    UnknownUser,
    /// The role, with this title, is `Student` or an interest group's member
    /// label (W5-DYN-1).
    LearnerRole(String),
    /// No grant of this table has this id (W5-DYN-4).
    NoGrant(Grantee),
    /// The type already names this role or user.
    Exists(Grantee),
}

impl Refusal {
    /// The text: Django's, and the owner's for [`Refusal::LearnerRole`].
    ///
    /// ```
    /// use platform::capability::{Grantee, Refusal};
    /// assert_eq!(Refusal::UnknownType.text(), "Enter a valid type");
    /// assert_eq!(Refusal::Exists(Grantee::User).text(), "Dynamic User already exists");
    /// assert_eq!(Refusal::NoGrant(Grantee::Role).text(), "Invalid Dynamic Role");
    /// assert_eq!(
    ///     Refusal::LearnerRole("Student".into()).text(),
    ///     "'Student' is held by every learner and cannot hold a capability."
    /// );
    /// ```
    pub fn text(&self) -> String {
        match self {
            Self::UnknownType => "Enter a valid type".to_owned(),
            Self::UnknownRole => "Enter a valid role".to_owned(),
            Self::UnknownUser => "Enter a valid user".to_owned(),
            Self::LearnerRole(title) => format!("'{title}' is held by every learner and cannot hold a capability."),
            Self::NoGrant(grantee) => format!("Invalid {}", grantee.noun()),
            Self::Exists(grantee) => format!("{} already exists", grantee.noun()),
        }
    }
}

/// A write's result: done, or refused. A failed query is the outer error.
pub type Outcome<T> = Result<T, Refusal>;

/// Whether every learner holds a role with this row: `Student` (the title
/// compared as the column's collation compares it, since titles are unique
/// under it) or an interest group's member label
/// ([`role::is_member_label`]). No new grant may name one (W5-DYN-1).
///
/// ```
/// use platform::capability::is_learner_role;
/// assert!(is_learner_role("Student", false, None) && is_learner_role("STUDENT", false, None));
/// assert!(is_learner_role("Web", false, Some("Web Interest Group Member")));
/// assert!(!is_learner_role("Web", true, Some("Web Interest Group Member")));
/// assert!(!is_learner_role("Fellow", false, None) && !is_learner_role("Students", false, None));
/// ```
pub fn is_learner_role(title: &str, execom: bool, description: Option<&str>) -> bool {
    fold(title) == fold(role::STUDENT) || role::is_member_label(execom, title, description)
}

/// The role a grant may name, read with [`ROLE_LOCKED`] in a write.
const ROLE: &str = "SELECT id, title, is_execom_role, description FROM role WHERE id = ?";
/// [`ROLE`] under the role's row lock.
const ROLE_LOCKED: &str = "SELECT id, title, is_execom_role, description FROM role WHERE id = ? FOR UPDATE";

/// [`Refusal::UnknownRole`] or [`Refusal::LearnerRole`] when no new grant
/// may name role `role_id`, else `None`. For a body refused on another field
/// before any write (Django reports every field at once); the writes check
/// again under the role's lock.
///
/// # Errors
/// A failed query.
pub async fn role_refusal(conn: &mut MySqlConnection, role_id: &str) -> sqlx::Result<Option<Refusal>> {
    Ok(named_role(conn, role_id, ROLE).await?.err())
}

/// The role `role_id` read with `sql` ([`ROLE`] or [`ROLE_LOCKED`]), or why
/// no grant may name it.
async fn named_role(conn: &mut MySqlConnection, role_id: &str, sql: &'static str) -> sqlx::Result<Outcome<Named>> {
    let row: Option<(String, String, bool, Option<String>)> =
        sqlx::query_as(sql).bind(role_id).fetch_optional(conn).await?;
    Ok(match row {
        None => Err(Refusal::UnknownRole),
        Some((_, title, execom, description)) if is_learner_role(&title, execom, description.as_deref()) => {
            Err(Refusal::LearnerRole(title))
        }
        Some((id, title, ..)) => Ok(Named { id, title: Some(title) }),
    })
}

/// The role or user a grant names, as its audit rows show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Named {
    /// The role's or user's id.
    pub(super) id: String,
    /// The role's title; `None` for a user.
    pub(super) title: Option<String>,
}

impl Named {
    /// The audit `old_data` / `new_data` of a grant of type `kind` naming
    /// this role or user: `{type, role, title}` or `{type, user_id}`.
    pub(super) fn data(&self, grantee: Grantee, kind: &str) -> Value {
        let mut data = Map::new();
        data.insert("type".to_owned(), kind.into());
        data.insert(grantee.column().to_owned(), self.id.clone().into());
        if let Some(title) = &self.title {
            data.insert("title".to_owned(), title.clone().into());
        }
        Value::Object(data)
    }
}

/// A grant row, locked until the transaction ends.
struct Held {
    /// Its id, as stored.
    id: String,
    /// Its type.
    kind: String,
    /// The role or user it names.
    named: Named,
}

/// Locks grant `grant_id` (its row only, never the role it names); `None`
/// when there is no such grant.
async fn lock_grant(conn: &mut MySqlConnection, grantee: Grantee, grant_id: &str) -> sqlx::Result<Option<Held>> {
    let sql = match grantee {
        Grantee::Role => {
            "SELECT d.id, d.type, d.role, r.title FROM dynamic_role d JOIN role r ON r.id = d.role \
             WHERE d.id = ? FOR UPDATE OF d"
        }
        Grantee::User => "SELECT id, type, user_id, CAST(NULL AS CHAR) FROM dynamic_user WHERE id = ? FOR UPDATE",
    };
    let row: Option<(String, String, String, Option<String>)> =
        sqlx::query_as(sql).bind(grant_id).fetch_optional(conn).await?;
    Ok(row.map(|(id, kind, target, title)| Held { id, kind, named: Named { id: target, title } }))
}

/// Locks what a grant would name: the role's row, or the rows of the user
/// and of `actor` (in id order, so two Admins granting each other queue);
/// why no grant may name it otherwise.
async fn lock_target(
    tx: &mut Transaction<'_, MySql>,
    actor: &str,
    grantee: Grantee,
    target: &str,
) -> sqlx::Result<Outcome<Named>> {
    match grantee {
        Grantee::Role => named_role(tx, target, ROLE_LOCKED).await,
        Grantee::User => {
            lock_users(tx, &[actor, target]).await?;
            let named = Named { id: target.to_owned(), title: None };
            Ok(if is_active(&mut **tx, target).await? { Ok(named) } else { Err(Refusal::UnknownUser) })
        }
    }
}

/// Whether a grant of type `kind` already names `target`, compared in SQL
/// as Django's `filter(type=…, role=…).exists()` compares.
async fn exists(conn: &mut MySqlConnection, grantee: Grantee, kind: &str, target: &str) -> sqlx::Result<bool> {
    let sql = format!("SELECT 1 FROM {} WHERE type = ? AND {} = ? LIMIT 1", grantee.table(), grantee.column());
    let found: Option<i32> =
        sqlx::query_scalar(AssertSqlSafe(sql)).bind(kind).bind(target).fetch_optional(conn).await?;
    Ok(found.is_some())
}

/// Capability writes by one caller in one transaction. Nothing is kept
/// until [`Change::commit`]; dropped, the transaction rolls back and no
/// cache is touched.
#[must_use = "a capability change is kept only by `Change::commit`"]
pub struct Change<'c> {
    tx: Transaction<'c, MySql>,
    capabilities: Capabilities,
    actor: String,
    wrote: bool,
}

impl std::fmt::Debug for Change<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Change").field("actor", &self.actor).field("wrote", &self.wrote).finish_non_exhaustive()
    }
}

impl Capabilities {
    /// Starts a change by `actor` (who appears as `created_by`, `updated_by`
    /// and the audit actor) in the caller's transaction `tx`.
    pub fn change<'c>(&self, tx: Transaction<'c, MySql>, actor: &str) -> Change<'c> {
        Change { tx, capabilities: self.clone(), actor: actor.to_owned(), wrote: false }
    }
}

impl Change<'_> {
    /// The transaction, for the caller's own reads and writes in it.
    pub fn conn(&mut self) -> &mut MySqlConnection {
        &mut self.tx
    }

    /// Grants type `kind` to the role or the user with id `target`; the new
    /// grant's id (a hyphenated UUID4). Refused in this order: an unknown
    /// type, an unknown role or inactive user, a learner role, the same
    /// grant already there.
    ///
    /// # Errors
    /// A failed query.
    pub async fn grant(&mut self, grantee: Grantee, kind: &str, target: &str) -> sqlx::Result<Outcome<String>> {
        if !kind::is_known(kind) {
            return Ok(Err(Refusal::UnknownType));
        }
        let named = match lock_target(&mut self.tx, &self.actor, grantee, target).await? {
            Ok(named) => named,
            Err(refusal) => return Ok(Err(refusal)),
        };
        if exists(&mut self.tx, grantee, kind, &named.id).await? {
            return Ok(Err(Refusal::Exists(grantee)));
        }
        let (id, now) = (uuid::Uuid::new_v4().to_string(), now_micros());
        let sql = format!(
            "INSERT INTO {} (id, type, {}, updated_by, updated_at, created_by, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
            grantee.table(),
            grantee.column()
        );
        let q = sqlx::query(AssertSqlSafe(sql)).bind(&id).bind(kind).bind(&named.id);
        q.bind(&self.actor).bind(now).bind(&self.actor).bind(now).execute(&mut *self.tx).await?;
        let new = named.data(grantee, kind);
        self.audit(Action::CapabilityGrant, grantee, &id, &named, None, Some(new)).await?;
        Ok(Ok(id))
    }

    /// Points grant `grant_id` at the role or the user with id `target`,
    /// keeping its type. Refused in Django's order: an unknown role or
    /// inactive user, a learner role (the body's checks), then a missing
    /// grant (W5-DYN-4), then the same grant already there (re-pointing to
    /// the role or user it names included).
    ///
    /// # Errors
    /// A failed query.
    pub async fn repoint(&mut self, grantee: Grantee, grant_id: &str, target: &str) -> sqlx::Result<Outcome<()>> {
        let held = lock_grant(&mut self.tx, grantee, grant_id).await?;
        let named = match lock_target(&mut self.tx, &self.actor, grantee, target).await? {
            Ok(named) => named,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let Some(held) = held else { return Ok(Err(Refusal::NoGrant(grantee))) };
        if exists(&mut self.tx, grantee, &held.kind, &named.id).await? {
            return Ok(Err(Refusal::Exists(grantee)));
        }
        let sql = format!(
            "UPDATE {} SET {} = ?, updated_by = ?, updated_at = ? WHERE id = ?",
            grantee.table(),
            grantee.column()
        );
        let q = sqlx::query(AssertSqlSafe(sql)).bind(&named.id).bind(&self.actor).bind(now_micros());
        q.bind(&held.id).execute(&mut *self.tx).await?;
        let (old, new) = (held.named.data(grantee, &held.kind), named.data(grantee, &held.kind));
        self.audit(Action::CapabilityUpdate, grantee, &held.id, &named, Some(old), Some(new)).await?;
        Ok(Ok(()))
    }

    /// Revokes grant `grant_id`; [`Refusal::NoGrant`] when there is none.
    ///
    /// # Errors
    /// A failed query.
    pub async fn revoke(&mut self, grantee: Grantee, grant_id: &str) -> sqlx::Result<Outcome<()>> {
        let Some(held) = lock_grant(&mut self.tx, grantee, grant_id).await? else {
            return Ok(Err(Refusal::NoGrant(grantee)));
        };
        let sql = format!("DELETE FROM {} WHERE id = ?", grantee.table());
        sqlx::query(AssertSqlSafe(sql)).bind(&held.id).execute(&mut *self.tx).await?;
        let old = held.named.data(grantee, &held.kind);
        self.audit(Action::CapabilityRevoke, grantee, &held.id, &held.named, Some(old), None).await?;
        Ok(Ok(()))
    }

    /// Commits, then, when anything was written, makes every cached grant
    /// stale here and in Django ([`Capabilities::invalidate`]). A failed
    /// commit bumps nothing.
    ///
    /// # Errors
    /// The commit fails.
    pub async fn commit(self) -> sqlx::Result<()> {
        let Self { tx, capabilities, wrote, .. } = self;
        tx.commit().await?;
        if wrote {
            capabilities.invalidate().await;
        }
        Ok(())
    }

    /// Writes the audit row of a write to grant `grant_id`, naming the user
    /// as its subject for a user grant, and marks the change written.
    async fn audit(
        &mut self,
        action: Action,
        grantee: Grantee,
        grant_id: &str,
        named: &Named,
        old: Option<Value>,
        new: Option<Value>,
    ) -> sqlx::Result<()> {
        let entry = Entry {
            action,
            actor_id: &self.actor,
            subject_id: (grantee == Grantee::User).then_some(named.id.as_str()),
            ig_id: None,
            entity_name: grantee.table(),
            entity_id: grant_id,
            old_data: old,
            new_data: new,
            remarks: None,
        };
        audit::record(&mut self.tx, entry).await?;
        self.wrote = true;
        Ok(())
    }
}

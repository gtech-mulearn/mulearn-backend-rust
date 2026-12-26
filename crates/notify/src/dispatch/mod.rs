//! Typed notifications: Django's `NotificationService.dispatch`
//! (api/notification/service.py:58-200), for producers in other crates.
//!
//! A producer builds a [`Dispatch`] (type, audience, template context, the
//! entity it is about) and hands it to the [`Outbox`] of its transaction:
//!
//! 1. the type's in-app template is rendered ([`template`]); text that does
//!    not render sends nothing, as Django logs and returns;
//! 2. an audience with a shared form (an event's audience, its interested
//!    users, everyone) of [`BROADCAST_THRESHOLD`] or more recipients gets one
//!    `broadcast_notification` row, found again by its dedupe key;
//! 3. otherwise each recipient gets a `notification` row, once per dedupe
//!    key `<TYPE>:<entity>:<occurrence>` (no key without an entity);
//! 4. after [`Outbox::commit`], the recipients' badges are dropped and
//!    eligible types are queued as pushes ([`TASK`]).
//!
//! Django wrote the rows in `on_commit`; here they are written in the
//! producer's transaction, so a rollback leaves no row and queues no push,
//! and a write that fails fails the action instead of answering 500 after
//! it committed. The actor never hears of their own action.

mod kind;
mod message;
mod push;
mod recipients;
mod rows;
pub mod template;

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use chrono::Duration;
use platform::Core;
use platform::py::prefix;
use platform::sql::fetch_in;
use platform::time::now_micros;
use sqlx::{AssertSqlSafe, MySql, MySqlConnection, Transaction};

pub use kind::{Category, Kind};
pub use message::{Dispatch, Sent};
pub use push::TASK;
pub use recipients::Audience;
use recipients::{Plan, Resolve};
use rows::Fields;
use template::Rendered;

use crate::write::{self, Broadcast, Note, Target};

/// Recipients from which a shared audience gets one broadcast row instead
/// of a row each (`NOTIFICATION_BROADCAST_THRESHOLD`, settings.py:358).
pub const BROADCAST_THRESHOLD: usize = 500;

/// Whether `count` recipients make a broadcast.
fn broadcasts(count: i64, threshold: usize) -> bool {
    usize::try_from(count).is_ok_and(|n| n >= threshold)
}

/// The notifications of one transaction, and what to do once it commits.
#[must_use = "commit the transaction with Outbox::commit, so badges drop and pushes are queued"]
pub struct Outbox {
    written: write::Outbox,
    core: Core,
    pushes: Vec<push::Push>,
    threshold: usize,
    /// `SYSTEM_ADMIN_ID` when it names an account, once looked up.
    system_admin: OnceLock<Option<String>>,
}

impl std::fmt::Debug for Outbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Outbox")
            .field("pushes", &self.pushes.len())
            .field("threshold", &self.threshold)
            .finish_non_exhaustive()
    }
}

impl Outbox {
    /// An empty outbox.
    pub fn new(core: &Core) -> Self {
        Self {
            written: write::Outbox::new(),
            core: core.clone(),
            pushes: Vec::new(),
            threshold: BROADCAST_THRESHOLD,
            system_admin: OnceLock::new(),
        }
    }

    /// The same outbox, broadcasting from `recipients` (tests and tools).
    pub fn broadcast_from(mut self, recipients: usize) -> Self {
        self.threshold = recipients;
        self
    }

    /// A plain personal row for each user ([`write::Outbox::personal`]).
    ///
    /// # Errors
    /// The write fails.
    pub async fn personal(
        &mut self,
        conn: &mut MySqlConnection,
        recipients: &[&str],
        note: &Note<'_>,
    ) -> sqlx::Result<usize> {
        self.written.personal(conn, recipients, note).await
    }

    /// A plain personal row per pair ([`write::Outbox::personal_each`]).
    ///
    /// # Errors
    /// The write fails.
    pub async fn personal_each(
        &mut self,
        conn: &mut MySqlConnection,
        notes: &[(&str, Note<'_>)],
    ) -> sqlx::Result<usize> {
        self.written.personal_each(conn, notes).await
    }

    /// Writes one typed notification.
    ///
    /// # Errors
    /// A query or write fails.
    pub async fn dispatch(&mut self, conn: &mut MySqlConnection, d: &Dispatch<'_>) -> sqlx::Result<Sent> {
        let mut sent = self.dispatch_all(conn, std::slice::from_ref(d)).await?;
        Ok(sent.pop().unwrap_or(Sent::Nothing))
    }

    /// Writes many typed notifications at once: one active check for every
    /// named user, one dedupe lookup and one insert for all the rows.
    ///
    /// # Errors
    /// A query or write fails.
    pub async fn dispatch_all(&mut self, conn: &mut MySqlConnection, all: &[Dispatch<'_>]) -> sqlx::Result<Vec<Sent>> {
        let mut sent = vec![Sent::Nothing; all.len()];
        let mut events = HashMap::new();
        for id in all.iter().filter_map(|d| d.audience.event_id()) {
            if !events.contains_key(id) {
                events.insert(id, recipients::event(&mut *conn, id).await?);
            }
        }
        let texts: Vec<Option<Rendered>> = all.iter().map(render).collect();
        let mut found: Vec<(usize, Vec<String>)> = Vec::new();
        let mut known: Vec<(usize, Vec<&str>)> = Vec::new();
        for (i, d) in all.iter().enumerate() {
            let Some(text) = &texts[i] else { continue };
            let event = d.audience.event_id().and_then(|id| events.get(id)).and_then(Option::as_ref);
            match d.audience.resolve(event) {
                Resolve::Nobody => {}
                Resolve::Ids(ids) => known.push((i, ids)),
                Resolve::Query(plan, target) => {
                    if let Some(target) = target
                        && broadcasts(count(conn, &plan, d.actor_id).await?, self.threshold)
                    {
                        sent[i] = self.broadcast(conn, d, text, target).await?;
                        continue;
                    }
                    found.push((i, users(conn, &plan, d.actor_id).await?));
                }
            }
        }
        found.extend(active_of(conn, all, known).await?);
        found.sort_by_key(|(i, _)| *i);
        self.write_personal(conn, all, &texts, &found, &mut sent).await?;
        Ok(sent)
    }

    /// Writes the rows of `found` not already written under their dedupe
    /// key, and notes their badges and pushes.
    async fn write_personal(
        &mut self,
        conn: &mut MySqlConnection,
        all: &[Dispatch<'_>],
        texts: &[Option<Rendered>],
        found: &[(usize, Vec<String>)],
        sent: &mut [Sent],
    ) -> sqlx::Result<()> {
        let keys: Vec<Option<String>> =
            all.iter().map(|d| d.dedupe_key().map(|k| prefix(&k, 160).to_owned())).collect();
        let pairs: Vec<(&str, &str)> = found
            .iter()
            .filter_map(|(i, users)| keys[*i].as_deref().map(|k| users.iter().map(move |u| (u.as_str(), k))))
            .flatten()
            .collect();
        let done = if pairs.is_empty() { HashSet::new() } else { rows::written(conn, &pairs).await? };
        let contexts: Vec<String> = all.iter().map(|d| d.context.to_string()).collect();
        let fields: Vec<Option<Fields<'_>>> = all
            .iter()
            .enumerate()
            .map(|(i, d)| {
                texts[i].as_ref().map(|t| Fields {
                    kind: d.kind,
                    title: &t.title,
                    body: &t.body,
                    context: &contexts[i],
                    entity_type: d.entity(),
                    entity_id: d.entity_id,
                    actor_id: d.actor_id,
                    dedupe_key: keys[i].as_deref(),
                    redirect_url: d.redirect_url,
                })
            })
            .collect();
        let mut seen = HashSet::new();
        let mut fresh: Vec<(&Fields<'_>, &str)> = Vec::new();
        let mut per: Vec<Vec<String>> = vec![Vec::new(); all.len()];
        for (i, users) in found {
            let Some(f) = &fields[*i] else { continue };
            for u in users {
                if let Some(k) = f.dedupe_key
                    && (done.contains(&(u.clone(), k.to_owned())) || !seen.insert((u.as_str(), k)))
                {
                    continue;
                }
                fresh.push((f, u));
                per[*i].push(u.clone());
            }
        }
        for (i, _) in found {
            if fields[*i].is_some() {
                sent[*i] = Sent::Personal(per[*i].clone());
            }
        }
        if fresh.is_empty() {
            return Ok(());
        }
        let admin = self.system_admin(conn).await?;
        let writer = |f: &Fields<'_>, user: &str| admin.as_deref().or(f.actor_id).unwrap_or(user).to_owned();
        rows::insert(conn, &fresh, writer).await?;
        for (i, users) in per.into_iter().enumerate() {
            if users.is_empty() {
                continue;
            }
            let d = &all[i];
            if d.kind.pushable()
                && let Some(text) = template::push(d.kind, &d.context, |n| rand::random_range(0..n))
            {
                self.pushes.push(push::Push {
                    kind: d.kind,
                    users: users.clone(),
                    text,
                    dedupe_key: push::dedupe_key(d.kind, d.dedupe_key().as_deref()),
                    entity_type: d.entity().map(str::to_owned),
                    entity_id: d.entity_id.map(str::to_owned),
                    redirect_url: d.redirect_url.map(str::to_owned),
                });
            }
            self.written.wrote(users);
        }
        Ok(())
    }

    /// One broadcast row for the audience `target` (`_write_broadcast`),
    /// written by the actor or else `SYSTEM_ADMIN_ID`, who must be an
    /// active account; its actor is the dispatch's (none for a system
    /// write). A dedupe key already used answers the row it wrote.
    async fn broadcast(
        &mut self,
        conn: &mut MySqlConnection,
        d: &Dispatch<'_>,
        text: &Rendered,
        target: Target<'_>,
    ) -> sqlx::Result<Sent> {
        let writer = d.actor_id.map(str::to_owned).or_else(|| self.core.settings.system_admin_id.clone());
        let Some(writer) = writer.filter(|w| !w.is_empty()) else {
            tracing::error!(kind = d.kind.as_str(), "dispatch: no writer for the broadcast; dropped");
            return Ok(Sent::Nothing);
        };
        if !platform::db::is_active(&mut *conn, &writer).await? {
            tracing::error!(kind = d.kind.as_str(), "dispatch: the broadcast writer is not an active account; dropped");
            return Ok(Sent::Nothing);
        }
        let key = d.dedupe_key();
        if let Some(key) = &key {
            let sql = "SELECT id FROM broadcast_notification WHERE dedupe_key = ? ORDER BY created_at, id LIMIT 1";
            let before: Option<String> =
                sqlx::query_scalar(sql).bind(prefix(key, 160)).fetch_optional(&mut *conn).await?;
            if let Some(id) = before {
                return Ok(Sent::Broadcast(id));
            }
        }
        let now = now_micros();
        let row = Broadcast {
            url: d.redirect_url,
            created_at: now,
            expires_at: d.expires_at.unwrap_or(now + Duration::days(d.kind.broadcast_days())),
            notif_type: Some(d.kind.as_str()),
            category: d.kind.category().as_str(),
            context: Some(&d.context),
            entity_type: d.entity(),
            entity_id: d.entity_id,
            dedupe_key: key.as_deref(),
            actor_id: d.actor_id,
            ..Broadcast::plain(&text.title, &text.body, target, &writer)
        };
        Ok(Sent::Broadcast(write::broadcast(conn, &row).await?))
    }

    /// The writer of personal rows: `SYSTEM_ADMIN_ID` when it names an
    /// account (looked up once), else none (the actor or the recipient).
    async fn system_admin(&mut self, conn: &mut MySqlConnection) -> sqlx::Result<Option<String>> {
        if let Some(found) = self.system_admin.get() {
            return Ok(found.clone());
        }
        let found = match self.core.settings.system_admin_id.as_deref() {
            Some(id) => {
                sqlx::query_scalar("SELECT id FROM `user` WHERE id = ?").bind(id).fetch_optional(&mut *conn).await?
            }
            None => None,
        };
        Ok(self.system_admin.get_or_init(|| found).clone())
    }

    /// Commits `tx`, then drops the recipients' badges and queues the
    /// pushes whose type is on. A push problem is logged, never returned:
    /// the notifications are already written.
    ///
    /// # Errors
    /// The commit fails.
    pub async fn commit(self, tx: Transaction<'_, MySql>) -> sqlx::Result<()> {
        let Self { written, core, pushes, .. } = self;
        written.commit(tx, &core.django_cache).await?;
        if pushes.is_empty() || !core.settings.push_configured {
            return Ok(());
        }
        match push_settings(&core).await {
            Ok(settings) => core.celery.hand_off_all(push::tasks(&pushes, &settings), "notification push"),
            Err(err) => tracing::error!(error = %err, "dispatch: push settings unreadable; no push queued"),
        }
        Ok(())
    }
}

/// The stored push switches (`get_config()["types"]`).
async fn push_settings(core: &Core) -> sqlx::Result<crate::push::config::store::Rows> {
    let mut conn = core.pool.acquire().await?;
    crate::push::config::store::load(&mut conn, &["types"], false).await
}

/// The in-app text of `d`, or none (logged) when it does not render.
fn render(d: &Dispatch<'_>) -> Option<Rendered> {
    let text = template::in_app(d.kind, &d.context);
    if text.is_none() {
        tracing::error!(kind = d.kind.as_str(), "dispatch: the in-app text did not render; nothing sent");
    }
    text
}

/// How many active users other than `actor` the plan reaches.
async fn count(conn: &mut MySqlConnection, plan: &Plan, actor: Option<&str>) -> sqlx::Result<i64> {
    let (sql, args) = plan.sql("COUNT(DISTINCT u.id)", actor);
    platform::bind_args!(sqlx::query_scalar(AssertSqlSafe(sql)), args).fetch_one(conn).await
}

/// The active users other than `actor` the plan reaches, by id.
async fn users(conn: &mut MySqlConnection, plan: &Plan, actor: Option<&str>) -> sqlx::Result<Vec<String>> {
    let (mut sql, args) = plan.sql("DISTINCT u.id", actor);
    sql.push_str(" ORDER BY u.id");
    platform::bind_args!(sqlx::query_scalar(AssertSqlSafe(sql)), args).fetch_all(conn).await
}

/// The named users of each dispatch that are active accounts, without the
/// actor or repeats, checked in one query for all of them.
async fn active_of(
    conn: &mut MySqlConnection,
    all: &[Dispatch<'_>],
    known: Vec<(usize, Vec<&str>)>,
) -> sqlx::Result<Vec<(usize, Vec<String>)>> {
    let mut wanted: Vec<&str> = known.iter().flat_map(|(_, ids)| ids.iter().copied()).collect();
    wanted.sort_unstable();
    wanted.dedup();
    let sql = concat!("SELECT u.id FROM `user` u WHERE u.id IN ({ids}) AND ", platform::active_user!());
    let active: HashSet<String> =
        fetch_in::<(String,), _>(conn, sql, &[], &wanted).await?.into_iter().map(|(id,)| id).collect();
    Ok(known
        .into_iter()
        .map(|(i, ids)| {
            let actor = all[i].actor_id;
            let mut seen = HashSet::new();
            let users = ids.into_iter().filter(|u| Some(*u) != actor && active.contains(*u) && seen.insert(*u));
            (i, users.map(str::to_owned).collect())
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_threshold_is_reached_at_its_count() {
        assert_eq!(BROADCAST_THRESHOLD, 500);
        assert!(!broadcasts(499, 500) && broadcasts(500, 500) && broadcasts(501, 500));
        assert!(!broadcasts(-1, 0) && broadcasts(0, 0));
    }
}

//! The library other crates call to write a notification.
//!
//! Wave 2's producers (IG lead and mentor grants, IG request decisions, IG
//! task review, impact projects) write Django's two plain kinds:
//!
//! - a personal row for each recipient (`NotificationUtils.insert_notification`):
//!   type `LEGACY`, category `SYSTEM`, never pushed; [`Outbox::personal`];
//! - one shared announcement for an audience (`BroadcastUtils.create_broadcast`);
//!   [`broadcast`], which the team tools use too.
//!
//! Django's typed `NotificationService.dispatch` (templates, dedupe keys,
//! push for eligible types) is [`crate::dispatch`], which writes through
//! this module.
//!
//! Rows go into the producer's transaction, so an action that rolls back
//! leaves no notification. Django's task review wrote one row per reviewer
//! in a loop; here one `INSERT` writes them all. Text is cut to the column
//! widths, as Django's producers cut it, so a long name can never fail the
//! write. A recipient whose account is gone by the time of the write is
//! left out ([`live`]), so an erased account never fails the producer's
//! action. Each recipient's badge cache is dropped after the commit
//! ([`Outbox::commit`]), as Django's `on_commit` drops it.

use std::collections::{BTreeSet, HashSet};

use chrono::{Duration, NaiveDateTime};
use platform::django_cache::DjangoCache;
use platform::py::prefix;
use platform::sql::rows;
use platform::time::now_micros;
use serde_json::Value;
use sqlx::{AssertSqlSafe, MySql, MySqlConnection, Transaction};

use crate::feed::badge;
use crate::ids::new_hex;

/// Recipients per `INSERT` (Django's `bulk_create` batch size).
const BATCH: usize = 1000;

/// The accounts of `ids` that still exist, their rows share-locked until
/// the transaction ends, as the foreign key check would lock them: an
/// account erased after the audience was read is left out instead of
/// failing the insert, and none is erased before the commit (W4-NTF-4).
///
/// # Errors
/// A failed query.
pub(crate) async fn live(conn: &mut MySqlConnection, ids: &[&str]) -> sqlx::Result<HashSet<String>> {
    let mut found = HashSet::new();
    for chunk in ids.chunks(BATCH) {
        let rows: Vec<(String,)> =
            platform::sql::fetch_in(&mut *conn, "SELECT id FROM `user` WHERE id IN ({ids}) FOR SHARE", &[], chunk)
                .await?;
        found.extend(rows.into_iter().map(|(id,)| id));
    }
    Ok(found)
}

/// A personal notification's content (`notification` columns).
#[derive(Debug, Clone, Copy)]
pub struct Note<'a> {
    /// Headline; cut to 50 characters.
    pub title: &'a str,
    /// Body; cut to 200 characters.
    pub description: &'a str,
    /// Button label; cut to 10 characters.
    pub button: Option<&'a str>,
    /// Link (also the feed's `redirect_url`); cut to 100 characters.
    pub url: Option<&'a str>,
    /// The acting user.
    pub created_by: &'a str,
}

impl Note<'_> {
    /// The note with every text cut to its column width.
    fn fitted(&self) -> Self {
        Note {
            title: prefix(self.title, 50),
            description: prefix(self.description, 200),
            button: self.button.map(|b| prefix(b, 10)),
            url: self.url.map(|u| prefix(u, 100)),
            created_by: self.created_by,
        }
    }
}

/// Personal notifications written in one transaction, and the badges to
/// drop once it commits.
#[must_use = "commit the transaction with Outbox::commit, so the recipients' badges are dropped"]
#[derive(Debug, Default)]
pub struct Outbox {
    recipients: BTreeSet<String>,
}

impl Outbox {
    /// An empty outbox.
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes `note` once to each distinct user in `recipients`; returns how
    /// many rows were written.
    pub async fn personal(
        &mut self,
        conn: &mut MySqlConnection,
        recipients: &[&str],
        note: &Note<'_>,
    ) -> sqlx::Result<usize> {
        let mut seen = BTreeSet::new();
        let pairs: Vec<(&str, Note<'_>)> =
            recipients.iter().copied().filter(|u| seen.insert(*u)).map(|u| (u, *note)).collect();
        self.personal_each(conn, &pairs).await
    }

    /// Writes one row per `(recipient, note)` pair, each with its own text
    /// (the expiry jobs name each recipient's posting or tier): one live
    /// check for every recipient and one `INSERT` per [`BATCH`] rows. Returns
    /// how many rows were written.
    pub async fn personal_each(
        &mut self,
        conn: &mut MySqlConnection,
        notes: &[(&str, Note<'_>)],
    ) -> sqlx::Result<usize> {
        let mut seen = BTreeSet::new();
        let named: Vec<&str> = notes.iter().map(|(u, _)| *u).filter(|u| seen.insert(*u)).collect();
        let alive = live(conn, &named).await?;
        let kept: Vec<(&str, Note<'_>)> =
            notes.iter().filter(|(u, _)| alive.contains(*u)).map(|(u, n)| (*u, n.fitted())).collect();
        let now = now_micros();
        for chunk in kept.chunks(BATCH) {
            let sql = format!(
                "INSERT INTO notification (id, user_id, title, description, button, url, redirect_url, \
                 created_at, created_by, type, category, is_read, is_archived, expires_at) VALUES {}",
                rows(chunk.len(), 14)
            );
            let mut q = sqlx::query(AssertSqlSafe(sql));
            for (user, note) in chunk {
                q = q
                    .bind(new_hex())
                    .bind(*user)
                    .bind(note.title)
                    .bind(note.description)
                    .bind(note.button)
                    .bind(note.url)
                    .bind(note.url)
                    .bind(now)
                    .bind(note.created_by)
                    .bind("LEGACY")
                    .bind("SYSTEM")
                    .bind(false)
                    .bind(false)
                    .bind(None::<NaiveDateTime>);
            }
            q.execute(&mut *conn).await?;
        }
        self.recipients.extend(kept.iter().map(|(u, _)| (*u).to_owned()));
        Ok(kept.len())
    }

    /// Records users written to elsewhere, so their badges drop too.
    pub(crate) fn wrote(&mut self, users: impl IntoIterator<Item = String>) {
        self.recipients.extend(users);
    }

    /// Commits `tx`, then drops the badge cache of everyone written to.
    pub async fn commit(self, tx: Transaction<'_, MySql>, cache: &DjangoCache) -> sqlx::Result<()> {
        tx.commit().await?;
        let ids: Vec<&str> = self.recipients.iter().map(String::as_str).collect();
        badge::invalidate(cache, &ids).await;
        Ok(())
    }
}

/// Who an announcement reaches (`target_type`, `target_id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target<'a> {
    /// Every active user.
    Global,
    /// Active learners of an interest group.
    InterestGroup(&'a str),
    /// Verified members of an organisation.
    Campus(&'a str),
    /// Members of a campus chapter of an interest group.
    CampusIg(&'a str),
    /// Everyone interested in an event.
    EventInterest(&'a str),
}

impl Target<'_> {
    fn kind(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::InterestGroup(_) => "interest_group",
            Self::Campus(_) => "campus",
            Self::CampusIg(_) => "campus_ig",
            Self::EventInterest(_) => "event_interest",
        }
    }

    fn id(self) -> Option<String> {
        match self {
            Self::Global => None,
            Self::InterestGroup(id) | Self::Campus(id) | Self::CampusIg(id) | Self::EventInterest(id) => {
                Some(id.to_owned())
            }
        }
    }
}

/// One `broadcast_notification` row.
#[derive(Debug, Clone)]
pub struct Broadcast<'a> {
    /// Headline; cut to 100 characters.
    pub title: &'a str,
    /// Body; cut to 300 characters.
    pub description: &'a str,
    /// Link; cut to 100 characters.
    pub url: Option<&'a str>,
    /// Audience.
    pub target: Target<'a>,
    /// Writing account.
    pub created_by: &'a str,
    /// Written at (naive UTC).
    pub created_at: NaiveDateTime,
    /// Hidden from feeds after (naive UTC).
    pub expires_at: NaiveDateTime,
    /// Producer type; `None` for the plain kinds.
    pub notif_type: Option<&'a str>,
    /// Product module (`SYSTEM` for the plain kinds).
    pub category: &'a str,
    /// Raw producer variables.
    pub context: Option<&'a Value>,
    /// The acting user, when the row records one.
    pub actor_id: Option<&'a str>,
    /// What the announcement is about, for deep links.
    pub entity_type: Option<&'a str>,
    /// The id of what it is about.
    pub entity_id: Option<&'a str>,
    /// `type:entity:occurrence` of a typed dispatch.
    pub dedupe_key: Option<&'a str>,
}

impl<'a> Broadcast<'a> {
    /// Django's `create_broadcast` defaults: written now by `created_by`, who
    /// is also the actor, category `SYSTEM`, shown for 7 days.
    pub fn plain(title: &'a str, description: &'a str, target: Target<'a>, created_by: &'a str) -> Self {
        let now = now_micros();
        Self {
            title,
            description,
            url: None,
            target,
            created_by,
            created_at: now,
            expires_at: now + Duration::days(7),
            notif_type: None,
            category: "SYSTEM",
            context: None,
            actor_id: Some(created_by),
            entity_type: None,
            entity_id: None,
            dedupe_key: None,
        }
    }
}

/// Writes `b`; returns its id (32 hex digits, as Django stores it).
pub async fn broadcast(conn: &mut MySqlConnection, b: &Broadcast<'_>) -> sqlx::Result<String> {
    let id = new_hex();
    sqlx::query(
        "INSERT INTO broadcast_notification (id, title, description, url, target_type, target_id, created_by, \
         created_at, expires_at, notif_type, category, context, actor_id, entity_type, entity_id, dedupe_key) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, CAST(? AS JSON), ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(prefix(b.title, 100))
    .bind(prefix(b.description, 300))
    .bind(b.url.map(|u| prefix(u, 100)))
    .bind(b.target.kind())
    .bind(b.target.id())
    .bind(b.created_by)
    .bind(b.created_at)
    .bind(b.expires_at)
    .bind(b.notif_type)
    .bind(b.category)
    .bind(b.context.map(Value::to_string))
    .bind(b.actor_id)
    .bind(b.entity_type.map(|t| prefix(t, 40)))
    .bind(b.entity_id.map(|e| prefix(e, 36)))
    .bind(b.dedupe_key.map(|k| prefix(k, 160)))
    .execute(conn)
    .await?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_cut_to_the_column_widths() {
        let long = "é".repeat(300);
        let note = Note { title: &long, description: &long, button: Some(&long), url: Some(&long), created_by: "u" };
        let fit = note.fitted();
        assert_eq!(fit.title.chars().count(), 50);
        assert_eq!(fit.description.chars().count(), 200);
        assert_eq!(fit.button.map(|b| b.chars().count()), Some(10));
        assert_eq!(fit.url.map(|u| u.chars().count()), Some(100));
    }

    #[test]
    fn targets_name_their_audience() {
        assert_eq!((Target::Global.kind(), Target::Global.id()), ("global", None));
        assert_eq!(Target::InterestGroup("ig").kind(), "interest_group");
        assert_eq!(Target::InterestGroup("i").id().as_deref(), Some("i"));
        let named = [
            (Target::Campus("c"), "campus"),
            (Target::CampusIg("c"), "campus_ig"),
            (Target::EventInterest("c"), "event_interest"),
        ];
        for (t, kind) in named {
            assert_eq!((t.kind(), t.id().as_deref()), (kind, Some("c")));
        }
    }

    #[test]
    fn written_users_are_recorded_once() {
        let mut out = Outbox::new();
        out.wrote(["b".to_owned(), "a".to_owned(), "b".to_owned()]);
        assert_eq!(out.recipients.iter().map(String::as_str).collect::<Vec<_>>(), ["a", "b"]);
    }
}

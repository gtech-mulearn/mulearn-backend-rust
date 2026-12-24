//! What the campus role write tests add to [`World`]: office holders, execom roles, role directory entries,
//! and reading back role links and audit rows. Directory entries and mentor nominations do not go with the
//! accounts that made them (their foreign keys do not cascade), so [`leftovers`] removes them first.

use chrono::NaiveDateTime;
use platform::permission::role;
use serde_json::Value;
use sqlx::MySqlPool;

mod access;
mod execom;
mod misc;
mod transfer;

use super::{Link, World};
use crate::common::{Fixture, token};

/// What a run leaves that its accounts do not take with them: directory titles start `W3ZD` or are made by
/// throwaway accounts, and so are nominations.
pub const LEFTOVERS: [&str; 2] = [
    "DELETE c FROM campus_execom_role c LEFT JOIN `user` u ON u.id = c.created_by \
     WHERE c.title LIKE 'W3ZD%' OR u.muid LIKE 'rs-tmp-w3zd-%'",
    "DELETE a FROM mentor_application a JOIN `user` u ON u.id = a.created_by_id WHERE u.muid LIKE 'rs-tmp-w3zd-%'",
];

/// Runs [`LEFTOVERS`].
pub async fn leftovers(pool: &MySqlPool) {
    for sql in LEFTOVERS {
        sqlx::query(sql).execute(pool).await.unwrap();
    }
}

/// The base of every role write route.
pub const BASE: &str = "dashboard/campus/";

/// `BASE` + `path`.
pub fn at(path: &str) -> String {
    format!("{BASE}{path}")
}

/// One audit row: subject, entity, ig, old and new data.
#[derive(Debug)]
pub struct Audit {
    pub subject: Option<String>,
    pub entity_name: String,
    pub entity_id: String,
    pub ig: Option<String>,
    pub old: Value,
    pub new: Value,
}

/// The audit rows of `action` by `actor`, oldest first.
pub async fn audits(pool: &MySqlPool, action: &str, actor: &Fixture) -> Vec<Audit> {
    type Row = (Option<String>, String, String, Option<String>, Option<String>, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT subject_user_id, entity_name, entity_id, ig_id, CAST(old_data AS CHAR), CAST(new_data AS CHAR)
           FROM system_action_log WHERE action_type = ? AND actor_user_id = ? ORDER BY created_at, id",
    )
    .bind(action)
    .bind(&actor.id)
    .fetch_all(pool)
    .await
    .unwrap();
    let parse = |t: Option<String>| t.map_or(Value::Null, |t| serde_json::from_str(&t).unwrap());
    rows.into_iter()
        .map(|(subject, entity_name, entity_id, ig, old, new)| Audit {
            subject,
            entity_name,
            entity_id,
            ig,
            old: parse(old),
            new: parse(new),
        })
        .collect()
}

/// Whether `user` holds (verified, active, unrevoked) a role titled `title`.
pub async fn holds(pool: &MySqlPool, user: &Fixture, title: &str) -> bool {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ?
            AND r.title = ? AND l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL)",
    )
    .bind(&user.id)
    .bind(title)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The ids of `user`'s links to `title`, by id.
pub async fn links(pool: &MySqlPool, user: &Fixture, title: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT l.id FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = ?
          ORDER BY l.id",
    )
    .bind(&user.id)
    .bind(title)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The first of `user`'s links to `title`.
pub async fn first(pool: &MySqlPool, user: &Fixture, title: &str) -> String {
    links(pool, user, title).await.remove(0)
}

impl World {
    /// A member of `org` holding `title`, and their token.
    pub async fn office(&mut self, name: &str, org: &str, title: &str) -> (Fixture, String) {
        let f = self.member(name, org).await;
        self.role(&f, title, Link::Held, self.ago(5)).await;
        let tok = token(&f);
        (f, tok)
    }

    /// A Campus Lead of `org`, and their token.
    pub async fn campus_lead(&mut self, name: &str, org: &str) -> (Fixture, String) {
        self.office(name, org, role::CAMPUS_LEAD).await
    }

    /// Flags the world's role `title` (made by [`World::role`]) as an execom role.
    pub async fn execom(&self, title: &str) {
        sqlx::query("UPDATE role SET is_execom_role = 1 WHERE title = ? AND id LIKE 'w3zd-%'")
            .bind(title)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// A role directory entry `title`, made by `by`.
    pub async fn directory(&self, title: &str, by: &Fixture) {
        sqlx::query(
            "INSERT INTO campus_execom_role (id, title, created_by, created_at, updated_by, updated_at)
             VALUES (UUID(), ?, ?, UTC_TIMESTAMP(6), ?, UTC_TIMESTAMP(6))",
        )
        .bind(title)
        .bind(&by.id)
        .bind(&by.id)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Marks every link of `user` to `org` as an alumnus's.
    pub async fn alumnus(&self, user: &Fixture, org: &str) {
        sqlx::query("UPDATE user_organization_link SET is_alumni = 1 WHERE user_id = ? AND org_id = ?")
            .bind(&user.id)
            .bind(org)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// A college of its own district and zone (`local` names all three).
    pub async fn lone_college(&self, local: &str, code: &str) -> String {
        let zone = self.zone(&format!("{local}z"), &format!("W3ZD {code} Zone")).await;
        let district = self.district(&format!("{local}d"), &format!("W3ZD {code} District"), &zone).await;
        self.college(local, code, &district).await
    }

    /// A newer verified link of `user` to `org`, made at `at`: their campus moves there.
    pub async fn moved(&self, user: &Fixture, org: &str, at: NaiveDateTime) {
        self.link(user, org, true, at).await;
    }

    /// Removes what the role writes left, then everything else.
    pub async fn done(self) {
        self.tidy().await;
        leftovers(&self.pool).await;
        self.finish().await;
    }
}

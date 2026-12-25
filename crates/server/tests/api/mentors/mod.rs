//! Wave 4b mentors (`crates/mentors`), parts 1 and 2.
//!
//! Every test makes its own accounts ([`Team`]), named after a fresh mark
//! so the notices about them can be found, and [`Team::drop`] removes what
//! they made: applications and grants, notices about them, companies and
//! organisations, audit rows, then the accounts (their links, profiles,
//! sessions and settings go with them). The Admin is the seed's; the
//! interest groups are the seed's, each test reading its own ([`ig`]).

mod access;
mod admin;
mod applications;
mod audience;
mod change;
mod company;
mod gates;
mod grants;
mod kit;
mod opportunities;
mod overview;
mod participants;
mod persona;
mod profile;
mod proposals;
mod reconcile;
mod requests;
mod reviews;
mod sessions;
mod slots;
mod verify;

use serde_json::json;
use sqlx::MySqlPool;

use crate::common::Fixture;
use crate::companies::Crew;

/// The mentor routes' prefix.
pub const M: &str = "dashboard/mentor";
/// The company mentor routes' prefix.
pub const CM: &str = "dashboard/company/mentor";

/// Fresh accounts for one test, named `<mark> <i>`.
pub struct Team {
    pub crew: Crew,
    pub mark: String,
}

impl Team {
    /// `n` throwaway accounts (hold `adding_accounts` meanwhile).
    pub async fn new(pool: &MySqlPool, tag: &str, n: usize) -> Self {
        let crew = Crew::new(pool, tag, n).await;
        let mark = crate::companies::mark(tag);
        for (i, u) in crew.users.iter().enumerate() {
            sqlx::query("UPDATE `user` SET full_name = ? WHERE id = ?")
                .bind(format!("{mark} {i}"))
                .bind(&u.id)
                .execute(pool)
                .await
                .unwrap();
        }
        Self { crew, mark }
    }

    /// The `i`-th account.
    pub fn user(&self, i: usize) -> &Fixture {
        &self.crew.users[i]
    }

    /// The `i`-th account's token.
    pub fn tok(&self, i: usize) -> &str {
        self.crew.tok(i)
    }

    /// The `i`-th account's id.
    pub fn id(&self, i: usize) -> &str {
        self.crew.id(i)
    }

    /// The `i`-th account's name.
    pub fn name(&self, i: usize) -> String {
        format!("{} {i}", self.mark)
    }

    /// A new organisation of this kind made by account 0 (it goes with
    /// that account); its id.
    pub async fn org(&self, pool: &MySqlPool, kind: &str, tag: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO organization (id, title, code, org_type, updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(format!("{} {tag}", self.mark))
        .bind(&uuid::Uuid::new_v4().simple().to_string()[..12])
        .bind(kind)
        .bind(self.id(0))
        .bind(self.id(0))
        .execute(pool)
        .await
        .unwrap();
        id
    }

    /// A company of account `owner` with this status; `(company, org)`.
    pub async fn company(&self, pool: &MySqlPool, owner: usize, status: &str, tag: &str) -> (String, String) {
        crate::companies::company(pool, self.user(owner), status, &format!("{} {tag}", self.mark)).await
    }

    /// Removes the notices that name the accounts and the applications and
    /// grants of the accounts (before their organisations go), then what
    /// [`Crew::drop`] removes.
    pub async fn drop(self, pool: &MySqlPool) {
        // Ids first, then deletes by key: a scan under DELETE locks every row
        // it reads and deadlocks with the other tests.
        let mut apps: Vec<String> = Vec::new();
        for u in &self.crew.users {
            let ids: Vec<String> = sqlx::query_scalar(
                "SELECT id FROM mentor_application
                  WHERE user_id = ? OR created_by_id = ? OR updated_by_id = ? OR verified_by_id = ?",
            )
            .bind(&u.id)
            .bind(&u.id)
            .bind(&u.id)
            .bind(&u.id)
            .fetch_all(pool)
            .await
            .unwrap();
            apps.extend(ids);
        }
        apps.sort();
        apps.dedup();
        for app in &apps {
            for sql in [
                "DELETE FROM mentor_scope_grant WHERE application_id = ?",
                "DELETE FROM mentor_application WHERE id = ?",
            ] {
                sqlx::query(sql).bind(app).execute(pool).await.unwrap();
            }
        }
        for u in &self.crew.users {
            let ids: Vec<String> =
                sqlx::query_scalar("SELECT id FROM ig_opportunity WHERE created_by = ? OR updated_by = ?")
                    .bind(&u.id)
                    .bind(&u.id)
                    .fetch_all(pool)
                    .await
                    .unwrap();
            for id in ids {
                sqlx::query("DELETE FROM ig_opportunity WHERE id = ?").bind(id).execute(pool).await.unwrap();
            }
        }
        let like = format!("%{}%", self.mark);
        crate::common::drop_notifications(pool, "description LIKE ? OR title LIKE ?", &[&like, &like]).await;
        self.crew.drop(pool).await;
    }
}

/// The `offset`-th active seed interest group by id: `(id, code)`.
pub async fn ig(pool: &MySqlPool, offset: u32) -> (String, String) {
    crate::common::seeded_ig(pool, offset).await
}

/// Gives `user` a held link of the role `title`.
pub async fn role(pool: &MySqlPool, user: &Fixture, title: &str) {
    crate::common::grant(pool, user, title, true, true).await;
}

/// An application of `user` (made by `by`); its id.
pub async fn application(
    pool: &MySqlPool,
    user: &Fixture,
    by: &Fixture,
    tier: &str,
    status: &str,
    org: Option<&str>,
    igs: &[&str],
) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let igs = (!igs.is_empty()).then(|| json!(igs).to_string());
    sqlx::query(
        "INSERT INTO mentor_application (id, user_id, mentor_tier, status, org_id, preferred_ig_ids, reason,
                                         created_by_id, updated_by_id, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, CAST(? AS JSON), 'Because', ?, ?, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(tier)
    .bind(status)
    .bind(org)
    .bind(igs)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A mentor profile of `user`, active or deactivated; its id.
pub async fn profile(pool: &MySqlPool, user: &Fixture, active: bool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_mentor (id, user_id, about, updated_by, created_by, is_active, created_at, updated_at)
         VALUES (?, ?, 'About me', ?, ?, ?, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(&user.id)
    .bind(&user.id)
    .bind(active)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// An active grant of application `app`; its id.
pub async fn grant_row(pool: &MySqlPool, app: &str, scope_type: &str, scope_id: Option<&str>, by: &Fixture) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO mentor_scope_grant (id, scope_type, scope_id, is_active, granted_by, granted_at, application_id)
         VALUES (?, ?, ?, 1, ?, UTC_TIMESTAMP(6), ?)",
    )
    .bind(&id)
    .bind(scope_type)
    .bind(scope_id)
    .bind(&by.id)
    .bind(app)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Makes `user` an approved mentor of one scope: the application, an
/// active profile (when `profile_active` is given), the grant and the
/// Mentor role. `(application, grant)`.
pub async fn mentor(
    pool: &MySqlPool,
    user: &Fixture,
    tier: &str,
    scope: &str,
    profile_active: Option<bool>,
) -> (String, String) {
    let ig_tier = tier == "IG_MENTOR";
    let org = (!ig_tier).then_some(scope);
    let igs: &[&str] = if ig_tier { &[scope] } else { &[] };
    let app = application(pool, user, user, tier, "APPROVED", org, igs).await;
    if let Some(active) = profile_active {
        profile(pool, user, active).await;
    }
    let grant = grant_row(pool, &app, tier, Some(scope), user).await;
    role(pool, user, "Mentor").await;
    (app, grant)
}

/// `(status, verification_note)` of application `id`.
pub async fn app_state(pool: &MySqlPool, id: &str) -> (String, Option<String>) {
    sqlx::query_as("SELECT status, verification_note FROM mentor_application WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The grants of application `app`: `(scope_type, scope_id, is_active)`,
/// by scope.
pub async fn grants(pool: &MySqlPool, app: &str) -> Vec<(String, Option<String>, bool)> {
    sqlx::query_as(
        "SELECT scope_type, scope_id, is_active = 1 FROM mentor_scope_grant WHERE application_id = ?
         ORDER BY scope_type, scope_id",
    )
    .bind(app)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Whether `user` holds the Mentor role.
pub async fn holds_mentor_role(pool: &MySqlPool, user: &str) -> bool {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ?
           AND r.title = 'Mentor' AND l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL)",
    )
    .bind(user)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// `user`'s MENTOR interest group links: `(ig_id, is_active)`, by group.
pub async fn ig_links(pool: &MySqlPool, user: &str) -> Vec<(String, bool)> {
    sqlx::query_as(
        "SELECT ig_id, is_active = 1 FROM user_ig_link WHERE user_id = ? AND assignment_type = 'MENTOR' ORDER BY ig_id",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// `user`'s organisation links: `(org_id, verified)`, by organisation.
pub async fn org_links(pool: &MySqlPool, user: &str) -> Vec<(String, bool)> {
    sqlx::query_as("SELECT org_id, verified = 1 FROM user_organization_link WHERE user_id = ? ORDER BY org_id")
        .bind(user)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// The audit rows about `user`: `(action, entity_id, remarks)`, oldest first.
pub async fn actions(pool: &MySqlPool, user: &str) -> Vec<(String, String, Option<String>)> {
    sqlx::query_as(
        "SELECT CAST(action_type AS CHAR), entity_id, remarks FROM system_action_log WHERE subject_user_id = ?
         ORDER BY created_at, action_type, entity_id",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The notices `user` received: `(title, description)`, by title.
pub async fn notes(pool: &MySqlPool, user: &str) -> Vec<(String, String)> {
    sqlx::query_as("SELECT title, description FROM notification WHERE user_id = ? ORDER BY title, description")
        .bind(user)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// The typed notices `user` received: `(type, entity_id)`.
pub async fn typed(pool: &MySqlPool, user: &str) -> Vec<(String, Option<String>)> {
    sqlx::query_as(
        "SELECT CAST(type AS CHAR), entity_id FROM notification WHERE user_id = ? AND entity_id IS NOT NULL
         ORDER BY type, entity_id",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The `(status, verification_note)` pairs of every application of `user`,
/// oldest first.
pub async fn apps_of(pool: &MySqlPool, user: &str) -> Vec<(String, String, Option<String>)> {
    sqlx::query_as(
        "SELECT id, status, verification_note FROM mentor_application WHERE user_id = ? ORDER BY created_at, id",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The Discord message of a role sync of `user`.
pub fn role_sync(user: &str) -> String {
    format!("user-role<|=|>update<|=|>{user}")
}

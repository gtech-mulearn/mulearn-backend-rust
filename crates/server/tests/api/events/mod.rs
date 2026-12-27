//! The dashboard events module (`dashboard/events/*`): meta lists, feeds,
//! the detail and interest, the manager's routes, co-owners, collaborators,
//! event tasks and the review queue.
//!
//! Events a test writes are titled with that test's mark and removed, with
//! everything that names them, before and after it runs. Users come from
//! [`pick`] at offsets of their own (600 and up).

mod collab;
mod manage;
mod organisers;
mod owners;
mod reads;
mod review;
mod tasks;

use serde_json::Value;
use sqlx::MySqlPool;

use crate::common::{Fixture, PLAIN, Pending, TestApp, pick, token};

/// The routes' prefix (under `/api/v1/`).
pub const E: &str = "dashboard/events";

/// The role titles these tests give (removed again by [`unrole`]).
const GIVEN: &str = "('Admins', 'Campus Lead', 'Lead Enabler', 'Enabler', 'Mentor', 'Company')";

/// [`PLAIN`] users the seed gave no event role either.
const BARE: &str = "NOT EXISTS (SELECT 1 FROM user_role_link sl JOIN role sr ON sr.id = sl.role_id
    WHERE sl.user_id = u.id AND sl.created_by <> sl.user_id
      AND sr.title IN ('Campus Lead', 'Lead Enabler', 'Enabler', 'Mentor', 'Company', 'Zonal Campus Lead',
                       'District Campus Lead'))";

/// The `graduation_year` that marks the organisation links these tests make.
pub const LINKER: &str = "rs-w4ev";

/// A test's app, a role cache handle and its callers.
pub struct Suite {
    pub t: TestApp,
    pub core: platform::Core,
}

impl Suite {
    /// The app, or `None` when DB tests are not configured.
    pub async fn start() -> Option<Self> {
        let pending = Pending::new(&[]).await?;
        legacy_name_default(&pending.pool).await;
        let core = pending.core().await;
        Some(Self { t: pending.start().await, core })
    }

    /// The `offset`-th plain user (600 and up), with no role or
    /// organisation link this suite gives.
    pub async fn user(&self, offset: u32) -> (Fixture, String) {
        let user = pick(&self.t.pool, &format!("{PLAIN} AND {BARE}"), 600 + offset).await;
        unrole(&self.t.pool, &user).await;
        unlink(&self.t.pool, &user).await;
        self.core.permissions.invalidate(&user.id).await;
        let tok = token(&user);
        (user, tok)
    }

    /// Gives `user` a verified, active role link with this title.
    pub async fn give(&self, user: &Fixture, title: &str) {
        crate::common::grant(&self.t.pool, user, title, true, true).await;
        self.core.permissions.invalidate(&user.id).await;
    }

    /// [`take`](Self::take) for each user.
    pub async fn take_all(&self, users: &[&Fixture]) {
        for user in users {
            self.take(user).await;
        }
    }

    /// Takes back every title and organisation link this suite gave `user`.
    pub async fn take(&self, user: &Fixture) {
        unrole(&self.t.pool, user).await;
        unlink(&self.t.pool, user).await;
        self.core.permissions.invalidate(&user.id).await;
    }
}

/// mu_test copies dev, whose `events` table keeps a legacy `name` column
/// (dev drift: not in db-scripts `latest.sql`, not in Django's model)
/// that is NOT NULL with no default. Under the local server's strict mode
/// an insert that leaves it out fails, so it gets the default `''` a
/// non-strict server gives it. Idempotent.
async fn legacy_name_default(pool: &MySqlPool) {
    let needs: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema = DATABASE()
           AND table_name = 'events' AND column_name = 'name' AND is_nullable = 'NO' AND column_default IS NULL)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    if needs {
        sqlx::raw_sql("ALTER TABLE events ALTER COLUMN name SET DEFAULT ''").execute(pool).await.unwrap();
    }
}

/// Removes the role links of [`GIVEN`] titles and per-group titles the user
/// gave themselves (the links tests make).
pub async fn unrole(pool: &MySqlPool, user: &Fixture) {
    crate::common::reset(pool, user).await;
    let sql = format!(
        "DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id
         WHERE l.user_id = ? AND l.created_by = l.user_id AND r.title IN {GIVEN}"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&user.id).execute(pool).await.unwrap();
}

/// Links `user` to organisation `org` (verified, not alumni), marked by
/// its graduation year [`LINKER`].
pub async fn link(pool: &MySqlPool, user: &Fixture, org: &str) {
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, graduation_year, verified, is_alumni, created_by,
                                             created_at)
         VALUES (UUID(), ?, ?, ?, 1, 0, ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(org)
    .bind(LINKER)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// Removes the organisation links [`link`] gave `user`.
pub async fn unlink(pool: &MySqlPool, user: &Fixture) {
    sqlx::query("DELETE FROM user_organization_link WHERE user_id = ? AND graduation_year = ?")
        .bind(&user.id)
        .bind(LINKER)
        .execute(pool)
        .await
        .unwrap();
}

/// The `offset`-th seeded campus (from the last id) no user is linked to:
/// its id, title and type.
pub async fn lone_campus(pool: &MySqlPool, offset: u32) -> (String, String, String) {
    let sql = format!(
        "SELECT o.id, o.title, o.org_type FROM organization o WHERE o.org_type IN ('College', 'School') AND o.created_at < ?
           AND NOT EXISTS (SELECT 1 FROM user_organization_link l WHERE l.org_id = o.id AND NOT (l.graduation_year <=> '{LINKER}'))
         ORDER BY o.id DESC LIMIT 1 OFFSET {offset}"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(crate::common::run_start()).fetch_one(pool).await.unwrap()
}

/// The `offset`-th seeded interest group (from the last id) whose code no
/// other suite grants titles of: id, name, code.
pub async fn group(pool: &MySqlPool, offset: u32) -> (String, String, String) {
    let sql = format!(
        "SELECT id, name, code FROM interest_group WHERE code IS NOT NULL AND code <> '' AND created_at < ?
           AND code NOT IN ('AI', 'bc', 'CLOUD', 'w1tWEB', 'DS', 'WEB')
         ORDER BY id DESC LIMIT 1 OFFSET {offset}"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(crate::common::run_start()).fetch_one(pool).await.unwrap()
}

/// The active holders of a verified, active, unrevoked link with this
/// exact title, by id: the people a title reaches.
pub async fn holders(pool: &MySqlPool, title: &str, org: Option<&str>) -> Vec<String> {
    let linked = org.map_or(String::new(), |o| {
        format!(
            " AND EXISTS (SELECT 1 FROM user_organization_link uol WHERE uol.user_id = u.id AND uol.org_id = '{o}'
                 AND uol.verified = 1 AND uol.is_alumni = 0)"
        )
    });
    let sql = format!(
        "SELECT DISTINCT u.id FROM user_role_link l JOIN role r ON r.id = l.role_id JOIN `user` u ON u.id = l.user_id
         WHERE r.title = BINARY ? AND l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL
           AND u.suspended_at IS NULL AND u.suspended_by IS NULL{linked}
         ORDER BY u.id"
    );
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(title).fetch_all(pool).await.unwrap()
}

/// Inserts an event titled `{mark}{name}` created by `by`: a global online
/// event of the Admins starting tomorrow, then `set` column by column.
pub async fn event(pool: &MySqlPool, mark: &str, name: &str, by: &Fixture, set: &[(&str, &str)]) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO events (id, title, slug, description, status, start_datetime, end_datetime, organiser_type,
                             created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, ?, 'About it', 'draft', UTC_TIMESTAMP() + INTERVAL 1 DAY, UTC_TIMESTAMP() + INTERVAL 2 DAY,
                 'admin', ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(format!("{mark}{name}"))
    .bind(format!("rs-{id}"))
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    for (column, value) in set {
        let sql = format!("UPDATE events SET {column} = ? WHERE id = ?");
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(*value).bind(&id).execute(pool).await.unwrap();
    }
    id
}

/// Removes the events titled with `mark` and every row that names them.
pub async fn cleanup(pool: &MySqlPool, mark: &str) {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM events WHERE title LIKE CONCAT(?, '%')")
        .bind(mark)
        .fetch_all(pool)
        .await
        .unwrap();
    for id in &ids {
        for (sql, binds) in [
            (
                "DELETE FROM system_action_log WHERE entity_id = ? OR entity_id IN
                   (SELECT ec.id FROM events_connection ec WHERE ec.event_id = ?)
                   OR (entity_name = 'events_connection' AND ? IN (JSON_UNQUOTE(JSON_EXTRACT(new_data, '$.event_id')),
                                                               JSON_UNQUOTE(JSON_EXTRACT(old_data, '$.event_id'))))
                   OR (entity_name = 'task_list' AND entity_id IN (SELECT t.id FROM task_list t WHERE t.event_id = ?))",
                4,
            ),
            ("DELETE FROM karma_activity_log WHERE task_id IN (SELECT t.id FROM task_list t WHERE t.event_id = ?)", 1),
            ("DELETE FROM task_list WHERE event_id = ?", 1),
            ("DELETE FROM notification WHERE entity_id = ?", 1),
        ] {
            let q = (0..binds).fold(sqlx::query(sql), |q, _| q.bind(id));
            q.execute(pool).await.unwrap();
        }
        crate::common::drop_broadcasts(pool, "b.entity_id = ?", &[id]).await;
        sqlx::query("DELETE FROM events WHERE id = ?").bind(id).execute(pool).await.unwrap();
    }
}

/// The `events_log` rows of an event, sorted by their text: rows written in
/// one second have no order (`edited_at` holds whole seconds).
pub async fn logged(pool: &MySqlPool, event: &str) -> Vec<Value> {
    let mut rows: Vec<String> =
        sqlx::query_scalar("SELECT CAST(changed_fields AS CHAR) FROM events_log WHERE event_id = ?")
            .bind(event)
            .fetch_all(pool)
            .await
            .unwrap();
    let mut values: Vec<Value> = rows.drain(..).map(|r| serde_json::from_str(&r).unwrap()).collect();
    values.sort_by_key(Value::to_string);
    values
}

/// The audit actions about `entity`, sorted by their text.
pub async fn audited(pool: &MySqlPool, entity: &str) -> Vec<String> {
    let mut actions: Vec<String> =
        sqlx::query_scalar("SELECT CAST(action_type AS CHAR) FROM system_action_log WHERE entity_id = ?")
            .bind(entity)
            .fetch_all(pool)
            .await
            .unwrap();
    actions.sort();
    actions
}

/// `(user, type, title, description)` of the notifications about `event`.
pub async fn notices(pool: &MySqlPool, event: &str) -> Vec<(String, String, String, String)> {
    sqlx::query_as(
        "SELECT user_id, type, title, description FROM notification WHERE entity_id = ? ORDER BY type, user_id",
    )
    .bind(event)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// One value `sql` selects, its `?` bound to `args`.
pub async fn one(pool: &MySqlPool, sql: &str, args: &[&str]) -> String {
    let q = args.iter().fold(sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())), |q, a| q.bind(a.to_string()));
    q.fetch_one(pool).await.unwrap()
}

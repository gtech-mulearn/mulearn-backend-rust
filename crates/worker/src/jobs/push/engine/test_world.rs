//! Rows the engine tests make: an owner account with an interest group of
//! its own, learners, circles, meetings, events, tasks and karma. Dropping
//! the accounts removes everything (`ON DELETE CASCADE`) but events, which
//! [`World::drop_all`] deletes first (`events.created_by` restricts).

use chrono::NaiveDateTime;

use crate::jobs::test_ctx::{drop_user, new_user};
use crate::testing::Env;

/// A fresh id.
fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// One test's rows.
pub struct World<'a> {
    /// The services.
    pub env: &'a Env,
    /// The account that owns the group, circles, events and tasks.
    pub owner: String,
    /// Its interest group.
    pub ig: String,
    users: Vec<String>,
    events: Vec<String>,
}

impl<'a> World<'a> {
    /// An owner and its interest group.
    pub async fn new(env: &'a Env) -> Self {
        let owner = new_user(env, "eng-owner").await;
        let ig = id();
        let tag = uuid::Uuid::new_v4().simple().to_string();
        sqlx::query(
            "INSERT INTO interest_group (id, name, code, status, updated_by, updated_at, created_by, created_at) \
             VALUES (?, ?, ?, 'active', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&ig)
        .bind(format!("Eng {tag}"))
        .bind(format!("E{}", &tag[..9]))
        .bind(&owner)
        .bind(&owner)
        .execute(&env.core.pool)
        .await
        .unwrap();
        Self { env, owner, ig, users: Vec::new(), events: Vec::new() }
    }

    async fn run(&self, sql: &str, args: &[&str]) {
        let q = args.iter().fold(sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())), |q, a| q.bind((*a).to_owned()));
        q.execute(&self.env.core.pool).await.unwrap();
    }

    /// A fresh learner.
    pub async fn user(&mut self, tag: &str) -> String {
        let u = new_user(self.env, tag).await;
        self.users.push(u.clone());
        u
    }

    /// A circle of the group, titled `title`.
    pub async fn circle(&self, title: &str) -> String {
        let c = id();
        let sql = "INSERT INTO learning_circle (id, title, description, ig_id, updated_at, created_by, created_at) \
                   VALUES (?, ?, 'An engine test circle', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())";
        self.run(sql, &[&c, title, &self.ig, &self.owner]).await;
        c
    }

    /// `user`'s link to `circle`, `accepted` (`NULL` for `None`).
    pub async fn member(&self, user: &str, circle: &str, accepted: Option<bool>) {
        sqlx::query(
            "INSERT INTO user_circle_link (id, user_id, circle_id, accepted, created_at) VALUES (?, ?, ?, ?, UTC_TIMESTAMP())",
        )
        .bind(id())
        .bind(user)
        .bind(circle)
        .bind(accepted)
        .execute(&self.env.core.pool)
        .await
        .unwrap();
    }

    /// A meeting of `circle` at `at` (UTC).
    pub async fn meeting(&self, circle: &str, title: &str, at: NaiveDateTime) -> String {
        let m = id();
        sqlx::query(
            "INSERT INTO circle_meeting_log (id, circle_id, meet_code, title, description, mode, coord_x, coord_y, \
             meet_place, meet_link, meet_time, duration, created_by, created_at, updated_at) \
             VALUES (?, ?, 'ENG1', ?, '', 'online', 0, 0, '', 'https://meet.test/e', ?, 45, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
        )
        .bind(&m)
        .bind(circle)
        .bind(title)
        .bind(at)
        .bind(&self.owner)
        .execute(&self.env.core.pool)
        .await
        .unwrap();
        m
    }

    /// An event starting at `start` (UTC) in `status`, soft-deleted when
    /// `deleted`.
    pub async fn event(&mut self, title: &str, start: NaiveDateTime, status: &str, deleted: bool) -> String {
        let e = id();
        sqlx::query(
            "INSERT INTO events (id, name, title, created_by, updated_by, created_at, updated_at, start_datetime, \
             end_datetime, organiser_type, status, deleted_at) \
             VALUES (?, 'eng', ?, ?, ?, NOW(), NOW(), ?, ? + INTERVAL 1 HOUR, 'admin', ?, IF(?, NOW(), NULL))",
        )
        .bind(&e)
        .bind(title)
        .bind(&self.owner)
        .bind(&self.owner)
        .bind(start)
        .bind(start)
        .bind(status)
        .bind(deleted)
        .execute(&self.env.core.pool)
        .await
        .unwrap();
        self.events.push(e.clone());
        e
    }

    /// `user` is interested in `event`.
    pub async fn interest(&self, event: &str, user: &str) {
        let sql = "INSERT INTO events_interest (id, event_id, user_id, expressed_at) VALUES (?, ?, ?, NOW())";
        self.run(sql, &[&id(), event, user]).await;
    }

    /// A task of the group made at `created` (UTC).
    pub async fn task(&self, active: bool, created: NaiveDateTime) -> String {
        let t = id();
        let ty: String = sqlx::query_scalar("SELECT id FROM task_type ORDER BY id LIMIT 1")
            .fetch_one(&self.env.core.pool)
            .await
            .expect("mu_test has task types");
        sqlx::query(
            "INSERT INTO task_list (id, hashtag, title, type_id, ig_id, active, updated_by, updated_at, created_by, \
             created_at) VALUES (?, ?, 'Engine test task', ?, ?, ?, ?, UTC_TIMESTAMP(), ?, ?)",
        )
        .bind(&t)
        .bind(format!("#eng{}", &uuid::Uuid::new_v4().simple().to_string()[..16]))
        .bind(ty)
        .bind(&self.ig)
        .bind(active)
        .bind(&self.owner)
        .bind(&self.owner)
        .bind(created)
        .execute(&self.env.core.pool)
        .await
        .unwrap();
        t
    }

    /// `user` joins the group.
    pub async fn join_group(&self, user: &str) {
        let sql = "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active) \
                   VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), 'LEARNER', 1)";
        self.run(sql, &[&id(), user, &self.ig, user]).await;
    }

    /// Karma for `user` on `task` at `at` (UTC).
    pub async fn karma(&self, user: &str, task: &str, at: NaiveDateTime) {
        sqlx::query(
            "INSERT INTO karma_activity_log (id, user_id, karma, task_id, appraiser_approved, updated_by, updated_at, \
             created_by, created_at) VALUES (?, ?, 10, ?, 1, ?, ?, ?, ?)",
        )
        .bind(id())
        .bind(user)
        .bind(task)
        .bind(user)
        .bind(at)
        .bind(user)
        .bind(at)
        .execute(&self.env.core.pool)
        .await
        .unwrap();
    }

    /// A delivery row of `user` from `source` with `status`, `variant`,
    /// made at `created` and opened at `opened`.
    pub async fn logged(
        &self,
        user: &str,
        (source, status, variant): (&str, &str, Option<&str>),
        created: NaiveDateTime,
        opened: Option<NaiveDateTime>,
    ) {
        sqlx::query(
            "INSERT INTO push_delivery_log (id, user_id, source, kind, variant, dedupe_key, status, title, body, \
             device_count, opened_at, created_at) VALUES (?, ?, ?, 'ENGAGEMENT', ?, ?, ?, 't', 'b', 1, ?, ?)",
        )
        .bind(id())
        .bind(user)
        .bind(source)
        .bind(variant)
        .bind(format!("ENG-TEST:{}", id()))
        .bind(status)
        .bind(opened)
        .bind(created)
        .execute(&self.env.core.pool)
        .await
        .unwrap();
    }

    /// Sets the `last_seen_at` of `user`'s devices.
    pub async fn seen(&self, user: &str, at: NaiveDateTime) {
        sqlx::query("UPDATE user_push_device SET last_seen_at = ? WHERE user_id = ?")
            .bind(at)
            .bind(user)
            .execute(&self.env.core.pool)
            .await
            .unwrap();
    }

    /// Deletes every row: events, learners, then the owner.
    pub async fn drop_all(self) {
        for e in &self.events {
            sqlx::query("DELETE FROM events WHERE id = ?").bind(e).execute(&self.env.core.pool).await.unwrap();
        }
        for u in self.users.iter().chain([&self.owner]) {
            drop_user(self.env, u).await;
        }
    }
}

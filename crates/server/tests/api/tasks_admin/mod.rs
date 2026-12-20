//! The task pages (`dashboard/task/*`): task types, the reference lists,
//! staff task administration, the review queue and the public list.
//!
//! The seed's Admin is the staff caller; users with no staff role come from
//! [`crate::common::someone`]-style picks. Rows a test writes carry that
//! test's mark (a title or hashtag prefix), and each test first removes what
//! a failed run of it left.

mod staff;
mod types;

use sqlx::MySqlPool;

use crate::common::{Fixture, TestApp, admin, pick, token};

/// The task routes' prefix (under `/api/v1/`).
pub const T: &str = "dashboard/task";

/// Active users with no Admins, Fellow or Associate link (on `user u`).
pub const UNSTAFFED: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id
                    AND r.title IN ('Admins', 'Fellow', 'Associate'))";

/// A test's callers: the Admin and a user with no staff role.
pub struct Staff {
    pub t: TestApp,
    pub admin: Fixture,
    pub admin_token: String,
    pub plain: Fixture,
    pub plain_token: String,
}

impl Staff {
    /// The app, the Admin and the `offset`-th unstaffed user.
    pub async fn start(offset: u32) -> Option<Self> {
        let t = TestApp::start().await?;
        let admin = admin(&t.pool).await;
        let plain = pick(&t.pool, UNSTAFFED, offset).await;
        Some(Self { admin_token: token(&admin), plain_token: token(&plain), admin, plain, t })
    }
}

/// Removes the task types titled with `mark` and the tasks whose hashtag
/// starts with it.
pub async fn cleanup(pool: &MySqlPool, mark: &str) {
    for sql in [
        "DELETE s FROM task_skill_link s JOIN task_list t ON t.id = s.task_id WHERE t.hashtag LIKE CONCAT(?, '%')",
        "DELETE FROM system_action_log WHERE entity_name = 'task_list' AND entity_id IN
         (SELECT id FROM task_list WHERE hashtag LIKE CONCAT(?, '%'))",
        "DELETE FROM task_list WHERE hashtag LIKE CONCAT(?, '%')",
        "DELETE FROM task_type WHERE title LIKE CONCAT(?, '%')",
    ] {
        sqlx::query(sql).bind(mark).execute(pool).await.unwrap();
    }
}

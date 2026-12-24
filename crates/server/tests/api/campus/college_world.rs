//! What the campus page tests (`dashboard/campus/*`) add to a [`World`]: interest groups and their links,
//! IG chapters, social links, learning circles with members and meetings, departments, member link details
//! and campus mentors. Rows no account's deletion removes (chapters and social links point at their makers
//! without a cascade; mentor rows) carry `w3zd-` ids and go in [`World::tidy`], which a world's sweep also
//! runs first.

use chrono::NaiveDateTime;

use super::World;
use crate::common::Fixture;

/// Removes the rows [`World::tidy`] owns.
pub const LEFTOVERS: [&str; 5] = [
    "DELETE FROM campus_ig_chapter WHERE id LIKE 'w3zd-%'",
    "DELETE FROM campus_social_link WHERE id LIKE 'w3zd-%'",
    "DELETE FROM mentor_scope_grant WHERE id LIKE 'w3zd-%'",
    "DELETE FROM user_mentor WHERE id LIKE 'w3zd-%'",
    "DELETE FROM mentor_application WHERE id LIKE 'w3zd-%'",
];

/// Runs [`LEFTOVERS`].
pub async fn leftovers(pool: &sqlx::MySqlPool) {
    for sql in LEFTOVERS {
        sqlx::query(sql).execute(pool).await.unwrap();
    }
}

/// A campus mentor's grant.
#[derive(Debug, Clone, Copy)]
pub struct Grant {
    /// The application is approved.
    pub approved: bool,
    /// The grant is active.
    pub active: bool,
}

impl World {
    /// An interest group of `category`, its code `code` (at most five letters).
    pub async fn ig(&self, local: &str, name: &str, code: &str, category: &str) -> String {
        let id = self.id(local);
        sqlx::query(
            "INSERT INTO interest_group (id, name, code, category, status, leads, about, updated_by, updated_at,
                                         created_by, created_at)
             VALUES (?, ?, ?, ?, 'active', '[]', 'W3ZD test group', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(name)
        .bind(code)
        .bind(category)
        .bind(&self.owner.id)
        .bind(&self.owner.id)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// A link of `user` to `ig` as `assignment`, made at `at`.
    pub async fn ig_link(&self, user: &Fixture, ig: &str, active: bool, assignment: &str, at: NaiveDateTime) {
        sqlx::query(
            "INSERT INTO user_ig_link (id, user_id, ig_id, is_active, assignment_type, created_by, created_at)
             VALUES (UUID(), ?, ?, ?, ?, ?, ?)",
        )
        .bind(&user.id)
        .bind(ig)
        .bind(active)
        .bind(assignment)
        .bind(&self.owner.id)
        .bind(at)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// An IG chapter of `org`, made at `at`.
    pub async fn chapter(
        &self,
        local: &str,
        org: &str,
        ig: &str,
        lead: Option<&Fixture>,
        active: bool,
        at: NaiveDateTime,
    ) {
        sqlx::query(
            "INSERT INTO campus_ig_chapter (id, org_id, ig_id, lead_id, is_active, created_by, created_at, updated_by,
                                            updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(self.id(local))
        .bind(org)
        .bind(ig)
        .bind(lead.map(|f| &f.id))
        .bind(active)
        .bind(&self.owner.id)
        .bind(at)
        .bind(&self.owner.id)
        .bind(at)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// A social link of `org`, made at `at`; returns its id.
    pub async fn social(&self, local: &str, org: &str, platform: &str, url: &str, at: NaiveDateTime) -> String {
        let id = self.id(local);
        sqlx::query(
            "INSERT INTO campus_social_link (id, org_id, platform, url, created_by, created_at, updated_by, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(org)
        .bind(platform)
        .bind(url)
        .bind(&self.owner.id)
        .bind(at)
        .bind(&self.owner.id)
        .bind(at)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// A learning circle of `org` in `ig`, made by `creator` at `at`.
    pub async fn circle(
        &self,
        local: &str,
        title: &str,
        org: &str,
        ig: &str,
        creator: &Fixture,
        at: NaiveDateTime,
    ) -> String {
        let id = self.id(local);
        sqlx::query(
            "INSERT INTO learning_circle (id, title, description, ig_id, org_id, updated_at, created_by, created_at)
             VALUES (?, ?, 'W3ZD circle', ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(title)
        .bind(ig)
        .bind(org)
        .bind(at)
        .bind(&creator.id)
        .bind(at)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// `user` in `circle`.
    pub async fn in_circle(&self, user: &Fixture, circle: &str, lead: bool, accepted: bool) {
        sqlx::query(
            "INSERT INTO user_circle_link (id, user_id, circle_id, `lead`, accepted, created_at)
             VALUES (UUID(), ?, ?, ?, ?, UTC_TIMESTAMP())",
        )
        .bind(&user.id)
        .bind(circle)
        .bind(lead)
        .bind(accepted)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// A meeting of `circle` at `at`.
    pub async fn meeting(&self, circle: &str, at: NaiveDateTime) {
        sqlx::query(
            "INSERT INTO circle_meeting_log (id, circle_id, meet_code, title, description, mode, coord_x, coord_y,
                                             meet_place, meet_link, meet_time, duration, created_by, created_at,
                                             updated_at)
             VALUES (UUID(), ?, 'w3zd', 'W3ZD meet', '', 'online', 0, 0, '', 'https://meet.test/x', ?, 45, ?,
                     UTC_TIMESTAMP(), UTC_TIMESTAMP())",
        )
        .bind(circle)
        .bind(at)
        .bind(&self.owner.id)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// A department.
    pub async fn department(&self, local: &str, title: &str) -> String {
        let id = self.id(local);
        sqlx::query(
            "INSERT INTO department (id, title, updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(title)
        .bind(&self.owner.id)
        .bind(&self.owner.id)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// Sets the department, graduation year and alumni flag of `user`'s links to `org`.
    pub async fn details(&self, user: &Fixture, org: &str, department: Option<&str>, year: Option<&str>, alumni: bool) {
        sqlx::query(
            "UPDATE user_organization_link SET department_id = ?, graduation_year = ?, is_alumni = ?
              WHERE user_id = ? AND org_id = ?",
        )
        .bind(department)
        .bind(year)
        .bind(alumni)
        .bind(&user.id)
        .bind(org)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Makes `user` a campus mentor of `college`, from an application and grant in the states `grant` says.
    pub async fn mentor(&self, user: &Fixture, college: &str, grant: Grant) {
        let local = &user.id[..8];
        let (app, profile) = (self.id(&format!("app-{local}")), self.id(&format!("mp-{local}")));
        let status = if grant.approved { "APPROVED" } else { "PENDING" };
        let run = |sql: &'static str, args: Vec<String>| async move {
            let mut q = sqlx::query(sql);
            for a in args {
                q = q.bind(a);
            }
            q.execute(&self.pool).await.unwrap();
        };
        let u = user.id.clone();
        run(
            "INSERT INTO mentor_application (id, user_id, mentor_tier, status, created_by_id, updated_by_id, created_at,
                                             updated_at)
             VALUES (?, ?, 'CAMPUS_MENTOR', ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
            vec![app.clone(), u.clone(), status.into(), u.clone(), u.clone()],
        )
        .await;
        run(
            "INSERT INTO user_mentor (id, user_id, updated_by, created_by, mentor_tier, status, is_active)
             VALUES (?, ?, ?, ?, 'CAMPUS_MENTOR', ?, 1)",
            vec![profile.clone(), u.clone(), u.clone(), u.clone(), status.into()],
        )
        .await;
        let active = if grant.active { "1" } else { "0" };
        run(
            "INSERT INTO mentor_scope_grant (id, mentor_id, scope_type, scope_id, is_active, granted_by, granted_at,
                                             application_id)
             VALUES (?, ?, 'CAMPUS_MENTOR', ?, ?, ?, UTC_TIMESTAMP(), ?)",
            vec![self.id(&format!("g-{local}")), profile, college.into(), active.into(), u, app],
        )
        .await;
    }

    /// A karma log of `user` at `at` no appraiser has judged.
    pub async fn pending_log(&self, user: &Fixture, at: NaiveDateTime) {
        sqlx::query(
            "INSERT INTO karma_activity_log (id, user_id, karma, task_id, appraiser_approved, updated_by, updated_at,
                                             created_by, created_at)
             VALUES (UUID(), ?, 10, ?, NULL, ?, ?, ?, ?)",
        )
        .bind(&user.id)
        .bind(&self.task)
        .bind(&self.owner.id)
        .bind(at)
        .bind(&self.owner.id)
        .bind(at)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Removes the rows no account's deletion removes; call before [`World::finish`].
    pub async fn tidy(&self) {
        leftovers(&self.pool).await;
    }
}

//! Wave 4b companies, parts 1 and 2 (`crates/companies`), and the career
//! lab (`crates/career_lab`).
//!
//! Every test makes its own accounts ([`Crew`]) and rows, named with a fresh
//! [`mark`], and [`Crew::drop`] removes them: the companies the accounts own
//! (their jobs, rules, applications, shortlists, feedback, templates and
//! tasks go with them), organisations, links, mentor grants, notifications,
//! hiring posts and audit rows, then the accounts.

mod admin;
mod analytics;
mod applications;
mod apply;
mod career_lab;
mod collab;
mod deactivation;
mod delegates;
mod feedback;
mod jobs;
mod jobs_review;
mod kit;
mod paths;
mod profile;
mod public;
mod register;
mod roles;
mod sponsor;
mod talent;
mod tasks;
mod templates;
mod views;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{Fixture, Res, drop_account, throwaway, token};

/// The routes' prefix.
pub const C: &str = "dashboard/company";

/// A document link registrations carry.
pub const DOC: &str = "https://docs.example.com/w4c.pdf";

/// A fresh mark: `w4c<tag><8 hex>`.
pub fn mark(tag: &str) -> String {
    format!("w4c{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// Fresh accounts for one test, with their tokens.
pub struct Crew {
    pub users: Vec<Fixture>,
    pub tokens: Vec<String>,
}

impl Crew {
    /// `n` throwaway accounts (hold `adding_accounts` meanwhile).
    pub async fn new(pool: &MySqlPool, tag: &str, n: usize) -> Self {
        let mut users = Vec::new();
        for _ in 0..n {
            users.push(throwaway(pool, tag).await);
        }
        let tokens = users.iter().map(token).collect();
        Self { users, tokens }
    }

    /// The `i`-th account's token.
    pub fn tok(&self, i: usize) -> &str {
        self.tokens[i].as_str()
    }

    /// The `i`-th account's id.
    pub fn id(&self, i: usize) -> &str {
        self.users[i].id.as_str()
    }

    /// Removes what the accounts made or received, then the accounts.
    pub async fn drop(self, pool: &MySqlPool) {
        for u in &self.users {
            let owned: Vec<(String, Option<String>)> =
                sqlx::query_as("SELECT id, org_id FROM company WHERE company_user_id = ?")
                    .bind(&u.id)
                    .fetch_all(pool)
                    .await
                    .unwrap();
            let ids: Vec<&str> = owned.iter().map(|(id, _)| id.as_str()).collect();
            let orgs: Vec<&str> = owned.iter().filter_map(|(_, o)| o.as_deref()).collect();
            for id in &ids {
                crate::common::drop_notifications(pool, "entity_id = ?", &[id]).await;
            }
            if !ids.is_empty() {
                for sql in [
                    "DELETE FROM system_action_log WHERE entity_id IN ({ids})",
                    "DELETE FROM company_collaboration WHERE company_id IN ({ids})",
                    "DELETE FROM company_admin_link WHERE company_id IN ({ids})",
                    "UPDATE interest_group SET sponsor_company_id = NULL WHERE sponsor_company_id IN ({ids})",
                    "DELETE FROM company_talent_shortlist WHERE company_id IN ({ids})",
                    "DELETE FROM company_feedback WHERE company_id IN ({ids})",
                    "DELETE FROM company_event_template WHERE company_id IN ({ids})",
                    "DELETE FROM company_task_template WHERE company_id IN ({ids})",
                    "DELETE k FROM task_skill_link k JOIN task_list t ON t.id = k.task_id
                      WHERE t.submitted_by_company_id IN ({ids})",
                    "DELETE k FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
                      WHERE t.submitted_by_company_id IN ({ids})",
                    "DELETE FROM task_list WHERE submitted_by_company_id IN ({ids})",
                    "DELETE FROM company WHERE id IN ({ids})",
                ] {
                    platform::sql::query_in(sql, &[], &ids).execute(pool).await.unwrap();
                }
            }
            if !orgs.is_empty() {
                platform::sql::query_in("DELETE FROM organization WHERE id IN ({ids})", &[], &orgs)
                    .execute(pool)
                    .await
                    .unwrap();
            }
        }
        for u in &self.users {
            let who = "user_id = ? OR created_by = ? OR actor_id = ?";
            crate::common::drop_notifications(pool, who, &[&u.id, &u.id, &u.id]).await;
            for sql in [
                "DELETE FROM company_admin_link WHERE user_id = ? OR created_by = ? OR updated_by = ?",
                "DELETE FROM company_jobs WHERE created_by = ? OR updated_by = ? OR approved_by = ?",
                "DELETE FROM mentor_scope_grant WHERE application_id IN
                   (SELECT id FROM mentor_application WHERE user_id = ? OR created_by_id = ? OR updated_by_id = ?)",
                "DELETE FROM mentor_application WHERE user_id = ? OR created_by_id = ? OR updated_by_id = ?",
            ] {
                sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&u.id).bind(&u.id).bind(&u.id).execute(pool).await.unwrap();
            }
        }
        for u in &self.users {
            for sql in [
                "DELETE FROM company_talent_shortlist WHERE user_id = ? OR created_by = ?",
                "DELETE FROM company_feedback WHERE submitted_by = ? OR submitted_by = ?",
                "DELETE FROM events_connection WHERE created_by = ? OR updated_by = ?",
                "DELETE FROM hiring WHERE created_by_id = ? OR updated_by_id = ?",
            ] {
                sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&u.id).bind(&u.id).execute(pool).await.unwrap();
            }
            crate::common::reset(pool, u).await;
        }
        for u in &self.users {
            drop_account(pool, u).await;
        }
    }
}

/// A fresh 12-character organisation code.
fn code() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_owned()
}

/// A company of `owner` with this status and a `Company` organisation;
/// `(company, org)`.
pub async fn company(pool: &MySqlPool, owner: &Fixture, status: &str, name: &str) -> (String, String) {
    let org = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO organization (id, title, code, org_type, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, ?, 'Company', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&org)
    .bind(name)
    .bind(code())
    .bind(&owner.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO company (id, company_user_id, name, description, slug, status, org_id, verification_document_url,
                              verification_requested_at, verified_at)
         VALUES (?, ?, ?, 'About us', ?, ?, ?, ?, UTC_TIMESTAMP(6), IF(? = 'verified', UTC_TIMESTAMP(6), NULL))",
    )
    .bind(&id)
    .bind(&owner.id)
    .bind(name)
    .bind(name)
    .bind(status)
    .bind(&org)
    .bind(DOC)
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
    (id, org)
}

/// A co-admin link of `user` to `company` with this status, invited by
/// `by`; its id.
pub async fn link(pool: &MySqlPool, company: &str, user: &Fixture, by: &Fixture, status: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO company_admin_link (id, company_id, user_id, role, status, invited_by_id, invited_at, responded_at,
                                         created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, ?, 'co_admin', ?, ?, UTC_TIMESTAMP(6), IF(? = 'Accepted', UTC_TIMESTAMP(6), NULL), ?, ?,
                 UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
    )
    .bind(&id)
    .bind(company)
    .bind(&user.id)
    .bind(status)
    .bind(&by.id)
    .bind(status)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Makes `user` a company mentor of `org` (an approved application and an
/// active grant), with an active mentor profile or a deactivated one; the
/// grant's id.
pub async fn mentor(pool: &MySqlPool, user: &Fixture, org: &str, active: bool) -> String {
    let app = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO mentor_application (id, user_id, mentor_tier, status, created_by_id, updated_by_id, created_at,
                                         updated_at)
         VALUES (?, ?, 'COMPANY', 'APPROVED', ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&app)
    .bind(&user.id)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_mentor (id, user_id, updated_by, created_by, mentor_tier, status, is_active)
         VALUES (UUID(), ?, ?, ?, 'COMPANY_MENTOR', 'APPROVED', ?)",
    )
    .bind(&user.id)
    .bind(&user.id)
    .bind(&user.id)
    .bind(active)
    .execute(pool)
    .await
    .unwrap();
    let grant = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO mentor_scope_grant (id, scope_type, scope_id, is_active, granted_by, granted_at, application_id)
         VALUES (?, 'COMPANY_MENTOR', ?, 1, ?, UTC_TIMESTAMP(), ?)",
    )
    .bind(&grant)
    .bind(org)
    .bind(&user.id)
    .bind(&app)
    .execute(pool)
    .await
    .unwrap();
    grant
}

/// A job of `company` by `by` with this status; its id.
pub async fn job(pool: &MySqlPool, company: &str, by: &Fixture, status: &str, title: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO company_jobs (id, company_id, title, job_type, status, created_by, updated_by, rejection_reason)
         VALUES (?, ?, ?, 'Remote', ?, ?, ?, IF(? = 'Needs Revision', 'Fix the pay', NULL))",
    )
    .bind(&id)
    .bind(company)
    .bind(title)
    .bind(status)
    .bind(&by.id)
    .bind(&by.id)
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// An application of `user` to `job` with this status; its id.
pub async fn application(pool: &MySqlPool, job: &str, user: &Fixture, status: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_job_application (id, job_id, user_id, resume_link, status, applied_at, updated_at)
         VALUES (?, ?, ?, 'https://cv.example.com/a', ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(job)
    .bind(&user.id)
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// The notifications `user_id` received about `entity`: `(title, description)`,
/// by title (rows stamped within one second come back in any order).
pub async fn notes(pool: &MySqlPool, user_id: &str, entity: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT title, description FROM notification WHERE user_id = ? AND entity_id = ? ORDER BY title, description",
    )
    .bind(user_id)
    .bind(entity)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// One `(title, description)` pair.
pub fn note(title: &str, description: &str) -> (String, String) {
    (title.to_owned(), description.to_owned())
}

/// The audit rows about company `id`: `(action, actor, old, new)`.
pub async fn audits(pool: &MySqlPool, id: &str) -> Vec<(String, String, Value, Value)> {
    crate::projects::audits(pool, "company", id).await
}

/// `col` of the row `id` of `table`, as text.
pub async fn column(pool: &MySqlPool, table: &str, col: &str, id: &str) -> Option<String> {
    let sql = format!("SELECT CAST({col} AS CHAR) FROM {table} WHERE id = ?");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(pool).await.unwrap()
}

/// The audit rows about company `id`: `(action, remarks)`.
pub async fn remarks(pool: &MySqlPool, id: &str) -> Vec<(String, Option<String>)> {
    sqlx::query_as(
        "SELECT CAST(action_type AS CHAR), remarks FROM system_action_log WHERE entity_name = 'company'
            AND entity_id = ? ORDER BY created_at, action_type, id",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Asserts Django's `get_failure_response(status_code=code)`: HTTP 400 with
/// `statusCode` `code` and this general text.
#[track_caller]
pub fn coded(res: &Res, code: u16, text: &str) {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert_eq!(res.json["statusCode"], code, "{}", res.json);
    assert_eq!(res.json["hasError"], true, "{}", res.json);
    assert_eq!(res.general(), Some(text), "{}", res.json);
}

/// Asserts the refusal of a request without a token.
#[track_caller]
pub fn anonymous(res: &Res) {
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    assert_eq!(res.json["statusCode"], 1000, "{}", res.json);
}

/// Asserts a 400 whose message is DRF's field errors `errors` (an object).
#[track_caller]
pub fn fields(res: &Res, errors: Value) {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    let Value::Object(errors) = errors else { panic!("field errors are an object") };
    let mut want = json!({"general": []});
    for (k, v) in errors {
        want[k] = v;
    }
    assert_eq!(res.json["message"], want, "{}", res.json);
}

/// Asserts a success with this general text and `response: {}`.
#[track_caller]
pub fn done(res: &Res, text: &str) {
    assert_eq!(res.ok(), &json!({}), "{}", res.json);
    assert_eq!(res.general(), Some(text), "{}", res.json);
}

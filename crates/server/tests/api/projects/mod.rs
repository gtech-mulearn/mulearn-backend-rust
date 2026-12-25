//! Wave 4 projects and problem statements (`crates/projects`).
//!
//! Every test makes its own accounts ([`People`]) and rows, marked with a
//! fresh [`mark`], and removes them at the end: projects go with their
//! owner's account (the foreign keys cascade), statements, companies,
//! notifications and audit rows are deleted first.

mod members;
mod showcase;
mod social;
mod statement_learner;
mod statement_manage;
mod uploads;

use axum::body::Body;
use axum::http::{StatusCode, header};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{Fixture, Res, TestApp, drop_account, request, throwaway, token};

pub const P: &str = "dashboard/projects";
pub const PS: &str = "dashboard/problem-statements";

/// A fresh mark: `w4p<tag><8 hex>`.
pub fn mark(tag: &str) -> String {
    format!("w4p{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// Fresh accounts for one test, with their tokens.
pub struct People {
    pub users: Vec<Fixture>,
    pub tokens: Vec<String>,
}

impl People {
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

    /// Removes what the accounts made or received, then the accounts.
    pub async fn drop(self, pool: &MySqlPool) {
        for u in &self.users {
            for sql in [
                "DELETE FROM notification WHERE user_id = ? OR created_by = ? OR actor_id = ?",
                "DELETE FROM problem_statement_interaction WHERE user_id = ? OR user_id = ? OR user_id = ?",
            ] {
                sqlx::query(sql).bind(&u.id).bind(&u.id).bind(&u.id).execute(pool).await.unwrap();
            }
            let statements: Vec<String> = sqlx::query_scalar(
                "SELECT id FROM problem_statement WHERE created_by = ? OR updated_by = ? OR on_behalf_of = ?",
            )
            .bind(&u.id)
            .bind(&u.id)
            .bind(&u.id)
            .fetch_all(pool)
            .await
            .unwrap();
            drop_statements(pool, &statements).await;
            sqlx::query("DELETE FROM company WHERE company_user_id = ?").bind(&u.id).execute(pool).await.unwrap();
        }
        for u in &self.users {
            drop_account(pool, u).await;
        }
    }
}

/// Removes statements by id, with their interactions and audit rows.
pub async fn drop_statements(pool: &MySqlPool, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    for sql in [
        "DELETE FROM system_action_log WHERE entity_id IN ({ids})",
        "DELETE FROM problem_statement_interaction WHERE problem_statement_id IN ({ids})",
        "DELETE FROM problem_statement WHERE id IN ({ids})",
    ] {
        platform::sql::query_in(sql, &[], ids).execute(pool).await.unwrap();
    }
}

/// A project of `owner`'s with this status and title; its id.
pub async fn project(pool: &MySqlPool, owner: &Fixture, status: &str, title: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO projects (id, title, description, status, created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, 'About it', ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(title)
    .bind(status)
    .bind(&owner.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Links `user` to `project` as a member; the member row id.
pub async fn member(pool: &MySqlPool, project: &str, user: &Fixture) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO project_members (id, project_id, user_id, role, created_by, created_at)
         VALUES (?, ?, ?, 'dev', ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(project)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// One part of a multipart body: `(name, file name, bytes)`.
pub type Part<'a> = (&'a str, Option<&'a str>, &'a [u8]);

/// A multipart request with these parts.
pub async fn send_parts(t: &TestApp, method: &str, path: &str, tok: Option<&str>, parts: &[Part<'_>]) -> Res {
    let boundary = "w4p-boundary";
    let mut body = Vec::new();
    for (name, file, data) in parts {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"").bytes());
        if let Some(f) = file {
            body.extend(format!("; filename=\"{f}\"\r\nContent-Type: image/png").bytes());
        }
        body.extend(b"\r\n\r\n");
        body.extend(*data);
        body.extend(b"\r\n");
    }
    body.extend(format!("--{boundary}--\r\n").bytes());
    let req = request(method, path, tok)
        .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
        .body(Body::from(body))
        .unwrap();
    t.call(req).await
}

/// A PNG of at least 1 KB (the smallest image a project takes).
pub fn png() -> Vec<u8> {
    let mut bytes = crate::common::PNG.to_vec();
    bytes.resize(2048, 0);
    bytes
}

/// The audit rows about `id` of `entity`: `(action, actor, old, new)`.
pub async fn audits(pool: &MySqlPool, entity: &str, id: &str) -> Vec<(String, String, Value, Value)> {
    crate::orgs::audits(pool, entity, id).await.into_iter().map(|(a, by, _, old, new)| (a, by, old, new)).collect()
}

/// The notifications `user` received: `(title, description, created_by)`.
pub async fn notes(pool: &MySqlPool, user: &Fixture) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT title, description, created_by FROM notification WHERE user_id = ? ORDER BY created_at, title",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Asserts that each `(method, path)` answers 405 in the envelope.
pub async fn assert_405(t: &TestApp, tok: Option<&str>, combos: &[(&str, String)]) {
    for (method, path) in combos {
        let res = t.json(method, path, tok, &json!({})).await;
        assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}: {}", res.json);
        assert_eq!(res.general(), Some(format!("Method \"{method}\" not allowed.").as_str()), "{}", res.json);
    }
}

/// Asserts a 4xx with `statusCode` equal to the status and this general text.
#[track_caller]
pub fn assert_failure(res: &Res, status: StatusCode, text: &str) {
    assert_eq!(res.status, status, "{}", res.json);
    assert_eq!(res.json["statusCode"], status.as_u16(), "{}", res.json);
    assert_eq!(res.general(), Some(text), "{}", res.json);
}

/// A company of `owner`'s with this status; its id.
pub async fn company(pool: &MySqlPool, owner: &Fixture, status: &str, name: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO company (id, company_user_id, name, description, slug, status) VALUES (?, ?, ?, 'About', ?, ?)",
    )
    .bind(&id)
    .bind(&owner.id)
    .bind(name)
    .bind(name)
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A statement by `by` (of `company`, when given) with this status, source
/// and deadline (hours from now); its id.
pub async fn statement(
    pool: &MySqlPool,
    by: &Fixture,
    company: Option<&str>,
    status: &str,
    deadline_hours: Option<i64>,
    title: &str,
) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let source = if company.is_some() { "company" } else { "mulearn" };
    sqlx::query(
        "INSERT INTO problem_statement (id, company_id, title, description, category, skills, deadline, status, source,
                                        created_by, updated_by, published_at)
         VALUES (?, ?, ?, 'A description that is long enough.', 'IoT', '[\"Rust\", \"UX research\"]',
                 IF(? IS NULL, NULL, UTC_TIMESTAMP(6) + INTERVAL ? HOUR), ?, ?, ?, ?,
                 IF(? = 'Published', UTC_TIMESTAMP(6), NULL))",
    )
    .bind(&id)
    .bind(company)
    .bind(title)
    .bind(deadline_hours)
    .bind(deadline_hours)
    .bind(status)
    .bind(source)
    .bind(&by.id)
    .bind(&by.id)
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// An interaction of `user` with a statement, Submitted when `link` is given.
pub async fn interaction(pool: &MySqlPool, statement: &str, user: &Fixture, link: Option<&str>) {
    sqlx::query(
        "INSERT INTO problem_statement_interaction (id, problem_statement_id, user_id, status, submission_url, submitted_at)
         VALUES (UUID(), ?, ?, IF(? IS NULL, 'Trying', 'Submitted'), ?, IF(? IS NULL, NULL, UTC_TIMESTAMP(6)))",
    )
    .bind(statement)
    .bind(&user.id)
    .bind(link)
    .bind(link)
    .bind(link)
    .execute(pool)
    .await
    .unwrap();
}

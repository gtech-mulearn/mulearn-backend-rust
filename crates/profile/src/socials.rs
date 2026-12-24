//! `socials/` (own, login), `socials/{muid}/` (public) and `socials/edit/` (PUT, login).
//!
//! Adding a first link to an account awards 20 karma through the
//! `#social_<account>` task; clearing it takes the award back. Django did
//! the reads, the award and the wallet update without a transaction, so two
//! concurrent saves could both award the same link. Here the socials row is
//! locked for the whole change.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::form::{Body, CharSpec, Errors, char_field};
use platform::{ApiError, ApiResult, envelope};
use serde_json::{Map, Value};
use sqlx::{MySql, MySqlPool, Transaction};

use crate::ProfileState;
use crate::users;

/// Account columns, in Django's field order, with their length limit.
pub const ACCOUNTS: [(&str, usize); 9] = [
    ("github", 60),
    ("facebook", 60),
    ("instagram", 60),
    ("linkedin", 255),
    ("dribble", 60),
    ("behance", 60),
    ("stackoverflow", 60),
    ("medium", 60),
    ("hackerrank", 60),
];

const COLUMNS: &str = "github, facebook, instagram, linkedin, dribble, behance, stackoverflow, medium, hackerrank";

type Links = [Option<String>; 9];

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    github: Option<String>,
    facebook: Option<String>,
    instagram: Option<String>,
    linkedin: Option<String>,
    dribble: Option<String>,
    behance: Option<String>,
    stackoverflow: Option<String>,
    medium: Option<String>,
    hackerrank: Option<String>,
}

impl Row {
    fn links(self) -> (String, Links) {
        let links = [
            self.github,
            self.facebook,
            self.instagram,
            self.linkedin,
            self.dribble,
            self.behance,
            self.stackoverflow,
            self.medium,
            self.hackerrank,
        ];
        (self.id, links)
    }
}

fn render(links: Option<&Links>) -> Response {
    let mut out = Map::new();
    for (i, (name, _)) in ACCOUNTS.iter().enumerate() {
        // Without a row DRF shows each field's initial value, "".
        let v = match links {
            None => Value::String(String::new()),
            Some(l) => l[i].clone().map_or(Value::Null, Value::String),
        };
        out.insert((*name).to_owned(), v);
    }
    envelope::ok(&Value::Object(out))
}

async fn links_of(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Option<Links>> {
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, {COLUMNS} FROM socials WHERE user_id = ? ORDER BY id LIMIT 1"
    )))
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| r.links().1))
}

/// `GET socials/`: the caller's links.
pub async fn own(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    Ok(render(links_of(&st.core.pool, user.id()).await?.as_ref()))
}

/// `GET socials/{muid}/`: a public profile's links.
pub async fn public(State(st): State<ProfileState>, Path(muid): Path<String>) -> ApiResult<Response> {
    let id = users::public_user_id(&st.core.pool, &muid).await?;
    Ok(render(links_of(&st.core.pool, &id).await?.as_ref()))
}

/// Validated changes: `(index into ACCOUNTS, new value)`.
fn validate(body: &Body) -> Result<Vec<(usize, Option<String>)>, Errors> {
    let mut errors = Errors::default();
    let mut changes = Vec::new();
    for (i, (name, max)) in ACCOUNTS.iter().enumerate() {
        let Some(v) = body.get(name) else { continue };
        match char_field(v, &CharSpec::optional(*max)) {
            Ok(value) => changes.push((i, value)),
            Err(msg) => errors.add(name, msg),
        }
    }
    if errors.is_empty() { Ok(changes) } else { Err(errors) }
}

fn blank(v: Option<&str>) -> bool {
    v.is_none_or(str::is_empty)
}

/// Awards (+20) or takes back (-20) the karma of one account link; returns
/// the new log id when one was written.
async fn award(
    tx: &mut Transaction<'_, MySql>,
    user_id: &str,
    account: &str,
    delta: i64,
) -> sqlx::Result<Option<String>> {
    let task: Option<(String,)> = sqlx::query_as("SELECT id FROM task_list WHERE hashtag = ? ORDER BY id LIMIT 1")
        .bind(format!("#social_{account}"))
        .fetch_optional(&mut **tx)
        .await?;
    let Some((task_id,)) = task else { return Ok(None) };
    let mut new_log = None;
    if delta > 0 {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO karma_activity_log (id, task_id, karma, user_id, updated_by, created_by, peer_approved,
                 peer_approved_by, appraiser_approved_by, appraiser_approved, mentor_review_status, updated_at, created_at)
             VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?, 1, 'PENDING', UTC_TIMESTAMP(), UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(&task_id)
        .bind(delta)
        .bind(user_id)
        .bind(user_id)
        .bind(user_id)
        .bind(user_id)
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
        new_log = Some(id);
    } else {
        let log: Option<(String,)> =
            sqlx::query_as("SELECT id FROM karma_activity_log WHERE task_id = ? AND user_id = ? ORDER BY id LIMIT 1")
                .bind(&task_id)
                .bind(user_id)
                .fetch_optional(&mut **tx)
                .await?;
        let Some((log_id,)) = log else { return Ok(None) };
        sqlx::query("DELETE FROM karma_activity_log WHERE id = ?").bind(log_id).execute(&mut **tx).await?;
    }
    sqlx::query("UPDATE wallet SET karma = karma + ?, updated_by = ? WHERE user_id = ?")
        .bind(delta)
        .bind(user_id)
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    Ok(new_log)
}

/// `PUT socials/edit/`: saves the given links and adjusts karma.
pub async fn edit(
    State(st): State<ProfileState>,
    user: AuthUser,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &body)?;
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let changes = validate(&body).map_err(Errors::into_response_error)?;
    let uid = user.id();
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, uid).await?.is_active() {
        return Err(ApiError::bad(crate::users::NO_USER));
    }
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, {COLUMNS} FROM socials WHERE user_id = ? ORDER BY id LIMIT 1 FOR UPDATE"
    )))
    .bind(uid)
    .fetch_optional(&mut *tx)
    .await?;
    let (row_id, old) = if let Some(r) = row {
        r.links()
    } else {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO socials (id, user_id, created_by, updated_by, created_at, updated_at)
             VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(uid)
        .bind(uid)
        .bind(uid)
        .execute(&mut *tx)
        .await?;
        (id, Links::default())
    };
    let mut new_logs = Vec::new();
    for (i, new) in &changes {
        let (account, _) = ACCOUNTS[*i];
        let before = old[*i].as_deref();
        let after = new.as_deref();
        if before == after || (blank(before) && blank(after)) {
            continue;
        }
        let delta = if blank(before) {
            20
        } else if blank(after) {
            -20
        } else {
            continue;
        };
        if let Some(log) = award(&mut tx, uid, account, delta).await? {
            new_logs.push(log);
        }
    }
    if !changes.is_empty() {
        let sets: Vec<String> = changes.iter().map(|(i, _)| format!("{} = ?", ACCOUNTS[*i].0)).collect();
        let sql = format!("UPDATE socials SET {}, updated_at = UTC_TIMESTAMP() WHERE id = ?", sets.join(", "));
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
        for (_, v) in &changes {
            q = q.bind(v.clone());
        }
        q.bind(&row_id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    for log in &new_logs {
        st.core.webhooks.general_update("karma-info", "update", &[log]);
    }
    Ok(envelope::ok_message("Socials Updated"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_only_given_fields() {
        let body =
            Body::from_json(json!({"github": " me ", "linkedin": null, "other": 1}).as_object().unwrap().clone());
        let changes = validate(&body).unwrap();
        assert_eq!(changes, vec![(0, Some("me".into())), (3, None)]);
        let long = Body::from_json(json!({"github": "x".repeat(61), "medium": true}).as_object().unwrap().clone());
        let errors = validate(&long).unwrap_err();
        assert_eq!(errors.0.len(), 2);
    }

    #[test]
    fn blank_means_none_or_empty() {
        assert!(blank(None) && blank(Some("")) && !blank(Some("x")));
    }
}

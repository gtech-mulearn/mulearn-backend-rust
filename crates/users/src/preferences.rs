//! `preferences/`: the caller's two work flags (`interested_in_work`,
//! `interested_in_gig_work`), read with GET and set with PATCH.
//!
//! PATCH takes only JSON booleans and ignores anything else, as Django.
//! It writes the changed columns of a locked row (W2-USR-12): Django saved
//! the whole row it had read, so a profile edit made meanwhile was undone.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::form::Body;
use platform::{ApiError, ApiResult, envelope};
use serde_json::{Value, json};

use crate::UsersState;
use crate::info::NO_USER;

/// The two flags, in Django's key order.
pub const FLAGS: [&str; 2] = ["interested_in_work", "interested_in_gig_work"];

/// Success message of PATCH.
pub const UPDATED: &str = "Preferences updated successfully";

/// `GET preferences/`.
pub async fn read(State(st): State<UsersState>, user: AuthUser) -> ApiResult<Response> {
    let row: Option<(Option<bool>, Option<bool>)> = sqlx::query_as(
        "SELECT interested_in_work, interested_in_gig_work FROM `user`
          WHERE id = ? AND suspended_at IS NULL AND suspended_by IS NULL",
    )
    .bind(user.id())
    .fetch_optional(&st.core.pool)
    .await?;
    let (work, gig) = row.ok_or_else(|| ApiError::bad(NO_USER))?;
    Ok(envelope::ok(&json!({FLAGS[0]: work, FLAGS[1]: gig})))
}

/// The flags of `body` sent as JSON booleans, by column.
///
/// ```
/// use platform::form::Body;
/// use serde_json::json;
/// use users::preferences::changes;
/// let body = Body::from_json(json!({"interested_in_work": true, "interested_in_gig_work": "yes"}).as_object().unwrap().clone());
/// assert_eq!(changes(&body), vec![("interested_in_work", true)]);
/// ```
pub fn changes(body: &Body) -> Vec<(&'static str, bool)> {
    FLAGS
        .iter()
        .filter_map(|&flag| match body.get(flag) {
            Some(Value::Bool(on)) => Some((flag, *on)),
            _ => None,
        })
        .collect()
}

/// `PATCH preferences/`.
pub async fn update(
    State(st): State<UsersState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let set = changes(&body);
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, user.id()).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    if !set.is_empty() {
        let columns: Vec<String> = set.iter().map(|(flag, _)| format!("{flag} = ?")).collect();
        let sql = format!("UPDATE `user` SET {} WHERE id = ?", columns.join(", "));
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
        for (_, on) in &set {
            q = q.bind(*on);
        }
        q.bind(user.id()).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(envelope::ok_message(UPDATED))
}

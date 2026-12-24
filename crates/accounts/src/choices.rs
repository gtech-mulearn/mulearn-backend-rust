//! `POST select-domains/` and `POST select-endgoals/`: the caller's chosen
//! domains and end goals, each list replaced as a whole.
//!
//! The body's list (`domains` / `endgoals`) must be a non-empty JSON array,
//! as in Django. W2-REG-10: each item is read as DRF reads a `CharField`
//! (text or a number, trimmed), blank items and repeats (case and accents
//! folded) are dropped, an item may have 100 characters (the column's size)
//! and a list ten items; the old rows go and the new ones come in one
//! transaction, with time-ordered ids so a list by id keeps the order
//! chosen. Django checked no item, so an item over 100 characters
//! failed after its delete had committed and left the user with none.
//! The user's row is locked first (ADR 0017): two saves at once replace
//! the list one after the other instead of both adding to it (W2-REG-44).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, CharSpec, char_field};
use platform::search::fold;
use serde_json::Value;

use crate::AccountsState;

/// Items kept per list.
pub const MAX_ITEMS: usize = 10;

/// Characters per item (`VARCHAR(100)`).
pub const MAX_LENGTH: usize = 100;

/// The caller's account is suspended or gone.
pub const NO_USER: &str = "User not found";

/// One list a user picks: its body key, table, column and messages.
#[derive(Debug, Clone, Copy)]
pub struct Choice {
    /// The body key.
    pub key: &'static str,
    table: &'static str,
    column: &'static str,
    /// The answer to a missing or empty list (Django's).
    pub required: &'static str,
    /// The answer to an item that is not text of [`MAX_LENGTH`] characters.
    pub bad_item: &'static str,
    /// The answer to more than [`MAX_ITEMS`] items.
    pub too_many: &'static str,
    /// The success message (Django's).
    pub done: &'static str,
}

/// `select-domains/`.
pub const DOMAINS: Choice = Choice {
    key: "domains",
    table: "user_domains",
    column: "domain_name",
    required: "Domains is required.",
    bad_item: "Each domain must be text of at most 100 characters.",
    too_many: "Choose at most 10 domains.",
    done: "Domains selected",
};

/// `select-endgoals/`.
pub const ENDGOALS: Choice = Choice {
    key: "endgoals",
    table: "user_endgoals",
    column: "endgoal_name",
    required: "Endgoals is required.",
    bad_item: "Each end goal must be text of at most 100 characters.",
    too_many: "Choose at most 10 end goals.",
    done: "Endgoals selected",
};

impl Choice {
    /// The clean items of `value`, in their order, or the general message
    /// that refuses them.
    ///
    /// ```
    /// use accounts::choices::DOMAINS;
    /// use serde_json::json;
    /// let clean = DOMAINS.items(Some(&json!([" AI ", 5, "", "ai", "Ài", "web"])));
    /// assert_eq!(clean, Ok(vec!["AI".to_owned(), "5".to_owned(), "web".to_owned()]));
    /// assert_eq!(DOMAINS.items(Some(&json!(["x".repeat(100)]))).unwrap().len(), 1);
    /// for refused in [json!(["x".repeat(101)]), json!([true]), json!([null]), json!([["x"]]), json!([{"a": 1}])] {
    ///     assert_eq!(DOMAINS.items(Some(&refused)), Err(DOMAINS.bad_item), "{refused}");
    /// }
    /// for missing in [None, Some(json!(null)), Some(json!([])), Some(json!("ai")), Some(json!([" ", ""]))] {
    ///     assert_eq!(DOMAINS.items(missing.as_ref()), Err(DOMAINS.required), "{missing:?}");
    /// }
    /// let ten: Vec<String> = (0..10).map(|i| format!("d{i}")).collect();
    /// assert_eq!(DOMAINS.items(Some(&json!(ten))).unwrap().len(), 10);
    /// let mut eleven = ten.clone();
    /// eleven.push("d0".into());
    /// assert_eq!(DOMAINS.items(Some(&json!(eleven))).unwrap().len(), 10, "a repeat is not counted");
    /// eleven.push("d10".into());
    /// assert_eq!(DOMAINS.items(Some(&json!(eleven))), Err(DOMAINS.too_many));
    /// ```
    pub fn items(&self, value: Option<&Value>) -> Result<Vec<String>, &'static str> {
        let Some(Value::Array(raw)) = value else { return Err(self.required) };
        let spec = CharSpec { max_length: Some(MAX_LENGTH), allow_null: false, allow_blank: true, trim: true };
        let (mut clean, mut seen) = (Vec::new(), Vec::new());
        for item in raw {
            let text = char_field(item, &spec).map_err(|_| self.bad_item)?.unwrap_or_default();
            let key = fold(&text);
            if text.is_empty() || seen.contains(&key) {
                continue;
            }
            seen.push(key);
            clean.push(text);
        }
        match clean.len() {
            0 => Err(self.required),
            n if n > MAX_ITEMS => Err(self.too_many),
            _ => Ok(clean),
        }
    }
}

/// The handler of `choice`'s route.
pub async fn select(
    choice: Choice,
    st: AccountsState,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let items = choice.items(body.get(choice.key)).map_err(ApiError::bad)?;
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, user.id()).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {} WHERE user_id = ?", choice.table)))
        .bind(user.id())
        .execute(&mut *tx)
        .await?;
    let sql = format!(
        "INSERT INTO {} (id, user_id, {}, created_at, updated_at) VALUES {}",
        choice.table,
        choice.column,
        vec!["(?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())"; items.len()].join(", ")
    );
    let mut insert = sqlx::query(sqlx::AssertSqlSafe(sql));
    for item in &items {
        // Time-ordered ids: lists by id (`users::info`) keep the chosen order.
        insert = insert.bind(uuid::Uuid::now_v7().to_string()).bind(user.id()).bind(item);
    }
    insert.execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(choice.done))
}

/// `POST select-domains/`.
pub async fn domains(
    State(st): State<AccountsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    select(DOMAINS, st, user, headers, bytes).await
}

/// `POST select-endgoals/`.
pub async fn endgoals(
    State(st): State<AccountsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    select(ENDGOALS, st, user, headers, bytes).await
}

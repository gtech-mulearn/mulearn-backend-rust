//! QSeverse's reads:
//!
//! - `connected-users/search` (`GetConnectedUserView`, no trailing slash,
//!   as on Django): login, and only `key=muid` with the caller's own μID;
//!   anything else is 403 [`NOT_YOURS`] (W5-QSV-3).
//! - `connected-users/` (`GetAllConnectedUsersView`) and `qs-credentials/`
//!   (`GetQSCredentialsView`): `achievement.manage` (W5-QSV-2, -4); the
//!   templates are kept [`crate::CREDENTIALS_TTL`].

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::db::{ACTIVE, NO_USER};
use platform::pagination::query_last;
use platform::permission::Permission;
use platform::{ApiError, ApiResult, envelope};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{Failed, Qseverse, as_response};
use crate::IntegrationsState;

/// 403 for a search other than the caller's own μID.
pub const NOT_YOURS: &str = "You can only look up your own connections.";
/// 400 `response.error` for a search without `key` or `value`.
pub const MISSING: &str = "Missing 'key' or 'value'";

/// The caller's account as a credential names it.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Holder {
    /// μID.
    pub muid: String,
    /// Full name.
    pub full_name: String,
    /// Email.
    pub email: String,
}

/// The active account `user_id`.
///
/// # Errors
/// 400 [`NO_USER`] when it is suspended or gone.
pub async fn holder(pool: &MySqlPool, user_id: &str) -> Result<Holder, ApiError> {
    let sql = format!("SELECT u.muid, u.full_name, u.email FROM `user` u WHERE u.id = ? AND {ACTIVE}");
    let found: Option<Holder> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_optional(pool).await?;
    found.ok_or_else(|| ApiError::bad(NO_USER))
}

/// The truthy `did`s of a search answer's `matching_users`.
///
/// ```
/// use integrations::qseverse::reads::dids;
/// use serde_json::json;
/// let answer = json!({"matching_users": [{"did": "did:a"}, {"did": ""}, {"name": "x"}, {"did": "did:b"}]});
/// assert_eq!(dids(&answer), Ok(vec![json!("did:a"), json!("did:b")]));
/// assert_eq!(dids(&json!({})), Ok(vec![]));
/// assert!(dids(&json!([])).is_err() && dids(&json!({"matching_users": [1]})).is_err());
/// ```
///
/// # Errors
/// [`Failed`] (logged) for an answer of another shape.
pub fn dids(answer: &Value) -> Result<Vec<Value>, Failed> {
    let shape = || {
        tracing::error!("qseverse: the search answer has an unexpected shape");
        Failed
    };
    let users = match answer.as_object().ok_or_else(shape)?.get("matching_users") {
        None => return Ok(Vec::new()),
        Some(Value::Array(users)) => users,
        Some(_) => return Err(shape()),
    };
    let mut out = Vec::new();
    for user in users {
        let did = user.as_object().ok_or_else(shape)?.get("did");
        if let Some(did) = did.filter(|d| platform::py::truthy(d)) {
            out.push(did.clone());
        }
    }
    Ok(out)
}

/// The DIDs QSeverse connects to the μID `muid`.
///
/// # Errors
/// [`Failed`].
pub async fn own_dids(qs: &Qseverse<'_>, muid: &str) -> Result<Vec<Value>, Failed> {
    let answer = qs.get("api/app/connected-users/search", &[("key", "muid"), ("value", muid)]).await?;
    dids(&answer)
}

/// `GET connected-users/search?key=muid&value=<own μID>`: `{dids: [...]}`.
pub async fn search(
    State(st): State<IntegrationsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let given = |k| query_last(raw.as_deref(), k).filter(|v| !v.is_empty());
    let (Some(key), Some(value)) = (given("key"), given("value")) else {
        return Err(ApiError::bad_response(json!({"error": MISSING})));
    };
    let me = holder(&st.core.pool, user.id()).await?;
    if key != "muid" || value != me.muid {
        return Err(ApiError::Forbidden(NOT_YOURS.into()));
    }
    let dids = own_dids(&Qseverse::of(&st.core)?, &me.muid).await?;
    Ok(envelope::ok(&json!({"dids": dids})))
}

/// `GET connected-users/`: QSeverse's list as it is.
pub async fn connected(State(st): State<IntegrationsState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let answer = Qseverse::of(&st.core)?.get("api/app/connected-users", &[]).await?;
    Ok(envelope::ok(&as_response(answer)))
}

/// `GET qs-credentials/`: QSeverse's templates as they are, kept
/// [`crate::CREDENTIALS_TTL`]; a failure is not kept.
pub async fn credentials(State(st): State<IntegrationsState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let core = &st.core;
    let answer = st
        .credentials
        .try_get_with((), async { Qseverse::of(core)?.get("api/user/credentials", &[]).await })
        .await
        .map_err(|e: std::sync::Arc<Failed>| *e)?;
    Ok(envelope::ok(&as_response(answer)))
}

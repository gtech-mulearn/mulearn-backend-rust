//! `GET info/`: the caller's account as the dashboard and the app read it
//! at start-up (Django's `UserInfoAPI` and `UserSerializer`).
//!
//! `roles` lists every role link, pending ones too: the clients show a
//! pending request from it. `dynamic_type` and `company` come from verified
//! links only (W2-USR-16): Django derived them from every link, so a pending
//! Company request showed a company and capabilities the server refused.

use axum::extract::State;
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime};
use platform::auth::AuthUser;
use platform::media::Picture;
use platform::time::py_str_datetime;
use platform::{ApiError, ApiResult, envelope};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::UsersState;

/// Refusal when the caller's row is gone.
pub const NO_USER: &str = "No user data available";

/// The account columns `info/` shows, with the verified company and the
/// mentor tier picked at signup.
#[derive(Debug, sqlx::FromRow)]
pub struct Account {
    /// μID.
    pub muid: String,
    /// Full name.
    pub full_name: String,
    /// Email.
    pub email: String,
    /// Mobile number.
    pub mobile: Option<String>,
    /// Gender.
    pub gender: Option<String>,
    /// Date of birth.
    pub dob: Option<NaiveDate>,
    /// Whether the bot saw the user join the Discord guild.
    pub exist_in_guild: bool,
    /// Sign-up time.
    pub created_at: NaiveDateTime,
    /// Open to work.
    pub interested_in_work: Option<bool>,
    /// Open to gig work.
    pub interested_in_gig_work: Option<bool>,
    /// Title of the first verified Company membership.
    pub company: Option<String>,
    /// `user_settings.preferred_mentor_tier`.
    pub preferred_mentor_tier: Option<String>,
}

const ACCOUNT: &str = "SELECT u.muid, u.full_name, u.email, u.mobile, u.gender, u.dob, u.exist_in_guild, u.created_at,
        u.interested_in_work, u.interested_in_gig_work,
        (SELECT o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
          WHERE l.user_id = u.id AND l.verified = 1 AND o.org_type = 'Company'
          ORDER BY l.created_at, l.id LIMIT 1) AS company,
        (SELECT s.preferred_mentor_tier FROM user_settings s WHERE s.user_id = u.id ORDER BY s.id LIMIT 1)
          AS preferred_mentor_tier
   FROM `user` u WHERE u.id = ? AND u.suspended_at IS NULL AND u.suspended_by IS NULL";

/// The caller's account row, `None` when gone or suspended.
///
/// # Errors
/// A failed query.
pub async fn account(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Option<Account>> {
    sqlx::query_as(ACCOUNT).bind(user_id).fetch_optional(pool).await
}

/// The titles of every role link of the user, in link order.
///
/// # Errors
/// A failed query.
pub async fn role_titles(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT r.title FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? ORDER BY l.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// The user's domains and end goals, in that order, from one query.
///
/// # Errors
/// A failed query.
pub async fn domains_and_goals(pool: &MySqlPool, user_id: &str) -> sqlx::Result<(Vec<String>, Vec<String>)> {
    let rows: Vec<(i8, String, String)> = sqlx::query_as(
        "(SELECT 0, domain_name, id FROM user_domains WHERE user_id = ?)
         UNION ALL (SELECT 1, endgoal_name, id FROM user_endgoals WHERE user_id = ?) ORDER BY 1, 3",
    )
    .bind(user_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(split_kinds(rows.into_iter().map(|(kind, name, _)| (kind, name)).collect()))
}

/// Splits `(kind, name)` rows into kind 0 and the rest, keeping order.
///
/// ```
/// use users::info::split_kinds;
/// let (a, b) = split_kinds(vec![(0, "x".into()), (1, "y".into()), (0, "z".into())]);
/// assert_eq!((a, b), (vec!["x".to_owned(), "z".to_owned()], vec!["y".to_owned()]));
/// ```
pub fn split_kinds(rows: Vec<(i8, String)>) -> (Vec<String>, Vec<String>) {
    let (first, rest): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(k, _)| *k == 0);
    (first.into_iter().map(|(_, n)| n).collect(), rest.into_iter().map(|(_, n)| n).collect())
}

/// The `info/` object, in Django's key order.
pub fn body(
    a: &Account,
    roles: &[String],
    profile_pic: Option<&str>,
    dynamic_type: &[String],
    (domains, goals): (&[String], &[String]),
) -> Value {
    json!({
        "muid": a.muid,
        "full_name": a.full_name,
        "email": a.email,
        "mobile": a.mobile,
        "gender": a.gender,
        "dob": a.dob.map(|d| d.to_string()),
        "exist_in_guild": a.exist_in_guild,
        "joined": py_str_datetime(a.created_at),
        "roles": roles,
        "profile_pic": profile_pic,
        "dynamic_type": dynamic_type,
        "user_domains": domains,
        "user_endgoals": goals,
        "interested_in_work": a.interested_in_work,
        "interested_in_gig_work": a.interested_in_gig_work,
        "company": a.company,
        "preferred_mentor_tier": a.preferred_mentor_tier,
    })
}

/// `GET info/`.
pub async fn info(State(st): State<UsersState>, user: AuthUser) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let uid = user.id();
    let Some(mut a) = account(pool, uid).await? else { return Err(ApiError::bad(NO_USER)) };
    let verified = st.core.permissions.roles(uid).await?;
    if !verified.contains(platform::permission::role::COMPANY) {
        a.company = None;
    }
    let (roles, lists, dynamic, picture) = tokio::join!(
        role_titles(pool, uid),
        domains_and_goals(pool, uid),
        st.core.permissions.capabilities().held(uid, &verified),
        st.core.media.url_if_exists(Picture::Profile, uid),
    );
    let (domains, goals) = lists?;
    Ok(envelope::ok(&body(&a, &roles?, picture.as_deref(), &dynamic?, (&domains, &goals))))
}

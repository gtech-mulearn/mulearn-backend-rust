//! Referrals (`api/dashboard/referral/referral_view.py`): the accounts a
//! learner brought in (`ReferralListAPI`) and the invite mail
//! (`Referral.post`). Both need a login.
//!
//! The list reads the `user_referral_link` rows signup writes
//! ([`crate::register::form::Referral`]); the μCoin invite's code is the one
//! signup's `invite_code` looks up in `mucoin_invite_log`.
//!
//! The send is ported with fixes (W4-CAT-7, W4-CAT-10, W4-CAT-11):
//! - each user may send [`RATE`];
//! - the answer is the same whether or not an account has the address, and
//!   a registered address gets no mail;
//! - the mail goes through the Celery queue after the commit;
//! - `invite_type` must be `Karma` or `Mucoin` (W4-CAT-7: anything else
//!   answered "Invited successfully" and sent nothing);
//! - the μCoin invite takes one coin in one transaction with its logs, by
//!   a guarded column update, before the mail is queued.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use email_verification::address::{is_valid, normalize_value};
use platform::auth::AuthUser;
use platform::celery::Task;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::throttle::{Limiter, Rate};
use platform::time::now_micros;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AccountsState;

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/dashboard/referral";

/// Invites per user.
pub const RATE: Rate = Rate::per_hour(5);

/// Django's refusal of a missing or unusable address.
pub const BAD_EMAIL: &str =
    "Sorry, but it seems like this email is either invalid or already associated with an existing user.";

/// The answer to an `invite_type` that is neither kind (W4-CAT-7).
pub const BAD_TYPE: &str = "invite_type must be Karma or Mucoin.";

/// Django's refusal of a μCoin invite without a coin.
pub const NO_COINS: &str = "You Don't have enough mucoins";

/// The answer when the `mucoin` task the debit is logged against is missing
/// (Django wrote the invite and sent the mail, then failed with a 500).
pub const NO_MUCOIN_TASK: &str = "Mucoin invites are not available.";

/// Django's success message.
pub const SENT: &str = "Invited successfully";

/// The per-user limit, `factor` times [`RATE`].
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("referral_send", RATE.times(factor))
}

/// A referred account (`ReferralListSerializer`).
#[derive(Debug, sqlx::FromRow)]
struct Referred {
    id: String,
    full_name: String,
    muid: String,
    karma: i64,
    level: Option<String>,
}

impl Referred {
    /// `{id, full_name, muid, karma, level}`.
    fn to_json(&self) -> Value {
        json!({"id": self.id, "full_name": self.full_name, "muid": self.muid, "karma": self.karma, "level": self.level})
    }
}

/// `GET dashboard/referral/`: `[{id, full_name, muid, karma, level}]` of the
/// accounts the caller referred, karma 0 without a wallet, oldest referral
/// first (Django left them unordered). Suspended and deleted accounts are
/// listed too, as Django's prefetch listed them.
pub async fn list(State(st): State<AccountsState>, user: AuthUser) -> ApiResult<Response> {
    let rows: Vec<Referred> = sqlx::query_as(
        "SELECT u.id, u.full_name, u.muid, COALESCE(w.karma, 0) AS karma, lv.name AS level
           FROM user_referral_link r
           JOIN `user` u ON u.id = r.user_id
           LEFT JOIN wallet w ON w.user_id = u.id
           LEFT JOIN user_lvl_link ul ON ul.user_id = u.id
           LEFT JOIN `level` lv ON lv.id = ul.level_id
          WHERE r.referral_id = ?
          ORDER BY r.created_at, r.id",
    )
    .bind(user.id())
    .fetch_all(&st.core.pool)
    .await?;
    Ok(envelope::ok(&rows.iter().map(Referred::to_json).collect::<Vec<_>>()))
}

/// The two kinds of invite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `Karma`: an invite to sign up.
    Karma,
    /// `Mucoin`: an invite that spends a coin and carries a code.
    Mucoin,
}

/// `invite_type`, matched exactly as Django's enum values.
///
/// ```
/// use accounts::referral::{kind, Kind};
/// use serde_json::json;
/// assert_eq!(kind(Some(&json!("Karma"))), Some(Kind::Karma));
/// assert_eq!(kind(Some(&json!("Mucoin"))), Some(Kind::Mucoin));
/// assert_eq!(kind(Some(&json!("karma"))), None);
/// assert_eq!(kind(None), None);
/// ```
pub fn kind(v: Option<&Value>) -> Option<Kind> {
    match v.and_then(Value::as_str) {
        Some("Karma") => Some(Kind::Karma),
        Some("Mucoin") => Some(Kind::Mucoin),
        _ => None,
    }
}

/// The invite mail (`send_email(context, subject, templates)`): Django's
/// context and template for each kind.
///
/// ```
/// use accounts::referral::{invite_mail, Kind};
/// use serde_json::json;
/// let t = invite_mail(Kind::Mucoin, json!({"email": "a@b.org"}));
/// assert_eq!((t.name, t.args[1].clone(), t.args[2].clone()), ("mu_celery.task.send_email", json!("AN INVITE TO Mucoin✨"), json!(["mucoin.html"])));
/// assert_eq!(invite_mail(Kind::Karma, json!({})).args[2], json!(["user_referral.html"]));
/// ```
pub fn invite_mail(kind: Kind, context: Value) -> Task {
    let (subject, template) = match kind {
        Kind::Karma => ("AN INVITE TO INSPIRE✨", "user_referral.html"),
        Kind::Mucoin => ("AN INVITE TO Mucoin✨", "mucoin.html"),
    };
    Task::new("mu_celery.task.send_email", vec![context, json!(subject), json!([template])]).hidden()
}

/// `POST dashboard/referral/send-referral/`: `{email, invite_type}`.
pub async fn send(
    State(st): State<AccountsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.referrals.check(user.id())?;
    let body = Body::parse(&headers, &bytes)?;
    let email = normalize_value(body.get("email"));
    if !is_valid(&email) {
        return Err(ApiError::bad(BAD_EMAIL));
    }
    let kind = kind(body.get("invite_type")).ok_or_else(|| ApiError::bad(BAD_TYPE))?;
    let pool = &st.core.pool;
    // Any account with the address, active or not: none of them is mailed.
    let registered: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM `user` WHERE email = ?)").bind(&email).fetch_one(pool).await?;
    let (full_name, muid): (String, String) =
        sqlx::query_as("SELECT full_name, muid FROM `user` WHERE id = ?").bind(user.id()).fetch_one(pool).await?;
    let mut context = json!({"full_name": full_name, "email": email, "muid": muid});
    if kind == Kind::Mucoin {
        context["invite_code"] = json!(spend_coin(&st, user.id(), &email).await?);
    }
    if !registered {
        st.core.celery.hand_off(invite_mail(kind, context), "referral_mail");
    }
    Ok(envelope::ok_message(SENT))
}

/// Spends one of the caller's coins on an invite to `email`, in one
/// transaction: the wallet's `coin` only, by a conditional `UPDATE`, so two
/// sends cannot both spend the last coin and nothing else in the row is
/// rewritten; then the invite and the debit logs. Returns the invite code.
async fn spend_coin(st: &AccountsState, user_id: &str, email: &str) -> ApiResult<String> {
    let task: Option<String> =
        sqlx::query_scalar("SELECT id FROM task_list WHERE title = 'mucoin' ORDER BY id LIMIT 1")
            .fetch_optional(&st.core.pool)
            .await?;
    let task = task.ok_or_else(|| ApiError::bad(NO_MUCOIN_TASK))?;
    let mut tx = st.core.pool.begin().await?;
    let spent = sqlx::query("UPDATE wallet SET coin = coin - 1 WHERE user_id = ? AND coin >= 1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if spent == 0 {
        return Err(ApiError::bad(NO_COINS));
    }
    let now = now_micros();
    let code = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO mucoin_invite_log (id, user_id, email, invite_code, created_by, created_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(user_id)
    .bind(email)
    .bind(&code)
    .bind(user_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO mucoin_activity_log (id, user_id, coin, status, task_id, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, 1, 'Debit', ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(user_id)
    .bind(&task)
    .bind(user_id)
    .bind(now)
    .bind(user_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(code)
}

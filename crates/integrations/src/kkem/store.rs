//! The link transaction (`KKEMAuthorization.create`), shared by the login
//! link and the link request. One transaction holds the user's row, the
//! jsid's holder and the user's own link; a verified link tells KKEM before
//! the commit and rolls back when KKEM refuses (W5-KKM-11).
//!
//! The rules are Django's, with these fixes: the jsid's holder is checked
//! first, so a jsid another account holds is a 400, never a 500
//! (W5-KKM-13); a re-link writes `additional_field` (W5-KKM-12).

use chrono::NaiveDateTime;
use platform::db::{ACTIVE, Locked, lock_user};
use platform::time::{now_micros, whole_second};
use platform::{ApiError, Core};
use sqlx::{MySql, MySqlPool, Transaction};

use super::Dwms;
use super::client::Kkem;
use super::link::{INVALID, LinkData};
use super::mail::Recipient;

/// The jsid is linked to another account.
pub const TAKEN: &str = "This KKEM account is already connected to another user";
/// The account already has a verified link.
pub const ALREADY: &str = "Your μLearn account is already connected to a KKEM account";
/// No active account has that email or μID.
pub const NO_ACCOUNT: &str = "Oops! We couldn't find that account. Please double-check your details and try again.";
/// The longest `dwms_id` stored (`additional_field` is `varchar(255)`).
pub const DWMS_ID_CHARS: usize = 255;

/// Which route links.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `login/` with `param`: the password was proved; the link is
    /// verified and KKEM is told.
    Login,
    /// `authorization/`: an unverified link, confirmed later by mail.
    Request,
}

/// The link after the transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linked {
    /// `integration_authorization.id`.
    pub link_id: String,
    /// Whether the link is verified.
    pub verified: bool,
    /// The account's mail details.
    pub to: Recipient,
    /// Whether KKEM was told in this request (so the success mail is due).
    pub told_kkem: bool,
}

/// The first active account whose μID or email is `email_or_muid`, by id
/// (Django's `verify_user` on `User.objects`).
///
/// # Errors
/// The query fails.
pub async fn account(pool: &MySqlPool, email_or_muid: &str) -> sqlx::Result<Option<String>> {
    let sql = format!("SELECT u.id FROM `user` u WHERE (u.muid = ? OR u.email = ?) AND {ACTIVE} ORDER BY u.id LIMIT 1");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(email_or_muid).bind(email_or_muid).fetch_optional(pool).await
}

/// The user's own link (`.first()`, by id).
struct Own {
    id: String,
    value: String,
    verified: bool,
}

/// Links `user_id` to the link data's jsid in one transaction.
///
/// # Errors
/// 400 [`INVALID`] (no `dwms_id`), [`NO_ACCOUNT`], [`TAKEN`], [`ALREADY`],
/// or KKEM's refusal; a 500 when the DWMS row lacks its `base_url`.
pub async fn link(core: &Core, dwms: &Dwms, user_id: &str, data: &LinkData, mode: Mode) -> Result<Linked, ApiError> {
    let dwms_id = data.dwms_id.as_deref().filter(|d| d.chars().count() <= DWMS_ID_CHARS);
    let dwms_id = dwms_id.ok_or_else(|| ApiError::bad(INVALID))?;
    let verified = mode == Mode::Login;
    let kkem = if verified { Some(Kkem::new(&core.http, dwms)?) } else { None };
    let mut tx = core.pool.begin().await?;
    if lock_user(&mut tx, user_id).await? == Locked::Gone {
        return Err(ApiError::bad(NO_ACCOUNT));
    }
    let (muid, email, full_name): (String, String, String) =
        sqlx::query_as("SELECT muid, email, full_name FROM `user` WHERE id = ?")
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await?;
    let to = Recipient { email, full_name, muid };
    if held_elsewhere(&mut tx, dwms, user_id, &data.jsid).await? {
        return Err(ApiError::bad(TAKEN));
    }
    let own: Option<(String, String, bool)> = sqlx::query_as(
        "SELECT id, integration_value, verified FROM integration_authorization
         WHERE user_id = ? AND integration_id = ? ORDER BY id LIMIT 1 FOR UPDATE",
    )
    .bind(user_id)
    .bind(&dwms.id)
    .fetch_optional(&mut *tx)
    .await?;
    let own = own.map(|(id, value, verified)| Own { id, value, verified });
    let now = whole_second(now_micros());
    let link_id = match own {
        Some(own) if mode == Mode::Login && own.verified && own.value == data.jsid => {
            return Ok(Linked { link_id: own.id, verified: true, to, told_kkem: false });
        }
        Some(own) if own.verified => return Err(ApiError::bad(ALREADY)),
        Some(own) => {
            sqlx::query(
                "UPDATE integration_authorization SET integration_value = ?, verified = ?, additional_field = ?, updated_at = ?
                 WHERE id = ?",
            )
            .bind(&data.jsid)
            .bind(verified)
            .bind(dwms_id)
            .bind(now)
            .bind(&own.id)
            .execute(&mut *tx)
            .await?;
            own.id
        }
        None => insert(&mut tx, dwms, user_id, data, dwms_id, verified, now).await?,
    };
    if let Some(kkem) = kkem {
        kkem.update_mu_id(&to.muid, data.jsid_number(), &to.email).await?;
    }
    tx.commit().await?;
    Ok(Linked { link_id, verified, to, told_kkem: verified })
}

/// Whether a row other than the user's own DWMS link holds `jsid`
/// (`integration_value` is unique across every integration).
async fn held_elsewhere(tx: &mut Transaction<'_, MySql>, dwms: &Dwms, user_id: &str, jsid: &str) -> sqlx::Result<bool> {
    let holders: Vec<(String, String)> = sqlx::query_as(
        "SELECT user_id, integration_id FROM integration_authorization WHERE integration_value = ? FOR UPDATE",
    )
    .bind(jsid)
    .fetch_all(&mut **tx)
    .await?;
    Ok(holders.iter().any(|(user, integration)| user != user_id || integration != &dwms.id))
}

/// Inserts a new link; a jsid taken meanwhile is [`TAKEN`].
async fn insert(
    tx: &mut Transaction<'_, MySql>,
    dwms: &Dwms,
    user_id: &str,
    data: &LinkData,
    dwms_id: &str,
    verified: bool,
    now: NaiveDateTime,
) -> Result<String, ApiError> {
    let id = uuid::Uuid::new_v4().to_string();
    let inserted = sqlx::query(
        "INSERT INTO integration_authorization
            (id, integration_id, user_id, integration_value, verified, additional_field, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&dwms.id)
    .bind(user_id)
    .bind(&data.jsid)
    .bind(verified)
    .bind(dwms_id)
    .bind(now)
    .bind(now)
    .execute(&mut **tx)
    .await;
    match inserted {
        Ok(_) => Ok(id),
        Err(sqlx::Error::Database(d)) if d.is_unique_violation() => Err(ApiError::bad(TAKEN)),
        Err(e) => Err(e.into()),
    }
}

//! A checked signup written as Django's `RegisterSerializer.create` wrote
//! it, in one transaction: the `user` row, its wallet, socials, settings,
//! first level (grit 100), role link, interest group links and referral.
//!
//! Fixed on the way:
//! - a muid holds only `[a-z0-9]` from the name (W2-REG-5), and a muid
//!   another signup took meanwhile is retried, not a 500 (W2-REG-4);
//! - an address taken meanwhile, by any account, is the field's 400
//!   (W2-REG-3);
//! - the proof of the address is written with the row, so no account
//!   exists unproven in between (spec A wrote it after the tokens).

use std::collections::HashSet;

use chrono::NaiveDateTime;
use email_verification::proof::Via;
use platform::form::Errors;
use platform::user_fields::{self, duplicate_key};
use sqlx::{MySql, MySqlPool, Transaction};
use uuid::Uuid;

use super::form::{NewUser, Signup};

/// The muid stem for a name with no letter or digit in `[a-z0-9]`.
pub const FALLBACK_STEM: &str = "user";
/// Characters of the name a muid keeps at most.
pub const STEM_CHARS: usize = 85;
/// Inserts tried before a muid clash is given up on.
const MUID_TRIES: usize = 8;

/// The account a signup created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    /// `user.id`.
    pub id: String,
    /// `user.muid`.
    pub muid: String,
}

/// Why nothing was created.
#[derive(Debug)]
pub enum Refused {
    /// Another account took the address after the check: the field's error.
    Taken(Errors),
    /// The database's error.
    Db(sqlx::Error),
}

impl From<sqlx::Error> for Refused {
    fn from(err: sqlx::Error) -> Self {
        Self::Db(err)
    }
}

/// The muid stem of `full_name`: its lowercase ASCII letters and digits,
/// at most [`STEM_CHARS`], else [`FALLBACK_STEM`].
///
/// ```
/// use accounts::register::create::stem;
/// assert_eq!(stem("Asha K. Menon"), "ashakmenon");
/// assert_eq!(stem("O'Neil/../#?"), "oneil", "nothing a URL would misread");
/// assert_eq!(stem("José 2"), "jos2");
/// assert_eq!(stem("അജയ്"), "user");
/// assert_eq!(stem(&"ab".repeat(60)).len(), 85);
/// ```
pub fn stem(full_name: &str) -> String {
    let kept: String =
        full_name.chars().flat_map(char::to_lowercase).filter(char::is_ascii_alphanumeric).take(STEM_CHARS).collect();
    if kept.is_empty() { FALLBACK_STEM.to_owned() } else { kept }
}

/// The first of `<stem>@mulearn`, `<stem>-1@mulearn`, `<stem>-2@mulearn`, …
/// that is not in `taken` (lowercased muids), as Django's `first_free_muid`.
///
/// ```
/// use accounts::register::create::first_free;
/// let taken = ["asha@mulearn", "asha-1@mulearn", "asha-3@mulearn"].map(String::from).into();
/// assert_eq!(first_free("asha", &taken), "asha-2@mulearn");
/// assert_eq!(first_free("ravi", &taken), "ravi@mulearn");
/// ```
pub fn first_free<S: std::hash::BuildHasher>(stem: &str, taken: &HashSet<String, S>) -> String {
    let mut candidate = format!("{stem}@mulearn");
    let mut n = 0;
    while taken.contains(&candidate) {
        n += 1;
        candidate = format!("{stem}-{n}@mulearn");
    }
    candidate
}

/// The muids that could clash with `stem`'s candidates, lowercased: one
/// range read on the unique index.
async fn taken(tx: &mut Transaction<'_, MySql>, stem: &str) -> sqlx::Result<HashSet<String>> {
    let rows: Vec<String> = sqlx::query_scalar("SELECT muid FROM `user` WHERE muid = ? OR muid LIKE ?")
        .bind(format!("{stem}@mulearn"))
        .bind(format!("{stem}-%@mulearn"))
        .fetch_all(&mut **tx)
        .await?;
    Ok(rows.into_iter().map(|m| m.to_lowercase()).collect())
}

/// Inserts the `user` row with a free muid.
async fn insert_user(
    tx: &mut Transaction<'_, MySql>,
    id: &str,
    user: &NewUser,
    hash: Option<&str>,
    via: Via,
    now: NaiveDateTime,
) -> Result<String, Refused> {
    let stem = stem(&user.full_name);
    let mut taken = taken(tx, &stem).await?;
    for _ in 0..MUID_TRIES {
        let muid = first_free(&stem, &taken);
        let done = sqlx::query(
            "INSERT INTO `user` (id, full_name, muid, email, password, gender, dob, admin, exist_in_guild, created_at,
                                 district_id, interested_in_work, interested_in_gig_work, email_verified_at, email_verified_via)
             VALUES (?, ?, ?, ?, ?, ?, ?, 0, 0, ?, ?, 0, 0, UTC_TIMESTAMP(), ?)",
        )
        .bind(id)
        .bind(&user.full_name)
        .bind(&muid)
        .bind(&user.email)
        .bind(hash)
        .bind(&user.gender)
        .bind(user.dob)
        .bind(now)
        .bind(&user.district)
        .bind(via.as_str())
        .execute(&mut **tx)
        .await;
        match done {
            Ok(_) => return Ok(muid),
            Err(err) => {
                if err.as_database_error().and_then(|d| duplicate_key(d.message())) != Some("muid") {
                    return Err(user_fields::clash(&err).map_or(Refused::Db(err), Refused::Taken));
                }
                taken.insert(muid.to_lowercase());
            }
        }
    }
    Err(Refused::Db(sqlx::Error::Protocol(format!("no free muid for {stem:?} after {MUID_TRIES} tries"))))
}

/// The first level and the default role, as Django's `.first()` picked them.
async fn defaults(tx: &mut Transaction<'_, MySql>) -> sqlx::Result<(Option<String>, Option<(String, String)>)> {
    let (level, role_id, role_title): (Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT (SELECT id FROM level WHERE level_order = 1 ORDER BY id LIMIT 1),
                (SELECT id FROM role WHERE title = 'Mulearner' ORDER BY id LIMIT 1),
                (SELECT title FROM role WHERE title = 'Mulearner' ORDER BY id LIMIT 1)",
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok((level, role_id.zip(role_title)))
}

/// Writes `signup` with the password `hash`, its address proven by `via`.
///
/// # Errors
/// [`Refused::Taken`] when the address was taken after the check.
pub async fn create(pool: &MySqlPool, signup: &Signup, hash: Option<&str>, via: Via) -> Result<Created, Refused> {
    let user = &signup.user;
    let (id, now) = (Uuid::new_v4().to_string(), platform::time::now_micros());
    let mut tx = pool.begin().await?;
    let muid = insert_user(&mut tx, &id, user, hash, via, now).await?;
    sqlx::query(
        "INSERT INTO wallet (id, user_id, karma, coin, karma_last_updated_at, created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, 0, 0, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(&id)
    .bind(now)
    .bind(&id)
    .bind(&id)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO socials (id, user_id, created_by, updated_by, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(&id)
    .bind(&id)
    .bind(&id)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO user_settings (id, user_id, is_public, is_userterms_approved, active_persona, preferred_mentor_tier,
                                    created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, 0, 0, 'learner', ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(&id)
    .bind(&user.mentor_tier)
    .bind(&id)
    .bind(&id)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let (level, mulearner) = defaults(&mut tx).await?;
    if let Some(level) = level {
        sqlx::query(
            "INSERT INTO user_lvl_link (id, user_id, level_id, grit, created_by, updated_by, created_at, updated_at)
             VALUES (?, ?, ?, 100, ?, ?, ?, ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(&id)
        .bind(level)
        .bind(&id)
        .bind(&id)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    let role = user.role.as_ref().map(|r| (r.id.clone(), r.title.clone())).or(mulearner);
    if let Some((role_id, title)) = role {
        sqlx::query(
            "INSERT INTO user_role_link (id, user_id, role_id, verified, is_active, is_primary, created_by, created_at)
             VALUES (?, ?, ?, ?, 1, 0, ?, ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(&id)
        .bind(role_id)
        .bind(matches!(title.as_str(), "Student" | "Mulearner"))
        .bind(&id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    link_groups(&mut tx, &id, &user.groups, now).await?;
    if let Some(r) = &signup.referral {
        sqlx::query(
            "INSERT INTO user_referral_link (id, user_id, referral_id, is_coin, created_by, updated_by, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(&id)
        .bind(&r.referrer)
        .bind(r.is_coin)
        .bind(&id)
        .bind(&id)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Created { id, muid })
}

/// The learner links to `groups`, in one statement.
async fn link_groups(
    tx: &mut Transaction<'_, MySql>,
    id: &str,
    groups: &[String],
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    if groups.is_empty() {
        return Ok(());
    }
    let rows = platform::sql::repeat_row("(?, ?, ?, ?, ?, 'LEARNER', 1)", groups.len());
    let sql = format!(
        "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active) VALUES {rows}"
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for ig in groups {
        q = q.bind(Uuid::new_v4().to_string()).bind(id).bind(ig).bind(id).bind(platform::time::whole_second(now));
    }
    q.execute(&mut **tx).await?;
    Ok(())
}

/// Removes an account [`create`] made, when the authserver gave it no
/// tokens (Django's `user.delete()`). Every other row a signup writes
/// (wallet, socials, settings, level, role, group and referral links)
/// goes with it: their `user_id` keys are `ON DELETE CASCADE` in the
/// schema (`latest.sql`).
///
/// # Errors
/// The database's.
pub async fn undo(pool: &MySqlPool, user_id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM `user` WHERE id = ?").bind(user_id).execute(pool).await.map(drop)
}

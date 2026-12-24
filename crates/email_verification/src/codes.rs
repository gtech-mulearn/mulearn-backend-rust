//! Six-digit codes that prove an inbox: one primitive for signup, for
//! verifying an account and for changing its email.
//!
//! Only an HMAC of a code is kept, in Redis under keys Rust owns, and every
//! limit is enforced here so no caller can forget one: a code lives ten
//! minutes, takes five guesses, a new one may be asked for after a minute,
//! and one address gets at most five an hour. Each step is one Lua script,
//! so racing requests each take their own slot instead of sharing a read.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use platform::config::Secret;
use platform::django_cache::DjangoCache;
use rand::Rng as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;

use crate::errors::{Code, Refusal};

/// Digits in a code.
pub const LENGTH: u32 = 6;

/// Seconds a code lives.
pub const TTL: u64 = 600;

/// Guesses per code.
pub const MAX_ATTEMPTS: u64 = 5;

/// Seconds before another code may be sent for the same subject.
pub const RESEND_AFTER: u64 = 60;

/// Codes one address may get per clock hour.
pub const MAX_SENDS_PER_HOUR: u64 = 5;

/// What a code proves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// An address before its account exists (subject: the address).
    Signup,
    /// The signed-in user's current address (subject: the user id).
    Account,
    /// The address a signed-in user moves to (subject: the user id).
    Change,
    /// The signed-in user's current address, before an account without a
    /// password is deleted (subject: the user id).
    Delete,
}

impl Purpose {
    /// The name in keys, digests and the mail's context.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Signup => "signup",
            Self::Account => "account",
            Self::Change => "change",
            Self::Delete => "delete",
        }
    }

    /// The subject line of the mail that carries the code.
    ///
    /// ```
    /// use email_verification::codes::Purpose;
    /// assert_eq!(Purpose::Account.mail_subject(), "Your µLearn verification code");
    /// assert_eq!(Purpose::Delete.mail_subject(), "Your µLearn account deletion code");
    /// ```
    pub fn mail_subject(self) -> &'static str {
        match self {
            Self::Delete => "Your µLearn account deletion code",
            Self::Signup | Self::Account | Self::Change => "Your µLearn verification code",
        }
    }
}

/// A code was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent {
    /// Seconds the code lives.
    pub expires_in: u64,
    /// Seconds before another may be asked for.
    pub resend_after: u64,
}

/// What Redis keeps for a live code.
#[derive(Debug, Serialize, Deserialize)]
struct Record {
    digest: String,
    email: String,
}

/// Claims the resend slot and the hour's count, then stores the code.
/// KEYS: cooldown, hour count, code, attempts. ARGV: now, cooldown seconds,
/// sends per hour, seconds left in the hour, record, code seconds.
/// Answers {0} when stored, {1, wait} in cooldown, {2, wait} over the hour.
const ISSUE: &str = r"
local now = tonumber(ARGV[1])
local held = tonumber(redis.call('GET', KEYS[1]) or '0')
if held > now then return {1, held - now} end
local sends = redis.call('INCR', KEYS[2])
if sends == 1 then redis.call('EXPIRE', KEYS[2], 3700) end
if sends > tonumber(ARGV[3]) then
  redis.call('DECR', KEYS[2])
  return {2, tonumber(ARGV[4])}
end
redis.call('SET', KEYS[1], now + tonumber(ARGV[2]), 'EX', ARGV[2])
redis.call('SET', KEYS[3], ARGV[5], 'EX', ARGV[6])
redis.call('DEL', KEYS[4])
return {0, 0}";

/// Gives back what [`ISSUE`] took when the mail could not be queued.
/// KEYS: cooldown, hour count, code.
const REFUND: &str = r"
redis.call('DEL', KEYS[1], KEYS[3])
if tonumber(redis.call('GET', KEYS[2]) or '0') > 0 then redis.call('DECR', KEYS[2]) end
return 0";

/// Charges a guess before it is compared. KEYS: code, attempts. ARGV: max.
/// Answers {0, 0, ''} with no live code, {1, n, ''} past the last guess
/// (the code is dropped), {2, n, record} otherwise. The count lives as long
/// as the code, so a racing read cannot reopen a dead one.
const CHARGE: &str = r"
local record = redis.call('GET', KEYS[1])
if not record then return {0, 0, ''} end
local ttl = redis.call('TTL', KEYS[1])
if ttl < 1 then ttl = 1 end
local n = redis.call('INCR', KEYS[2])
redis.call('EXPIRE', KEYS[2], ttl)
if n > tonumber(ARGV[1]) then
  redis.call('DEL', KEYS[1])
  return {1, n, ''}
end
return {2, n, record}";

/// Drops the code only if it is still the one compared, so of two right
/// guesses one wins. KEYS: code, attempts. ARGV: record. Answers 1 if dropped.
const CONSUME: &str = r"
if redis.call('GET', KEYS[1]) == ARGV[1] then
  redis.call('DEL', KEYS[1], KEYS[2])
  return 1
end
return 0";

/// The code store.
#[derive(Clone, Copy)]
pub struct Codes<'a> {
    cache: &'a DjangoCache,
    secret: &'a Secret,
}

fn key(kind: &str, purpose: Purpose, subject: &str) -> String {
    format!("mulearn-rs:emailcode:{kind}:{}:{subject}", purpose.as_str())
}

fn hour_key(email: &str, hour: u64) -> String {
    format!("mulearn-rs:emailcode:hour:{email}:{hour}")
}

/// A fresh code: [`LENGTH`] digits from the thread's CSPRNG.
///
/// ```
/// use email_verification::codes::{LENGTH, fresh};
/// let code = fresh();
/// assert_eq!(code.len(), LENGTH as usize);
/// assert!(code.bytes().all(|b| b.is_ascii_digit()));
/// assert!((0..200).any(|_| !fresh().starts_with('0')), "every digit is drawn");
/// ```
pub fn fresh() -> String {
    let width = LENGTH as usize;
    format!("{:0width$}", rand::rng().random_range(0..10u32.pow(LENGTH)))
}

/// The digits of a code as typed: people paste `123 456` or `123-456`. A
/// JSON number counts as its digits; anything else has none.
///
/// ```
/// use email_verification::codes::typed;
/// use serde_json::json;
/// assert_eq!(typed(Some(&json!("123 456"))), "123456");
/// assert_eq!(typed(Some(&json!("12-34-56"))), "123456");
/// assert_eq!(typed(Some(&json!(123456))), "123456");
/// assert_eq!(typed(Some(&json!(["123456"]))), "");
/// assert_eq!(typed(None), "");
/// ```
pub fn typed(value: Option<&Value>) -> String {
    let text = match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    text.chars().filter(char::is_ascii_digit).collect()
}

impl<'a> Codes<'a> {
    /// The store in `cache`, its codes keyed by `secret`.
    pub fn new(cache: &'a DjangoCache, secret: &'a Secret) -> Self {
        Self { cache, secret }
    }

    fn mac(&self, purpose: Purpose, email: &str, code: &str) -> Hmac<Sha256> {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(self.secret.expose().as_bytes()).expect("HMAC takes any key length");
        mac.update(format!("{}|{email}|{code}", purpose.as_str()).as_bytes());
        mac
    }

    /// The digest kept for `code`.
    fn digest(&self, purpose: Purpose, email: &str, code: &str) -> String {
        URL_SAFE_NO_PAD.encode(self.mac(purpose, email, code).finalize().into_bytes())
    }

    /// Whether `code` is the one `digest` was made from, in constant time.
    /// A code of any other length cannot have the digest, so it needs no
    /// check of its own.
    fn matches(&self, purpose: Purpose, email: &str, code: &str, digest: &str) -> bool {
        let Ok(tag) = URL_SAFE_NO_PAD.decode(digest) else { return false };
        self.mac(purpose, email, code).verify_slice(&tag).is_ok()
    }

    /// Stores a fresh code for `subject`, mailed to `email`, at `now` (Unix
    /// seconds), and answers it for the caller to mail. Charges the resend
    /// slot and the hour's count first; [`refund`](Self::refund) gives them
    /// back when the mail cannot be queued.
    ///
    /// # Errors
    /// [`Code::CodeCooldown`] or [`Code::CodeRateLimited`] with the wait,
    /// [`Code::MailSendFailed`] when Redis is not there.
    pub async fn issue(
        &self,
        purpose: Purpose,
        subject: &str,
        email: &str,
        now: u64,
    ) -> Result<(String, Sent), Refusal> {
        let code = fresh();
        let record = serde_json::to_string(&Record { digest: self.digest(purpose, email, &code), email: email.into() })
            .map_err(|_| Refusal::from(Code::MailSendFailed))?;
        let hour = now / 3600;
        let keys = [
            key("cooldown", purpose, subject),
            hour_key(email, hour),
            key("code", purpose, subject),
            key("attempts", purpose, subject),
        ];
        let args = [now, RESEND_AFTER, MAX_SENDS_PER_HOUR, (hour + 1) * 3600 - now].map(|n| n.to_string());
        let args = [&args[..], &[record, TTL.to_string()]].concat();
        let (status, wait): (u64, u64) =
            self.cache.run_script("email_code_issue", ISSUE, &keys, &args).await.map_err(|_| Code::MailSendFailed)?;
        match status {
            0 => Ok((code, Sent { expires_in: TTL, resend_after: RESEND_AFTER })),
            1 => Err(Refusal::wait(Code::CodeCooldown, wait)),
            _ => Err(Refusal::wait(Code::CodeRateLimited, wait)),
        }
    }

    /// Undoes [`issue`](Self::issue) at `now` for a code that was never
    /// mailed. Best effort: the code then simply expires.
    pub async fn refund(&self, purpose: Purpose, subject: &str, email: &str, now: u64) {
        let keys = [key("cooldown", purpose, subject), hour_key(email, now / 3600), key("code", purpose, subject)];
        if let Err(err) = self.cache.run_script::<i64>("email_code_refund", REFUND, &keys, &[]).await {
            tracing::warn!(error = %err, "email code refund failed");
        }
    }

    /// Consumes `code` for `subject` and answers the address it was sent to.
    ///
    /// # Errors
    /// [`Code::CodeExpired`] with no live code, [`Code::InvalidCode`] with
    /// the guesses left, [`Code::Unavailable`] when Redis is not there.
    pub async fn verify(&self, purpose: Purpose, subject: &str, code: &str) -> Result<String, Refusal> {
        let keys = [key("code", purpose, subject), key("attempts", purpose, subject)];
        let (status, attempts, record): (u64, u64, String) = self
            .cache
            .run_script("email_code_charge", CHARGE, &keys, &[MAX_ATTEMPTS.to_string()])
            .await
            .map_err(|_| Code::Unavailable)?;
        match status {
            0 => return Err(Code::CodeExpired.into()),
            1 => return Err(Refusal::wrong_code(0)),
            _ => {}
        }
        let Ok(stored) = serde_json::from_str::<Record>(&record) else { return Err(Code::CodeExpired.into()) };
        let left = MAX_ATTEMPTS.saturating_sub(attempts);
        let right = self.matches(purpose, &stored.email, code, &stored.digest);
        let mut dropped = false;
        if right || left == 0 {
            let n: i64 = self
                .cache
                .run_script("email_code_consume", CONSUME, &keys, &[record])
                .await
                .map_err(|_| Code::Unavailable)?;
            dropped = n == 1;
        }
        settle(right, dropped, left, stored.email)
    }

    /// Drops the account, change and delete codes still waiting for
    /// `user_id`: an email change or an erasure makes them stale. Best effort.
    pub async fn revoke(&self, user_id: &str) {
        let keys = revoked_keys(user_id);
        if let Err(err) = self
            .cache
            .run_script::<i64>("email_code_revoke", "return redis.call('DEL', unpack(KEYS))", &keys, &[])
            .await
        {
            tracing::warn!(error = %err, "email code revoke failed");
        }
    }
}

/// The keys [`Codes::revoke`] drops: every code whose subject is a user.
fn revoked_keys(user_id: &str) -> [String; 3] {
    [Purpose::Account, Purpose::Change, Purpose::Delete].map(|purpose| key("code", purpose, user_id))
}

/// The answer to a charged guess: a right one wins only if it dropped the
/// code itself (of two racing right guesses, the other dropped it first).
fn settle(right: bool, dropped: bool, left: u64, email: String) -> Result<String, Refusal> {
    match (right, dropped) {
        (true, true) => Ok(email),
        (true, false) => Err(Code::CodeExpired.into()),
        (false, _) => Err(Refusal::wrong_code(left)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_right_guess_wins_only_if_it_dropped_the_code() {
        assert_eq!(settle(true, true, 3, "a@b.org".into()), Ok("a@b.org".to_owned()));
        assert_eq!(settle(true, false, 3, "a@b.org".into()), Err(Code::CodeExpired.into()), "the other guess won");
        assert_eq!(settle(false, true, 0, "a@b.org".into()), Err(Refusal::wrong_code(0)), "the last guess");
        assert_eq!(settle(false, false, 2, "a@b.org".into()), Err(Refusal::wrong_code(2)));
    }

    #[test]
    fn a_digest_matches_only_its_own_code_purpose_and_address() {
        let (cache, secret) = (DjangoCache::default(), Secret::new("k"));
        let codes = Codes::new(&cache, &secret);
        let d = codes.digest(Purpose::Signup, "a@b.org", "123456");
        assert!(codes.matches(Purpose::Signup, "a@b.org", "123456", &d));
        assert!(!codes.matches(Purpose::Signup, "a@b.org", "123457", &d));
        assert!(!codes.matches(Purpose::Account, "a@b.org", "123456", &d));
        assert!(!codes.matches(Purpose::Signup, "c@b.org", "123456", &d));
        assert!(!codes.matches(Purpose::Signup, "a@b.org", "12345", &d), "too short");
        assert!(!codes.matches(Purpose::Signup, "a@b.org", "123456", "!!"), "not a digest");
        let other = Secret::new("other");
        assert!(!Codes::new(&cache, &other).matches(Purpose::Signup, "a@b.org", "123456", &d));
    }

    #[test]
    fn keys_are_rusts_own() {
        assert_eq!(key("code", Purpose::Change, "u1"), "mulearn-rs:emailcode:code:change:u1");
        assert_eq!(hour_key("a@b.org", 7), "mulearn-rs:emailcode:hour:a@b.org:7");
        assert_eq!(key("code", Purpose::Delete, "u1"), "mulearn-rs:emailcode:code:delete:u1");
    }

    #[test]
    fn revoking_drops_every_code_a_user_is_the_subject_of() {
        assert_eq!(
            revoked_keys("u1"),
            [
                "mulearn-rs:emailcode:code:account:u1",
                "mulearn-rs:emailcode:code:change:u1",
                "mulearn-rs:emailcode:code:delete:u1",
            ]
        );
    }

    #[tokio::test]
    async fn without_redis_nothing_is_sent_or_proven() {
        let (cache, secret) = (DjangoCache::default(), Secret::new("k"));
        let codes = Codes::new(&cache, &secret);
        assert_eq!(
            codes.issue(Purpose::Signup, "a@b.org", "a@b.org", 1).await.unwrap_err(),
            Code::MailSendFailed.into()
        );
        assert_eq!(codes.verify(Purpose::Signup, "a@b.org", "123456").await.unwrap_err(), Code::Unavailable.into());
    }
}

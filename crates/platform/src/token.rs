//! Verification of μLearn main-app access tokens, without I/O.
//!
//! The authserver signs tokens with HS256 and the shared `SECRET_KEY`:
//! `{id, muid, roles, expiry: "YYYY-MM-DD HH:MM:SS+00:00", tokenType, iat}`.
//! This module reproduces exactly what the Django API accepts (PyJWT 2.15
//! `jwt.decode(..., algorithms=["HS256"])` plus `_check_main_claims` and
//! `check_token_family("main")`), so a token is valid in Rust if and only if
//! it is valid in Django. The account-state check (exists, not suspended)
//! needs the database and lives in [`crate::auth`].

use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use chrono::{DateTime, FixedOffset, NaiveDate, Utc};
use hmac::{Hmac, Mac};
use serde_json::{Map, Value};
use sha2::Sha256;

/// Text for a missing or non-Bearer header (kept from Django).
pub const INVALID_HEADER_MESSAGE: &str = "Invalid token header";
/// Text for `Authorization: Bearer` with nothing after it.
pub const EMPTY_TOKEN_MESSAGE: &str = "Empty Token";
/// Text for every other refusal.
pub const TOKEN_INVALID_MESSAGE: &str = "Token Expired or Invalid";

const B64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::RequireCanonical),
);

/// Why a token was refused. Only [`TokenError::public_message`] reaches the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    /// No `Authorization` header.
    MissingHeader,
    /// Header bytes are not UTF-8.
    UnreadableHeader,
    /// First word is not `Bearer`.
    MalformedHeader,
    /// `Bearer` with no token.
    EmptyToken,
    /// More than two words.
    ExtraParts,
    /// Not a decodable HS256 JWS, or a registered claim failed (PyJWT rules).
    Undecodable,
    /// Signature mismatch.
    BadSignature,
    /// `exp` claim in the past.
    Expired,
    /// `id` missing, not a string or blank.
    NoUserId,
    /// `expiry` missing or not `%Y-%m-%d %H:%M:%S%z`.
    BadExpiry,
    /// `expiry` at or before now.
    ExpiryPassed,
    /// Refresh token, Launchpad token or anything that is not a main access token.
    WrongFamily,
    /// The user does not exist or is suspended.
    AccountInactive,
}

impl TokenError {
    /// The message Django sends for this refusal.
    pub fn public_message(self) -> &'static str {
        match self {
            Self::MissingHeader | Self::MalformedHeader => INVALID_HEADER_MESSAGE,
            Self::EmptyToken => EMPTY_TOKEN_MESSAGE,
            _ => TOKEN_INVALID_MESSAGE,
        }
    }

    /// Short reason for logs and metrics (never the token itself).
    pub fn reason(self) -> &'static str {
        match self {
            Self::MissingHeader => "missing_header",
            Self::UnreadableHeader => "unreadable_header",
            Self::MalformedHeader | Self::ExtraParts => "malformed_header",
            Self::EmptyToken => "empty_token",
            Self::Undecodable => "undecodable",
            Self::BadSignature => "bad_signature",
            Self::Expired | Self::ExpiryPassed => "expired",
            Self::NoUserId => "no_user_id",
            Self::BadExpiry => "bad_expiry",
            Self::WrongFamily => "wrong_family",
            Self::AccountInactive => "account_inactive",
        }
    }
}

/// The checked claims of a main access token.
#[derive(Debug, Clone, PartialEq)]
pub struct Claims {
    /// User id, trimmed.
    pub user_id: String,
    /// `muid` claim, if present and non-empty.
    pub muid: Option<String>,
    /// The full payload, for views that read other claims.
    pub payload: Map<String, Value>,
}

/// Extracts the token from an `Authorization` header value (Django `_bearer_token`).
///
/// ```
/// use platform::token::{bearer_token, TokenError};
/// assert_eq!(bearer_token(Some(b"Bearer abc")), Ok("abc"));
/// assert_eq!(bearer_token(Some(b"Bearer")), Err(TokenError::EmptyToken));
/// assert_eq!(bearer_token(Some(b"Token abc")), Err(TokenError::MalformedHeader));
/// assert_eq!(bearer_token(None), Err(TokenError::MissingHeader));
/// ```
pub fn bearer_token(raw: Option<&[u8]>) -> Result<&str, TokenError> {
    let raw = match raw {
        None | Some([]) => return Err(TokenError::MissingHeader),
        Some(raw) => raw,
    };
    let text = std::str::from_utf8(raw).map_err(|_| TokenError::UnreadableHeader)?;
    let mut parts = text.split(is_py_space).filter(|p| !p.is_empty());
    match (parts.next(), parts.next(), parts.next()) {
        (Some("Bearer"), Some(token), None) => Ok(token),
        (Some("Bearer"), None, _) => Err(TokenError::EmptyToken),
        (Some("Bearer"), Some(_), Some(_)) => Err(TokenError::ExtraParts),
        _ => Err(TokenError::MalformedHeader),
    }
}

/// Python `str.isspace()` for `str.split()` with no separator.
fn is_py_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

/// Verifies HS256 tokens with one shared key.
#[derive(Clone)]
pub struct TokenVerifier {
    key: std::sync::Arc<[u8]>,
}

impl std::fmt::Debug for TokenVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TokenVerifier(<redacted>)")
    }
}

impl TokenVerifier {
    /// A verifier for `SECRET_KEY`.
    pub fn new(secret_key: &[u8]) -> Self {
        Self { key: secret_key.into() }
    }

    /// All header, signature and claim checks for a main access token.
    pub fn verify_header(&self, raw: Option<&[u8]>, now: DateTime<Utc>) -> Result<Claims, TokenError> {
        let token = bearer_token(raw)?;
        let payload = self.decode(token, now.timestamp())?;
        check_main_claims(payload, now)
    }

    /// PyJWT `decode(token, key, algorithms=["HS256"])` with default options.
    pub fn decode(&self, token: &str, now_ts: i64) -> Result<Map<String, Value>, TokenError> {
        let (signing_input, signature) = token.rsplit_once('.').ok_or(TokenError::Undecodable)?;
        let (header_b64, payload_b64) = signing_input.split_once('.').ok_or(TokenError::Undecodable)?;
        let header = json_object(&b64_decode(header_b64)?)?;
        let payload_bytes = b64_decode(payload_b64)?;
        let signature = b64_decode(signature)?;
        if header.get("alg").and_then(Value::as_str) != Some("HS256") || header.contains_key("crit") {
            return Err(TokenError::Undecodable);
        }
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).map_err(|_| TokenError::Undecodable)?;
        mac.update(signing_input.as_bytes());
        mac.verify_slice(&signature).map_err(|_| TokenError::BadSignature)?;
        let payload = json_object(&payload_bytes)?;
        validate_registered_claims(&payload, now_ts)?;
        Ok(payload)
    }
}

/// PyJWT `base64url_decode`: pad to a multiple of four, then strict decode.
fn b64_decode(segment: &str) -> Result<Vec<u8>, TokenError> {
    let rem = segment.len() % 4;
    let decoded = if rem == 0 {
        B64.decode(segment)
    } else {
        let mut padded = String::with_capacity(segment.len() + 4);
        padded.push_str(segment);
        padded.extend(std::iter::repeat_n('=', 4 - rem));
        B64.decode(padded)
    };
    decoded.map_err(|_| TokenError::Undecodable)
}

fn json_object(bytes: &[u8]) -> Result<Map<String, Value>, TokenError> {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(TokenError::Undecodable),
    }
}

/// Python `int(x)` for the JSON values PyJWT may meet in `exp`, `iat`, `nbf`.
fn py_int(value: &Value) -> Option<i128> {
    match value {
        Value::Bool(b) => Some(i128::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .map(i128::from)
            .or_else(|| n.as_u64().map(i128::from))
            .or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i128)),
        Value::String(s) => {
            let t = s.trim_matches(is_py_space);
            let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
            let valid = !digits.is_empty()
                && !digits.starts_with('_')
                && !digits.ends_with('_')
                && !digits.contains("__")
                && digits.chars().all(|c| c.is_ascii_digit() || c == '_');
            valid.then(|| t.replace('_', "").parse::<i128>().ok()).flatten()
        }
        _ => None,
    }
}

fn validate_registered_claims(payload: &Map<String, Value>, now: i64) -> Result<(), TokenError> {
    let now = i128::from(now);
    if let Some(v) = payload.get("iat")
        && py_int(v).ok_or(TokenError::Undecodable)? > now
    {
        return Err(TokenError::Undecodable);
    }
    if let Some(v) = payload.get("nbf")
        && py_int(v).ok_or(TokenError::Undecodable)? > now
    {
        return Err(TokenError::Undecodable);
    }
    if let Some(v) = payload.get("exp")
        && py_int(v).ok_or(TokenError::Undecodable)? <= now
    {
        return Err(TokenError::Expired);
    }
    if payload.get("aud").is_some_and(py_truthy) {
        return Err(TokenError::Undecodable);
    }
    for key in ["sub", "jti"] {
        if payload.get(key).is_some_and(|v| !v.is_string()) {
            return Err(TokenError::Undecodable);
        }
    }
    Ok(())
}

fn py_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Django `_check_main_claims` + `check_token_family(payload, "main")`.
pub fn check_main_claims(payload: Map<String, Value>, now: DateTime<Utc>) -> Result<Claims, TokenError> {
    let user_id = match payload.get("id") {
        Some(Value::String(s)) if !s.trim_matches(is_py_space).is_empty() => s.trim_matches(is_py_space).to_owned(),
        _ => return Err(TokenError::NoUserId),
    };
    let expiry = payload.get("expiry").and_then(Value::as_str).and_then(parse_expiry).ok_or(TokenError::BadExpiry)?;
    if expiry.timestamp() <= now.timestamp() {
        return Err(TokenError::ExpiryPassed);
    }
    let access = payload.get("tokenType").and_then(Value::as_str) == Some("access");
    let no_user_type = payload.get("user_type").is_none_or(Value::is_null);
    if !(access && no_user_type) {
        return Err(TokenError::WrongFamily);
    }
    let muid = payload.get("muid").and_then(Value::as_str).filter(|m| !m.is_empty()).map(str::to_owned);
    Ok(Claims { user_id, muid, payload })
}

/// Python `datetime.strptime(text, "%Y-%m-%d %H:%M:%S%z")` (timezone-aware only).
///
/// ```
/// use platform::token::parse_expiry;
/// assert!(parse_expiry("2026-12-17 08:00:00+00:00").is_some());
/// assert!(parse_expiry("2026-12-17 8:0:0Z").is_some());
/// assert!(parse_expiry("2026-12-17T08:00:00+00:00").is_none());
/// assert!(parse_expiry("2026-12-17 08:00:00.5+00:00").is_none());
/// ```
pub fn parse_expiry(text: &str) -> Option<DateTime<FixedOffset>> {
    let mut p = Parser { s: text.as_bytes(), i: 0 };
    let year = p.digits(4, 4)?;
    p.lit(b'-')?;
    let month = p.digits(1, 2)?;
    p.lit(b'-')?;
    p.skip_one_space_before_single_digit_day();
    let day = p.digits(1, 2)?;
    if !p.spaces() {
        return None;
    }
    let hour = p.digits(1, 2)?;
    p.lit(b':')?;
    let minute = p.digits(1, 2)?;
    p.lit(b':')?;
    let second = p.digits(1, 2)?;
    let offset = p.offset()?;
    if p.i != p.s.len() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(year as i32, month, day)?;
    let naive = date.and_hms_opt(hour, minute, second)?;
    naive.and_local_timezone(offset).single()
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn digits(&mut self, min: usize, max: usize) -> Option<u32> {
        let start = self.i;
        while self.i < self.s.len() && self.i - start < max && self.s[self.i].is_ascii_digit() {
            self.i += 1;
        }
        if self.i - start < min {
            return None;
        }
        std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()
    }

    fn lit(&mut self, c: u8) -> Option<()> {
        (self.s.get(self.i) == Some(&c)).then(|| self.i += 1)
    }

    /// `%d` also matches `" 7"` (space-padded day).
    fn skip_one_space_before_single_digit_day(&mut self) {
        if self.s.get(self.i) == Some(&b' ') && self.s.get(self.i + 1).is_some_and(u8::is_ascii_digit) {
            self.i += 1;
        }
    }

    /// A space in the format matches one or more whitespace characters.
    fn spaces(&mut self) -> bool {
        let start = self.i;
        while self.s.get(self.i).is_some_and(u8::is_ascii_whitespace) {
            self.i += 1;
        }
        self.i > start
    }

    /// `%z`: `Z`, `±HH[:]MM`, optionally `[:]SS[.ffffff]`.
    fn offset(&mut self) -> Option<FixedOffset> {
        match self.s.get(self.i)? {
            b'Z' => {
                self.i += 1;
                FixedOffset::east_opt(0)
            }
            sign @ (b'+' | b'-') => {
                let negative = *sign == b'-';
                self.i += 1;
                let hh = self.digits(2, 2)?;
                let colon = self.lit(b':').is_some();
                let mm = self.digits(2, 2)?;
                let mut secs = hh * 3600 + mm * 60;
                let has_secs = if colon { self.lit(b':').is_some() } else { true };
                if has_secs && self.s.get(self.i).is_some_and(u8::is_ascii_digit) {
                    let ss = self.digits(2, 2)?;
                    secs += ss;
                    if self.lit(b'.').is_some() {
                        self.digits(1, 6)?;
                    }
                } else if colon && has_secs {
                    return None;
                }
                if mm > 59 {
                    return None;
                }
                let secs = i32::try_from(secs).ok()?;
                FixedOffset::east_opt(if negative { -secs } else { secs })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "token_tests.rs"]
mod tests;

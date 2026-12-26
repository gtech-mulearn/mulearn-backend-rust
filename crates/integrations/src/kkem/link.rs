//! KKEM's encrypted link data (`decrypt_kkem_data`): base64url text whose
//! first 16 bytes are a salt; the key is PBKDF2-HMAC-SHA256 of the DWMS
//! passphrase (10,000 rounds, 32 bytes); the rest is AES-256-ECB with
//! PKCS#7 padding over a UTF-8 query string.
//!
//! The query string must hold exactly the keys KKEM sends, each at most
//! once, and an all-digit `jsid` (W5-KKM-3, -4). A blank value counts as
//! absent, as `parse_qs` drops it. The derivation runs off the async
//! runtime ([`open`], W5-KKM-7). Every refusal is one text, [`INVALID`].

use std::collections::HashSet;

use aws_lc_rs::cipher::{AES_256, DecryptionContext, PaddedBlockDecryptingKey, UnboundCipherKey};
use base64::Engine as _;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use platform::ApiError;
use platform::config::Secret;
use sha2::Sha256;

/// The refusal of any link that does not decrypt and parse.
pub const INVALID: &str = "The given token seems to be invalid do re-check and try again!";

/// Salt bytes in front of the ciphertext.
pub const SALT_LEN: usize = 16;

/// PBKDF2 rounds.
pub const ROUNDS: u32 = 10_000;

/// The most digits a `jsid` may have (it must fit an `i64`).
pub const JSID_DIGITS: usize = 18;

/// The keys a link may hold.
pub const KEYS: [&str; 3] = ["jsid", "dwms_id", "mu_id"];

/// AES block length.
const BLOCK: usize = 16;

/// Python's `b64decode` alphabet rules: padding optional, trailing bits
/// ignored.
const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// What a link says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkData {
    /// KKEM's jobseeker id: 1 to [`JSID_DIGITS`] ASCII digits.
    pub jsid: String,
    /// KKEM's DWMS id, when given.
    pub dwms_id: Option<String>,
    /// The μID KKEM knows, when given.
    pub mu_id: Option<String>,
}

impl LinkData {
    /// The `jsid` as a number.
    ///
    /// ```
    /// let d = integrations::kkem::link::parse("jsid=0042").unwrap();
    /// assert_eq!(d.jsid_number(), 42);
    /// ```
    pub fn jsid_number(&self) -> i64 {
        // Checked by `jsid_ok`: at most 18 digits always fit.
        self.jsid.parse().unwrap_or_default()
    }
}

/// Why a link was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkError {
    /// The link does not decrypt or parse.
    Invalid,
    /// The passphrase cannot be used (not Latin-1): a configuration fault.
    Passphrase,
}

/// Whether `jsid` is 1 to [`JSID_DIGITS`] ASCII digits.
///
/// ```
/// use integrations::kkem::link::jsid_ok;
/// assert!(jsid_ok("7") && jsid_ok(&"9".repeat(18)));
/// for bad in ["", "1 ", "-1", "+1", "1e3", "１", &"9".repeat(19)] {
///     assert!(!jsid_ok(bad), "{bad:?}");
/// }
/// ```
pub fn jsid_ok(jsid: &str) -> bool {
    (1..=JSID_DIGITS).contains(&jsid.len()) && jsid.bytes().all(|b| b.is_ascii_digit())
}

/// The bytes of base64url `text`, padding restored; the standard alphabet's
/// `+` and `/` are accepted too, as `urlsafe_b64decode` accepts them.
///
/// ```
/// use integrations::kkem::link::decode;
/// assert_eq!(decode("-_8").as_deref(), Some(&[0xfb, 0xff][..]));
/// assert_eq!(decode("+/8=").as_deref(), Some(&[0xfb, 0xff][..]));
/// assert_eq!(decode("a b"), None);
/// ```
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let standard: String = text
        .chars()
        .map(|c| {
            if c == '-' {
                '+'
            } else if c == '_' {
                '/'
            } else {
                c
            }
        })
        .collect();
    LENIENT.decode(standard).ok()
}

/// The query string `plain` as link data: only [`KEYS`], each at most once,
/// blank values absent, and a valid `jsid`.
///
/// ```
/// use integrations::kkem::link::parse;
/// let d = parse("jsid=12&dwms_id=D-1&mu_id=a%40mulearn").unwrap();
/// assert_eq!((d.jsid.as_str(), d.dwms_id.as_deref(), d.mu_id.as_deref()), ("12", Some("D-1"), Some("a@mulearn")));
/// assert_eq!(parse("jsid=12&mu_id=").unwrap().mu_id, None, "blank is absent");
/// for bad in ["jsid=12&jsid=13", "jsid=12&x=1", "jsid=1a", "mu_id=a", "jsid=", "jsid=12&jsid="] {
///     assert_eq!(parse(bad), None, "{bad}");
/// }
/// ```
pub fn parse(plain: &str) -> Option<LinkData> {
    let mut seen = HashSet::new();
    let (mut jsid, mut dwms_id, mut mu_id) = (None, None, None);
    for (key, value) in form_urlencoded::parse(plain.as_bytes()) {
        let slot = match key.as_ref() {
            "jsid" => &mut jsid,
            "dwms_id" => &mut dwms_id,
            "mu_id" => &mut mu_id,
            _ => return None,
        };
        if !seen.insert(key) {
            return None;
        }
        if !value.is_empty() {
            *slot = Some(value.into_owned());
        }
    }
    let jsid = jsid.filter(|j: &String| jsid_ok(j))?;
    Some(LinkData { jsid, dwms_id, mu_id })
}

/// The AES key for `salt`: PBKDF2-HMAC-SHA256 of the passphrase's Latin-1
/// bytes (as pycryptodome encodes text).
///
/// # Errors
/// [`LinkError::Passphrase`] when a character is outside Latin-1.
pub fn derive_key(passphrase: &str, salt: &[u8]) -> Result<[u8; 32], LinkError> {
    let bytes: Vec<u8> = passphrase
        .chars()
        .map(|c| u8::try_from(u32::from(c)))
        .collect::<Result<_, _>>()
        .map_err(|_| LinkError::Passphrase)?;
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(&bytes, salt, ROUNDS, &mut key);
    Ok(key)
}

/// Decrypts and parses `link` with `passphrase` (blocking: PBKDF2).
///
/// # Errors
/// See [`LinkError`].
pub fn decrypt(passphrase: &str, link: &str) -> Result<LinkData, LinkError> {
    let mut data = decode(link).ok_or(LinkError::Invalid)?;
    if data.len() < SALT_LEN + BLOCK || !(data.len() - SALT_LEN).is_multiple_of(BLOCK) {
        return Err(LinkError::Invalid);
    }
    let key = derive_key(passphrase, &data[..SALT_LEN])?;
    let cipher = UnboundCipherKey::new(&AES_256, &key)
        .and_then(PaddedBlockDecryptingKey::ecb_pkcs7)
        .map_err(|_| LinkError::Invalid)?;
    let plain = cipher.decrypt(&mut data[SALT_LEN..], DecryptionContext::None).map_err(|_| LinkError::Invalid)?;
    let text = std::str::from_utf8(plain).map_err(|_| LinkError::Invalid)?;
    parse(text).ok_or(LinkError::Invalid)
}

/// [`decrypt`] on the blocking pool.
///
/// # Errors
/// 400 [`INVALID`]; a 500 logged as configuration for an unusable
/// passphrase.
pub async fn open(passphrase: &Secret, link: &str) -> Result<LinkData, ApiError> {
    let (passphrase, link) = (passphrase.clone(), link.to_owned());
    let result =
        tokio::task::spawn_blocking(move || decrypt(passphrase.expose(), &link)).await.map_err(ApiError::internal)?;
    result.map_err(|e| match e {
        LinkError::Invalid => ApiError::bad(INVALID),
        LinkError::Passphrase => super::config("the DWMS auth_token is not Latin-1"),
    })
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;

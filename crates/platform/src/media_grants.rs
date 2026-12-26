//! Ids, storage keys and signed upload grants for the media worker (Django
//! `utils/media_grants.py`, worker `src/grant.ts`).
//!
//! An upload grant is a short-lived ES256 JWT. The API signs it with
//! `MEDIA_GRANT_PRIVATE_KEY`; the worker holds only the public key, so it can
//! check a grant but never make one. The grant fixes everything about one
//! upload: the media row, the storage key, the size and the largest side.
//!
//! A JWT is signed, not encrypted, so the storage key travels encrypted in
//! `storage_key_enc`: AES-256-GCM under SHA-256(`media-grant-key-v1:` +
//! `MEDIA_SERVICE_SECRET`), a random 12-byte nonce, the upload id as
//! additional data, a 16-byte tag; base64url without padding of nonce,
//! ciphertext and tag. Header and claims are written as Python's
//! `json.dumps(..., separators=(",", ":"))` writes them.

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_FIXED, ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair, UnparsedPublicKey,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::Rng as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::config::Secret;
use crate::py::dumps_compact;

/// `iss` of every grant.
pub const GRANT_ISSUER: &str = "mulearn-api";
/// `aud` of every grant.
pub const GRANT_AUDIENCE: &str = "media-worker";
/// How long a grant is valid, in seconds.
pub const GRANT_TTL_SECONDS: i64 = 300;
/// Start of every media id.
pub const MEDIA_ID_PREFIX: &str = "med_";
/// Start of every upload id.
pub const UPLOAD_ID_PREFIX: &str = "upl_";
/// ASCII letters and digits after the prefix of an id.
pub const ID_LENGTH: usize = 22;
/// The worker refuses a grant allowing more bytes than this.
pub const MAX_GRANT_BYTES: u64 = 25 * 1024 * 1024;
/// The worker refuses a grant allowing a larger side than this.
pub const MAX_GRANT_DIMENSION: u32 = 8192;

const KEY_INFO: &str = "media-grant-key-v1:";
const TAG_LEN: usize = 16;

/// A new id: `prefix` and [`ID_LENGTH`] random ASCII letters or digits.
fn random_id(prefix: &str) -> String {
    let rest: String = rand::rng().sample_iter(rand::distr::Alphanumeric).take(ID_LENGTH).map(char::from).collect();
    format!("{prefix}{rest}")
}

/// A new media id (`med_` and 22 letters or digits).
pub fn new_media_id() -> String {
    random_id(MEDIA_ID_PREFIX)
}

/// A new upload id (`upl_` and 22 letters or digits).
pub fn new_upload_id() -> String {
    random_id(UPLOAD_ID_PREFIX)
}

/// Whether `value` is `prefix` and [`ID_LENGTH`] ASCII letters or digits.
///
/// ```
/// use platform::media_grants::{UPLOAD_ID_PREFIX, is_id};
/// assert!(is_id("upl_TestUpload000000000001", UPLOAD_ID_PREFIX));
/// assert!(!is_id("upl_TestUpload00000000000", UPLOAD_ID_PREFIX));
/// assert!(!is_id("med_TestUpload000000000001", UPLOAD_ID_PREFIX));
/// assert!(!is_id("upl_TestUpload00000000000-", UPLOAD_ID_PREFIX));
/// ```
pub fn is_id(value: &str, prefix: &str) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.len() == ID_LENGTH && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The storage key of a new upload: `<folder>/<uuid4>.webp`.
pub fn new_storage_key(folder: &str) -> String {
    format!("{folder}/{}.webp", uuid::Uuid::new_v4())
}

/// Whether `key` has the shape of every key the API makes (the worker's
/// `STORAGE_KEY`): lowercase folders, a lowercase uuid, `.webp`.
///
/// ```
/// use platform::media_grants::is_storage_key;
/// assert!(is_storage_key("interest_group/cover/7f3c9e2a-1b4d-4c8e-9a10-5d2e6b7c8f90.webp"));
/// assert!(!is_storage_key("7f3c9e2a-1b4d-4c8e-9a10-5d2e6b7c8f90.webp"));
/// assert!(!is_storage_key("Cover/7f3c9e2a-1b4d-4c8e-9a10-5d2e6b7c8f90.webp"));
/// assert!(!is_storage_key("a//7f3c9e2a-1b4d-4c8e-9a10-5d2e6b7c8f90.webp"));
/// assert!(!is_storage_key("a/7F3C9E2A-1b4d-4c8e-9a10-5d2e6b7c8f90.webp"));
/// ```
pub fn is_storage_key(key: &str) -> bool {
    let Some((folders, file)) = key.rsplit_once('/') else { return false };
    let folder_ok = |f: &str| !f.is_empty() && f.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'));
    let Some(uuid) = file.strip_suffix(".webp") else { return false };
    let groups: Vec<&str> = uuid.split('-').collect();
    let sizes_ok = groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12]);
    let hex_ok = groups.iter().all(|g| g.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    folders.split('/').all(folder_ok) && sizes_ok && hex_ok
}

/// The AES-256-GCM key derived from the service secret.
fn aes_key(secret: &Secret) -> LessSafeKey {
    let digest = Sha256::digest(format!("{KEY_INFO}{}", secret.expose()).as_bytes());
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &digest).expect("a SHA-256 digest is an AES-256 key"))
}

/// `storage_key` sealed for `upload_id` with the nonce `nonce`.
fn seal(storage_key: &str, upload_id: &str, secret: &Secret, nonce: [u8; NONCE_LEN]) -> String {
    let mut sealed = storage_key.as_bytes().to_vec();
    aes_key(secret)
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(upload_id.as_bytes()), &mut sealed)
        .expect("a storage key is far below the AES-GCM size limit");
    let mut out = nonce.to_vec();
    out.extend_from_slice(&sealed);
    URL_SAFE_NO_PAD.encode(out)
}

/// `storage_key` encrypted for the grant of `upload_id` (random nonce).
pub fn encrypt_storage_key(storage_key: &str, upload_id: &str, secret: &Secret) -> String {
    let mut nonce = [0_u8; NONCE_LEN];
    SystemRandom::new().fill(&mut nonce).expect("the system random source works");
    seal(storage_key, upload_id, secret, nonce)
}

/// The storage key in `value`; `None` when it was changed, sealed with
/// another secret or for another upload.
pub fn decrypt_storage_key(value: &str, upload_id: &str, secret: &Secret) -> Option<String> {
    let raw = URL_SAFE_NO_PAD.decode(value).ok()?;
    if raw.len() <= NONCE_LEN + TAG_LEN {
        return None;
    }
    let (nonce, rest) = raw.split_at(NONCE_LEN);
    let mut sealed = rest.to_vec();
    let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
    let plain = aes_key(secret).open_in_place(nonce, Aad::from(upload_id.as_bytes()), &mut sealed).ok()?;
    String::from_utf8(plain.to_vec()).ok()
}

/// What one grant fixes.
#[derive(Debug, Clone, Copy)]
pub struct Upload<'a> {
    /// The uploader (`sub`).
    pub owner_id: &'a str,
    /// The upload id (`jti`).
    pub upload_id: &'a str,
    /// The media row.
    pub media_id: &'a str,
    /// Where the worker stores the image; sent encrypted.
    pub storage_key: &'a str,
    /// The purpose's name.
    pub purpose: &'a str,
    /// The largest file the worker takes.
    pub max_bytes: u64,
    /// The largest side the worker keeps.
    pub max_dim: u32,
}

/// The claims of a grant for `upload`, issued at `now`, in Django's order.
fn claims(upload: &Upload<'_>, storage_key_enc: &str, now: i64) -> Value {
    json!({
        "iss": GRANT_ISSUER,
        "aud": GRANT_AUDIENCE,
        "sub": upload.owner_id,
        "jti": upload.upload_id,
        "media_id": upload.media_id,
        "purpose": upload.purpose,
        "storage_key_enc": storage_key_enc,
        "max_bytes": upload.max_bytes,
        "max_dim": upload.max_dim,
        "iat": now,
        "exp": now + GRANT_TTL_SECONDS,
    })
}

/// `header.claims` of a JWT signed with the key `key_id`, both parts
/// written as Python writes them and base64url encoded.
fn signing_input(key_id: &str, claims: &Value) -> String {
    let header = json!({"alg": "ES256", "typ": "JWT", "kid": key_id});
    format!("{}.{}", URL_SAFE_NO_PAD.encode(dumps_compact(&header)), URL_SAFE_NO_PAD.encode(dumps_compact(claims)))
}

/// Signs upload grants with the API's P-256 key.
pub struct Signer {
    key: EcdsaKeyPair,
    key_id: String,
    secret: Secret,
}

impl std::fmt::Debug for Signer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signer").field("key_id", &self.key_id).finish_non_exhaustive()
    }
}

impl Signer {
    /// A signer for the PEM private key `pem` (PKCS#8 or SEC 1; a literal
    /// `\n` stands for a line break, as one-line `.env` values hold it).
    ///
    /// # Errors
    /// The text is not a P-256 private key; the message names the setting
    /// only.
    pub fn new(pem: &str, key_id: &str, secret: Secret) -> Result<Self, &'static str> {
        const BAD: &str = "MEDIA_GRANT_PRIVATE_KEY is not a P-256 private key";
        let der = crate::fcm::pem_der(&pem.replace("\\n", "\n")).ok_or(BAD)?;
        let key = EcdsaKeyPair::from_private_key_der(&ECDSA_P256_SHA256_FIXED_SIGNING, &der).map_err(|_| BAD)?;
        Ok(Self { key, key_id: key_id.to_owned(), secret })
    }

    /// The public key (uncompressed point) the worker checks grants with.
    pub fn public_key(&self) -> &[u8] {
        self.key.public_key().as_ref()
    }

    /// The signed grant for `upload`, issued at `now` (Unix seconds) and
    /// valid [`GRANT_TTL_SECONDS`].
    pub fn grant(&self, upload: &Upload<'_>, now: i64) -> String {
        let sealed = encrypt_storage_key(upload.storage_key, upload.upload_id, &self.secret);
        let input = signing_input(&self.key_id, &claims(upload, &sealed, now));
        let signature = self.key.sign(&SystemRandom::new(), input.as_bytes()).expect("ECDSA signing works");
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
    }
}

/// A grant the worker accepts, with its storage key decrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    /// The uploader.
    pub sub: String,
    /// The upload id.
    pub jti: String,
    /// The media row.
    pub media_id: String,
    /// The purpose's name.
    pub purpose: String,
    /// Where the image goes.
    pub storage_key: String,
    /// The largest file allowed.
    pub max_bytes: u64,
    /// The largest side allowed.
    pub max_dim: u64,
    /// When the grant stops being valid (Unix seconds).
    pub exp: i64,
}

/// `part` base64url-decoded and parsed as JSON.
fn decode_json(part: &str) -> Option<Value> {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).ok()?).ok()
}

/// A positive whole number no larger than `max`.
fn positive(v: &Value, max: u64) -> Option<u64> {
    v.as_u64().filter(|n| (1..=max).contains(n))
}

/// The grant `token` as the worker's `verifyGrant` reads it at `now`: signed
/// by `public_key` under `key_id`, from this issuer to the worker, unexpired,
/// every claim in shape and the storage key decrypted. Used by tests and
/// local fakes; the worker does this in production.
pub fn verify(token: &str, key_id: &str, public_key: &[u8], secret: &Secret, now: i64) -> Option<Verified> {
    let mut parts = token.split('.');
    let (h, p, s) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let header = decode_json(h)?;
    if header["alg"] != "ES256" || header["kid"].as_str() != Some(key_id) {
        return None;
    }
    let signature = URL_SAFE_NO_PAD.decode(s).ok().filter(|sig| sig.len() == 64)?;
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, public_key)
        .verify(format!("{h}.{p}").as_bytes(), &signature)
        .ok()?;
    let c = decode_json(p)?;
    let aud_ok =
        c["aud"] == GRANT_AUDIENCE || c["aud"].as_array().is_some_and(|a| a.iter().any(|x| x == GRANT_AUDIENCE));
    if c["iss"] != GRANT_ISSUER || !aud_ok || c["exp"].as_i64().is_none_or(|exp| exp <= now) {
        return None;
    }
    let text = |k: &str| c[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let jti = text("jti").filter(|j| is_id(j, UPLOAD_ID_PREFIX))?;
    let storage_key =
        decrypt_storage_key(c["storage_key_enc"].as_str()?, &jti, secret).filter(|k| is_storage_key(k))?;
    Some(Verified {
        sub: text("sub")?,
        media_id: text("media_id").filter(|m| is_id(m, MEDIA_ID_PREFIX))?,
        purpose: text("purpose")?,
        max_bytes: positive(&c["max_bytes"], MAX_GRANT_BYTES)?,
        max_dim: positive(&c["max_dim"], u64::from(MAX_GRANT_DIMENSION))?,
        exp: c["exp"].as_i64()?,
        storage_key,
        jti,
    })
}

#[cfg(test)]
#[path = "media_grants_tests.rs"]
mod tests;

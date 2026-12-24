//! Django-compatible password hashes (`pbkdf2_sha256$iterations$salt$hash`).
//!
//! Hashing is CPU-bound (600,000 iterations, Django 4.2's default), so callers
//! run it on the blocking pool via [`check_async`] / [`make_async`].

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rand::Rng as _;
use sha2::Sha256;
use subtle::ConstantTimeEq;

/// Django 4.2 `PBKDF2PasswordHasher.iterations`.
pub const ITERATIONS: u32 = 600_000;
const SALT_CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

fn pbkdf2_sha256_b64(password: &str, salt: &str, iterations: u32) -> String {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt.as_bytes(), iterations, &mut out);
    STANDARD.encode(out)
}

fn pbkdf2_sha1_b64(password: &str, salt: &str, iterations: u32) -> String {
    let mut out = [0u8; 20];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password.as_bytes(), salt.as_bytes(), iterations, &mut out);
    STANDARD.encode(out)
}

/// Shortest new password accepted, in characters (the clients' rule).
pub const MIN_PASSWORD_CHARS: usize = 8;

/// Why a new password is refused, in DRF's words, or `None` when it is fine.
///
/// ```
/// use platform::password::new_password_problem;
/// assert_eq!(new_password_problem("short"), Some("Ensure this field has at least 8 characters.".to_owned()));
/// assert_eq!(new_password_problem("         "), Some("This field may not be blank.".to_owned()));
/// assert_eq!(new_password_problem(" pass word "), None);
/// ```
#[must_use]
pub fn new_password_problem(new: &str) -> Option<String> {
    if new.trim().is_empty() {
        return Some(crate::form::BLANK.to_owned());
    }
    (new.chars().count() < MIN_PASSWORD_CHARS)
        .then(|| format!("Ensure this field has at least {MIN_PASSWORD_CHARS} characters."))
}

/// Django `check_password(password, encoded)` for PBKDF2 hashes.
///
/// Unusable (`!...`), empty and unknown formats never match.
///
/// ```
/// let h = platform::password::make_with("secret", "abcdefghijklmnopqrstuv", 1000);
/// assert!(platform::password::check("secret", &h));
/// assert!(!platform::password::check("Secret", &h));
/// assert!(!platform::password::check("secret", "!unusable"));
/// ```
pub fn check(password: &str, encoded: &str) -> bool {
    let mut parts = encoded.splitn(4, '$');
    let (Some(algorithm), Some(iterations), Some(salt), Some(hash)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Ok(iterations) = iterations.parse::<u32>() else { return false };
    if iterations == 0 {
        return false;
    }
    let computed = match algorithm {
        "pbkdf2_sha256" => pbkdf2_sha256_b64(password, salt, iterations),
        "pbkdf2_sha1" => pbkdf2_sha1_b64(password, salt, iterations),
        other => {
            tracing::warn!(algorithm = other, "password hash format not supported in Rust");
            return false;
        }
    };
    computed.as_bytes().ct_eq(hash.as_bytes()).into()
}

/// Django `make_password(password)` with a fresh 22-character salt.
pub fn make(password: &str) -> String {
    let mut rng = rand::rng();
    let salt: String = (0..22).map(|_| SALT_CHARS[rng.random_range(0..SALT_CHARS.len())] as char).collect();
    make_with(password, &salt, ITERATIONS)
}

/// `make` with a chosen salt and iteration count (tests, migrations).
pub fn make_with(password: &str, salt: &str, iterations: u32) -> String {
    format!("pbkdf2_sha256${iterations}${salt}${}", pbkdf2_sha256_b64(password, salt, iterations))
}

/// [`check`] on the blocking pool.
pub async fn check_async(password: String, encoded: String) -> bool {
    tokio::task::spawn_blocking(move || check(&password, &encoded)).await.unwrap_or(false)
}

/// [`make`] on the blocking pool.
pub async fn make_async(password: String) -> anyhow::Result<String> {
    Ok(tokio::task::spawn_blocking(move || make(&password)).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_real_django_hashes() {
        // Django 4.2.7 PBKDF2PasswordHasher / PBKDF2SHA1PasswordHasher, 1000 iterations.
        let sha256 = "pbkdf2_sha256$1000$testsalt0123456789abcd$Eiepcgsk50cXbmS5tN0Kco59s7QVVncjMZ8UDyvJ+tM=";
        let sha1 = "pbkdf2_sha1$1000$testsalt0123456789abcd$c8RvwKPDaX0MREsx6RjWSJsRujQ=";
        assert!(check("mulearn-test", sha256));
        assert!(check("mulearn-test", sha1));
        assert!(!check("mulearn-tesT", sha256));
        assert_eq!(make_with("mulearn-test", "testsalt0123456789abcd", 1000), sha256);
    }

    #[test]
    fn malformed_hashes_never_match() {
        for bad in ["", "pbkdf2_sha256", "pbkdf2_sha256$x$s$h", "pbkdf2_sha256$0$s$h", "md5$$x", "argon2$a$b$c"] {
            assert!(!check("x", bad), "{bad}");
        }
    }

    #[test]
    fn make_uses_django_defaults() {
        let h = make_with("p", "s", ITERATIONS);
        assert!(h.starts_with("pbkdf2_sha256$600000$s$"));
    }
}

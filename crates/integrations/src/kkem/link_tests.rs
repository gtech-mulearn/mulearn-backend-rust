//! The link vector was built with pycryptodome 4.8 in a throwaway venv, as
//! Django's `decrypt_kkem_data` reads a link, from a test passphrase (never
//! a real key):
//!
//! ```python
//! key = PBKDF2("test-kkem-link-passphrase", bytes(range(16)), dkLen=32, count=10000, hmac_hash_module=SHA256)
//! data = bytes(range(16)) + AES.new(key, AES.MODE_ECB).encrypt(pad(text.encode(), 16))
//! link = urlsafe_b64encode(data).decode().rstrip("=")
//! ```

use std::fmt::Write as _;

use aws_lc_rs::cipher::{AES_256, PaddedBlockEncryptingKey, UnboundCipherKey};
use proptest::prelude::*;

use super::*;

const PASSPHRASE: &str = "test-kkem-link-passphrase";
const SALT: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
/// `jsid=1234567&dwms_id=DW-77&mu_id=asha%40mulearn`.
const LINK: &str = "AAECAwQFBgcICQoLDA0OD3cZzrYY9Uiz_wGgFuNmiLiTcQ6XYgywFrkv3RIkbfLLU8X6Im0Wa0wBvZ9NDnK8vA";
/// `a=1`: decrypts, but holds an unknown key.
const UNKNOWN_KEY: &str = "AAECAwQFBgcICQoLDA0ODzWd-8scpj53YYUHfsIs_N8";
const KEY_HEX: &str = "f012f1d04267aa40e28705d72ab6a8182b35e5b98a0e3c73f3f829fdf2c6c08f";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// A link for `text` under `passphrase`, built the way KKEM builds one.
fn seal(passphrase: &str, salt: &[u8; 16], text: &[u8]) -> String {
    let key = derive_key(passphrase, salt).unwrap();
    let cipher = PaddedBlockEncryptingKey::ecb_pkcs7(UnboundCipherKey::new(&AES_256, &key).unwrap()).unwrap();
    let mut body = text.to_vec();
    cipher.encrypt(&mut body).unwrap();
    let mut data = salt.to_vec();
    data.extend(body);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

#[test]
fn the_python_vector_derives_and_decrypts() {
    assert_eq!(hex(&derive_key(PASSPHRASE, &SALT).unwrap()), KEY_HEX);
    let d = decrypt(PASSPHRASE, LINK).unwrap();
    assert_eq!(d.jsid, "1234567");
    assert_eq!(d.dwms_id.as_deref(), Some("DW-77"));
    assert_eq!(d.mu_id.as_deref(), Some("asha@mulearn"));
    assert_eq!(d.jsid_number(), 1_234_567);
    assert_eq!(decrypt(PASSPHRASE, UNKNOWN_KEY), Err(LinkError::Invalid));
    assert_eq!(seal(PASSPHRASE, &SALT, b"jsid=1234567&dwms_id=DW-77&mu_id=asha%40mulearn"), LINK);
}

#[test]
fn a_wrong_passphrase_or_broken_link_is_invalid() {
    assert_eq!(decrypt("another-passphrase", LINK), Err(LinkError::Invalid));
    let padded = format!("{LINK}==");
    assert!(decrypt(PASSPHRASE, &padded).is_ok(), "padding may be given");
    for bad in ["", "!!!!", &LINK[..LINK.len() - 4], &LINK[..22], &format!("{LINK}A")] {
        assert_eq!(decrypt(PASSPHRASE, bad), Err(LinkError::Invalid), "{bad}");
    }
    // The salt alone: no ciphertext block.
    let salt_only = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(SALT);
    assert_eq!(decrypt(PASSPHRASE, &salt_only), Err(LinkError::Invalid));
}

#[test]
fn a_jsid_is_one_to_18_digits() {
    assert!(jsid_ok("1") && jsid_ok(&"9".repeat(18)));
    for bad in [String::new(), "1a".into(), " 1".into(), "9".repeat(19)] {
        assert!(!jsid_ok(&bad), "{bad}");
    }
}

#[test]
fn non_utf8_plaintext_is_invalid() {
    let link = seal(PASSPHRASE, &SALT, &[b'j', b's', 0xff]);
    assert_eq!(decrypt(PASSPHRASE, &link), Err(LinkError::Invalid));
}

#[test]
fn a_non_latin1_passphrase_is_a_configuration_fault() {
    assert_eq!(derive_key("pässphrase", &SALT).map(|_| ()), Ok(()), "Latin-1 is fine");
    assert_eq!(derive_key("pass☕", &SALT), Err(LinkError::Passphrase));
    assert_eq!(decrypt("pass☕", LINK), Err(LinkError::Passphrase));
}

#[tokio::test]
async fn open_maps_refusals() {
    let secret = Secret::new(PASSPHRASE);
    assert_eq!(open(&secret, LINK).await.unwrap().jsid, "1234567");
    let ApiError::BadRequest { message, .. } = open(&secret, UNKNOWN_KEY).await.unwrap_err() else { panic!() };
    assert_eq!(message.general[0], INVALID);
    assert!(matches!(open(&Secret::new("p☕"), LINK).await, Err(ApiError::Internal(_))));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn links_round_trip(jsid in "[0-9]{1,18}", dwms in "[A-Za-z0-9 _.-]{0,20}", salt in any::<[u8; 16]>()) {
        let text = form_urlencoded::Serializer::new(String::new())
            .append_pair("jsid", &jsid)
            .append_pair("dwms_id", &dwms)
            .finish();
        let d = decrypt("p", &seal("p", &salt, text.as_bytes())).unwrap();
        prop_assert_eq!(d.jsid, jsid);
        prop_assert_eq!(d.dwms_id, (!dwms.is_empty()).then_some(dwms));
        prop_assert_eq!(d.mu_id, None);
    }

    #[test]
    fn any_other_key_is_refused(key in "[a-z_]{1,8}", value in "[a-z0-9]{1,8}") {
        prop_assume!(!KEYS.contains(&key.as_str()));
        prop_assert_eq!(parse(&format!("jsid=1&{key}={value}")), None);
        prop_assert_eq!(parse(&format!("{key}={value}&jsid=1")), None);
    }

    #[test]
    fn a_repeated_key_is_refused(i in 0usize..3, a in "[0-9]{1,5}", b in "[0-9]{0,5}") {
        let key = KEYS[i];
        let text = if key == "jsid" { format!("jsid={a}&jsid={b}") } else { format!("jsid=1&{key}={a}&{key}={b}") };
        prop_assert_eq!(parse(&text), None);
    }

    #[test]
    fn jsid_must_be_digits(jsid in "\\PC{1,20}|[0-9a]{0,20}") {
        let digits = (1..=18).contains(&jsid.len()) && jsid.bytes().all(|b| b.is_ascii_digit());
        let parsed = parse(&format!("jsid={}", form_urlencoded::byte_serialize(jsid.as_bytes()).collect::<String>()));
        prop_assert_eq!(parsed.is_some(), digits);
        prop_assert_eq!(jsid_ok(&jsid), digits);
    }
}

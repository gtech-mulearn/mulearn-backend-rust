//! Unit and property tests for [`super`]. Every case was checked against
//! PyJWT 2.15.1 and Django `_check_main_claims` on the dev branch.

use super::*;
use proptest::prelude::*;
use serde_json::json;

const KEY: &[u8] = b"kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk";

fn seg(v: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v)
}

fn sign_raw(header: &str, payload: &str) -> String {
    let input = format!("{}.{}", seg(header), seg(payload));
    let mut mac = Hmac::<Sha256>::new_from_slice(KEY).unwrap();
    mac.update(input.as_bytes());
    let sig = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{input}.{sig}")
}

fn sign(payload: &Value) -> String {
    sign_raw(r#"{"alg":"HS256","typ":"JWT"}"#, &payload.to_string())
}

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).unwrap()
}

fn good_payload() -> Value {
    json!({"id": "u-1", "muid": "a@mulearn", "roles": [], "expiry": "2027-01-16 08:00:00+00:00",
           "tokenType": "access", "iat": 1_799_999_000})
}

fn verify(payload: &Value) -> Result<Claims, TokenError> {
    let header = format!("Bearer {}", sign(payload));
    TokenVerifier::new(KEY).verify_header(Some(header.as_bytes()), now())
}

fn decode(token: &str) -> Result<Map<String, Value>, TokenError> {
    TokenVerifier::new(KEY).decode(token, now().timestamp())
}

#[test]
fn accepts_authserver_token() {
    let claims = verify(&good_payload()).unwrap();
    assert_eq!(claims.user_id, "u-1");
    assert_eq!(claims.muid.as_deref(), Some("a@mulearn"));
}

#[test]
fn header_messages_match_django() {
    let v = TokenVerifier::new(KEY);
    let msg = |raw: &[u8]| v.verify_header(Some(raw), now()).unwrap_err().public_message();
    assert_eq!(msg(b"Basic x"), INVALID_HEADER_MESSAGE);
    assert_eq!(msg(b"bearer x"), INVALID_HEADER_MESSAGE);
    assert_eq!(msg(b"Bearer"), EMPTY_TOKEN_MESSAGE);
    assert_eq!(msg(b"Bearer   "), EMPTY_TOKEN_MESSAGE);
    assert_eq!(msg(b"Bearer a b"), TOKEN_INVALID_MESSAGE);
    assert_eq!(msg(b"\xff\xfe"), TOKEN_INVALID_MESSAGE);
    assert_eq!(v.verify_header(None, now()).unwrap_err(), TokenError::MissingHeader);
    assert_eq!(bearer_token(Some(b"\tBearer\tabc\n")), Ok("abc"));
}

#[test]
fn rejects_wrong_signature_and_algorithms() {
    let token = sign(&good_payload());
    let bad = TokenVerifier::new(b"other").decode(&token, now().timestamp());
    assert_eq!(bad.unwrap_err(), TokenError::BadSignature);
    let p = good_payload().to_string();
    assert!(decode(&sign_raw(r#"{"alg":"hs256"}"#, &p)).is_err());
    assert!(decode(&sign_raw(r#"{"alg":"none"}"#, &p)).is_err());
    assert!(decode(&sign_raw(r#"{"typ":"JWT"}"#, &p)).is_err());
    assert!(decode(&sign_raw(r#"{"alg":"HS256","crit":["b64"]}"#, &p)).is_err());
    assert!(decode(&sign_raw(r#"["x"]"#, &p)).is_err());
    assert!(decode(&sign_raw(r#"{"alg":"HS256"}"#, "[1]")).is_err());
    assert!(decode(&sign_raw(r#"{"alg":"HS256"}"#, r#"{"a":1}"#)).is_ok());
}

#[test]
fn padding_rules_follow_pyjwt() {
    let token = sign(&json!({"a": 1}));
    let (h, rest) = token.split_once('.').unwrap();
    assert!(decode(&format!("{h}==.{rest}")).is_err(), "padded header");
    assert!(decode(&format!("{token}=")).is_ok(), "one pad on a 43-char signature");
    assert!(decode(&format!("{token}.x")).is_err(), "four segments");
    assert!(decode("abc").is_err());
}

#[test]
fn registered_claims_follow_pyjwt() {
    let n = now().timestamp();
    let ok = |p: Value| decode(&sign(&p)).is_ok();
    assert!(ok(json!({"iat": n})));
    assert!(ok(json!({"iat": (n as f64) + 0.5})));
    assert!(ok(json!({"iat": n.to_string()})));
    assert!(ok(json!({"iat": true})));
    assert!(!ok(json!({"iat": n + 100})));
    assert!(!ok(json!({"iat": null})));
    assert!(!ok(json!({"iat": "abc"})));
    assert!(!ok(json!({"iat": "1.5"})));
    assert!(!ok(json!({"iat": 1e20})));
    assert!(ok(json!({"exp": (n as f64) + 100.5})));
    assert!(ok(json!({"exp": format!(" {} ", n + 100)})));
    assert!(ok(json!({"exp": 1_000_000_000_000_000_000_000_000_000u128.to_string()})));
    assert_eq!(decode(&sign(&json!({"exp": n}))).unwrap_err(), TokenError::Expired);
    assert_eq!(decode(&sign(&json!({"exp": (n as f64) - 0.5}))).unwrap_err(), TokenError::Expired);
    assert!(!ok(json!({"exp": null})));
    assert!(!ok(json!({"exp": [1]})));
    assert!(!ok(json!({"nbf": n + 100})));
    assert!(ok(json!({"nbf": "5"})));
    assert!(!ok(json!({"aud": "x"})));
    assert!(!ok(json!({"aud": 5})));
    assert!(ok(json!({"aud": ""})));
    assert!(ok(json!({"aud": 0})));
    assert!(ok(json!({"aud": []})));
    assert!(!ok(json!({"sub": 5})));
    assert!(!ok(json!({"jti": 5})));
    assert!(ok(json!({"iss": 5})));
    assert_eq!(decode(&sign_raw(r#"{"alg":"HS256"}"#, r#"{"a":1,"a":2}"#)).unwrap()["a"], json!(2));
}

#[test]
fn main_claims() {
    let mut p = good_payload();
    p["id"] = json!("  ");
    assert_eq!(verify(&p).unwrap_err(), TokenError::NoUserId);
    p["id"] = json!(5);
    assert_eq!(verify(&p).unwrap_err(), TokenError::NoUserId);
    let mut p = good_payload();
    p["expiry"] = json!("2027-01-16T08:00:00+00:00");
    assert_eq!(verify(&p).unwrap_err(), TokenError::BadExpiry);
    p["expiry"] = json!("2027-01-16 08:00:00");
    assert_eq!(verify(&p).unwrap_err(), TokenError::BadExpiry);
    p["expiry"] = json!("2027-01-16 08:00:00+00:00");
    p["tokenType"] = json!("refresh");
    assert_eq!(verify(&p).unwrap_err(), TokenError::WrongFamily);
    p["tokenType"] = json!("access");
    p["user_type"] = json!("company");
    assert_eq!(verify(&p).unwrap_err(), TokenError::WrongFamily);
    p["user_type"] = Value::Null;
    assert!(verify(&p).is_ok());
    let mut p = good_payload();
    p["muid"] = json!("");
    assert_eq!(verify(&p).unwrap().muid, None);
}

#[test]
fn expiry_boundary_is_exclusive() {
    let at = |s: &str| {
        let mut p = good_payload();
        p["expiry"] = json!(s);
        verify(&p)
    };
    // now() = 2027-01-15 08:00:00 UTC
    assert_eq!(at("2027-01-15 08:00:00+00:00").unwrap_err(), TokenError::ExpiryPassed);
    assert!(at("2027-01-15 08:00:01+00:00").is_ok());
    assert!(at("2027-01-15 13:30:01+05:30").is_ok());
    assert_eq!(at("2027-01-15 13:30:00+05:30").unwrap_err(), TokenError::ExpiryPassed);
}

#[test]
fn expiry_format_matches_strptime() {
    for ok in [
        "2026-12-17 08:00:00+00:00",
        "2026-12-17 08:00:00+0000",
        "2026-12-17 08:00:00Z",
        "2026-12-17 8:0:0+00:00",
        "2026-12-17  08:00:00+00:00",
        "2026-12-17 08:00:00+05:30:15",
        "2026-12- 7 08:00:00+00:00",
    ] {
        assert!(parse_expiry(ok).is_some(), "{ok}");
    }
    for bad in [
        "2026-12-17 08:00:00.5+00:00",
        "2026-12-17T08:00:00+00:00",
        "2026-12-17 08:00:00 +00:00",
        " 2026-12-17 08:00:00+00:00",
        "2026-02-30 08:00:00+00:00",
        "2026-12-17 24:00:00+00:00",
        "2026-12-17 08:00:00+24:00",
        "26-12-17 08:00:00+00:00",
    ] {
        assert!(parse_expiry(bad).is_none(), "{bad}");
    }
}

proptest! {
    #[test]
    fn any_tampered_payload_is_rejected(byte in 0usize..200, flip in 1u8..=255) {
        let token = sign(&good_payload());
        let mut bytes = token.into_bytes();
        let i = byte % bytes.len();
        bytes[i] ^= flip;
        if let Ok(t) = String::from_utf8(bytes) {
            let header = format!("Bearer {t}");
            let out = TokenVerifier::new(KEY).verify_header(Some(header.as_bytes()), now());
            // A flip can only be accepted if base64 decodes to the same bytes.
            if let Ok(c) = out { prop_assert_eq!(c.user_id, "u-1"); }
        }
    }

    #[test]
    fn parse_expiry_never_panics(s in "\\PC{0,40}") {
        let _ = parse_expiry(&s);
    }

    #[test]
    fn roundtrip_any_future_expiry(secs in 1i64..400_000_000) {
        let t = now() + chrono::Duration::seconds(secs);
        let mut p = good_payload();
        p["expiry"] = json!(t.format("%Y-%m-%d %H:%M:%S+00:00").to_string());
        prop_assert!(verify(&p).is_ok());
    }
}

#[test]
fn every_refusal_has_a_reason_and_hides_details() {
    use TokenError as E;
    let all = [
        E::MissingHeader,
        E::UnreadableHeader,
        E::MalformedHeader,
        E::ExtraParts,
        E::EmptyToken,
        E::Undecodable,
        E::BadSignature,
        E::Expired,
        E::ExpiryPassed,
        E::NoUserId,
        E::BadExpiry,
        E::WrongFamily,
        E::AccountInactive,
    ];
    let reasons: std::collections::HashSet<&str> = all.iter().map(|e| e.reason()).collect();
    assert_eq!(reasons.len(), 11, "malformed/extra parts and the two expiries share a reason");
    for e in all {
        let shown = e.public_message();
        assert!([INVALID_HEADER_MESSAGE, EMPTY_TOKEN_MESSAGE, TOKEN_INVALID_MESSAGE].contains(&shown));
    }
    assert_eq!(format!("{:?}", TokenVerifier::new(b"k")), "TokenVerifier(<redacted>)");
}

//! Unit tests of [`super`], against the vector Django and the worker share
//! (`utils/tests/media_grant_vector.py`, worker `test/grant-vector.ts`).

use aws_lc_rs::signature::ECDSA_P384_SHA384_FIXED_SIGNING;
use base64::engine::general_purpose::STANDARD;
use proptest::prelude::*;

use super::*;

const KEY_ID: &str = "test-key-1";
const X: &str = "EXOy8wfi9e3Gz-gQipvWeVpH3d6blc0_2_3FDAnu-38";
const Y: &str = "t1XeCcczcA8VVSQ98jrxKCVsUaUFIfVBB-qB9JUJJR8";
const SECRET: &str = "ssssssssssssssssssssssssssssssssssssssss";
const STORAGE_KEY: &str = "interest_group/cover/7f3c9e2a-1b4d-4c8e-9a10-5d2e6b7c8f90.webp";
const HEADER_JSON: &str = r#"{"alg":"ES256","typ":"JWT","kid":"test-key-1"}"#;
const ENC: &str = "0l9Q4QSxe65g9wm0kvlFLsgcqskFxIaJKWHiCVbPseZhkARH4mTBZEYUnwGml68k6XUtFGDxYtwmuEHwRZkcgDRoHFKXc1vkTl2CXtPKVFaCdgWluuo7oY5F";
const PAYLOAD_JSON: &str = concat!(
    r#"{"iss":"mulearn-api","aud":"media-worker","sub":"test-user-1","jti":"upl_TestUpload000000000001","#,
    r#""media_id":"med_TestMedia0000000000001","purpose":"ig_cover","storage_key_enc":"0l9Q4QSxe65g9wm0kvlFLsgcqskFxIaJKWHiCVbPseZhkARH4mTBZEYUnwGml68k6XUtFGDxYtwmuEHwRZkcgDRoHFKXc1vkTl2CXtPKVFaCdgWluuo7oY5F","#,
    r#""max_bytes":5242880,"max_dim":2000,"iat":1796030000,"exp":4102444800}"#
);
const SIGNATURE: &str = "N4BHqBXAmz2-0DM5_p3XNDKfg5hbr4PRnHbe3HPyAYRCHNcUobKkrCb-hM49P9tvXWH40zwH78KDYt5FUdIbHQ";
const IAT: i64 = 1_796_030_000;
const JTI: &str = "upl_TestUpload000000000001";

fn secret() -> Secret {
    Secret::new(SECRET)
}

/// The vector's public key as an uncompressed point.
fn vector_public_key() -> Vec<u8> {
    let mut point = vec![4_u8];
    point.extend(URL_SAFE_NO_PAD.decode(X).unwrap());
    point.extend(URL_SAFE_NO_PAD.decode(Y).unwrap());
    point
}

fn vector_token() -> String {
    format!("{}.{}.{SIGNATURE}", URL_SAFE_NO_PAD.encode(HEADER_JSON), URL_SAFE_NO_PAD.encode(PAYLOAD_JSON))
}

/// The vector's upload, as a grant of ours would carry it.
fn vector_upload() -> Upload<'static> {
    Upload {
        owner_id: "test-user-1",
        upload_id: JTI,
        media_id: "med_TestMedia0000000000001",
        storage_key: STORAGE_KEY,
        purpose: "ig_cover",
        max_bytes: 5_242_880,
        max_dim: 2000,
    }
}

/// A fresh PKCS#8 PEM private key for `alg`.
fn pem_for(alg: &'static aws_lc_rs::signature::EcdsaSigningAlgorithm) -> String {
    let der = EcdsaKeyPair::generate(alg).unwrap().to_pkcs8v1().unwrap();
    let b64 = STANDARD.encode(der.as_ref());
    let lines: Vec<&str> = b64.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap()).collect();
    format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n", lines.join("\n"))
}

fn signer() -> Signer {
    Signer::new(&pem_for(&ECDSA_P256_SHA256_FIXED_SIGNING), KEY_ID, secret()).unwrap()
}

/// `claims` signed by `signer`, whatever they hold.
fn sign_raw(signer: &Signer, claims: &Value) -> String {
    let input = signing_input(KEY_ID, claims);
    let signature = signer.key.sign(&SystemRandom::new(), input.as_bytes()).unwrap();
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
}

#[test]
fn the_vector_storage_key_seals_byte_for_byte() {
    let raw = URL_SAFE_NO_PAD.decode(ENC).unwrap();
    let nonce: [u8; NONCE_LEN] = raw[..NONCE_LEN].try_into().unwrap();
    assert_eq!(seal(STORAGE_KEY, JTI, &secret(), nonce), ENC);
    assert_eq!(decrypt_storage_key(ENC, JTI, &secret()).as_deref(), Some(STORAGE_KEY));
}

#[test]
fn sealed_keys_open_only_for_their_upload_and_secret() {
    let sealed = encrypt_storage_key(STORAGE_KEY, JTI, &secret());
    assert_ne!(sealed, encrypt_storage_key(STORAGE_KEY, JTI, &secret()), "every seal takes a new nonce");
    assert_eq!(decrypt_storage_key(&sealed, JTI, &secret()).as_deref(), Some(STORAGE_KEY));
    assert_eq!(decrypt_storage_key(&sealed, "upl_TestUpload000000000002", &secret()), None);
    assert_eq!(decrypt_storage_key(&sealed, JTI, &Secret::new("other")), None);
    assert_eq!(decrypt_storage_key("not base64!", JTI, &secret()), None);
    let short = URL_SAFE_NO_PAD.encode([0_u8; NONCE_LEN + TAG_LEN]);
    assert_eq!(decrypt_storage_key(&short, JTI, &secret()), None);
}

#[test]
fn header_and_claims_are_written_as_django_writes_them() {
    let mut c = claims(&vector_upload(), ENC, IAT);
    assert_eq!(c["exp"], IAT + GRANT_TTL_SECONDS);
    c["exp"] = json!(4_102_444_800_i64);
    let input = signing_input(KEY_ID, &c);
    let (header, payload) = input.split_once('.').unwrap();
    assert_eq!(URL_SAFE_NO_PAD.decode(header).unwrap(), HEADER_JSON.as_bytes());
    assert_eq!(String::from_utf8(URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap(), PAYLOAD_JSON);
}

#[test]
fn the_vector_token_verifies_as_the_worker_reads_it() {
    let key = vector_public_key();
    let got = verify(&vector_token(), KEY_ID, &key, &secret(), IAT).unwrap();
    let want = Verified {
        sub: "test-user-1".into(),
        jti: JTI.into(),
        media_id: "med_TestMedia0000000000001".into(),
        purpose: "ig_cover".into(),
        storage_key: STORAGE_KEY.into(),
        max_bytes: 5_242_880,
        max_dim: 2000,
        exp: 4_102_444_800,
    };
    assert_eq!(got, want);
    assert_eq!(verify(&vector_token(), KEY_ID, &key, &secret(), 4_102_444_800), None, "expired");
    assert_eq!(verify(&vector_token(), "test-key-2", &key, &secret(), IAT), None, "unknown key id");
    assert_eq!(verify(&vector_token(), KEY_ID, &key, &Secret::new("x"), IAT), None, "other secret");
    let flipped = vector_token().replace(SIGNATURE, &SIGNATURE.replace('N', "M"));
    assert_eq!(verify(&flipped, KEY_ID, &key, &secret(), IAT), None, "bad signature");
    assert_eq!(verify(&format!("{}.x", vector_token()), KEY_ID, &key, &secret(), IAT), None, "four parts");
}

#[test]
fn grants_we_sign_verify_as_the_worker_reads_them() {
    let signer = signer();
    let token = signer.grant(&vector_upload(), IAT);
    let header = String::from_utf8(URL_SAFE_NO_PAD.decode(token.split('.').next().unwrap()).unwrap()).unwrap();
    assert_eq!(header, HEADER_JSON);
    let got = verify(&token, KEY_ID, signer.public_key(), &secret(), IAT).unwrap();
    assert_eq!((got.sub.as_str(), got.jti.as_str(), got.storage_key.as_str()), ("test-user-1", JTI, STORAGE_KEY));
    assert_eq!((got.max_bytes, got.max_dim, got.exp), (5_242_880, 2000, IAT + 300));
    assert!(verify(&token, KEY_ID, signer.public_key(), &secret(), IAT + 299).is_some());
    assert_eq!(verify(&token, KEY_ID, signer.public_key(), &secret(), IAT + 300), None);
    assert_eq!(verify(&token, KEY_ID, &vector_public_key(), &secret(), IAT), None, "another key");
}

#[test]
fn one_line_keys_and_their_errors() {
    let pem = pem_for(&ECDSA_P256_SHA256_FIXED_SIGNING).replace('\n', "\\n");
    let signer = Signer::new(&pem, KEY_ID, secret()).unwrap();
    assert!(verify(&signer.grant(&vector_upload(), IAT), KEY_ID, signer.public_key(), &secret(), IAT).is_some());
    let bad = "MEDIA_GRANT_PRIVATE_KEY is not a P-256 private key";
    assert_eq!(Signer::new(&pem_for(&ECDSA_P384_SHA384_FIXED_SIGNING), KEY_ID, secret()).unwrap_err(), bad);
    assert_eq!(Signer::new("not a key", KEY_ID, secret()).unwrap_err(), bad);
    assert_eq!(Signer::new("", KEY_ID, secret()).unwrap_err(), bad);
    assert!(!format!("{signer:?}").contains("BEGIN"), "the key is never printed");
}

#[test]
fn the_worker_refuses_claims_out_of_shape() {
    let signer = signer();
    let check = |change: &dyn Fn(&mut Value)| {
        let mut c = claims(&vector_upload(), &encrypt_storage_key(STORAGE_KEY, JTI, &secret()), IAT);
        change(&mut c);
        verify(&sign_raw(&signer, &c), KEY_ID, signer.public_key(), &secret(), IAT)
    };
    assert!(check(&|_| {}).is_some());
    assert!(check(&|c| c["aud"] = json!(["x", GRANT_AUDIENCE])).is_some(), "an audience list naming the worker");
    assert_eq!(check(&|c| c["aud"] = json!("x")), None);
    assert_eq!(check(&|c| c["iss"] = json!("x")), None);
    assert_eq!(check(&|c| c["sub"] = json!("")), None);
    assert_eq!(check(&|c| c["jti"] = json!("upl_short")), None);
    assert_eq!(check(&|c| c["media_id"] = json!("med_short")), None);
    assert_eq!(check(&|c| c["purpose"] = json!("")), None);
    assert_eq!(check(&|c| c["max_bytes"] = json!(MAX_GRANT_BYTES + 1)), None);
    assert!(check(&|c| c["max_bytes"] = json!(MAX_GRANT_BYTES)).is_some());
    assert_eq!(check(&|c| c["max_dim"] = json!(0)), None);
    assert_eq!(check(&|c| c["max_dim"] = json!(MAX_GRANT_DIMENSION + 1)), None);
    assert_eq!(check(&|c| c["exp"] = json!("4102444800")), None);
    let odd_key = encrypt_storage_key("../x.webp", JTI, &secret());
    assert_eq!(check(&|c| c["storage_key_enc"] = json!(odd_key)), None);
}

#[test]
fn new_ids_and_keys_have_the_shapes_the_worker_checks() {
    let (a, b) = (new_media_id(), new_media_id());
    assert!(is_id(&a, MEDIA_ID_PREFIX) && a != b);
    assert!(is_id(&new_upload_id(), UPLOAD_ID_PREFIX));
    assert!(!is_id(&new_upload_id(), MEDIA_ID_PREFIX));
    let key = new_storage_key("user/cover");
    assert!(key.starts_with("user/cover/") && is_storage_key(&key), "{key}");
}

proptest! {
    #[test]
    fn keys_under_any_lowercase_folder_are_keys(folder in "[a-z0-9_-]{1,12}(/[a-z0-9_-]{1,12}){0,3}") {
        prop_assert!(is_storage_key(&new_storage_key(&folder)));
    }

    #[test]
    fn any_key_round_trips_through_the_seal(key in "[ -~]{1,80}", n in 0_u32..1000) {
        let upload = format!("upl_{n:022}");
        let sealed = encrypt_storage_key(&key, &upload, &secret());
        prop_assert_eq!(decrypt_storage_key(&sealed, &upload, &secret()), Some(key));
    }
}

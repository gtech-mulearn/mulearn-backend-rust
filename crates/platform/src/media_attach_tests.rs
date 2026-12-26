//! Unit tests of [`super`]: slot values and the checks on new images.

use serde_json::json;

use super::*;

const ID: &str = "med_lm2WnBuLafi7hcm0OZW6Qt";
const LIST: Purpose = Purpose { name: "gallery", folder: "g", max_count: 2, ..IG_COVER };

fn asset(purpose: &str, owner: &str, status: &str, expires: Option<NaiveDateTime>) -> Asset {
    Asset {
        id: ID.into(),
        purpose: purpose.into(),
        owner_id: Some(owner.into()),
        status: status.into(),
        expires_at: expires,
    }
}

#[test]
fn list_slots_take_lists_up_to_their_size() {
    let other = "med_AAAAAAAAAAAAAAAAAAAAAA";
    assert_eq!(parse_media_ids(&json!([ID, other]), &LIST), Ok(vec![ID.to_owned(), other.to_owned()]));
    assert_eq!(parse_media_ids(&json!([]), &LIST), Ok(vec![]));
    assert_eq!(parse_media_ids(&json!(ID), &LIST), Err("Expected a list of media ids for gallery".into()));
    assert_eq!(parse_media_ids(&json!([ID, other, ID]), &LIST), Err("At most 2 image(s) allowed for gallery".into()));
    assert_eq!(parse_media_ids(&json!([ID, ID]), &LIST), Err("The same image is listed twice".into()));
    assert_eq!(parse_media_ids(&json!([ID, 5]), &LIST), Err("Invalid media id".into()));
    assert_eq!(parse_media_ids(&json!([ID]), &IG_ICON), Err("Invalid media id".into()), "a single slot takes no list");
}

#[test]
fn new_images_must_be_the_callers_finished_uploads() {
    let now = now_micros();
    let later = now + chrono::Duration::hours(1);
    let check = |a: Option<&Asset>| refusal(a, &IG_COVER, "u-1", now);
    assert_eq!(check(None), Some("Image not found. Please upload it again"));
    assert_eq!(check(Some(&asset("ig_icon", "u-1", "READY", None))), Some("Image not found. Please upload it again"));
    assert_eq!(check(Some(&asset("ig_cover", "u-2", "READY", None))), Some("This image was uploaded by another user"));
    assert_eq!(check(Some(&asset("ig_cover", "u-1", "PENDING", None))), Some("This image has not finished uploading"));
    assert_eq!(
        check(Some(&asset("ig_cover", "u-1", "ATTACHED", None))),
        Some("This image is already used elsewhere. Please upload it again")
    );
    let expired = Some("This upload has expired. Please upload the image again");
    assert_eq!(check(Some(&asset("ig_cover", "u-1", "READY", Some(now)))), expired);
    assert_eq!(check(Some(&asset("ig_cover", "u-1", "DELETING", None))), expired);
    assert_eq!(check(Some(&asset("ig_cover", "u-1", "READY", Some(later)))), None);
    assert_eq!(check(Some(&asset("ig_cover", "u-1", "READY", None))), None);
}

#[test]
fn the_purpose_table_matches_django_and_adr_0015() {
    let row =
        |p: &Purpose| (p.name, p.folder, p.target_type, p.role, p.max_count, p.max_bytes, p.max_dimension, p.rule);
    assert_eq!(
        row(&IG_COVER),
        ("ig_cover", "interest_group/cover", "interest_group", "cover", 1, 5_242_880, 2000, UploadRule::IgImage)
    );
    assert_eq!(
        row(&IG_ICON),
        ("ig_icon", "interest_group/icon", "interest_group", "icon", 1, 5_242_880, 512, UploadRule::IgImage)
    );
    assert_eq!(row(&USER_COVER), ("user_cover", "user/cover", "user", "cover", 1, 5_242_880, 2000, UploadRule::Owner));
    assert_eq!(purpose("ig_icon"), Some(&IG_ICON));
    assert_eq!(purpose(""), None);
}

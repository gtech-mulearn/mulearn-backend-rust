//! Tests of the picture store and uploads.

use super::*;

#[tokio::test]
async fn only_existing_safe_files_get_urls() {
    let dir = std::env::temp_dir().join(format!("mulearn-media-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("user/profile")).unwrap();
    std::fs::write(dir.join("user/profile/u1.png"), b"x").unwrap();
    let m = MediaStore::new(&dir, "http://b");
    let got = m.urls(Picture::Profile, vec!["u1".into(), "u2".into(), "../u1".into()]).await;
    assert_eq!(got, vec![Some("http://b/muback-media/user/profile/u1.png".into()), None, None]);
    assert_eq!(m.url_if_exists(Picture::Cover, "u1").await, None);
    assert_eq!(m.profile_and_cover("u1").await, (Some("http://b/muback-media/user/profile/u1.png".into()), None));
    std::fs::remove_dir_all(dir).unwrap();
}

async fn sent(body: &'static str) -> Option<Upload> {
    use axum::extract::FromRequest;
    let req = axum::http::Request::builder()
        .header("content-type", "multipart/form-data; boundary=B")
        .body(axum::body::Body::from(body.replace('\n', "\r\n")))
        .unwrap();
    uploaded_file(axum::extract::Multipart::from_request(req, &()).await, "image").await
}

#[tokio::test]
async fn the_last_named_file_is_the_upload() {
    use axum::extract::FromRequest;
    let two = "--B\nContent-Disposition: form-data; name=\"image\"; filename=\"a.png\"\nContent-Type: image/png\n\nfirst\n\
               --B\nContent-Disposition: form-data; name=\"image\"; filename=\"b.gif\"\nContent-Type: image/gif\n\nsecond\n--B--\n";
    let got = sent(two).await.unwrap();
    assert_eq!((got.content_type.as_str(), &got.bytes[..]), ("image/gif", &b"second"[..]));
    let text = "--B\nContent-Disposition: form-data; name=\"image\"\n\nnot a file\n--B--\n";
    assert!(sent(text).await.is_none(), "a plain field is not a file");
    let other = "--B\nContent-Disposition: form-data; name=\"cover\"; filename=\"a.png\"\n\nx\n--B--\n";
    assert!(sent(other).await.is_none());
    assert!(sent("garbage").await.is_none());
    let rejected = axum::http::Request::builder().body(axum::body::Body::empty()).unwrap();
    assert!(uploaded_file(axum::extract::Multipart::from_request(rejected, &()).await, "image").await.is_none());
}

#[tokio::test]
async fn pictures_are_replaced_whole_and_removed_once() {
    let dir = std::env::temp_dir().join(format!("mulearn-media-put-{}", std::process::id()));
    let m = MediaStore::new(&dir, "http://b");
    m.replace(Picture::ImpactProject, "p1", b"one").await.unwrap();
    m.replace(Picture::ImpactProject, "p1", b"two").await.unwrap();
    let folder = dir.join("impact_project/image");
    assert_eq!(std::fs::read(folder.join("p1.png")).unwrap(), b"two");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "no temporary file is left");
    let refused = m.replace(Picture::ImpactProject, "../p1", b"x").await.unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
    assert!(m.remove(Picture::ImpactProject, "p1").await.unwrap());
    assert!(!m.remove(Picture::ImpactProject, "p1").await.unwrap());
    assert!(!m.remove(Picture::ImpactProject, "../p1").await.unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_failed_write_keeps_the_old_picture() {
    let dir = std::env::temp_dir().join(format!("mulearn-media-fail-{}", std::process::id()));
    let m = MediaStore::new(&dir, "http://b");
    m.replace(Picture::Cover, "u1", b"old").await.unwrap();
    // A folder where the picture should be: the rename fails.
    std::fs::create_dir_all(dir.join("user/cover/u2.png/x")).unwrap();
    assert!(m.replace(Picture::Cover, "u2", b"new").await.is_err());
    let names: Vec<_> = std::fs::read_dir(dir.join("user/cover")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names.len(), 2, "only u1.png and the u2.png folder: {names:?}");
    assert_eq!(std::fs::read(dir.join("user/cover/u1.png")).unwrap(), b"old");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn listing_keeps_only_png_files_with_safe_ids() {
    let dir = std::env::temp_dir().join(format!("mulearn-media-list-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("user/profile")).unwrap();
    for name in ["a1.png", "b-2.png", "c3.jpg", "bad id.png", ".png"] {
        std::fs::write(dir.join("user/profile").join(name), b"x").unwrap();
    }
    let m = MediaStore::new(&dir, "http://b");
    let mut got: Vec<_> = m.list_ids(Picture::Profile).unwrap().into_iter().collect();
    got.sort();
    assert_eq!(got, vec![Box::from("a1"), Box::from("b-2")]);
    assert!(m.list_ids(Picture::Cover).unwrap().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_hidden_picture_leaves_its_url_and_is_kept_out_of_sight() {
    let dir = std::env::temp_dir().join(format!("mulearn-media-hide-{}", std::process::id()));
    let m = MediaStore::new(&dir, "http://b");
    m.replace(Picture::Profile, "u1", b"me").await.unwrap();
    assert!(m.hide(Picture::Profile, "u1").await.unwrap());
    assert_eq!(m.url_if_exists(Picture::Profile, "u1").await, None);
    let kept: Vec<_> = std::fs::read_dir(dir.join("hidden/user/profile")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(kept.len(), 1);
    let name = kept[0].file_name().unwrap().to_str().unwrap().to_owned();
    assert!(
        name.strip_prefix("u1.").and_then(|n| n.strip_suffix(".png")).is_some_and(|token| token.len() == 32),
        "{name}"
    );
    assert_eq!(std::fs::read(&kept[0]).unwrap(), b"me");
    assert!(!m.hide(Picture::Profile, "u1").await.unwrap(), "nothing left to hide");
    assert!(!m.hide(Picture::Cover, "u1").await.unwrap());
    assert!(!m.hide(Picture::Profile, "../u1").await.unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

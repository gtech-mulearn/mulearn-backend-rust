//! Chapter uploads (#43): the target and the caller's right to it, the
//! file checks and the per-account quota (W4-MUC-3).

use comics::files::{QUOTA_FILES, QUOTA_REACHED, Uploads};
use platform::media::{Format, MediaStore};
use serde_json::json;

use super::Cast;
use super::chapters::{ROLES, crew, missing};
use super::comic_reads::{denied, refused_token};
use crate::common::{PNG, SECRET};

const PATH: &str = "chapters/upload-url/";
const NOT_ALLOWED: &str = "You do not have permission to upload comic files.";

/// The comic files of the test's media root, as the app keeps them.
pub(super) fn store(c: &Cast) -> Uploads {
    Uploads::new(c.t.media.clone(), MediaStore::new(c.t.media.clone(), "http://media.test"), SECRET.as_bytes())
}

/// `n` PNG files uploaded by the `who`-th account, written directly: their keys.
pub(super) async fn files(c: &Cast, who: usize, n: usize) -> Vec<String> {
    let u = store(c);
    let mut keys = Vec::with_capacity(n);
    for _ in 0..n {
        let key = u.new_key(c.id(who), Format::Png).unwrap();
        u.write(&key, PNG).await.unwrap();
        keys.push(key.as_str().to_owned());
    }
    keys
}

/// An upload of `data` as `file`, with these text fields.
async fn send(c: &Cast, who: Option<usize>, fields: &[(&str, &str)], data: Option<&[u8]>) -> crate::common::Res {
    let mut parts: Vec<super::Part<'_>> = fields.iter().map(|(k, v)| (*k, None, v.as_bytes())).collect();
    if let Some(data) = data {
        parts.push(("file", Some(("page.png", "image/png")), data));
    }
    c.parts("POST", PATH, who, &parts).await
}

#[tokio::test]
async fn uploads_need_a_comic_the_caller_edits() {
    let Some(c) = Cast::start(&[], ROLES).await else { return };
    let comic = crew(&c, "published").await;
    let chapter = c.chapter(&comic, 0, "1.00", "draft").await;
    let other = c.comic(0, "published").await;
    let archived = c.chapter(&comic, 0, "2.00", "archived").await;
    refused_token(&send(&c, None, &[("comic_id", &comic)], Some(PNG)).await);
    send(&c, Some(1), &[], Some(PNG)).await.assert_bad("chapter_id or comic_id is required.");
    missing(&send(&c, Some(1), &[("chapter_id", "nope")], Some(PNG)).await, "Chapter not found.");
    missing(&send(&c, Some(1), &[("comic_id", "nope")], Some(PNG)).await, "Comic not found.");
    let wrong = send(&c, Some(1), &[("chapter_id", &chapter), ("comic_id", &other)], Some(PNG)).await;
    wrong.assert_bad("The chapter does not belong to that comic.");
    send(&c, Some(1), &[("chapter_id", &archived)], Some(PNG)).await.assert_bad("Archived chapters cannot be edited.");
    for who in [2, 3] {
        denied(&send(&c, Some(who), &[("comic_id", &comic)], Some(PNG)).await, NOT_ALLOWED);
        denied(&send(&c, Some(who), &[("chapter_id", &chapter)], Some(PNG)).await, NOT_ALLOWED);
    }
    for (who, field, target) in [(0, "comic_id", &comic), (1, "chapter_id", &chapter), (4, "comic_id", &other)] {
        let res = send(&c, Some(who), &[(field, target)], Some(PNG)).await;
        assert_eq!(res.general(), Some("File uploaded successfully."));
        let key = res.ok()["image_key"].as_str().unwrap().to_owned();
        assert!(key.starts_with("comics/chapters/") && key.rsplit_once('.').is_some_and(|(_, e)| e == "png"), "{key}");
        assert_eq!(res.ok()["upload_url"], json!(format!("http://media.test/muback-media/{key}")));
        assert_eq!(tokio::fs::read(c.t.media.join(&key)).await.unwrap(), PNG);
        assert!(
            store(&c).owns(c.id(who), &platform::media::Key::parse(platform::media::Purpose::ComicPage, &key).unwrap())
        );
    }
    run_deleted(&c, &comic).await;
    missing(&send(&c, Some(0), &[("chapter_id", &chapter)], Some(PNG)).await, "Chapter not found.");
    missing(&send(&c, Some(0), &[("comic_id", &comic)], Some(PNG)).await, "Comic not found.");
    c.finish().await;
}

/// Soft-deletes `comic`.
async fn run_deleted(c: &Cast, comic: &str) {
    super::comic_reads::run(c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[comic]).await;
}

#[tokio::test]
async fn uploads_check_the_file() {
    let Some(c) = Cast::start(&[], ROLES).await else { return };
    let comic = crew(&c, "published").await;
    let to = [("comic_id", comic.as_str())];
    send(&c, Some(1), &to, None).await.assert_bad("No file provided.");
    send(&c, Some(1), &to, Some(b"")).await.assert_bad("The file is empty.");
    let unsupported = "Unsupported file type. Only images (JPEG, PNG, WebP, GIF) and PDFs are allowed.";
    send(&c, Some(1), &to, Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>")).await.assert_bad(unsupported);
    let mut image = PNG.to_vec();
    image.resize(platform::media::MAX_IMAGE + 1, 0);
    send(&c, Some(1), &to, Some(&image)).await.assert_bad("Image file must be under 5 MB.");
    let mut pdf = b"%PDF-1.7\n".to_vec();
    pdf.resize(platform::media::MAX_PDF + 1, b' ');
    send(&c, Some(1), &to, Some(&pdf)).await.assert_bad("File must be under 20 MB.");
    pdf.truncate(1024);
    let res = send(&c, Some(1), &to, Some(&pdf)).await;
    assert!(res.ok()["image_key"].as_str().unwrap().rsplit_once('.').is_some_and(|(_, e)| e == "pdf"), "{}", res.json);
    c.finish().await;
}

#[tokio::test]
async fn a_full_account_cannot_upload() {
    let Some(c) = Cast::start(&[], ROLES).await else { return };
    let comic = crew(&c, "published").await;
    let to = [("comic_id", comic.as_str())];
    files(&c, 1, QUOTA_FILES - 1).await;
    send(&c, Some(1), &to, Some(PNG)).await.ok();
    send(&c, Some(1), &to, Some(PNG)).await.assert_bad(QUOTA_REACHED);
    send(&c, Some(0), &to, Some(PNG)).await.ok();
    c.finish().await;
}

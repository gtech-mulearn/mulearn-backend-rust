//! Tests of keyed saves, replaces and deletes (W4-EVT-22, W4-MED-1,
//! W4-MUC-3, W4-PRJ-12).

use std::path::{Path, PathBuf};

use super::*;
use crate::media::{MAX_IMAGE, MAX_PDF};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// A fresh media root, removed on drop.
struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("mulearn-media-keys-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn store(&self) -> MediaStore {
        MediaStore::new(&self.0, "http://media.test")
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|d| d.map(|e| e.unwrap().file_name().into_string().unwrap()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn checks_run_in_order() {
    let pdf = b"%PDF-1.7 ...";
    assert_eq!(check(Purpose::ComicPage, pdf).unwrap(), Format::Pdf);
    assert!(matches!(check(Purpose::ProjectImage, pdf), Err(SaveError::NotAccepted)));
    assert!(matches!(check(Purpose::MediaPoster, b"<svg xmlns="), Err(SaveError::NotAccepted)));
    let mut big_pdf = pdf.to_vec();
    big_pdf.resize(MAX_PDF, 0);
    assert_eq!(check(Purpose::ComicPage, &big_pdf).unwrap(), Format::Pdf, "exactly the cap is fine");
    big_pdf.push(0);
    assert!(matches!(check(Purpose::ComicPage, &big_pdf), Err(SaveError::TooLarge { max: MAX_PDF })));
    let mut big_png = PNG.to_vec();
    big_png.resize(MAX_IMAGE, 0);
    assert_eq!(check(Purpose::ProjectLogo, &big_png).unwrap(), Format::Png);
    big_png.push(0);
    assert!(matches!(check(Purpose::ProjectLogo, &big_png), Err(SaveError::TooLarge { max: MAX_IMAGE })));
    let page = check(Purpose::ComicPage, &big_png);
    assert!(matches!(page, Err(SaveError::TooLarge { max: MAX_IMAGE })), "a page image keeps the image cap");
    assert!(matches!(check(Purpose::EventBanner, &big_pdf), Err(SaveError::TooLarge { max: MAX_IMAGE })));
    assert_eq!(SaveError::TooLarge { max: 3 }.to_string(), "The file is larger than 3 bytes.");
}

#[tokio::test]
async fn a_saved_file_is_kept_or_discarded() {
    let root = Root::new();
    let m = root.store();
    let saved = m.save(Purpose::EventCover, PNG).await.unwrap();
    let key = saved.key().clone();
    assert_eq!(Key::parse(Purpose::EventCover, key.as_str()), Some(key.clone()));
    assert_eq!(std::fs::read(root.0.join(key.as_str())).unwrap(), PNG);
    assert_eq!(saved.keep(), key);
    assert_eq!(files_in(&root.0.join("events/covers")).len(), 1, "no temporary file is left");

    let gone = m.save(Purpose::EventCover, b"GIF89a..").await.unwrap();
    let path = root.0.join(gone.key().as_str());
    assert!(path.ends_with(gone.key().as_str().rsplit('/').next().unwrap()));
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("gif"), "the extension is the bytes' format");
    gone.discard().await;
    assert!(!path.exists());

    assert!(matches!(m.save(Purpose::EventCover, b"").await, Err(SaveError::Empty)));
    assert!(matches!(m.save(Purpose::EventCover, b"%PDF-").await, Err(SaveError::NotAccepted)));
    assert_eq!(files_in(&root.0.join("events/covers")).len(), 1, "a refused file is never written");
}

#[tokio::test]
async fn a_failed_write_leaves_no_file() {
    let root = Root::new();
    std::fs::write(root.0.join("events"), b"a file where the folder should be").unwrap();
    let m = root.store();
    assert!(matches!(m.save(Purpose::EventCover, PNG).await, Err(SaveError::Io(_))));
}

#[tokio::test]
async fn deletes_go_only_through_the_parser() {
    let root = Root::new();
    let m = root.store();
    let secret = root.0.join("secret.txt");
    std::fs::write(&secret, b"keep me").unwrap();
    std::fs::create_dir_all(root.0.join("user/profile")).unwrap();
    std::fs::write(root.0.join("user/profile/u1.png"), PNG).unwrap();
    for stored in [
        "secret.txt",
        "../secret.txt",
        "events/covers/../../secret.txt",
        "/etc/hostname",
        "user/profile/u1.png",
        "https://cdn.example/secret.txt",
        "http://media.test/muback-media/secret.txt",
    ] {
        assert!(!m.delete(Purpose::EventCover, Some(stored)).await.unwrap(), "{stored}");
    }
    assert!(!m.delete(Purpose::EventCover, None).await.unwrap());
    assert!(secret.exists() && root.0.join("user/profile/u1.png").exists());

    let key = m.save(Purpose::MediaPoster, PNG).await.unwrap().keep();
    assert!(!m.delete(Purpose::EventCover, Some(key.as_str())).await.unwrap(), "another purpose's key");
    assert!(m.delete(Purpose::MediaPoster, Some(key.as_str())).await.unwrap());
    assert!(!m.delete(Purpose::MediaPoster, Some(key.as_str())).await.unwrap(), "already gone");
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_that_leaves_the_root_is_never_deleted_from() {
    let root = Root::new();
    let outside = Root::new();
    let name = "0b7c3f0e-1a2b-4c3d-9e8f-001122334455.png";
    std::fs::write(outside.0.join(name), PNG).unwrap();
    std::fs::create_dir_all(root.0.join("events")).unwrap();
    std::os::unix::fs::symlink(&outside.0, root.0.join("events/covers")).unwrap();
    let m = root.store();
    assert!(!m.delete(Purpose::EventCover, Some(&format!("events/covers/{name}"))).await.unwrap());
    assert!(outside.0.join(name).exists());
}

#[tokio::test]
async fn a_replace_deletes_only_the_old_key() {
    let root = Root::new();
    let m = root.store();
    let old = m.save(Purpose::ProjectLogo, PNG).await.unwrap().keep();
    let new = m.save(Purpose::ProjectLogo, PNG).await.unwrap().keep();
    let (old_s, new_s) = (old.as_str(), new.as_str());
    assert!(!m.replaced(Purpose::ProjectLogo, None, Some(new_s)).await.unwrap());
    assert!(!m.replaced(Purpose::ProjectLogo, Some(new_s), Some(new_s)).await.unwrap(), "unchanged");
    assert!(!m.replaced(Purpose::ProjectLogo, Some("projects/logos/client-name.png"), None).await.unwrap());
    assert!(m.replaced(Purpose::ProjectLogo, Some(old_s), Some(new_s)).await.unwrap());
    assert!(!root.0.join(old_s).exists() && root.0.join(new_s).exists());
    assert!(m.replaced(Purpose::ProjectLogo, Some(new_s), None).await.unwrap(), "cleared");
}

#[test]
fn own_media_urls_read_as_keys() {
    let m = MediaStore::new("/srv", "http://media.test/");
    let key = "comics/chapters/0b7c3f0e-1a2b-4c3d-9e8f-001122334455.pdf";
    let own = format!("http://media.test/muback-media/{key}");
    assert_eq!(m.read(Purpose::ComicPage, &own, Urls::Refuse).unwrap().as_str(), key);
    assert_eq!(m.read(Purpose::ComicPage, "https://cdn.example/a.png", Urls::Refuse), Err(Refused::UrlNotAllowed));
    assert_eq!(m.read(Purpose::ComicPage, key, Urls::Refuse).unwrap().as_str(), key);
    let bare = MediaStore::new("/srv", "");
    assert_eq!(bare.read(Purpose::ComicPage, &format!("/muback-media/{key}"), Urls::Refuse), Err(Refused::NotAKey));
}

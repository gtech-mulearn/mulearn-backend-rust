//! Tests of comic upload keys, ownership and the quota (H-Q2, W4-MUC-3).

use std::path::PathBuf;

use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// A fresh media root, removed on drop.
struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("mulearn-comic-files-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn uploads(&self, secret: &[u8]) -> Uploads {
        Uploads::new(&self.0, MediaStore::new(&self.0, "http://media.test"), secret)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn new_keys_are_comic_keys_of_their_uploader() {
    let root = Root::new();
    let up = root.uploads(b"secret");
    let key = up.new_key("u1", Format::Png).unwrap();
    assert!(key.as_str().starts_with("comics/chapters/"));
    assert_eq!(key.format(), Format::Png);
    assert_eq!(Key::parse(Purpose::ComicPage, key.as_str()), Some(key.clone()));
    assert!(up.owns("u1", &key));
    assert!(!up.owns("u2", &key), "another account");
    assert!(!root.uploads(b"other").owns("u1", &key), "another secret");
    assert_ne!(up.new_key("u1", Format::Png).unwrap(), key, "fresh every time");
    assert_eq!(up.new_key("u1", Format::Pdf).unwrap().format(), Format::Pdf);
}

#[test]
fn a_random_uuid_belongs_to_no_one() {
    let root = Root::new();
    let up = root.uploads(b"secret");
    let text = format!("comics/chapters/{}.png", uuid::Uuid::new_v4().hyphenated());
    assert!(!up.owns("u1", &Key::parse(Purpose::ComicPage, &text).unwrap()));
    assert!(!up.owns_name("u1", "not-a-uuid.png"));
    assert!(!up.owns_name("u1", "noextension"));
}

#[test]
fn the_user_id_and_nonce_are_separated() {
    let root = Root::new();
    let up = root.uploads(b"secret");
    assert_ne!(up.tag("ab", b"c"), up.tag("a", b"bc"));
}

#[tokio::test]
async fn write_then_own_key_and_url() {
    let root = Root::new();
    let up = root.uploads(b"secret");
    let key = up.new_key("u1", Format::Png).unwrap();
    assert_eq!(up.own_key("u1", key.as_str()).await, Err(Refused::NotAKey), "no file yet");
    up.write(&key, PNG).await.unwrap();
    assert_eq!(std::fs::read(root.0.join(key.as_str())).unwrap(), PNG);
    assert_eq!(up.own_key("u1", &format!("  {key} ")).await, Ok(key.clone()), "trimmed");
    let url = up.url(&key);
    assert_eq!(url, format!("http://media.test/muback-media/{key}"));
    assert_eq!(up.own_key("u1", &url).await, Ok(key.clone()), "this server's URL of it");
    assert_eq!(up.own_key("u2", key.as_str()).await, Err(Refused::NotAKey), "not theirs");
    assert_eq!(up.own_key("u1", "https://cdn.example/a.png").await, Err(Refused::UrlNotAllowed));
    assert_eq!(up.own_key("u1", "   ").await, Err(Refused::Blank));
    assert_eq!(up.own_key("u1", "user/profile/u1.png").await, Err(Refused::NotAKey));
    let names: Vec<_> = std::fs::read_dir(root.0.join(FOLDER)).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names.len(), 1, "no temporary file left");
}

#[tokio::test]
async fn usage_counts_only_the_callers_files() {
    let root = Root::new();
    let up = root.uploads(b"secret");
    assert_eq!(up.usage("u1").await.unwrap(), (0, 0), "no folder yet");
    for _ in 0..2 {
        up.write(&up.new_key("u1", Format::Png).unwrap(), PNG).await.unwrap();
    }
    up.write(&up.new_key("u2", Format::Png).unwrap(), b"%PDF-1.7").await.unwrap();
    std::fs::write(root.0.join(FOLDER).join(format!("{}.png", uuid::Uuid::new_v4())), PNG).unwrap();
    assert_eq!(up.usage("u1").await.unwrap(), (2, 2 * PNG.len() as u64));
    assert_eq!(up.usage("u2").await.unwrap(), (1, 8));
    assert!(up.has_room("u1", 10).await.unwrap());
    assert!(!up.has_room("u1", usize::try_from(QUOTA_BYTES).unwrap()).await.unwrap());
}

#[test]
fn fits_at_the_edges() {
    assert!(fits(0, QUOTA_BYTES, 0));
    assert!(!fits(0, QUOTA_BYTES, 1));
    assert!(!fits(0, u64::MAX, 1), "no overflow");
    assert!(QUOTA_REACHED.contains("1000"));
}

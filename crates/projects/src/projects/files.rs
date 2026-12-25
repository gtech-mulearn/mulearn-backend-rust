//! Project logos and images on disk (W4-PRJ-12): checked from their bytes,
//! saved under server-chosen keys through `platform::media` before the
//! write's transaction, kept or discarded once it ends, and the files a
//! commit replaced or removed deleted after it.
//!
//! Only key-shaped names (`projects/logos/<uuid>.<ext>`) are ever deleted:
//! files Django stored under the client's name stay on disk.

use std::fmt::Write as _;

use platform::media::{Key, MediaStore, Purpose, Saved};

/// Django's `FieldFile.url` without a request: `/muback-media/` and the
/// name, quoted as `filepath_to_uri` quotes it; `None` for an empty name.
///
/// ```
/// use projects::projects::media_url;
/// assert_eq!(media_url("projects/logos/a b.png").as_deref(), Some("/muback-media/projects/logos/a%20b.png"));
/// assert_eq!(media_url("projects/images/ü(1)~.jpg").as_deref(), Some("/muback-media/projects/images/%C3%BC(1)~.jpg"));
/// assert_eq!(media_url(""), None);
/// ```
pub fn media_url(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let mut quoted = String::with_capacity(name.len());
    for b in name.replace('\\', "/").bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~/!*()'".contains(&b) {
            quoted.push(char::from(b));
        } else {
            let _ = write!(quoted, "%{b:02X}");
        }
    }
    Some(if quoted.starts_with('/') { quoted } else { format!("/muback-media/{quoted}") })
}

/// Files saved for one write, not yet tied to a committed row.
#[derive(Debug, Default)]
pub struct Pending {
    /// The new logo.
    pub logo: Option<Saved>,
    /// The new images, in the order sent.
    pub images: Vec<Saved>,
}

impl Pending {
    /// The new logo's key, as the row stores it.
    pub fn logo_key(&self) -> Option<String> {
        self.logo.as_ref().map(|s| s.key().as_str().to_owned())
    }

    /// The new images' keys, in order.
    pub fn image_keys(&self) -> Vec<String> {
        self.images.iter().map(|s| s.key().as_str().to_owned()).collect()
    }

    /// The write failed: removes every new file.
    pub async fn discard(self) {
        if let Some(logo) = self.logo {
            logo.discard().await;
        }
        for image in self.images {
            image.discard().await;
        }
    }

    /// The write committed: the new files stay.
    pub fn keep(self) -> Vec<Key> {
        self.logo.into_iter().chain(self.images).map(Saved::keep).collect()
    }
}

/// Files a committed write no longer points at.
#[derive(Debug, Default)]
pub struct Stale {
    /// The logo replaced or cleared.
    pub logo: Option<String>,
    /// The images replaced or deleted with their project.
    pub images: Vec<String>,
}

impl Stale {
    /// Deletes each through the media guard; a failure is logged, the
    /// write has committed.
    pub async fn delete(self, media: &MediaStore) {
        let logo = self.logo.iter().map(|l| (Purpose::ProjectLogo, l));
        let images = self.images.iter().map(|i| (Purpose::ProjectImage, i));
        for (purpose, stored) in logo.chain(images) {
            if let Err(e) = media.delete(purpose, Some(stored)).await {
                tracing::warn!(error = %e, file = %stored, "projects: could not delete a replaced file");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[tokio::test]
    async fn kept_files_stay_discarded_and_stale_ones_go() {
        let root = std::env::temp_dir().join(format!("projects-files-{}", uuid::Uuid::new_v4()));
        let media = MediaStore::new(&root, "https://api.example");
        let png = b"\x89PNG\r\n\x1a\n0000";
        let saved = |m: MediaStore| async move { m.save(Purpose::ProjectImage, png).await.unwrap() };
        let pending = Pending {
            logo: Some(media.save(Purpose::ProjectLogo, png).await.unwrap()),
            images: vec![saved(media.clone()).await],
        };
        let (logo, images) = (pending.logo_key().unwrap(), pending.image_keys());
        assert!(logo.starts_with("projects/logos/") && images[0].starts_with("projects/images/"));
        assert_eq!(pending.keep().len(), 2);
        assert!(root.join(&logo).exists() && root.join(&images[0]).exists());
        let gone = Pending { logo: None, images: vec![saved(media.clone()).await] };
        let gone_key = gone.image_keys().remove(0);
        gone.discard().await;
        assert!(!root.join(&gone_key).exists());
        std::fs::write(root.join("projects/logos/legacy.png"), png).unwrap();
        let stale =
            Stale { logo: Some(logo.clone()), images: vec![images[0].clone(), "projects/logos/legacy.png".into()] };
        stale.delete(&media).await;
        assert!(!root.join(&logo).exists() && !root.join(&images[0]).exists());
        assert!(root.join("projects/logos/legacy.png").exists(), "a name Django chose is never deleted");
        std::fs::remove_dir_all(&root).unwrap();
    }

    proptest! {
        #[test]
        fn urls_are_ascii_and_under_the_media_root(name in "[a-z/ü %?#]{1,20}") {
            let url = media_url(&name).unwrap();
            prop_assert!(url.is_ascii());
            prop_assert!(url.starts_with('/'));
            prop_assert!(!url.contains(' ') && !url.contains('?') && !url.contains('#'));
        }
    }
}

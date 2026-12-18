//! Picture and image URLs.
//!
//! Django serves pictures from `MEDIA_ROOT/user/{profile,cover}/<id>.png` and
//! returns `"{BE_DOMAIN_NAME}/muback-media/user/profile/<id>.png"` only when
//! the file exists. Single lookups run in one blocking task per request;
//! ranked boards list the directory once per rebuild ([`MediaStore::list_ids`])
//! so serving a page touches no files.
//!
//! Interest-group images uploaded before media assets existed live under
//! `interest_group/{cover,icon}/<id>.png` the same way. Media assets are
//! served by the media worker at `<MEDIA_PUBLIC_BASE_URL>/v1/media/<id>`
//! ([`MediaStore::asset_url`]); event images store a path or a full URL
//! ([`MediaStore::stored_url`]).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Which picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picture {
    /// `user/profile/<id>.png`
    Profile,
    /// `user/cover/<id>.png`
    Cover,
    /// `interest_group/cover/<id>.png`, from before media assets.
    IgCover,
    /// `interest_group/icon/<id>.png`, from before media assets.
    IgIcon,
    /// `impact_project/image/<id>.png`.
    ImpactProject,
}

impl Picture {
    fn dir(self) -> &'static str {
        match self {
            Self::Profile => "user/profile",
            Self::Cover => "user/cover",
            Self::IgCover => "interest_group/cover",
            Self::IgIcon => "interest_group/icon",
            Self::ImpactProject => "impact_project/image",
        }
    }
}

/// Resolves picture URLs against the media directory.
#[derive(Debug, Clone)]
pub struct MediaStore {
    root: Arc<PathBuf>,
    base_url: Arc<str>,
    public_base: Arc<str>,
}

/// Only plain ids become file names (no `/`, `..` or NUL).
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

impl MediaStore {
    /// A store rooted at `root` whose URLs start with `be_domain_name`.
    pub fn new(root: impl Into<PathBuf>, be_domain_name: &str) -> Self {
        Self { root: Arc::new(root.into()), base_url: Arc::from(be_domain_name), public_base: Arc::from("") }
    }

    /// The same store, with media-asset links under `media_public_base_url`.
    #[must_use]
    pub fn with_public_base(mut self, media_public_base_url: &str) -> Self {
        self.public_base = Arc::from(media_public_base_url.trim_end_matches('/'));
        self
    }

    /// The link of a media asset (Django `media_grants.public_url`).
    ///
    /// ```
    /// let m = platform::media::MediaStore::new("/srv", "").with_public_base("https://img.example/");
    /// assert_eq!(m.asset_url("abc"), "https://img.example/v1/media/abc");
    /// ```
    pub fn asset_url(&self, media_id: &str) -> String {
        format!("{}/v1/media/{media_id}", self.public_base)
    }

    /// The URL of a stored image field: a full `http(s)` URL is kept, a path
    /// is served from the media directory, blank is `None`
    /// (Django `resolve_event_image_url`). With no `BE_DOMAIN_NAME` the URL
    /// is relative.
    ///
    /// ```
    /// let m = platform::media::MediaStore::new("/srv", "https://api.example/");
    /// assert_eq!(m.stored_url(Some(" /events/cover/a.png ")).as_deref(), Some("https://api.example/muback-media/events/cover/a.png"));
    /// assert_eq!(m.stored_url(Some("https://cdn.example/x.png")).as_deref(), Some("https://cdn.example/x.png"));
    /// assert_eq!(m.stored_url(Some("  ")), None);
    /// assert_eq!(m.stored_url(None), None);
    /// ```
    pub fn stored_url(&self, value: Option<&str>) -> Option<String> {
        let v = value?.trim();
        if v.is_empty() {
            return None;
        }
        if v.starts_with("http://") || v.starts_with("https://") {
            return Some(v.to_owned());
        }
        Some(format!("{}/muback-media/{}", self.base_url.trim_end_matches('/'), v.trim_start_matches('/')))
    }

    /// The file path for a user's picture, if the id is safe.
    pub fn path(&self, kind: Picture, user_id: &str) -> Option<PathBuf> {
        safe_id(user_id).then(|| self.root.join(kind.dir()).join(format!("{user_id}.png")))
    }

    /// The public URL for a user's picture (whether or not it exists).
    ///
    /// ```
    /// let m = platform::media::MediaStore::new("/srv/media", "https://api.example");
    /// assert_eq!(m.url(platform::media::Picture::Cover, "ab-1"),
    ///            "https://api.example/muback-media/user/cover/ab-1.png");
    /// ```
    pub fn url(&self, kind: Picture, user_id: &str) -> String {
        format!("{}/muback-media/{}/{user_id}.png", self.base_url, kind.dir())
    }

    fn exists(path: &Path) -> bool {
        path.try_exists().unwrap_or(false)
    }

    /// URLs for pictures that exist, in input order (one blocking task).
    pub async fn urls(&self, kind: Picture, user_ids: Vec<String>) -> Vec<Option<String>> {
        if user_ids.is_empty() {
            return Vec::new();
        }
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            user_ids
                .iter()
                .map(|id| this.path(kind, id).filter(|p| Self::exists(p)).map(|_| this.url(kind, id)))
                .collect()
        })
        .await
        .unwrap_or_default()
    }

    /// URL for one picture if it exists.
    pub async fn url_if_exists(&self, kind: Picture, user_id: &str) -> Option<String> {
        self.urls(kind, vec![user_id.to_owned()]).await.into_iter().next().flatten()
    }

    /// Profile and cover picture URLs of one user (one blocking task).
    pub async fn profile_and_cover(&self, user_id: &str) -> (Option<String>, Option<String>) {
        let this = self.clone();
        let id = user_id.to_owned();
        tokio::task::spawn_blocking(move || {
            let find = |kind| this.path(kind, &id).filter(|p| Self::exists(p)).map(|_| this.url(kind, &id));
            (find(Picture::Profile), find(Picture::Cover))
        })
        .await
        .unwrap_or_default()
    }

    /// Ids that have a picture of this kind, from one directory listing.
    /// Blocking; a missing directory means no pictures.
    ///
    /// # Errors
    /// Any I/O error other than the directory not existing.
    pub fn list_ids(&self, kind: Picture) -> std::io::Result<HashSet<Box<str>>> {
        let entries = match std::fs::read_dir(self.root.join(kind.dir())) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
            Err(err) => return Err(err),
        };
        let mut ids = HashSet::new();
        for entry in entries {
            let name = entry?.file_name();
            if let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".png")).filter(|id| safe_id(id)) {
                ids.insert(id.into());
            }
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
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
}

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

pub mod fetch;
mod files;
mod key;
mod mime;
mod serve;
mod upload;

pub use fetch::{Fetch, FetchError, Fetched, Resolver, public_ip};
pub use files::{SaveError, Saved, check};
pub use key::{Format, Key, MAX_IMAGE, MAX_PDF, Purpose, Refused, Stored, Urls, parse};
pub use mime::guess_type;
pub use serve::{INLINE_TYPES, SANDBOX_CSP, http_date, inline_disposition, parse_http_date, relative_path};
pub use upload::{PictureTexts, Upload, check_picture, check_worker_picture, picture_upload, uploaded_file};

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
    /// `achievements/icons/<id>.png`: Django wrote `<uuid>.<ext>` there.
    AchievementIcon,
}

impl Picture {
    fn dir(self) -> &'static str {
        match self {
            Self::Profile => "user/profile",
            Self::Cover => "user/cover",
            Self::IgCover => "interest_group/cover",
            Self::IgIcon => "interest_group/icon",
            Self::ImpactProject => "impact_project/image",
            Self::AchievementIcon => "achievements/icons",
        }
    }

    /// The picture's path under the media directory, as a column that
    /// names its file stores it.
    ///
    /// ```
    /// use platform::media::Picture;
    /// assert_eq!(Picture::AchievementIcon.file("ab-1"), "achievements/icons/ab-1.png");
    /// ```
    pub fn file(self, id: &str) -> String {
        format!("{}/{id}.png", self.dir())
    }
}

/// Largest uploaded picture (5 MB, as Django's cover and impact image routes).
pub const MAX_PICTURE: usize = 5 * 1024 * 1024;

/// True when the bytes start like a PNG, JPEG, GIF or WebP image: the
/// raster formats pages show in an `<img>`. SVG (which can carry script)
/// and anything else is refused.
///
/// ```
/// use platform::media::is_image;
/// assert!(is_image(b"\x89PNG\r\n\x1a\n...."));
/// assert!(is_image(b"\xFF\xD8\xFF\xE0") && is_image(b"GIF87a..") && is_image(b"GIF89a.."));
/// assert!(is_image(b"RIFF\0\0\0\0WEBPVP8 "));
/// assert!(!is_image(b"RIFF\0\0\0\0WAVE") && !is_image(b"RIFF"));
/// assert!(!is_image(b"<svg xmlns=") && !is_image(b""));
/// ```
pub fn is_image(bytes: &[u8]) -> bool {
    worker_image_type(bytes).is_some() || bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
}

/// The type of an image the media worker takes (JPEG, PNG or WebP, by its
/// first bytes, as the worker's `sniff` reads them).
///
/// ```
/// use platform::media::worker_image_type;
/// assert_eq!(worker_image_type(b"\xFF\xD8\xFF\xE0"), Some("image/jpeg"));
/// assert_eq!(worker_image_type(b"\x89PNG\r\n\x1a\n.."), Some("image/png"));
/// assert_eq!(worker_image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
/// assert_eq!(worker_image_type(b"GIF89a.."), None);
/// ```
pub fn worker_image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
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

    /// Stores `bytes` as the picture of `id`: written to a temporary file in
    /// the same folder, then renamed over the old picture, so a reader sees
    /// the old picture or the new one and never none. Django deleted the
    /// old file first and then saved the new one.
    ///
    /// # Errors
    /// `InvalidInput` for an id that is not a plain id; any I/O error, after
    /// which the temporary file is gone and the old picture is kept.
    pub async fn replace(&self, kind: Picture, id: &str, bytes: &[u8]) -> std::io::Result<()> {
        let path = self
            .path(kind, id)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a plain picture id"))?;
        let tmp = path.with_extension(format!("png.{}.tmp", uuid::Uuid::new_v4().simple()));
        let write = async {
            if let Some(dir) = path.parent() {
                tokio::fs::create_dir_all(dir).await?;
            }
            tokio::fs::write(&tmp, bytes).await?;
            tokio::fs::rename(&tmp, &path).await
        };
        let written = write.await;
        if written.is_err() {
            let _ = tokio::fs::remove_file(&tmp).await;
        }
        written
    }

    /// [`Self::replace`] for a route: an id that is not a plain id is the
    /// 400 `unknown` (no such user), any other failure a 500.
    ///
    /// # Errors
    /// As above.
    pub async fn store(&self, kind: Picture, id: &str, bytes: &[u8], unknown: &str) -> Result<(), crate::ApiError> {
        match self.replace(kind, id, bytes).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => Err(crate::ApiError::bad(unknown)),
            Err(e) => Err(crate::ApiError::internal(e)),
        }
    }

    /// [`Self::store`] for the account `id` under its row lock, refused as
    /// `unknown` when the account is suspended or erased. An erasure either
    /// waits for the picture and then hides it, or is seen here first: a
    /// picture never comes back after an erasure hid it (W2-USR-36).
    ///
    /// # Errors
    /// As [`Self::store`], and a database error.
    pub async fn store_active(
        &self,
        pool: &sqlx::MySqlPool,
        kind: Picture,
        id: &str,
        bytes: &[u8],
        unknown: &str,
    ) -> Result<(), crate::ApiError> {
        let mut tx = pool.begin().await?;
        if !crate::db::lock_user(&mut tx, id).await?.is_active() {
            return Err(crate::ApiError::bad(unknown));
        }
        self.store(kind, id, bytes, unknown).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Removes the picture of `id`; `Ok(false)` when there was none (an id
    /// that is not a plain id has none).
    ///
    /// # Errors
    /// Any I/O error other than the file not existing.
    pub async fn remove(&self, kind: Picture, id: &str) -> std::io::Result<bool> {
        let Some(path) = self.path(kind, id) else { return Ok(false) };
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Hides the picture of `id` (ADR 0012): it moves to
    /// `hidden/<kind>/<id>.<random>.png`, out of the URL every reader
    /// builds and under a name no one can guess, so support can still bring
    /// it back during the grace period. `Ok(false)` when there was none.
    ///
    /// # Errors
    /// Any I/O error other than the picture not existing.
    pub async fn hide(&self, kind: Picture, id: &str) -> std::io::Result<bool> {
        let Some(path) = self.path(kind, id) else { return Ok(false) };
        let dir = self.root.join("hidden").join(kind.dir());
        let hidden = dir.join(format!("{id}.{}.png", uuid::Uuid::new_v4().simple()));
        if !tokio::fs::try_exists(&path).await? {
            return Ok(false);
        }
        tokio::fs::create_dir_all(&dir).await?;
        match tokio::fs::rename(&path, &hidden).await {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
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
mod tests;

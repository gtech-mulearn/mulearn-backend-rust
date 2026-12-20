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
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

/// A file sent in a multipart body.
#[derive(Debug)]
pub struct Upload {
    /// The type the client named (`""` when none).
    pub content_type: String,
    /// The file's bytes.
    pub bytes: bytes::Bytes,
}

/// The file sent in the multipart field `name`, the last one when repeated
/// (DRF `request.FILES.get(name)`): a part with a file name. `None` when
/// the body is not multipart, cannot be read or has no such file.
pub async fn uploaded_file(
    form: Result<axum::extract::Multipart, axum::extract::multipart::MultipartRejection>,
    name: &str,
) -> Option<Upload> {
    let mut form = form.ok()?;
    let mut file = None;
    while let Some(field) = form.next_field().await.ok()? {
        if field.name() == Some(name) && field.file_name().is_some() {
            let content_type = field.content_type().unwrap_or("").to_owned();
            file = Some(Upload { content_type, bytes: field.bytes().await.ok()? });
        }
    }
    file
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
        let names: Vec<_> =
            std::fs::read_dir(dir.join("user/cover")).unwrap().map(|e| e.unwrap().file_name()).collect();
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
}

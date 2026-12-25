//! Comic files on disk, `MEDIA_ROOT/comics/chapters/<uuid>.<ext>` (owner
//! default H-Q2), and the keys pages and covers may name (W4-MUC-3).
//!
//! - The type comes from the bytes ([`platform::media::check`]): JPEG, PNG,
//!   WebP or GIF up to 5 MB, PDF up to 20 MB.
//! - A file's uuid carries its uploader: 8 random bytes, then the first 8
//!   bytes of HMAC-SHA256 over the uploader's id and those bytes, keyed by
//!   a secret derived from `SECRET_KEY`. No table records uploads, and no
//!   one can make a key that passes as another account's.
//! - Pages, covers and registered pages take only keys of files the caller
//!   uploaded, or this server's URL of one ([`Uploads::own_key`]); outside
//!   URLs are refused.
//! - Each account keeps at most [`QUOTA_FILES`] files and [`QUOTA_BYTES`]
//!   bytes, checked before each upload ([`Uploads::usage`]).

use std::path::PathBuf;
use std::sync::Arc;

use hmac::{Hmac, Mac};
use platform::media::{Format, Key, MediaStore, Purpose, Refused, Stored, Urls};
use sha2::Sha256;

/// Files one account may keep.
pub const QUOTA_FILES: usize = 1000;

/// Bytes one account may keep (1 GiB).
pub const QUOTA_BYTES: u64 = 1 << 30;

/// The folder under the media root.
pub const FOLDER: &str = "comics/chapters";

/// The refusal once an account is at its quota.
pub const QUOTA_REACHED: &str = "Upload limit reached: an account may keep 1000 comic files and 1 GB.";

type Tagger = Hmac<Sha256>;

/// Saves comic files and checks the keys that name them.
#[derive(Clone)]
pub struct Uploads {
    root: PathBuf,
    media: MediaStore,
    secret: Arc<[u8; 32]>,
}

impl std::fmt::Debug for Uploads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Uploads").field("root", &self.root).finish_non_exhaustive()
    }
}

impl Uploads {
    /// Files under `media_root`, URLs from `media`, owners tagged with a
    /// key derived from `secret_key`.
    pub fn new(media_root: impl Into<PathBuf>, media: MediaStore, secret_key: &[u8]) -> Self {
        let mut mac = Tagger::new_from_slice(secret_key).unwrap_or_else(|_| unreachable!("HMAC takes any key"));
        mac.update(b"mucomics-upload-owner");
        Self { root: media_root.into(), media, secret: Arc::new(mac.finalize().into_bytes().into()) }
    }

    /// The uploads of the running server.
    pub fn of(core: &platform::Core) -> Self {
        Self::new(core.settings.media_root.clone(), core.media.clone(), core.settings.secret_key.expose().as_bytes())
    }

    /// The tag of `user_id` over `nonce`.
    fn tag(&self, user_id: &str, nonce: &[u8]) -> [u8; 8] {
        let mut mac = Tagger::new_from_slice(self.secret.as_slice()).unwrap_or_else(|_| unreachable!());
        mac.update(user_id.as_bytes());
        mac.update(&[0]);
        mac.update(nonce);
        let full = mac.finalize().into_bytes();
        let mut out = [0; 8];
        out.copy_from_slice(&full[..8]);
        out
    }

    /// A new key for a file of `format` uploaded by `user_id`.
    pub fn new_key(&self, user_id: &str, format: Format) -> Option<Key> {
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&uuid::Uuid::new_v4().as_bytes()[..8]);
        let tag = self.tag(user_id, &bytes[..8]);
        bytes[8..].copy_from_slice(&tag);
        let text = format!("{FOLDER}/{}.{}", uuid::Uuid::from_bytes(bytes).hyphenated(), format.ext());
        Key::parse(Purpose::ComicPage, &text)
    }

    /// Whether the file name `name` (`<uuid>.<ext>`) was uploaded by `user_id`.
    fn owns_name(&self, user_id: &str, name: &str) -> bool {
        let Some(id) = name.split_once('.').and_then(|(id, _)| uuid::Uuid::try_parse(id).ok()) else {
            return false;
        };
        let bytes = id.as_bytes();
        self.tag(user_id, &bytes[..8]) == bytes[8..]
    }

    /// Whether `key` names a file uploaded by `user_id`.
    pub fn owns(&self, user_id: &str, key: &Key) -> bool {
        key.purpose() == Purpose::ComicPage
            && key
                .as_str()
                .strip_prefix(FOLDER)
                .and_then(|n| n.strip_prefix('/'))
                .is_some_and(|n| self.owns_name(user_id, n))
    }

    /// The path of `key`'s file.
    fn path(&self, key: &Key) -> PathBuf {
        self.root.join(key.as_str())
    }

    /// The files `user_id` keeps and their bytes, by one scan of the folder.
    ///
    /// # Errors
    /// I/O errors other than a missing folder.
    pub async fn usage(&self, user_id: &str) -> std::io::Result<(usize, u64)> {
        let this = self.clone();
        let user = user_id.to_owned();
        tokio::task::spawn_blocking(move || {
            let dir = match std::fs::read_dir(this.root.join(FOLDER)) {
                Ok(dir) => dir,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
                Err(e) => return Err(e),
            };
            let (mut files, mut bytes) = (0, 0);
            for entry in dir {
                let entry = entry?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                let temporary = std::path::Path::new(name).extension().is_some_and(|e| e == "tmp");
                if temporary || !this.owns_name(&user, name) {
                    continue;
                }
                files += 1;
                bytes += entry.metadata().map_or(0, |m| m.len());
            }
            Ok((files, bytes))
        })
        .await
        .unwrap_or_else(|e| Err(std::io::Error::other(e)))
    }

    /// Whether `user_id` may add a file of `size` bytes.
    ///
    /// # Errors
    /// As [`Self::usage`].
    pub async fn has_room(&self, user_id: &str, size: usize) -> std::io::Result<bool> {
        let (files, bytes) = self.usage(user_id).await?;
        Ok(fits(files, bytes, size))
    }

    /// Writes `bytes` as `key`'s file: to a temporary file, then renamed.
    ///
    /// # Errors
    /// I/O errors; no file is left after one.
    pub async fn write(&self, key: &Key, bytes: &[u8]) -> std::io::Result<()> {
        let path = self.path(key);
        let tmp = path.with_extension(format!("{}.tmp", key.format().ext()));
        let write = async {
            tokio::fs::create_dir_all(self.root.join(FOLDER)).await?;
            tokio::fs::write(&tmp, bytes).await?;
            tokio::fs::rename(&tmp, &path).await
        };
        let result = write.await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&tmp).await;
        }
        result
    }

    /// The public URL of `key`'s file.
    pub fn url(&self, key: &Key) -> String {
        self.media.key_url(key)
    }

    /// `text` (trimmed, as Django `clean_media_key`) as the key of a file
    /// `user_id` uploaded and that exists: a key or this server's URL of
    /// one. Outside URLs, other folders, other accounts' files and missing
    /// files are refused.
    ///
    /// # Errors
    /// [`Refused`], naming why.
    pub async fn own_key(&self, user_id: &str, text: &str) -> Result<Key, Refused> {
        let key = match self.media.read(Purpose::ComicPage, platform::py::strip(text), Urls::Refuse)? {
            Stored::Key(key) => key,
            Stored::Url(_) => return Err(Refused::UrlNotAllowed),
        };
        if !self.owns(user_id, &key) || !tokio::fs::try_exists(self.path(&key)).await.unwrap_or(false) {
            return Err(Refused::NotAKey);
        }
        Ok(key)
    }
}

/// Whether an account keeping `files` files of `bytes` bytes may add one
/// of `size` bytes.
///
/// ```
/// use comics::files::{QUOTA_BYTES, QUOTA_FILES, fits};
/// assert!(fits(0, 0, 10));
/// assert!(!fits(QUOTA_FILES, 0, 1));
/// assert!(fits(QUOTA_FILES - 1, QUOTA_BYTES - 10, 10));
/// assert!(!fits(QUOTA_FILES - 1, QUOTA_BYTES - 10, 11));
/// ```
pub fn fits(files: usize, bytes: u64, size: usize) -> bool {
    files < QUOTA_FILES && bytes.saturating_add(size as u64) <= QUOTA_BYTES
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;

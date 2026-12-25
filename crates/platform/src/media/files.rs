//! Keyed files under the media root: saved under a server-chosen key,
//! read back through the key parser, deleted only through it (W4-EVT-22,
//! W4-MED-1, W4-MUC-3, W4-PRJ-12).
//!
//! A producer saves the new file before its transaction ([`MediaStore::save`]),
//! stores the key in its row, and after the commit either keeps the file and
//! deletes the one it replaced ([`MediaStore::replaced`]) or, when the write
//! failed, discards the new one ([`Saved::discard`]).

use std::path::PathBuf;

use super::MediaStore;
use super::key::{Format, Key, Purpose, Refused, Stored, Urls, parse};

/// Why bytes were not stored.
#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    /// No bytes.
    #[error("The file is empty.")]
    Empty,
    /// Over the size the purpose takes for the file's format (or for any
    /// format, before the format is known).
    #[error("The file is larger than {max} bytes.")]
    TooLarge {
        /// The size it may not exceed.
        max: usize,
    },
    /// Not a format the purpose takes.
    #[error("Unsupported file type.")]
    NotAccepted,
    /// The disk refused the write.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// The format of `bytes` for `purpose`, checked in this order: not empty,
/// not over the purpose's largest size, a format the purpose takes (from
/// the bytes, never the client's name or type), not over that format's size.
///
/// ```
/// use platform::media::{Format, MAX_IMAGE, Purpose, SaveError, check};
/// assert_eq!(check(Purpose::EventCover, b"GIF89a..").unwrap(), Format::Gif);
/// assert!(matches!(check(Purpose::EventCover, b"%PDF-1.7"), Err(SaveError::NotAccepted)));
/// assert!(matches!(check(Purpose::ComicPage, b""), Err(SaveError::Empty)));
/// let mut big = b"GIF89a".to_vec();
/// big.resize(MAX_IMAGE + 1, 0);
/// assert!(matches!(check(Purpose::ComicPage, &big), Err(SaveError::TooLarge { max: MAX_IMAGE })));
/// ```
///
/// # Errors
/// [`SaveError`], naming the first check that failed.
pub fn check(purpose: Purpose, bytes: &[u8]) -> Result<Format, SaveError> {
    if bytes.is_empty() {
        return Err(SaveError::Empty);
    }
    if bytes.len() > purpose.max_any() {
        return Err(SaveError::TooLarge { max: purpose.max_any() });
    }
    let format = Format::sniff(bytes).filter(|f| purpose.takes(*f)).ok_or(SaveError::NotAccepted)?;
    let max = purpose.max_bytes(format);
    if bytes.len() > max {
        return Err(SaveError::TooLarge { max });
    }
    Ok(format)
}

/// A file written under a new key, not yet referenced by a committed row.
#[must_use = "keep the file once its row is committed, or discard it"]
#[derive(Debug)]
pub struct Saved {
    key: Key,
    path: PathBuf,
}

impl Saved {
    /// The key to store in the row.
    pub fn key(&self) -> &Key {
        &self.key
    }

    /// The row that names the file was committed: the file stays.
    pub fn keep(self) -> Key {
        self.key
    }

    /// The write that would have named the file failed: the file goes.
    /// A failure to delete is logged, never returned.
    pub async fn discard(self) {
        match tokio::fs::remove_file(&self.path).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(key = %self.key, error = %e, "media: a discarded file stayed"),
        }
    }
}

impl MediaStore {
    /// The public URL of `key` (`{BE_DOMAIN_NAME}/muback-media/<key>`).
    ///
    /// ```
    /// use platform::media::{Key, MediaStore, Purpose};
    /// let m = MediaStore::new("/srv", "https://api.example/");
    /// let k = Key::parse(Purpose::EventCover, "events/covers/0b7c3f0e-1a2b-4c3d-9e8f-001122334455.gif").unwrap();
    /// assert_eq!(m.key_url(&k), "https://api.example/muback-media/events/covers/0b7c3f0e-1a2b-4c3d-9e8f-001122334455.gif");
    /// ```
    pub fn key_url(&self, key: &Key) -> String {
        format!("{}/muback-media/{key}", self.base_url.trim_end_matches('/'))
    }

    /// A stored or submitted reference read through [`parse`]. A URL of this
    /// server's media (`{BE_DOMAIN_NAME}/muback-media/...`) must name a key
    /// of `purpose`; Django stored whatever path followed it.
    ///
    /// ```
    /// use platform::media::{MediaStore, Purpose, Refused, Stored, Urls};
    /// let m = MediaStore::new("/srv", "https://api.example");
    /// let key = "events/covers/0b7c3f0e-1a2b-4c3d-9e8f-001122334455.png";
    /// let own = format!("https://api.example/muback-media/{key}");
    /// assert_eq!(m.read(Purpose::EventCover, &own, Urls::Allow).unwrap().as_str(), key);
    /// let other = "https://api.example/muback-media/user/profile/u1.png";
    /// assert_eq!(m.read(Purpose::EventCover, other, Urls::Allow), Err(Refused::NotAKey));
    /// assert!(matches!(m.read(Purpose::EventCover, "https://cdn.example/a.png", Urls::Allow), Ok(Stored::Url(_))));
    /// ```
    ///
    /// # Errors
    /// [`Refused`], naming why.
    pub fn read(&self, purpose: Purpose, text: &str, urls: Urls) -> Result<Stored, Refused> {
        let base = self.base_url.trim_end_matches('/');
        if !base.is_empty()
            && let Some(rest) = text.strip_prefix(base).and_then(|r| r.strip_prefix("/muback-media/"))
        {
            return Key::parse(purpose, rest).map(Stored::Key).ok_or(Refused::NotAKey);
        }
        parse(purpose, text, urls)
    }

    /// Checks `bytes` ([`check`]) and writes them under a new key of
    /// `purpose`: to a temporary file first, then renamed, so no reader
    /// sees half a file.
    ///
    /// # Errors
    /// [`SaveError`]; after an I/O error no file is left.
    pub async fn save(&self, purpose: Purpose, bytes: &[u8]) -> Result<Saved, SaveError> {
        let format = check(purpose, bytes)?;
        let key = Key::new(purpose, format).ok_or(SaveError::NotAccepted)?;
        let path = self.root.join(key.as_str());
        let tmp = path.with_extension(format!("{}.tmp", format.ext()));
        let write = async {
            tokio::fs::create_dir_all(self.root.join(purpose.prefix())).await?;
            tokio::fs::write(&tmp, bytes).await?;
            tokio::fs::rename(&tmp, &path).await
        };
        if let Err(e) = write.await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(SaveError::Io(e));
        }
        Ok(Saved { key, path })
    }

    /// Deletes the file `stored` names when it is a key of `purpose` whose
    /// real path lies in the purpose's folder; `Ok(false)` for anything else
    /// (a URL, another folder, a path that leaves it, no file). This is the
    /// only way a stored reference deletes a file.
    ///
    /// # Errors
    /// Any I/O error other than the file not existing.
    pub async fn delete(&self, purpose: Purpose, stored: Option<&str>) -> std::io::Result<bool> {
        let Some(key) = stored.and_then(|s| Key::parse(purpose, s)) else { return Ok(false) };
        let path = self.root.join(key.as_str());
        let (real, folder) = match tokio::try_join!(
            tokio::fs::canonicalize(&path),
            tokio::fs::canonicalize(self.root.join(purpose.prefix()))
        ) {
            Ok(both) => both,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        let root = tokio::fs::canonicalize(self.root.as_path()).await?;
        if !real.starts_with(&folder) || !folder.starts_with(&root) {
            tracing::warn!(key = %key, "media: refused to delete a file outside its folder");
            return Ok(false);
        }
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// After a commit replaced `old` with `new` in a row: deletes `old`'s
    /// file ([`Self::delete`]) unless it is the same reference
    /// (Django `delete_stale_event_media`).
    ///
    /// # Errors
    /// As [`Self::delete`].
    pub async fn replaced(&self, purpose: Purpose, old: Option<&str>, new: Option<&str>) -> std::io::Result<bool> {
        if old.is_none() || old == new {
            return Ok(false);
        }
        self.delete(purpose, old).await
    }
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;

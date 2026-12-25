//! Stored file keys: the server picks every name, and one parser reads
//! every stored or submitted reference (W4-EVT-22, W4-MED-1, W4-MUC-3,
//! W4-PRJ-12).
//!
//! A key is `<prefix>/<uuid>.<ext>`: the purpose's folder, a lower-case
//! hyphenated uuid and the extension of the format the bytes really are.
//! Django's event, poster and comic uploads already wrote this shape
//! (`events/covers/<uuid4>.png`). A stored name in any other shape does not
//! parse, so nothing here deletes it.
//!
//! [`parse`] accepts a key only in exactly that shape under the purpose's
//! folder, or an `http(s)` URL where the caller allows one. Everything that
//! writes, shows or deletes a file goes through it
//! ([`super::MediaStore::delete`]).

use std::fmt;

/// Largest image of any purpose (5 MB, Django's `MAX_BYTES`).
pub const MAX_IMAGE: usize = 5 * 1024 * 1024;

/// Largest PDF (20 MB, muComics' `PDF_MAX_BYTES`).
pub const MAX_PDF: usize = 20 * 1024 * 1024;

/// What a stored file is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Purpose {
    /// An event's cover (`events/covers`).
    EventCover,
    /// An event's banner (`events/banners`).
    EventBanner,
    /// A media-content poster (`media_content/posters`).
    MediaPoster,
    /// A project's logo (`projects/logos`).
    ProjectLogo,
    /// One of a project's images (`projects/images`).
    ProjectImage,
    /// A muComics page or cover: an image or a PDF (`comics/chapters`).
    ComicPage,
}

impl Purpose {
    /// Every purpose.
    pub const ALL: [Self; 6] = [
        Self::EventCover,
        Self::EventBanner,
        Self::MediaPoster,
        Self::ProjectLogo,
        Self::ProjectImage,
        Self::ComicPage,
    ];

    /// The purpose's folder under the media root.
    ///
    /// ```
    /// assert_eq!(platform::media::Purpose::EventBanner.prefix(), "events/banners");
    /// ```
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::EventCover => "events/covers",
            Self::EventBanner => "events/banners",
            Self::MediaPoster => "media_content/posters",
            Self::ProjectLogo => "projects/logos",
            Self::ProjectImage => "projects/images",
            Self::ComicPage => "comics/chapters",
        }
    }

    /// Whether the purpose stores files of `format`.
    ///
    /// ```
    /// use platform::media::{Format, Purpose};
    /// assert!(Purpose::ComicPage.takes(Format::Pdf) && !Purpose::EventCover.takes(Format::Pdf));
    /// assert!(Purpose::EventCover.takes(Format::Webp));
    /// ```
    pub const fn takes(self, format: Format) -> bool {
        match format {
            Format::Pdf => matches!(self, Self::ComicPage),
            Format::Png | Format::Jpeg | Format::Gif | Format::Webp => true,
        }
    }

    /// The largest file of `format` the purpose stores.
    ///
    /// ```
    /// use platform::media::{Format, MAX_IMAGE, MAX_PDF, Purpose};
    /// assert_eq!(Purpose::ComicPage.max_bytes(Format::Pdf), MAX_PDF);
    /// assert_eq!(Purpose::ComicPage.max_bytes(Format::Png), MAX_IMAGE);
    /// ```
    pub const fn max_bytes(self, format: Format) -> usize {
        match format {
            Format::Pdf => MAX_PDF,
            _ => MAX_IMAGE,
        }
    }

    /// The largest file of any format the purpose stores.
    pub const fn max_any(self) -> usize {
        if self.takes(Format::Pdf) { MAX_PDF } else { MAX_IMAGE }
    }
}

/// What a file's bytes are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    /// PNG.
    Png,
    /// JPEG.
    Jpeg,
    /// GIF.
    Gif,
    /// WebP.
    Webp,
    /// PDF.
    Pdf,
}

/// Where a PDF's header may start (muComics' `_PDF_HEADER_WINDOW`).
const PDF_WINDOW: usize = 1024;

impl Format {
    /// The format of `bytes`, from their first bytes only: images first (an
    /// image may carry `%PDF-` in its metadata and stays an image), then a
    /// `%PDF-` header in the first 1024 bytes. SVG, HTML and anything else
    /// is `None`.
    ///
    /// ```
    /// use platform::media::Format;
    /// assert_eq!(Format::sniff(b"\x89PNG\r\n\x1a\n%PDF-"), Some(Format::Png));
    /// assert_eq!(Format::sniff(b"junk%PDF-1.7"), Some(Format::Pdf));
    /// assert_eq!(Format::sniff(b"<svg"), None);
    /// ```
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else if bytes[..bytes.len().min(PDF_WINDOW)].windows(5).any(|w| w == b"%PDF-") {
            Some(Self::Pdf)
        } else {
            None
        }
    }

    /// The extension a new key of this format gets.
    ///
    /// ```
    /// assert_eq!(platform::media::Format::Jpeg.ext(), "jpg");
    /// ```
    pub const fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Gif => "gif",
            Self::Webp => "webp",
            Self::Pdf => "pdf",
        }
    }

    /// The format a stored key's extension names; `jpeg` is read for keys
    /// Django saved before it wrote `jpg`.
    fn from_ext(ext: &str) -> Option<Self> {
        match ext {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "gif" => Some(Self::Gif),
            "webp" => Some(Self::Webp),
            "pdf" => Some(Self::Pdf),
            _ => None,
        }
    }

    /// The type the file is served as.
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
            Self::Pdf => "application/pdf",
        }
    }
}

/// A key that names a file of one purpose: `<prefix>/<uuid>.<ext>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    text: String,
    purpose: Purpose,
    format: Format,
}

impl Key {
    /// A new key for a file of `format` under a fresh uuid; `None` when
    /// the purpose does not take that format.
    ///
    /// ```
    /// use platform::media::{Format, Key, Purpose};
    /// let k = Key::new(Purpose::EventCover, Format::Png).unwrap();
    /// assert!(k.as_str().starts_with("events/covers/") && k.as_str().ends_with(".png"));
    /// assert_eq!(Key::parse(Purpose::EventCover, k.as_str()), Some(k));
    /// assert_eq!(Key::new(Purpose::EventCover, Format::Pdf), None);
    /// ```
    pub fn new(purpose: Purpose, format: Format) -> Option<Self> {
        let text = format!("{}/{}.{}", purpose.prefix(), uuid::Uuid::new_v4().hyphenated(), format.ext());
        purpose.takes(format).then_some(Self { text, purpose, format })
    }

    /// `text` as a key of `purpose`, when it is exactly that shape: the
    /// folder, one lower-case hyphenated uuid, and the lower-case extension
    /// of a format the purpose takes. No other folder, no `..`, no leading
    /// `/`, no spaces, nothing before or after.
    ///
    /// ```
    /// use platform::media::{Key, Purpose};
    /// let ok = "events/covers/0b7c3f0e-1a2b-4c3d-9e8f-001122334455.png";
    /// assert!(Key::parse(Purpose::EventCover, ok).is_some());
    /// assert!(Key::parse(Purpose::EventBanner, ok).is_none(), "another folder");
    /// assert!(Key::parse(Purpose::EventCover, "events/covers/../../settings.py").is_none());
    /// assert!(Key::parse(Purpose::EventCover, &format!("/{ok}")).is_none());
    /// ```
    pub fn parse(purpose: Purpose, text: &str) -> Option<Self> {
        let name = text.strip_prefix(purpose.prefix())?.strip_prefix('/')?;
        let (id, ext) = name.split_once('.')?;
        let format = Format::from_ext(ext).filter(|f| purpose.takes(*f))?;
        is_uuid(id).then(|| Self { text: text.to_owned(), purpose, format })
    }

    /// The key as stored.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The purpose it names a file of.
    pub const fn purpose(&self) -> Purpose {
        self.purpose
    }

    /// The format its extension names.
    pub const fn format(&self) -> Format {
        self.format
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// A lower-case hyphenated uuid: 8-4-4-4-12 hex digits.
fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

/// Whether a stored reference may be an outside URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Urls {
    /// Only keys (muComics pages, project files, posters).
    Refuse,
    /// Keys or `http(s)` URLs (event covers and banners).
    Allow,
}

/// A stored reference that passed [`parse`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stored {
    /// A file of this server.
    Key(Key),
    /// An outside `http(s)` URL, its scheme in lower case.
    Url(String),
}

impl Stored {
    /// The text to store.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Key(k) => k.as_str(),
            Self::Url(u) => u,
        }
    }
}

/// Why a reference was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// Empty text.
    #[error("File key must not be blank.")]
    Blank,
    /// An `http(s)` URL where none is allowed.
    #[error("File must be an uploaded file, not a URL.")]
    UrlNotAllowed,
    /// An `http(s)` URL with no host, a user name, spaces or control characters.
    #[error("File URL must be a valid http(s) URL.")]
    BadUrl,
    /// Not a key of this purpose.
    #[error("File key must be an uploaded file.")]
    NotAKey,
}

/// `text` as a key of `purpose`, or (with [`Urls::Allow`]) an `http(s)` URL.
///
/// ```
/// use platform::media::{Purpose, Refused, Stored, Urls, parse};
/// let url = parse(Purpose::EventCover, "HTTPS://cdn.example/a.png", Urls::Allow).unwrap();
/// assert_eq!(url, Stored::Url("https://cdn.example/a.png".into()));
/// assert_eq!(parse(Purpose::ComicPage, "https://cdn.example/a.png", Urls::Refuse), Err(Refused::UrlNotAllowed));
/// assert_eq!(parse(Purpose::EventCover, "https://user@cdn.example/a.png", Urls::Allow), Err(Refused::BadUrl));
/// assert_eq!(parse(Purpose::EventCover, "events/covers/x.png", Urls::Allow), Err(Refused::NotAKey));
/// assert_eq!(parse(Purpose::EventCover, "", Urls::Allow), Err(Refused::Blank));
/// ```
///
/// # Errors
/// [`Refused`], naming why.
pub fn parse(purpose: Purpose, text: &str, urls: Urls) -> Result<Stored, Refused> {
    if text.is_empty() {
        return Err(Refused::Blank);
    }
    if let Some(scheme) = url_scheme(text) {
        if urls == Urls::Refuse {
            return Err(Refused::UrlNotAllowed);
        }
        return outside_url(text, scheme).map(Stored::Url).ok_or(Refused::BadUrl);
    }
    Key::parse(purpose, text).map(Stored::Key).ok_or(Refused::NotAKey)
}

/// `http` or `https` when `text` starts with that scheme, in any case.
fn url_scheme(text: &str) -> Option<&'static str> {
    let starts = |p: &str| text.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p));
    if starts("https://") {
        Some("https")
    } else if starts("http://") {
        Some("http")
    } else {
        None
    }
}

/// `text` with its scheme in lower case, when it is a URL with a host, no
/// user name or password, and no spaces or control characters.
fn outside_url(text: &str, scheme: &str) -> Option<String> {
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let url = reqwest::Url::parse(text).ok()?;
    let has_host = url.host_str().is_some_and(|h| !h.is_empty());
    (has_host && url.username().is_empty() && url.password().is_none())
        .then(|| format!("{scheme}{}", &text[scheme.len()..]))
}

#[cfg(test)]
#[path = "key_tests.rs"]
mod tests;

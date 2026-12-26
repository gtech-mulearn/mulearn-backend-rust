//! Content types guessed from a file name, as Python's
//! `mimetypes.guess_type` does with its built-in table (common extensions;
//! a name outside it is `application/octet-stream`).

/// Extensions that stand for another extension pair (`.tgz` is `.tar.gz`).
const SUFFIXES: [(&str, &str); 6] = [
    (".svgz", ".svg.gz"),
    (".tgz", ".tar.gz"),
    (".taz", ".tar.gz"),
    (".tz", ".tar.gz"),
    (".tbz2", ".tar.bz2"),
    (".txz", ".tar.xz"),
];

/// Compression extensions and their `Content-Encoding`.
const ENCODINGS: [(&str, &str); 5] =
    [(".gz", "gzip"), (".Z", "compress"), (".bz2", "bzip2"), (".xz", "xz"), (".br", "br")];

/// Extension to content type.
const TYPES: [(&str, &str); 58] = [
    (".avif", "image/avif"),
    (".bmp", "image/bmp"),
    (".gif", "image/gif"),
    (".heic", "image/heic"),
    (".ico", "image/vnd.microsoft.icon"),
    (".jpe", "image/jpeg"),
    (".jpeg", "image/jpeg"),
    (".jpg", "image/jpeg"),
    (".png", "image/png"),
    (".svg", "image/svg+xml"),
    (".tif", "image/tiff"),
    (".tiff", "image/tiff"),
    (".webp", "image/webp"),
    (".pdf", "application/pdf"),
    (".json", "application/json"),
    (".js", "text/javascript"),
    (".mjs", "text/javascript"),
    (".wasm", "application/wasm"),
    (".xml", "text/xml"),
    (".xsl", "application/xml"),
    (".zip", "application/zip"),
    (".tar", "application/x-tar"),
    (".bin", "application/octet-stream"),
    (".exe", "application/octet-stream"),
    (".doc", "application/msword"),
    (".xls", "application/vnd.ms-excel"),
    (".ppt", "application/vnd.ms-powerpoint"),
    (".docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
    (".xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
    (".pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
    (".ps", "application/postscript"),
    (".eps", "application/postscript"),
    (".swf", "application/x-shockwave-flash"),
    (".sh", "application/x-sh"),
    (".tex", "application/x-tex"),
    (".css", "text/css"),
    (".csv", "text/csv"),
    (".htm", "text/html"),
    (".html", "text/html"),
    (".md", "text/markdown"),
    (".txt", "text/plain"),
    (".py", "text/x-python"),
    (".tsv", "text/tab-separated-values"),
    (".vtt", "text/vtt"),
    (".vcf", "text/x-vcard"),
    (".eml", "message/rfc822"),
    (".mht", "message/rfc822"),
    (".mhtml", "message/rfc822"),
    (".mp3", "audio/mpeg"),
    (".aac", "audio/aac"),
    (".opus", "audio/opus"),
    (".wav", "audio/x-wav"),
    (".mp4", "video/mp4"),
    (".mpeg", "video/mpeg"),
    (".mpg", "video/mpeg"),
    (".mov", "video/quicktime"),
    (".webm", "video/webm"),
    (".avi", "video/x-msvideo"),
];

/// Python's `posixpath.splitext`: the name without its extension, and the
/// extension (with its dot). Leading dots of the last part are not one.
fn split_ext(name: &str) -> (&str, &str) {
    let start = name.rfind('/').map_or(0, |i| i + 1);
    let last = &name[start..];
    let body = last.trim_start_matches('.');
    match body.rfind('.') {
        Some(i) => {
            let at = start + (last.len() - body.len()) + i;
            (&name[..at], &name[at..])
        }
        None => (name, ""),
    }
}

/// `ext` in `table`, exactly or else in lowercase (Python's order).
fn lookup(table: &[(&str, &'static str)], ext: &str) -> Option<&'static str> {
    let find = |e: &str| table.iter().find(|(k, _)| *k == e).map(|(_, v)| *v);
    find(ext).or_else(|| find(&ext.to_lowercase()))
}

/// The content type and encoding of the file called `name`
/// (`mimetypes.guess_type`).
///
/// ```
/// use platform::media::guess_type;
/// assert_eq!(guess_type("user/cover/a.PNG"), (Some("image/png"), None));
/// assert_eq!(guess_type("x.html.gz"), (Some("text/html"), Some("gzip")));
/// assert_eq!(guess_type("a.tgz"), (Some("application/x-tar"), Some("gzip")));
/// assert_eq!(guess_type(".png"), (None, None));
/// assert_eq!(guess_type("notes"), (None, None));
/// ```
pub fn guess_type(name: &str) -> (Option<&'static str>, Option<&'static str>) {
    let (mut base, mut ext) = split_ext(name);
    let joined;
    if let Some(longer) = lookup(&SUFFIXES, ext) {
        joined = format!("{base}{longer}");
        (base, ext) = split_ext(&joined);
    }
    let encoding = lookup(&ENCODINGS, ext);
    if encoding.is_some() {
        (_, ext) = split_ext(base);
    }
    (lookup(&TYPES, ext), encoding)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_split_as_python_splits_them() {
        assert_eq!(split_ext("a/b.c/d"), ("a/b.c/d", ""));
        assert_eq!(split_ext("a/.hidden"), ("a/.hidden", ""));
        assert_eq!(split_ext("a/..x.png"), ("a/..x", ".png"));
        assert_eq!(split_ext("x.tar.gz"), ("x.tar", ".gz"));
    }

    #[test]
    fn types_and_encodings_follow_mimetypes() {
        assert_eq!(guess_type("comics/chapters/a.pdf"), (Some("application/pdf"), None));
        assert_eq!(guess_type("a.Z"), (None, Some("compress")));
        assert_eq!(guess_type("a.svgz"), (Some("image/svg+xml"), Some("gzip")));
        assert_eq!(guess_type("a.JPG.BR"), (Some("image/jpeg"), Some("br")));
        assert_eq!(guess_type("page.HTM"), (Some("text/html"), None));
        assert_eq!(guess_type("a.unknown"), (None, None));
    }
}

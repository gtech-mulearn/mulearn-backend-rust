//! Tests of [`super`]: the header matrix, `304`, streaming and every path
//! that must not leave the root.

use std::time::Duration;

use axum::http::HeaderMap;
use http_body_util::BodyExt as _;

use super::*;

/// A media root with a few files, a directory and links, and one file
/// outside it; removed on drop.
struct Root {
    dir: PathBuf,
}

impl Drop for Root {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

const MTIME: i64 = 1_700_000_000;

fn root(tag: &str) -> Root {
    let dir = std::env::temp_dir().join(format!("mulearn-serve-{tag}-{}", std::process::id()));
    let media = dir.join("media");
    std::fs::create_dir_all(media.join("user/cover")).unwrap();
    let files: [(&str, &[u8]); 7] = [
        ("user/cover/u1.png", b"png-bytes"),
        ("doc.pdf", b"%PDF"),
        ("page.html", b"<script>"),
        ("logo.svg", b"<svg/>"),
        ("x.html.gz", b"gz"),
        ("logo.svg.gz", b"gz"),
        ("caf\u{e9}.png", b"e"),
    ];
    for (name, bytes) in files {
        let path = media.join(name);
        std::fs::write(&path, bytes).unwrap();
        let at = UNIX_EPOCH + Duration::from_secs(MTIME as u64);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(at).unwrap();
    }
    std::fs::write(dir.join("secret.txt"), b"outside").unwrap();
    std::os::unix::fs::symlink(dir.join("secret.txt"), media.join("leak.txt")).unwrap();
    std::os::unix::fs::symlink(media.join("doc.pdf"), media.join("inner.pdf")).unwrap();
    std::os::unix::fs::symlink(media.join("doc.pdf"), media.join("alias.html")).unwrap();
    Root { dir }
}

impl Root {
    fn store(&self) -> MediaStore {
        MediaStore::new(self.dir.join("media"), "http://b")
    }
}

async fn get(store: &MediaStore, path: &str, since: Option<&str>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let response = store.serve(path, since).await;
    let (parts, body) = response.into_parts();
    (parts.status, parts.headers, body.collect().await.unwrap().to_bytes().to_vec())
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).map(|v| v.to_str().unwrap())
}

#[tokio::test]
async fn images_are_inline_and_sandboxed() {
    let r = root("img");
    let (status, h, body) = get(&r.store(), "user/cover/u1.png", None).await;
    assert_eq!((status, body.as_slice()), (StatusCode::OK, &b"png-bytes"[..]));
    assert_eq!(header(&h, "content-type"), Some("image/png"));
    assert_eq!(header(&h, "content-length"), Some("9"));
    assert_eq!(header(&h, "last-modified"), Some("Tue, 14 Nov 2023 22:13:20 GMT"));
    assert_eq!(header(&h, "content-disposition"), Some("inline; filename=\"u1.png\""));
    assert_eq!(header(&h, "x-content-type-options"), Some("nosniff"));
    assert_eq!(header(&h, "content-security-policy"), Some(SANDBOX_CSP));
    let (_, svg, _) = get(&r.store(), "logo.svg", None).await;
    assert_eq!(header(&svg, "content-disposition"), Some("inline; filename=\"logo.svg\""));
    assert_eq!(header(&svg, "content-security-policy"), Some(SANDBOX_CSP));
}

#[tokio::test]
async fn pdfs_have_no_sandbox_and_pages_are_downloads() {
    let r = root("matrix");
    let (_, pdf, _) = get(&r.store(), "doc.pdf", None).await;
    assert_eq!(header(&pdf, "content-type"), Some("application/pdf"));
    assert_eq!(header(&pdf, "content-security-policy"), None);
    assert_eq!(header(&pdf, "content-disposition"), Some("inline; filename=\"doc.pdf\""));
    let (_, html, _) = get(&r.store(), "page.html", None).await;
    assert_eq!(header(&html, "content-type"), Some("text/html"));
    assert_eq!(header(&html, "content-disposition"), Some("attachment; filename=\"page.html\""));
    assert_eq!(header(&html, "content-security-policy"), Some(SANDBOX_CSP));
    let (_, gz, _) = get(&r.store(), "x.html.gz", None).await;
    assert_eq!(header(&gz, "content-encoding"), Some("gzip"));
    assert_eq!(header(&gz, "content-disposition"), Some("attachment; filename=\"x.html.gz\""));
    let (_, svgz, _) = get(&r.store(), "logo.svg.gz", None).await;
    assert_eq!(header(&svgz, "content-type"), Some("image/svg+xml"), "an inline type");
    assert_eq!(header(&svgz, "content-disposition"), Some("attachment; filename=\"logo.svg.gz\""), "but encoded");
    let (_, e, _) = get(&r.store(), "caf\u{e9}.png", None).await;
    assert_eq!(header(&e, "content-disposition"), Some("inline; filename*=utf-8''caf%C3%A9.png"));
}

#[tokio::test]
async fn not_modified_follows_the_file_name() {
    let r = root("304");
    let same = http_date(MTIME);
    let (status, h, body) = get(&r.store(), "user/cover/u1.png", Some(&same)).await;
    assert_eq!((status, body.len()), (StatusCode::NOT_MODIFIED, 0));
    assert_eq!(header(&h, "content-disposition"), None, "a cached image stays inline");
    assert_eq!(header(&h, "content-security-policy"), Some(SANDBOX_CSP));
    assert_eq!(header(&h, "x-content-type-options"), Some("nosniff"));
    let (_, pdf, _) = get(&r.store(), "doc.pdf", Some(&same)).await;
    assert_eq!(header(&pdf, "content-security-policy"), None);
    let (status, html, _) = get(&r.store(), "page.html", Some(&same)).await;
    assert_eq!((status, header(&html, "content-disposition")), (StatusCode::NOT_MODIFIED, Some("attachment")));
    let older = http_date(MTIME - 1);
    assert_eq!(get(&r.store(), "doc.pdf", Some(&older)).await.0, StatusCode::OK, "changed since");
    assert_eq!(get(&r.store(), "doc.pdf", Some("garbage")).await.0, StatusCode::OK, "unreadable date");
}

#[tokio::test]
async fn nothing_outside_the_root_and_no_directories() {
    let r = root("walk");
    let store = r.store();
    for path in [
        "../secret.txt",
        "user/../../secret.txt",
        "user/../doc.pdf",
        "../doc.pdf",
        "/etc/passwd",
        "leak.txt",
        "user/cover",
        "user",
        "nope.png",
    ] {
        let (status, h, body) = get(&store, path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(header(&h, "content-type"), Some("application/json"), "{path}");
        assert!(!String::from_utf8_lossy(&body).contains("outside"), "{path}");
    }
    assert_eq!(get(&store, "user\\cover\\u1.png", None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&store, "inner.pdf", None).await.0, StatusCode::OK, "a link inside the root is served");
    assert_eq!(get(&store, "user//cover/./u1.png", None).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_link_is_served_under_its_own_name() {
    let r = root("alias");
    let (status, h, body) = get(&r.store(), "alias.html", None).await;
    assert_eq!((status, body.as_slice()), (StatusCode::OK, &b"%PDF"[..]), "the target's bytes");
    assert_eq!(header(&h, "content-type"), Some("text/html"), "the type of the requested name");
    assert_eq!(header(&h, "content-disposition"), Some("attachment; filename=\"alias.html\""));
    assert_eq!(header(&h, "content-security-policy"), Some(SANDBOX_CSP));
    let (_, cached, _) = get(&r.store(), "alias.html", Some(&http_date(MTIME))).await;
    assert_eq!(header(&cached, "content-disposition"), Some("attachment"), "the same policy as the 304");
}

#[tokio::test]
async fn large_files_stream_whole() {
    let r = root("big");
    let size = WHOLE + 3;
    let big: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    std::fs::write(r.dir.join("media/big.bin"), &big).unwrap();
    let (status, h, body) = get(&r.store(), "big.bin", None).await;
    assert_eq!((status, header(&h, "content-length")), (StatusCode::OK, Some(size.to_string().as_str())));
    assert_eq!(header(&h, "content-disposition"), Some("attachment; filename=\"big.bin\""));
    assert_eq!(body, big);
}

/// The pieces `stream` sends for the first `len` bytes of a file of `size`.
async fn pieces(tag: &str, size: u64, len: u64) -> Vec<usize> {
    let r = root(tag);
    let path = r.dir.join("media/piece.bin");
    std::fs::write(&path, vec![7_u8; size as usize]).unwrap();
    let file = tokio::fs::File::open(&path).await.unwrap();
    let mut body = stream(file, len);
    let mut out = Vec::new();
    while let Some(frame) = body.frame().await {
        out.push(frame.unwrap().into_data().unwrap().len());
    }
    out
}

#[tokio::test]
async fn a_small_file_is_read_whole_and_never_past_its_promised_length() {
    let r = root("whole");
    let path = r.dir.join("media/w.bin");
    std::fs::write(&path, b"0123456789").unwrap();
    assert_eq!(whole(path.clone(), 10).await.unwrap(), &b"0123456789"[..]);
    assert_eq!(whole(path.clone(), 4).await.unwrap(), &b"0123"[..], "a file that grew is cut");
    assert_eq!(whole(path.clone(), 100).await.unwrap(), &b"0123456789"[..], "a file that shrank ends at its end");
    assert!(whole(r.dir.join("media/gone.bin"), 1).await.is_err());
    let (status, h, body) = get(&r.store(), "w.bin", None).await;
    assert_eq!(
        (status, header(&h, "content-length"), body.as_slice()),
        (StatusCode::OK, Some("10"), &b"0123456789"[..])
    );
}

#[tokio::test]
async fn a_large_file_is_streamed_a_piece_at_a_time_and_never_past_its_promised_length() {
    assert_eq!(pieces("p1", CHUNK, CHUNK).await, [CHUNK as usize], "a piece is one read");
    assert_eq!(pieces("p2", CHUNK + 1, CHUNK + 1).await, [CHUNK as usize, 1]);
    assert_eq!(pieces("p3", 10, 4).await, [4], "a file that grew is cut at the length sent");
    assert_eq!(pieces("p4", 10, 100).await, [10], "a file that shrank ends at its end");
    assert_eq!(pieces("p5", 10, 0).await, Vec::<usize>::new(), "nothing promised, nothing read");
}

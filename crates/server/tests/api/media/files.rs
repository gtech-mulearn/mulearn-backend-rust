//! `GET /muback-media/{*path}` through the full stack (W5-MDA-1): headers,
//! `304`, `HEAD`, and every path that must not leave the media root.

use axum::body::Body;
use axum::http::StatusCode;

use crate::common::{PNG, Pending, Res, TestApp, request};

async fn get(t: &TestApp, uri: &str, since: Option<&str>) -> Res {
    let mut req = request("GET", uri, None);
    if let Some(s) = since {
        req = req.header("if-modified-since", s);
    }
    t.call(req.body(Body::empty()).unwrap()).await
}

fn header<'a>(res: &'a Res, name: &str) -> Option<&'a str> {
    res.headers.get(name).map(|v| v.to_str().unwrap())
}

#[tokio::test]
async fn files_are_served_with_the_protecting_headers() {
    let Some(pending) = Pending::new(&[]).await else { return };
    let media = pending.media.clone();
    std::fs::create_dir_all(media.join("user/cover")).unwrap();
    std::fs::write(media.join("user/cover/u-1.png"), PNG).unwrap();
    std::fs::write(media.join("note.html"), b"<script>alert(1)</script>").unwrap();
    std::fs::write(media.join("doc.pdf"), b"%PDF-1.4").unwrap();
    let t = pending.start().await;

    let png = get(&t, "/muback-media/user/cover/u-1.png", None).await;
    assert_eq!((png.status, &png.bytes[..]), (StatusCode::OK, PNG));
    assert_eq!(header(&png, "content-type"), Some("image/png"));
    assert_eq!(header(&png, "content-length"), Some(PNG.len().to_string().as_str()));
    assert_eq!(header(&png, "content-disposition"), Some("inline; filename=\"u-1.png\""));
    assert_eq!(header(&png, "x-content-type-options"), Some("nosniff"));
    assert_eq!(header(&png, "content-security-policy"), Some(platform::media::SANDBOX_CSP));
    let modified = header(&png, "last-modified").unwrap().to_owned();

    let html = get(&t, "/muback-media/note.html", None).await;
    assert_eq!(header(&html, "content-disposition"), Some("attachment; filename=\"note.html\""));
    assert_eq!(header(&html, "content-type"), Some("text/html"));
    let pdf = get(&t, "/muback-media/doc.pdf", None).await;
    assert_eq!(
        (header(&pdf, "content-type"), header(&pdf, "content-security-policy")),
        (Some("application/pdf"), None)
    );

    let cached = get(&t, "/muback-media/user/cover/u-1.png", Some(&modified)).await;
    assert_eq!((cached.status, cached.bytes.len()), (StatusCode::NOT_MODIFIED, 0));
    assert_eq!(header(&cached, "content-disposition"), None);
    let cached_html = get(&t, "/muback-media/note.html", Some(&modified)).await;
    assert_eq!(header(&cached_html, "content-disposition"), Some("attachment"));

    let head = t.call(request("HEAD", "/muback-media/user/cover/u-1.png", None).body(Body::empty()).unwrap()).await;
    assert_eq!((head.status, head.bytes.len()), (StatusCode::OK, 0));
}

#[tokio::test]
async fn paths_outside_the_root_are_missing_files() {
    let Some(pending) = Pending::new(&[]).await else { return };
    let outside = pending.media.parent().unwrap().join(format!("mulearn-rs-secret-{}.txt", std::process::id()));
    std::fs::write(&outside, b"outside").unwrap();
    std::os::unix::fs::symlink(&outside, pending.media.join("link.txt")).unwrap();
    std::fs::create_dir_all(pending.media.join("user/cover")).unwrap();
    let t = pending.start().await;
    let name = outside.file_name().unwrap().to_str().unwrap();
    for uri in [
        format!("/muback-media/../{name}"),
        format!("/muback-media/%2e%2e/{name}"),
        format!("/muback-media/user/%2e%2e/%2e%2e/{name}"),
        format!("/muback-media/{}", outside.display()),
        "/muback-media/link.txt".to_owned(),
        "/muback-media/user/cover".to_owned(),
        "/muback-media/user/cover/".to_owned(),
        "/muback-media/nope.png".to_owned(),
        "/muback-media/a%00b".to_owned(),
        "/muback-media/".to_owned(),
    ] {
        let res = get(&t, &uri, None).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!((&res.json["statusCode"], res.general()), (&serde_json::json!(404), Some("Not found")), "{uri}");
        assert!(!String::from_utf8_lossy(&res.bytes).contains("outside"), "{uri}");
    }
    std::fs::remove_file(outside).unwrap();
}

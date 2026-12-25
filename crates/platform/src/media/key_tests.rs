//! Tests of the key parser (W4-EVT-22, W4-MED-1, W4-MUC-3, W4-PRJ-12).

use proptest::prelude::*;

use super::*;

const ID: &str = "0b7c3f0e-1a2b-4c3d-9e8f-001122334455";

#[test]
fn keys_parse_only_in_their_exact_shape() {
    for purpose in Purpose::ALL {
        let ok = format!("{}/{ID}.png", purpose.prefix());
        assert_eq!(Key::parse(purpose, &ok).map(|k| k.format()), Some(Format::Png), "{ok}");
        for bad in [
            format!("{}/{ID}.PNG", purpose.prefix()),
            format!("{}/{ID}.html", purpose.prefix()),
            format!("{}/{ID}.png.html", purpose.prefix()),
            format!("{}/{ID}", purpose.prefix()),
            format!("{}/{}.png", purpose.prefix(), ID.to_uppercase()),
            format!("{}/{}.png", purpose.prefix(), ID.replace('-', "")),
            format!("{}/../{ID}.png", purpose.prefix()),
            format!("{}/x/{ID}.png", purpose.prefix()),
            format!("{}//{ID}.png", purpose.prefix()),
            format!("/{}/{ID}.png", purpose.prefix()),
            format!(" {}/{ID}.png", purpose.prefix()),
            format!("{}/{ID}.png ", purpose.prefix()),
            format!("{}/{ID}.png\0", purpose.prefix()),
            format!("{}x/{ID}.png", purpose.prefix()),
            format!("{ID}.png"),
        ] {
            assert_eq!(Key::parse(purpose, &bad), None, "{bad}");
        }
    }
}

#[test]
fn only_comic_pages_take_pdfs_and_jpeg_reads_as_jpeg() {
    let pdf = |p: Purpose| Key::parse(p, &format!("{}/{ID}.pdf", p.prefix()));
    assert_eq!(pdf(Purpose::ComicPage).map(|k| k.format()), Some(Format::Pdf));
    for p in Purpose::ALL.into_iter().filter(|p| *p != Purpose::ComicPage) {
        assert_eq!(pdf(p), None, "{p:?}");
    }
    let jpeg = Key::parse(Purpose::MediaPoster, &format!("media_content/posters/{ID}.jpeg")).unwrap();
    assert_eq!((jpeg.format(), jpeg.purpose()), (Format::Jpeg, Purpose::MediaPoster));
    assert_eq!(jpeg.to_string(), format!("media_content/posters/{ID}.jpeg"));
}

#[test]
fn prefixes_are_distinct_folders() {
    for a in Purpose::ALL {
        for b in Purpose::ALL.into_iter().filter(|b| *b != a) {
            assert!(!format!("{}/", a.prefix()).starts_with(&format!("{}/", b.prefix())), "{a:?} inside {b:?}");
        }
    }
}

#[test]
fn sizes_and_types_per_format() {
    assert_eq!((Purpose::EventCover.max_any(), Purpose::ComicPage.max_any()), (MAX_IMAGE, MAX_PDF));
    assert_eq!(Purpose::ProjectLogo.max_bytes(Format::Gif), MAX_IMAGE);
    let types: Vec<_> =
        [Format::Png, Format::Jpeg, Format::Gif, Format::Webp, Format::Pdf].map(Format::content_type).into();
    assert_eq!(types, ["image/png", "image/jpeg", "image/gif", "image/webp", "application/pdf"]);
    let exts: Vec<_> = [Format::Png, Format::Jpeg, Format::Gif, Format::Webp, Format::Pdf].map(Format::ext).into();
    assert_eq!(exts, ["png", "jpg", "gif", "webp", "pdf"]);
}

#[test]
fn sniffing_reads_the_first_bytes_only() {
    assert_eq!(Format::sniff(b"\xFF\xD8\xFF\xE0"), Some(Format::Jpeg));
    assert_eq!(Format::sniff(b"GIF87a.."), Some(Format::Gif));
    assert_eq!(Format::sniff(b"GIF89a.."), Some(Format::Gif));
    assert_eq!(Format::sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some(Format::Webp));
    assert_eq!(Format::sniff(b"RIFF\0\0\0\0WAVE"), None);
    assert_eq!(Format::sniff(b"RIFF"), None);
    assert_eq!(Format::sniff(b""), None);
    assert_eq!(Format::sniff(b"%PDF"), None, "a header needs its dash");
    let mut late = vec![b'x'; 1020];
    late.extend_from_slice(b"%PDF-1.7");
    assert_eq!(Format::sniff(&late), None, "the header must start in the first 1024 bytes");
    late.drain(..2);
    assert_eq!(Format::sniff(&late), Some(Format::Pdf));
}

#[test]
fn urls_are_kept_with_a_lower_case_scheme() {
    let p = Purpose::EventCover;
    assert_eq!(parse(p, "Http://cdn.example/a b", Urls::Allow), Err(Refused::BadUrl));
    assert_eq!(parse(p, "http://", Urls::Allow), Err(Refused::BadUrl));
    assert_eq!(parse(p, "https://:pw@cdn.example/", Urls::Allow), Err(Refused::BadUrl));
    assert_eq!(parse(p, "https://cdn.example/\u{7}", Urls::Allow), Err(Refused::BadUrl));
    assert_eq!(parse(p, "http://cdn.example/a.png", Urls::Allow), Ok(Stored::Url("http://cdn.example/a.png".into())));
    assert_eq!(parse(p, "hTTp://cdn.example/a", Urls::Allow).unwrap().as_str(), "http://cdn.example/a");
    assert_eq!(parse(p, "javascript:alert(1)", Urls::Allow), Err(Refused::NotAKey));
    assert_eq!(parse(p, "file:///etc/passwd", Urls::Allow), Err(Refused::NotAKey));
    assert_eq!(parse(p, "//cdn.example/a.png", Urls::Allow), Err(Refused::NotAKey));
    let key = format!("events/covers/{ID}.webp");
    assert_eq!(parse(p, &key, Urls::Refuse).unwrap().as_str(), key);
    assert_eq!(Refused::NotAKey.to_string(), "File key must be an uploaded file.");
}

/// Any text with a path step that leaves the folder, or a folder of its
/// own, is never a key.
fn hostile() -> impl Strategy<Value = String> {
    let part = prop_oneof![
        Just("..".to_owned()),
        Just(".".to_owned()),
        Just(String::new()),
        "[a-z0-9_.-]{1,12}",
        Just(ID.to_owned()),
        Just(format!("{ID}.png")),
    ];
    (proptest::collection::vec(part, 1..6), any::<bool>())
        .prop_map(|(parts, abs)| format!("{}{}", if abs { "/" } else { "" }, parts.join("/")))
}

proptest! {
    #[test]
    fn a_parsed_key_is_always_one_plain_file_in_its_folder(text in "\\PC{0,80}", purpose in 0usize..6) {
        let purpose = Purpose::ALL[purpose];
        if let Some(key) = Key::parse(purpose, &text) {
            let name = key.as_str().strip_prefix(&format!("{}/", purpose.prefix())).unwrap();
            prop_assert!(!name.contains('/') && !name.contains("..") && !name.contains('\\'));
            prop_assert_eq!(name.len(), 36 + 1 + name.rsplit('.').next().unwrap().len());
        }
    }

    #[test]
    fn traversal_shapes_never_parse(rest in hostile(), purpose in 0usize..6) {
        let purpose = Purpose::ALL[purpose];
        let text = format!("{}/{rest}", purpose.prefix());
        let plain = rest.split('/').count() == 1 && !rest.starts_with('/');
        if !plain {
            prop_assert!(Key::parse(purpose, &text).is_none(), "{}", text);
        }
        prop_assert!(Key::parse(purpose, &rest).is_none() || rest.starts_with(purpose.prefix()), "{}", rest);
    }

    #[test]
    fn new_keys_always_parse_back(purpose in 0usize..6, format in 0usize..5) {
        let purpose = Purpose::ALL[purpose];
        let format = [Format::Png, Format::Jpeg, Format::Gif, Format::Webp, Format::Pdf][format];
        match Key::new(purpose, format) {
            Some(key) => prop_assert_eq!(Key::parse(purpose, key.as_str()), Some(key)),
            None => prop_assert!(!purpose.takes(format)),
        }
    }

    #[test]
    fn parse_never_panics_and_keeps_urls_as_given(text in "\\PC{0,120}") {
        if let Ok(Stored::Url(u)) = parse(Purpose::EventCover, &text, Urls::Allow) {
            prop_assert!(u.starts_with("http://") || u.starts_with("https://"));
            prop_assert!(u.eq_ignore_ascii_case(&text));
        }
    }
}

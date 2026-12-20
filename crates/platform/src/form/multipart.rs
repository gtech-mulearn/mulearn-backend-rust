//! Bodies of routes that take a file beside their fields (DRF's
//! `MultiPartParser`, `FormParser` and `JSONParser` together): the text
//! parts of a multipart body read as a form body, and one file part.

use axum::extract::{FromRequest, Multipart, Request};
use bytes::Bytes;
use serde_json::Value;

use super::{Body, media_type};
use crate::envelope::ApiError;
use crate::media::Upload;

/// DRF's prefix for an unreadable multipart body.
const BAD_MULTIPART: &str = "Multipart form parse error";

/// The body, and the file sent in the multipart part `file_field` (the
/// last one when repeated). JSON and form bodies have no file; other file
/// parts are skipped.
///
/// # Errors
/// 400 for an unreadable body, 415 for a content type DRF does not parse.
pub async fn read(req: Request, file_field: &str) -> Result<(Body, Option<Upload>), ApiError> {
    if media_type(req.headers()).as_deref() != Some("multipart/form-data") {
        let headers = req.headers().clone();
        let bytes = Bytes::from_request(req, &()).await.map_err(|e| ApiError::bad(e.body_text()))?;
        return Ok((Body::parse(&headers, &bytes)?, None));
    }
    let unreadable = |e: &dyn std::fmt::Display| ApiError::bad(format!("{BAD_MULTIPART} - {e}"));
    let mut form = Multipart::from_request(req, &()).await.map_err(|e| unreadable(&e))?;
    let mut body = Body { form: true, ..Body::default() };
    let mut file = None;
    while let Some(field) = form.next_field().await.map_err(|e| unreadable(&e))? {
        let name = field.name().unwrap_or_default().to_owned();
        if field.file_name().is_some() {
            if name == file_field {
                let content_type = field.content_type().unwrap_or_default().to_owned();
                file = Some(Upload { content_type, bytes: field.bytes().await.map_err(|e| unreadable(&e))? });
            }
            continue;
        }
        let text = field.text().await.map_err(|e| unreadable(&e))?;
        body.lists.entry(name.clone()).or_default().push(text.clone());
        body.data.insert(name, Value::String(text));
    }
    Ok((body, file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(content_type: &str, body: &'static str) -> Request {
        Request::builder()
            .header(http::header::CONTENT_TYPE, content_type)
            .body(axum::body::Body::from(body))
            .expect("a request")
    }

    const PARTS: &str = "--X\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\nfirst\r\n\
        --X\r\nContent-Disposition: form-data; name=\"icon\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\nPNG1\r\n\
        --X\r\nContent-Disposition: form-data; name=\"other\"; filename=\"b.txt\"\r\n\r\nskip\r\n\
        --X\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\nlast\r\n\
        --X\r\nContent-Disposition: form-data; name=\"icon\"; filename=\"c.gif\"\r\nContent-Type: image/gif\r\n\r\nGIF2\r\n--X--\r\n";

    #[tokio::test]
    async fn multipart_text_reads_as_a_form_and_the_last_named_file_is_kept() {
        let (body, file) = read(request("multipart/form-data; boundary=X", PARTS), "icon").await.expect("read");
        assert!(body.is_form());
        assert_eq!(body.get("name"), Some(&json!("last")));
        assert_eq!(body.list("name"), Some(Ok(vec![json!("first"), json!("last")])));
        assert_eq!(body.keys().collect::<Vec<_>>(), ["name"]);
        let file = file.expect("the icon");
        assert_eq!((file.content_type.as_str(), &file.bytes[..]), ("image/gif", &b"GIF2"[..]));
    }

    #[tokio::test]
    async fn other_bodies_parse_as_drf_does_with_no_file() {
        let (body, file) = read(request("application/json", r#"{"a": [1]}"#), "icon").await.expect("json");
        assert_eq!((body.get("a"), file.is_none()), (Some(&json!([1])), true));
        let (body, _) = read(request("application/x-www-form-urlencoded", "a=1&a=2"), "icon").await.expect("form");
        assert_eq!(body.get("a"), Some(&json!("2")));
        assert!(matches!(read(request("text/plain", "x"), "icon").await, Err(ApiError::Unsupported(_))));
        let broken = read(request("multipart/form-data; boundary=X", "--X\r\nnot a part"), "icon").await;
        assert!(matches!(broken, Err(ApiError::BadRequest { .. })), "{broken:?}");
    }
}

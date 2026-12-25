//! `GET meeting/report/export/{meet_id}/` (`LearningCircleReportExportAPI`,
//! views:862-971): the meeting's details, its minutes and every joined
//! attendee's report as one gzip CSV, for the meeting creator or a lead of
//! its circle.
//!
//! The file is Django's byte for byte before compression: Python's `csv`
//! with `\n` line ends, every cell on one line, and a `'` before a cell
//! that starts with `=`, `+`, `-` or `@` (this export's own guard, not
//! `platform::csv_export`'s). Attendees come by name, active accounts only.

use std::io::Write;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_ENCODING, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use flate2::Compression;
use flate2::write::GzEncoder;
use platform::auth::AuthUser;
use platform::csv_export::field;
use platform::envelope::{ApiError, ApiResult};
use platform::py;

use crate::CirclesState;
use crate::access::{self, Meeting, standing};

/// An export by someone else.
pub const NOT_EXPORTER: &str = "You do not have permission to export the report";

/// One cell as Django's `clean()` writes it: on one line, trimmed, and a
/// formula start defused.
///
/// ```
/// use circles::reports::export::clean;
/// assert_eq!(clean(" two\r\nlines\n "), "two lines");
/// assert_eq!(clean("=SUM(A1)"), "'=SUM(A1)");
/// assert_eq!(clean("-5"), "'-5");
/// assert_eq!(clean("plain"), "plain");
/// ```
pub fn clean(text: &str) -> String {
    let flat = text.replace("\r\n", " ").replace(['\n', '\r'], " ");
    let text = py::strip(&flat);
    if text.starts_with(['=', '+', '-', '@']) { format!("'{text}") } else { text.to_owned() }
}

/// [`clean`] of a column that may be `NULL`.
fn cleaned(text: Option<&str>) -> String {
    text.map(clean).unwrap_or_default()
}

/// One row as Python's `csv.writer` writes it with `\n` line ends: a row
/// of one empty cell is `""`, so it differs from an empty row.
///
/// ```
/// use circles::reports::export::row;
/// assert_eq!(row(&["a", "b,c"]), "a,\"b,c\"\n");
/// assert_eq!(row(&[""]), "\"\"\n");
/// assert_eq!(row(&[]), "\n");
/// ```
pub fn row(cells: &[&str]) -> String {
    let mut out = match cells {
        [""] => "\"\"".to_owned(),
        _ => cells.iter().map(|c| field(c)).collect::<Vec<_>>().join(","),
    };
    out.push('\n');
    out
}

/// The title as the file name holds it: letters, digits, `-` and `_`,
/// every other character `_`, and `meeting` when nothing is left.
///
/// ```
/// use circles::reports::export::safe_title;
/// assert_eq!(safe_title("Rust 101: intro!"), "Rust_101__intro");
/// assert_eq!(safe_title("??"), "meeting");
/// assert_eq!(safe_title(""), "meeting");
/// assert_eq!(safe_title("café"), "café");
/// ```
pub fn safe_title(title: &str) -> String {
    let title = if title.is_empty() { "meeting" } else { title };
    let kept: String =
        title.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let kept = kept.trim_matches('_');
    if kept.is_empty() { "meeting".to_owned() } else { kept.to_owned() }
}

/// A byte of an RFC 2047 `q` word that stands for itself.
const fn q_safe(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'!' | b'*' | b'+' | b'/')
}

/// A header value as Django sends it: Latin-1 bytes when it fits, else
/// one RFC 2047 word in UTF-8, `b` or `q`, whichever is shorter (Python's
/// `email.header.Header`).
///
/// ```
/// use circles::reports::export::header_bytes;
/// assert_eq!(header_bytes("a é"), b"a \xe9".to_vec());
/// assert_eq!(header_bytes("a\u{0d2e}"), b"=?utf-8?b?YeC0rg==?=".to_vec());
/// assert_eq!(header_bytes("abcdefghij\u{0d2e}"), b"=?utf-8?q?abcdefghij=E0=B4=AE?=".to_vec());
/// assert_eq!(header_bytes("abcdefghijklmn o\u{0d2e}"), b"=?utf-8?q?abcdefghijklmn_o=E0=B4=AE?=".to_vec());
/// ```
pub fn header_bytes(value: &str) -> Vec<u8> {
    if let Some(latin) = value.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect::<Option<Vec<u8>>>() {
        return latin;
    }
    let bytes = value.as_bytes();
    let b_len = bytes.len().div_ceil(3) * 4;
    let q_len: usize = bytes.iter().map(|b| if q_safe(*b) || *b == b' ' { 1 } else { 3 }).sum();
    if b_len < q_len {
        return format!("=?utf-8?b?{}?=", base64::engine::general_purpose::STANDARD.encode(bytes)).into_bytes();
    }
    let q: String = bytes
        .iter()
        .map(|b| match *b {
            b' ' => "_".to_owned(),
            b if q_safe(b) => char::from(b).to_string(),
            b => format!("={b:02X}"),
        })
        .collect();
    format!("=?utf-8?q?{q}?=").into_bytes()
}

#[derive(sqlx::FromRow)]
struct Attendee {
    muid: String,
    full_name: String,
    is_report_submitted: bool,
    is_lc_approved: bool,
    report_text: Option<String>,
    report_link: Option<String>,
}

/// `Yes` or `No`.
const fn yes(b: bool) -> &'static str {
    if b { "Yes" } else { "No" }
}

/// The CSV of meeting `m` of the circle `circle` in the group `ig`.
fn csv(circle: &str, ig: &str, m: &Meeting, attendees: &[Attendee]) -> String {
    let pairs: [(&str, String); 13] = [
        ("Learning Circle", clean(circle)),
        ("Interest Group", clean(ig)),
        ("Meeting Title", clean(&m.title)),
        ("Description", clean(&m.description)),
        ("Mode", clean(&m.mode)),
        ("Meeting Time", m.meet_time.format("%Y-%m-%d %H:%M:%S").to_string()),
        ("Duration (hours)", clean(&m.duration.to_string())),
        ("Place", clean(&m.meet_place)),
        ("Meet Link", cleaned(m.meet_link.as_deref())),
        ("Meet Code", clean(&m.meet_code)),
        ("Report Submitted", yes(m.is_report_submitted).to_owned()),
        ("LC Approved", yes(m.is_approved).to_owned()),
        ("Total Attendees", attendees.len().to_string()),
    ];
    let mut out = row(&["Meeting Report"]);
    for (key, value) in &pairs {
        out.push_str(&row(&[key, value]));
    }
    out.push_str(&row(&[]));
    out.push_str(&row(&["Minutes of Meeting"]));
    out.push_str(&row(&[&cleaned(m.report_text.as_deref())]));
    out.push_str(&row(&[]));
    out.push_str(&row(&["Attendee Reports"]));
    out.push_str(&row(&["MuID", "Full Name", "Report Submitted", "LC Approved", "Report", "Report Link"]));
    for a in attendees {
        let (report, link) = (cleaned(a.report_text.as_deref()), cleaned(a.report_link.as_deref()));
        let (muid, name) = (clean(&a.muid), clean(&a.full_name));
        out.push_str(&row(&[&muid, &name, yes(a.is_report_submitted), yes(a.is_lc_approved), &report, &link]));
    }
    out
}

/// `GET meeting/report/export/{meet_id}/`.
pub async fn export(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(meet_id): Path<String>,
) -> ApiResult<Response> {
    let (pool, me) = (&st.core.pool, user.id());
    let m = access::meeting(pool, &meet_id).await?;
    let circle = access::circle(pool, &m.circle_id).await?;
    if m.created_by != me && !standing(pool, &circle, me).await?.leads() {
        return Err(ApiError::bad(NOT_EXPORTER));
    }
    let ig: Option<String> = sqlx::query_scalar("SELECT name FROM interest_group WHERE id = ?")
        .bind(&circle.ig_id)
        .fetch_optional(pool)
        .await?;
    let sql = format!(
        "SELECT u.muid, u.full_name, a.is_report_submitted, a.is_lc_approved, a.report_text, a.report_link \
         FROM circle_meet_attendees a JOIN `user` u ON u.id = a.user_id WHERE a.meet_id = ? AND a.is_joined = 1 \
         AND {} ORDER BY u.full_name, a.id",
        platform::active_user!()
    );
    let attendees: Vec<Attendee> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&m.id).fetch_all(pool).await?;
    let text = csv(&circle.title, ig.as_deref().unwrap_or_default(), &m, &attendees);
    let mut gz = GzEncoder::new(Vec::new(), Compression::best());
    gz.write_all(text.as_bytes()).map_err(ApiError::internal)?;
    let gz = gz.finish().map_err(ApiError::internal)?;
    let code = if m.meet_code.is_empty() { &m.id } else { &m.meet_code };
    let name = format!("meeting_report_{}_{code}.csv", safe_title(&m.title));
    let disposition = HeaderValue::from_bytes(&header_bytes(&format!("attachment; filename=\"{name}\"")))
        .map_err(ApiError::internal)?;
    let headers = [
        (CONTENT_TYPE, HeaderValue::from_static("text/csv")),
        (CONTENT_DISPOSITION, disposition),
        (CONTENT_ENCODING, HeaderValue::from_static("gzip")),
    ];
    Ok((StatusCode::OK, headers, Body::from(gz)).into_response())
}

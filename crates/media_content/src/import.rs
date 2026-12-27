//! `POST media-content/bulk/import/` (`MediaContentBulkImportAPI`): records
//! of any show from one CSV file of at most [`MAX_ROWS`] rows.
//!
//! - Each row is checked by its show's write serializer and reported by its
//!   line number when it fails; the rows that pass are written in one
//!   transaction with their links, one audit row each and their
//!   announcements, sent in one batch.
//! - Interest groups are named, matched without regard to case or accents
//!   (W4-MED-8), all of the file's in one query; a name given twice links
//!   once (W4-MED-4).
//! - A `file` field that is text, not a file, is "File is required."
//!   (W4-MED-7).
//! - A poster cell must be an outside `http(s)` image, downloaded by the
//!   worker after the commit; any other text fails the row (W4-MED-1).
//! - `announcements_skipped` counts every imported row the announce rule
//!   left unannounced, Office Hours included (W4-MED-2).

use std::collections::{HashMap, HashSet};

use axum::extract::Request;
use axum::response::Response;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::form::multipart::read_files;
use platform::media::{MediaStore, Purpose, Refused, Stored, Urls};
use platform::permission::Permission;
use platform::py::strip;
use platform::search::fold;
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

use crate::MediaState;
use crate::announce::{self, SKIPPED_NOTE};
use crate::csv_read::{self, Row};
use crate::show::Show;
use crate::store::{self, NewRecord, summary};
use crate::write::notice;

/// Most data rows one file may hold (`MEDIA_CONTENT_BULK_IMPORT_MAX_ROWS`).
pub const MAX_ROWS: usize = 200;

/// The biggest import body.
pub const BODY_LIMIT: usize = 10 * 1024 * 1024;

/// The file types Django took (`ALLOWED_CSV_MIME_TYPES`).
const CSV_TYPES: [&str; 3] = ["text/csv", "application/csv", "application/vnd.ms-excel"];

/// A part's type as Django read it: the value before any parameter, lower case.
///
/// ```
/// assert_eq!(media_content::import::media_type(" Text/CSV ; charset=utf-8"), "text/csv");
/// ```
pub fn media_type(header: &str) -> String {
    header.split(';').next().unwrap_or_default().trim().to_ascii_lowercase()
}

/// A row Django reported as failed.
fn failed(row: usize, title: &str, reason: Value) -> Value {
    let mut out = serde_json::Map::new();
    out.insert("row".into(), json!(row));
    out.insert("title".into(), json!(title));
    out.insert("reason".into(), reason);
    Value::Object(out)
}

/// The names in an `interest_groups` cell, stripped, blanks dropped.
fn names(cell: &str) -> Vec<String> {
    cell.split(',').map(strip).filter(|n| !n.is_empty()).map(str::to_owned).collect()
}

/// The interest group id of each name the rows use, keyed by its folded
/// spelling (W4-MED-8), in one query. Of two groups whose names fold alike
/// the one with the lowest id is taken.
async fn ig_ids(pool: &MySqlPool, rows: &[Row]) -> sqlx::Result<HashMap<String, String>> {
    let mut wanted: Vec<String> = rows
        .iter()
        .filter(|r| r.get("content_type").map(strip) == Some(Show::OfficeHours.content_type()))
        .flat_map(|r| names(r.get("interest_groups").unwrap_or_default()))
        .collect();
    wanted.sort_unstable();
    wanted.dedup();
    let sql = "SELECT id, name FROM interest_group WHERE name IN ({ids}) ORDER BY id";
    let found: Vec<(String, String)> = platform::sql::fetch_in(pool, sql, &[], &wanted).await?;
    let mut by_name = HashMap::new();
    for (id, name) in found {
        by_name.entry(fold(&name)).or_insert(id);
    }
    Ok(by_name)
}

/// One row as its serializer's input (`row_data`), or the row's failure.
fn row_data(
    row: &Row,
    show: Option<Show>,
    content_type: &str,
    by_name: &HashMap<String, String>,
) -> Result<(Show, Map<String, Value>), Value> {
    let mut data: Map<String, Value> = row
        .cells
        .iter()
        .filter(|(_, v)| !strip(v).is_empty())
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    if let Some(rest) = &row.rest {
        data.insert("null".into(), rest.iter().cloned().map(Value::String).collect());
    }
    data.remove("content_type");
    let renamed = |data: &mut Map<String, Value>, from: &str, to: &str| {
        if !data.contains_key(to)
            && let Some(v) = data.remove(from)
        {
            data.insert(to.to_owned(), v);
        }
    };
    let Some(show) = show else {
        return Err(Value::String(format!(
            "Invalid or missing content_type: '{content_type}'. Must be 'office_hours', 'salt_mango_tree', \
             'inspiration_station', or 'grab_your_superpowers'."
        )));
    };
    match show {
        Show::OfficeHours => {
            renamed(&mut data, "topic", "title");
            if let Some(cell) = data.get("interest_groups").and_then(Value::as_str) {
                let names = names(cell);
                let unknown: Vec<&str> =
                    names.iter().filter(|n| !by_name.contains_key(&fold(n))).map(String::as_str).collect();
                if !unknown.is_empty() {
                    return Err(Value::String(format!("Unknown interest group name(s): {}.", unknown.join(", "))));
                }
                let ids: Vec<Value> = names.iter().map(|n| Value::String(by_name[&fold(n)].clone())).collect();
                data.insert("interest_groups".into(), Value::Array(ids));
            }
        }
        Show::SaltMangoTree | Show::InspirationStation => renamed(&mut data, "title", "topic"),
        Show::GrabYourSuperpowers => {}
    }
    Ok((show, data))
}

/// The poster URL of an Office Hours row, taken out of its input; any
/// other poster text fails the row.
fn poster_url(media: &MediaStore, data: &mut Map<String, Value>) -> Result<Option<String>, Value> {
    let Some(Value::String(text)) = data.remove("poster_thumbnail") else { return Ok(None) };
    match media.read(Purpose::MediaPoster, strip(&text), Urls::Allow) {
        Ok(Stored::Url(url)) => Ok(Some(url)),
        Ok(Stored::Key(_)) => Err(json!({"poster_thumbnail": [Refused::NotAKey.to_string()]})),
        Err(refused) => Err(json!({"poster_thumbnail": [refused.to_string()]})),
    }
}

/// `POST media-content/bulk/import/`: "Bulk import completed." and the counts.
///
/// # Errors
/// 403 without `media_content.import`; 400 for a missing, mistyped,
/// unreadable, empty or oversized file.
pub async fn import(st: MediaState, user: AuthUser, req: Request) -> ApiResult<Response> {
    let core = &st.core;
    core.permissions.require(&user, Permission::MediaContentImport).await?;
    let (_, files) = read_files(req, &["file"]).await?;
    let file = files.get("file").and_then(|f| f.last()).ok_or_else(|| ApiError::bad("File is required."))?;
    if !CSV_TYPES.contains(&media_type(&file.content_type).as_str()) {
        return Err(ApiError::bad("Invalid file type. Please upload a CSV file."));
    }
    let rows = csv_read::read(&file.bytes, MAX_ROWS + 1)
        .map_err(|_| ApiError::bad("Error reading CSV file. Ensure it is UTF-8 encoded."))?;
    if rows.is_empty() {
        return Err(ApiError::bad("CSV file is empty. No records to import."));
    }
    if rows.len() > MAX_ROWS {
        return Err(ApiError::bad(format!("CSV file has more than {MAX_ROWS} rows. Split it into smaller files.")));
    }
    let access = core.permissions.access(&user, Permission::MediaContentAnnounce).await?;
    let by_name = ig_ids(&core.pool, &rows).await?;
    let known: HashSet<String> = by_name.values().cloned().collect();
    let (mut records, mut posters, mut failures) = (Vec::new(), Vec::new(), Vec::new());
    for (i, row) in rows.iter().enumerate() {
        let line = i + 2;
        let title = row.get("title").filter(|t| !t.is_empty()).or_else(|| row.get("topic")).unwrap_or_default();
        let content_type = strip(row.get("content_type").unwrap_or_default());
        let (show, mut data) = match row_data(row, Show::from_content_type(content_type), content_type, &by_name) {
            Ok(parsed) => parsed,
            Err(reason) => {
                failures.push(failed(line, title, reason));
                continue;
            }
        };
        let url = match poster_url(&core.media, &mut data) {
            Ok(url) => url,
            Err(reason) => {
                failures.push(failed(line, title, reason));
                continue;
            }
        };
        match crate::form::read(&core.pool, show, &Body::from_json(data), false, &known).await? {
            Ok(fields) => {
                let record = NewRecord::new(show, fields, None);
                posters.extend(url.map(|u| (record.id.clone(), u)));
                records.push(record);
            }
            Err(errors) => failures.push(failed(line, title, Value::Object(errors.0))),
        }
    }
    let notices: Vec<_> = records
        .iter()
        .filter(|r| announce::allowed(r.show, &access, r.fields.interest_groups.as_deref().unwrap_or_default()))
        .map(notice)
        .collect();
    let skipped = records.len() - notices.len();
    if !records.is_empty() {
        let mut tx = core.pool.begin().await?;
        store::insert(&mut tx, &records, user.id()).await?;
        let audits = records
            .iter()
            .map(|r| {
                let new = summary(r.show.content_type(), r.fields.title.as_deref().unwrap_or_default(), r.fields.date);
                (Action::MediaContentImport, r.id.as_str(), None, Some(new))
            })
            .collect();
        store::audit(&mut tx, user.id(), audits).await?;
        let mut out = notify::dispatch::Outbox::new(core);
        let dispatches: Vec<_> = notices.iter().filter_map(|n| n.dispatch(user.id())).collect();
        out.dispatch_all(&mut tx, &dispatches).await?;
        out.commit(tx).await?;
    }
    let tasks = posters
        .iter()
        .filter_map(|(id, url)| crate::poster::task(&crate::poster::Poster::Fetch(url.clone()), id, None));
    core.celery.hand_off_all(tasks.collect(), "media_content poster");
    let mut text = "Bulk import completed.".to_owned();
    if skipped > 0 {
        text.push_str(SKIPPED_NOTE);
    }
    let response = json!({
        "success_count": records.len(),
        "failed_count": failures.len(),
        "failed_rows": failures,
        "announcements_skipped": skipped,
    });
    Ok(envelope::ok_with(&Message::general(text), &response))
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;

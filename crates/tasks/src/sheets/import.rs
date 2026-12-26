//! `POST dashboard/task/import/` (Django's `ImportTaskListCSV`): an
//! `.xlsx` workbook in the multipart field `task_list` (or `file`), at most
//! [`MAX_FILE`] bytes, read by [`platform::sheet_rows`] under the twelve
//! [`HEADERS`] with at most [`MAX_ROWS`] rows holding data. A file that is
//! not a readable workbook answers 400 (W2-TSK-34; Django: 500).
//!
//! Rows are checked in Django's order, the first failing check giving the
//! row's `error`: a hashtag ("Missing hashtag.", repeated in the file,
//! already in `task_list`), a title, then the channel, task type, level,
//! group (by name, exactly) and organisation (by code) it names, and a
//! legacy `event`. Every valid row becomes an active task of the caller in
//! one transaction. The answer is always 200: `{Success, Failed}`, each
//! failed row its cells and `error`.
//!
//! W2-TSK-32: Django checked the field values only for the whole batch,
//! so one bad `karma` created no task and answered the serializer's errors
//! as one more `Failed` item; its failed lookup rows lost their five lookup
//! cells; hashtags were compared exactly. Here each row's fields are checked
//! as the staff form checks them (lengths, `karma` and `usage_count` at
//! least 1, booleans), a bad row fails alone with `"<field>: <message>"`,
//! failed rows keep every cell, and hashtags compare as MySQL compares them
//! (W2-TSK-4).

use std::collections::{HashMap, HashSet};

use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{CharSpec, boolean_field, char_field, integer_field};
use platform::permission::Permission;
use platform::py;
use platform::search::fold;
use platform::sheet_rows::{self, Row, RowsError, Spec};
use platform::sql::{IDS, fetch_in, repeat_row};
use platform::time::now_micros;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::HEADERS;
use crate::TasksState;
use crate::dropdowns::LEGACY_EVENTS;
use crate::rules::{INT_MAX, KARMA_MIN, USAGE_MIN};

/// The most bytes one uploaded file may hold.
pub const MAX_FILE: usize = 5 * 1024 * 1024;
/// The route's body limit: the file and the multipart framing around it.
pub const BODY_LIMIT: usize = MAX_FILE + 64 * 1024;
/// The most rows with data (Django's `MAX_IMPORT_ROWS`).
pub const MAX_ROWS: usize = 5000;
/// The fields a file may come in, the first found winning (Django's).
pub const FIELDS: [&str; 2] = ["task_list", "file"];
/// No file (Django's text).
pub const NO_FILE: &str = "File not found.";
/// Rows written per `INSERT`.
const CHUNK: usize = 500;

/// What the reader keeps to.
pub const SPEC: Spec = Spec { headers: &HEADERS, unpacked: 50 * 1024 * 1024, cells: 200_000, rows: MAX_ROWS };

/// The refusal of a whole file (Django's texts where it had one).
///
/// ```
/// use platform::sheet_rows::RowsError;
/// use tasks::sheets::import::refusal;
/// assert_eq!(refusal(RowsError::Empty), "Empty csv file.");
/// assert_eq!(refusal(RowsError::Missing("karma")), "karma does not exist in the file.");
/// assert_eq!(refusal(RowsError::Rows), "File has too many rows (max 5000).");
/// ```
pub fn refusal(e: RowsError) -> String {
    match e {
        RowsError::Unreadable => "The file is not a readable .xlsx workbook.".to_owned(),
        RowsError::Unpacked => format!("A workbook may unpack to at most {} MiB.", SPEC.unpacked / (1024 * 1024)),
        RowsError::Cells => format!("A file may hold at most {} cells.", SPEC.cells),
        RowsError::Rows => format!("File has too many rows (max {MAX_ROWS})."),
        RowsError::Empty => "Empty csv file.".to_owned(),
        RowsError::Missing(key) => format!("{key} does not exist in the file."),
    }
}

/// A file over [`MAX_FILE`].
fn too_big() -> ApiError {
    ApiError::bad(format!("A file may hold at most {} MiB.", MAX_FILE / (1024 * 1024)))
}

/// The last file sent in the first of [`FIELDS`] that has one.
async fn upload(form: Result<Multipart, MultipartRejection>) -> ApiResult<Bytes> {
    let refused =
        |status: StatusCode| if status == StatusCode::PAYLOAD_TOO_LARGE { too_big() } else { ApiError::bad(NO_FILE) };
    let mut form = form.map_err(|e| refused(e.status()))?;
    let mut files: [Option<Bytes>; 2] = [None, None];
    while let Some(field) = form.next_field().await.map_err(|e| refused(e.status()))? {
        let at = FIELDS.iter().position(|f| field.name() == Some(f));
        if let Some(at) = at
            && field.file_name().is_some()
        {
            files[at] = Some(field.bytes().await.map_err(|e| refused(e.status()))?);
        }
    }
    let [first, second] = files;
    let file = first.or(second).ok_or_else(|| ApiError::bad(NO_FILE))?;
    if file.len() > MAX_FILE {
        return Err(too_big());
    }
    Ok(file)
}

/// The ids of the names each lookup column uses, by exact name.
#[derive(Debug, Default)]
pub struct Known {
    /// Hashtags already in `task_list`, folded.
    pub hashtags: HashSet<String>,
    /// Channel name to id.
    pub channels: HashMap<String, String>,
    /// Task type title to id.
    pub types: HashMap<String, String>,
    /// Level name to id.
    pub levels: HashMap<String, String>,
    /// Group name to id.
    pub igs: HashMap<String, String>,
    /// Organisation code to id.
    pub orgs: HashMap<String, String>,
}

/// A cell's text, `None` when it is blank (falsy).
fn given(row: &Row, key: &str) -> Option<String> {
    row.get(key).filter(|v| py::truthy(v)).map(py::to_str)
}

/// The texts each lookup column names in `rows`.
fn named(rows: &[Row], key: &str) -> Vec<String> {
    let set: HashSet<String> = rows.iter().filter_map(|r| given(r, key)).collect();
    set.into_iter().collect()
}

/// Reads [`Known`] for `rows`: one query per column.
async fn known(conn: &mut MySqlConnection, rows: &[Row]) -> sqlx::Result<Known> {
    let pairs = |found: Vec<(String, String)>| found.into_iter().collect::<HashMap<_, _>>();
    let tags: Vec<(String,)> = fetch_in(
        &mut *conn,
        &format!("SELECT hashtag FROM task_list WHERE hashtag IN ({IDS})"),
        &[],
        &named(rows, "hashtag"),
    )
    .await?;
    let mut out = Known { hashtags: tags.into_iter().map(|(t,)| fold(&t)).collect(), ..Known::default() };
    let lookups = [
        ("channel", "SELECT name, id FROM channel WHERE name IN ({ids})"),
        ("type", "SELECT title, id FROM task_type WHERE title IN ({ids})"),
        ("level", "SELECT name, id FROM level WHERE name IN ({ids})"),
        ("ig", "SELECT name, id FROM interest_group WHERE name IN ({ids})"),
        ("org", "SELECT code, id FROM organization WHERE code IN ({ids})"),
    ];
    for (key, sql) in lookups {
        let found = pairs(fetch_in(&mut *conn, sql, &[], &named(rows, key)).await?);
        match key {
            "channel" => out.channels = found,
            "type" => out.types = found,
            "level" => out.levels = found,
            "ig" => out.igs = found,
            _ => out.orgs = found,
        }
    }
    Ok(out)
}

/// One task to create.
#[derive(Debug, Clone, PartialEq)]
pub struct NewTask {
    /// `hashtag`, trimmed.
    pub hashtag: String,
    /// `title`, trimmed.
    pub title: String,
    /// `description`.
    pub description: Option<String>,
    /// `karma`.
    pub karma: Option<i64>,
    /// `usage_count` (1 when blank).
    pub usage_count: i64,
    /// `variable_karma` (false when blank).
    pub variable_karma: bool,
    /// Ids of the names the row gave.
    pub channel_id: Option<String>,
    /// The task type's id.
    pub type_id: String,
    /// The level's id.
    pub level_id: Option<String>,
    /// The group's id.
    pub ig_id: Option<String>,
    /// The organisation's id.
    pub org_id: Option<String>,
    /// The legacy event.
    pub event: Option<String>,
}

/// The id a lookup cell names: `Ok(None)` for a blank cell, `Err` with the
/// name when it names nothing.
fn lookup(row: &Row, key: &str, ids: &HashMap<String, String>) -> Result<Option<String>, String> {
    match given(row, key) {
        None => Ok(None),
        Some(name) => ids.get(&name).cloned().map(Some).ok_or(name),
    }
}

/// A field's refusal as a row error.
fn fail(key: &'static str) -> impl Fn(String) -> String {
    move |m| format!("{key}: {m}")
}

/// A row's checked values: hashtag, title, description, karma, usage
/// count and variable karma.
type Values = (String, String, Option<String>, Option<i64>, i64, bool);

/// The row's field values, or `"<field>: <message>"`.
fn fields(row: &Row) -> Result<Values, String> {
    let at = |key: &str| row.get(key).unwrap_or(&Value::Null);
    let hashtag = char_field(at("hashtag"), &CharSpec::text(75)).map_err(fail("hashtag"))?.unwrap_or_default();
    let title = char_field(at("title"), &CharSpec::text(75)).map_err(fail("title"))?.unwrap_or_default();
    let spec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };
    let description = char_field(at("description"), &spec).map_err(fail("description"))?;
    let int = |key: &'static str, min| match at(key) {
        Value::Null => Ok(None),
        v => integer_field(v, Some(min), Some(INT_MAX)).map(Some).map_err(fail(key)),
    };
    let karma = int("karma", KARMA_MIN)?;
    let usage_count = int("usage_count", USAGE_MIN)?.unwrap_or(1);
    let variable_karma = boolean_field(at("variable_karma"), true).map_err(fail("variable_karma"))?.unwrap_or(false);
    Ok((hashtag, title, description, karma, usage_count, variable_karma))
}

/// One row checked against `known`, after its hashtag checks.
fn check_row(row: &Row, known: &Known) -> Result<NewTask, String> {
    let channel_id = lookup(row, "channel", &known.channels).map_err(|c| format!("Invalid channel: {c}"))?;
    let type_id = lookup(row, "type", &known.types)
        .ok()
        .flatten()
        .ok_or_else(|| format!("Invalid task type: {}", py::to_str(row.get("type").unwrap_or(&Value::Null))))?;
    let level_id = lookup(row, "level", &known.levels).map_err(|l| format!("Invalid level: {l}"))?;
    let ig_id = lookup(row, "ig", &known.igs).map_err(|g| format!("Invalid interest group: {g}"))?;
    let org_id = lookup(row, "org", &known.orgs).map_err(|o| format!("Invalid organization: {o}"))?;
    let event = match row.get("event").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => {
            let text = py::to_str(v);
            if !LEGACY_EVENTS.contains(&text.as_str()) {
                return Err(format!("Invalid event: {text}"));
            }
            Some(text)
        }
    };
    let (hashtag, title, description, karma, usage_count, variable_karma) = fields(row)?;
    Ok(NewTask {
        hashtag,
        title,
        description,
        karma,
        usage_count,
        variable_karma,
        channel_id,
        type_id,
        level_id,
        ig_id,
        org_id,
        event,
    })
}

/// A failed row: its cells and `error`.
fn failed(row: &Row, error: String) -> Value {
    let mut out: Map<String, Value> = row.clone();
    out.insert("error".into(), Value::String(error));
    Value::Object(out)
}

/// The answer's item for a created task: its values and the names the row gave.
fn success(row: &Row, task: &NewTask) -> Value {
    let cell = |key: &str| row.get(key).cloned().unwrap_or(Value::Null);
    json!({
        "hashtag": task.hashtag, "title": task.title, "description": task.description, "karma": task.karma,
        "usage_count": task.usage_count, "variable_karma": task.variable_karma, "level": cell("level"),
        "channel": cell("channel"), "type": cell("type"), "ig": cell("ig"), "org": cell("org"), "event": task.event,
    })
}

/// Every row checked: the tasks to create with their answer items, and the
/// failed rows, each in file order.
pub fn check(rows: &[Row], known: &Known) -> (Vec<NewTask>, Vec<Value>, Vec<Value>) {
    let (mut tasks, mut ok, mut bad) = (Vec::new(), Vec::new(), Vec::new());
    let mut seen: HashSet<String> = HashSet::new();
    for row in rows {
        let Some(hashtag) = given(row, "hashtag") else {
            bad.push(failed(row, "Missing hashtag.".into()));
            continue;
        };
        let key = fold(py::strip(&hashtag));
        if seen.contains(&key) {
            bad.push(failed(row, format!("Duplicate hashtag in excel: {hashtag}")));
            continue;
        }
        if known.hashtags.contains(&key) {
            bad.push(failed(row, format!("Duplicate hashtag in database: {hashtag}")));
            continue;
        }
        seen.insert(key);
        if given(row, "title").is_none() {
            bad.push(failed(row, "Missing title.".into()));
            continue;
        }
        match check_row(row, known) {
            Ok(task) => {
                ok.push(success(row, &task));
                tasks.push(task);
            }
            Err(e) => bad.push(failed(row, e)),
        }
    }
    (tasks, ok, bad)
}

/// Creates `tasks` as the caller's, a chunk per statement.
async fn insert(conn: &mut MySqlConnection, tasks: &[NewTask], by: &str) -> sqlx::Result<()> {
    let now = now_micros();
    for chunk in tasks.chunks(CHUNK) {
        let sql = format!(
            "INSERT INTO task_list (id, hashtag, title, description, karma, channel_id, type_id, org_id, level_id, ig_id,
               event, active, variable_karma, usage_count, bonus_karma, is_deleted, approval_status,
               created_by, updated_by, created_at, updated_at) VALUES {}",
            repeat_row("(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, NULL, 0, 'approved', ?, ?, ?, ?)", chunk.len())
        );
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
        for t in chunk {
            q = q
                .bind(uuid::Uuid::new_v4().to_string())
                .bind(&t.hashtag)
                .bind(&t.title)
                .bind(&t.description)
                .bind(t.karma)
                .bind(&t.channel_id)
                .bind(&t.type_id)
                .bind(&t.org_id)
                .bind(&t.level_id)
                .bind(&t.ig_id)
                .bind(&t.event)
                .bind(t.variable_karma)
                .bind(t.usage_count)
                .bind(by)
                .bind(by)
                .bind(now)
                .bind(now);
        }
        q.execute(&mut *conn).await?;
    }
    Ok(())
}

/// `POST import/`.
pub async fn import(
    State(st): State<TasksState>,
    user: AuthUser,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskManage).await?;
    let file = upload(form).await?;
    let read = tokio::task::spawn_blocking(move || sheet_rows::rows(&file, &SPEC)).await.map_err(ApiError::internal)?;
    let rows = read.map_err(|e| ApiError::bad(refusal(e)))?;
    let mut tx = st.core.pool.begin().await?;
    let known = known(&mut tx, &rows).await?;
    let (tasks, ok, bad) = check(&rows, &known);
    insert(&mut tx, &tasks, user.id()).await?;
    tx.commit().await?;
    Ok(envelope::ok(&json!({"Success": ok, "Failed": bad})))
}

//! The task spreadsheets, for `task.export` and `task.import` (Admins, Fellows, Associates):
//!
//! | Route (`dashboard/task/…`) | Method | Django | Module |
//! |---|---|---|---|
//! | `csv/` | GET | `TaskListCSV` | [`export`] |
//! | `import/` | POST | `ImportTaskListCSV` | [`import`] |
//! | `base-template/` | GET | `TaskBaseTemplateAPI` | here |
//!
//! `base-template/` is the import workbook, built in memory: sheet `Sheet1`
//! with the twelve import headers, and sheet `Data Definitions` with the
//! headers `level`, `channel`, `type`, `ig`, `org`, `event` over the level
//! names (by level order), channel names, task type titles, group names,
//! organisation codes (each in id order) and the two legacy events, each
//! column from row 2. W2-TSK-33: Django opened `./excel-templates/` from the
//! working directory, so a server started elsewhere answered 500; nothing
//! here is read from disk. Its bytes are not Django's: the cells are inline
//! strings and Django's column widths and styles are not kept
//! ([`platform::sheet::workbook`]).

pub mod export;
pub mod import;

use axum::extract::State;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::permission::Permission;
use platform::sheet::{Sheet, workbook};
use serde_json::Value;

use crate::TasksState;
use crate::dropdowns::LEGACY_EVENTS;

/// The import headers, in the order Django checks them.
pub const HEADERS: [&str; 12] = [
    "hashtag",
    "title",
    "description",
    "karma",
    "usage_count",
    "variable_karma",
    "level",
    "channel",
    "type",
    "ig",
    "org",
    "event",
];

/// The template's file name (Django's).
pub const FILE_NAME: &str = "task_base_template.xlsx";

/// The headers of the reference sheet, in column order.
pub const DEFINED: [&str; 6] = ["level", "channel", "type", "ig", "org", "event"];

/// The two sheets of the template from the reference columns (in
/// [`DEFINED`] order), each a column from row 2.
///
/// ```
/// use tasks::sheets::sheets;
/// let cols = [vec!["L1".into()], vec![], vec!["Task".into(), "Event".into()], vec![], vec![], vec!["Top100".into()]];
/// let s = sheets(&cols);
/// assert_eq!((s[0].name, s[1].name), ("Sheet1", "Data Definitions"));
/// assert_eq!(s[0].rows[0].len(), 12);
/// assert_eq!(s[1].rows[1], vec!["L1".into(), serde_json::Value::Null, "Task".into(), serde_json::Value::Null, serde_json::Value::Null, "Top100".into()]);
/// assert_eq!(s[1].rows.len(), 3);
/// ```
pub fn sheets<'a>(columns: &[Vec<String>; 6]) -> [Sheet<'a>; 2] {
    let height = columns.iter().map(Vec::len).max().unwrap_or(0);
    let mut defined = vec![DEFINED.map(Value::from).to_vec()];
    for row in 0..height {
        defined.push(columns.iter().map(|c| c.get(row).map_or(Value::Null, |v| Value::from(v.as_str()))).collect());
    }
    [
        Sheet { name: "Sheet1", rows: vec![HEADERS.map(Value::from).to_vec()] },
        Sheet { name: "Data Definitions", rows: defined },
    ]
}

/// `GET base-template/`.
pub async fn base_template(State(st): State<TasksState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskImport).await?;
    let mut conn = st.core.pool.acquire().await?;
    let mut columns: [Vec<String>; 6] = Default::default();
    let queries = [
        "SELECT name FROM level ORDER BY level_order, id",
        "SELECT name FROM channel ORDER BY id",
        "SELECT title FROM task_type ORDER BY id",
        "SELECT name FROM interest_group ORDER BY id",
        "SELECT code FROM organization ORDER BY id",
    ];
    for (column, sql) in columns.iter_mut().zip(queries) {
        *column = sqlx::query_scalar(sql).fetch_all(&mut *conn).await?;
    }
    columns[5] = LEGACY_EVENTS.map(str::to_owned).to_vec();
    let bytes = workbook(&sheets(&columns)).map_err(ApiError::internal)?;
    let disposition = format!("attachment; filename=\"{FILE_NAME}\"");
    Ok(axum::response::IntoResponse::into_response((
        [
            (axum::http::header::CONTENT_TYPE, platform::sheet::XLSX.to_owned()),
            (axum::http::header::CONTENT_DISPOSITION, disposition),
        ],
        bytes,
    )))
}

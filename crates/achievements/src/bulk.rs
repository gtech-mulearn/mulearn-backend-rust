//! `POST achievement/bulk-issue/` (multipart `excel_file`, an `.xlsx` with
//! `muid` and `achievement_id` columns) and its template.
//!
//! Each row issues the achievement, or grants it when it carries a VC, as
//! manual-issue does, and reports per row in Django's shape. Unlike Django
//! the file is capped at [`MAX_ROWS`], the users and achievements are
//! loaded in set queries, the file is one transaction (no partial import),
//! and rows naming the caller are refused (W2-IGA-38, -47, Q13).

use std::collections::{HashMap, HashSet};
use std::io::Cursor;

use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use calamine::{Data, Reader, Xlsx};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::media::uploaded_file;
use platform::permission::Permission;
use platform::py;
use platform::search::fold;
use platform::sql::{IDS, fetch_in};
use serde_json::{Value, json};

use crate::AchievementsState;
use crate::admin::NOT_SELF;
use crate::board::ACTIVE;
use crate::issue::{Grant, Issue, issue, put_grant};

/// The most rows one file may issue.
pub const MAX_ROWS: usize = 2000;
/// Django's refusal of a file it cannot read.
pub const BAD_FILE: &str = "Error processing file. Check that it is a valid file and try again.";
/// Django's refusal of a sheet without both headers.
pub const BAD_HEADERS: &str = "Missing required headers. Required: ['muid', 'achievement_id']";
/// The template: openpyxl's workbook with the two headers.
pub const TEMPLATE: &[u8] = include_bytes!("../assets/achievement_bulk_import_template.xlsx");
/// The spreadsheet content type.
pub const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// One data row: its sheet row number and its two cells.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// 1-based, as the sheet shows it.
    pub row: usize,
    /// The `muid` cell.
    pub muid: Value,
    /// The `achievement_id` cell.
    pub achievement: Value,
}

/// Why a sheet is refused.
#[derive(Debug, PartialEq, Eq)]
pub enum SheetError {
    /// Not a readable workbook.
    Unreadable,
    /// Row 1 lacks `muid` or `achievement_id`.
    Headers,
    /// More than [`MAX_ROWS`] rows to issue.
    TooMany,
}

/// A cell as openpyxl reads it: whole numbers are integers.
#[allow(clippy::cast_possible_truncation)]
fn cell(d: &Data) -> Value {
    match d {
        Data::Empty => Value::Null,
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => json!(s),
        Data::Int(i) => json!(i),
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => json!(*f as i64),
        Data::Float(f) => json!(f),
        Data::Bool(b) => json!(b),
        Data::DateTime(d) => json!(d.to_string()),
        Data::Error(e) => json!(e.to_string()),
    }
}

/// The rows of the workbook's first sheet whose two cells are both
/// truthy, under the headers of row 1 (Django skips the others).
///
/// # Errors
/// [`SheetError`].
pub fn lines(bytes: &[u8]) -> Result<Vec<Line>, SheetError> {
    let mut book = Xlsx::new(Cursor::new(bytes)).map_err(|_| SheetError::Unreadable)?;
    let range = book.worksheet_range_at(0).ok_or(SheetError::Unreadable)?.map_err(|_| SheetError::Unreadable)?;
    let Some((last_row, last_col)) = range.end() else { return Err(SheetError::Headers) };
    let at = |r: u32, c: u32| range.get_value((r, c)).map_or(Value::Null, cell);
    let headers: Vec<Value> = (0..=last_col).map(|c| at(0, c)).collect();
    let column = |name: &str| headers.iter().position(|h| h.as_str() == Some(name)).and_then(|i| u32::try_from(i).ok());
    let (Some(m), Some(a)) = (column("muid"), column("achievement_id")) else { return Err(SheetError::Headers) };
    let mut out = Vec::new();
    for r in 1..=last_row {
        let (muid, achievement) = (at(r, m), at(r, a));
        if !py::truthy(&muid) || !py::truthy(&achievement) {
            continue;
        }
        if out.len() == MAX_ROWS {
            return Err(SheetError::TooMany);
        }
        out.push(Line { row: r as usize + 1, muid, achievement });
    }
    Ok(out)
}

/// The tallies and failed rows of a file.
#[derive(Debug, Default)]
struct Tally {
    issued: usize,
    granted: usize,
    failed: Vec<Value>,
}

impl Tally {
    fn fail(&mut self, line: &Line, reason: &str) {
        self.failed.push(json!({"row": line.row, "muid": line.muid, "reason": reason}));
    }
}

fn distinct(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values.filter(|v| seen.insert(v.clone())).collect()
}

/// `POST achievement/bulk-issue/`.
pub async fn bulk_issue(
    State(st): State<AchievementsState>,
    user: AuthUser,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let Some(file) = uploaded_file(form, "excel_file").await else {
        return Err(ApiError::bad("No file uploaded"));
    };
    let read = tokio::task::spawn_blocking(move || lines(&file.bytes)).await.map_err(ApiError::internal)?;
    let lines = match read {
        Ok(lines) => lines,
        Err(SheetError::Headers) => return Err(ApiError::bad(BAD_HEADERS)),
        Err(SheetError::TooMany) => return Err(ApiError::bad(format!("A file may issue at most {MAX_ROWS} rows"))),
        Err(SheetError::Unreadable) => return Err(ApiError::bad(BAD_FILE)),
    };
    let ids = distinct(lines.iter().map(|l| py::to_str(&l.achievement)));
    let muids = distinct(lines.iter().map(|l| py::to_str(&l.muid)));
    let mut tx = st.core.pool.begin().await?;
    let found: Vec<(String, String, bool)> =
        fetch_in(&mut *tx, &format!("SELECT id, name, has_vc FROM achievement WHERE id IN ({IDS})"), &[], &ids).await?;
    let achievements: HashMap<String, bool> = found.into_iter().map(|(id, _, vc)| (id, vc)).collect();
    let people: Vec<(String, String)> = fetch_in(
        &mut *tx,
        &format!("SELECT u.muid, u.id FROM `user` u WHERE u.muid IN ({IDS}) AND {ACTIVE} ORDER BY u.id FOR UPDATE"),
        &[],
        &muids,
    )
    .await?;
    let user_ids: Vec<String> = people.iter().map(|(_, id)| id.clone()).collect();
    let by_muid: HashMap<String, String> = people.into_iter().map(|(muid, id)| (fold(&muid), id)).collect();
    let holdings: Vec<(String, String)> = fetch_in(
        &mut *tx,
        &format!("SELECT user_id, achievement_id FROM user_achievements_log WHERE user_id IN ({IDS})"),
        &[],
        &user_ids,
    )
    .await?;
    let mut held: HashSet<(String, String)> = holdings.into_iter().collect();
    let rows: Vec<(String, String, String)> = fetch_in(
        &mut *tx,
        &format!("SELECT user_id, achievement_id, status FROM achievement_eligibility_grant WHERE user_id IN ({IDS})"),
        &[],
        &user_ids,
    )
    .await?;
    let mut grants: HashMap<(String, String), String> = rows.into_iter().map(|(u, a, s)| ((u, a), s)).collect();
    let mut tally = Tally::default();
    for line in &lines {
        let achievement = py::to_str(&line.achievement);
        let Some(&has_vc) = achievements.get(&achievement) else {
            tally.fail(line, "Achievement not found");
            continue;
        };
        let Some(target) = by_muid.get(&fold(&py::to_str(&line.muid))) else {
            tally.fail(line, "User not found");
            continue;
        };
        if target == user.id() {
            tally.fail(line, NOT_SELF);
            continue;
        }
        let key = (target.clone(), achievement.clone());
        if has_vc {
            if held.contains(&key) {
                tally.fail(line, "Achievement already issued");
                continue;
            }
            match grants.get(&key).map(String::as_str) {
                Some("pending") => tally.fail(line, "Already eligible"),
                status => {
                    let g = Grant { user: target, achievement: &achievement, by: user.id(), source: "bulk_issue" };
                    put_grant(&mut tx, g, status.is_some()).await?;
                    grants.insert(key, "pending".to_owned());
                    tally.granted += 1;
                }
            }
        } else if held.contains(&key) {
            tally.fail(line, "Achievement already issued or failed");
        } else {
            let by = Some(user.id());
            issue(
                &mut tx,
                Issue { user: target, achievement: &achievement, rule_version: 0, source: "admin_manual", by },
            )
            .await?;
            held.insert(key);
            tally.issued += 1;
        }
    }
    tx.commit().await?;
    Ok(envelope::ok_with(
        &Message::general("Bulk issue processing completed"),
        &json!({
            "success_count": tally.issued,
            "eligibility_granted_count": tally.granted,
            "failed_count": tally.failed.len(),
            "failed_rows": tally.failed,
        }),
    ))
}

/// `GET achievement/bulk-issue/template/`.
pub async fn template(State(st): State<AchievementsState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    Ok((
        [
            (header::CONTENT_TYPE, XLSX),
            (header::CONTENT_DISPOSITION, "attachment; filename=achievement_bulk_import_template.xlsx"),
        ],
        TEMPLATE,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_follow_their_headers_and_skip_blank_cells() {
        let got = lines(include_bytes!("../fixtures/rows.xlsx")).expect("rows");
        let want = [
            Line { row: 2, muid: json!("jo@mulearn"), achievement: json!("ach-1") },
            Line { row: 4, muid: json!(12345), achievement: json!(7) },
            Line { row: 5, muid: json!(1.5), achievement: json!("ach-2") },
            Line { row: 7, muid: json!("zed@mulearn"), achievement: json!("ach-3") },
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn sheets_without_the_headers_or_a_workbook_are_refused() {
        assert_eq!(lines(include_bytes!("../fixtures/no_header.xlsx")), Err(SheetError::Headers));
        assert_eq!(lines(TEMPLATE), Ok(Vec::new()));
        assert_eq!(lines(b"muid,achievement_id\nx,y\n"), Err(SheetError::Unreadable));
        assert_eq!(lines(b""), Err(SheetError::Unreadable));
    }

    #[test]
    fn a_file_issues_at_most_max_rows() {
        let full = lines(include_bytes!("../fixtures/max_rows.xlsx")).expect("2000 rows");
        assert_eq!((full.len(), full[MAX_ROWS - 1].row), (MAX_ROWS, MAX_ROWS + 1));
        assert_eq!(lines(include_bytes!("../fixtures/too_many.xlsx")), Err(SheetError::TooMany));
    }

    #[test]
    fn whole_numbers_read_as_integers() {
        assert_eq!(cell(&Data::Float(3.0)), json!(3));
        assert_eq!(cell(&Data::Float(-2.5)), json!(-2.5));
        assert_eq!(cell(&Data::Float(1e16)), json!(1e16));
        assert_eq!(cell(&Data::Empty), Value::Null);
        assert_eq!(cell(&Data::Bool(true)), json!(true));
    }

    #[test]
    fn repeats_are_dropped_in_order() {
        assert_eq!(distinct(["b", "a", "b", "c", "a"].into_iter().map(String::from)), ["b", "a", "c"]);
    }
}

//! `POST achievement/bulk-issue/` (multipart `excel_file`, an `.xlsx` with
//! `muid` and `achievement_id` columns) and its template.
//!
//! Each row issues the achievement, or grants it when it carries a VC, as
//! manual-issue does, and reports per row in Django's shape. Unlike Django
//! the file is capped at [`MAX_ROWS`], the users and achievements are
//! loaded in set queries, the file is one transaction (no partial import),
//! and rows naming the caller are refused (W2-IGA-38, -47, Q13).
//!
//! The sheet is read one cell at a time and capped at [`MAX_CELLS`]
//! (W2-IGA-65); the named users' rows are locked in id order, and the
//! holdings, audit rows and grants are written in a few multi-row
//! statements whatever the number of rows (W2-IGA-66).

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
use crate::issue::{Grant, Issue, insert_grants, issue_many, renew_grants};

/// The most rows one file may issue.
pub const MAX_ROWS: usize = 2000;
/// The most cells one sheet may hold, counted as they are read: room for
/// [`MAX_ROWS`] rows of a sheet with many more columns than the template's.
pub const MAX_CELLS: usize = 200_000;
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
    /// More than [`MAX_CELLS`] cells.
    TooBig,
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
    lines_within(bytes, MAX_CELLS)
}

/// [`lines`], reading at most `max_cells` cells. The sheet is read one cell
/// at a time, never as one range: a range spans every row and column from
/// the first cell to the last, so two far-apart cells would need billions.
fn lines_within(bytes: &[u8], max_cells: usize) -> Result<Vec<Line>, SheetError> {
    let mut book = Xlsx::new(Cursor::new(bytes)).map_err(|_| SheetError::Unreadable)?;
    let name = book.sheet_names().first().cloned().ok_or(SheetError::Unreadable)?;
    let mut cells = book.worksheet_cells_reader(&name).map_err(|_| SheetError::Unreadable)?;
    let mut rows = Rows::default();
    let mut read = 0;
    while let Some(c) = cells.next_cell().map_err(|_| SheetError::Unreadable)? {
        read += 1;
        if read > max_cells {
            return Err(SheetError::TooBig);
        }
        let (row, col) = c.get_position();
        rows.take(row, col, cell(&Data::from(c.get_value().clone())))?;
    }
    rows.finish()
}

/// A sheet's rows as its cells arrive, row by row: the headers of row 1,
/// then each data row's two cells.
#[derive(Debug, Default)]
struct Rows {
    headers: Vec<(u32, Value)>,
    columns: Option<(u32, u32)>,
    row: Option<u32>,
    muid: Value,
    achievement: Value,
    out: Vec<Line>,
}

impl Rows {
    /// The `muid` and `achievement_id` columns: the first of each in row 1.
    fn columns(&mut self) -> Result<(u32, u32), SheetError> {
        if let Some(found) = self.columns {
            return Ok(found);
        }
        let column = |name: &str| self.headers.iter().find(|(_, h)| h.as_str() == Some(name)).map(|(c, _)| *c);
        let (Some(m), Some(a)) = (column("muid"), column("achievement_id")) else { return Err(SheetError::Headers) };
        self.columns = Some((m, a));
        Ok((m, a))
    }

    fn take(&mut self, row: u32, col: u32, value: Value) -> Result<(), SheetError> {
        if row == 0 {
            self.headers.push((col, value));
            return Ok(());
        }
        let (m, a) = self.columns()?;
        if self.row != Some(row) {
            self.flush()?;
            self.row = Some(row);
        }
        if col == m {
            self.muid = value;
        } else if col == a {
            self.achievement = value;
        }
        Ok(())
    }

    /// Ends the current data row, kept when both its cells are truthy.
    fn flush(&mut self) -> Result<(), SheetError> {
        let (muid, achievement) = (std::mem::take(&mut self.muid), std::mem::take(&mut self.achievement));
        let Some(row) = self.row else { return Ok(()) };
        if !py::truthy(&muid) || !py::truthy(&achievement) {
            return Ok(());
        }
        if self.out.len() == MAX_ROWS {
            return Err(SheetError::TooMany);
        }
        self.out.push(Line { row: row as usize + 1, muid, achievement });
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<Line>, SheetError> {
        self.columns()?;
        self.flush()?;
        Ok(self.out)
    }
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

/// What a file writes, as (user, achievement) pairs, gathered row by row
/// and written at the end in a few statements.
#[derive(Debug, Default)]
struct Plan {
    issue: Vec<(String, String)>,
    grant: Vec<(String, String)>,
    renew: Vec<(String, String)>,
}

impl Plan {
    async fn write(&self, conn: &mut sqlx::MySqlConnection, by: &str) -> sqlx::Result<()> {
        let issues: Vec<Issue> = (self.issue.iter())
            .map(|(u, a)| Issue { user: u, achievement: a, rule_version: 0, source: "admin_manual", by: Some(by) })
            .collect();
        issue_many(&mut *conn, &issues).await?;
        let fresh: Vec<Grant> =
            self.grant.iter().map(|(u, a)| Grant { user: u, achievement: a, by, source: "bulk_issue" }).collect();
        insert_grants(&mut *conn, &fresh).await?;
        let renewed: Vec<(&str, &str)> = self.renew.iter().map(|(u, a)| (u.as_str(), a.as_str())).collect();
        renew_grants(conn, by, "bulk_issue", &renewed).await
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
        Err(SheetError::TooBig) => return Err(ApiError::bad(format!("A file may hold at most {MAX_CELLS} cells"))),
        Err(SheetError::Unreadable) => return Err(ApiError::bad(BAD_FILE)),
    };
    let ids = distinct(lines.iter().map(|l| py::to_str(&l.achievement)));
    let muids = distinct(lines.iter().map(|l| py::to_str(&l.muid)));
    let mut tx = st.core.pool.begin().await?;
    let found: Vec<(String, String, bool)> =
        fetch_in(&mut *tx, &format!("SELECT id, name, has_vc FROM achievement WHERE id IN ({IDS})"), &[], &ids).await?;
    let achievements: HashMap<String, bool> = found.into_iter().map(|(id, _, vc)| (id, vc)).collect();
    let named: Vec<(String,)> = fetch_in(&mut *tx, "SELECT id FROM `user` WHERE muid IN ({ids})", &[], &muids).await?;
    let named: Vec<String> = named.into_iter().map(|(id,)| id).collect();
    platform::db::lock_users(&mut tx, &named).await?;
    let people: Vec<(String, String)> = fetch_in(
        &mut *tx,
        &format!("SELECT u.muid, u.id FROM `user` u WHERE u.id IN ({IDS}) AND {ACTIVE}"),
        &[],
        &named,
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
    let mut plan = Plan::default();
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
                    if status.is_some() { &mut plan.renew } else { &mut plan.grant }.push(key.clone());
                    grants.insert(key, "pending".to_owned());
                    tally.granted += 1;
                }
            }
        } else if held.contains(&key) {
            tally.fail(line, "Achievement already issued or failed");
        } else {
            plan.issue.push(key.clone());
            held.insert(key);
            tally.issued += 1;
        }
    }
    plan.write(&mut tx, user.id()).await?;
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
    fn far_apart_cells_are_read_one_at_a_time() {
        let got = lines(include_bytes!("../fixtures/far.xlsx")).expect("two cells a sheet apart");
        assert_eq!(got, [Line { row: 2, muid: json!("jo@mulearn"), achievement: json!("ach-1") }]);
    }

    #[test]
    fn a_sheet_holds_at_most_max_cells() {
        let rows = include_bytes!("../fixtures/rows.xlsx");
        assert_eq!(lines_within(rows, 17).map(|l| l.len()), Ok(4));
        assert_eq!(lines_within(rows, 16), Err(SheetError::TooBig));
        let big = include_bytes!("../fixtures/too_big.xlsx");
        assert_eq!(lines(big), Err(SheetError::TooBig), "200,002 cells");
        assert_eq!(lines_within(big, MAX_CELLS + 2), Ok(Vec::new()), "cells without positions, none a row to issue");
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

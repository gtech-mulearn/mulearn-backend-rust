//! How a monthly review submit stores its row (Django
//! `monthly_review_views.py` `InternMonthlyReviewAPI.post`, the
//! `update_or_create` of a rejected review and the insert of a new one).

use chrono::NaiveDateTime;
use platform::envelope::ApiResult;
use sqlx::MySqlConnection;

use super::Row;
use super::window::Window;
use super::write::duplicate;
use crate::model::PENDING;

/// The answers a submit stores, ready to bind.
pub struct Stored<'a> {
    /// The review text.
    pub text: &'a str,
    /// The task remarks, as JSON text.
    pub remarks: String,
    /// The month's completed tasks, as JSON text.
    pub tasks: String,
    /// Blockers, if sent.
    pub blockers: Option<&'a str>,
    /// Suggestions, if sent.
    pub suggestions: Option<&'a str>,
    /// The intern.
    pub me: &'a str,
    /// The write's time.
    pub now: NaiveDateTime,
}

/// A rejected review sent again: back to PENDING with the new answers.
///
/// # Errors
/// A failed query.
pub async fn resubmit(conn: &mut MySqlConnection, old: Row, s: &Stored<'_>) -> sqlx::Result<Row> {
    sqlx::query(
        "UPDATE intern_monthly_review SET monthly_review = ?, task_remarks = CAST(? AS JSON), \
         tasks_completed = CAST(? AS JSON), blockers = ?, suggestions = ?, status = 'PENDING', reviewed_by = NULL, \
         reviewed_at = NULL, review_note = NULL, updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(s.text)
    .bind(&s.remarks)
    .bind(&s.tasks)
    .bind(s.blockers)
    .bind(s.suggestions)
    .bind(s.me)
    .bind(s.now)
    .bind(&old.id)
    .execute(conn)
    .await?;
    Ok(Row { status: PENDING.into(), reviewed_by: None, reviewed_at: None, review_note: None, ..old })
}

/// The row a first submit for window `w` creates (answers filled in later).
pub fn fresh(me: &str, team_id: Option<String>, w: &Window, now: NaiveDateTime) -> Row {
    Row {
        id: uuid::Uuid::new_v4().to_string(),
        user_id: me.to_owned(),
        team_id,
        year: i64::from(w.year),
        month: i64::from(w.month),
        period_start: w.period_start,
        period_end: w.period_end,
        tasks_completed: None,
        monthly_review: String::new(),
        task_remarks: None,
        blockers: None,
        suggestions: None,
        status: PENDING.into(),
        review_note: None,
        reviewed_by: None,
        reviewed_at: None,
        created_at: now,
        updated_at: now,
    }
}

/// Inserts `row` with the answers.
///
/// # Errors
/// The 409 when a parallel submit inserted first, or a failed query.
pub async fn insert(conn: &mut MySqlConnection, row: &Row, w: &Window, s: &Stored<'_>) -> ApiResult<()> {
    let inserted = sqlx::query(
        "INSERT INTO intern_monthly_review (id, user_id, team_id, year, month, period_start, period_end, \
         tasks_completed, monthly_review, task_remarks, blockers, suggestions, status, reviewed_by, reviewed_at, \
         review_note, created_by, created_at, updated_by, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, CAST(? AS JSON), \
         ?, CAST(? AS JSON), ?, ?, 'PENDING', NULL, NULL, NULL, ?, ?, ?, ?)",
    )
    .bind(&row.id)
    .bind(s.me)
    .bind(&row.team_id)
    .bind(w.year)
    .bind(w.month)
    .bind(w.period_start)
    .bind(w.period_end)
    .bind(&s.tasks)
    .bind(s.text)
    .bind(&s.remarks)
    .bind(s.blockers)
    .bind(s.suggestions)
    .bind(s.me)
    .bind(s.now)
    .bind(s.me)
    .bind(s.now)
    .execute(conn)
    .await;
    match inserted {
        Err(e) if e.as_database_error().is_some_and(sqlx::error::DatabaseError::is_unique_violation) => {
            Err(duplicate(w))
        }
        other => other.map(drop).map_err(Into::into),
    }
}

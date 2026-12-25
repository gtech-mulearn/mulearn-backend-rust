//! What the routes read first: the circle or meeting in the path and the
//! caller's standing in the circle (Django's `_is_lead_or_creator`,
//! `_is_member_or_creator` and `_get_meeting_or_response`, views:1192-1225).
//!
//! Every write begins with [`begin`], which locks the caller's user row
//! (ADR 0017), and then locks the circle row ([`locked_circle`]) or the
//! meeting row ([`locked_meeting`]) before it reads the links or attendee
//! rows it changes (W4-LC-5: there is no unique key on either table, so
//! two writes queue on those rows instead).

use chrono::NaiveDateTime;
use platform::db::NO_USER;
use platform::envelope::{ApiError, ApiResult, Message};
use platform::form::Errors;
use sqlx::{MySql, MySqlPool, Transaction};

/// An unknown circle (W4-LC-2: on the detail routes too).
pub const NO_CIRCLE: &str = "Learning Circle not found";
/// An unknown meeting.
pub const NO_MEETING: &str = "Meeting not found";

/// The circle columns the routes check.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Circle {
    /// `learning_circle.id`.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Its interest group.
    pub ig_id: String,
    /// Its organisation, if any.
    pub org_id: Option<String>,
    /// Its creator, who keeps every power over it.
    pub created_by: String,
}

const CIRCLE: &str = "SELECT id, title, ig_id, org_id, created_by FROM learning_circle WHERE id = ?";

/// The circle `id`, or 400 "Learning Circle not found".
///
/// # Errors
/// No such circle, or the query fails.
pub async fn circle<'c>(exec: impl sqlx::MySqlExecutor<'c>, id: &str) -> ApiResult<Circle> {
    let found: Option<Circle> = sqlx::query_as(CIRCLE).bind(id).fetch_optional(exec).await?;
    found.ok_or_else(|| ApiError::bad(NO_CIRCLE))
}

/// [`circle`], its row locked until `tx` ends.
///
/// # Errors
/// No such circle, or the query fails.
pub async fn locked_circle(tx: &mut Transaction<'_, MySql>, id: &str) -> ApiResult<Circle> {
    let sql = sqlx::AssertSqlSafe(format!("{CIRCLE} FOR UPDATE"));
    let found: Option<Circle> = sqlx::query_as(sql).bind(id).fetch_optional(&mut **tx).await?;
    found.ok_or_else(|| ApiError::bad(NO_CIRCLE))
}

/// What the caller is in a circle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Standing {
    /// The circle's creator.
    pub creator: bool,
    /// An accepted member (leads included).
    pub member: bool,
    /// An accepted lead.
    pub lead: bool,
}

impl Standing {
    /// Django's `_is_lead_or_creator`.
    ///
    /// ```
    /// use circles::access::Standing;
    /// assert!(Standing { creator: true, ..Standing::default() }.leads());
    /// assert!(Standing { member: true, lead: true, creator: false }.leads());
    /// assert!(!Standing { member: true, ..Standing::default() }.leads());
    /// ```
    #[must_use]
    pub const fn leads(self) -> bool {
        self.creator || self.lead
    }

    /// Django's `_is_member_or_creator`.
    ///
    /// ```
    /// use circles::access::Standing;
    /// assert!(Standing { creator: true, ..Standing::default() }.belongs());
    /// assert!(Standing { member: true, ..Standing::default() }.belongs());
    /// assert!(!Standing::default().belongs());
    /// ```
    #[must_use]
    pub const fn belongs(self) -> bool {
        self.creator || self.member
    }
}

/// `user`'s standing in `circle`: one query for the accepted links.
///
/// # Errors
/// The query fails.
pub async fn standing<'c>(exec: impl sqlx::MySqlExecutor<'c>, circle: &Circle, user: &str) -> sqlx::Result<Standing> {
    standing_of(exec, &circle.id, &circle.created_by, user).await
}

/// [`standing`] in the circle `circle` created by `creator`.
///
/// # Errors
/// The query fails.
pub async fn standing_of<'c>(
    exec: impl sqlx::MySqlExecutor<'c>,
    circle: &str,
    creator: &str,
    user: &str,
) -> sqlx::Result<Standing> {
    let lead: Option<i64> = sqlx::query_scalar(
        "SELECT CAST(MAX(COALESCE(`lead`, 0)) AS SIGNED) FROM user_circle_link \
         WHERE circle_id = ? AND user_id = ? AND accepted = 1",
    )
    .bind(circle)
    .bind(user)
    .fetch_one(exec)
    .await?;
    Ok(Standing { creator: creator == user, member: lead.is_some(), lead: lead == Some(1) })
}

/// The meeting columns the routes read.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
#[expect(clippy::struct_excessive_bools, reason = "the table's flag columns")]
pub struct Meeting {
    /// `circle_meeting_log.id`.
    pub id: String,
    /// Its circle.
    pub circle_id: String,
    /// The code attendees type to join.
    pub meet_code: String,
    /// Its title.
    pub title: String,
    /// Its description.
    pub description: String,
    /// `online` or `offline`.
    pub mode: String,
    /// Whether attendees report.
    pub is_report_needed: bool,
    /// What the report is about.
    pub report_description: Option<String>,
    /// Latitude (0 online).
    pub coord_x: f32,
    /// Longitude (0 online).
    pub coord_y: f32,
    /// The venue, or the platform of an online meeting.
    pub meet_place: String,
    /// The online meeting's link.
    pub meet_link: Option<String>,
    /// The start, UTC.
    pub meet_time: NaiveDateTime,
    /// Hours.
    pub duration: i32,
    /// The meeting creator has submitted the minutes.
    pub is_report_submitted: bool,
    /// Never written by any code (W4-LC-9), read as Django reads it.
    pub is_approved: bool,
    /// The minutes.
    pub report_text: Option<String>,
    /// The meeting creator.
    pub created_by: String,
    /// Repeats.
    pub is_recurring: bool,
    /// `weekly` or `monthly`.
    pub recurrence_type: Option<String>,
    /// The day of the week (1-7) or of the month (1-28).
    pub recurrence: Option<i32>,
}

const MEETING: &str = "SELECT id, circle_id, meet_code, title, description, mode, is_report_needed, \
                       report_description, coord_x, coord_y, meet_place, meet_link, meet_time, duration, \
                       is_report_submitted, is_approved, report_text, created_by, is_recurring, recurrence_type, \
                       recurrence FROM circle_meeting_log WHERE id = ?";

/// The meeting `id`, or 400 "Meeting not found".
///
/// # Errors
/// No such meeting, or the query fails.
pub async fn meeting<'c>(exec: impl sqlx::MySqlExecutor<'c>, id: &str) -> ApiResult<Meeting> {
    let found: Option<Meeting> = sqlx::query_as(MEETING).bind(id).fetch_optional(exec).await?;
    found.ok_or_else(|| ApiError::bad(NO_MEETING))
}

/// [`meeting`], its row locked until `tx` ends.
///
/// # Errors
/// No such meeting, or the query fails.
pub async fn locked_meeting(tx: &mut Transaction<'_, MySql>, id: &str) -> ApiResult<Meeting> {
    let sql = sqlx::AssertSqlSafe(format!("{MEETING} FOR UPDATE"));
    let found: Option<Meeting> = sqlx::query_as(sql).bind(id).fetch_optional(&mut **tx).await?;
    found.ok_or_else(|| ApiError::bad(NO_MEETING))
}

/// A transaction with the caller's user row locked; 400 "User not found"
/// when the account is suspended or gone meanwhile.
///
/// # Errors
/// The account is not active, or a query fails.
pub async fn begin(pool: &MySqlPool, user: &str) -> ApiResult<Transaction<'static, MySql>> {
    let mut tx = pool.begin().await?;
    if !platform::db::lock_user(&mut tx, user).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    Ok(tx)
}

/// Now, to the second: every time column here is `DATETIME(0)`, which
/// MySQL would round.
pub fn now() -> NaiveDateTime {
    platform::time::whole_second(platform::time::now_micros())
}

/// `CustomResponse(general_message=text, response=serializer.errors)`: a
/// serializer's field errors under one general line.
pub fn failed(text: &str, errors: Errors) -> ApiError {
    ApiError::BadRequest {
        message: Box::new(Message::general(text)),
        response: Box::new(serde_json::Value::Object(errors.0)),
    }
}

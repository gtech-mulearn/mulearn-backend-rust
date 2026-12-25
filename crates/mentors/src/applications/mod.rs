//! The applicant's own routes (Django `MentorRegistrationAPI`,
//! `MentorStatusAPI`, `MentorChangeCompanyAPI`, `MentorPreferredIgAPI`,
//! mentor_views.py:37-288, 856-1191), and what they share: the applicant's
//! view of one application and the notices a new application sends.

pub mod change;
pub mod register;
pub mod update;

use axum::extract::State;
use axum::response::Response;
use chrono::NaiveDateTime;
use notify::dispatch::Outbox;
use notify::write::Note;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::MentorsState;
use crate::model::{PENDING, REJECTED};
use crate::notes;
use crate::rows::{self, AppRow};

/// The applicant's form data for one of their applications
/// (`_own_application_data`): the register shape, the review state, the
/// organisation's title, the saved groups with their status (deleted ones
/// left out), LinkedIn and the times.
///
/// # Errors
/// A failed query.
pub async fn own_json(conn: &mut MySqlConnection, app: &AppRow) -> sqlx::Result<Value> {
    let profile = rows::profile_fields(&mut *conn, &app.user_id).await?;
    let mut data = rows::register_json(app, &profile);
    let saved = app.igs();
    let groups: Vec<(String, String)> = if saved.is_empty() {
        Vec::new()
    } else {
        platform::sql::fetch_in(
            &mut *conn,
            "SELECT id, status FROM interest_group WHERE id IN ({ids}) ORDER BY id",
            &[],
            &saved,
        )
        .await?
    };
    let linkedin: Option<Option<String>> =
        sqlx::query_scalar("SELECT linkedin FROM socials WHERE user_id = ? ORDER BY id LIMIT 1")
            .bind(&app.user_id)
            .fetch_optional(&mut *conn)
            .await?;
    let rejected = app.status == REJECTED;
    if let Value::Object(map) = &mut data {
        map.insert("status".into(), json!(app.status));
        map.insert("editable".into(), json!(app.status == PENDING || rejected));
        map.insert("rejection_reason".into(), json!(if rejected { app.verification_note.clone() } else { None }));
        map.insert("company".into(), json!(app.org_name));
        map.insert(
            "preferred_igs".into(),
            Value::Array(groups.into_iter().map(|(id, status)| json!({"id": id, "status": status})).collect()),
        );
        map.insert("linkedin".into(), json!(linkedin.flatten()));
        map.insert("created_at".into(), json!(drf_datetime(app.created_at)));
        map.insert("updated_at".into(), json!(drf_datetime(app.updated_at)));
    }
    Ok(data)
}

/// The application `id` of `user_id` (`select_for_update` when `lock`).
///
/// # Errors
/// A failed query.
pub async fn own_app(conn: &mut MySqlConnection, user_id: &str, id: &str, lock: bool) -> sqlx::Result<Option<AppRow>> {
    let sql = format!("{} WHERE a.id = ? AND a.user_id = ?{}", rows::APP_SELECT, if lock { " FOR UPDATE" } else { "" });
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).bind(user_id).fetch_optional(conn).await
}

/// One row of `status/`.
#[derive(sqlx::FromRow)]
struct StatusRow {
    id: String,
    status: String,
    mentor_tier: String,
    organization: Option<String>,
    verified_by: Option<String>,
    verified_at: Option<NaiveDateTime>,
    created_at: NaiveDateTime,
    verification_note: Option<String>,
}

/// GET `status/` (`MentorStatusAPI`): every application of the caller,
/// newest first. `organization` is the application's own organisation
/// (W4-MEN-20), in the same query.
///
/// # Errors
/// 404 without applications, or a failed query.
pub async fn status(State(st): State<MentorsState>, user: AuthUser) -> ApiResult<Response> {
    let rows: Vec<StatusRow> = sqlx::query_as(
        "SELECT a.id, a.status, a.mentor_tier, o.title AS organization, v.full_name AS verified_by, a.verified_at, \
         a.created_at, a.verification_note FROM mentor_application a LEFT JOIN organization o ON o.id = a.org_id \
         LEFT JOIN `user` v ON v.id = a.verified_by_id WHERE a.user_id = ? ORDER BY a.created_at DESC, a.id DESC",
    )
    .bind(user.id())
    .fetch_all(&st.core.pool)
    .await?;
    if rows.is_empty() {
        return Err(ApiError::coded(404, "No mentor requests found for your account."));
    }
    let list: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let mut item = json!({
                "id": r.id,
                "status": r.status,
                "mentor_tier": r.mentor_tier,
                "organization": r.organization,
                "verified_by": r.verified_by,
                "verified_at": r.verified_at.map(drf_datetime),
                "created_at": drf_datetime(r.created_at),
            });
            if r.status == REJECTED {
                item["rejection_reason"] = json!(r.verification_note);
            }
            item
        })
        .collect();
    Ok(ok_with(&Message::general("Successfully retrieved all mentor application statuses."), &list))
}

/// A notice from the applicant `(id, name)` to `to`, with the
/// "View Application" button.
pub(crate) async fn tell(
    out: &mut Outbox,
    conn: &mut MySqlConnection,
    to: &[String],
    from: &str,
    text: (&str, &str),
    url: &str,
) -> sqlx::Result<()> {
    let note =
        Note { title: text.0, description: text.1, button: Some("View Application"), url: Some(url), created_by: from };
    notes::send(out, conn, to, &note).await
}

/// `notify_ig_leads` for each of `igs`: "New IG Mentor Application" to the
/// group's leads, linking the application.
///
/// # Errors
/// A failed query or write.
pub(crate) async fn tell_ig_leads(
    st: &MentorsState,
    out: &mut Outbox,
    conn: &mut MySqlConnection,
    applicant: (&str, &str),
    app_id: &str,
    igs: &[String],
) -> sqlx::Result<()> {
    let url = format!("{}/dashboard/mentor/applications/{app_id}/", st.core.settings.fr_domain_name);
    for (ig_name, lead) in notes::ig_leads(&mut *conn, igs).await? {
        let text = format!("{} has applied to be a mentor for {ig_name}.", applicant.1);
        tell(out, conn, &[lead], applicant.0, ("New IG Mentor Application", &text), &url).await?;
    }
    Ok(())
}

/// The full name of `user_id` (`""` when the row is gone).
///
/// # Errors
/// A failed query.
pub(crate) async fn name_of(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<String> {
    let name: Option<String> =
        sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?").bind(user_id).fetch_optional(conn).await?;
    Ok(name.unwrap_or_default())
}

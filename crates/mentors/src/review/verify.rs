//! `PATCH verify/{id}/`: approve or reject an application (Django
//! `MentorVerifyAPI`, mentor_views.py:728-829, and `MentorVerifySerializer`,
//! serializers.py:843-1084).
//!
//! Every check runs on the locked row. Who may decide is
//! [`access::can_decide`]; a caller who may not learns nothing about
//! whether the application exists (W4-MEN-31). An application that was
//! revoked is final (W4-MEN-2). Approval goes through
//! [`grant::approve_as_stored`], which keeps the stored `preferred_ig_ids`
//! as Django did, and replaces the user's other approved application of the
//! tier (Q3).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use notify::write::Note;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::{Body, Errors, REQUIRED};
use platform::permission::Permission;
use platform::time::{now_micros, py_str_datetime, whole_second};
use serde_json::json;
use sqlx::MySqlConnection;

use crate::access::{self, Decided};
use crate::model::{self, APPROVED, ENTITY, GRANT_REVOKED, REJECTED, Tier};
use crate::{MentorsState, grant, notes};

/// The refusal of a caller who may not decide.
pub const NOT_ALLOWED: &str = "You are not authorized to verify this mentor application.";
/// The refusal of the applicant.
pub const OWN: &str = "You cannot verify your own mentor application.";
/// A revoked application cannot be decided again (W4-MEN-2).
pub const REVOKED: &str = "This mentor application has already been revoked.";
/// A rejection without a note.
pub const NOTE_REQUIRED: &str = "Verification note is required when rejecting.";
/// The open job application guard of a company mentor.
pub const JOB_CONFLICT: &str = "This user has an open job application to this company and cannot be granted \
                                Company Mentor status until that application is resolved.";

/// The decision a body asks for: `(status, note)`.
///
/// # Errors
/// DRF's field errors.
pub fn decision(body: &Body) -> Result<(&'static str, Option<String>), Errors> {
    let mut errors = Errors::default();
    let status = match body.get("status") {
        None => {
            errors.add("status", REQUIRED);
            None
        }
        Some(serde_json::Value::Null) => {
            errors.add("status", platform::form::NULL);
            None
        }
        Some(v) => {
            let shown = platform::py::to_str(v);
            let found = [APPROVED, REJECTED].into_iter().find(|s| *s == shown);
            if found.is_none() {
                errors.add("status", format!("\"{shown}\" is not a valid choice."));
            }
            found
        }
    };
    let note = match crate::form::text(body, "verification_note", 500, false) {
        Ok(n) => n,
        Err(e) => {
            errors.add("verification_note", e);
            None
        }
    };
    match status {
        Some(s) if errors.is_empty() => {
            if s == REJECTED && note.as_deref().is_none_or(str::is_empty) {
                errors.add("non_field_errors", NOTE_REQUIRED);
                return Err(errors);
            }
            Ok((s, note))
        }
        _ => Err(errors),
    }
}

/// The "already decided" message: who decided, named as Django does.
async fn already(conn: &mut MySqlConnection, app: &Decided) -> sqlx::Result<String> {
    let actor: Option<(String, String)> = sqlx::query_as(
        "SELECT u.id, u.full_name FROM mentor_application a JOIN `user` u \
         ON u.id = COALESCE(a.verified_by_id, a.updated_by_id) WHERE a.id = ?",
    )
    .bind(&app.id)
    .fetch_optional(&mut *conn)
    .await?;
    let name = match actor {
        Some((id, name)) if access::manages_company(conn, &id, app).await? => format!("the company owner, {name}"),
        Some((_, name)) => name,
        None => "an administrator".to_owned(),
    };
    Ok(format!("This mentor application has already been {} by {name}.", app.status.to_lowercase()))
}

/// Whether the applicant has an open job application to a company of the
/// organisation.
async fn job_conflict(conn: &mut MySqlConnection, user_id: &str, org_id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_job_application ja JOIN company_jobs j ON j.id = ja.job_id \
         JOIN company c ON c.id = j.company_id WHERE ja.user_id = ? AND c.org_id = ? \
         AND ja.status IN ('Pending', 'In-Review', 'Shortlisted', 'Interview'))",
    )
    .bind(user_id)
    .bind(org_id)
    .fetch_one(conn)
    .await
}

/// The company name a company-mentor notice shows.
async fn company_name(conn: &mut MySqlConnection, org_id: Option<&str>) -> sqlx::Result<String> {
    let name: Option<String> = sqlx::query_scalar(
        "SELECT COALESCE((SELECT c.name FROM company c WHERE c.org_id = o.id ORDER BY c.created_at, c.id LIMIT 1), \
         o.title) FROM organization o WHERE o.id = ?",
    )
    .bind(org_id)
    .fetch_optional(conn)
    .await?;
    Ok(name.unwrap_or_else(|| "the company".to_owned()))
}

/// The locked application `id`, once the caller may decide it and it is
/// still open.
async fn open_for(conn: &mut MySqlConnection, user_id: &str, admin: bool, id: &str) -> ApiResult<Decided> {
    let sql = format!("SELECT {} FROM mentor_application a WHERE a.id = ? FOR UPDATE", Decided::COLUMNS);
    let found: Option<Decided> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(&mut *conn).await?;
    let Some(app) = found else {
        return Err(if admin {
            ApiError::coded(404, model::NO_APPLICATION)
        } else {
            ApiError::coded(403, NOT_ALLOWED)
        });
    };
    if app.user_id.eq_ignore_ascii_case(user_id) {
        return Err(ApiError::coded(403, OWN));
    }
    if !access::can_decide(conn, user_id, admin, &app).await? {
        return Err(ApiError::coded(403, NOT_ALLOWED));
    }
    if app.status == GRANT_REVOKED {
        return Err(ApiError::bad(REVOKED));
    }
    if app.status == APPROVED || app.status == REJECTED {
        return Err(ApiError::bad(already(conn, &app).await?));
    }
    Ok(app)
}

/// Writes the decision: the approval with its grants, or the rejection.
async fn apply(
    conn: &mut MySqlConnection,
    app: &Decided,
    actor: &str,
    status: &str,
    note: Option<&str>,
) -> ApiResult<crate::links::Changed> {
    let tier = Tier::parse(&app.mentor_tier);
    let igs = app.igs();
    if status == REJECTED {
        sqlx::query(
            "UPDATE mentor_application SET status = 'REJECTED', verification_note = ?, updated_by_id = ?, \
             updated_at = ? WHERE id = ?",
        )
        .bind(note)
        .bind(actor)
        .bind(whole_second(now_micros()))
        .bind(&app.id)
        .execute(&mut *conn)
        .await?;
        return Ok(crate::links::Changed::default());
    }
    if !igs.is_empty() {
        let n = crate::igs::effective(&mut *conn, &app.user_id, &igs, Some(&app.id)).await?.len();
        if n > model::MAX_PREFERRED_IGS {
            let mut e = Errors::default();
            e.add("non_field_errors", model::over_cap("Approving this application would give the mentor", n));
            return Err(e.into_message_error());
        }
    }
    if let (Some(Tier::Company), Some(org)) = (tier, app.org_id.as_deref())
        && job_conflict(&mut *conn, &app.user_id, org).await?
    {
        return Err(ApiError::bad(JOB_CONFLICT));
    }
    let Some(tier) = tier else { return Err(ApiError::internal(anyhow::anyhow!("unknown tier"))) };
    let a = grant::Approve {
        app_id: &app.id,
        user_id: &app.user_id,
        tier,
        org_id: app.org_id.as_deref(),
        igs: &igs,
        actor,
        supersede: true,
    };
    // The stored list stays as it is: a stored `[]` stays `[]`.
    Ok(grant::approve_as_stored(conn, &a).await?)
}

/// The `MENTOR_VERIFY` audit row; returns the actor's and the applicant's
/// names.
async fn record(
    conn: &mut MySqlConnection,
    app: &Decided,
    actor: &str,
    status: &str,
) -> sqlx::Result<(String, String)> {
    let row: (String, String, Option<String>, Option<chrono::NaiveDateTime>) = sqlx::query_as(
        "SELECT COALESCE((SELECT full_name FROM `user` WHERE id = ?), ''), \
         COALESCE((SELECT full_name FROM `user` WHERE id = a.user_id), ''), a.verification_note, a.verified_at \
         FROM mentor_application a WHERE a.id = ?",
    )
    .bind(actor)
    .bind(&app.id)
    .fetch_one(&mut *conn)
    .await?;
    let (actor_name, applicant, stored_note, verified_at) = row;
    let entry = Entry {
        action: Action::MentorVerify,
        actor_id: actor,
        subject_id: Some(&app.user_id),
        ig_id: None,
        entity_name: ENTITY,
        entity_id: &app.id,
        old_data: None,
        new_data: Some(json!({
            "status": status,
            "mentor_tier": app.mentor_tier,
            "verification_note": stored_note,
            "verified_at": verified_at.map(py_str_datetime),
        })),
        remarks: Some(format!(
            "{} application for {applicant} was {} by {actor_name}.",
            app.mentor_tier,
            status.to_lowercase()
        )),
    };
    audit::record(conn, entry).await?;
    Ok((actor_name, applicant))
}

/// Who hears of a decision: the company's decision notice and the typed
/// notice for a company mentor, else the other Admins.
async fn announce(
    st: &MentorsState,
    out: &mut Outbox,
    conn: &mut MySqlConnection,
    app: &Decided,
    actor: (&str, &str, bool),
    applicant: &str,
    status: &str,
) -> sqlx::Result<()> {
    let (actor_id, actor_name, admin) = actor;
    let tier = Tier::parse(&app.mentor_tier);
    if tier == Some(Tier::Company) && app.org_id.is_some() {
        notes::company_decision(out, &mut *conn, (actor_id, actor_name), applicant, &status.to_lowercase()).await?;
        let kind = if status == APPROVED {
            Kind::CompanyMentorApplicationApproved
        } else {
            Kind::CompanyMentorApplicationRejected
        };
        let name = company_name(&mut *conn, app.org_id.as_deref()).await?;
        let d = Dispatch::new(kind, Audience::User(&app.user_id), json!({"company_name": name}))
            .about(&app.id)
            .occurrence("1")
            .by(actor_id);
        out.dispatch(conn, &d).await?;
        return Ok(());
    }
    let (title, description) = if status == REJECTED {
        let tier_name = if tier == Some(Tier::Ig) { "IG" } else { "Campus" };
        (
            format!("{tier_name} Mentor Application Rejected"),
            format!("{actor_name} has rejected the {} mentor application for {applicant}.", tier_name.to_lowercase()),
        )
    } else if tier == Some(Tier::Ig) && !admin {
        (
            "IG Mentor Application Approved".to_owned(),
            format!("{actor_name} approved the IG mentor application for {applicant}."),
        )
    } else {
        return Ok(());
    };
    let link = format!("{}/dashboard/mentor/applications/{}/", st.core.settings.fr_domain_name, app.id);
    let to = notes::admins(&mut *conn, (status == REJECTED).then_some(actor_id)).await?;
    let note = Note {
        title: &title,
        description: &description,
        button: Some("View Details"),
        url: Some(&link),
        created_by: actor_id,
    };
    notes::send(out, conn, &to, &note).await
}

/// `PATCH verify/{id}/`.
///
/// # Errors
/// 403 for a caller who may not decide, Django's 400s, or a failed query.
pub async fn verify(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let admin = st.core.permissions.everywhere(&user, Permission::MentorVerify).await?;
    let mut tx = st.core.pool.begin().await?;
    let app = open_for(&mut tx, user.id(), admin, &id).await?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let (status, note) = decision(&body).map_err(Errors::into_message_error)?;
    let changed = apply(&mut tx, &app, user.id(), status, note.as_deref()).await?;
    let (actor_name, applicant) = record(&mut tx, &app, user.id(), status).await?;
    let mut out = Outbox::new(&st.core);
    announce(&st, &mut out, &mut tx, &app, (user.id(), &actor_name, admin), &applicant, status).await?;
    out.commit(tx).await?;
    changed.sync(&st.core).await;
    Ok(ok_message(format!("Mentor status updated to {status} successfully.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_body as body;

    #[test]
    fn decisions_follow_the_serializer() {
        assert_eq!(decision(&body(json!({"status": "APPROVED"}))), Ok((APPROVED, None)));
        let e = decision(&body(json!({"status": "REJECTED"}))).unwrap_err();
        assert_eq!(e.0["non_field_errors"][0], NOTE_REQUIRED);
        let e = decision(&body(json!({"status": "approved"}))).unwrap_err();
        assert_eq!(e.0["status"][0], "\"approved\" is not a valid choice.");
        assert_eq!(decision(&body(json!({}))).unwrap_err().0["status"][0], REQUIRED);
        let ok = decision(&body(json!({"status": "REJECTED", "verification_note": " no "}))).unwrap();
        assert_eq!(ok, (REJECTED, Some("no".into())));
        let e = decision(&body(json!({"status": "REJECTED", "verification_note": "<script>"}))).unwrap_err();
        assert_eq!(e.0["verification_note"][0], crate::form::SCRIPT);
    }
}

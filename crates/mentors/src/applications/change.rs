//! Change requests on an approved application (Django
//! `MentorChangeCompanyAPI`, `MentorPreferredIgAPI`, mentor_views.py:856-1191):
//! a new PENDING application the usual decider reviews; the approved one
//! keeps working until then.
//!
//! `change-company/` is for company mentors and company organisations only
//! (W4-MEN-12). The notices go out in the route's transaction.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::Outbox;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::db::lock_user;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::{Body, Errors};
use serde_json::json;
use sqlx::MySqlConnection;

use super::{name_of, tell, tell_ig_leads};
use crate::grant::{self, NewApplication};
use crate::model::{ENTITY, MAX_PREFERRED_IGS, NOMINATION_EXPIRY_DAYS, PENDING, Tier};
use crate::rows::{self, APP_SELECT, AppRow};
use crate::{MentorsState, access, igs, notes};

/// `PATCH <id>/preferred-igs/` and `GET` without such an application.
const NO_APPROVED: &str = "No approved mentor application found with this ID for your account.";

/// The register shape of application `id` after the commit.
async fn register_view(st: &MentorsState, id: &str) -> ApiResult<serde_json::Value> {
    let mut conn = st.core.pool.acquire().await?;
    let app = rows::app_by_id(&mut conn, id).await?.ok_or_else(|| ApiError::internal(anyhow::anyhow!("lost {id}")))?;
    let profile = rows::profile_fields(&mut conn, &app.user_id).await?;
    Ok(rows::register_json(&app, &profile))
}

/// The caller's newest approved application of `tier`, locked.
async fn newest_approved(
    conn: &mut MySqlConnection,
    user_id: &str,
    tier: Option<Tier>,
) -> sqlx::Result<Option<AppRow>> {
    let sql = format!(
        "{APP_SELECT} WHERE a.user_id = ? AND a.status = 'APPROVED' AND (? IS NULL OR a.mentor_tier = ?) \
         ORDER BY a.created_at DESC, a.id DESC LIMIT 1 FOR UPDATE"
    );
    let t = tier.map(Tier::as_str);
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).bind(t).bind(t).fetch_optional(conn).await
}

/// The `MENTOR_APP_SUBMITTED` row of an affiliation change from `current`
/// to `to` (`(org id, title, reason)`), by `who` (`(id, name)`); its id.
async fn record_change(
    conn: &mut MySqlConnection,
    who: (&str, &str),
    id: &str,
    current: &AppRow,
    to: (&str, &str, Option<&str>),
) -> sqlx::Result<String> {
    let ((me, name), (org_id, title, reason)) = (who, to);
    let before = current.org_name.as_deref().unwrap_or("N/A");
    audit::record(
        conn,
        Entry {
            action: Action::MentorAppSubmitted,
            actor_id: me,
            subject_id: Some(me),
            ig_id: None,
            entity_name: ENTITY,
            entity_id: id,
            old_data: None,
            new_data: Some(json!({
                "mentor_tier": Tier::Company.as_str(),
                "org_id": org_id,
                "org_title": title,
                "reason": reason,
                "previous_org_id": current.org_id,
                "previous_org_title": current.org_name,
                "previous_app_id": current.id,
            })),
            remarks: Some(format!(
                "Mentor {name} requested to change affiliation from {before} to {title} (pending approval)."
            )),
        },
    )
    .await
}

/// POST `change-company/`: a company mentor asks to mentor for another
/// company, carrying their active groups over.
///
/// # Errors
/// Django's 400s, 403 and 404, or a failed query.
pub async fn company(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let Some(org_id) = body.truthy("org_id").map(platform::py::to_str) else {
        return Err(ApiError::bad("Organization ID is required."));
    };
    let reason = body.get("reason").filter(|v| !v.is_null()).map(platform::py::to_str);
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let _held = lock_user(&mut tx, me).await?;
    let org: Option<(String, String)> = sqlx::query_as("SELECT title, org_type FROM organization WHERE id = ?")
        .bind(&org_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((title, org_type)) = org else { return Err(ApiError::coded(404, "Invalid Organization ID.")) };
    let Some(current) = newest_approved(&mut tx, me, Some(Tier::Company)).await? else {
        if newest_approved(&mut tx, me, None).await?.is_some() {
            return Err(ApiError::bad("Only company mentors can change their company affiliation."));
        }
        return Err(ApiError::coded(403, "You must have an approved mentor application to change your affiliation."));
    };
    if !org_type.eq_ignore_ascii_case("Company") {
        return Err(ApiError::bad("A valid company organization is required."));
    }
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM mentor_application WHERE user_id = ? AND org_id = ? AND mentor_tier = ? \
         AND status IN ('PENDING', 'APPROVED'))",
    )
    .bind(me)
    .bind(&org_id)
    .bind(Tier::Company.as_str())
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Err(ApiError::bad("You already have an active or pending application for this organization."));
    }
    let profile: Option<String> = sqlx::query_scalar("SELECT id FROM user_mentor WHERE user_id = ? LIMIT 1")
        .bind(me)
        .fetch_optional(&mut *tx)
        .await?;
    if profile.is_none() {
        return Err(ApiError::coded(404, "Mentor profile not found. Cannot create application from template."));
    }
    let saved = current.igs();
    let active = igs::known(&mut tx, &saved, true).await?;
    let carried: Vec<String> = saved.into_iter().filter(|i| active.contains(&i.to_lowercase())).collect();
    let id = grant::insert(
        &mut tx,
        &NewApplication {
            user_id: me,
            tier: Tier::Company,
            org_id: Some(&org_id),
            status: PENDING,
            reason: reason.as_deref(),
            igs: (!carried.is_empty()).then_some(carried.as_slice()),
            actor: me,
            expires_in_days: Some(NOMINATION_EXPIRY_DAYS),
        },
    )
    .await?;
    let name = name_of(&mut tx, me).await?;
    let mut out = Outbox::new(&st.core);
    let owner = notes::company_owner(&mut tx, Some(&org_id)).await?;
    let text = format!("{name} has applied to be a mentor for your company.");
    let url = format!("{}/dashboard/company/mentor/list/", st.core.settings.fr_domain_name);
    tell(&mut out, &mut tx, &owner.into_iter().collect::<Vec<_>>(), me, ("New Mentor Application", &text), &url)
        .await?;
    let to = (org_id.as_str(), title.as_str(), reason.as_deref());
    record_change(&mut tx, (me, &name), &id, &current, to).await?;
    out.commit(tx).await?;
    let data = register_view(&st, &id).await?;
    Ok(ok_with(
        &Message::general(format!(
            "Request to change affiliation to {title} submitted successfully. It is pending approval."
        )),
        &data,
    ))
}

/// The caller's approved application `id`.
async fn approved(conn: &mut MySqlConnection, user_id: &str, id: &str, lock: bool) -> ApiResult<AppRow> {
    let sql = format!(
        "{APP_SELECT} WHERE a.id = ? AND a.user_id = ? AND a.status = 'APPROVED'{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    let found: Option<AppRow> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).bind(user_id).fetch_optional(conn).await?;
    found.ok_or_else(|| ApiError::coded(404, NO_APPROVED))
}

/// GET `<id>/preferred-igs/`: the caller's approved application in the
/// profile shape.
///
/// # Errors
/// 404, or a failed query.
pub async fn preferred_igs(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    Ok(ok(&approved(&mut conn, user.id(), &id, false).await?.profile_json()))
}

/// PATCH `<id>/preferred-igs/`: a PENDING change request with the new
/// groups, for the tier's usual decider.
///
/// # Errors
/// Django's 400s and 404, or a failed query.
pub async fn request_igs(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let me = user.id();
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let _held = lock_user(&mut tx, me).await?;
    let app = approved(&mut tx, me, &id, true).await?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let wanted = match crate::form::ig_field(&mut tx, &body, "preferred_ig_ids").await? {
        Some(Ok(l)) => l,
        Some(Err(m)) => return Err(field_error(m)),
        None => return Err(field_error(platform::form::REQUIRED.into())),
    };
    let same = |l: &[String]| l.iter().map(|i| i.to_lowercase()).collect::<std::collections::BTreeSet<_>>();
    if same(&wanted) == same(&app.igs()) {
        return Err(ApiError::bad("No change — these are already the active Interest Groups for this application."));
    }
    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM mentor_application WHERE user_id = ? AND mentor_tier = ? AND status = 'PENDING')",
    )
    .bind(me)
    .bind(&app.mentor_tier)
    .fetch_one(&mut *tx)
    .await?;
    if pending {
        return Err(ApiError::bad("You already have a pending change request for this mentor tier."));
    }
    let effective = igs::effective(&mut tx, me, &wanted, Some(&app.id)).await?;
    if effective.len() > MAX_PREFERRED_IGS {
        return Err(ApiError::bad(crate::model::over_cap("This change would give you", effective.len())));
    }
    let tier = Tier::parse(&app.mentor_tier).unwrap_or(Tier::Ig);
    let reason = format!("Interest Group preference change requested (supersedes application {}).", app.id);
    let new_id = grant::insert(
        &mut tx,
        &NewApplication {
            user_id: me,
            tier,
            org_id: app.org_id.as_deref(),
            status: PENDING,
            reason: Some(&reason),
            igs: Some(&wanted),
            actor: me,
            expires_in_days: Some(NOMINATION_EXPIRY_DAYS),
        },
    )
    .await?;
    let name = name_of(&mut tx, me).await?;
    let fr = st.core.settings.fr_domain_name.clone();
    let mut out = Outbox::new(&st.core);
    let list = format!("{fr}/dashboard/mentor/list/");
    let text = format!("{name} has requested to change their Interest Groups.");
    match tier {
        Tier::Company => {
            let owner = notes::company_owner(&mut tx, app.org_id.as_deref()).await?;
            let text = format!("{name} has requested to change their Interest Groups as a mentor for your company.");
            let url = format!("{fr}/dashboard/company/mentor/list/");
            let to: Vec<String> = owner.into_iter().collect();
            tell(&mut out, &mut tx, &to, me, ("Mentor Interest Group Change Request", &text), &url).await?;
        }
        Tier::Ig => {
            tell_ig_leads(&st, &mut out, &mut tx, (me, &name), &new_id, &wanted).await?;
            let admins = notes::admins(&mut tx, None).await?;
            tell(&mut out, &mut tx, &admins, me, ("IG Mentor Preference Change Request", &text), &list).await?;
        }
        _ => {
            let admins = notes::admins(&mut tx, None).await?;
            tell(&mut out, &mut tx, &admins, me, ("Mentor Interest Group Change Request", &text), &list).await?;
        }
    }
    out.commit(tx).await?;
    let data = register_view(&st, &new_id).await?;
    Ok(ok_with(
        &Message::general("Interest Group change request submitted successfully. It is pending approval."),
        &data,
    ))
}

/// `{"preferred_ig_ids": [message]}` as the envelope's message.
fn field_error(message: String) -> ApiError {
    let mut e = Errors::default();
    e.add("preferred_ig_ids", message);
    e.into_message_error()
}

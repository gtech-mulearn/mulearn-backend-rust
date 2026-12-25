//! The company mentor routes under `/api/v1/dashboard/company/mentor/`
//! (Django `CompanyMentorNominateAPI`, `CompanyMentorApplyAPI`,
//! `CompanyMentorListAPI`, company_views.py:838-985, and their serializers,
//! company/serializers.py:554-854).
//!
//! Nomination is approval: it goes through [`grant::approve`], which also
//! repairs an existing Mentor link (W4-COM-20). The company is the caller's
//! through [`companies::actor`]; only its owner and accepted co-admins
//! nominate and list. An application's `about` and `reason` are capped at
//! 1000 characters (W4-MEN-35).

use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::db::lock_user;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::{Body, CharSpec, Errors};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::applications::{name_of, tell};
use crate::grant::{self, Approve, NewApplication};
use crate::links::Profile;
use crate::model::{APPROVED, ENTITY, PENDING, Tier};
use crate::{MentorsState, form, notes};

/// `nominate/`'s refusal.
const NOMINATORS_ONLY: &str = "You must be the company owner or an accepted co-admin to nominate mentors.";
/// `list/`'s refusal.
const READERS_ONLY: &str = "You must be the company owner or an accepted co-admin to view mentor applications.";
/// A company without an organisation row.
const NO_ORG: &str = "Company organization record not found. Ensure the company is verified.";

/// One `CompanyMentorListSerializer` row.
#[derive(sqlx::FromRow)]
struct ListRow {
    id: String,
    user_id: String,
    user_name: String,
    user_email: String,
    org_name: Option<String>,
    mentor_tier: String,
    status: String,
    reason: Option<String>,
    verification_note: Option<String>,
    verified_at: Option<NaiveDateTime>,
}

/// The select of [`ListRow`].
const LIST_SELECT: &str = "SELECT a.id, a.user_id, u.full_name AS user_name, u.email AS user_email, o.title AS org_name, \
     a.mentor_tier, a.status, a.reason, a.verification_note, a.verified_at FROM mentor_application a \
     JOIN `user` u ON u.id = a.user_id LEFT JOIN organization o ON o.id = a.org_id";

impl ListRow {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "user_id": self.user_id,
            "user_name": self.user_name,
            "user_email": self.user_email,
            "org_name": self.org_name,
            "mentor_tier": self.mentor_tier,
            "status": self.status,
            "reason": self.reason,
            "verification_note": self.verification_note,
            "verified_at": self.verified_at.map(drf_datetime),
        })
    }
}

/// The list row of application `id`.
async fn row(conn: &mut MySqlConnection, id: &str) -> ApiResult<Value> {
    let sql = format!("{LIST_SELECT} WHERE a.id = ?");
    let found: Option<ListRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await?;
    found.map(|r| r.json()).ok_or_else(|| ApiError::internal(anyhow::anyhow!("lost application {id}")))
}

/// The status of `user_id`'s open (not rejected or revoked) company mentor
/// application for `org_id`, lower-cased.
async fn open_status(conn: &mut MySqlConnection, user_id: &str, org_id: &str) -> sqlx::Result<Option<String>> {
    let found: Option<String> = sqlx::query_scalar(
        "SELECT status FROM mentor_application WHERE user_id = ? AND mentor_tier = 'COMPANY_MENTOR' AND org_id = ? \
         AND status NOT IN ('REJECTED', 'GRANT_REVOKED') ORDER BY created_at, id LIMIT 1",
    )
    .bind(user_id)
    .bind(org_id)
    .fetch_optional(conn)
    .await?;
    Ok(found.map(|s| s.to_lowercase()))
}

/// `{key: [message]}` as the envelope's message.
fn field(key: &str, message: impl Into<String>) -> ApiError {
    let mut e = Errors::default();
    e.add(key, message);
    e.into_message_error()
}

/// POST `nominate/`: approves a member of the company's organisation as
/// its mentor at once.
///
/// # Errors
/// 403 for anyone but the managers, the serializer's 400s, or a failed query.
pub async fn nominate(
    State(st): State<MentorsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let actor = companies::actor::of_query(&mut tx, me, raw.as_deref()).await?;
    let Some(actor) = actor.filter(companies::actor::Actor::manages) else {
        return Err(ApiError::coded(403, NOMINATORS_ONLY));
    };
    let body = Body::parse_object(&headers, &bytes)?;
    let mut e = Errors::default();
    let muid = body.char("muid", &CharSpec::text(usize::MAX), true).map_err(|m| e.add("muid", m)).ok().flatten();
    let spec = CharSpec { max_length: Some(1000), allow_null: false, allow_blank: true, trim: true };
    let reason = body.char("reason", &spec, false).map_err(|m| e.add("reason", m)).ok().flatten();
    let Some(muid) = muid.filter(|_| e.is_empty()) else { return Err(e.into_message_error()) };
    let sql =
        concat!("SELECT u.id, u.full_name FROM `user` u WHERE u.muid = ? AND ", platform::active_user!(), " LIMIT 1");
    let found: Option<(String, String)> = sqlx::query_as(sql).bind(&muid).fetch_optional(&mut *tx).await?;
    let Some((target, target_name)) = found else {
        return Err(field("muid", format!("No platform user found with muid '{muid}'.")));
    };
    if target.eq_ignore_ascii_case(me) {
        return Err(field("muid", "You cannot nominate yourself as your company's mentor."));
    }
    let Some(org) = actor.company.org_id.clone() else { return Err(field("non_field_errors", NO_ORG)) };
    let member: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM user_organization_link WHERE user_id = ? AND org_id = ?)")
            .bind(&target)
            .bind(&org)
            .fetch_one(&mut *tx)
            .await?;
    if !member {
        return Err(field("muid", format!("User '{muid}' is not a member of this company's organisation.")));
    }
    let _held = lock_user(&mut tx, &target).await?;
    if let Some(status) = open_status(&mut tx, &target, &org).await? {
        let text = format!("This user already has a {status} Company Mentor application for your company.");
        return Err(field("non_field_errors", text));
    }
    let reason = reason.unwrap_or_default();
    let new = NewApplication {
        user_id: &target,
        tier: Tier::Company,
        org_id: Some(&org),
        status: APPROVED,
        reason: Some(&reason),
        igs: None,
        actor: me,
        expires_in_days: None,
    };
    let app_id = grant::insert(&mut tx, &new).await?;
    let approve = Approve {
        app_id: &app_id,
        user_id: &target,
        tier: Tier::Company,
        org_id: Some(&org),
        igs: &[],
        actor: me,
        supersede: false,
    };
    let changed = grant::approve(&mut tx, &approve).await?;
    let org_title: Option<String> =
        sqlx::query_scalar("SELECT title FROM organization WHERE id = ?").bind(&org).fetch_optional(&mut *tx).await?;
    let nominator = name_of(&mut tx, me).await?;
    let entry = Entry {
        action: Action::MentorVerify,
        actor_id: me,
        subject_id: Some(&target),
        ig_id: None,
        entity_name: ENTITY,
        entity_id: &app_id,
        old_data: None,
        new_data: Some(json!({
            "status": APPROVED,
            "mentor_tier": Tier::Company.as_str(),
            "org_id": org,
            "org_title": org_title,
            "reason": reason,
            "nomination": true,
        })),
        remarks: Some(format!(
            "Company owner {nominator} directly nominated {target_name} as a mentor for {}.",
            org_title.as_deref().unwrap_or_default()
        )),
    };
    audit::record(&mut tx, entry).await?;
    let mut out = Outbox::new(&st.core);
    let d = Dispatch::new(Kind::MentorNominated, Audience::User(&target), json!({"company_name": actor.company.name}))
        .about(&app_id)
        .occurrence("1")
        .by(me);
    out.dispatch(&mut tx, &d).await?;
    notes::company_decision(&mut out, &mut tx, (me, &nominator), &target_name, "approved (via nomination)").await?;
    let data = row(&mut tx, &app_id).await?;
    out.commit(tx).await?;
    changed.sync(&st.core).await;
    Ok(ok_with(&Message::general("User approved as Company Mentor successfully."), &data))
}

/// POST `apply/`: the caller applies to mentor for a verified company.
///
/// # Errors
/// The serializer's 400s, or a failed query.
pub async fn apply(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let me = user.id();
    let body = Body::parse_object(&headers, &bytes)?;
    let mut e = Errors::default();
    let company_id =
        body.char("company_id", &CharSpec::text(usize::MAX), true).map_err(|m| e.add("company_id", m)).ok().flatten();
    let text = |e: &mut Errors, key: &str, max: Option<usize>, allow_null: bool| {
        let spec = CharSpec { max_length: max, allow_null, allow_blank: true, trim: true };
        body.char(key, &spec, false).map_err(|m| e.add(key, m)).ok().flatten()
    };
    let profile = Profile {
        about: text(&mut e, "about", Some(1000), true),
        expertise: text(&mut e, "expertise", None, true),
        hours: form::hours(body.get("hours")).map_err(|m| e.add("hours", m)).ok().flatten(),
    };
    let reason = text(&mut e, "reason", Some(1000), false).unwrap_or_default();
    let Some(company_id) = company_id.filter(|_| e.is_empty()) else { return Err(e.into_message_error()) };
    let mut tx = st.core.pool.begin().await?;
    let company: Option<(String, String, Option<String>)> =
        sqlx::query_as("SELECT company_user_id, name, org_id FROM company WHERE id = ? AND status = 'verified'")
            .bind(&company_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((owner, company_name, org)) = company else {
        return Err(field("company_id", "No verified company found with this ID."));
    };
    if owner.eq_ignore_ascii_case(me) {
        return Err(field("non_field_errors", "You cannot apply to be a mentor for your own company."));
    }
    let standing = companies::actor::resolve(&mut tx, me, Some(&company_id)).await?;
    if standing.is_some_and(|a| a.manages()) {
        return Err(field("company_id", "You cannot apply to be a mentor for a company you own or co-administer."));
    }
    let Some(org) = org else { return Err(field("non_field_errors", NO_ORG)) };
    let _held = lock_user(&mut tx, me).await?;
    if let Some(status) = open_status(&mut tx, me, &org).await? {
        return Err(field(
            "non_field_errors",
            format!("You already have a {status} Company Mentor application for this company."),
        ));
    }
    crate::links::upsert_profile(&mut tx, me, me, &profile).await?;
    let new = NewApplication {
        user_id: me,
        tier: Tier::Company,
        org_id: Some(&org),
        status: PENDING,
        reason: Some(&reason),
        igs: None,
        actor: me,
        expires_in_days: None,
    };
    let app_id = grant::insert(&mut tx, &new).await?;
    let applicant = name_of(&mut tx, me).await?;
    let mut out = Outbox::new(&st.core);
    let note = format!("{applicant} has applied to be a mentor for your company.");
    let url = format!("{}/dashboard/company/mentor/list/", st.core.settings.fr_domain_name);
    tell(&mut out, &mut tx, std::slice::from_ref(&owner), me, ("New Mentor Application", &note), &url).await?;
    let context = json!({"applicant_name": applicant, "company_name": company_name});
    let d = Dispatch::new(Kind::CompanyMentorApplicationSubmitted, Audience::User(&owner), context)
        .about(&app_id)
        .occurrence("1")
        .by(me);
    out.dispatch(&mut tx, &d).await?;
    let data = row(&mut tx, &app_id).await?;
    out.commit(tx).await?;
    Ok(ok_with(
        &Message::general("Application submitted successfully. It is pending review by the company owner."),
        &data,
    ))
}

/// GET `list/`: every company mentor application of the company, newest
/// first.
///
/// # Errors
/// 403 for anyone but the managers, 404 without an organisation, or a
/// failed query.
pub async fn list(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let actor = companies::actor::of_query(&mut conn, user.id(), raw.as_deref()).await?;
    let Some(actor) = actor.filter(companies::actor::Actor::manages) else {
        return Err(ApiError::coded(403, READERS_ONLY));
    };
    let Some(org) = actor.company.org_id else {
        return Err(ApiError::coded(404, "Company organization record not found."));
    };
    let sql = format!(
        "{LIST_SELECT} WHERE a.mentor_tier = 'COMPANY_MENTOR' AND a.org_id = ? ORDER BY a.created_at DESC, a.id"
    );
    let rows: Vec<ListRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&org).fetch_all(&mut *conn).await?;
    let data: Vec<Value> = rows.iter().map(ListRow::json).collect();
    Ok(ok(&data))
}

//! PATCH `register/` (Django `MentorRegistrationAPI.patch`,
//! mentor_views.py:176-243, `MentorUpdateSerializer`, serializers.py:342-535):
//! the applicant edits a PENDING application, or resubmits a REJECTED one.
//!
//! The row is locked for the whole edit. A GRANT_REVOKED application is
//! final (Q3). A missing `socials` row is created with its creator
//! (W4-MEN-22); an `IG_MENTOR` application keeps at least one group
//! (W4-MEN-27).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::{Body, CharSpec, Errors};
use platform::time::{now_micros, whole_second};
use serde_json::Value;
use sqlx::MySqlConnection;

use super::{own_app, own_json};
use crate::MentorsState;
use crate::form::{self, Org, Sent};
use crate::grant::ig_json;
use crate::links::{self, Profile};
use crate::model::{APPROVED, CAMPUS_SELF_SERVICE, NOMINATION_EXPIRY_DAYS, PENDING, REJECTED, Tier};
use crate::rows::AppRow;

/// The tiers the field accepts.
const TIERS: [Tier; 3] = [Tier::Ig, Tier::Company, Tier::Campus];
/// An emptied group list.
const NO_GROUP: &str = "You must mentor at least one Interest Group.";

/// The fields a PATCH sent, checked.
#[derive(Default)]
struct Changes {
    profile: Profile,
    reason: Sent<String>,
    igs: Option<Vec<String>>,
    linkedin: Sent<String>,
    tier: Option<Tier>,
    org: Sent<Org>,
}

/// Field checks (partial: only the keys sent).
async fn fields(conn: &mut MySqlConnection, body: &Body) -> ApiResult<Changes> {
    let mut e = Errors::default();
    let mut c = Changes::default();
    let take = |e: &mut Errors, key: &str, r: Result<Option<String>, String>| match r {
        Ok(v) => v,
        Err(m) => {
            e.add(key, m);
            None
        }
    };
    c.profile.about = take(&mut e, "about", form::text(body, "about", 1000, false));
    c.profile.expertise = take(&mut e, "expertise", form::text(body, "expertise", 5000, false));
    c.profile.hours = take(&mut e, "hours", form::hours(body.get("hours")));
    if body.get("reason").is_some() {
        c.reason = Sent::Value(take(&mut e, "reason", form::text(body, "reason", 1000, true)));
    }
    match body.get("preferred_ig_ids") {
        None => {}
        Some(v) if !platform::py::truthy(v) => c.igs = Some(Vec::new()),
        Some(_) => match form::ig_field(conn, body, "preferred_ig_ids").await? {
            Some(Ok(l)) => c.igs = Some(l),
            Some(Err(m)) => e.add("preferred_ig_ids", m),
            None => {}
        },
    }
    if body.get("linkedin").is_some() {
        let spec = CharSpec { max_length: None, allow_null: false, allow_blank: true, trim: true };
        let link =
            body.char("linkedin", &spec, false).and_then(|l| l.map(|v| form::linkedin(&v).map(|()| v)).transpose());
        c.linkedin = Sent::Value(take(&mut e, "linkedin", link).filter(|l| !l.is_empty()));
    }
    if body.get("mentor_tier").is_some() {
        match form::tier(body.get("mentor_tier"), &TIERS) {
            Ok(t) => c.tier = Some(t),
            Err(m) => e.add("mentor_tier", m),
        }
    }
    if body.get("org").is_some() {
        match form::org(conn, body.get("org"), &["Company", "College"]).await? {
            Ok(o) => c.org = Sent::Value(o),
            Err(m) => e.add("org", m),
        }
    }
    if e.is_empty() { Ok(c) } else { Err(e.into_message_error()) }
}

/// The object rules (`validate`), against the locked application.
async fn rules(conn: &mut MySqlConnection, app: &AppRow, nominated: bool, c: &Changes) -> ApiResult<()> {
    let mut e = Errors::default();
    let stored = Tier::parse(&app.mentor_tier);
    let tier = c.tier.or(stored);
    let groups = c.igs.clone().unwrap_or_else(|| app.igs());
    if c.igs.as_ref().is_some_and(Vec::is_empty) || (tier == Some(Tier::Ig) && groups.is_empty()) {
        e.add("preferred_ig_ids", NO_GROUP);
        return Err(e.into_message_error());
    }
    if tier == Some(Tier::Campus) && !(stored == Some(Tier::Campus) && nominated) {
        e.add("mentor_tier", CAMPUS_SELF_SERVICE);
        return Err(e.into_message_error());
    }
    let resubmitting = app.status == REJECTED;
    if c.tier.is_none() && !c.org.is_sent() && !resubmitting {
        return Ok(());
    }
    let org_id = match &c.org {
        Sent::Value(o) => o.as_ref().map(|o| o.id.clone()),
        Sent::Absent => app.org_id.clone(),
    };
    let tier_text: &str = match tier {
        Some(t) => t.as_str(),
        None => &app.mentor_tier,
    };
    let by_org = matches!(tier, Some(Tier::Company | Tier::Campus));
    if matches!(tier, Some(Tier::Ig)) || by_org {
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM mentor_application WHERE user_id = ? AND mentor_tier = ? \
             AND status = 'PENDING' AND id <> ? AND (? = 0 OR org_id <=> ?))",
        )
        .bind(&app.user_id)
        .bind(tier_text)
        .bind(&app.id)
        .bind(by_org)
        .bind(&org_id)
        .fetch_one(&mut *conn)
        .await?;
        if taken {
            let text = if by_org {
                let title = notes_title(tier_text);
                format!("You already have a pending {title} application for this organization.")
            } else {
                "You already have a pending IG mentor application.".to_owned()
            };
            e.add("non_field_errors", text);
            return Err(e.into_message_error());
        }
    }
    let org_type: Option<String> = match (&c.org, &app.org_id) {
        (Sent::Value(o), _) => o.as_ref().map(|o| o.org_type.clone()),
        (Sent::Absent, Some(id)) => {
            sqlx::query_scalar("SELECT org_type FROM organization WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?
        }
        (Sent::Absent, None) => None,
    };
    let need = |e: &mut Errors, label: &str, kind: &str, article: &str| match &org_type {
        None => e.add("org", format!("Organization is required for a {label} Mentor application.")),
        Some(t) if !t.eq_ignore_ascii_case(kind) => {
            e.add("org", format!("A valid {article} organization is required."));
        }
        Some(_) => {}
    };
    match tier {
        Some(Tier::Company) => need(&mut e, "Company", "Company", "company"),
        Some(Tier::Campus) => need(&mut e, "Campus", "College", "college"),
        _ => {}
    }
    if e.is_empty() { Ok(()) } else { Err(e.into_message_error()) }
}

/// Python's `str.title()` of a tier with `_` as spaces.
fn notes_title(tier: &str) -> String {
    crate::notes::py_title(&tier.replace('_', " "))
}

/// PATCH `register/`.
///
/// # Errors
/// Django's 400s and 404, or a failed query.
pub async fn update(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let Some(id) = body.truthy("id").map(platform::py::to_str) else {
        return Err(ApiError::bad("Mentor application ID ('id') is required for an update."));
    };
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let Some(app) = own_app(&mut tx, me, &id, true).await? else {
        return Err(ApiError::coded(404, "No mentor registration request found for your account with the given ID."));
    };
    if app.status == APPROVED {
        return Err(ApiError::bad(
            "Your mentor application is already approved. Please use the profile endpoint to update your details.",
        ));
    }
    if app.status != PENDING && app.status != REJECTED {
        return Err(ApiError::bad("This mentor application can no longer be edited. Please submit a new application."));
    }
    let c = fields(&mut tx, &body).await?;
    let nominated: bool =
        sqlx::query_scalar("SELECT NOT (created_by_id <=> user_id) FROM mentor_application WHERE id = ?")
            .bind(&app.id)
            .fetch_one(&mut *tx)
            .await?;
    rules(&mut tx, &app, nominated, &c).await?;
    if c.linkedin.is_sent() {
        links::set_linkedin(&mut tx, me, c.linkedin.get().map(String::as_str)).await?;
    }
    let profile: Option<String> = sqlx::query_scalar("SELECT id FROM user_mentor WHERE user_id = ? LIMIT 1")
        .bind(me)
        .fetch_optional(&mut *tx)
        .await?;
    if profile.is_some() {
        links::upsert_profile(&mut tx, me, me, &c.profile).await?;
    }
    let resubmit = app.status == REJECTED;
    // Django's `get_current_utc_time()`: whole seconds (no `auto_now` here).
    let now = whole_second(now_micros());
    let restart = now + chrono::Duration::days(NOMINATION_EXPIRY_DAYS);
    sqlx::query(
        "UPDATE mentor_application SET reason = IF(?, ?, reason), \
         preferred_ig_ids = IF(?, CAST(? AS JSON), preferred_ig_ids), mentor_tier = COALESCE(?, mentor_tier), \
         org_id = IF(?, ?, org_id), status = IF(?, 'PENDING', status), \
         verification_note = IF(?, NULL, verification_note), \
         nomination_expires_at = IF(? AND nomination_expires_at IS NOT NULL, ?, nomination_expires_at), \
         updated_by_id = ?, updated_at = ? WHERE id = ?",
    )
    .bind(c.reason.is_sent())
    .bind(c.reason.get().map(String::as_str))
    .bind(c.igs.is_some())
    .bind(c.igs.as_deref().and_then(ig_json))
    .bind(c.tier.map(Tier::as_str))
    .bind(c.org.is_sent())
    .bind(c.org.get().map(|o| o.id.as_str()))
    .bind(resubmit)
    .bind(resubmit)
    .bind(resubmit)
    .bind(restart)
    .bind(me)
    .bind(now)
    .bind(&app.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let mut conn = st.core.pool.acquire().await?;
    let saved =
        own_app(&mut conn, me, &app.id, false).await?.ok_or_else(|| ApiError::internal(anyhow::anyhow!("lost")))?;
    let text = if resubmit {
        "Mentor registration updated and resubmitted successfully."
    } else {
        "Mentor application updated successfully."
    };
    let data: Value = own_json(&mut conn, &saved).await?;
    Ok(ok_with(&Message::general(text), &data))
}

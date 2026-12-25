//! POST and GET `register/` (Django `MentorRegistrationAPI.post` and `.get`,
//! mentor_views.py:60-175, `MentorRegisterSerializer`, serializers.py:98-340).
//!
//! The submission runs under the applicant's row lock, duplicate checks
//! included (W4-MEN-21), and its notices are written in the same
//! transaction. An `IG_MENTOR` application names one to five groups
//! (W4-MEN-27); LinkedIn fits its column (W4-MEN-33).

use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::Outbox;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::db::lock_user;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::{Body, CharSpec, Errors};
use platform::pagination::query_last;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::{name_of, own_app, own_json, tell, tell_ig_leads};
use crate::MentorsState;
use crate::form::NO_IGS;
use crate::form::{self, Org};
use crate::grant::{self, NewApplication};
use crate::links::{self, Profile};
use crate::model::{CAMPUS_SELF_SERVICE, ENTITY, PENDING, Tier};
use crate::notes;
use crate::rows::{self, APP_SELECT, AppRow};

/// The tiers an applicant may name.
const SELF_TIERS: [Tier; 3] = [Tier::Ig, Tier::Company, Tier::Campus];

/// A checked submission.
struct Submission {
    profile: Profile,
    reason: Option<String>,
    igs: Option<Vec<String>>,
    linkedin: Option<String>,
    tier: Tier,
    org: Option<Org>,
}

/// The tier the applicant sent, or the one they picked at signup when they
/// sent none (`user_settings.preferred_mentor_tier`, IG or Company only).
async fn tier_value(conn: &mut MySqlConnection, body: &Body, user_id: &str) -> sqlx::Result<Option<Value>> {
    if body.truthy("mentor_tier").is_some() {
        return Ok(body.get("mentor_tier").cloned());
    }
    let preferred: Option<Option<String>> =
        sqlx::query_scalar("SELECT preferred_mentor_tier FROM user_settings WHERE user_id = ? ORDER BY id LIMIT 1")
            .bind(user_id)
            .fetch_optional(conn)
            .await?;
    Ok(match preferred.flatten().as_deref().and_then(Tier::parse) {
        Some(t @ (Tier::Ig | Tier::Company)) => Some(json!(t.as_str())),
        _ => body.get("mentor_tier").cloned(),
    })
}

/// The view's duplicate checks before the serializer, on the raw values.
async fn duplicate(
    conn: &mut MySqlConnection,
    user_id: &str,
    tier: Option<&Value>,
    org: Option<&Value>,
) -> ApiResult<()> {
    let tier = tier.map(platform::py::to_str);
    let open = "SELECT EXISTS(SELECT 1 FROM mentor_application WHERE user_id = ? AND mentor_tier = ? \
                AND status IN ('PENDING', 'APPROVED') AND (? IS NULL OR org_id = ?))";
    match tier.as_deref().and_then(Tier::parse) {
        Some(Tier::Ig) => {
            let taken: bool = sqlx::query_scalar(open)
                .bind(user_id)
                .bind(Tier::Ig.as_str())
                .bind(None::<&str>)
                .bind(None::<&str>)
                .fetch_one(conn)
                .await?;
            if taken {
                return Err(ApiError::bad("You already have an active or pending IG mentor application."));
            }
        }
        Some(Tier::Company) => {
            let Some(org) = org.filter(|v| platform::py::truthy(v)).map(platform::py::to_str) else {
                return Err(ApiError::bad("Organization is required for this mentor tier."));
            };
            let taken: bool = sqlx::query_scalar(open)
                .bind(user_id)
                .bind(Tier::Company.as_str())
                .bind(&org)
                .bind(&org)
                .fetch_one(conn)
                .await?;
            if taken {
                return Err(ApiError::bad(format!(
                    "You already have an active or pending {} application for this organization.",
                    Tier::Company.spoken()
                )));
            }
        }
        _ => {}
    }
    Ok(())
}

/// The serializer's checks: field by field, then the object rules.
async fn check(conn: &mut MySqlConnection, body: &Body, tier: Option<&Value>) -> ApiResult<Submission> {
    let mut e = Errors::default();
    let keep = |e: &mut Errors, key: &str, r: Result<Option<String>, String>| {
        r.unwrap_or_else(|m| {
            e.add(key, m);
            None
        })
    };
    let about = keep(&mut e, "about", form::text(body, "about", 1000, true));
    let expertise = keep(&mut e, "expertise", form::text(body, "expertise", 5000, true));
    let hours = keep(&mut e, "hours", form::hours(body.get("hours")));
    let reason = keep(&mut e, "reason", form::text(body, "reason", 1000, true));
    let igs = match form::ig_field(conn, body, "preferred_ig_ids").await? {
        None => None,
        Some(Ok(l)) => Some(l),
        Some(Err(m)) => {
            e.add("preferred_ig_ids", m);
            None
        }
    };
    let link =
        body.char("linkedin", &CharSpec { max_length: None, allow_null: false, allow_blank: true, trim: true }, false);
    let linkedin = keep(&mut e, "linkedin", link.and_then(|l| l.map(|v| form::linkedin(&v).map(|()| v)).transpose()));
    let tier = match form::tier(tier, &SELF_TIERS) {
        Ok(Tier::Campus) => {
            e.add("mentor_tier", CAMPUS_SELF_SERVICE);
            None
        }
        Ok(t) => Some(t),
        Err(m) => {
            e.add("mentor_tier", m);
            None
        }
    };
    let org = match form::org(conn, body.get("org"), &["Company", "College"]).await? {
        Ok(o) => o,
        Err(m) => {
            e.add("org", m);
            None
        }
    };
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    let tier = tier.unwrap_or(Tier::Ig);
    if tier == Tier::Company {
        match &org {
            None => e.add("org", "Organization is required for a Company Mentor application."),
            Some(o) if !o.org_type.eq_ignore_ascii_case("Company") => {
                e.add("org", "A valid company organization is required.");
            }
            Some(_) => {}
        }
    }
    if tier == Tier::Ig && igs.is_none() {
        e.add("preferred_ig_ids", NO_IGS);
    }
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    Ok(Submission {
        profile: Profile { about, expertise, hours },
        reason,
        igs,
        linkedin: linkedin.filter(|l| !l.is_empty()),
        tier,
        org,
    })
}

/// The notices and audit row of a new application.
async fn announce(
    st: &MentorsState,
    out: &mut Outbox,
    conn: &mut MySqlConnection,
    app: &AppRow,
    s: &Submission,
) -> ApiResult<()> {
    let fr = &st.core.settings.fr_domain_name;
    let name = name_of(&mut *conn, &app.user_id).await?;
    let from = (app.user_id.as_str(), name.as_str());
    if s.tier == Tier::Company {
        let owner = notes::company_owner(&mut *conn, app.org_id.as_deref()).await?;
        let text = format!("{name} has applied to be a mentor for your company.");
        let url = format!("{fr}/dashboard/company/mentor/list/");
        tell(out, conn, &owner.into_iter().collect::<Vec<_>>(), from.0, ("New Mentor Application", &text), &url)
            .await?;
        let title = s.org.as_ref().map_or("", |o| o.title.as_str());
        audit::record(
            &mut *conn,
            Entry {
                action: Action::MentorAppSubmitted,
                actor_id: &app.user_id,
                subject_id: Some(&app.user_id),
                ig_id: None,
                entity_name: ENTITY,
                entity_id: &app.id,
                old_data: None,
                new_data: Some(json!({
                    "mentor_tier": app.mentor_tier,
                    "org_id": app.org_id,
                    "org_title": s.org.as_ref().map(|o| &o.title),
                    "reason": app.reason,
                    "preferred_ig_ids": app.preferred_ig_ids.as_ref().map(|j| &j.0),
                })),
                remarks: Some(format!("New company mentor application from {name} for {title}.")),
            },
        )
        .await?;
        return Ok(());
    }
    let (tier_title, tier_word) = if s.tier == Tier::Campus { ("Campus", "campus") } else { ("IG", "ig") };
    let for_org = s.org.as_ref().map(|o| format!(" for {}", o.title)).unwrap_or_default();
    let title = format!("New {tier_title} Mentor Application");
    let text = format!("{name} has applied to be a {tier_word} mentor{for_org}.");
    let admins = notes::admins(&mut *conn, None).await?;
    tell(out, conn, &admins, from.0, (&title, &text), &format!("{fr}/dashboard/mentor/applications/")).await?;
    if s.tier == Tier::Ig {
        tell_ig_leads(st, out, conn, from, &app.id, &app.igs()).await?;
    }
    Ok(())
}

/// POST `register/`: a new PENDING application, the profile fields and
/// LinkedIn saved with it.
///
/// # Errors
/// Django's 400s, or a failed query.
pub async fn create(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let _held = lock_user(&mut tx, me).await?;
    let tier = tier_value(&mut tx, &body, me).await?;
    duplicate(&mut tx, me, tier.as_ref(), body.get("org")).await?;
    let s = check(&mut tx, &body, tier.as_ref()).await?;
    if let Some(l) = &s.linkedin {
        links::set_linkedin(&mut tx, me, Some(l)).await?;
    }
    links::upsert_profile(&mut tx, me, me, &s.profile).await?;
    let id = grant::insert(
        &mut tx,
        &NewApplication {
            user_id: me,
            tier: s.tier,
            org_id: s.org.as_ref().map(|o| o.id.as_str()),
            status: PENDING,
            reason: s.reason.as_deref(),
            igs: s.igs.as_deref(),
            actor: me,
            expires_in_days: None,
        },
    )
    .await?;
    let app = rows::app_by_id(&mut tx, &id).await?.ok_or_else(|| ApiError::internal(anyhow::anyhow!("lost {id}")))?;
    let mut out = Outbox::new(&st.core);
    announce(&st, &mut out, &mut tx, &app, &s).await?;
    let profile = rows::profile_fields(&mut tx, me).await?;
    out.commit(tx).await?;
    Ok(ok_with(&Message::general("Mentor registration submitted successfully."), &rows::register_json(&app, &profile)))
}

/// GET `register/`: the caller's application `?id` (any status), else the
/// newest PENDING one, else the newest if it was REJECTED.
///
/// # Errors
/// 404 when there is none, or a failed query.
pub async fn own(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let wanted = query_last(raw.as_deref(), "id").filter(|v| !v.is_empty());
    let app = if let Some(id) = wanted {
        own_app(&mut conn, user.id(), &id, false).await?
    } else {
        let newest = |extra: &str| {
            format!("{APP_SELECT} WHERE a.user_id = ?{extra} ORDER BY a.created_at DESC, a.id DESC LIMIT 1")
        };
        let pending: Option<AppRow> = sqlx::query_as(sqlx::AssertSqlSafe(newest(" AND a.status = 'PENDING'")))
            .bind(user.id())
            .fetch_optional(&mut *conn)
            .await?;
        if pending.is_some() {
            pending
        } else {
            let last: Option<AppRow> =
                sqlx::query_as(sqlx::AssertSqlSafe(newest(""))).bind(user.id()).fetch_optional(&mut *conn).await?;
            last.filter(|a| a.status == crate::model::REJECTED)
        }
    };
    let Some(app) = app else {
        return Err(ApiError::coded(404, "No mentor application found for your account."));
    };
    Ok(ok(&own_json(&mut conn, &app).await?))
}

//! New groups: `POST ig/` (Admins and the platform IG Lead) and a company's
//! request, `POST ig/request/`.
//!
//! A created group gets its three roles (refused when its name would take
//! over another role, W2-IGA-41, or its code's titles are held by leftover
//! roles), its images, its listed leads and approved mentors
//! ([`super::staff`]), and Discord hears "ig create" with its name and code.
//! Django left the listed leads without the lead role (W2-IGA-6).
//!
//! A request is stored as `requested`, created and updated by the caller,
//! with its images; its people are kept as text until an Admin approves it
//! ([`crate::requests`]). Its answer is the group's card with the people's
//! emails left out (W2-IGA-49).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::write::Outbox;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::permission::Permission;
use platform::sql::query_as_in;
use platform::time::now_micros;
use serde_json::json;

use super::fields::{self, Form};
use super::mentors;
use super::staff::{self, Actor, Target};
use super::titles;
use crate::access::IgRoles;
use crate::{GroupsState, card, roles};

/// The caller's full name, for notifications.
pub(crate) async fn full_name(st: &GroupsState, user: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?").bind(user).fetch_optional(&st.core.pool).await
}

/// `POST ig/`.
pub async fn create(
    State(st): State<GroupsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::IgManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_general_error());
    }
    let pool = &st.core.pool;
    let draft = fields::parse(pool, &body, Form::Manage, None).await.map_err(|b| b.into_error(true))?;
    let mentors = match &draft.mentors {
        Some(muids) => Some(mentors::approved_mentors(pool, None, muids).await.map_err(|b| b.into_error(true))?),
        None => None,
    };
    let (name, code) = (draft.name.clone().unwrap_or_default(), draft.code.clone().unwrap_or_default());
    let id = uuid::Uuid::new_v4().to_string();
    let caller = full_name(&st, user.id()).await?;
    let actor = Actor { id: user.id(), name: caller.as_deref() };
    let ig = Target { id: &id, name: &name, code: &code };
    let mut tx = pool.begin().await?;
    let (held,): (i64,) =
        query_as_in("SELECT COUNT(*) FROM role WHERE title IN ({ids})", &[], &titles::code_titles(&code))
            .fetch_one(&mut *tx)
            .await?;
    if held > 0 {
        return Err(ApiError::bad(titles::code_taken(&code)));
    }
    roles::ensure(&mut tx, &name, &code, user.id()).await?;
    let status = draft.status.as_deref().unwrap_or("requested");
    super::insert(&mut tx, &id, &draft, status, user.id(), now_micros()).await.map_err(super::unique)?;
    super::attach(&mut tx, &id, &draft, user.id()).await?;
    let mut outbox = Outbox::new();
    let mut changed = Vec::new();
    if let Some(leads) = &draft.leads {
        changed.extend(staff::sync_leads(&mut tx, &mut outbox, &ig, leads, &actor).await?);
    }
    if let Some(mentors) = &mentors {
        changed.extend(mentors::sync_mentors(&mut tx, &mut outbox, &ig, mentors, &actor).await?);
    }
    outbox.commit(tx, &st.core.django_cache).await?;
    super::settle(&st, &id, &draft, &changed).await;
    st.core.webhooks.general_update("ig", "create", &[&name, &code]);
    Ok(envelope::ok(&super::answer(&st, &id).await?))
}

/// The answer's text to a request.
pub const SUBMITTED: &str = "Interest Group request submitted successfully. It will be reviewed by admins.";

/// `POST ig/request/`.
pub async fn request(
    State(st): State<GroupsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::IgRequest).await?;
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_general_error());
    }
    let pool = &st.core.pool;
    let draft = fields::parse(pool, &body, Form::Request, None).await.map_err(|b| b.into_error(true))?;
    let id = uuid::Uuid::new_v4().to_string();
    let mut tx = pool.begin().await?;
    // Refused now rather than when an Admin activates the group.
    roles::check_name(&mut tx, draft.name.as_deref().unwrap_or_default()).await?;
    super::insert(&mut tx, &id, &draft, "requested", user.id(), now_micros()).await.map_err(super::unique)?;
    super::attach(&mut tx, &id, &draft, user.id()).await?;
    tx.commit().await?;
    super::settle(&st, &id, &draft, &[]).await;
    let ig = card::row(pool, &id, "TRUE").await?.ok_or_else(|| ApiError::bad("Interest Group not found"))?;
    let roles = IgRoles::load(&st.core.permissions, user.id()).await?;
    let mut cards = card::cards(pool, &st.core.media, std::slice::from_ref(&ig), |ig| roles.emails(ig)).await?;
    let response = json!({ "interestGroup": cards.pop().unwrap_or_default() });
    Ok(envelope::ok_with(&Message::general(SUBMITTED), &response))
}

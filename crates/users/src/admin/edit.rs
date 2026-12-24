//! `PATCH {user_id}/`: an Admin edits a user's columns and links.
//!
//! One transaction holds the user row locked (ADR 0017) while the links
//! are written as a diff ([`super::links`]) and the changed columns are
//! updated. Beyond Django:
//! - no one changes their own roles here (C1, W2-USR-22): another Admin has to;
//! - a change of email, mobile, Discord id or roles writes a `USER_UPDATE`
//!   audit row with the old and new values (W2-USR-24).
//!
//! After the commit the user's cached roles are dropped, the interest-group
//! lists are refreshed when memberships changed, and the Discord bot is
//! told (`user` / `update`, as Django).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, Errors};
use platform::permission::Permission;
use platform::time::now_micros;
use platform::user_fields::{self, UserUpdate};
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::form::{self, Edit};
use super::links::{self, Campus};
use super::{NOT_AVAILABLE, detail};
use crate::UsersState;
use crate::verification::write::OWN;

/// The success message.
pub const EDITED: &str = "User Edited Successfully";

/// The `UPDATE` of the columns `e` sends.
fn columns(e: &Edit) -> UserUpdate {
    let mut u = UserUpdate::default();
    if let Some(v) = &e.full_name {
        u.set("full_name", Some(v.clone()));
    }
    if let Some(v) = &e.email {
        u.set("email", Some(v.clone()));
    }
    if let Some(v) = &e.mobile {
        u.set("mobile", v.clone());
    }
    if let Some(v) = &e.gender {
        u.set("gender", v.clone());
    }
    if let Some(v) = &e.dob {
        u.set("dob", v.map(|d| d.to_string()));
    }
    if let Some(v) = &e.discord_id {
        u.set("discord_id", v.clone());
    }
    if let Some(v) = &e.district {
        u.set("district_id", v.clone());
    }
    u
}

/// The identity columns `e` changes, as `(old, new)` audit objects.
///
/// ```
/// use users::admin::edit::identity_changes;
/// use users::admin::form::Edit;
/// use serde_json::json;
/// let e = Edit { email: Some("new@x".into()), mobile: Some(None), discord_id: Some(Some("d".into())), ..Edit::default() };
/// let before = [Some("old@x".to_owned()), None, Some("d".to_owned())];
/// let (old, new) = identity_changes(&e, &before);
/// assert_eq!((json!(old), json!(new)), (json!({"email": "old@x"}), json!({"email": "new@x"})));
/// ```
pub fn identity_changes(e: &Edit, before: &[Option<String>; 3]) -> (Map<String, Value>, Map<String, Value>) {
    let sent = [e.email.clone().map(Some), e.mobile.clone(), e.discord_id.clone()];
    let (mut old, mut new) = (Map::new(), Map::new());
    for ((column, sent), was) in ["email", "mobile", "discord_id"].into_iter().zip(sent).zip(before) {
        if let Some(now) = sent
            && now != *was
        {
            old.insert(column.to_owned(), json!(was));
            new.insert(column.to_owned(), json!(now));
        }
    }
    (old, new)
}

/// Writes `e` to `user_id` in one transaction; whether interest-group
/// memberships changed.
async fn write(st: &UsersState, actor: &str, user_id: &str, e: &Edit) -> ApiResult<bool> {
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, user_id).await? {
        return Err(ApiError::bad(NOT_AVAILABLE));
    }
    let now = now_micros();
    let plan = match &e.roles {
        Some(wanted) => Some(links::plan_roles(&mut tx, user_id, wanted).await?),
        None => None,
    };
    let roles_change = plan.as_ref().filter(|p| !p.is_empty());
    if roles_change.is_some() && actor == user_id {
        return Err(ApiError::Forbidden(OWN.to_owned()));
    }
    let before: (Option<String>, Option<String>, Option<String>) =
        sqlx::query_as("SELECT email, mobile, discord_id FROM `user` WHERE id = ?")
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await?;
    if let Some(p) = roles_change {
        links::write_roles(&mut tx, (user_id, actor), p, now).await?;
    }
    if let Some(orgs) = &e.organizations {
        let campus = Campus { department: e.department.as_ref(), year: e.graduation_year.as_ref() };
        links::write_orgs(&mut tx, (user_id, actor), orgs, campus, now).await?;
    }
    let igs = match &e.interest_groups {
        Some(wanted) => links::write_igs(&mut tx, (user_id, actor), wanted, now).await?,
        None => false,
    };
    if let Err(err) = columns(e).run(&mut tx, user_id).await {
        return Err(user_fields::clash(&err).map_or_else(|| ApiError::from(err), Errors::into_general_error));
    }
    let (mut old, mut new) = identity_changes(e, &[before.0, before.1, before.2]);
    if let Some(p) = roles_change {
        let (was, now) = p.titles();
        old.insert("roles".to_owned(), json!(was));
        new.insert("roles".to_owned(), json!(now));
    }
    if !new.is_empty() {
        audited(&mut tx, actor, user_id, (old, new)).await?;
    }
    tx.commit().await?;
    Ok(igs)
}

async fn audited(
    conn: &mut MySqlConnection,
    actor: &str,
    user_id: &str,
    (old, new): (Map<String, Value>, Map<String, Value>),
) -> sqlx::Result<()> {
    let entry = Entry {
        action: Action::UserUpdate,
        actor_id: actor,
        subject_id: Some(user_id),
        ig_id: None,
        entity_name: "user",
        entity_id: user_id,
        old_data: Some(Value::Object(old)),
        new_data: Some(Value::Object(new)),
        remarks: None,
    };
    audit::record(conn, entry).await.map(|_| ())
}

/// `PATCH {user_id}/`.
pub async fn patch(
    State(st): State<UsersState>,
    user: AuthUser,
    Path(user_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::UserManage).await?;
    let pool = &st.core.pool;
    if detail::person(pool, &user_id).await?.is_none() {
        return Err(ApiError::bad(NOT_AVAILABLE));
    }
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_general_error());
    }
    let edit = form::check(pool, &user_id, &body).await?.map_err(Errors::into_general_error)?;
    let igs = write(&st, user.id(), &user_id, &edit).await?;
    st.core.permissions.invalidate(&user_id).await;
    if igs {
        st.core.django_cache.bump_ig_list().await;
    }
    st.core.webhooks.general_update("user", "update", &[&user_id]);
    let p = detail::person(pool, &user_id).await?.ok_or_else(|| ApiError::bad(NOT_AVAILABLE))?;
    Ok(envelope::ok_with(&Message::general(EDITED), &detail::edited(pool, &p).await?))
}

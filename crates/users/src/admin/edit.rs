//! `PATCH {user_id}/`: an Admin edits a user's columns and links.
//!
//! One transaction holds the user row locked (ADR 0017) while the links
//! are written as a diff ([`super::links`]) and the changed columns are
//! updated. Beyond Django:
//! - no one changes their own roles here (C1, W2-USR-22): another Admin has to;
//! - no one changes their own email here either: the change with a code
//!   ([`email_verification::change`]) is the owner's only way (W2-USR-34);
//! - a change of email, mobile, Discord id or roles writes a `USER_UPDATE`
//!   audit row with the old and new values (W2-USR-24);
//! - a new email is unproven, and the reset links and login OTPs mailed to
//!   the old one are revoked ([`proof::on_change`]).
//!
//! After the commit the user's cached roles are dropped, the interest-group
//! lists are refreshed when memberships changed, the Discord bot is told
//! (`user` / `update`, as Django), and after an email change the waiting
//! codes go and a proven old inbox is told ([`proof::after_change`]).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use email_verification::proof::{self, Old};
use interns::membership::Changed;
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
/// An Admin's own email, which only the change with a code moves.
pub const OWN_EMAIL: &str = "Change your own email from your profile, with a code sent to the new address.";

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

/// What a committed edit changed that needs work after the commit.
struct Written {
    /// Interest-group memberships changed.
    igs: bool,
    /// The email moved: the old address and the new one.
    moved: Option<(Old, String)>,
    /// Intern links the role change removed besides the ones it named.
    interns: Changed,
}

/// The old address when `sent` moves `before` to another inbox.
fn moved(before: Option<&str>, verified_at: Option<NaiveDateTime>, sent: Option<&String>) -> Option<Old> {
    let (was, new) = (before.unwrap_or_default(), sent?);
    proof::is_change(was, new).then(|| Old { email: was.to_owned(), verified: verified_at.is_some() })
}

/// Writes `e` to `user_id` in one transaction.
async fn write(st: &UsersState, actor: &str, user_id: &str, e: &Edit) -> ApiResult<Written> {
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, user_id).await?.is_active() {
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
    let before: (Option<String>, Option<String>, Option<String>, Option<NaiveDateTime>) =
        sqlx::query_as("SELECT email, mobile, discord_id, email_verified_at FROM `user` WHERE id = ?")
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await?;
    let old_email = moved(before.0.as_deref(), before.3, e.email.as_ref());
    if old_email.is_some() && actor == user_id {
        return Err(ApiError::Forbidden(OWN_EMAIL.to_owned()));
    }
    let mut interns = Changed::default();
    if let Some(p) = roles_change {
        interns = links::write_roles(&mut tx, (user_id, actor), p, now).await?;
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
    if old_email.is_some() {
        proof::on_change(&mut tx, user_id, None).await?;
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
    Ok(Written { igs, moved: old_email.zip(e.email.clone()), interns })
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
    let body = Body::parse_object(&headers, &bytes)?;
    let edit = form::check(pool, &user_id, &body).await?.map_err(Errors::into_general_error)?;
    let written = write(&st, user.id(), &user_id, &edit).await?;
    st.core.permissions.invalidate(&user_id).await;
    written.interns.clone().sync(&st.core).await;
    if written.igs {
        st.core.django_cache.bump_ig_list().await;
    }
    if let Some((old, new)) = &written.moved {
        proof::after_change(&st.core, &user_id, old, new).await;
    }
    st.core.webhooks.general_update("user", "update", &[&user_id]);
    let p = detail::person(pool, &user_id).await?.ok_or_else(|| ApiError::bad(NOT_AVAILABLE))?;
    Ok(envelope::ok_with(&Message::general(EDITED), &detail::edited(pool, &p).await?))
}

#[cfg(test)]
mod tests {
    use super::moved;

    #[test]
    fn only_another_inbox_moves_the_email_and_its_proof_is_carried() {
        let at = chrono::DateTime::from_timestamp(1_700_000_000, 0).map(|d| d.naive_utc());
        assert!(moved(Some("a@x.org"), at, None).is_none(), "email not sent");
        assert!(moved(Some("a@x.org"), at, Some(&" A@X.org ".to_owned())).is_none(), "same inbox");
        let old = moved(Some("a@x.org"), at, Some(&"b@x.org".to_owned())).unwrap();
        assert_eq!((old.email.as_str(), old.verified), ("a@x.org", true));
        let unproven = moved(Some("a@x.org"), None, Some(&"b@x.org".to_owned())).unwrap();
        assert!(!unproven.verified);
        let empty = moved(None, None, Some(&"b@x.org".to_owned())).unwrap();
        assert_eq!(empty.email, "", "no address before is still a move");
    }
}

//! `POST` (create), `PATCH` (re-point) and `DELETE` (revoke) of
//! `DynamicRoleAPI` and `DynamicUserAPI`
//! (`dynamic_management_view.py`, `dynamic_management_serializer.py`).
//!
//! A create reads `type` (one of the 18 types, exactly) and `role` (a role
//! id) or `user` (an active account's muid or email); every field's error
//! is reported at once, then a duplicate in `non_field_errors`. A re-point
//! reads `new_role` or `new_user`; its body is checked before the grant is
//! looked up, and an unknown grant is "Invalid Dynamic Role" (W5-DYN-4, a
//! 500 in Django), a duplicate is in `general`. A revoke of an unknown
//! grant is "Invalid Dynamic Role". No new grant names `Student` or an
//! interest group's member label (W5-DYN-1). The create answers the role
//! or user id, not a Python repr (W5-DYN-9).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::capability::{Grantee, Refusal, kind, role_refusal};
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, Errors};
use platform::permission::Permission;
use serde_json::{Map, Value};
use sqlx::MySqlConnection;

use super::{ROLES, Table, USERS, account, checked_body, refused_field, text};
use crate::AdminState;

/// `POST dynamic-role/` and `dynamic-role/create/`.
pub async fn grant_role(
    State(st): State<AdminState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    grant(&st, &user, &headers, &bytes, ROLES).await
}

/// `POST dynamic-user/` and `dynamic-user/create/`.
pub async fn grant_user(
    State(st): State<AdminState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    grant(&st, &user, &headers, &bytes, USERS).await
}

/// `PATCH dynamic-role/update/{type_id}/` and `dynamic-role/delete/{type_id}/`.
pub async fn repoint_role(
    State(st): State<AdminState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    repoint(&st, &user, &id, &headers, &bytes, ROLES).await
}

/// `PATCH dynamic-user/update/{type_id}/` and `dynamic-user/delete/{type_id}/`.
pub async fn repoint_user(
    State(st): State<AdminState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    repoint(&st, &user, &id, &headers, &bytes, USERS).await
}

/// `DELETE dynamic-role/delete/{type_id}/` and `dynamic-role/update/{type_id}/`.
pub async fn revoke_role(State(st): State<AdminState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    revoke(&st, &user, &id, ROLES).await
}

/// `DELETE dynamic-user/delete/{type_id}/` and `dynamic-user/update/{type_id}/`.
pub async fn revoke_user(State(st): State<AdminState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    revoke(&st, &user, &id, USERS).await
}

/// A refused write as Django answered it: under the body field, in
/// `non_field_errors` (a create's duplicate, from `validate()`), or in
/// `general` (a re-point's duplicate, raised in `save()`, and an unknown
/// grant).
fn refused(refusal: &Refusal, field: &str, create: bool) -> ApiError {
    let mut errors = Errors::default();
    match refused_field(refusal, field) {
        Some(f) => errors.add(f, refusal.text()),
        None if create => errors.add("non_field_errors", refusal.text()),
        None => return ApiError::bad(refusal.text()),
    }
    errors.into_message_error()
}

/// The id a body names for `table`: a role id as sent, or the account its
/// muid or email names (else its error in `errors`). With `checked`, a role
/// is checked now (no lock), for a body that is refused on another field
/// anyway: Django reports every field at once; otherwise the write checks
/// it under the role's lock.
async fn target(
    conn: &mut MySqlConnection,
    table: Table,
    field: &str,
    named: String,
    checked: bool,
    errors: &mut Errors,
) -> sqlx::Result<Option<String>> {
    match table.grantee {
        Grantee::Role => {
            if checked && let Some(refusal) = role_refusal(conn, &named).await? {
                errors.add(field, refusal.text());
            }
            Ok(Some(named))
        }
        Grantee::User => {
            let found = account(conn, &named).await?;
            if found.is_none() {
                errors.add(field, Refusal::UnknownUser.text());
            }
            Ok(found)
        }
    }
}

/// The role or account id grant `id` stores.
async fn stored(conn: &mut MySqlConnection, grantee: Grantee, id: &str) -> sqlx::Result<String> {
    let sql = match grantee {
        Grantee::Role => "SELECT role FROM dynamic_role WHERE id = ?",
        Grantee::User => "SELECT user_id FROM dynamic_user WHERE id = ?",
    };
    sqlx::query_scalar(sql).bind(id).fetch_one(conn).await
}

/// A create (`DynamicRoleCreateSerializer`, `DynamicUserCreateSerializer`).
async fn grant(
    st: &AdminState,
    user: &AuthUser,
    headers: &HeaderMap,
    bytes: &[u8],
    table: Table,
) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::CapabilityManage).await?;
    let body = Body::parse(headers, bytes)?;
    checked_body(&body, &["type", table.field]).map_err(Errors::into_message_error)?;
    let mut errors = Errors::default();
    let kind = text(&body, "type", &mut errors);
    if kind.as_deref().is_some_and(|k| !kind::is_known(k)) {
        errors.add("type", Refusal::UnknownType.text());
    }
    let named = text(&body, table.field, &mut errors);
    let target = match named {
        Some(named) => {
            let checked = !errors.is_empty();
            let mut conn = st.core.pool.acquire().await?;
            target(&mut conn, table, table.field, named, checked, &mut errors).await?
        }
        None => None,
    };
    let (Some(kind), Some(target), true) = (kind, target, errors.is_empty()) else {
        return Err(errors.into_message_error());
    };
    let mut change = st.core.permissions.capabilities().change(st.core.pool.begin().await?, user.id());
    let id = match change.grant(table.grantee, &kind, &target).await? {
        Ok(id) => id,
        Err(refusal) => return Err(refused(&refusal, table.field, true)),
    };
    let named = stored(change.conn(), table.grantee, &id).await?;
    change.commit().await?;
    let mut data = Map::new();
    data.insert("type".to_owned(), Value::String(kind));
    data.insert(table.field.to_owned(), Value::String(named));
    Ok(ok_with(&Message::general(table.created()), &data))
}

/// A re-point (`DynamicRoleUpdateSerializer`, `DynamicUserUpdateSerializer`).
async fn repoint(
    st: &AdminState,
    user: &AuthUser,
    grant_id: &str,
    headers: &HeaderMap,
    bytes: &[u8],
    table: Table,
) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::CapabilityManage).await?;
    let body = Body::parse(headers, bytes)?;
    checked_body(&body, &[table.new_field]).map_err(Errors::into_message_error)?;
    let mut errors = Errors::default();
    let Some(named) = text(&body, table.new_field, &mut errors) else { return Err(errors.into_message_error()) };
    let target = {
        let mut conn = st.core.pool.acquire().await?;
        target(&mut conn, table, table.new_field, named, false, &mut errors).await?
    };
    let Some(target) = target else { return Err(errors.into_message_error()) };
    let mut change = st.core.permissions.capabilities().change(st.core.pool.begin().await?, user.id());
    if let Err(refusal) = change.repoint(table.grantee, grant_id, &target).await? {
        return Err(refused(&refusal, table.new_field, false));
    }
    change.commit().await?;
    Ok(ok_message(table.updated()))
}

/// A revoke (`destroy`).
async fn revoke(st: &AdminState, user: &AuthUser, grant_id: &str, table: Table) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::CapabilityManage).await?;
    let mut change = st.core.permissions.capabilities().change(st.core.pool.begin().await?, user.id());
    if let Err(refusal) = change.revoke(table.grantee, grant_id).await? {
        return Err(ApiError::bad(refusal.text()));
    }
    change.commit().await?;
    Ok(ok_message(table.deleted()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The `message` of a refusal's envelope.
    fn message(e: ApiError) -> Value {
        let ApiError::BadRequest { message, .. } = e else { panic!("not a 400: {e:?}") };
        let mut map = Map::new();
        map.insert("general".to_owned(), Value::Array(message.general));
        map.extend(message.extra);
        Value::Object(map)
    }

    #[test]
    fn refusals_go_where_django_raised_them() {
        let learner = Refusal::LearnerRole("Student".into());
        assert_eq!(
            message(refused(&learner, "role", true)),
            json!({"general": [], "role": ["'Student' is held by every learner and cannot hold a capability."]})
        );
        assert_eq!(
            message(refused(&Refusal::Exists(Grantee::Role), "role", true)),
            json!({"general": [], "non_field_errors": ["Dynamic Role already exists"]})
        );
        assert_eq!(
            message(refused(&Refusal::Exists(Grantee::User), "new_user", false)),
            json!({"general": ["Dynamic User already exists"]})
        );
        assert_eq!(
            message(refused(&Refusal::NoGrant(Grantee::Role), "new_role", false)),
            json!({"general": ["Invalid Dynamic Role"]})
        );
        assert_eq!(
            message(refused(&Refusal::UnknownUser, "new_user", false)),
            json!({"general": [], "new_user": ["Enter a valid user"]})
        );
    }
}

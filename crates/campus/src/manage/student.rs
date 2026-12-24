//! `PATCH change-student-type/<member_id>/` (Django's `ChangeStudentTypeAPI`): marks a member of the
//! caller's college as an alumnus or a current student.
//!
//! The member is a member of the college ([`crate::scope::Scope::members`]) and the flag is written on their
//! member link, the newest verified link to the college that the student pages show
//! ([`crate::college::student::MEMBER_LINK`]). Django could not do it at all: the pages gave no `user_id`, an
//! unknown member made `save()` call a missing `create()` (500), and an empty body set `is_alumni` to false.
//! Here an unknown member answers 400 "Student not found", `is_alumni` is required, and only that column is
//! written (W3-CMP-3). The body follows the project's strict serializers: an unknown key is refused first.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, Errors, REQUIRED, boolean_field};
use platform::permission::Permission;
use platform::sql::Arg;

use crate::CampusState;
use crate::college::{own_college, student};

/// The 400 for a member id that is not a member of the caller's college.
pub const NO_STUDENT: &str = "Student not found";
/// Django's success text.
pub const DONE: &str = "Student Type updated successfully";

/// The `is_alumni` of `body`, or the serializer's errors: unknown keys first (all of them), then the field.
///
/// ```
/// use campus::manage::student::is_alumni;
/// use platform::form::Body;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// assert_eq!(is_alumni(&body(serde_json::json!({"is_alumni": "true"}))), Ok(true));
/// assert_eq!(is_alumni(&body(serde_json::json!({"is_alumni": 0}))), Ok(false));
/// let e = is_alumni(&body(serde_json::json!({}))).unwrap_err();
/// assert_eq!(serde_json::Value::Object(e.0), serde_json::json!({"is_alumni": ["This field is required."]}));
/// ```
///
/// # Errors
/// The field errors.
pub fn is_alumni(body: &Body) -> Result<bool, Errors> {
    if let Some(unknown) = body.unknown_fields(&["is_alumni"]) {
        return Err(unknown);
    }
    let mut errors = Errors::default();
    match body.get("is_alumni").map(|v| boolean_field(v, false)) {
        Some(Ok(Some(flag))) => return Ok(flag),
        Some(Err(text)) => errors.add("is_alumni", text),
        Some(Ok(None)) | None => errors.add("is_alumni", REQUIRED),
    }
    Err(errors)
}

/// `PATCH change-student-type/<member_id>/`.
pub async fn change(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(member_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CampusManage).await?;
    let college = own_college(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    let alumni = is_alumni(&body).map_err(Errors::into_message_error)?;
    let mut tx = st.core.pool.begin().await?;
    platform::db::lock_users(&mut tx, &[user.id(), member_id.as_str()]).await?;
    let mut w = student::rows(&college);
    w.and("u.id = ?", [Arg::Str(member_id)]);
    let sql = format!(
        "SELECT ml.id FROM `user` u JOIN user_organization_link ml ON ml.user_id = u.id WHERE {} FOR UPDATE OF ml",
        w.sql()
    );
    let link: Option<String> =
        platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
            .fetch_optional(&mut *tx)
            .await?;
    let link = link.ok_or_else(|| ApiError::bad(NO_STUDENT))?;
    sqlx::query("UPDATE user_organization_link SET is_alumni = ? WHERE id = ?")
        .bind(alumni)
        .bind(&link)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(envelope::ok_message(DONE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn errors(v: &Value) -> Value {
        Value::Object(is_alumni(&Body::from_json(v.as_object().unwrap().clone())).unwrap_err().0)
    }

    #[test]
    fn unknown_keys_come_before_the_field() {
        assert_eq!(errors(&json!({"is_alumni": "maybe", "user_id": "x"})), json!({"user_id": ["Unknown field."]}));
        assert_eq!(errors(&json!({"is_alumni": "maybe"})), json!({"is_alumni": ["Must be a valid boolean."]}));
        assert_eq!(errors(&json!({"is_alumni": null})), json!({"is_alumni": ["This field may not be null."]}));
    }
}

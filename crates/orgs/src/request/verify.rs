//! `POST verify/{uorg_id}/` (`VerifyOrganizationAPI`,
//! `OrganizationVerifySerializer`): an Admin approves a request, mapping it
//! onto an organisation, or rejects it.
//!
//! The body is `{verified, org_id}`: `verified` a required boolean (a form
//! that leaves it out sends `false`, as DRF reads forms), `org_id` an
//! organisation id, needed to approve ([`PICK`]). Its errors are
//! `general: [{field: [message]}]`, as Django's.
//!
//! Fixed (W3-ORG-16): the requester's row and then the request are locked,
//! so two decisions queue and the second sees the first ([`ALREADY`]). The
//! chosen organisation must be of the requested type ([`mismatch`]). A
//! College approval applies the rule of `POST organization/`: it replaces
//! the requester's newest College membership, removes older ones, and grants
//! the Student role; any other type adds a verified membership with the
//! request's department and year, as Django's. The membership is the
//! Admin's (`created_by`). A suspended requester's request answers
//! [`NOT_FOUND`] (ADR 0012). The decision and its audit row commit together
//! (W3-ORG-26).
//!
//! As Django's: a rejected request can still be approved; an approval onto
//! an organisation the requester already belongs to answers [`LINKED`].

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, Errors, REQUIRED, boolean_field, primary_key_field};
use platform::permission::Permission;
use platform::time::now_micros;
use serde_json::json;
use sqlx::MySqlConnection;

use crate::OrgsState;
use crate::kind::OrgType;
use crate::trail::{self, About};

/// An unknown request, or one whose requester is suspended.
pub const NOT_FOUND: &str = "Organization does not exist";
/// A request already approved.
pub const ALREADY: &str = "Organization already verified";
/// An approval onto an organisation the requester already belongs to.
pub const LINKED: &str = "Unable to assign organization to user";
/// An approval without an organisation.
pub const PICK: &str = "Select the organization to map this request to.";
/// A decision made.
pub const DONE: &str = "Organization verified successfully";

/// The audit rows' table.
const ENTITY: &str = "unverified_organization";

/// An approval onto an organisation of another type than requested.
///
/// ```
/// assert_eq!(orgs::request::verify::mismatch("college"), "The selected organization is not a College.");
/// assert_eq!(orgs::request::verify::mismatch("Guild"), "The selected organization is not a Guild.");
/// ```
pub fn mismatch(requested: &str) -> String {
    let kind = OrgType::parse(requested).map_or(requested, |k| k.as_str());
    format!("The selected organization is not a {kind}.")
}

/// The membership's `graduation_year` (`VARCHAR(10)`) for the request's
/// year: `None` for a year the column cannot hold.
///
/// ```
/// use orgs::request::verify::link_year;
/// assert_eq!(link_year(Some(2027)), Some("2027".to_owned()));
/// assert_eq!(link_year(Some(-2_147_483_648)), None);
/// assert_eq!(link_year(None), None);
/// ```
pub fn link_year(year: Option<i32>) -> Option<String> {
    year.map(|y| y.to_string()).filter(|text| text.len() <= 10)
}

/// The body's `verified` (`BooleanField(required=True)`).
///
/// # Errors
/// DRF's message.
pub fn verified(body: &Body) -> Result<bool, String> {
    match body.get("verified") {
        None if body.is_form() => Ok(false),
        None => Err(REQUIRED.to_owned()),
        Some(v) => boolean_field(v, false).map(|b| b.unwrap_or(false)),
    }
}

/// A checked body: the decision and the organisation (read `FOR SHARE`).
///
/// # Errors
/// A failed query; the field errors are the inner `Err`.
async fn decision(conn: &mut MySqlConnection, body: &Body) -> sqlx::Result<Result<(bool, Option<String>), Errors>> {
    if let Some(errors) = body.shape_errors() {
        return Ok(Err(errors));
    }
    let mut errors = Errors::default();
    let approve = verified(body).map_err(|message| errors.add("verified", message)).ok();
    let org = match body.get("org_id") {
        None => None,
        Some(v) => primary_key_field(&mut *conn, "organization", v, true)
            .await?
            .map_err(|message| errors.add("org_id", message))
            .ok()
            .flatten(),
    };
    if !errors.is_empty() {
        return Ok(Err(errors));
    }
    if approve == Some(true) && org.is_none() {
        errors.add("org_id", PICK);
        return Ok(Err(errors));
    }
    Ok(Ok((approve == Some(true), org)))
}

/// The request as the decision reads it.
#[derive(Debug, sqlx::FromRow)]
struct Request {
    verified: Option<bool>,
    org_type: String,
    department_id: Option<String>,
    graduation_year: Option<i32>,
}

/// Maps the request of `member` onto `org`; answers the membership id and
/// whether the Student role was added.
async fn approve(
    conn: &mut MySqlConnection,
    admin: &str,
    member: &str,
    org: &str,
    req: &Request,
) -> ApiResult<(String, bool)> {
    let same: bool = sqlx::query_scalar("SELECT org_type = ? FROM organization WHERE id = ?")
        .bind(&req.org_type)
        .bind(org)
        .fetch_one(&mut *conn)
        .await?;
    if !same {
        return Err(ApiError::bad(mismatch(&req.org_type)));
    }
    let held: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM user_organization_link WHERE user_id = ? AND org_id = ?)")
            .bind(member)
            .bind(org)
            .fetch_one(&mut *conn)
            .await?;
    if held {
        return Err(ApiError::bad(LINKED));
    }
    let year = link_year(req.graduation_year);
    if OrgType::parse(&req.org_type) == Some(OrgType::College) {
        let link = users::org_link::Request {
            organization: Some(org.to_owned()),
            department: req.department_id.clone(),
            graduation_year: year,
            is_student: false,
        };
        let (id, added) = users::org_link::write(conn, member, org, &link).await?;
        sqlx::query("UPDATE user_organization_link SET created_by = ? WHERE id = ?")
            .bind(admin)
            .bind(&id)
            .execute(&mut *conn)
            .await?;
        return Ok((id, added));
    }
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_organization_link
           (id, user_id, org_id, department_id, graduation_year, verified, is_alumni, created_by, created_at)
         VALUES (?, ?, ?, ?, ?, 1, 0, ?, ?)",
    )
    .bind(&id)
    .bind(member)
    .bind(org)
    .bind(&req.department_id)
    .bind(&year)
    .bind(admin)
    .bind(now_micros())
    .execute(&mut *conn)
    .await?;
    Ok((id, false))
}

/// `POST verify/{uorg_id}/`.
pub async fn decide(
    State(st): State<OrgsState>,
    user: AuthUser,
    Path(uorg_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let member: Option<String> = sqlx::query_scalar("SELECT created_by FROM unverified_organization WHERE id = ?")
        .bind(&uorg_id)
        .fetch_optional(&st.core.pool)
        .await?;
    let member = member.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, &member).await?.is_active() {
        return Err(ApiError::bad(NOT_FOUND));
    }
    let req: Option<Request> = sqlx::query_as(
        "SELECT verified, org_type, department_id, graduation_year FROM unverified_organization
          WHERE id = ? AND created_by = ? FOR UPDATE",
    )
    .bind(&uorg_id)
    .bind(&member)
    .fetch_optional(&mut *tx)
    .await?;
    let req = req.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let (approved, org) = decision(&mut tx, &body).await?.map_err(Errors::into_general_error)?;
    if req.verified == Some(true) {
        return Err(ApiError::bad(ALREADY));
    }
    let (link, added) = match org.as_deref().filter(|_| approved) {
        Some(org) => {
            let (link, added) = approve(&mut tx, user.id(), &member, org, &req).await?;
            (Some(link), added)
        }
        None => (None, false),
    };
    sqlx::query(
        "UPDATE unverified_organization SET verified = ?, org_id = ?, verified_by = ?, verified_at = ? WHERE id = ?",
    )
    .bind(approved)
    .bind(&org)
    .bind(user.id())
    .bind(now_micros())
    .bind(&uorg_id)
    .execute(&mut *tx)
    .await?;
    let about = About { entity: ENTITY, id: &uorg_id, subject: Some(&member) };
    let old = json!({"verified": req.verified});
    let new = json!({"verified": approved, "org_id": org, "link_id": link});
    trail::record(&mut tx, Action::OrgVerify, user.id(), about, Some(old), Some(new)).await?;
    tx.commit().await?;
    if added {
        st.core.permissions.invalidate(&member).await;
    }
    Ok(envelope::ok_message(DONE))
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue, header};
    use serde_json::json;

    use super::*;

    fn form(text: &str) -> Body {
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-www-form-urlencoded"));
        Body::parse(&headers, text.as_bytes()).unwrap()
    }

    #[test]
    fn verified_reads_as_drf_reads_a_required_boolean() {
        let json = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
        assert_eq!(verified(&json(json!({}))), Err(REQUIRED.to_owned()), "JSON must send it");
        assert_eq!(verified(&json(json!({"verified": true}))), Ok(true));
        assert_eq!(verified(&json(json!({"verified": "false"}))), Ok(false));
        assert_eq!(verified(&json(json!({"verified": null}))), Err("This field may not be null.".to_owned()));
        assert_eq!(verified(&form("org_id=x")), Ok(false), "a form that leaves it out sends false");
        assert_eq!(verified(&form("verified=on")), Ok(true));
        assert_eq!(verified(&form("verified=")), Err("Must be a valid boolean.".to_owned()));
    }
}

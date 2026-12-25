//! Merging one organisation into another: Django's `OrganizationMergerView`
//! (`GET` and `PATCH merge_organizations/{organisation_id}/`, for Admins)
//! and `TransferAPI` (`POST transfer/`, for Admins and holders of the
//! Manage Organization capability).
//!
//! - **The preview** (`GET`) reads `source_org` (a code) from the query
//!   string and lists the source's rows by relation ([`preview`]), echoing
//!   `source_org` (owner Q4; W3-ORG-3: Django read it from the body of a
//!   GET, which the dashboard never sends, and summarised the destination).
//! - **The merge** (`PATCH`, body `source_org`) and **the transfer**
//!   (`from_id` and `to_id`, codes) run one [`run::merge`] in one
//!   transaction: every relation moves ([`relations`]), the destination
//!   keeps its one-of-a-kind rows (owner Q3), memberships are deduplicated,
//!   the source is deleted and an audit row is written (owner Q2; W3-ORG-7,
//!   W3-ORG-23). The transfer keeps Django's body and messages, and
//!   refuses one organisation named twice.
//! - The preview, the merge and the transfer refuse two organisations of
//!   different types (W4-ORG-8: Django merged a Company into a College);
//!   the merge and the transfer check the locked rows.
//! - After the commit the signup lists are read again and Discord hears
//!   that a community source is gone (W3-ORG-19: Django said nothing).

pub mod preview;
pub mod relations;
pub mod run;
pub mod transfer;

use axum::Router;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::{get, post};
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, NULL, REQUIRED};
use platform::pagination::query_last;
use platform::permission::Permission;
use platform::py::to_str;
use platform::search::fold;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::institute::write::Stored;
use crate::kind::OrgType;
use crate::{ORGANISATION, OrgsState};

/// An unknown destination id (Django's text).
pub const NO_DEST: &str = "An organization with the given id doesn't exist";
/// An unknown `source_org` code (the serializer's `does_not_exist`).
pub const NO_SOURCE: &str = "An organization with the given code doesn't exist";
/// A `source_org` naming the destination.
pub const ITSELF: &str = "You can't merge an organization into itself.";
/// Two organisations of different types (W4-ORG-8).
pub const OTHER_TYPE: &str = "You can't merge organizations of different types.";

/// A merge done.
///
/// ```
/// assert_eq!(orgs::merge::merged("CET"), "Organizations merged successfully into CET.");
/// ```
pub fn merged(title: &str) -> String {
    format!("Organizations merged successfully into {title}.")
}

/// Whether two organisation types are one, compared folded as the
/// column's collation compares them.
///
/// ```
/// use orgs::merge::same_type;
/// assert!(same_type("College", "college"));
/// assert!(!same_type("College", "School"));
/// ```
pub fn same_type(a: &str, b: &str) -> bool {
    fold(a) == fold(b)
}

/// The merge and transfer routes.
pub fn router() -> Router<OrgsState> {
    Router::new()
        .route(&format!("{ORGANISATION}/merge_organizations/{{organisation_id}}/"), get(show).patch(apply))
        .route(&format!("{ORGANISATION}/transfer/"), post(transfer::transfer))
}

/// The code a `source_org` value names, or DRF's message for it (a
/// `SlugRelatedField`: absent is required, null and `""` are null, any
/// other value is looked up as Python's `str()` of it, as Django's
/// `CharField` lookup does).
///
/// ```
/// use orgs::merge::source_code;
/// use serde_json::json;
/// assert_eq!(source_code(Some(&json!("cet"))), Ok("cet".into()));
/// assert_eq!(source_code(Some(&json!(12))), Ok("12".into()));
/// assert_eq!(source_code(Some(&json!(true))), Ok("True".into()));
/// assert_eq!(source_code(None), Err("This field is required.".into()));
/// assert_eq!(source_code(Some(&json!(null))), Err("This field may not be null.".into()));
/// assert_eq!(source_code(Some(&json!(""))), Err("This field may not be null.".into()));
/// ```
///
/// # Errors
/// DRF's message.
pub fn source_code(value: Option<&Value>) -> Result<String, String> {
    match value {
        None => Err(REQUIRED.to_owned()),
        Some(Value::Null) => Err(NULL.to_owned()),
        Some(Value::String(s)) if s.is_empty() => Err(NULL.to_owned()),
        Some(v) => Ok(to_str(v)),
    }
}

/// A merge's refusal of its source: `general: [{"source_org": [text]}]`.
fn refused(text: &str) -> ApiError {
    ApiError::bad_general(json!({"source_org": [text]}))
}

/// `source` refused for `dest` when their types differ (W4-ORG-8).
fn alike(dest: &Stored, source: &Stored) -> ApiResult<()> {
    if same_type(&dest.org_type, &source.org_type) { Ok(()) } else { Err(refused(OTHER_TYPE)) }
}

/// The locked `(dest, source)` of a merge, or its refusal: a destination
/// gone since it was read is [`NO_DEST`], a source gone is [`NO_SOURCE`],
/// and two types are [`OTHER_TYPE`].
fn locked(pair: (Option<Stored>, Option<Stored>)) -> ApiResult<(Stored, Stored)> {
    match pair {
        (None, _) => Err(ApiError::bad(NO_DEST)),
        (_, None) => Err(refused(NO_SOURCE)),
        (Some(dest), Some(source)) => alike(&dest, &source).map(|()| (dest, source)),
    }
}

/// The source `value` names for a merge into `dest`, or the refusal
/// (`general: [{"source_org": [message]}]`).
async fn source(conn: &mut MySqlConnection, value: Option<&Value>, dest: &Stored) -> ApiResult<Stored> {
    let code = source_code(value).map_err(|t| refused(&t))?;
    let found = run::by_code(conn, &code).await?.ok_or_else(|| refused(NO_SOURCE))?;
    if found.id == dest.id {
        return Err(refused(ITSELF));
    }
    Ok(found)
}

/// `GET merge_organizations/{organisation_id}/?source_org=<code>`.
pub async fn show(
    State(st): State<OrgsState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let mut conn = st.core.pool.acquire().await?;
    let dest = run::by_id(&mut conn, &id).await?.ok_or_else(|| ApiError::bad(NO_DEST))?;
    let sent = query_last(raw.as_deref(), "source_org").map(Value::String);
    let source = source(&mut conn, sent.as_ref(), &dest).await?;
    alike(&dest, &source)?;
    let summary = preview::summary(&mut conn, &dest.id, &source.id, run::is_college(&dest)).await?;
    Ok(envelope::ok(&json!({"update_summary": summary, "source_org": source.code})))
}

/// `PATCH merge_organizations/{organisation_id}/` with `source_org`.
pub async fn apply(
    State(st): State<OrgsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let mut tx = st.core.pool.begin().await?;
    let dest = run::by_id(&mut tx, &id).await?.ok_or_else(|| ApiError::bad(NO_DEST))?;
    let body = Body::parse_object(&headers, &bytes)?;
    let source = source(&mut tx, body.get("source_org"), &dest).await?;
    let (dest, source) = locked(run::lock_pair(&mut tx, &dest.id, &source.id).await?)?;
    run::merge(&mut tx, &dest, &source, user.id(), Action::OrgMerge).await?;
    tx.commit().await?;
    merged_away(&st, &source);
    Ok(envelope::ok_message(merged(&dest.title)))
}

/// After a committed merge: the signup lists are read again, and Discord
/// hears that a community source is gone.
pub(crate) fn merged_away(st: &OrgsState, source: &Stored) {
    st.changed();
    if OrgType::parse(&source.org_type) == Some(OrgType::Community) {
        st.core.webhooks.general_update("community", "delete", &[&source.title]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::run::sample;

    /// A refusal's `(general, response)`.
    pub(crate) fn parts(e: ApiError) -> (Vec<Value>, Value) {
        match e {
            ApiError::BadRequest { message, response } => (message.general, *response),
            other => panic!("not a 400: {other:?}"),
        }
    }

    #[test]
    fn a_locked_merge_refuses_what_went_and_other_types() {
        let (dest, source) = (sample("d", "College"), sample("s", "college"));
        assert_eq!(locked((Some(dest.clone()), Some(source.clone()))).unwrap(), (dest.clone(), source.clone()));
        let bad = |pair| parts(locked(pair).unwrap_err());
        assert_eq!(bad((None, Some(source.clone()))), (vec![json!(NO_DEST)], json!({})), "the destination went");
        assert_eq!(bad((None, None)), (vec![json!(NO_DEST)], json!({})));
        assert_eq!(bad((Some(dest.clone()), None)), (vec![json!({"source_org": [NO_SOURCE]})], json!({})));
        let other = sample("s", "Company");
        assert_eq!(bad((Some(dest), Some(other))), (vec![json!({"source_org": [OTHER_TYPE]})], json!({})));
    }
}

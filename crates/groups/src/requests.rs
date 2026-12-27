//! Requests for new interest groups (`InterestGroupRequestAPI`): the list,
//! the Admin's review and the cancel. Submitting a request
//! (`POST ig/request/`) is [`crate::write::create::request`].
//!
//! A request is a group in status `requested`, created by its requester.
//! The review moves it to `active`, `rejected` or `cancelled` and nothing
//! else (Q5; Django let an Admin set any status on any group, W2-IGA-11);
//! approving creates the group's roles ([`crate::lifecycle`]). A cancel,
//! by its requester or a reviewer (`ig.review`), applies to a request still `requested`
//! (Django let an Admin cancel an active group). Every refusal of access is
//! 403 with Django's text (W2-IGA-4).

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use notify::write::{Note, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::permission::Permission;
use platform::sql::{Arg, Where, fetch_in};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::access::IgRoles;
use crate::card::{self, IgRow};
use crate::lifecycle;
use crate::{GroupsState, read};

/// The statuses Django accepts in `status`, in its order.
pub const STATUSES: [&str; 4] = ["active", "requested", "cancelled", "rejected"];

/// Django's text for a status outside [`STATUSES`].
///
/// ```
/// assert_eq!(groups::requests::invalid_status(), "Invalid status. Must be one of: active, requested, cancelled, rejected");
/// ```
pub fn invalid_status() -> String {
    format!("Invalid status. Must be one of: {}", STATUSES.join(", "))
}

/// The request list (`InterestGroupRequestAPI.get`).
const REQUESTS: List<'static> = List {
    count_from: read::FROM,
    select: card::SELECT,
    sort: SortMap(&[
        ("name", &["ig.name"]),
        ("status", &["ig.status"]),
        ("ig_name", &["ig.name"]),
        ("user_full_name", &["cu.full_name"]),
        ("created_at", &["ig.created_at"]),
        ("created_on", &["ig.created_at"]),
        ("updated_on", &["ig.updated_at"]),
    ]),
    tiebreak: "ig.id",
    default_order: "ig.id ASC",
};

/// A requester: μID, name, and their company's title when they hold the
/// Company role.
type Requester = (String, String, Option<String>);

/// The requesters of `rows`, by user id, in one query. A requester's
/// company is their first company link (Django's lowest-id link); the
/// Company role counts through a verified, active, unrevoked link.
async fn requesters(pool: &MySqlPool, rows: &[IgRow]) -> sqlx::Result<HashMap<String, Requester>> {
    let ids: Vec<&str> = rows.iter().filter_map(|r| r.created_by_id.as_deref()).collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let found: Vec<(String, String, String, Option<String>)> = fetch_in(
        pool,
        concat!(
            "SELECT u.id, u.muid, u.full_name,
                IF(EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                           WHERE rl.user_id = u.id AND r.title = 'Company' AND ",
            platform::held_link!("rl"),
            "),
                   (SELECT o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                    WHERE l.user_id = u.id AND o.org_type = 'Company' ORDER BY l.id LIMIT 1), NULL)
         FROM `user` u WHERE u.id IN ({ids})"
        ),
        &[],
        &ids,
    )
    .await?;
    Ok(found.into_iter().map(|(id, muid, name, company)| (id, (muid, name, company))).collect())
}

/// A card with Django's three requester fields after its own.
fn with_requester(mut card: Value, who: Option<&Requester>) -> Value {
    if let Some(map) = card.as_object_mut() {
        map.insert("requester_muid".into(), json!(who.map(|w| &w.0)));
        map.insert("requester_name".into(), json!(who.map(|w| &w.1)));
        map.insert("company_name".into(), json!(who.and_then(|w| w.2.as_ref())));
    }
    card
}

/// `GET ig/request/`: the caller's requests, or anyone's for a reviewer (`ig.review`)
/// (`user_id` picks one requester). Cancelled ones only when `status` asks.
pub async fn list(State(st): State<GroupsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::IgRequest).await?;
    let raw = raw.as_deref();
    let roles = IgRoles::load(&st.core.permissions, &user).await?;
    let any = st.core.permissions.everywhere(&user, Permission::IgReview).await?;
    let mut w = Where::default();
    match query_last(raw, "user_id").filter(|u| !u.is_empty()) {
        Some(target) if target != user.id() && !any => {
            return Err(ApiError::Forbidden("You can only view your own IG requests".into()));
        }
        Some(target) => {
            w.and("ig.created_by = ?", [Arg::Str(target)]);
        }
        None if !any => {
            w.and("ig.created_by = ?", [Arg::Str(user.id().to_owned())]);
        }
        None => {}
    }
    match query_last(raw, "status").filter(|s| !s.is_empty()) {
        Some(s) if !STATUSES.contains(&s.as_str()) => return Err(ApiError::bad(invalid_status())),
        Some(s) => {
            w.and("ig.status = ?", [Arg::Str(s)]);
        }
        None => {
            w.and("ig.status <> 'cancelled'", []);
        }
    }
    w.search(&["ig.name", "ig.code", "ig.category"], PageQuery::parse(raw).search.as_deref());
    let pool = &st.core.pool;
    let page = REQUESTS.fetch::<IgRow>(pool, raw, &w.sql(), w.args()).await?;
    let cards = card::cards(pool, &st.core.media, &page.rows, |ig| roles.emails(ig)).await?;
    let who = requesters(pool, &page.rows).await?;
    let items: Vec<Value> = cards
        .into_iter()
        .zip(&page.rows)
        .map(|(c, ig)| with_requester(c, ig.created_by_id.as_ref().and_then(|id| who.get(id))))
        .collect();
    Ok(paged::respond(&items, &page.pagination))
}

/// The status a review asks for: Django's "required" when `status` is
/// missing or falsy, its "invalid" text when it is not a known status.
///
/// ```
/// use groups::requests::asked_status;
/// use serde_json::json;
/// assert_eq!(asked_status(Some(&json!("active"))).unwrap(), "active");
/// assert!(asked_status(None).is_err() && asked_status(Some(&json!(""))).is_err());
/// assert!(asked_status(Some(&json!("inactive"))).is_err() && asked_status(Some(&json!(5))).is_err());
/// ```
///
/// # Errors
/// Django's text, as a 400.
pub fn asked_status(value: Option<&Value>) -> Result<String, ApiError> {
    let falsy = match value {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => !b,
        Some(Value::Number(n)) => n.as_f64() == Some(0.0),
        Some(Value::String(s)) => s.is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(o)) => o.is_empty(),
    };
    if falsy {
        return Err(ApiError::bad("Status field is required"));
    }
    match value.and_then(Value::as_str) {
        Some(s) if STATUSES.contains(&s) => Ok(s.to_owned()),
        _ => Err(ApiError::bad(invalid_status())),
    }
}

/// Why a group in `from` cannot be reviewed to `to`, or `None` (Q5).
///
/// ```
/// use groups::requests::review_refusal;
/// assert_eq!(review_refusal("requested", "rejected"), None);
/// assert_eq!(review_refusal("requested", "requested").as_deref(), Some("Interest Group is already requested"));
/// assert_eq!(
///     review_refusal("active", "rejected").as_deref(),
///     Some("Interest Group is 'active': only a requested Interest Group can be reviewed")
/// );
/// ```
pub fn review_refusal(from: &str, to: &str) -> Option<String> {
    if from != "requested" {
        Some(format!("Interest Group is '{from}': only a requested Interest Group can be reviewed"))
    } else if to == "requested" {
        Some("Interest Group is already requested".to_owned())
    } else {
        None
    }
}

/// What the requester is told when their request becomes `status`:
/// title, text, and whether the note has the "View" button to the group.
fn notice(name: &str, status: &str) -> Option<(&'static str, String, bool)> {
    match status {
        "active" => Some((
            "Interest Group Approved",
            format!("Your Interest Group request \"{name}\" has been approved and is now active!"),
            true,
        )),
        "rejected" => Some((
            "Interest Group Rejected",
            format!("Your Interest Group request \"{name}\" has been rejected."),
            false,
        )),
        _ => None,
    }
}

/// `PATCH ig/request/{pk}/`: an Admin approves, rejects or cancels a
/// request. The requester is told of an approval or a rejection.
pub async fn review(
    State(st): State<GroupsState>,
    user: AuthUser,
    Path(pk): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::IgReview).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let ig = lifecycle::lock(&mut tx, &pk).await?.ok_or_else(|| ApiError::bad("Interest Group not found"))?;
    let status = asked_status(body.get("status"))?;
    if let Some(refusal) = review_refusal(&ig.status, &status) {
        return Err(ApiError::bad(refusal));
    }
    let (created, at) = lifecycle::set_status(&mut tx, &ig, &status, user.id()).await?;
    let mut outbox = Outbox::new();
    let url = format!("/interest-groups/{}/", ig.id);
    if ig.created_by != user.id()
        && let Some((title, description, view)) = notice(&ig.name, &status)
    {
        let note = Note {
            title,
            description: &description,
            button: view.then_some("View"),
            url: view.then_some(url.as_str()),
            created_by: user.id(),
        };
        outbox.personal(&mut tx, &[&ig.created_by], &note).await?;
    }
    outbox.commit(tx, &st.core.django_cache).await?;
    // Only an approval changes which groups are active.
    if status == "active" {
        lifecycle::announce(&st, &ig, created).await;
    }
    let roles = IgRoles::load(&st.core.permissions, &user).await?;
    let row = card::row(&st.core.pool, &ig.id, "TRUE").await?.ok_or(ApiError::NotFound)?;
    let mut cards = card::cards(&st.core.pool, &st.core.media, std::slice::from_ref(&row), |g| roles.emails(g)).await?;
    let mut saved = cards.pop().unwrap_or(Value::Null);
    // Django answers the object it saved, whose time keeps its fraction.
    saved["updated_at"] = json!(drf_datetime(at));
    let message = Message::general(format!("Interest Group status updated to '{status}'"));
    Ok(envelope::ok_with(&message, &json!({ "interestGroup": saved })))
}

/// `DELETE ig/request/{pk}/`: the requester or a reviewer (`ig.review`) cancels a request
/// still `requested`.
pub async fn cancel(State(st): State<GroupsState>, user: AuthUser, Path(pk): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::IgRequest).await?;
    let admin = st.core.permissions.everywhere(&user, Permission::IgReview).await?;
    let mut tx = st.core.pool.begin().await?;
    let ig = lifecycle::lock(&mut tx, &pk).await?.ok_or_else(|| ApiError::bad("Interest Group request not found."))?;
    if !admin && ig.created_by != user.id() {
        return Err(ApiError::Forbidden("You can only cancel your own IG requests.".into()));
    }
    if ig.status != "requested" {
        return Err(ApiError::bad(format!(
            "Cannot cancel a request that is already '{}'. Only 'requested' status can be cancelled.",
            ig.status
        )));
    }
    lifecycle::set_status(&mut tx, &ig, "cancelled", user.id()).await?;
    tx.commit().await?;
    Ok(envelope::ok_message("Interest Group request cancelled successfully."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approvals_link_the_group_and_rejections_do_not() {
        let (title, text, view) = notice("Web", "active").unwrap();
        assert_eq!((title, view), ("Interest Group Approved", true));
        assert_eq!(text, "Your Interest Group request \"Web\" has been approved and is now active!");
        let (title, text, view) = notice("Web", "rejected").unwrap();
        assert_eq!((title, view), ("Interest Group Rejected", false));
        assert_eq!(text, "Your Interest Group request \"Web\" has been rejected.");
        assert!(notice("Web", "cancelled").is_none());
    }

    /// The general text of a refusal.
    fn refused(value: Option<&Value>) -> String {
        match asked_status(value) {
            Err(ApiError::BadRequest { message, .. }) => message.general[0].as_str().unwrap_or_default().to_owned(),
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn a_status_is_required_and_known() {
        for falsy in [None, Some(Value::Null), Some(json!("")), Some(json!(0)), Some(json!(false)), Some(json!([]))] {
            assert_eq!(refused(falsy.as_ref()), "Status field is required", "{falsy:?}");
        }
        assert_eq!(refused(Some(&json!({}))), "Status field is required");
        for unknown in [json!("inactive"), json!("Active"), json!(1), json!(true), json!(["active"])] {
            assert_eq!(refused(Some(&unknown)), invalid_status(), "{unknown:?}");
        }
        assert_eq!(asked_status(Some(&json!("rejected"))).unwrap(), "rejected");
        assert_eq!(invalid_status(), "Invalid status. Must be one of: active, requested, cancelled, rejected");
    }

    #[test]
    fn reviews_take_requested_groups_elsewhere() {
        assert_eq!(review_refusal("requested", "active"), None);
        assert_eq!(review_refusal("requested", "cancelled"), None);
        assert_eq!(review_refusal("requested", "requested").as_deref(), Some("Interest Group is already requested"));
        assert_eq!(
            review_refusal("active", "rejected").as_deref(),
            Some("Interest Group is 'active': only a requested Interest Group can be reviewed")
        );
    }

    #[test]
    fn requester_fields_follow_the_card() {
        let card = with_requester(json!({"id": "g"}), Some(&("m@x".into(), "Ann".into(), None)));
        let keys: Vec<&str> = card.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["id", "requester_muid", "requester_name", "company_name"]);
        assert_eq!(card["company_name"], Value::Null);
        assert_eq!(with_requester(json!({}), None)["requester_muid"], Value::Null);
    }
}

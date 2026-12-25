//! The campus and group side: `GET collaborations/discover/`,
//! `GET collaborations/incoming/` and `POST collaborations/{id}/respond/`
//! (Django `CompanyCollaborationDiscoverAPI`,
//! `CompanyCollaborationIncomingAPI`, `CompanyCollaborationRespondAPI`).
//!
//! Discover lists open posts of verified companies (W4-COM-9: Django listed
//! every company's), newest first; `collab_type` filters, `search` matches
//! the title, description and company name. Incoming is the pending invites
//! to the caller's campus or groups, unpaginated as in Django.
//!
//! A response accepts or declines a pending invite, or claims an open post
//! for the caller's campus or group (`target_type`, `target_org_id`); an
//! open post cannot be declined. `accept` is a strict boolean, default true
//! (W4-COM-11), and a decline's `rejection_reason` holds at most 500
//! characters (W4-COM-19). Accepting a post tied to an event makes the
//! target the event's collaborator once (`events_connection`), in the same
//! transaction; the company's owner is told after.

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::write::{Note, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::{Body, CharSpec, Errors, char_field};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, IDS, Where, fetch_in};
use platform::time::{now_micros, whole_second};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::{Row, SELECT, Target, answers};
use crate::CompaniesState;
use crate::form::checks::flag;
use crate::staff::{MAX_ROWS, duplicate};

const LIST: List<'static> = List {
    count_from: "FROM company_collaboration k JOIN company c ON c.id = k.company_id",
    select: SELECT,
    sort: SortMap(&[("created_at", &["k.created_at"])]),
    tiebreak: "k.id",
    default_order: "k.created_at DESC, k.id ASC",
};

const REASON: CharSpec = CharSpec { max_length: Some(500), allow_null: true, allow_blank: true, trim: false };

/// Discover's `WHERE` for `raw`.
pub fn open_posts(raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("k.status = 'OPEN' AND c.status = 'verified'", []);
    if let Some(kind) = query_last(raw, "collab_type").filter(|k| !k.is_empty()) {
        w.and("k.collab_type = ?", [Arg::Str(kind)]);
    }
    w.search(&["k.title", "k.description", "c.name"], PageQuery::parse(raw).search.as_deref());
    w
}

/// `GET collaborations/discover/`.
pub async fn discover(
    State(st): State<CompaniesState>,
    _user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let w = open_posts(raw);
    let page = LIST.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Row::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET collaborations/incoming/`.
pub async fn incoming(State(st): State<CompaniesState>, user: AuthUser) -> ApiResult<Response> {
    let roles = st.core.permissions.roles(user.id()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let campus = if roles.contains(platform::permission::role::CAMPUS_LEAD) {
        users::org_verify::campus_college(&mut conn, user.id()).await?
    } else {
        None
    };
    let codes: Vec<String> = roles.per_ig_lead_codes().map(str::to_owned).collect();
    let igs: Vec<(String,)> =
        fetch_in(&mut *conn, &format!("SELECT id FROM interest_group WHERE code IN ({IDS})"), &[], &codes).await?;
    let mut terms = Vec::new();
    let mut args = Vec::new();
    if let Some(campus) = campus {
        terms.push("(k.target_type = 'CAMPUS' AND k.target_org_id = ?)".to_owned());
        args.push(Arg::Str(campus));
    }
    if !igs.is_empty() {
        terms.push(format!("(k.target_type = 'IG' AND k.target_org_id IN ({}))", platform::sql::marks(igs.len())));
        args.extend(igs.into_iter().map(|(id,)| Arg::Str(id)));
    }
    if terms.is_empty() {
        return Ok(ok(&json!([])));
    }
    let sql = format!(
        "{SELECT} WHERE k.status = 'PENDING' AND ({}) ORDER BY k.created_at DESC, k.id LIMIT {MAX_ROWS}",
        terms.join(" OR ")
    );
    let rows: Vec<Row> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), args).fetch_all(&mut *conn).await?;
    Ok(ok(&rows.iter().map(Row::json).collect::<Vec<_>>()))
}

#[derive(sqlx::FromRow)]
struct Locked {
    owner_id: String,
    collab_type: String,
    title: String,
    target_type: Option<String>,
    target_org_id: Option<String>,
    event_id: Option<String>,
    status: String,
}

/// Makes `target` a collaborator of `event`, once; whether it was new.
async fn wire(conn: &mut MySqlConnection, event: &str, target: Target<'_>, role: &str, by: &str) -> sqlx::Result<bool> {
    let id = match target {
        Target::Campus(id) | Target::Ig(id) => id,
    };
    let now = whole_second(now_micros());
    let done = sqlx::query(
        "INSERT INTO events_connection (id, event_id, entity_type, entity_id, invite_status, role_label, responded_at,
            created_by, updated_by, created_at, updated_at) VALUES (?, ?, ?, ?, 'accepted', ?, ?, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(event)
    .bind(target.entity_type())
    .bind(id)
    .bind(platform::py::prefix(role, 100))
    .bind(now)
    .bind(by)
    .bind(by)
    .bind(now)
    .bind(now)
    .execute(conn)
    .await;
    match done {
        Ok(_) => Ok(true),
        Err(e) if duplicate(&e, "uq_ec_event_entity") => Ok(false),
        Err(e) => Err(e),
    }
}

/// `POST collaborations/{id}/respond/`.
pub async fn respond(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let roles = st.core.permissions.roles(user.id()).await?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<Locked> = sqlx::query_as(
        "SELECT c.company_user_id AS owner_id, k.collab_type, k.title, k.target_type, k.target_org_id,
                k.event_id, k.status
           FROM company_collaboration k JOIN company c ON c.id = k.company_id WHERE k.id = ? FOR UPDATE",
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await?;
    let k = found.ok_or_else(|| ApiError::coded(404, "Collaboration not found."))?;
    let open = k.status == "OPEN";
    let (kind, org) = match k.status.as_str() {
        "OPEN" => (
            body.get("target_type").and_then(Value::as_str).map(str::to_owned),
            body.get("target_org_id").and_then(Value::as_str).map(str::to_owned),
        ),
        "PENDING" => (k.target_type.clone(), k.target_org_id.clone()),
        _ => return Err(ApiError::bad("This collaboration is no longer open for a response.")),
    };
    let target = Target::of(kind.as_deref(), org.as_deref());
    let allowed = match target {
        Some(t) => answers(&mut tx, user.id(), &roles, t).await?,
        None => false,
    };
    let (Some(target), true) = (target, allowed) else {
        return Err(ApiError::coded(403, "You are not authorized to respond on behalf of this campus/IG."));
    };
    let accept = flag(&body, "accept").map_err(Errors::into_message_error)?;
    if !accept && open {
        return Err(ApiError::bad("Open collaboration posts cannot be declined. Simply do not claim it."));
    }
    let reason = match body.get("rejection_reason") {
        Some(v) if !accept => char_field(v, &REASON).map_err(|m| {
            let mut e = Errors::default();
            e.add("rejection_reason", m);
            e.into_message_error()
        })?,
        _ => None,
    };
    let status = if accept { "ACCEPTED" } else { "DECLINED" };
    let now = now_micros();
    let decline = if accept { "" } else { ", rejection_reason = ?" };
    let sql = format!(
        "UPDATE company_collaboration SET target_type = ?, target_org_id = ?, responded_by = ?, responded_at = ?,
            updated_by = ?, updated_at = ?, status = ?{decline} WHERE id = ?"
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(kind.as_deref())
        .bind(org.as_deref())
        .bind(user.id())
        // Django's `get_current_utc_time()`: whole seconds (`updated_at` is
        // `auto_now` and keeps its fraction).
        .bind(whole_second(now))
        .bind(user.id())
        .bind(now)
        .bind(status);
    if !accept {
        q = q.bind(reason);
    }
    q.bind(&id).execute(&mut *tx).await?;
    let wired = match (&k.event_id, accept) {
        (Some(event), true) => wire(&mut tx, event, target, &k.collab_type, user.id()).await?,
        _ => false,
    };
    let (word, title) =
        if accept { ("accepted", "Collaboration Accepted") } else { ("declined", "Collaboration Declined") };
    let description = format!("\"{}\" was {word}.", k.title);
    let note = Note { title, description: &description, button: Some("View"), url: None, created_by: user.id() };
    let mut out = Outbox::new();
    out.personal(&mut tx, &[k.owner_id.as_str()], &note).await?;
    out.commit(tx, &st.core.django_cache).await?;
    Ok(ok_with(
        &Message::general(format!("Collaboration {word} successfully.")),
        &json!({"status": status, "event_connection_created": wired}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_lists_open_posts_of_verified_companies() {
        let w = open_posts(Some("collab_type=EVENT_COHOST&search=ai"));
        assert!(w.sql().starts_with("k.status = 'OPEN' AND c.status = 'verified'"));
        assert_eq!(w.sql().matches('?').count(), w.args().len());
        assert_eq!(open_posts(None).args().len(), 0);
    }
}

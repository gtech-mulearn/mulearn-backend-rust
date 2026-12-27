//! Organisation-link verification: `GET unverified-org-links/` and
//! `PATCH unverified-org-links/{link_id}/`.
//!
//! Admins see and set every pending link. A Campus Lead sees the pending
//! links of their own verified college and verifies them; only an Admin
//! takes a verification away, and every change writes an `ORG_LINK_VERIFY`
//! audit row in the same transaction (W2-USR-20). The campus is the newest
//! *verified* College membership: a pending move never widens a Campus
//! Lead's reach ([ADR 0028](../../../docs/adr/0028-college-change-waits-for-campus-approval.md)).
//! Links of suspended or deleted accounts are neither listed nor set
//! (ADR 0012, W2-USR-35). A write locks the user's row before the link, as
//! every other write of a user's links does (ADR 0017).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::paged::{self, List};
use platform::pagination::SortMap;
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlConnection};

use crate::UsersState;

/// No verified college for a Campus Lead.
pub const NO_CAMPUS: &str = "You do not have a verified campus organization.";
/// Unknown link id.
pub const NOT_FOUND: &str = "Organization link not found.";
/// A link of another college.
pub const OTHER_CAMPUS: &str = "You can only manage links for your own campus.";
/// A `verified` that is not a JSON boolean.
pub const BAD_VERIFIED: &str = "Please provide a valid boolean 'verified' value in the request body.";
/// A Campus Lead taking a verification away.
pub const ADMIN_ONLY: &str = "Only an Admin can remove a verification.";

/// The columns of a [`Row`].
macro_rules! columns {
    () => {
        "SELECT l.id, u.id AS user_id, u.full_name, u.muid, u.email, u.mobile, u.created_at AS joined,
                o.id AS org_id, o.title AS org_title, o.org_type, l.graduation_year, l.is_alumni, l.created_at,
                l.verified"
    };
}

/// A link with its user. `STRAIGHT_JOIN` reads the links first: left to
/// itself MySQL may start from every active user and probe each one's
/// links, ten times slower.
macro_rules! linked {
    () => {
        "FROM user_organization_link l STRAIGHT_JOIN `user` u ON u.id = l.user_id"
    };
}

/// A link with its user and organisation.
macro_rules! from {
    () => {
        concat!(linked!(), " JOIN organization o ON o.id = l.org_id")
    };
}

/// The links and users alone: the count when no search reads the
/// organisation (`org_id` is a non-null foreign key, so the join never
/// drops a link).
pub const LINKED: &str = linked!();

/// The `FROM` the pending count reads.
///
/// ```
/// use users::org_verify::{LINKED, PENDING, count_from};
/// assert_eq!((count_from(false), count_from(true)), (LINKED, PENDING.count_from));
/// ```
pub fn count_from(searched: bool) -> &'static str {
    if searched { PENDING.count_from } else { LINKED }
}

/// The pending list: Django's sort map, `pk` when none is asked for.
pub const PENDING: List = List {
    count_from: from!(),
    select: concat!(columns!(), " ", from!()),
    sort: SortMap(&[
        ("full_name", &["u.full_name"]),
        ("muid", &["u.muid"]),
        ("email", &["u.email"]),
        ("org_title", &["o.title"]),
        ("created_at", &["l.created_at"]),
    ]),
    tiebreak: "l.id",
    default_order: "l.id",
};

/// One organisation link as the list shows it.
#[derive(Debug, FromRow)]
pub struct Row {
    id: String,
    user_id: String,
    full_name: String,
    muid: String,
    email: String,
    mobile: Option<String>,
    joined: NaiveDateTime,
    org_id: String,
    org_title: String,
    org_type: String,
    graduation_year: Option<String>,
    is_alumni: Option<bool>,
    created_at: NaiveDateTime,
    verified: bool,
}

impl Row {
    /// Django's `UnverifiedOrgLinkUsersSerializer` keys, in its order.
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "user_id": self.user_id,
            "full_name": self.full_name,
            "muid": self.muid,
            "email": self.email,
            "mobile": self.mobile,
            "joined": drf_datetime(self.joined),
            "org_id": self.org_id,
            "org_title": self.org_title,
            "org_type": self.org_type,
            "graduation_year": self.graduation_year,
            "is_alumni": self.is_alumni,
            "link_created_at": drf_datetime(self.created_at),
        })
    }
}

/// Whose links the caller manages.
#[derive(Debug, PartialEq, Eq)]
pub enum Scope {
    /// An Admin: every link.
    All,
    /// A Campus Lead: links to this college.
    College(String),
}

/// The college a Campus Lead manages: their newest verified College membership.
///
/// # Errors
/// A failed query.
pub async fn campus_college(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
          WHERE l.user_id = ? AND o.org_type = 'College' AND l.verified = 1
          ORDER BY l.created_at DESC, l.id DESC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(conn)
    .await
}

/// Whether the caller verifies links of any college (`org_link.verify_any`);
/// 403 without `org_link.verify`.
async fn admin(st: &UsersState, user: &AuthUser) -> ApiResult<bool> {
    st.core.permissions.require(user, Permission::OrgLinkVerify).await?;
    st.core.permissions.everywhere(user, Permission::OrgLinkVerifyAny).await
}

/// The caller's [`Scope`]; 400 for a Campus Lead without a verified college.
async fn scope(admin: bool, user: &AuthUser, conn: &mut MySqlConnection) -> ApiResult<Scope> {
    if admin {
        return Ok(Scope::All);
    }
    campus_college(conn, user.id()).await?.map(Scope::College).ok_or_else(|| ApiError::bad(NO_CAMPUS))
}

/// The pending links of `scope`, searched as Django searches them.
pub fn filter(scope: &Scope, search: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("l.verified = 0", []).and(platform::db::ACTIVE, []);
    if let Scope::College(org) = scope {
        w.and("l.org_id = ?", [Arg::Str(org.clone())]);
    }
    w.search(&["u.full_name", "u.muid", "u.email", "u.mobile", "o.title"], search);
    w
}

/// `GET unverified-org-links/`.
pub async fn list(State(st): State<UsersState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let admin = admin(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let scope = scope(admin, &user, &mut conn).await?;
    drop(conn);
    let raw = raw.as_deref();
    let search = platform::pagination::PageQuery::parse(raw).search;
    let w = filter(&scope, search.as_deref());
    let list = List { count_from: count_from(search.is_some()), ..PENDING };
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Row::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// The body's `verified`, which must be a JSON boolean.
///
/// ```
/// use platform::form::Body;
/// use serde_json::json;
/// use users::org_verify::verified_in;
/// let body = |v: serde_json::Value| Body::from_json(json!({"verified": v}).as_object().unwrap().clone());
/// assert_eq!(verified_in(&body(json!(true))), Some(true));
/// assert_eq!(verified_in(&body(json!("true"))), None);
/// assert_eq!(verified_in(&Body::from_json(serde_json::Map::new())), None);
/// ```
pub fn verified_in(body: &Body) -> Option<bool> {
    body.get("verified").and_then(Value::as_bool)
}

/// `PATCH unverified-org-links/{link_id}/`.
pub async fn set(
    State(st): State<UsersState>,
    user: AuthUser,
    Path(link_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let admin = admin(&st, &user).await?;
    let owner: Option<String> = sqlx::query_scalar("SELECT user_id FROM user_organization_link WHERE id = ?")
        .bind(&link_id)
        .fetch_optional(&st.core.pool)
        .await?;
    let Some(owner) = owner else { return Err(ApiError::bad(NOT_FOUND)) };
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, &owner).await?.is_active() {
        return Err(ApiError::bad(NOT_FOUND));
    }
    let found: Option<Row> =
        sqlx::query_as(concat!(columns!(), " ", from!(), " WHERE l.id = ? AND l.user_id = ? FOR UPDATE OF l"))
            .bind(&link_id)
            .bind(&owner)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(mut row) = found else { return Err(ApiError::bad(NOT_FOUND)) };
    let scope = scope(admin, &user, &mut tx).await?;
    if let Scope::College(org) = &scope
        && *org != row.org_id
    {
        return Err(ApiError::bad(OTHER_CAMPUS));
    }
    let body = Body::parse(&headers, &bytes)?;
    let Some(verified) = verified_in(&body) else { return Err(ApiError::bad(BAD_VERIFIED)) };
    if scope != Scope::All && !verified && row.verified {
        return Err(ApiError::Forbidden(ADMIN_ONLY.to_owned()));
    }
    if verified != row.verified {
        sqlx::query("UPDATE user_organization_link SET verified = ? WHERE id = ?")
            .bind(verified)
            .bind(&row.id)
            .execute(&mut *tx)
            .await?;
        let entry = Entry {
            action: Action::OrgLinkVerify,
            actor_id: user.id(),
            subject_id: Some(&row.user_id),
            ig_id: None,
            entity_name: "user_organization_link",
            entity_id: &row.id,
            old_data: Some(json!({"verified": row.verified})),
            new_data: Some(json!({"verified": verified})),
            remarks: None,
        };
        audit::record(&mut tx, entry).await?;
        row.verified = verified;
    }
    tx.commit().await?;
    let text = format!("Verification status set to {}.", if verified { "True" } else { "False" });
    Ok(envelope::ok_with(&Message::general(text), &row.json()))
}

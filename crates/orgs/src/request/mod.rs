//! Requests for an organisation the signup lists lack
//! (`unverified_organization`, sent by `POST register/organization/create/`), for
//! Admins:
//!
//! - `GET verify/list/` (`UnverifiedOrganizationsListAPI`): the undecided
//!   requests ([`list`]).
//! - `POST verify/{uorg_id}/` (`VerifyOrganizationAPI`): approve or reject
//!   one ([`verify`]).

pub mod verify;

use axum::Router;
use axum::extract::{RawQuery, State};
use axum::response::Response;
use axum::routing::{get, post};
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};

use crate::{ORGANISATION, OrgsState};

/// The undecided requests, newest first, then by id (W3-ORG-17: Django had
/// no tiebreak).
pub const PENDING: List = List {
    count_from: "FROM unverified_organization r JOIN `user` u ON u.id = r.created_by
                 LEFT JOIN department d ON d.id = r.department_id",
    select: "SELECT r.id, r.title, r.org_type, r.graduation_year, d.title AS department, u.full_name AS created_by,
                    u.muid AS created_by_muid, u.email AS created_by_email, r.created_at
             FROM unverified_organization r JOIN `user` u ON u.id = r.created_by
             LEFT JOIN department d ON d.id = r.department_id",
    sort: SortMap(&[
        ("title", &["r.title"]),
        ("created_by", &["u.full_name"]),
        ("department", &["d.title"]),
        ("created_at", &["r.created_at"]),
    ]),
    tiebreak: "r.id",
    default_order: "r.created_at DESC, r.id ASC",
};

/// The searched columns: the title, the requester's name, the department.
pub const SEARCHED: [&str; 3] = ["r.title", "u.full_name", "d.title"];

/// One request as `UnverifiedOrganizationsSerializer` shows it.
#[derive(Debug, sqlx::FromRow)]
struct Pending {
    id: String,
    title: String,
    org_type: String,
    graduation_year: Option<i32>,
    department: Option<String>,
    created_by: String,
    created_by_muid: String,
    created_by_email: String,
    created_at: NaiveDateTime,
}

impl Pending {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "org_type": self.org_type,
            "graduation_year": self.graduation_year,
            "department": self.department,
            "created_by": self.created_by,
            "created_by_muid": self.created_by_muid,
            "created_by_email": self.created_by_email,
            "created_at": drf_datetime(self.created_at),
        })
    }
}

/// The filter of `raw`: undecided requests of active accounts (ADR 0012: a
/// suspended requester's request cannot be approved), of `org_type` when
/// sent (compared folded, as Django's filter), searched.
///
/// ```
/// let w = orgs::request::filter(Some("org_type=college&search=cet"));
/// assert!(w.sql().starts_with("r.verified IS NULL AND COALESCE(u.suspended_at, u.suspended_by) IS NULL AND r.org_type = ?"));
/// assert_eq!(w.args().len(), 4);
/// assert_eq!(orgs::request::filter(Some("org_type=")).args().len(), 0);
/// ```
pub fn filter(raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("r.verified IS NULL", []);
    w.and(platform::db::ACTIVE, []);
    if let Some(kind) = query_last(raw, "org_type").filter(|t| !t.is_empty()) {
        w.and("r.org_type = ?", [Arg::Str(kind)]);
    }
    w.search(&SEARCHED, PageQuery::parse(raw).search.as_deref());
    w
}

/// `GET verify/list/`.
pub async fn list(State(st): State<OrgsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgVerify).await?;
    let raw = raw.as_deref();
    let w = filter(raw);
    let page = PENDING.fetch::<Pending>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Pending::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// The request routes.
pub fn router() -> Router<OrgsState> {
    Router::new()
        .route(&format!("{ORGANISATION}/verify/list/"), get(list))
        .route(&format!("{ORGANISATION}/verify/{{uorg_id}}/"), post(verify::decide))
}

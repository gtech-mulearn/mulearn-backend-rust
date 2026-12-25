//! Mentor opportunities (Django api/dashboard/mentor/opportunity_views.py
//! and opportunity_serializers.py): the mentor's list, one opportunity and
//! the public list here, the writes in [`write`].
//!
//! - A mentor manages an opportunity when they hold a current scope for it:
//!   an IG grant for its group, or a company or campus grant for its
//!   organisation. Creating it gives no lasting access (W4-MEN-11).
//! - The public list shows published opportunities that have not ended and
//!   whose author is not a deactivated mentor (W4-MEN-10). It is anonymous,
//!   60 requests a minute per client (W4-MEN-23).

pub mod form;
pub mod write;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::client_ip::ClientIp;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use platform::throttle::{Limiter, Rate};
use platform::time::{drf_datetime, now_micros};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::{MentorsState, access, scopes};

/// Django's text for an opportunity that is missing or not the caller's.
pub const NOT_FOUND: &str = "Opportunity not found.";

/// The count's table: the filters read only the opportunity.
const FROM: &str = "FROM ig_opportunity o";

/// The columns of `IgOpportunityListSerializer`.
const SELECT: &str = "SELECT o.id, o.ig_id, ig.name AS ig_name, o.org_id, org.title AS org_name, o.type AS kind, \
     o.title, o.description, o.eligibility, o.application_url, o.starts_at, o.ends_at, o.status, \
     u.full_name AS created_by_name, o.created_at, o.updated_at \
     FROM ig_opportunity o LEFT JOIN interest_group ig ON ig.id = o.ig_id \
     LEFT JOIN organization org ON org.id = o.org_id LEFT JOIN `user` u ON u.id = o.created_by";

/// The sort keys of both lists.
const SORT: SortMap = SortMap(&[("created_at", &["o.created_at"]), ("title", &["o.title"])]);

/// Both lists' query; Django's model has no ordering, so by id.
const LIST: List<'static> =
    List { count_from: FROM, select: SELECT, sort: SORT, tiebreak: "o.id", default_order: "o.id ASC" };

/// One opportunity.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Row {
    /// Id.
    pub id: String,
    /// The interest group, if any.
    pub ig_id: Option<String>,
    /// Its name.
    pub ig_name: Option<String>,
    /// The organisation, if any.
    pub org_id: Option<String>,
    /// Its title.
    pub org_name: Option<String>,
    /// `type`.
    pub kind: String,
    /// Title.
    pub title: String,
    /// Description.
    pub description: String,
    /// Who may apply.
    pub eligibility: Option<String>,
    /// Where to apply.
    pub application_url: Option<String>,
    /// Opens.
    pub starts_at: Option<NaiveDateTime>,
    /// Closes.
    pub ends_at: Option<NaiveDateTime>,
    /// DRAFT, PUBLISHED, CLOSED or ARCHIVED.
    pub status: String,
    /// The author's name.
    pub created_by_name: Option<String>,
    /// Created.
    pub created_at: NaiveDateTime,
    /// Updated.
    pub updated_at: NaiveDateTime,
}

impl Row {
    /// `IgOpportunityListSerializer`.
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "ig": self.ig_id,
            "ig_name": self.ig_name,
            "org": self.org_id,
            "org_name": self.org_name,
            "type": self.kind,
            "title": self.title,
            "description": self.description,
            "eligibility": self.eligibility,
            "application_url": self.application_url,
            "starts_at": self.starts_at.map(drf_datetime),
            "ends_at": self.ends_at.map(drf_datetime),
            "status": self.status,
            "created_by_name": self.created_by_name,
            "created_at": drf_datetime(self.created_at),
            "updated_at": drf_datetime(self.updated_at),
        })
    }
}

/// True when the user bound to its `?` holds a current scope for the
/// opportunity `o` (W4-MEN-11).
pub fn managed() -> String {
    format!(
        "EXISTS ({} AND ((g.scope_type = 'IG_MENTOR' AND g.scope_id = o.ig_id) \
         OR (g.scope_type IN ('COMPANY_MENTOR', 'CAMPUS_MENTOR') AND g.scope_id = o.org_id)))",
        scopes::ACTIVE_GRANTS
    )
}

/// The opportunity `id` if `user_id` manages it, locked when `lock`.
///
/// # Errors
/// A failed query.
pub async fn one(conn: &mut MySqlConnection, id: &str, user_id: &str, lock: bool) -> sqlx::Result<Option<Row>> {
    let held = managed();
    let tail = if lock { " FOR UPDATE OF o" } else { "" };
    let sql = format!("{SELECT} WHERE o.id = ? AND {held}{tail}");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).bind(user_id).fetch_optional(conn).await
}

/// [`one`], or Django's coded 404.
///
/// # Errors
/// The coded 404 or a failed query.
pub async fn own(conn: &mut MySqlConnection, id: &str, user_id: &str, lock: bool) -> ApiResult<Row> {
    one(conn, id, user_id, lock).await?.ok_or_else(|| ApiError::coded(404, NOT_FOUND))
}

/// The mentor list's filter: what `user_id` manages, and the search box.
///
/// ```
/// let w = mentors::opportunities::filter("m", Some("search=x"));
/// assert!(w.sql().starts_with("EXISTS (SELECT g.scope_type"));
/// assert_eq!(w.args().len(), 5);
/// ```
pub fn filter(user_id: &str, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and(managed(), [Arg::Str(user_id.to_owned())]);
    w.search(&["o.title", "o.description", "o.type", "o.status"], PageQuery::parse(raw).search.as_deref());
    w
}

/// The public list's filter at `now`: published, not ended, not of a
/// deactivated mentor, with the `ig_id` and `org_id` filters and the
/// search box.
///
/// ```
/// let now = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
/// let w = mentors::opportunities::public_filter(now, Some("ig_id=g&org_id=&search=x"));
/// assert!(w.sql().contains("o.ig_id = ?"));
/// assert!(!w.sql().contains("o.org_id = ?"));
/// assert_eq!(w.args().len(), 5);
/// ```
pub fn public_filter(now: NaiveDateTime, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    let shown = concat!(
        "o.status = 'PUBLISHED' AND (o.ends_at IS NULL OR o.ends_at >= ?) AND ",
        crate::author_active!("o.created_by")
    );
    w.and(shown, [Arg::Time(now)]);
    for (key, column) in [("ig_id", "o.ig_id = ?"), ("org_id", "o.org_id = ?")] {
        if let Some(v) = query_last(raw, key).filter(|v| !v.is_empty()) {
            w.and(column, [Arg::Str(v)]);
        }
    }
    w.search(&["o.title", "o.description", "o.type"], PageQuery::parse(raw).search.as_deref());
    w
}

/// The public list's limiter, its rate multiplied by `factor`
/// (`Settings::throttle_factor`): 60 a minute per client (W4-MEN-23).
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("public_opportunities", Rate::per_minute(60).times(factor))
}

/// One page of `w`, as Django's paged envelope.
async fn page(st: &MentorsState, raw: Option<&str>, w: &Where) -> ApiResult<Response> {
    let page = LIST.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Row::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// GET `opportunities/`.
///
/// # Errors
/// 403 without the Mentor role, or a failed query.
pub async fn list(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    page(&st, raw.as_deref(), &filter(user.id(), raw.as_deref())).await
}

/// GET `opportunities/public/`: anonymous.
///
/// # Errors
/// 429 past the limit, or a failed query.
pub async fn public(
    State(st): State<MentorsState>,
    ClientIp(ip): ClientIp,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    st.opportunities.check(&ip.to_string())?;
    page(&st, raw.as_deref(), &public_filter(now_micros(), raw.as_deref())).await
}

/// GET `opportunities/{id}/`.
///
/// # Errors
/// 403 without the Mentor role, the coded 404, or a failed query.
pub async fn detail(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    Ok(ok(&own(&mut conn, &id, user.id(), false).await?.json()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_matches_a_group_or_an_organisation_grant() {
        let sql = managed();
        assert!(sql.contains("g.scope_id = o.ig_id") && sql.contains("g.scope_id = o.org_id"));
        assert_eq!(sql.matches('?').count(), 1);
        assert!(!sql.contains("created_by"));
    }

    #[test]
    fn a_row_renders_the_list_serializer() {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, 5).unwrap();
        let row = Row {
            id: "o".into(),
            ig_id: None,
            ig_name: None,
            org_id: Some("c".into()),
            org_name: Some("Co".into()),
            kind: "JOB".into(),
            title: "T".into(),
            description: "D".into(),
            eligibility: None,
            application_url: None,
            starts_at: None,
            ends_at: Some(t),
            status: "DRAFT".into(),
            created_by_name: Some("M".into()),
            created_at: t,
            updated_at: t,
        };
        let v = row.json();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 16);
        assert_eq!(keys[..4], ["id", "ig", "ig_name", "org"]);
        assert_eq!(v["ig_name"], Value::Null);
        assert_eq!(v["ends_at"], json!(drf_datetime(t)));
        assert_eq!(v["type"], "JOB");
    }
}

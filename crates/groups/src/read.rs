//! Interest-group reads: the admin list (`ig/`), one group's page
//! (`ig/get/{pk}/`) and the list of active groups (`ig/list/`).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::django_cache::IG_LIST_VERSION;
use platform::envelope::{self, ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where, marks};
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::{Value, json};

use crate::GroupsState;
use crate::access::{IgRoles, NO_VIEW};
use crate::card::{self, Emails, IgRow};

/// `FROM` of the admin list, with the joins its search and sorting need.
pub(crate) const FROM: &str = "FROM interest_group ig
LEFT JOIN `user` uu ON uu.id = ig.updated_by
LEFT JOIN `user` cu ON cu.id = ig.created_by";

/// The admin list (`InterestGroupAPI.get`).
const ALL: List<'static> = List {
    count_from: FROM,
    select: card::SELECT,
    sort: SortMap(&[
        ("name", &["ig.name"]),
        ("members", &["members"]),
        ("status", &["ig.status"]),
        ("updated_on", &["ig.updated_at"]),
        ("updated_by", &["uu.full_name"]),
        ("created_on", &["ig.created_at"]),
        ("created_by", &["cu.full_name"]),
    ]),
    tiebreak: "ig.id",
    default_order: "ig.id ASC",
};

/// The groups the caller leads (`?scope=lead`).
const LED: List<'static> = List {
    count_from: FROM,
    select: "SELECT ig.id, ig.name, ig.code, ig.category, ig.status, cu.full_name AS created_by, ig.created_at,
                    uu.full_name AS updated_by, ig.updated_at
             FROM interest_group ig
             LEFT JOIN `user` uu ON uu.id = ig.updated_by
             LEFT JOIN `user` cu ON cu.id = ig.created_by",
    sort: SortMap(&[("name", &["ig.name"]), ("code", &["ig.code"])]),
    tiebreak: "ig.id",
    default_order: "ig.name ASC, ig.id ASC",
};

/// A row of the lead summary (`InterestGroupLeadSummarySerializer`).
#[derive(sqlx::FromRow)]
struct LedRow {
    id: String,
    name: String,
    code: String,
    category: String,
    status: String,
    created_by: Option<String>,
    created_at: NaiveDateTime,
    updated_by: Option<String>,
    updated_at: NaiveDateTime,
}

#[derive(Serialize)]
struct LedItem<'a> {
    id: &'a str,
    name: &'a str,
    code: &'a str,
    category: &'a str,
    status: &'a str,
    created_by: Option<&'a str>,
    created_at: String,
    updated_by: Option<&'a str>,
    updated_at: String,
}

impl<'a> From<&'a LedRow> for LedItem<'a> {
    fn from(r: &'a LedRow) -> Self {
        Self {
            id: &r.id,
            name: &r.name,
            code: &r.code,
            category: &r.category,
            status: &r.status,
            created_by: r.created_by.as_deref(),
            created_at: drf_datetime(r.created_at),
            updated_by: r.updated_by.as_deref(),
            updated_at: drf_datetime(r.updated_at),
        }
    }
}

/// `GET ig/?scope=lead`: the active groups the caller leads, by name.
/// Without any lead title, 403; with titles whose groups are all inactive,
/// an empty page.
async fn led(st: &GroupsState, roles: &IgRoles, raw: Option<&str>) -> ApiResult<Response> {
    let codes = roles.lead_codes();
    if codes.is_empty() {
        return Err(ApiError::Forbidden(platform::permission::ROLE_REQUIRED_MESSAGE.to_owned()));
    }
    let mut w = Where::default();
    w.and("ig.status = 'active'", []);
    w.and(
        format!("ig.code COLLATE utf8mb4_bin IN ({})", marks(codes.len())),
        codes.iter().map(|c| Arg::Str((*c).to_owned())),
    );
    w.search(&["ig.name", "ig.code"], PageQuery::parse(raw).search.as_deref());
    let page = LED.fetch::<LedRow>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let items: Vec<LedItem<'_>> = page.rows.iter().map(LedItem::from).collect();
    Ok(paged::respond(&items, &page.pagination))
}

/// `GET ig/`: the groups the caller may see, paged, as full cards.
pub async fn list(State(st): State<GroupsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let roles = IgRoles::load(&st.core.permissions, user.id()).await?;
    match query_last(raw, "scope").as_deref() {
        Some("lead") => return led(&st, &roles, raw).await,
        Some(_) => return Err(ApiError::bad("Invalid scope parameter. Allowed value: 'lead'.")),
        None => {}
    }
    let (visible, args) = roles.list_filter();
    let mut w = Where::default();
    w.and(visible, args);
    w.search(&["ig.name", "cu.full_name", "uu.full_name"], PageQuery::parse(raw).search.as_deref());
    let page = ALL.fetch::<IgRow>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let cards = card::cards(&st.core.pool, &st.core.media, &page.rows, |ig| roles.emails(ig)).await?;
    Ok(paged::respond(&cards, &page.pagination))
}

/// `GET ig/get/{pk}/`: one group, any status, for its viewers.
pub async fn one(State(st): State<GroupsState>, user: AuthUser, Path(pk): Path<String>) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let ig = card::row(pool, &pk, "TRUE").await?.ok_or_else(|| ApiError::bad("Interest Group Does Not Exist"))?;
    let roles = IgRoles::load(&st.core.permissions, user.id()).await?;
    if !roles.views(&ig.code, &ig.category) {
        return Err(ApiError::Forbidden(NO_VIEW.to_owned()));
    }
    let mut cards = card::cards(pool, &st.core.media, std::slice::from_ref(&ig), |ig| roles.emails(ig)).await?;
    Ok(envelope::ok(&json!({ "interestGroup": cards.pop().unwrap_or(Value::Null) })))
}

/// The active groups' cards without emails, as envelope bytes.
async fn build_active(st: GroupsState) -> Result<Bytes, ApiError> {
    let sql = format!("{} WHERE ig.status = 'active' ORDER BY ig.name, ig.id", card::SELECT);
    let rows: Vec<IgRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(&st.core.pool).await?;
    let cards = card::cards(&st.core.pool, &st.core.media, &rows, |_| Emails::Hidden).await?;
    envelope::success_bytes(&json!({ "interestGroup": cards })).map_err(ApiError::internal)
}

/// `GET ig/list/`: every active group, by name, for anyone; no emails for
/// anyone (W2-IGA-49). Kept for 10 minutes under Django's list version,
/// which every membership and group write moves on; without the version
/// (no Redis) the list is built for each request.
pub async fn active(State(st): State<GroupsState>) -> ApiResult<Response> {
    match st.core.django_cache.get_int("ig_list_version", IG_LIST_VERSION).await {
        Some(version) => {
            let cache = st.ig_list.clone();
            platform::memo::envelope(&cache, version, "ig list", Box::pin(build_active(st))).await
        }
        None => Ok(envelope::json_bytes(axum::http::StatusCode::OK, build_active(st).await?)),
    }
}

//! `GET dashboard/community-partner/` and `{id}/`: public reads.
//!
//! - The list is paged like every Django list: `search` matches the name
//!   (ignoring case and accents), `sortBy` takes `name` or `created_at`
//!   with the id after it, and `ig_id` keeps the partners linked to that
//!   group. Without `sortBy`, or with an unknown key, it is by name, then
//!   id (W1-B48: Django ordered by name alone, so partners of the same name
//!   could swap places between pages).
//! - Each partner's groups come from one query for the whole page.
//! - An unknown id is 400 "Community partner not found.", as in Django.

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::search::any_contains;
use platform::sql::Arg;

use super::{Partner, columns, groups_of, item};
use crate::CatalogState;

const LIST: List<'static> = List {
    count_from: "FROM community_partner p",
    select: concat!("SELECT ", columns!(), " FROM community_partner p"),
    sort: SortMap(&[("name", &["p.name"]), ("created_at", &["p.created_at"])]),
    tiebreak: "p.id",
    default_order: "p.name ASC, p.id ASC",
};

/// One partner by id, for the reads and the writes.
pub(super) const ONE: &str = concat!("SELECT ", columns!(), " FROM community_partner p WHERE p.id = ?");

/// Django's answer for an unknown id.
pub(super) fn not_found() -> ApiError {
    ApiError::bad("Community partner not found.")
}

/// `GET dashboard/community-partner/`.
pub async fn list(State(st): State<CatalogState>, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let mut filters = Vec::new();
    let mut args = Vec::new();
    if let Some(ig) = query_last(raw, "ig_id").filter(|ig| !ig.is_empty()) {
        filters.push(
            "p.id IN (SELECT l.community_partner_id FROM ig_community_partner_link l WHERE l.ig_id = ?)".to_owned(),
        );
        args.push(Arg::Str(ig));
    }
    if let Some(text) = PageQuery::parse(raw).search {
        let (filter, more) = any_contains(&["p.name"], &text);
        filters.push(filter);
        args.extend(more);
    }
    let filter = if filters.is_empty() { "TRUE".to_owned() } else { filters.join(" AND ") };
    let page = LIST.fetch::<Partner>(&st.core.pool, raw, &filter, &args).await?;
    let ids: Vec<&str> = page.rows.iter().map(|p| p.id.as_str()).collect();
    let groups = groups_of(&st.core.pool, &ids).await?;
    let items: Vec<_> = page.rows.iter().map(|p| item(p, &groups)).collect();
    Ok(paged::respond(&items, &page.pagination))
}

/// `GET dashboard/community-partner/{id}/`.
pub async fn one(State(st): State<CatalogState>, Path(id): Path<String>) -> ApiResult<Response> {
    let partner: Partner = sqlx::query_as(ONE).bind(&id).fetch_optional(&st.core.pool).await?.ok_or_else(not_found)?;
    let groups = groups_of(&st.core.pool, &[partner.id.as_str()]).await?;
    Ok(envelope::ok_with(&Message::general("Community partner retrieved."), &item(&partner, &groups)))
}

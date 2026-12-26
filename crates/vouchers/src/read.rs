//! `GET ''` (and `create/`): `VoucherLogAPI.get`, the paged voucher list.
//!
//! Search runs over the holder's and both staff names, the task title,
//! karma, month, week, claimed, description, event and code; `sortBy` takes
//! Django's twelve keys; without one the list is in id order (Django's
//! primary-key order).

use crate::VouchersState;
use crate::rows::{FROM, Row, SELECT, Voucher};
use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::openapi::{Envelope, Forbidden, Page, PageParams, ServerError};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::Where;

/// Django's `search_fields`, as columns.
pub const SEARCH: [&str; 11] = [
    "u.full_name",
    "t.title",
    "v.karma",
    "v.month",
    "v.week",
    "v.claimed",
    "ub.full_name",
    "cb.full_name",
    "v.description",
    "v.event",
    "v.code",
];

/// Django's `sort_fields`.
pub const SORT: SortMap = SortMap(&[
    ("user", &["u.full_name"]),
    ("code", &["v.code"]),
    ("karma", &["v.karma"]),
    ("claimed", &["v.claimed"]),
    ("task", &["t.title"]),
    ("week", &["v.week"]),
    ("month", &["v.month"]),
    ("updated_by", &["ub.full_name"]),
    ("updated_at", &["v.updated_at"]),
    ("created_at", &["v.created_at"]),
    ("event", &["v.event"]),
    ("description", &["v.description"]),
]);

/// The list's SQL.
pub const LIST: List<'static> =
    List { count_from: FROM, select: SELECT, sort: SORT, tiebreak: "v.id", default_order: "v.id" };

/// The filter for `raw`'s `search`.
///
/// ```
/// let w = vouchers::read::filter(Some("search=P05"));
/// assert_eq!(w.args().len(), vouchers::read::SEARCH.len());
/// assert_eq!(vouchers::read::filter(None).sql(), "TRUE");
/// ```
#[must_use]
pub fn filter(raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.search(&SEARCH, PageQuery::parse(raw).search.as_deref());
    w
}

/// `GET ''`: a page of vouchers.
///
/// # Errors
/// 403 without `voucher.manage`.
#[utoipa::path(
    get,
    path = "/",
    operation_id = "vouchers.list",
    tag = "vouchers",
    summary = "List vouchers",
    description = "A page of vouchers, in id order unless `sortBy` says otherwise. `search` looks in the holder's \
        and both staff members' names, the task title, karma, month, week, claimed, description, event and code. \
        `sortBy` keys: user, code, karma, claimed, task, week, month, updated_by, updated_at, created_at, event, \
        description. Also answered at `GET /api/v1/dashboard/karma-voucher/create/`, as in Django.",
    params(PageParams),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of vouchers.", body = Envelope<Page<Voucher>>),
        (status = 403, response = Forbidden),
        (status = "5XX", response = ServerError),
    )
)]
pub async fn list(State(st): State<VouchersState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::VoucherManage).await?;
    let w = filter(raw.as_deref());
    let page = LIST.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data: Vec<Voucher> = page.rows.into_iter().map(Voucher::from).collect();
    Ok(paged::respond(&data, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorting_names_columns_and_ends_on_the_id() {
        assert_eq!(LIST.order(Some("sortBy=-created_at")), "v.created_at DESC, v.id ASC");
        assert_eq!(LIST.order(Some("sortBy=user")), "u.full_name ASC, v.id ASC");
        assert_eq!(LIST.order(Some("sortBy=muid")), "v.id", "not a key");
        assert_eq!(LIST.order(None), "v.id");
    }
}

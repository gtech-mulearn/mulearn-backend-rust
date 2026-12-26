//! `GET dashboard/ig/csv/` (Django's `InterestGroupCSV`): Admins only
//! (`ig.review`, the Admin rule). Every group, in id order, as the admin
//! list's card with its people's emails ([`crate::card`]), sent as the
//! gzip-encoded `Interest Group.csv` ([`platform::csv_export`]): one column
//! per card field in Django's order, lists and objects written as Python
//! writes them, except that dates are ISO text and nested objects plain
//! dicts (W2-IGA-72: Django's cells held `datetime.date(...)` and
//! `OrderedDict([...])` reprs). No groups is an empty file, as in Django.

use axum::extract::State;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::csv_export::{self, Page, Ready, cell};
use platform::envelope::ApiResult;
use platform::permission::Permission;
use serde_json::Value;

use crate::GroupsState;
use crate::card::{self, Emails, FIELDS, IgRow};

/// The download's name (Django's).
pub const NAME: &str = "Interest Group";

/// The cells of each card, in [`FIELDS`] order.
///
/// ```
/// let card = serde_json::json!({"id": "g", "members": 3, "leads": [{"a": null}]});
/// let page = groups::export::page(&[card]);
/// assert_eq!((page[0][0].as_str(), page[0][19].as_str(), page[0][8].as_str()), ("g", "3", "[{'a': None}]"));
/// assert_eq!(page[0][1], "", "a missing field is blank");
/// ```
pub fn page(cards: &[Value]) -> Page {
    cards.iter().map(|c| FIELDS.iter().map(|f| cell(&c[*f])).collect()).collect()
}

/// `GET ig/csv/`.
pub async fn csv(State(st): State<GroupsState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::IgReview).await?;
    let pool = &st.core.pool;
    let sql = format!("{} ORDER BY ig.id", card::SELECT);
    let rows: Vec<IgRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(pool).await?;
    let cards = card::cards(pool, &st.core.media, &rows, |_| Emails::Shown).await?;
    Ok(csv_export::download(NAME, &FIELDS, Ready(Some(page(&cards)))))
}

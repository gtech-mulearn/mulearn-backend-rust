//! `GET list/` and `create/` (`UrlShortenerAPI.get`): every link, newest
//! first, searched over the title, short URL and target, sorted and paged.
//!
//! Sort keys are Django's `title` and `created_at` and the four the
//! dashboard offers that Django ignored: `short_url`, `created_by`,
//! `updated_by` and `updated_at` (W5-URL-9). An empty table is Django's 400
//! "No URL related data available", whatever the search.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{List, respond};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::Where;
use platform::time::drf_datetime;
use serde_json::{Value, json};

use crate::LinksState;

/// The sort keys and the columns they order by.
pub const SORT: SortMap = SortMap(&[
    ("title", &["s.title"]),
    ("created_at", &["s.created_at"]),
    ("short_url", &["s.short_url"]),
    ("created_by", &["cu.full_name"]),
    ("updated_by", &["uu.full_name"]),
    ("updated_at", &["s.updated_at"]),
]);

/// The columns the search box reads.
pub const SEARCH: [&str; 3] = ["s.title", "s.short_url", "s.long_url"];

/// The list's SQL.
const LIST: List<'static> = List {
    count_from: "FROM url_shortener s",
    select: "SELECT s.id, s.title, s.long_url, s.short_url, cu.full_name AS created_by, uu.full_name AS updated_by, \
             s.created_at, s.updated_at FROM url_shortener s \
             JOIN `user` cu ON cu.id = s.created_by JOIN `user` uu ON uu.id = s.updated_by",
    sort: SORT,
    tiebreak: "s.id",
    default_order: "s.created_at DESC, s.id ASC",
};

/// One listed link (`ShowShortenUrlsSerializer`).
#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: String,
    title: String,
    long_url: String,
    short_url: String,
    created_by: Option<String>,
    updated_by: Option<String>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

impl Row {
    /// The row as the serializer wrote it: creator and editor by full name,
    /// DRF datetimes.
    fn json(self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "long_url": self.long_url,
            "short_url": self.short_url,
            "created_by": self.created_by,
            "updated_by": self.updated_by,
            "created_at": drf_datetime(self.created_at),
            "updated_at": drf_datetime(self.updated_at),
        })
    }
}

/// `GET list/` and `create/`.
pub async fn list(State(st): State<LinksState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ShortLinkManage).await?;
    let any: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM url_shortener)").fetch_one(&st.core.pool).await?;
    if !any {
        return Err(ApiError::bad("No URL related data available"));
    }
    let raw = raw.as_deref();
    let mut filter = Where::default();
    filter.search(&SEARCH, PageQuery::parse(raw).search.as_deref());
    let page = LIST.fetch::<Row>(&st.core.pool, raw, &filter.sql(), filter.args()).await?;
    let data: Vec<Value> = page.rows.into_iter().map(Row::json).collect();
    Ok(respond(&data, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sort_key_orders_with_the_id_last() {
        assert_eq!(SORT.order_by(Some("-created_by"), Some("s.id")).as_deref(), Some("cu.full_name DESC, s.id ASC"));
        assert_eq!(SORT.order_by(Some("updated_at"), Some("s.id")).as_deref(), Some("s.updated_at ASC, s.id ASC"));
        assert_eq!(SORT.order_by(Some("short_url"), Some("s.id")).as_deref(), Some("s.short_url ASC, s.id ASC"));
        assert_eq!(SORT.order_by(Some("count"), Some("s.id")), None);
    }

    #[test]
    fn a_row_names_people_and_writes_drf_datetimes() {
        let at = chrono::NaiveDate::from_ymd_opt(2026, 12, 20).unwrap().and_hms_opt(10, 0, 0).unwrap();
        let row = Row {
            id: "i".into(),
            title: "T".into(),
            long_url: "https://x.org".into(),
            short_url: "s".into(),
            created_by: Some("A".into()),
            updated_by: None,
            created_at: at,
            updated_at: at,
        };
        assert_eq!(
            row.json(),
            json!({"id": "i", "title": "T", "long_url": "https://x.org", "short_url": "s", "created_by": "A",
                   "updated_by": null, "created_at": "2026-12-20T10:00:00Z", "updated_at": "2026-12-20T10:00:00Z"})
        );
    }
}

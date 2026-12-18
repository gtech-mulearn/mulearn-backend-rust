//! `GET public/events/`, `public/events/featured/` and `public/events/{id}/`
//! (`PublicEvent{List,Featured,Detail}API`, `api/dashboard/events/public_views.py`).
//!
//! Every route lists events that are not deleted, published or ongoing and
//! not yet ended, that the viewer may see ([`crate::visibility`]; Django
//! showed global events only, to everyone: W1-B33). The lists are paged and
//! ordered by start time, newest first, then id; `sortBy` takes
//! `start_datetime`, `interest_count` (always descending) or `created_at`
//! (W1-B26: the dead `-start_datetime` key is dropped; it sorted the same).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::Utc;
use platform::auth::MaybeUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::ig_media;
use platform::pagination::{PageQuery, SortMap, page_window, sort_by};
use serde_json::json;

use crate::rows::{ACTIVE, EventRow, FROM, SELECT, list_item};
use crate::visibility::{self, Viewer};
use crate::{EventsState, detail, filters};
use platform::bind_args;
use platform::sql::Arg;

/// `_PUBLIC_EVENT_SORT_FIELDS`.
pub const SORT: SortMap = SortMap(&[
    ("start_datetime", &["e.start_datetime"]),
    ("interest_count", &["-e.interest_count"]),
    ("created_at", &["e.created_at"]),
]);

/// `GET public/events/`.
pub async fn list(st: State<EventsState>, user: MaybeUser, raw: RawQuery) -> ApiResult<Response> {
    page(&st, &user, raw.0.as_deref(), false).await
}

/// `GET public/events/featured/`: the same list, featured events only.
pub async fn featured(st: State<EventsState>, user: MaybeUser, raw: RawQuery) -> ApiResult<Response> {
    page(&st, &user, raw.0.as_deref(), true).await
}

async fn page(st: &EventsState, user: &MaybeUser, raw: Option<&str>, featured_only: bool) -> ApiResult<Response> {
    let now = Utc::now().naive_utc();
    let mut args = vec![Arg::Time(now)];
    let mut terms = vec![ACTIVE.to_owned(), visibility::condition(&Viewer::of(user.0.as_ref()), &mut args)];
    terms.extend(filters::conditions(raw, now, featured_only, &mut args));
    let filter = terms.join(" AND ");
    let pool = &st.core.pool;

    let count: i64 = bind_args!(
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM events e WHERE {filter}"))),
        &args
    )
    .fetch_one(pool)
    .await?;
    let (range, pagination) = page_window(usize::try_from(count).unwrap_or(0), &PageQuery::parse(raw));
    let rows: Vec<EventRow> = if range.is_empty() {
        Vec::new()
    } else {
        let order = SORT
            .order_by(sort_by(raw).as_deref(), Some("e.id"))
            .unwrap_or_else(|| "e.start_datetime DESC, e.id ASC".to_owned());
        let sql = format!("{SELECT} {FROM} WHERE {filter} ORDER BY {order} LIMIT ? OFFSET ?");
        bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args)
            .bind(range.len() as u64)
            .bind(range.start as u64)
            .fetch_all(pool)
            .await?
    };
    let igs: Vec<&str> = rows.iter().filter_map(EventRow::shown_organiser_ig).collect();
    let images = ig_media::load(pool, &st.core.media, &igs).await?;
    let data: Vec<_> = rows.iter().map(|e| list_item(e, &st.core.media, &images)).collect();
    Ok(envelope::ok(&json!({ "data": data, "pagination": pagination })))
}

/// `GET public/events/{id}/`: 400 "Event not found." when the event does
/// not exist, is not active, or the viewer may not see it.
pub async fn detail(
    State(st): State<EventsState>,
    MaybeUser(user): MaybeUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let now = Utc::now().naive_utc();
    let mut args = vec![Arg::Time(now)];
    let seen = visibility::condition(&Viewer::of(user.as_ref()), &mut args);
    args.push(Arg::Str(id));
    let sql = format!(
        "{SELECT}, sorg.title AS scope_org_title, sorg.org_type AS scope_org_type, sig.name AS scope_ig_name
         {FROM}
         LEFT JOIN organization sorg ON sorg.id = e.scope_org_id
         LEFT JOIN interest_group sig ON sig.id = e.scope_ig_id
         WHERE {ACTIVE} AND {seen} AND e.id = ? ORDER BY e.id LIMIT 1"
    );
    let row: Option<detail::DetailRow> =
        bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args).fetch_optional(&st.core.pool).await?;
    let Some(row) = row else { return Err(ApiError::bad("Event not found.")) };
    Ok(envelope::ok(&detail::build(&st.core, &row).await?))
}

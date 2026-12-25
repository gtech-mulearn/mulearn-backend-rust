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
use platform::paged::{self, List};
use platform::pagination::SortMap;

use crate::rows::{ACTIVE, EventRow, FROM, SELECT, list_item};
use crate::visibility::{self, Viewer};
use crate::{EventsState, detail, filters};
use platform::bind_args;
use platform::sql::{Arg, Where};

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
    let mut w = Where::default();
    w.and(ACTIVE, [Arg::Time(now)]);
    visibility::condition(&Viewer::of(&st.core.pool, user.0.as_ref()).await?, &mut w);
    filters::conditions(raw, now, featured_only, &mut w);
    let pool = &st.core.pool;
    let select = format!("{SELECT} {FROM}");
    let list = List {
        count_from: "FROM events e",
        select: &select,
        sort: SORT,
        tiebreak: "e.id",
        default_order: "e.start_datetime DESC, e.id ASC",
    };
    let page = list.fetch::<EventRow>(pool, raw, &w.sql(), w.args()).await?;
    let igs: Vec<&str> = page.rows.iter().filter_map(EventRow::shown_organiser_ig).collect();
    let images = ig_media::load(pool, &st.core.media, &igs).await?;
    let data: Vec<_> = page.rows.iter().map(|e| list_item(e, &st.core.media, &images)).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET public/events/{id}/`: 400 "Event not found." when the event does
/// not exist, is not active, or the viewer may not see it.
pub async fn detail(
    State(st): State<EventsState>,
    MaybeUser(user): MaybeUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let mut w = Where::default();
    w.and(ACTIVE, [Arg::Time(Utc::now().naive_utc())]);
    visibility::condition(&Viewer::of(&st.core.pool, user.as_ref()).await?, &mut w);
    w.and("e.id = ?", [Arg::Str(id)]);
    let sql = format!(
        "{SELECT}, sorg.title AS scope_org_title, sorg.org_type AS scope_org_type, sig.name AS scope_ig_name
         {FROM}
         LEFT JOIN organization sorg ON sorg.id = e.scope_org_id
         LEFT JOIN interest_group sig ON sig.id = e.scope_ig_id
         WHERE {} ORDER BY e.id LIMIT 1",
        w.sql()
    );
    let row: Option<detail::DetailRow> =
        bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_optional(&st.core.pool).await?;
    let Some(row) = row else { return Err(ApiError::bad("Event not found.")) };
    let shape = detail::Shape::public(&row.event);
    Ok(envelope::ok(&detail::build(&st.core, &row, shape).await?))
}

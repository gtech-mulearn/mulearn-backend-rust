//! The form lists (`meta_views.py`): `GET dashboard/events/meta/categories/`
//! (`EventCategoriesAPI`), `meta/event-type-scope/` (`EventTypesScopesAPI`)
//! and `meta/linkable-events/` (`LinkableEventsAPI`), all public, and the
//! IG option shape the organiser and collaborator pickers share
//! (`_ig_options`).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDateTime, Utc};
use platform::Core;
use platform::auth::MaybeUser;
use platform::envelope::{self, ApiResult, Message};
use platform::pagination::query_last;
use platform::sql::{Arg, Where};
use serde_json::{Value, json};

use crate::EventsState;
use crate::rows::ACTIVE;
use crate::visibility::{self, Viewer};

/// `Event.EventType`: value and label, in Django's order.
pub const EVENT_TYPES: [(&str, &str); 16] = [
    ("hackathon", "Hackathon"),
    ("workshop", "Workshop"),
    ("webinar", "Webinar"),
    ("seminar", "Seminar"),
    ("bootcamp", "Bootcamp"),
    ("meetup", "Meetup"),
    ("conference", "Conference"),
    ("competition", "Competition"),
    ("ideathon", "Ideathon"),
    ("cultural_event", "Cultural Event"),
    ("sports_event", "Sports Event"),
    ("community_event", "Community Event"),
    ("expo", "Expo"),
    ("networking_event", "Networking Event"),
    ("tech_talk", "Tech Talk"),
    ("others", "Others"),
];

/// `Event.EventScope`: value and label.
pub const EVENT_SCOPES: [(&str, &str); 4] =
    [("maker", "Maker"), ("coder", "Coder"), ("manager", "Manager"), ("creative", "Creative")];

/// `{value, label}` objects of a choice list.
///
/// ```
/// use events::dash::meta::choices;
/// assert_eq!(choices(&[("a", "A")]), serde_json::json!([{"value": "a", "label": "A"}]));
/// ```
pub fn choices(list: &[(&str, &str)]) -> Value {
    list.iter().map(|(value, label)| json!({ "value": value, "label": label })).collect()
}

/// IG picker entries `{id, name, code, cover_image, icon_image}` of
/// `(id, name, code)` rows, images loaded for all at once.
///
/// # Errors
/// A failed query.
pub async fn ig_options(core: &Core, rows: &[(String, String, String)]) -> sqlx::Result<Vec<Value>> {
    let ids: Vec<&str> = rows.iter().map(|(id, _, _)| id.as_str()).collect();
    let images = platform::ig_media::load(&core.pool, &core.media, &ids).await?;
    Ok(rows
        .iter()
        .map(|(id, name, code)| {
            let i = images.get(id);
            json!({ "id": id, "name": name, "code": code, "cover_image": i.cover_image, "icon_image": i.icon_image })
        })
        .collect())
}

/// `GET dashboard/events/meta/categories/`: the event categories by name.
pub async fn categories(State(st): State<EventsState>) -> ApiResult<Response> {
    let rows: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT id, name, description FROM categories WHERE entity_type = 'event' ORDER BY name, id")
            .fetch_all(&st.core.pool)
            .await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, description)| json!({ "id": id, "name": name, "description": description }))
        .collect();
    Ok(envelope::ok_with(&Message::general("Event categories retrieved."), &data))
}

/// `GET dashboard/events/meta/event-type-scope/`.
pub async fn types_scopes() -> Response {
    let data = json!({ "event_type": choices(&EVENT_TYPES), "event_scope": choices(&EVENT_SCOPES) });
    envelope::ok_with(&Message::general("Event types and scopes retrieved."), &data)
}

/// `GET dashboard/events/meta/linkable-events/`: up to 100 active events
/// the caller may see, latest start first, `search` on the title.
/// Datetimes are written as DRF's JSON encoder writes them.
pub async fn linkable(
    State(st): State<EventsState>,
    MaybeUser(user): MaybeUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core.pool, user.as_ref()).await?;
    let mut w = Where::default();
    w.and(ACTIVE, [Arg::Time(Utc::now().naive_utc())]);
    visibility::condition(&viewer, &mut w);
    let search = query_last(raw.as_deref(), "search").filter(|s| !s.is_empty());
    w.search(&["e.title"], search.as_deref());
    let sql = format!(
        "SELECT e.id, e.title, e.start_datetime FROM events e WHERE {} ORDER BY e.start_datetime DESC, e.id LIMIT 100",
        w.sql()
    );
    let args = w.args().to_vec();
    let rows: Vec<(String, String, NaiveDateTime)> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args).fetch_all(&st.core.pool).await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|(id, title, start)| json!({ "id": id, "title": title, "start_datetime": platform::time::drf_datetime(start) }))
        .collect();
    Ok(envelope::ok(&data))
}

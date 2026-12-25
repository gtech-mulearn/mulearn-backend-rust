//! The event row and the JSON pieces the list and detail share
//! (`EventListItemSerializer`, `OrganizerInfoSerializer`, `EventVenueSerializer`
//! in `api/dashboard/events/serializers.py`).

use chrono::NaiveDateTime;
use platform::ig_media::{ImageMap, MinimalIg};
use platform::media::MediaStore;
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::Value;

/// Columns every event read selects (events `e`, categories `c`, organiser
/// IG `oig`, organiser organisation `oorg`).
pub const SELECT: &str =
    "SELECT e.id, e.title, e.slug, e.description, e.cover_image, e.banner_image, e.status, e.scope,
        e.event_scope, e.event_type, e.start_datetime, e.end_datetime, e.registration_url, e.registration_deadline,
        e.min_karma, e.venue_type, e.venue_address, e.venue_city, e.venue_maps_url, e.venue_online_link,
        e.venue_platform, e.scope_org_id, e.scope_ig_id, e.scope_ci_id, e.organiser_type, e.organiser_ig_id,
        e.organiser_org_id, e.organiser_ci_id, e.is_featured, e.is_collaboration, e.interest_count,
        CAST(e.tags AS CHAR) AS tags, e.user_limit, e.created_at, e.updated_at, e.category_id,
        e.created_by, e.updated_by, e.deleted_at,
        c.name AS category_name, oig.name AS organiser_ig_name, oorg.title AS organiser_org_title,
        oorg.org_type AS organiser_org_type";

/// The joins behind [`SELECT`].
pub const FROM: &str = "FROM events e
        LEFT JOIN categories c ON c.id = e.category_id
        LEFT JOIN interest_group oig ON oig.id = e.organiser_ig_id
        LEFT JOIN organization oorg ON oorg.id = e.organiser_org_id";

/// Lifecycle filter of every public read (`get_active_events`): not deleted,
/// published or ongoing, not yet ended. One `?`: now.
pub const ACTIVE: &str = "e.deleted_at IS NULL AND e.status IN ('published', 'ongoing') AND e.end_datetime >= ?";

/// One event.
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct EventRow {
    pub id: String,
    pub title: String,
    pub slug: Option<String>,
    pub description: Option<String>,
    pub cover_image: Option<String>,
    pub banner_image: Option<String>,
    pub status: String,
    pub scope: String,
    pub event_scope: String,
    pub event_type: String,
    pub start_datetime: NaiveDateTime,
    pub end_datetime: NaiveDateTime,
    pub registration_url: Option<String>,
    pub registration_deadline: Option<NaiveDateTime>,
    pub min_karma: Option<u64>,
    pub venue_type: String,
    pub venue_address: Option<String>,
    pub venue_city: Option<String>,
    pub venue_maps_url: Option<String>,
    pub venue_online_link: Option<String>,
    pub venue_platform: Option<String>,
    pub scope_org_id: Option<String>,
    pub scope_ig_id: Option<String>,
    pub scope_ci_id: Option<String>,
    pub organiser_type: String,
    pub organiser_ig_id: Option<String>,
    pub organiser_org_id: Option<String>,
    pub organiser_ci_id: Option<String>,
    pub is_featured: bool,
    pub is_collaboration: bool,
    pub interest_count: u32,
    pub tags: Option<String>,
    pub user_limit: u32,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub category_id: Option<String>,
    pub created_by: String,
    pub updated_by: String,
    pub deleted_at: Option<NaiveDateTime>,
    pub category_name: Option<String>,
    pub organiser_ig_name: Option<String>,
    pub organiser_org_title: Option<String>,
    pub organiser_org_type: Option<String>,
}

impl EventRow {
    /// What an anonymous viewer may see of the joining details
    /// (`public_viewer_can_access`): a global event without a karma gate.
    pub fn open_to_all(&self) -> bool {
        self.scope == "global" && self.min_karma.unwrap_or(0) == 0
    }

    /// The organiser IG id when the organizer block shows it.
    pub fn shown_organiser_ig(&self) -> Option<&str> {
        matches!(self.organiser_type.as_str(), "global_ig" | "campus_ig")
            .then_some(self.organiser_ig_id.as_deref())
            .flatten()
            .filter(|_| self.organiser_ig_name.is_some())
    }

    /// `tags` as Django's `JSONField` reads it.
    pub fn tags_json(&self) -> Value {
        self.tags.as_deref().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null)
    }
}

/// `{id, title, org_type}` (`MinimalCampusSerializer`).
#[derive(Debug, Clone, Serialize)]
pub struct MinimalOrg {
    /// Organisation id.
    pub id: String,
    /// Title.
    pub title: String,
    /// `College`, `Company`, ...
    pub org_type: String,
}

/// The `organizer` object.
#[derive(Debug, Serialize)]
#[allow(clippy::struct_field_names)] // the field names are the wire keys
pub struct Organizer<'a> {
    organiser_type: &'a str,
    organiser_ig: Option<MinimalIg>,
    organiser_campus: Option<MinimalOrg>,
    organiser_company: Option<MinimalOrg>,
    organiser_ci_id: Option<&'a str>,
}

/// The `organizer` object of an event.
pub fn organizer<'a>(e: &'a EventRow, images: &ImageMap) -> Organizer<'a> {
    let org = |kind: &str| {
        (e.organiser_type == kind).then_some(())?;
        Some(MinimalOrg {
            id: e.organiser_org_id.clone()?,
            title: e.organiser_org_title.clone()?,
            org_type: e.organiser_org_type.clone().unwrap_or_default(),
        })
    };
    Organizer {
        organiser_type: &e.organiser_type,
        organiser_ig: e
            .shown_organiser_ig()
            .map(|id| MinimalIg::new(id, e.organiser_ig_name.as_deref().unwrap_or(""), images)),
        organiser_campus: org("campus"),
        organiser_company: org("company"),
        organiser_ci_id: e.organiser_ci_id.as_deref(),
    }
}

/// The `venue` object.
#[derive(Debug, Serialize)]
#[allow(clippy::struct_field_names)] // the field names are the wire keys
pub struct Venue<'a> {
    venue_type: &'a str,
    venue_address: Option<&'a str>,
    venue_city: Option<&'a str>,
    venue_maps_url: Option<&'a str>,
    venue_online_link: Option<&'a str>,
    venue_platform: Option<&'a str>,
}

/// The `venue` object; the online link only when `show_link`.
pub fn venue(e: &EventRow, show_link: bool) -> Venue<'_> {
    Venue {
        venue_type: &e.venue_type,
        venue_address: e.venue_address.as_deref(),
        venue_city: e.venue_city.as_deref(),
        venue_maps_url: e.venue_maps_url.as_deref(),
        venue_online_link: e.venue_online_link.as_deref().filter(|_| show_link),
        venue_platform: e.venue_platform.as_deref(),
    }
}

/// One item of the public lists (`PublicEventListItemSerializer`).
#[derive(Debug, Serialize)]
pub struct ListItem<'a> {
    id: &'a str,
    title: &'a str,
    slug: Option<&'a str>,
    cover_image: Option<String>,
    status: &'a str,
    scope: &'a str,
    event_scope: &'a str,
    event_type: &'a str,
    start_datetime: String,
    end_datetime: String,
    venue: Venue<'a>,
    organizer: Organizer<'a>,
    is_featured: bool,
    is_collaboration: bool,
    interest_count: u32,
    min_karma: Option<u64>,
    tags: Value,
    user_limit: u32,
    category_id: Option<&'a str>,
    category_name: Option<&'a str>,
    viewer_interest_status: Option<&'a str>,
}

/// The list item of an event. The online link shows only for a global event
/// without a karma gate, whoever asks.
pub fn list_item<'a>(e: &'a EventRow, media: &MediaStore, images: &ImageMap) -> ListItem<'a> {
    list_item_for(e, media, images, e.open_to_all(), None)
}

/// The list item of an event for a dashboard viewer: the online link when
/// `show_link`, and the viewer's `viewer_interest_status`.
pub fn list_item_for<'a>(
    e: &'a EventRow,
    media: &MediaStore,
    images: &ImageMap,
    show_link: bool,
    interest: Option<&'a str>,
) -> ListItem<'a> {
    ListItem {
        id: &e.id,
        title: &e.title,
        slug: e.slug.as_deref(),
        cover_image: media.stored_url(e.cover_image.as_deref()),
        status: &e.status,
        scope: &e.scope,
        event_scope: &e.event_scope,
        event_type: &e.event_type,
        start_datetime: drf_datetime(e.start_datetime),
        end_datetime: drf_datetime(e.end_datetime),
        venue: venue(e, show_link),
        organizer: organizer(e, images),
        is_featured: e.is_featured,
        is_collaboration: e.is_collaboration,
        interest_count: e.interest_count,
        min_karma: e.min_karma,
        tags: e.tags_json(),
        user_limit: e.user_limit,
        category_id: e.category_id.as_deref().filter(|_| e.category_name.is_some()),
        category_name: e.category_name.as_deref(),
        viewer_interest_status: interest,
    }
}

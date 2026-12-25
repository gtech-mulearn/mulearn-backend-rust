//! The event detail: the list fields plus description, banner, scope
//! targets, registration, linked tasks and collaborators.
//!
//! - **Public** (`PublicEventDetailSerializer`): accepted collaborators, no
//!   creator, editor or co-owners, links only when anyone may register.
//! - **Dashboard** (`EventDetailSerializer`): also the creator, the editor
//!   and the co-owners, and the viewer's interest and karma gate ([`Shape`]);
//!   the manage view lists every collaborator.
//!
//! Linked tasks leave out deleted tasks and are ordered by id; collaborators
//! are ordered by when they were added, then id (W1-B38: Django listed
//! deleted tasks, and neither list had an order).

use std::collections::HashMap;

use chrono::NaiveDateTime;
use platform::Core;
use platform::envelope::ApiError;
use platform::ig_media::{self, ImageMap, MinimalIg};
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::{Value, json};

use crate::connections::{self, CO_OWNER_COLUMNS, COLLAB_COLUMNS, COLLAB_IN, CoOwnerRow, CollabRow, Named};
use crate::dash::people;
use crate::rows::{EventRow, MinimalOrg, Organizer, Venue, organizer, venue};

/// What the viewer brings to a dashboard detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// Wallet karma.
    pub karma: i64,
    /// Whether they marked interest.
    pub interested: bool,
}

/// How a detail is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// The logged-in viewer (`None`: the public route).
    pub viewer: Option<Seen>,
    /// Creator, editor and co-owners shown.
    pub people: bool,
    /// Every collaborator, not only accepted ones.
    pub all_collaborators: bool,
    /// Registration URL and online link shown.
    pub links: bool,
}

impl Shape {
    /// The public route's shape: links only for a global event without a
    /// karma gate.
    pub fn public(e: &EventRow) -> Self {
        Self { viewer: None, people: false, all_collaborators: false, links: e.open_to_all() }
    }
}

/// `viewer_can_access_registration`.
///
/// ```
/// use events::detail::{can_register, Seen};
/// let seen = Some(Seen { karma: 5, interested: false });
/// assert!(can_register("published", Some(5), seen, false));
/// assert!(!can_register("published", Some(6), seen, false));
/// assert!(!can_register("draft", None, seen, false));
/// assert!(can_register("draft", None, None, true));
/// ```
pub fn can_register(status: &str, min_karma: Option<u64>, viewer: Option<Seen>, open_to_all: bool) -> bool {
    let Some(seen) = viewer else { return open_to_all };
    let gate = i64::try_from(min_karma.unwrap_or(0)).unwrap_or(i64::MAX);
    !matches!(status, "cancelled" | "completed" | "draft") && (gate == 0 || seen.karma >= gate)
}

/// The detail query's row: the event plus its scope targets.
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct DetailRow {
    #[sqlx(flatten)]
    pub event: EventRow,
    pub scope_org_title: Option<String>,
    pub scope_org_type: Option<String>,
    pub scope_ig_name: Option<String>,
}

#[derive(sqlx::FromRow)]
struct TaskRow {
    id: String,
    title: String,
    description: Option<String>,
    hashtag: String,
    karma: Option<i32>,
    bonus_time: Option<NaiveDateTime>,
    bonus_karma: Option<i32>,
    active: bool,
    ig_id: Option<String>,
    ig_name: Option<String>,
}

#[derive(Serialize)]
struct Detail<'a> {
    id: &'a str,
    title: &'a str,
    slug: Option<&'a str>,
    description: Option<&'a str>,
    cover_image: Option<String>,
    banner_image: Option<String>,
    category_id: Option<&'a str>,
    category_name: Option<&'a str>,
    status: &'a str,
    scope: &'a str,
    event_scope: &'a str,
    event_type: &'a str,
    scope_org: Option<MinimalOrg>,
    scope_ig: Option<MinimalIg>,
    scope_ci_id: Option<&'a str>,
    organizer: Organizer<'a>,
    venue: Venue<'a>,
    start_datetime: String,
    end_datetime: String,
    registration_url: Option<&'a str>,
    registration_deadline: Option<String>,
    min_karma: Option<u64>,
    is_featured: bool,
    is_collaboration: bool,
    interest_count: u32,
    tags: Value,
    user_limit: u32,
    linked_tasks: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    co_owners: Option<Vec<Value>>,
    collaborators: Vec<Value>,
    viewer_interest_status: Option<&'a str>,
    viewer_can_access_registration: bool,
    viewer_access_blocked_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_by: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated_by: Option<Value>,
    created_at: String,
    updated_at: String,
}

/// `viewer_access_blocked_reason`.
///
/// ```
/// use events::detail::{blocked_reason, Seen};
/// let poor = Some(Seen { karma: 1500, interested: false });
/// assert_eq!(blocked_reason("published", Some(2000), poor).as_deref(), Some("Requires 2,000 karma. You have 1,500."));
/// assert_eq!(blocked_reason("published", Some(2000), None), None);
/// assert_eq!(blocked_reason("draft", None, None).as_deref(), Some("This event is not yet published."));
/// ```
pub fn blocked_reason(status: &str, min_karma: Option<u64>, viewer: Option<Seen>) -> Option<String> {
    match status {
        "cancelled" => return Some("This event has been cancelled.".into()),
        "completed" => return Some("This event has already completed.".into()),
        "draft" => return Some("This event is not yet published.".into()),
        _ => {}
    }
    let gate = i64::try_from(min_karma.unwrap_or(0)).unwrap_or(i64::MAX);
    let seen = viewer?;
    (gate > 0 && seen.karma < gate).then(|| {
        format!(
            "Requires {} karma. You have {}.",
            notify::team::audit::thousands(gate),
            notify::team::audit::thousands(seen.karma)
        )
    })
}

/// What the detail shows besides the event row: its tasks, its accepted
/// collaborators with their groups and organisations, and the images of
/// every group shown.
struct Related {
    tasks: Vec<TaskRow>,
    co_owners: Vec<CoOwnerRow>,
    users: HashMap<String, Value>,
    collabs: Vec<CollabRow>,
    named: Named,
    images: ImageMap,
}

impl Related {
    async fn load(core: &Core, row: &DetailRow, shape: Shape) -> Result<Self, ApiError> {
        let e = &row.event;
        let tasks = sqlx::query_as::<_, TaskRow>(
            "SELECT t.id, t.title, t.description, t.hashtag, t.karma, t.bonus_time, t.bonus_karma, t.active,
                    t.ig_id, ig.name AS ig_name
             FROM task_list t LEFT JOIN interest_group ig ON ig.id = t.ig_id
             WHERE t.event_id = ? AND t.is_deleted = 0 ORDER BY t.id",
        )
        .bind(&e.id)
        .fetch_all(&core.pool);
        let collabs_sql = format!(
            "SELECT {COLLAB_COLUMNS} FROM events_connection ec
             WHERE ec.event_id = ? AND (ec.invite_status = 'accepted' OR ?) AND ec.entity_type IN {COLLAB_IN}
             ORDER BY ec.created_at, ec.id"
        );
        let collabs = sqlx::query_as::<_, CollabRow>(sqlx::AssertSqlSafe(collabs_sql))
            .bind(&e.id)
            .bind(shape.all_collaborators)
            .fetch_all(&core.pool);
        let co_owners_sql = format!(
            "SELECT {CO_OWNER_COLUMNS} FROM events_connection ec
             WHERE ec.event_id = ? AND ec.entity_type = 'co_owner' AND ? ORDER BY ec.created_at, ec.id"
        );
        let co_owners = sqlx::query_as::<_, CoOwnerRow>(sqlx::AssertSqlSafe(co_owners_sql))
            .bind(&e.id)
            .bind(shape.people)
            .fetch_all(&core.pool);
        let (tasks, collabs, co_owners) = tokio::try_join!(tasks, collabs, co_owners)?;
        // Django's `invite_status` and `entity_type` comparisons are exact.
        let collabs: Vec<CollabRow> = collabs
            .into_iter()
            .filter(|c| shape.all_collaborators || c.invite_status.as_deref() == Some("accepted"))
            .collect();
        let mut user_ids: Vec<&str> =
            co_owners.iter().flat_map(|c| [c.entity_id.as_str(), c.created_by.as_str()]).collect();
        if shape.people {
            user_ids.extend([e.created_by.as_str(), e.updated_by.as_str()]);
        }
        let users = people::minimal(core, &user_ids).await?;

        let named = Named::load(&core.pool, &collabs).await?;
        let mut ig_ids: Vec<&str> = named.ig_ids().collect();
        ig_ids.extend(e.shown_organiser_ig());
        ig_ids.extend(e.scope_ig_id.as_deref().filter(|_| row.scope_ig_name.is_some()));
        ig_ids.extend(tasks.iter().filter(|t| t.ig_name.is_some()).filter_map(|t| t.ig_id.as_deref()));
        let images = ig_media::load(&core.pool, &core.media, &ig_ids).await?;
        Ok(Self { tasks, co_owners, users, collabs, named, images })
    }

    fn co_owners(&self) -> Vec<Value> {
        self.co_owners.iter().map(|c| connections::co_owner(c, &self.users)).collect()
    }

    fn linked_tasks(&self) -> Vec<Value> {
        self.tasks
            .iter()
            .map(|t| {
                let ig = t.ig_id.as_deref().zip(t.ig_name.as_deref()).map(|(id, name)| MinimalIg::new(id, name, &self.images));
                json!({
                    "id": t.id, "title": t.title, "description": t.description, "hashtag": t.hashtag, "karma": t.karma,
                    "bonus_time": t.bonus_time.map(drf_datetime), "bonus_karma": t.bonus_karma, "active": t.active, "ig": ig,
                })
            })
            .collect()
    }

    fn collaborators(&self) -> Vec<Value> {
        self.collabs.iter().map(|c| self.named.show(c, &self.images)).collect()
    }
}

impl<'a> Detail<'a> {
    fn new(core: &Core, row: &'a DetailRow, related: &Related, shape: Shape) -> Self {
        let e = &row.event;
        let open = shape.links;
        let images = &related.images;
        let person = |id: &str| shape.people.then(|| people::of(&related.users, Some(id)));
        Self {
            id: &e.id,
            title: &e.title,
            slug: e.slug.as_deref(),
            description: e.description.as_deref(),
            cover_image: core.media.stored_url(e.cover_image.as_deref()),
            banner_image: core.media.stored_url(e.banner_image.as_deref()),
            category_id: e.category_id.as_deref().filter(|_| e.category_name.is_some()),
            category_name: e.category_name.as_deref(),
            status: &e.status,
            scope: &e.scope,
            event_scope: &e.event_scope,
            event_type: &e.event_type,
            scope_org: e.scope_org_id.clone().zip(row.scope_org_title.clone()).map(|(id, title)| MinimalOrg {
                id,
                title,
                org_type: row.scope_org_type.clone().unwrap_or_default(),
            }),
            scope_ig: e
                .scope_ig_id
                .as_deref()
                .zip(row.scope_ig_name.as_deref())
                .map(|(id, name)| MinimalIg::new(id, name, images)),
            scope_ci_id: e.scope_ci_id.as_deref(),
            organizer: organizer(e, images),
            venue: venue(e, open),
            start_datetime: drf_datetime(e.start_datetime),
            end_datetime: drf_datetime(e.end_datetime),
            registration_url: e.registration_url.as_deref().filter(|_| open),
            registration_deadline: e.registration_deadline.map(drf_datetime),
            min_karma: e.min_karma,
            is_featured: e.is_featured,
            is_collaboration: e.is_collaboration,
            interest_count: e.interest_count,
            tags: e.tags_json(),
            user_limit: e.user_limit,
            linked_tasks: related.linked_tasks(),
            co_owners: shape.people.then(|| related.co_owners()),
            collaborators: related.collaborators(),
            viewer_interest_status: shape.viewer.map(|v| if v.interested { "interested" } else { "none" }),
            viewer_can_access_registration: can_register(&e.status, e.min_karma, shape.viewer, e.open_to_all()),
            viewer_access_blocked_reason: blocked_reason(&e.status, e.min_karma, shape.viewer),
            created_by: person(&e.created_by),
            updated_by: person(&e.updated_by),
            created_at: drf_datetime(e.created_at),
            updated_at: drf_datetime(e.updated_at),
        }
    }
}

/// The detail JSON of an event the viewer may see, shown as `shape` says.
///
/// # Errors
/// A failed query.
pub async fn build(core: &Core, row: &DetailRow, shape: Shape) -> Result<Value, ApiError> {
    let related = Related::load(core, row, shape).await?;
    Ok(json!(Detail::new(core, row, &related, shape)))
}

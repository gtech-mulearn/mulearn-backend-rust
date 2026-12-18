//! The public event detail (`PublicEventDetailSerializer`): the list fields
//! plus description, banner, scope targets, registration, linked tasks and
//! accepted collaborators. Creator, editor and co-owners are never shown.
//!
//! Linked tasks leave out deleted tasks and are ordered by id; collaborators
//! are ordered by when they were added, then id (W1-B38: Django listed
//! deleted tasks, and neither list had an order).

use std::collections::HashMap;

use chrono::NaiveDateTime;
use platform::Core;
use platform::envelope::ApiError;
use platform::ig_media::{self, ImageMap, MinimalIg};
use platform::sql::fetch_in;
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::{Value, json};

use crate::rows::{EventRow, MinimalOrg, Organizer, Venue, organizer, venue};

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

#[derive(sqlx::FromRow)]
struct CollabRow {
    id: String,
    entity_type: Option<String>,
    entity_id: String,
    role_label: Option<String>,
    invite_status: Option<String>,
    rejection_reason: Option<String>,
    responded_at: Option<NaiveDateTime>,
    created_at: NaiveDateTime,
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
    collaborators: Vec<Value>,
    viewer_interest_status: Option<&'a str>,
    viewer_can_access_registration: bool,
    viewer_access_blocked_reason: Option<&'a str>,
    created_at: String,
    updated_at: String,
}

/// `viewer_access_blocked_reason` for a viewer without karma details.
fn blocked_reason(status: &str) -> Option<&'static str> {
    match status {
        "cancelled" => Some("This event has been cancelled."),
        "completed" => Some("This event has already completed."),
        "draft" => Some("This event is not yet published."),
        _ => None,
    }
}

fn collaborator(
    c: &CollabRow,
    igs: &HashMap<String, (String, String)>,
    orgs: &HashMap<String, MinimalOrg>,
    images: &ImageMap,
) -> Value {
    let entity_detail = match c.entity_type.as_deref() {
        Some("collab_ig") => igs.get(&c.entity_id).map(|(id, name)| json!(MinimalIg::new(id, name, images))),
        Some("collab_campus" | "collab_company") => orgs.get(&c.entity_id).map(|o| json!(o)),
        Some("collab_campus_ig") => Some(json!({ "campus_ig_id": c.entity_id })),
        _ => None,
    };
    json!({
        "id": c.id, "entity_type": c.entity_type, "entity_id": c.entity_id, "entity_detail": entity_detail,
        "role_label": c.role_label, "invite_status": c.invite_status, "rejection_reason": c.rejection_reason,
        "responded_at": c.responded_at.map(drf_datetime), "created_at": drf_datetime(c.created_at),
    })
}

/// What the detail shows besides the event row: its tasks, its accepted
/// collaborators with their groups and organisations, and the images of
/// every group shown.
struct Related {
    tasks: Vec<TaskRow>,
    collabs: Vec<CollabRow>,
    collab_igs: HashMap<String, (String, String)>,
    orgs: HashMap<String, MinimalOrg>,
    images: ImageMap,
}

impl Related {
    async fn load(core: &Core, row: &DetailRow) -> Result<Self, ApiError> {
        let e = &row.event;
        let tasks = sqlx::query_as::<_, TaskRow>(
            "SELECT t.id, t.title, t.description, t.hashtag, t.karma, t.bonus_time, t.bonus_karma, t.active,
                    t.ig_id, ig.name AS ig_name
             FROM task_list t LEFT JOIN interest_group ig ON ig.id = t.ig_id
             WHERE t.event_id = ? AND t.is_deleted = 0 ORDER BY t.id",
        )
        .bind(&e.id)
        .fetch_all(&core.pool);
        let collabs = sqlx::query_as::<_, CollabRow>(
            "SELECT id, entity_type, entity_id, role_label, invite_status, rejection_reason, responded_at, created_at
             FROM events_connection
             WHERE event_id = ? AND invite_status = 'accepted'
               AND entity_type IN ('collab_ig', 'collab_campus', 'collab_campus_ig', 'collab_company')
             ORDER BY created_at, id",
        )
        .bind(&e.id)
        .fetch_all(&core.pool);
        let (tasks, collabs) = tokio::try_join!(tasks, collabs)?;
        // Django's `invite_status` and `entity_type` comparisons are exact.
        let collabs: Vec<CollabRow> =
            collabs.into_iter().filter(|c| c.invite_status.as_deref() == Some("accepted")).collect();

        let ids_of = |kind: &[&str]| -> Vec<&str> {
            collabs
                .iter()
                .filter(|c| c.entity_type.as_deref().is_some_and(|t| kind.contains(&t)))
                .map(|c| c.entity_id.as_str())
                .collect()
        };
        let (collab_ig_ids, org_ids) = (ids_of(&["collab_ig"]), ids_of(&["collab_campus", "collab_company"]));
        let (ig_rows, org_rows) = tokio::try_join!(
            fetch_in::<(String, String), _>(
                &core.pool,
                "SELECT id, name FROM interest_group WHERE id IN ({ids})",
                &[],
                &collab_ig_ids,
            ),
            fetch_in::<(String, String, String), _>(
                &core.pool,
                "SELECT id, title, org_type FROM organization WHERE id IN ({ids})",
                &[],
                &org_ids,
            ),
        )?;
        let collab_igs: HashMap<String, (String, String)> =
            ig_rows.into_iter().map(|(id, n)| (id.clone(), (id, n))).collect();
        let orgs: HashMap<String, MinimalOrg> = org_rows
            .into_iter()
            .map(|(id, title, org_type)| (id.clone(), MinimalOrg { id, title, org_type }))
            .collect();

        let mut ig_ids: Vec<&str> = collab_igs.keys().map(String::as_str).collect();
        ig_ids.extend(e.shown_organiser_ig());
        ig_ids.extend(e.scope_ig_id.as_deref().filter(|_| row.scope_ig_name.is_some()));
        ig_ids.extend(tasks.iter().filter(|t| t.ig_name.is_some()).filter_map(|t| t.ig_id.as_deref()));
        let images = ig_media::load(&core.pool, &core.media, &ig_ids).await?;
        Ok(Self { tasks, collabs, collab_igs, orgs, images })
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
        self.collabs.iter().map(|c| collaborator(c, &self.collab_igs, &self.orgs, &self.images)).collect()
    }
}

impl<'a> Detail<'a> {
    fn new(core: &Core, row: &'a DetailRow, related: &Related) -> Self {
        let e = &row.event;
        let open = e.open_to_all();
        let images = &related.images;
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
            collaborators: related.collaborators(),
            viewer_interest_status: None,
            viewer_can_access_registration: open,
            viewer_access_blocked_reason: blocked_reason(&e.status),
            created_at: drf_datetime(e.created_at),
            updated_at: drf_datetime(e.updated_at),
        }
    }
}

/// The detail JSON of a visible, active event.
///
/// # Errors
/// A failed query.
pub async fn build(core: &Core, row: &DetailRow) -> Result<Value, ApiError> {
    let related = Related::load(core, row).await?;
    Ok(json!(Detail::new(core, row, &related)))
}

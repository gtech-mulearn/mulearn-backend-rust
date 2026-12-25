//! An event's connections (`events_connection`) as the serializers show
//! them: co-owners (`EventCoOwnerSerializer`) and collaborators
//! (`EventCollaboratorSerializer`, `serializers.py`). The event detail, the
//! co-owner and collaborator routes and `my-invites/` share them.
//!
//! A collaborator's `entity_detail` is the group (`collab_ig`), the
//! organisation (`collab_campus`, `collab_company`), `{campus_ig_id}`
//! (`collab_campus_ig`) or `null` when the entity is gone.

use std::collections::HashMap;
use std::hash::BuildHasher;

use chrono::NaiveDateTime;
use platform::envelope::{ApiError, ApiResult};
use platform::ig_media::{ImageMap, MinimalIg};
use platform::sql::fetch_in;
use platform::time::drf_datetime;
use serde_json::{Value, json};

use crate::dash::people;
use crate::rows::MinimalOrg;

/// The collaborator entity types (`COLLAB_TYPES`), in Django's order.
pub const COLLAB_TYPES: [&str; 4] = ["collab_ig", "collab_campus", "collab_campus_ig", "collab_company"];

/// [`COLLAB_TYPES`] as an SQL list.
pub const COLLAB_IN: &str = "('collab_ig', 'collab_campus', 'collab_campus_ig', 'collab_company')";

/// The columns of a [`CollabRow`] on `events_connection ec`.
pub const COLLAB_COLUMNS: &str = "ec.id, ec.entity_type, ec.entity_id, ec.role_label, ec.invite_status, \
     ec.rejection_reason, ec.responded_at, ec.created_at";

/// One collaborator row.
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct CollabRow {
    pub id: String,
    pub entity_type: Option<String>,
    pub entity_id: String,
    pub role_label: Option<String>,
    pub invite_status: Option<String>,
    pub rejection_reason: Option<String>,
    pub responded_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
}

/// One co-owner row.
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct CoOwnerRow {
    pub id: String,
    pub entity_id: String,
    pub created_by: String,
    pub created_at: NaiveDateTime,
}

/// The columns of a [`CoOwnerRow`] on `events_connection ec`.
pub const CO_OWNER_COLUMNS: &str = "ec.id, ec.entity_id, ec.created_by, ec.created_at";

/// A co-owner as `EventCoOwnerSerializer` shows it, its people looked up in
/// a [`people::minimal`] map.
pub fn co_owner<S: BuildHasher>(c: &CoOwnerRow, users: &HashMap<String, Value, S>) -> Value {
    json!({
        "id": c.id, "entity_id": c.entity_id, "user": people::of(users, Some(&c.entity_id)),
        "added_by": people::of(users, Some(&c.created_by)), "added_at": drf_datetime(c.created_at),
    })
}

/// The outcome of inserting a connection: `taken` (400) when the unique
/// key `(event_id, entity_id, entity_type)` already holds it.
///
/// # Errors
/// `taken`, or the failed query.
pub fn inserted(result: sqlx::Result<sqlx::mysql::MySqlQueryResult>, taken: &str) -> ApiResult<()> {
    match result {
        Ok(_) => Ok(()),
        Err(sqlx::Error::Database(d)) if d.is_unique_violation() => Err(ApiError::bad(taken)),
        Err(e) => Err(e.into()),
    }
}

/// The ids of the rows of these entity types.
fn ids_of<'a>(rows: &'a [CollabRow], kinds: &[&str]) -> Vec<&'a str> {
    rows.iter()
        .filter(|c| c.entity_type.as_deref().is_some_and(|t| kinds.contains(&t)))
        .map(|c| c.entity_id.as_str())
        .collect()
}

/// The groups and organisations a list of collaborators names.
#[derive(Debug, Clone, Default)]
pub struct Named {
    igs: HashMap<String, String>,
    orgs: HashMap<String, MinimalOrg>,
}

impl Named {
    /// Loads them in two queries.
    ///
    /// # Errors
    /// A failed query.
    pub async fn load(pool: &sqlx::MySqlPool, rows: &[CollabRow]) -> sqlx::Result<Self> {
        let (ig_ids, org_ids) = (ids_of(rows, &["collab_ig"]), ids_of(rows, &["collab_campus", "collab_company"]));
        let (igs, orgs) = tokio::try_join!(
            fetch_in::<(String, String), _>(
                pool,
                "SELECT id, name FROM interest_group WHERE id IN ({ids})",
                &[],
                &ig_ids
            ),
            fetch_in::<(String, String, String), _>(
                pool,
                "SELECT id, title, org_type FROM organization WHERE id IN ({ids})",
                &[],
                &org_ids,
            ),
        )?;
        Ok(Self {
            igs: igs.into_iter().collect(),
            orgs: orgs
                .into_iter()
                .map(|(id, title, org_type)| (id.clone(), MinimalOrg { id, title, org_type }))
                .collect(),
        })
    }

    /// The ids of the groups found, whose images the caller loads.
    pub fn ig_ids(&self) -> impl Iterator<Item = &str> {
        self.igs.keys().map(String::as_str)
    }

    /// One collaborator as `EventCollaboratorSerializer` shows it.
    pub fn show(&self, c: &CollabRow, images: &ImageMap) -> Value {
        let entity_detail = match c.entity_type.as_deref() {
            Some("collab_ig") => {
                self.igs.get(&c.entity_id).map(|name| json!(MinimalIg::new(&c.entity_id, name, images)))
            }
            Some("collab_campus" | "collab_company") => self.orgs.get(&c.entity_id).map(|o| json!(o)),
            Some("collab_campus_ig") => Some(json!({ "campus_ig_id": c.entity_id })),
            _ => None,
        };
        json!({
            "id": c.id, "entity_type": c.entity_type, "entity_id": c.entity_id, "entity_detail": entity_detail,
            "role_label": c.role_label, "invite_status": c.invite_status, "rejection_reason": c.rejection_reason,
            "responded_at": c.responded_at.map(drf_datetime), "created_at": drf_datetime(c.created_at),
        })
    }
}

/// Collaborator rows as `EventCollaboratorSerializer(many=True)` shows them:
/// the names and group images loaded at once.
///
/// # Errors
/// A failed query.
pub async fn show_all(core: &platform::Core, rows: &[CollabRow]) -> sqlx::Result<Vec<Value>> {
    let named = Named::load(&core.pool, rows).await?;
    let ids: Vec<&str> = named.ig_ids().collect();
    let images = platform::ig_media::load(&core.pool, &core.media, &ids).await?;
    Ok(rows.iter().map(|c| named.show(c, &images)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_insert_passes_or_keeps_its_error() {
        assert!(inserted(Ok(sqlx::mysql::MySqlQueryResult::default()), "taken").is_ok());
        let failed = inserted(Err(sqlx::Error::RowNotFound), "taken").unwrap_err();
        assert!(!matches!(failed, ApiError::BadRequest { .. }), "only a duplicate is the caller's 400");
    }
}

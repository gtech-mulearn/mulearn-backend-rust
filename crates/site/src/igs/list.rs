//! `GET public/ig/list/` (`PublicInterestGroupListApi`):
//! `{"interestGroups": [{id, name, leads, mentors, thinktank, impact_projects}]}`
//! of the active groups, by name then id (W1-B37: Django's had no order).
//!
//! Django caches the whole list for 10 minutes under a version that only
//! learner-link changes bump. Nothing in this list depends on learners, so
//! the version adds a Redis read without making the list fresher: here it is
//! held in memory for the same 10 minutes.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use platform::envelope::{self, ApiError, ApiResult};
use platform::media::MediaStore;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{people, projects};
use crate::SiteState;

#[derive(sqlx::FromRow)]
struct IgRow {
    id: String,
    name: String,
    leads: Option<String>,
    thinktank: Option<String>,
}

async fn build(pool: MySqlPool, media: MediaStore) -> Result<Bytes, ApiError> {
    let igs: Vec<IgRow> = sqlx::query_as(
        "SELECT id, name, leads, thinktank FROM interest_group WHERE status = 'active' ORDER BY name, id",
    )
    .fetch_all(&pool)
    .await?;
    let ids: Vec<&str> = igs.iter().map(|ig| ig.id.as_str()).collect();
    let muids: Vec<String> =
        igs.iter().flat_map(|ig| [ig.leads.as_deref(), ig.thinktank.as_deref()]).flat_map(people::muids_in).collect();
    let (listed, mut mentors, mut projects) = tokio::try_join!(
        people::by_muid(&pool, &media, &muids),
        people::mentors(&pool, &media, &ids),
        projects::by_ig(&pool, &media, &ids),
    )?;
    let rows: Vec<Value> = igs
        .iter()
        .map(|ig| {
            json!({
                "id": ig.id,
                "name": ig.name,
                "leads": people::people_field(ig.leads.as_deref(), &listed),
                "mentors": mentors.remove(&ig.id).unwrap_or_default(),
                "thinktank": people::people_field(ig.thinktank.as_deref(), &listed),
                "impact_projects": projects.remove(&ig.id).unwrap_or_default(),
            })
        })
        .collect();
    envelope::success_bytes(&json!({ "interestGroups": rows })).map_err(ApiError::internal)
}

/// `GET public/ig/list/`.
pub async fn list(State(st): State<SiteState>) -> ApiResult<Response> {
    let (pool, media) = (st.core.pool.clone(), st.core.media.clone());
    let bytes = st
        .ig_list
        .try_get_with((), async move { build(pool, media).await })
        .await
        .map_err(|e: Arc<ApiError>| ApiError::internal(anyhow::anyhow!("ig list: {e}")))?;
    Ok(envelope::json_bytes(StatusCode::OK, bytes))
}

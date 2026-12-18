//! `GET public/list/levels/` (`common_views.py::ListAllLevelInfo`): every
//! level by `level_order`, each with its open tasks.
//!
//! The level catalogue is the profile crate's, cached for 60 s and shared
//! with `get-user-levels/`. A task is listed when it is open and not deleted;
//! Django also listed deleted tasks still marked open (W1-B36, as the profile
//! levels already do). Within a level tasks are ordered by id, where Django's
//! order was the database's.

use std::sync::Arc;

use axum::extract::State;
use axum::response::Response;
use platform::envelope::{self, ApiError, ApiResult};
use profile::levels::{Catalogue, TaskRow};
use serde::Serialize;

use crate::SiteState;

#[derive(Serialize)]
struct Ref<'a> {
    id: Option<&'a str>,
    name: Option<&'a str>,
}

#[derive(Serialize)]
struct Channel<'a> {
    id: Option<&'a str>,
    name: Option<&'a str>,
    discord_id: Option<&'a str>,
}

#[derive(Serialize)]
struct TaskOut<'a> {
    task_name: &'a str,
    discord_link: Option<&'a str>,
    hashtag: &'a str,
    active: bool,
    completed: bool,
    karma: Option<i32>,
    task_description: Option<&'a str>,
    interest_group: Ref<'a>,
    submission_channel: Channel<'a>,
}

#[derive(Serialize)]
struct LevelOut<'a> {
    name: &'a str,
    tasks: Vec<TaskOut<'a>>,
}

fn task(t: &TaskRow) -> TaskOut<'_> {
    TaskOut {
        task_name: &t.title,
        discord_link: t.discord_link.as_deref(),
        hashtag: &t.hashtag,
        active: t.active,
        completed: false,
        karma: t.karma,
        task_description: t.description.as_deref(),
        interest_group: Ref { id: t.ig_id.as_deref(), name: t.ig_name.as_deref() },
        submission_channel: Channel {
            id: t.channel_id.as_deref(),
            name: t.channel_name.as_deref(),
            discord_id: t.channel_discord_id.as_deref(),
        },
    }
}

fn levels(cat: &Catalogue) -> Vec<LevelOut<'_>> {
    cat.levels
        .iter()
        .map(|lv| LevelOut {
            name: &lv.name,
            tasks: cat
                .tasks
                .get(&lv.id)
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter(|t| t.active && !t.is_deleted)
                .map(task)
                .collect(),
        })
        .collect()
}

/// `GET public/list/levels/`.
pub async fn list(State(st): State<SiteState>) -> ApiResult<Response> {
    let pool = st.core.pool.clone();
    let cat = st
        .catalogue
        .try_get_with((), async move { Catalogue::load(&pool).await.map(Arc::new) })
        .await
        .map_err(|e| ApiError::internal(anyhow::anyhow!("level catalogue: {e}")))?;
    Ok(envelope::ok(&levels(&cat)))
}

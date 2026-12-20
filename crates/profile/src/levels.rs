//! `get-user-levels/` (own, login), `get-user-levels/{muid}/` (public) and
//! `user-level-feed/` (login).
//!
//! The level list and every levelled task are the same for all users, so
//! they are loaded once per minute into a [`Catalogue`]; a request only
//! reads the user's completed tasks and interest groups.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::response::Response;
use moka::future::Cache;
use platform::auth::AuthUser;
use platform::{ApiError, ApiResult, envelope, memo};
use serde::Serialize;
use serde_json::json;
use sqlx::MySqlPool;

use crate::ProfileState;
use crate::users;

/// One level.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct LevelRow {
    /// `level.id`.
    pub id: String,
    /// `level.name`.
    pub name: String,
    /// Karma needed.
    pub karma: i32,
    /// Position (1 = first).
    pub level_order: i32,
}

/// One task that belongs to a level.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TaskRow {
    /// `task_list.id`.
    pub id: String,
    /// `task_list.level_id`.
    pub level_id: String,
    /// Title.
    pub title: String,
    /// Discord link.
    pub discord_link: Option<String>,
    /// Hashtag.
    pub hashtag: String,
    /// Still open for submissions.
    pub active: bool,
    /// Soft-deleted.
    pub is_deleted: bool,
    /// Karma (may be unset for variable-karma tasks).
    pub karma: Option<i32>,
    /// Description.
    pub description: Option<String>,
    /// Interest group.
    pub ig_id: Option<String>,
    /// IG name.
    pub ig_name: Option<String>,
    /// Submission channel.
    pub channel_id: Option<String>,
    /// Channel name.
    pub channel_name: Option<String>,
    /// Channel's Discord id.
    pub channel_discord_id: Option<String>,
}

/// Levels in order and their tasks.
#[derive(Debug, Default)]
pub struct Catalogue {
    /// Levels by `level_order`.
    pub levels: Vec<LevelRow>,
    /// Tasks per level id, by task id.
    pub tasks: HashMap<String, Vec<TaskRow>>,
}

impl Catalogue {
    /// Loads every level and levelled task.
    pub async fn load(pool: &MySqlPool) -> sqlx::Result<Self> {
        let levels =
            sqlx::query_as::<_, LevelRow>("SELECT id, name, karma, level_order FROM level ORDER BY level_order, id")
                .fetch_all(pool);
        let tasks = sqlx::query_as::<_, TaskRow>(
            "SELECT t.id, t.level_id, t.title, t.discord_link, t.hashtag, t.active, t.is_deleted, t.karma,
                    t.description, t.ig_id, ig.name AS ig_name, t.channel_id, c.name AS channel_name,
                    c.discord_id AS channel_discord_id
             FROM task_list t
             LEFT JOIN interest_group ig ON ig.id = t.ig_id
             LEFT JOIN channel c ON c.id = t.channel_id
             WHERE t.level_id IS NOT NULL
             ORDER BY t.level_id, t.id",
        )
        .fetch_all(pool);
        let (levels, tasks) = tokio::try_join!(levels, tasks)?;
        let mut by_level: HashMap<String, Vec<TaskRow>> = HashMap::new();
        for t in tasks {
            by_level.entry(t.level_id.clone()).or_default().push(t);
        }
        Ok(Self { levels, tasks: by_level })
    }

    /// The catalogue held in `cache` (shared by the profile and public level
    /// pages), loaded on a miss.
    ///
    /// # Errors
    /// A failed load, as an internal error.
    pub async fn cached(cache: &Cache<(), Arc<Self>>, pool: &MySqlPool) -> ApiResult<Arc<Self>> {
        let pool = pool.clone();
        memo::get_or_build(cache, (), "level catalogue", async move { Self::load(&pool).await.map(Arc::new) }).await
    }
}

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
    karma: i32,
}

/// The per-level task lists for one user.
///
/// A deleted task is never listed (Django filters `is_deleted` since dev
/// beb30fd0). Any other task is listed when the user completed it or when it
/// is open.
/// From level 5 on, only tasks of interest groups the user is in are listed.
fn levels_for<'a>(cat: &'a Catalogue, completed: &HashSet<String>, igs: &HashSet<String>) -> Vec<LevelOut<'a>> {
    cat.levels
        .iter()
        .map(|lv| {
            let tasks = cat.tasks.get(&lv.id).map_or(&[][..], Vec::as_slice);
            let tasks = tasks
                .iter()
                .filter(|t| lv.level_order <= 4 || t.ig_name.as_ref().is_some_and(|n| igs.contains(n)))
                .filter(|t| !t.is_deleted)
                .filter_map(|t| {
                    let done = completed.contains(&t.id);
                    (done || t.active).then(|| TaskOut {
                        task_name: &t.title,
                        discord_link: t.discord_link.as_deref(),
                        hashtag: &t.hashtag,
                        active: t.active,
                        completed: done,
                        karma: t.karma,
                        task_description: t.description.as_deref(),
                        interest_group: Ref { id: t.ig_id.as_deref(), name: t.ig_name.as_deref() },
                        submission_channel: Channel {
                            id: t.channel_id.as_deref(),
                            name: t.channel_name.as_deref(),
                            discord_id: t.channel_discord_id.as_deref(),
                        },
                    })
                })
                .collect();
            LevelOut { name: &lv.name, tasks, karma: lv.karma }
        })
        .collect()
}

async fn render(st: &ProfileState, user_id: &str) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let catalogue = Catalogue::cached(&st.catalogue, pool);
    let completed = async {
        sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT task_id FROM karma_activity_log WHERE user_id = ? AND appraiser_approved = 1",
        )
        .bind(user_id)
        .fetch_all(pool)
        .await
        .map_err(ApiError::from)
    };
    let igs = async {
        sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT ig.name FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id WHERE l.user_id = ?",
        )
        .bind(user_id)
        .fetch_all(pool)
        .await
        .map_err(ApiError::from)
    };
    let (cat, completed, igs) = tokio::try_join!(catalogue, completed, igs)?;
    let completed: HashSet<String> = completed.into_iter().collect();
    let igs: HashSet<String> = igs.into_iter().collect();
    Ok(envelope::ok(&levels_for(&cat, &completed, &igs)))
}

/// `GET get-user-levels/`: the caller's levels.
pub async fn own(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    render(&st, user.id()).await
}

/// `GET get-user-levels/{muid}/`: a public profile's levels.
pub async fn public(State(st): State<ProfileState>, Path(muid): Path<String>) -> ApiResult<Response> {
    let id = users::public_user_id(&st.core.pool, &muid).await?;
    render(&st, &id).await
}

/// `GET user-level-feed/`: the caller's current level and the karma earned on its tasks.
pub async fn feed(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let level: Option<(String, i32, String, i32)> = sqlx::query_as(
        "SELECT lv.id, lv.level_order, lv.name, lv.karma FROM user_lvl_link l
         JOIN level lv ON lv.id = l.level_id
         WHERE l.user_id = ? ORDER BY l.created_at DESC, l.id DESC LIMIT 1",
    )
    .bind(user.id())
    .fetch_optional(pool)
    .await?;
    let Some((level_id, order, name, karma)) = level else {
        return Ok(envelope::ok(&json!({"level_order": 0, "level_name": "", "level_karma": 0, "user_karma": 0})));
    };
    let (earned,): (i64,) = sqlx::query_as(
        "SELECT CAST(COALESCE(SUM(k.karma), 0) AS SIGNED) FROM karma_activity_log k
         JOIN task_list t ON t.id = k.task_id
         WHERE k.user_id = ? AND k.appraiser_approved = 1 AND t.level_id = ?",
    )
    .bind(user.id())
    .bind(&level_id)
    .fetch_one(pool)
    .await?;
    Ok(envelope::ok(&json!({
        "level_order": order,
        "level_name": name,
        "level_karma": karma,
        "user_karma": earned,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, level: &str, active: bool, ig: Option<&str>) -> TaskRow {
        TaskRow {
            id: id.into(),
            level_id: level.into(),
            title: format!("T {id}"),
            discord_link: None,
            hashtag: format!("#{id}"),
            active,
            is_deleted: false,
            karma: Some(10),
            description: None,
            ig_id: ig.map(|i| format!("{i}-id")),
            ig_name: ig.map(Into::into),
            channel_id: None,
            channel_name: None,
            channel_discord_id: None,
        }
    }

    #[test]
    fn filters_by_state_and_interest_group() {
        let lv = |id: &str, order| LevelRow { id: id.into(), name: format!("L{order}"), karma: 0, level_order: order };
        let mut cat = Catalogue { levels: vec![lv("l1", 1), lv("l5", 5)], ..Default::default() };
        cat.tasks.insert("l1".into(), vec![task("a", "l1", true, None), task("b", "l1", false, None)]);
        let mut gone = task("d", "l1", true, None);
        gone.is_deleted = true;
        let mut gone_done = task("f", "l1", false, None);
        gone_done.is_deleted = true;
        cat.tasks.get_mut("l1").unwrap().extend([gone, gone_done]);
        cat.tasks.insert("l5".into(), vec![task("c", "l5", true, Some("Web")), task("e", "l5", true, Some("AI"))]);
        let completed: HashSet<String> = ["b".to_owned(), "f".to_owned()].into();
        let igs: HashSet<String> = ["Web".to_owned()].into();
        let out = levels_for(&cat, &completed, &igs);
        let names: Vec<Vec<&str>> = out.iter().map(|l| l.tasks.iter().map(|t| t.hashtag).collect()).collect();
        assert_eq!(names, vec![vec!["#a", "#b"], vec!["#c"]]);
        assert!(out[0].tasks[1].completed);
    }
}

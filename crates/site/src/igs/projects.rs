//! Impact projects of interest groups (Django `ImpactProjectSerializer`):
//! `{id, ig_id, title, image, description, team, links, created_by,
//! updated_by, created_at, updated_at}`.
//!
//! Django leaves projects, team members and links unordered (W1-B40). Here
//! projects and links come in creation order and team members by user id,
//! the order the dashboard list already uses.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use platform::media::{MediaStore, Picture};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlPool;

#[derive(sqlx::FromRow)]
struct ProjectRow {
    id: String,
    ig_id: String,
    title: String,
    description: String,
    created_by: Option<String>,
    updated_by: Option<String>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

#[derive(sqlx::FromRow)]
struct TeamRow {
    project_id: String,
    user_id: String,
    muid: String,
    full_name: String,
    is_lead: bool,
}

fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// Runs `sql` (with one `{}` for the id list) bound to `ids`.
async fn rows<T>(pool: &MySqlPool, sql: &str, ids: &[&str]) -> sqlx::Result<Vec<T>>
where
    T: for<'r> sqlx::FromRow<'r, sqlx::mysql::MySqlRow> + Send + Unpin,
{
    let sql = sql.replace("{}", &marks(ids.len()));
    let mut q = sqlx::query_as::<_, T>(sqlx::AssertSqlSafe(sql));
    for id in ids {
        q = q.bind(*id);
    }
    q.fetch_all(pool).await
}

/// The impact projects of each IG, oldest first.
///
/// # Errors
/// A failed query.
pub async fn by_ig(pool: &MySqlPool, media: &MediaStore, igs: &[&str]) -> sqlx::Result<HashMap<String, Vec<Value>>> {
    if igs.is_empty() {
        return Ok(HashMap::new());
    }
    let projects: Vec<ProjectRow> = rows(
        pool,
        "SELECT p.id, p.ig_id, p.title, p.description, cu.full_name AS created_by, uu.full_name AS updated_by,
                p.created_at, p.updated_at
         FROM impact_project p LEFT JOIN `user` cu ON cu.id = p.created_by LEFT JOIN `user` uu ON uu.id = p.updated_by
         WHERE p.ig_id IN ({}) ORDER BY p.created_at, p.id",
        igs,
    )
    .await?;
    if projects.is_empty() {
        return Ok(HashMap::new());
    }
    let ids: Vec<&str> = projects.iter().map(|p| p.id.as_str()).collect();
    let team = rows::<TeamRow>(
        pool,
        "SELECT l.project_id, l.user_id, u.muid, u.full_name, l.is_lead
         FROM impact_project_user_link l JOIN `user` u ON u.id = l.user_id
         WHERE l.project_id IN ({}) ORDER BY l.user_id, l.id",
        &ids,
    );
    let links = rows::<(String, String, String)>(
        pool,
        "SELECT project_id, label, url FROM impact_project_link WHERE project_id IN ({}) ORDER BY created_at, id",
        &ids,
    );
    let images = media.urls(Picture::ImpactProject, ids.iter().map(|s| (*s).to_owned()).collect());
    let (team, links, images) = tokio::join!(team, links, images);
    let (team, links) = (team?, links?);
    let avatars = media.urls(Picture::Profile, team.iter().map(|t| t.user_id.clone()).collect()).await;

    let mut members: HashMap<&str, Vec<Value>> = HashMap::new();
    for (t, avatar) in team.iter().zip(avatars) {
        members.entry(t.project_id.as_str()).or_default().push(json!({
            "muid": t.muid, "name": t.full_name, "avatar": avatar, "is_lead": t.is_lead,
        }));
    }
    let mut urls: HashMap<&str, Vec<Value>> = HashMap::new();
    for (project, label, url) in &links {
        urls.entry(project.as_str()).or_default().push(json!({ "label": label, "url": url }));
    }
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    for (p, image) in projects.iter().zip(images) {
        out.entry(p.ig_id.clone()).or_default().push(json!({
            "id": p.id,
            "ig_id": p.ig_id,
            "title": p.title,
            "image": image,
            "description": p.description,
            "team": members.remove(p.id.as_str()).unwrap_or_default(),
            "links": urls.remove(p.id.as_str()).unwrap_or_default(),
            "created_by": p.created_by,
            "updated_by": p.updated_by,
            "created_at": drf_datetime(p.created_at),
            "updated_at": drf_datetime(p.updated_at),
        }));
    }
    Ok(out)
}

//! Creating, editing and deleting a group's impact projects, for its
//! managers ([`super::managed`]).
//!
//! A write's project row, team and links change in one transaction, the
//! team and the links replaced whole when sent. A new project is announced
//! to the group's learners ("New Impact Project Published", shown 7 days)
//! after the commit; a failed announcement does not undo the project, as
//! Django swallowed it. A delete removes the row (its team and links go
//! with it) and then the image; Django deleted the image first, so a failed
//! delete left a project without its image.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::write::{Broadcast, Target, broadcast};
use platform::auth::AuthUser;
use platform::bind_args;
use platform::envelope::{self, ApiResult};
use platform::form::Body;
use platform::media::Picture;
use platform::sql::Arg;
use platform::time::now_micros;
use serde_json::json;
use sqlx::MySqlConnection;

use super::form::{self, Checked, Draft, Link};
use super::{managed, project_of, shown};
use crate::GroupsState;

/// The title of the announcement of a new project.
pub const PUBLISHED: &str = "New Impact Project Published";

/// The announcement's text.
///
/// ```
/// assert_eq!(groups::projects::write::published("Kiosk", "Web"), "\"Kiosk\" has been published in Web.");
/// ```
pub fn published(title: &str, group: &str) -> String {
    format!("\"{title}\" has been published in {group}.")
}

/// Runs `sql` with `args` bound in order.
async fn run(conn: &mut MySqlConnection, sql: String, args: Vec<Arg>) -> sqlx::Result<()> {
    bind_args!(sqlx::query(sqlx::AssertSqlSafe(sql)), args).execute(conn).await.map(|_| ())
}

/// `n` `VALUES` rows of `cols` marks.
fn values(n: usize, cols: usize) -> String {
    platform::sql::rows(n, cols)
}

/// Replaces the project's team with `team` (user id, leads).
async fn replace_team(conn: &mut MySqlConnection, project: &str, team: &[(String, bool)]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM impact_project_user_link WHERE project_id = ?").bind(project).execute(&mut *conn).await?;
    if team.is_empty() {
        return Ok(());
    }
    let now = now_micros();
    let mut args = Vec::with_capacity(team.len() * 5);
    for (user, lead) in team {
        args.extend([Arg::Str(uuid::Uuid::new_v4().to_string()), Arg::Str(project.to_owned())]);
        args.extend([Arg::Str(user.clone()), Arg::Bool(*lead), Arg::Time(now)]);
    }
    let sql = format!(
        "INSERT INTO impact_project_user_link (id, project_id, user_id, is_lead, created_at) VALUES {}",
        values(team.len(), 5)
    );
    run(conn, sql, args).await
}

/// Replaces the project's links with `links`.
async fn replace_links(conn: &mut MySqlConnection, project: &str, links: &[Link]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM impact_project_link WHERE project_id = ?").bind(project).execute(&mut *conn).await?;
    if links.is_empty() {
        return Ok(());
    }
    let now = now_micros();
    let mut args = Vec::with_capacity(links.len() * 5);
    for link in links {
        args.extend(
            [uuid::Uuid::new_v4().to_string(), project.to_owned(), link.label.clone(), link.url.clone()].map(Arg::Str),
        );
        args.push(Arg::Time(now));
    }
    let sql = format!(
        "INSERT INTO impact_project_link (id, project_id, label, url, created_at) VALUES {}",
        values(links.len(), 5)
    );
    run(conn, sql, args).await
}

/// Writes the team and links a body sent.
async fn people_and_links(conn: &mut MySqlConnection, project: &str, checked: &Checked) -> sqlx::Result<()> {
    if let Some(team) = &checked.team {
        replace_team(&mut *conn, project, team).await?;
    }
    if let Some(links) = &checked.links {
        replace_links(conn, project, links).await?;
    }
    Ok(())
}

/// Reads a body as the project views do.
fn read(headers: &HeaderMap, bytes: &[u8], create: bool) -> ApiResult<Draft> {
    let body = Body::parse(headers, bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    form::parse(&body, create)
}

/// `POST ig/{ig_id}/impact-projects/`.
pub async fn create(
    State(st): State<GroupsState>,
    user: AuthUser,
    Path(ig_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let group = managed(&st, user.id(), &ig_id).await?;
    let draft = read(&headers, &bytes, true)?;
    let (title, description) = (draft.title.clone().unwrap_or_default(), draft.description.clone().unwrap_or_default());
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    let mut tx = st.core.pool.begin().await?;
    let checked = form::check(&mut tx, &draft).await?;
    sqlx::query(
        "INSERT INTO impact_project (id, ig_id, title, description, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&group.id)
    .bind(&title)
    .bind(&description)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    people_and_links(&mut tx, &id, &checked).await?;
    tx.commit().await?;
    let text = published(&title, &group.name);
    let note = Broadcast::plain(PUBLISHED, &text, Target::InterestGroup(&group.id), user.id());
    let announced = match st.core.pool.acquire().await {
        Ok(mut conn) => broadcast(&mut conn, &note).await.map(|_| ()),
        Err(e) => Err(e),
    };
    if let Err(e) = announced {
        tracing::warn!(error = %e, project = %id, "could not announce a new impact project");
    }
    Ok(envelope::ok(&json!({ "impactProject": shown(&st, &id).await? })))
}

/// `PATCH ig/{ig_id}/impact-projects/{project_id}/`.
pub async fn patch(
    State(st): State<GroupsState>,
    user: AuthUser,
    Path((ig_id, project_id)): Path<(String, String)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    managed(&st, user.id(), &ig_id).await?;
    let mut tx = st.core.pool.begin().await?;
    project_of(&mut tx, &ig_id, &project_id, true).await?;
    let draft = read(&headers, &bytes, false)?;
    let checked = form::check(&mut tx, &draft).await?;
    sqlx::query(
        "UPDATE impact_project SET title = COALESCE(?, title), description = COALESCE(?, description),
                updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&draft.title)
    .bind(&draft.description)
    .bind(user.id())
    .bind(now_micros())
    .bind(&project_id)
    .execute(&mut *tx)
    .await?;
    people_and_links(&mut tx, &project_id, &checked).await?;
    tx.commit().await?;
    Ok(envelope::ok(&json!({ "impactProject": shown(&st, &project_id).await? })))
}

/// `DELETE ig/{ig_id}/impact-projects/{project_id}/`.
pub async fn remove(
    State(st): State<GroupsState>,
    user: AuthUser,
    Path((ig_id, project_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    managed(&st, user.id(), &ig_id).await?;
    let mut tx = st.core.pool.begin().await?;
    project_of(&mut tx, &ig_id, &project_id, true).await?;
    sqlx::query("DELETE FROM impact_project WHERE id = ?").bind(&project_id).execute(&mut *tx).await?;
    tx.commit().await?;
    if let Err(e) = st.core.media.remove(Picture::ImpactProject, &project_id).await {
        tracing::warn!(error = %e, project = %project_id, "could not remove a deleted impact project's image");
    }
    Ok(envelope::ok_message("Impact Project deleted successfully"))
}

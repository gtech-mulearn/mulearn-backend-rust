//! Project create (`ProjectsAPIView.post`), edit and delete
//! (`ProjectDetailAPIView.put`, `.delete`) and the status change
//! (`ProjectStatusAPI.patch`).
//!
//! - Each write is one transaction: the row, its images, links and skills
//!   commit together (W4-PRJ-3). New files are saved before it and kept or
//!   discarded after it; the files a commit replaced are deleted
//!   (W4-PRJ-12).
//! - Edit is the owner's; delete the owner's or an Admin's, with an audit
//!   row; others get 403 (W4-PRJ-10). The project row is locked first, so
//!   two edits of one project run one after the other.
//! - An edit that sends images replaces them all. Django refused every
//!   edit that sent images (`images` was not a serializer field).

use axum::extract::{Path, Request, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::form::multipart::read_files;
use platform::media::{Purpose, SaveError, Upload};
use platform::sql::{Arg, execute, rows};
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::files::{Pending, Stale};
use super::form::{self, Fields, Link, Logo, STATUSES, check_images};
use super::{Head, NOT_FOUND, is_moderator, lock_visible, render, uuid_path, visible};
use crate::ProjectsState;

/// The 403 of an edit by anyone but the owner.
pub const NOT_OWNER_EDIT: &str = "only the project owner can edit the project";

/// The 403 of a delete by anyone but the owner or an Admin.
pub const NOT_OWNER_DELETE: &str = "only the project owner or an admin can delete the project";

/// The audit rows' table.
const ENTITY: &str = "projects";

/// The body's text fields and its `logo` and `images` files.
async fn body(req: Request) -> ApiResult<(Body, Option<Upload>, Vec<Upload>)> {
    let (body, mut files) = read_files(req, &["logo", "images"]).await?;
    let logo = files.remove("logo").and_then(|mut sent| sent.pop());
    Ok((body, logo, files.remove("images").unwrap_or_default()))
}

/// Saves the new logo and images under fresh keys; on any failure the
/// ones already saved are removed.
async fn save(st: &ProjectsState, logo: &Logo, images: &[Upload]) -> ApiResult<Pending> {
    let mut pending = Pending::default();
    let failed = |e: SaveError| ApiError::internal(anyhow::Error::new(e));
    if let Logo::New(bytes) = logo {
        match st.core.media.save(Purpose::ProjectLogo, bytes).await {
            Ok(saved) => pending.logo = Some(saved),
            Err(e) => return Err(failed(e)),
        }
    }
    for image in images {
        match st.core.media.save(Purpose::ProjectImage, &image.bytes).await {
            Ok(saved) => pending.images.push(saved),
            Err(e) => {
                pending.discard().await;
                return Err(failed(e));
            }
        }
    }
    Ok(pending)
}

/// Replaces the project's images with `keys` (in order).
async fn put_images(conn: &mut MySqlConnection, project: &str, keys: &[String]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM project_images WHERE project_id = ?").bind(project).execute(&mut *conn).await?;
    if keys.is_empty() {
        return Ok(());
    }
    let now = now_micros();
    let args = keys.iter().flat_map(|k| {
        [Arg::Str(uuid::Uuid::new_v4().to_string()), Arg::Str(project.to_owned()), Arg::Str(k.clone()), Arg::Time(now)]
    });
    let sql = format!("INSERT INTO project_images (id, project_id, image, created_at) VALUES {}", rows(keys.len(), 4));
    execute(conn, sql, args.collect()).await.map(|_| ())
}

/// Replaces the project's links (`_replace_links`).
async fn put_links(conn: &mut MySqlConnection, project: &str, links: &[Link]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM project_links WHERE project_id = ?").bind(project).execute(&mut *conn).await?;
    if links.is_empty() {
        return Ok(());
    }
    let now = now_micros();
    let args = links.iter().flat_map(|l| {
        [
            Arg::Str(uuid::Uuid::new_v4().to_string()),
            Arg::Str(project.to_owned()),
            Arg::Str(l.label.clone()),
            Arg::Str(l.url.clone()),
            Arg::Int(i64::from(l.position)),
            Arg::Time(now),
        ]
    });
    let sql = format!(
        "INSERT INTO project_links (id, project_id, label, url, position, created_at) VALUES {}",
        rows(links.len(), 6)
    );
    execute(conn, sql, args.collect()).await.map(|_| ())
}

/// Replaces the project's skill links (`_replace_skills`).
async fn put_skills(conn: &mut MySqlConnection, project: &str, skills: &[String]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM project_skill_link WHERE project_id = ?").bind(project).execute(&mut *conn).await?;
    if skills.is_empty() {
        return Ok(());
    }
    let now = now_micros();
    let args = skills.iter().flat_map(|s| {
        [Arg::Str(uuid::Uuid::new_v4().to_string()), Arg::Str(project.to_owned()), Arg::Str(s.clone()), Arg::Time(now)]
    });
    let sql = format!(
        "INSERT INTO project_skill_link (id, project_id, skill_id, created_at) VALUES {}",
        rows(skills.len(), 4)
    );
    execute(conn, sql, args.collect()).await.map(|_| ())
}

/// The children a write replaces: images when files were sent, links and
/// skills when their fields were.
async fn put_children(
    conn: &mut MySqlConnection,
    project: &str,
    fields: &Fields,
    images: Option<&[String]>,
) -> sqlx::Result<()> {
    if let Some(keys) = images {
        put_images(conn, project, keys).await?;
    }
    if let Some(links) = &fields.links {
        put_links(conn, project, links).await?;
    }
    if let Some(skills) = &fields.skills {
        put_skills(conn, project, skills).await?;
    }
    Ok(())
}

/// The committed write's `{Project: P}`; the new files are kept, or
/// discarded when the write failed.
async fn finish(pending: Pending, result: ApiResult<Value>) -> ApiResult<Response> {
    match result {
        Ok(project) => {
            pending.keep();
            Ok(envelope::ok(&json!({"Project": project})))
        }
        Err(e) => {
            pending.discard().await;
            Err(e)
        }
    }
}

/// `POST dashboard/projects/`: `{Project: P}`.
pub async fn create(State(st): State<ProjectsState>, user: AuthUser, req: Request) -> ApiResult<Response> {
    let (body, logo, images) = body(req).await?;
    check_images(&images).map_err(ApiError::bad)?;
    let fields = form::read(&mut *st.core.pool.acquire().await?, &body, logo.as_ref(), true).await?;
    let pending = save(&st, &fields.logo, &images).await?;
    let result: ApiResult<Value> = async {
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_micros();
        let mut tx = st.core.pool.begin().await?;
        sqlx::query(
            "INSERT INTO projects (id, logo, title, description, status, created_by, updated_by, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(pending.logo_key())
        .bind(fields.title.as_deref().unwrap_or_default())
        .bind(fields.description.as_deref().unwrap_or_default())
        .bind(fields.status.as_deref().unwrap_or("published"))
        .bind(user.id())
        .bind(user.id())
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        put_children(&mut tx, &id, &fields, Some(&pending.image_keys())).await?;
        let project = render::one(&st, &mut tx, &id).await?;
        tx.commit().await?;
        Ok(json!(project))
    }
    .await;
    finish(pending, result).await
}

/// `PUT dashboard/projects/{id}/`: the fields sent; `{Project: P}`.
pub async fn update(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    let id = uuid_path(&id)?.to_owned();
    let head = visible(&mut *st.core.pool.acquire().await?, &id, user.id()).await?;
    owner_of(head.as_ref(), user.id())?;
    let (body, logo, images) = body(req).await?;
    check_images(&images).map_err(ApiError::bad)?;
    let fields = form::read(&mut *st.core.pool.acquire().await?, &body, logo.as_ref(), false).await?;
    let pending = save(&st, &fields.logo, &images).await?;
    let mut stale = Stale::default();
    let result: ApiResult<Value> = async {
        let mut tx = st.core.pool.begin().await?;
        let head = lock_visible(&mut tx, &id, user.id()).await?;
        let head = owner_of(head.as_ref(), user.id())?;
        let mut sets = vec!["updated_by = ?", "updated_at = ?"];
        let mut args = vec![Arg::Str(user.id().to_owned()), Arg::Time(now_micros())];
        for (column, value) in
            [("title = ?", &fields.title), ("description = ?", &fields.description), ("status = ?", &fields.status)]
        {
            if let Some(v) = value {
                sets.push(column);
                args.push(Arg::Str(v.clone()));
            }
        }
        if !matches!(fields.logo, Logo::Keep) {
            sets.push("logo = ?");
            args.push(Arg::MaybeStr(pending.logo_key()));
            stale.logo = head.logo.clone().filter(|old| Some(old) != pending.logo_key().as_ref());
        }
        args.push(Arg::Str(id.clone()));
        execute(&mut tx, format!("UPDATE projects SET {} WHERE id = ?", sets.join(", ")), args).await?;
        let new_images = (!images.is_empty()).then(|| pending.image_keys());
        if new_images.is_some() {
            stale.images =
                sqlx::query_scalar("SELECT image FROM project_images WHERE project_id = ? AND image IS NOT NULL")
                    .bind(&id)
                    .fetch_all(&mut *tx)
                    .await?;
        }
        put_children(&mut tx, &id, &fields, new_images.as_deref()).await?;
        let project = render::one(&st, &mut tx, &id).await?;
        tx.commit().await?;
        Ok(json!(project))
    }
    .await;
    let ok = result.is_ok();
    let res = finish(pending, result).await;
    if ok {
        stale.delete(&st.core.media).await;
    }
    res
}

/// The project when `user` owns it: 400 "project not found" when hidden,
/// 403 for anyone else (W4-PRJ-10).
fn owner_of<'a>(head: Option<&'a Head>, user: &str) -> ApiResult<&'a Head> {
    let head = head.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    if head.owned_by(user) { Ok(head) } else { Err(ApiError::Forbidden(NOT_OWNER_EDIT.into())) }
}

/// `DELETE dashboard/projects/{id}/`: "Project deleted successfully".
/// Members, votes, comments, links, images and skills go with it (the
/// foreign keys cascade), and so do its files.
pub async fn remove(State(st): State<ProjectsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let id = uuid_path(&id)?;
    let moderator = is_moderator(&st, &user).await?;
    let mut tx = st.core.pool.begin().await?;
    let head = if moderator { super::lock(&mut tx, id).await? } else { lock_visible(&mut tx, id, user.id()).await? };
    let head = head.ok_or_else(|| ApiError::bad("Project not found"))?;
    if !moderator && !head.owned_by(user.id()) {
        return Err(ApiError::Forbidden(NOT_OWNER_DELETE.into()));
    }
    let images: Vec<String> =
        sqlx::query_scalar("SELECT image FROM project_images WHERE project_id = ? AND image IS NOT NULL")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    let old = json!({"title": head.title, "status": head.status, "created_by": head.created_by});
    let entry = Entry {
        action: Action::ProjectDelete,
        actor_id: user.id(),
        subject_id: Some(&head.created_by),
        ig_id: None,
        entity_name: ENTITY,
        entity_id: id,
        old_data: Some(old),
        new_data: None,
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    sqlx::query("DELETE FROM projects WHERE id = ?").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Stale { logo: head.logo, images }.delete(&st.core.media).await;
    Ok(envelope::ok_message("Project deleted successfully"))
}

/// `PATCH dashboard/projects/{id}/status/`: `{Project: P}`; the owner only
/// (Django's 400 "only owner can change status").
pub async fn status(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let id = uuid_path(&id)?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let head = lock_visible(&mut tx, id, user.id()).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    if !head.owned_by(user.id()) {
        return Err(ApiError::bad("only owner can change status"));
    }
    let status = body.get("status").and_then(Value::as_str).filter(|s| STATUSES.contains(s));
    let status = status.ok_or_else(|| ApiError::bad("invalid status"))?;
    sqlx::query("UPDATE projects SET status = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(status)
        .bind(user.id())
        .bind(now_micros())
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let project = render::one(&st, &mut tx, id).await?;
    tx.commit().await?;
    Ok(envelope::ok(&json!({"Project": project})))
}

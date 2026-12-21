//! `POST achievement/create/` and `PUT achievement/update/{id}/`: JSON,
//! form or multipart bodies, with an optional `icon` file.
//!
//! An icon file must be a PNG, JPEG, GIF or WebP image by its bytes (no
//! SVG, Q11, W2-IGA-46) and is stored only once every field passed, so a
//! refused request leaves no file behind (W2-IGA-26). The unique name is
//! checked first and enforced by its key, so two creates of one name never
//! both pass. Icons stay files on this server: Django's media worker has no
//! achievement purpose yet.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Errors, multipart};
use platform::media::{MAX_PICTURE, Picture, Upload, is_image};
use platform::permission::Permission;
use platform::time::now_micros;
use serde_json::Value;
use sqlx::MySqlConnection;

use super::form::{self, Fields};
use super::locked;
use crate::AchievementsState;

/// Request body limit of the two routes: room for a 5 MB icon.
pub const BODY_LIMIT: usize = 8 * 1024 * 1024;
/// Refusal of an icon file that is not a raster image.
pub const FILE_TYPES: &str = "Invalid file type. Allowed: jpg, jpeg, png, gif, webp";
/// Refusal of an icon file over [`MAX_PICTURE`].
pub const TOO_BIG: &str = "File size exceeds 5MB limit";
/// Create's refusal of a taken name.
pub const NAME_TAKEN: &str = "Name already exists";
/// Update's field error for a taken name (DRF's `UniqueValidator`).
pub const NAME_TAKEN_FIELD: &str = "achievement with this name already exists.";

/// Why an icon file is refused.
///
/// ```
/// use achievements::achievement::write::{FILE_TYPES, refusal};
/// use platform::media::Upload;
/// let up = |b: &'static [u8]| Upload { content_type: "image/png".into(), bytes: bytes::Bytes::from_static(b) };
/// assert_eq!(refusal(&up(b"<svg onload=alert(1)>")), Some(FILE_TYPES));
/// assert_eq!(refusal(&up(b"\x89PNG\r\n\x1a\n")), None);
/// ```
pub fn refusal(upload: &Upload) -> Option<&'static str> {
    if !is_image(&upload.bytes) {
        return Some(FILE_TYPES);
    }
    (upload.bytes.len() > MAX_PICTURE).then_some(TOO_BIG)
}

/// `CustomResponse(general_message="Invalid Data", response=errors)`.
fn invalid(errors: Errors) -> ApiError {
    ApiError::BadRequest {
        message: Box::new(Message::general("Invalid Data")),
        response: Box::new(Value::Object(errors.0)),
    }
}

fn name_taken_field() -> ApiError {
    let mut e = Errors::default();
    e.add("name", NAME_TAKEN_FIELD);
    invalid(e)
}

/// Whether another achievement than `except` has `name`.
async fn taken(conn: &mut MySqlConnection, name: &str, except: &str) -> sqlx::Result<bool> {
    let found: Option<String> = sqlx::query_scalar("SELECT id FROM achievement WHERE name = ? AND id <> ? LIMIT 1")
        .bind(name)
        .bind(except)
        .fetch_optional(conn)
        .await?;
    Ok(found.is_some())
}

/// Checks the level a body names.
async fn level_known(conn: &mut MySqlConnection, level: Option<&str>) -> ApiResult<()> {
    let Some(level) = level else { return Ok(()) };
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM level WHERE id = ?").bind(level).fetch_optional(conn).await?;
    found.map(|_| ()).ok_or_else(|| ApiError::bad("Invalid level_id"))
}

/// A checked icon file, or `None` when none was sent.
fn checked(file: Option<Upload>) -> ApiResult<Option<Upload>> {
    if let Some(text) = file.as_ref().and_then(refusal) {
        return Err(ApiError::bad(text));
    }
    Ok(file)
}

/// Stores an icon file; its media path.
async fn store(st: &AchievementsState, file: &Upload) -> ApiResult<String> {
    let id = uuid::Uuid::new_v4().to_string();
    st.core.media.replace(Picture::AchievementIcon, &id, &file.bytes).await.map_err(ApiError::internal)?;
    Ok(Picture::AchievementIcon.file(&id))
}

/// Removes an icon [`store`] wrote, after the write that would use it failed.
async fn unstore(st: &AchievementsState, path: Option<&str>) {
    let id = path.and_then(|p| p.strip_prefix("achievements/icons/")).and_then(|f| f.strip_suffix(".png"));
    if let Some(id) = id {
        let _ = st.core.media.remove(Picture::AchievementIcon, id).await;
    }
}

/// Maps a duplicate-name write to `taken`.
fn on_name(e: sqlx::Error, taken: impl FnOnce() -> ApiError) -> ApiError {
    match e {
        sqlx::Error::Database(d) if d.is_unique_violation() => taken(),
        other => other.into(),
    }
}

/// `POST achievement/create/`.
pub async fn create(State(st): State<AchievementsState>, user: AuthUser, req: Request) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let (body, file) = multipart::read(req, "icon").await?;
    let missing = form::missing(&body);
    if !missing.is_empty() {
        return Err(ApiError::bad(format!("Missing required fields: {}", missing.join(", "))));
    }
    let f = form::read(&body, None).map_err(invalid)?;
    let name = f.name.clone().unwrap_or_default();
    let mut conn = st.core.pool.acquire().await?;
    if taken(&mut conn, &name, "").await? {
        return Err(ApiError::bad(NAME_TAKEN));
    }
    let level = f.level_id.clone().flatten();
    level_known(&mut conn, level.as_deref()).await?;
    let file = checked(file)?;
    let stored = match &file {
        Some(up) => Some(store(&st, up).await?),
        None => None,
    };
    let icon = stored.clone().or_else(|| f.icon.clone()).unwrap_or_default();
    let now = now_micros();
    let written = sqlx::query(
        "INSERT INTO achievement (id, name, level_id, description, icon, has_vc, tags, type, template_id, updated_by,
                                  updated_at, created_by, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&name)
    .bind(&level)
    .bind(f.description.as_deref().unwrap_or_default())
    .bind(&icon)
    .bind(f.has_vc.unwrap_or(false))
    .bind(platform::json_text::JsonText(f.tags.clone().unwrap_or_else(|| Value::Array(Vec::new()))))
    .bind(f.kind.as_deref().unwrap_or_default())
    .bind(f.template_id.clone().flatten())
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *conn)
    .await;
    if let Err(e) = written {
        unstore(&st, stored.as_deref()).await;
        return Err(on_name(e, || ApiError::bad(NAME_TAKEN)));
    }
    Ok(envelope::ok_message(format!("Achievement '{name}' created successfully!")))
}

/// `PUT achievement/update/{id}/`: the fields sent; a blank or missing
/// icon keeps the icon.
pub async fn update(
    State(st): State<AchievementsState>,
    user: AuthUser,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let (body, file) = multipart::read(req, "icon").await?;
    let mut tx = st.core.pool.begin().await?;
    let row = locked(&mut tx, &id).await?;
    if let Some(e) = body.unknown_fields(&form::EDITABLE) {
        return Err(invalid(e));
    }
    let f: Fields = form::read(&body, row.icon.as_deref()).map_err(invalid)?;
    let file = checked(file)?;
    if let Some(level) = &f.level_id {
        level_known(&mut tx, level.as_deref()).await?;
    }
    let name = f.name.unwrap_or(row.name);
    if taken(&mut tx, &name, &id).await? {
        return Err(name_taken_field());
    }
    let stored = match &file {
        Some(up) => Some(store(&st, up).await?),
        None => None,
    };
    let icon = stored.clone().or(f.icon.filter(|i| !i.is_empty())).or(row.icon);
    let written = sqlx::query(
        "UPDATE achievement SET name = ?, description = ?, icon = ?, has_vc = ?, tags = ?, type = ?, template_id = ?,
                                level_id = ?, updated_by = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(&name)
    .bind(f.description.unwrap_or(row.description))
    .bind(icon)
    .bind(f.has_vc.unwrap_or(row.has_vc))
    .bind(platform::json_text::JsonText(f.tags.unwrap_or(row.tags.0)))
    .bind(f.kind.unwrap_or(row.kind))
    .bind(f.template_id.unwrap_or(row.template_id))
    .bind(f.level_id.unwrap_or(row.level_id))
    .bind(user.id())
    .bind(now_micros())
    .bind(&id)
    .execute(&mut *tx)
    .await;
    let done = match written {
        Ok(_) => tx.commit().await.map_err(ApiError::from),
        Err(e) => Err(on_name(e, name_taken_field)),
    };
    if let Err(e) = done {
        unstore(&st, stored.as_deref()).await;
        return Err(e);
    }
    Ok(envelope::ok_message("Achievement updated successfully"))
}

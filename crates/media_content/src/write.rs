//! Create, edit and delete (`*ListCreateAPI.post`, `*DetailAPI.patch`,
//! `.delete`), for the five roles of `media_content.create`, `.edit` and `.delete`.
//!
//! - Each write is one transaction: the record, its interest group links
//!   and their list, its audit row and its announcement (W4-MED-4, H-Q6).
//! - Whether a new record is announced is decided before any write
//!   ([`crate::announce`], W4-MED-2).
//! - Posters follow [`crate::poster`]: an upload is saved before the
//!   transaction and kept or discarded after it; a URL is handed to the
//!   worker after the commit.
//! - A delete is soft: the record leaves every list and keeps its poster.

use std::collections::HashSet;

use axum::extract::Request;
use axum::response::Response;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::form::multipart::{read, read_files};
use platform::media::{Saved, Upload};
use platform::permission::Permission;
use serde_json::{Map, Value};
use sqlx::MySqlConnection;

use crate::MediaState;
use crate::announce::{self, Notice, SKIPPED_NOTE};
use crate::form::{self, Fields};
use crate::poster::{self, Poster};
use crate::rows::{self, Record};
use crate::show::Show;
use crate::store::{self, NewRecord, summary};

/// DRF's general message beside field errors.
pub const INVALID: &str = "Invalid data.";

/// The body of a write and, for Office Hours, its poster upload. A JSON
/// body that is not an object is read as no fields by Office Hours (its
/// payload merge kept none) and refused by the others, as DRF refuses it.
async fn body(show: Show, req: Request) -> ApiResult<(Body, Option<Upload>)> {
    if show != Show::OfficeHours {
        let (body, _) = read_files(req, &[]).await?;
        if let Some(e) = body.shape_errors() {
            return Err(e.into_message_error_with(INVALID));
        }
        return Ok((body, None));
    }
    let (body, upload) = read(req, "poster_thumbnail").await?;
    Ok((if body.non_object.is_some() { Body::from_json(Map::new()) } else { body }, upload))
}

/// The poster a body asks for, and the body left for the field check (an
/// upload wins over a text value).
fn poster_of(
    st: &MediaState,
    show: Show,
    body: &mut Body,
    upload: Option<&Upload>,
    current: Option<&str>,
) -> ApiResult<Poster> {
    if show != Show::OfficeHours {
        return Ok(Poster::Keep);
    }
    let poster = poster::resolve(&st.core.media, upload, body.get("poster_thumbnail"), current)?;
    if upload.is_some() {
        body.remove("poster_thumbnail");
    }
    Ok(poster)
}

/// The fields of `body`, or DRF's "Invalid data." with the field errors.
async fn fields(st: &MediaState, show: Show, body: &Body, partial: bool) -> ApiResult<Fields> {
    form::read(&st.core.pool, show, body, partial, &HashSet::new())
        .await?
        .map_err(|e| e.into_message_error_with(INVALID))
}

/// The record `id` as its show's read serializer gives it.
async fn rendered(conn: &mut MySqlConnection, st: &MediaState, show: Show, id: &str) -> ApiResult<Value> {
    let record = rows::find(conn, show, id, false).await?.ok_or_else(|| ApiError::bad(show.says("not found.")))?;
    let mut data = rows::render_all(conn, show, std::slice::from_ref(&record), &st.core.media).await?;
    Ok(data.remove(0))
}

/// Keeps a saved upload after a committed write, or removes it.
async fn settle<T>(saved: Option<Saved>, result: ApiResult<T>) -> ApiResult<T> {
    match (saved, &result) {
        (Some(file), Ok(_)) => {
            file.keep();
        }
        (Some(file), Err(_)) => file.discard().await,
        (None, _) => {}
    }
    result
}

/// `POST media-content/<show>/`: "<show> created successfully." and the record.
///
/// # Errors
/// 403 without `media_content.create`; 400 for a refused poster or field.
pub async fn create(st: MediaState, show: Show, user: AuthUser, req: Request) -> ApiResult<Response> {
    let core = &st.core;
    core.permissions.require(&user, Permission::MediaContentCreate).await?;
    let (mut body, upload) = body(show, req).await?;
    let poster = poster_of(&st, show, &mut body, upload.as_ref(), None)?;
    let fields = fields(&st, show, &body, false).await?;
    let access = core.permissions.access(&user, Permission::MediaContentAnnounce).await?;
    let announced = announce::allowed(show, &access, fields.interest_groups.as_deref().unwrap_or_default());
    let saved = poster::save(&core.media, &poster).await?;
    let record = NewRecord::new(show, fields, poster::stored(&poster, saved.as_ref(), None));
    let result = async {
        let mut tx = core.pool.begin().await?;
        store::insert(&mut tx, std::slice::from_ref(&record), user.id()).await?;
        let new = summary(show.content_type(), record.fields.title.as_deref().unwrap_or_default(), record.fields.date);
        store::audit(&mut tx, user.id(), vec![(Action::MediaContentCreate, &record.id, None, Some(new))]).await?;
        let mut out = notify::dispatch::Outbox::new(core);
        let notice = notice(&record);
        if announced && let Some(d) = notice.dispatch(user.id()) {
            out.dispatch(&mut tx, &d).await?;
        }
        let data = rendered(&mut tx, &st, show, &record.id).await?;
        out.commit(tx).await?;
        Ok(data)
    }
    .await;
    let data = settle(saved, result).await?;
    if let Some(task) = poster::task(&poster, &record.id, None) {
        core.celery.hand_off(task, "media_content poster");
    }
    let mut text = show.says("created successfully.");
    if !announced {
        text.push_str(SKIPPED_NOTE);
    }
    Ok(envelope::ok_with(&Message::general(text), &data))
}

/// What an announcement of `record` says.
pub fn notice(record: &NewRecord) -> Notice {
    Notice {
        show: record.show,
        id: record.id.clone(),
        title: record.fields.title.clone().unwrap_or_default(),
        performer: record.fields.performer.clone().flatten(),
        campus: record.fields.campus.clone(),
        links: record.link_ids(),
    }
}

/// The poster column after an edit: `None` when it stays, `Some(None)`
/// when it is cleared (the shape [`store::update`] takes).
#[allow(clippy::option_option)]
fn poster_change(poster: &Poster, saved: Option<&Saved>) -> Option<Option<String>> {
    match poster {
        Poster::Keep | Poster::Fetch(_) => None,
        Poster::Clear => Some(None),
        Poster::Upload(_) => Some(saved.map(|s| s.key().as_str().to_owned())),
    }
}

/// `PATCH media-content/<show>/<id>/`: the fields sent; "<show> updated.".
///
/// # Errors
/// 403 without `media_content.edit`; 400 for an unknown record, a refused
/// poster or field.
pub async fn patch(st: MediaState, show: Show, user: AuthUser, id: String, req: Request) -> ApiResult<Response> {
    let core = &st.core;
    core.permissions.require(&user, Permission::MediaContentEdit).await?;
    let not_found = || ApiError::bad(show.says("not found."));
    let current = rows::find(&mut *core.pool.acquire().await?, show, &id, false).await?.ok_or_else(not_found)?;
    let (mut body, upload) = body(show, req).await?;
    let poster = poster_of(&st, show, &mut body, upload.as_ref(), current.poster_thumbnail.as_deref())?;
    let fields = fields(&st, show, &body, true).await?;
    let saved = poster::save(&core.media, &poster).await?;
    let change = poster_change(&poster, saved.as_ref());
    let result: ApiResult<(Record, Value)> = async {
        let mut tx = core.pool.begin().await?;
        let before = rows::find(&mut tx, show, &id, true).await?.ok_or_else(not_found)?;
        store::update(&mut tx, &before, &fields, change.clone(), user.id()).await?;
        let after = rows::find(&mut tx, show, &id, false).await?.ok_or_else(not_found)?;
        let old = summary(show.content_type(), &before.title, Some(before.date));
        let new = summary(show.content_type(), &after.title, Some(after.date));
        store::audit(&mut tx, user.id(), vec![(Action::MediaContentUpdate, &id, Some(old), Some(new))]).await?;
        let data = rows::render_all(&mut tx, show, std::slice::from_ref(&after), &st.core.media).await?.remove(0);
        tx.commit().await?;
        Ok((before, data))
    }
    .await;
    let (before, data) = settle(saved, result).await?;
    if let Some(new) = &change {
        poster::replaced(&core.media, before.poster_thumbnail.as_deref(), new.as_deref()).await;
    }
    if let Some(task) = poster::task(&poster, &id, Some(before.poster_thumbnail.as_deref())) {
        core.celery.hand_off(task, "media_content poster");
    }
    Ok(envelope::ok_with(&Message::general(show.says("updated.")), &data))
}

/// `DELETE media-content/<show>/<id>/`: soft delete; "<show> deleted.".
///
/// # Errors
/// 403 without `media_content.delete`; 400 for an unknown record.
pub async fn remove(st: MediaState, show: Show, user: AuthUser, id: String) -> ApiResult<Response> {
    let core = &st.core;
    core.permissions.require(&user, Permission::MediaContentDelete).await?;
    let mut tx = core.pool.begin().await?;
    let before = rows::find(&mut tx, show, &id, true).await?.ok_or_else(|| ApiError::bad(show.says("not found.")))?;
    store::soft_delete(&mut tx, &before.id, user.id()).await?;
    let old = summary(show.content_type(), &before.title, Some(before.date));
    store::audit(&mut tx, user.id(), vec![(Action::MediaContentDelete, &before.id, Some(old), None)]).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(show.says("deleted.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_or_an_upload_changes_the_poster_column() {
        assert_eq!(poster_change(&Poster::Keep, None), None);
        assert_eq!(poster_change(&Poster::Fetch("https://x.example/a.png".into()), None), None);
        assert_eq!(poster_change(&Poster::Clear, None), Some(None));
        assert_eq!(poster_change(&Poster::Upload(bytes::Bytes::new()), None), Some(None));
    }

    #[test]
    fn a_notice_carries_the_records_text_and_links() {
        let fields = Fields {
            title: Some("T".into()),
            performer: Some(Some("Ann".into())),
            campus: Some("CET".into()),
            interest_groups: Some(vec!["g".into()]),
            ..Fields::default()
        };
        let record = NewRecord::new(Show::OfficeHours, fields, None);
        let n = notice(&record);
        assert_eq!((n.title.as_str(), n.performer.as_deref(), n.campus.as_deref()), ("T", Some("Ann"), Some("CET")));
        assert_eq!(n.links, record.link_ids());
        assert_eq!(n.id, record.id);
    }
}

//! `POST chapters/{id}/pages/reorder/` and `POST chapters/{id}/pages/register/`
//! (`ChapterPageReorderAPI`, `ChapterRegisterImagesAPI`), for the comic's
//! creator and editors, on chapters that are not archived.
//!
//! - A reorder names every live page once with its new number. It runs in
//!   one transaction: the pages, and any deleted page holding a wanted
//!   number, first move above every number in the chapter, then take their
//!   final numbers, so no step meets a number another row holds
//!   (W4-MUC-6, W4-MUC-7). A number that is not a whole number from 1 is
//!   refused with Django's positive-number text (W4-MUC-6).
//! - A register files up to [`MAX_REGISTER`] uploaded files as new pages
//!   after the highest number any row of the chapter holds (W4-MUC-7,
//!   W4-MUC-3), in one `INSERT`. Each key is a file the caller uploaded
//!   (W4-MUC-3).

use std::collections::HashSet;
use std::hash::BuildHasher;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::multipart::read_files;
use platform::py::to_str;
use platform::sql::{Arg, execute, query_in, rows};
use platform::time::now_micros;
use serde_json::{Value, json};

use super::chapter_or_404;
use super::numbers::{self, COLUMN_MAX};
use crate::ComicsState;
use crate::access::{CHAPTER_ARCHIVED, Chapter, Viewer};
use crate::chapters::form::Owner;
use crate::chapters::render::{self, PageRow};

/// The most pages one register files (W4-MUC-3).
pub const MAX_REGISTER: usize = 200;

/// The refusal of a longer register.
pub const TOO_MANY: &str = "Register at most 200 pages at once.";

/// The refusal of a reorder body without a list.
pub const NO_ORDERS: &str = "page_orders must be a non-empty list of page ordering objects.";

/// The refusal of an order item without both keys.
pub const BAD_ITEM: &str = "Each page order item must be an object containing both \"id\" and \"page_number\".";

/// The refusal of a number below 1 or not whole.
pub const NOT_POSITIVE: &str = "Page numbers must be positive integers starting from 1.";

/// The refusal of a register body without a list.
pub const NO_KEYS: &str = "image_keys must be a non-empty list of string paths.";

/// The refusal of a key that is not text.
pub const KEY_NOT_TEXT: &str = "File key must be a string.";

/// Reads `page_orders`: each item's id (as text) and new number, refused in
/// Django's order (shape, repeated ids, repeated numbers, numbers).
///
/// ```
/// use serde_json::json;
/// use comics::pages::order::{orders, NOT_POSITIVE};
/// let ok = orders(Some(&json!([{"id": "a", "page_number": 2}, {"id": "b", "page_number": 1}])));
/// assert_eq!(ok, Ok(vec![("a".to_owned(), 2), ("b".to_owned(), 1)]));
/// assert_eq!(orders(Some(&json!([{"id": "a", "page_number": 1.5}]))), Err(NOT_POSITIVE));
/// ```
///
/// # Errors
/// The general text of the first refusal.
pub fn orders(list: Option<&Value>) -> Result<Vec<(String, u32)>, &'static str> {
    let items = match list {
        Some(Value::Array(items)) if !items.is_empty() => items,
        _ => return Err(NO_ORDERS),
    };
    let mut pairs = Vec::with_capacity(items.len());
    for item in items {
        match (item.get("id"), item.get("page_number")) {
            (Some(id), Some(n)) if item.is_object() => pairs.push((id, n)),
            _ => return Err(BAD_ITEM),
        }
    }
    let ids: HashSet<String> = pairs.iter().map(|(id, _)| id.to_string()).collect();
    if ids.len() != pairs.len() {
        return Err("Duplicate page IDs in request.");
    }
    let numbers: HashSet<String> =
        pairs.iter().map(|(_, n)| n.as_f64().map_or_else(|| n.to_string(), |f| f.to_string())).collect();
    if numbers.len() != pairs.len() {
        return Err("Duplicate page numbers in request.");
    }
    pairs
        .into_iter()
        .map(|(id, n)| match n.as_u64() {
            Some(n) if n >= 1 && i64::try_from(n).is_ok_and(|n| n <= COLUMN_MAX) => {
                Ok((to_str(id), u32::try_from(n).unwrap_or(u32::MAX)))
            }
            _ => Err(NOT_POSITIVE),
        })
        .collect()
}

/// Checks the ordered ids against the chapter's live pages.
///
/// # Errors
/// 404 for an id that is not a live page of the chapter; 400 when a live
/// page is missing.
pub fn covers<S: BuildHasher>(wanted: &[(String, u32)], live: &HashSet<String, S>) -> ApiResult<()> {
    if let Some((id, _)) = wanted.iter().find(|(id, _)| !live.contains(id)) {
        return Err(ApiError::NotFoundText(format!("Page ID {id} does not exist in this chapter.")));
    }
    if wanted.len() == live.len() {
        Ok(())
    } else {
        Err(ApiError::bad("All active pages in the chapter must be included in the reorder request."))
    }
}

/// Reads `image_keys`: the texts of at most [`MAX_REGISTER`] keys.
///
/// ```
/// use serde_json::json;
/// use comics::pages::order::{keys, KEY_NOT_TEXT, NO_KEYS};
/// assert_eq!(keys(Some(&json!(["a.png"]))), Ok(vec!["a.png"]));
/// assert_eq!(keys(Some(&json!([]))), Err(NO_KEYS));
/// assert_eq!(keys(Some(&json!(["a.png", 3]))), Err(KEY_NOT_TEXT));
/// ```
///
/// # Errors
/// The general text of the refusal.
pub fn keys(list: Option<&Value>) -> Result<Vec<&str>, &'static str> {
    let items = match list {
        Some(Value::Array(items)) if !items.is_empty() => items,
        _ => return Err(NO_KEYS),
    };
    if items.len() > MAX_REGISTER {
        return Err(TOO_MANY);
    }
    items.iter().map(|k| k.as_str().ok_or(KEY_NOT_TEXT)).collect()
}

/// The chapter of the path, for a caller who edits its comic: Django's
/// 404, archived and permission answers.
async fn editable(st: &ComicsState, user: &AuthUser, id: &str, refusal: &str) -> ApiResult<Chapter> {
    let viewer = Viewer::of(&st.core, Some(user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let (chapter, comic) = chapter_or_404(&mut conn, id).await?;
    if chapter.is_archived() {
        return Err(ApiError::bad(CHAPTER_ARCHIVED));
    }
    if !viewer.edits(&mut conn, &comic).await? {
        return Err(ApiError::Forbidden(refusal.into()));
    }
    Ok(chapter)
}

/// `POST chapters/{id}/pages/reorder/`: "Pages reordered successfully."
/// and `{success: true}`.
///
/// # Errors
/// 404 "Chapter not found." or for an unknown page; 400 for an archived
/// chapter or a refused list; 403 for a caller who does not edit the comic.
pub async fn reorder(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    let chapter = editable(&st, &user, &id, "You do not have permission to reorder pages.").await?;
    let (body, _) = read_files(req, &[]).await?;
    let wanted = orders(body.get("page_orders")).map_err(ApiError::bad)?;
    let mut tx = st.core.pool.begin().await?;
    let live: Vec<(String,)> =
        sqlx::query_as("SELECT id FROM chapter_page WHERE chapter_id = ? AND deleted_at IS NULL FOR UPDATE")
            .bind(&chapter.id)
            .fetch_all(&mut *tx)
            .await?;
    let live: HashSet<String> = live.into_iter().map(|(id,)| id).collect();
    covers(&wanted, &live)?;
    let targets: Vec<u32> = wanted.iter().map(|(_, n)| *n).collect();
    let offset = numbers::lift(numbers::top(&mut tx, &chapter.id).await?, &targets);
    let mut args = vec![Arg::Int(i64::from(offset)), Arg::Str(chapter.id.clone())];
    args.extend(targets.iter().map(|n| Arg::Int(i64::from(*n))));
    let lift = format!(
        "UPDATE chapter_page SET page_number = page_number + ? WHERE chapter_id = ? AND (deleted_at IS NULL OR page_number \
         IN ({}))",
        platform::sql::marks(targets.len())
    );
    execute(&mut tx, lift, args).await?;
    let mut args: Vec<Arg> =
        wanted.iter().flat_map(|(id, n)| [Arg::Str(id.clone()), Arg::Int(i64::from(*n))]).collect();
    args.extend([Arg::Str(user.id().to_owned()), Arg::Time(now_micros())]);
    let set = format!(
        "UPDATE chapter_page SET page_number = CASE id {} END, updated_by = ?, updated_at = ? WHERE id IN ({{ids}})",
        vec!["WHEN ? THEN ?"; wanted.len()].join(" ")
    );
    let ids: Vec<&str> = wanted.iter().map(|(id, _)| id.as_str()).collect();
    query_in(&set, &args, &ids).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok_with(&Message::general("Pages reordered successfully."), &json!({"success": true})))
}

/// `POST chapters/{id}/pages/register/`: "Registered <n> pages
/// successfully." and the new pages.
///
/// # Errors
/// 404 "Chapter not found."; 400 for an archived chapter or a refused
/// list or key; 403 for a caller who does not edit the comic.
pub async fn register(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    let chapter = editable(&st, &user, &id, "You do not have permission to register pages in this chapter.").await?;
    let (body, _) = read_files(req, &[]).await?;
    let texts = keys(body.get("image_keys")).map_err(ApiError::bad)?;
    let owner = Owner { uploads: &st.uploads, media: &st.core.media, user_id: user.id() };
    let mut image_keys = Vec::with_capacity(texts.len());
    for text in texts {
        image_keys.push(owner.reference(text, None).await.map_err(ApiError::bad)?);
    }
    let now = now_micros();
    let mut tx = st.core.pool.begin().await?;
    let start = u64::from(numbers::top(&mut tx, &chapter.id).await?);
    let pages: Vec<PageRow> = (1..)
        .zip(image_keys)
        .map(|(i, image_key)| PageRow {
            id: uuid::Uuid::new_v4().to_string(),
            chapter_id: chapter.id.clone(),
            page_number: u32::try_from(start + i).unwrap_or(u32::MAX),
            image_key,
            created_at: now,
        })
        .collect();
    let args = pages
        .iter()
        .flat_map(|p| {
            [
                Arg::Str(p.id.clone()),
                Arg::Str(p.chapter_id.clone()),
                Arg::Int(i64::from(p.page_number)),
                Arg::Str(p.image_key.clone()),
                Arg::Str(user.id().to_owned()),
                Arg::Time(now),
                Arg::Str(user.id().to_owned()),
                Arg::Time(now),
            ]
        })
        .collect();
    let insert = format!(
        "INSERT INTO chapter_page (id, chapter_id, page_number, image_key, updated_by, updated_at, created_by, created_at) \
         VALUES {}",
        rows(pages.len(), 8)
    );
    execute(&mut tx, insert, args).await?;
    tx.commit().await?;
    let data: Vec<Value> = pages.iter().map(|p| render::page(&st.core.media, p)).collect();
    let message = format!("Registered {} pages successfully.", pages.len());
    Ok(envelope::ok_with(&Message::general(&message), &data))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn orders_refuse_in_djangos_order() {
        assert_eq!(orders(None), Err(NO_ORDERS));
        assert_eq!(orders(Some(&json!("x"))), Err(NO_ORDERS));
        assert_eq!(orders(Some(&json!([{"id": "a"}]))), Err(BAD_ITEM));
        assert_eq!(orders(Some(&json!([["id", "page_number"]]))), Err(BAD_ITEM));
        let dup_ids = json!([{"id": "a", "page_number": 0}, {"id": "a", "page_number": 0}]);
        assert_eq!(orders(Some(&dup_ids)), Err("Duplicate page IDs in request."));
        let dup_numbers = json!([{"id": "a", "page_number": 1}, {"id": "b", "page_number": 1.0}]);
        assert_eq!(orders(Some(&dup_numbers)), Err("Duplicate page numbers in request."));
        for bad in [json!(0), json!(-1), json!("2"), json!(true), json!(4_294_967_296_u64)] {
            assert_eq!(orders(Some(&json!([{"id": "a", "page_number": bad}]))), Err(NOT_POSITIVE));
        }
    }

    #[test]
    fn ids_read_as_python_text() {
        assert_eq!(orders(Some(&json!([{"id": 5, "page_number": 1}]))), Ok(vec![("5".to_owned(), 1)]));
        let distinct = json!([{"id": 5, "page_number": 1}, {"id": "5", "page_number": 2}]);
        assert_eq!(orders(Some(&distinct)).map(|v| v.len()), Ok(2));
    }

    #[test]
    fn covers_every_live_page() {
        let live = set(&["a", "b"]);
        assert!(covers(&[("a".into(), 2), ("b".into(), 1)], &live).is_ok());
        let unknown = format!("{:?}", covers(&[("z".into(), 1)], &live).unwrap_err());
        assert!(unknown.contains("Page ID z does not exist in this chapter."), "{unknown}");
        let short = format!("{:?}", covers(&[("a".into(), 1)], &live).unwrap_err());
        assert!(short.contains("must be included"), "{short}");
    }

    #[test]
    fn keys_are_capped() {
        let at_cap = Value::Array(vec![json!("k"); MAX_REGISTER]);
        assert_eq!(keys(Some(&at_cap)).map(|k| k.len()), Ok(MAX_REGISTER));
        let over = Value::Array(vec![json!("k"); MAX_REGISTER + 1]);
        assert_eq!(keys(Some(&over)), Err(TOO_MANY));
        assert_eq!(keys(None), Err(NO_KEYS));
        assert_eq!(TOO_MANY, format!("Register at most {MAX_REGISTER} pages at once."));
    }
}

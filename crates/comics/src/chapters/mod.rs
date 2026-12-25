//! Chapters (`api/muComics/chapter/`), for any login:
//!
//! | Route (`muComics/…`) | Methods | Access |
//! |---|---|---|
//! | `chapters/?comic_id=` | GET | those who see the comic (H-Q8) |
//! | `chapters/` | POST | the comic's creator and editors |
//! | `chapters/{id}/` | GET; PATCH; DELETE | who sees it; creator and editors; creator and Admins |
//! | `chapters/{id}/publish/`, `…/archive/`, `…/unarchive/` | POST | creator and Admins (H-Q5, H-Q7) |
//!
//! Pages are in [`crate::pages`], uploads in [`crate::uploads`].
//!
//! - Every lookup finds live chapters of live comics (W4-MUC-9).
//! - Numbers held by deleted chapters can be used again (W4-MUC-7); slugs
//!   follow [`crate::slug`] (W4-MUC-8).
//! - Covers are files the caller uploaded (W4-MUC-3).

pub mod form;
pub mod number;
pub mod read;
pub mod render;
pub mod steps;
pub mod store;
pub mod write;

use axum::Router;
use axum::routing::{get, post};

use crate::{ComicsState, PREFIX};

/// Django's answer for a missing chapter (404/404).
pub const CHAPTER_NOT_FOUND: &str = "Chapter not found.";

/// Django's answer for a missing comic (404/404).
pub const COMIC_NOT_FOUND: &str = "Comic not found.";

/// This module's routes.
pub(crate) fn routes() -> Router<ComicsState> {
    Router::new()
        .route(&format!("{PREFIX}/chapters/"), get(read::list).post(write::create))
        .route(&format!("{PREFIX}/chapters/{{id}}/"), get(read::one).patch(write::patch).delete(write::remove))
        .route(&format!("{PREFIX}/chapters/{{id}}/publish/"), post(steps::publish))
        .route(&format!("{PREFIX}/chapters/{{id}}/archive/"), post(steps::archive))
        .route(&format!("{PREFIX}/chapters/{{id}}/unarchive/"), post(steps::unarchive))
}

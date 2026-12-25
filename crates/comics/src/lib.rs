//! muComics (`api/muComics/`): genres, comics, contributors, chapters,
//! pages, uploads, comments and the reader.
//!
//! | Routes (`muComics/…`) | Module |
//! |---|---|
//! | `comics/genres/…` | [`genres`] |
//! | `comics/`, `comics/{id}/`, `…/publish/`, `…/archive/`, `…/unarchive/` | [`comic`] |
//! | `comics/{id}/contributors/…` | [`contributors`] |
//! | `comics/{id}/genres/…` | [`genre_links`] |
//! | `chapters/`, `chapters/{id}/…` | [`chapters`] |
//! | `chapters/{id}/pages/…`, `chapters/pages/{id}/` | [`pages`] |
//! | `chapters/upload-url/` | [`uploads`] |
//! | `comments/comic/…`, `comments/chapter/…`, `comments/{id}/` | [`comments`] |
//! | `comments/admin/…` | [`moderation`] |
//! | `reader/…` | [`reader`] |
//!
//! Who may see and change what is in [`access`] (H-Q4, H-Q5, H-Q8);
//! uploaded files and the keys that name them in [`files`] (H-Q2,
//! W4-MUC-3); slugs in [`slug`] (W4-MUC-8).

#![forbid(unsafe_code)]

pub mod access;
pub mod chapters;
pub mod comic;
pub mod comments;
pub mod contributors;
pub mod files;
pub mod genre_links;
pub mod genres;
pub mod moderation;
pub mod pages;
pub mod reader;
pub mod slug;
pub mod status;
pub mod uploads;
pub mod users;

use axum::Router;
use platform::Core;
use platform::throttle::{Limiter, Rate};

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/muComics";

/// Comments one account may post per minute (W4-MUC-4), before
/// `Settings::throttle_factor`.
pub const COMMENTS_PER_MINUTE: u32 = 10;

/// State of the muComics routes.
#[derive(Clone)]
pub struct ComicsState {
    /// Shared dependencies.
    pub core: Core,
    /// Comic files and their keys.
    pub uploads: files::Uploads,
    /// Comment writes per account (W4-MUC-4).
    pub comments: Limiter,
}

impl ComicsState {
    /// The state over `core`.
    pub fn new(core: Core) -> Self {
        let rate = Rate::per_minute(COMMENTS_PER_MINUTE).times(core.settings.throttle_factor);
        Self { uploads: files::Uploads::of(&core), comments: Limiter::new("comic_comments", rate), core }
    }
}

platform::auth_from_core!(ComicsState);

/// Every muComics route.
pub fn router(state: ComicsState) -> Router {
    Router::new()
        .merge(genres::routes())
        .merge(comic::routes())
        .merge(contributors::routes())
        .merge(genre_links::routes())
        .merge(chapters::routes())
        .merge(pages::routes())
        .merge(uploads::routes())
        .merge(comments::routes())
        .merge(moderation::routes())
        .merge(reader::routes())
        .with_state(state)
}

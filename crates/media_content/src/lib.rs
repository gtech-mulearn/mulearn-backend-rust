//! Media content (`api/dashboard/media_content/`): the four shows that
//! share the `media_content` table, and their CSV import and export.
//!
//! | Route (`dashboard/media-content/…`) | Methods | Access |
//! |---|---|---|
//! | `<show>/` | GET; POST | anyone; `media_content.create` |
//! | `<show>/{id}/` | GET; PATCH, DELETE | anyone; `media_content.edit`, `.delete` |
//! | `bulk/import/` | POST | `media_content.import` |
//! | `bulk/export/{content_type}/` | GET | `media_content.export` |
//!
//! `<show>` is `office-hours`, `salt-mango-tree`, `inspiration-station` or
//! `grab-your-superpowers` ([`Show`]). Every write action is Django's
//! five roles (Admins, Associate, IG Lead, Zonal and District Campus
//! Lead). Reads need no login and never read a token sent
//! (`PublicGetMixin`).
//!
//! - Each write is one transaction with its interest group links, audit
//!   row and announcement (W4-MED-4, H-Q6); [`write`], [`import`].
//! - Announcing follows `media_content.announce` (W4-MED-2); [`announce`].
//! - Posters are server keys or outside images fetched by the worker
//!   (W4-MED-1, W4-MED-5, W4-MED-6); [`poster`].
//! - Lists and exports have one stable order (W4-MED-9); [`read`],
//!   [`export`].

#![forbid(unsafe_code)]

pub mod announce;
pub mod csv_read;
pub mod export;
pub mod form;
pub mod import;
pub mod parse;
pub mod poster;
pub mod read;
pub mod rows;
mod show;
pub mod store;
pub mod write;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path, RawQuery, Request, State};
use axum::routing::{get, post};
use platform::Core;
use platform::auth::AuthUser;

pub use show::Show;

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/dashboard/media-content";

/// The biggest create or edit body: a poster and room for the fields.
pub const BODY_LIMIT: usize = platform::media::MAX_IMAGE + 1024 * 1024;

/// State of the media-content routes.
#[derive(Clone)]
pub struct MediaState {
    /// Shared dependencies.
    pub core: Core,
}

impl MediaState {
    /// The state over `core`.
    pub fn new(core: Core) -> Self {
        Self { core }
    }
}

platform::auth_from_core!(MediaState);

/// The five routes of one show.
fn show_routes(show: Show) -> Router<MediaState> {
    let list = format!("{PREFIX}/{}/", show.slug());
    let one = format!("{PREFIX}/{}/{{id}}/", show.slug());
    Router::new()
        .route(
            &list,
            get(move |State(st): State<MediaState>, RawQuery(raw): RawQuery| read::list(st, show, raw)).post(
                move |State(st): State<MediaState>, user: AuthUser, req: Request| write::create(st, show, user, req),
            ),
        )
        .route(
            &one,
            get(move |State(st): State<MediaState>, Path(id): Path<String>| read::one(st, show, id))
                .patch(move |State(st): State<MediaState>, user: AuthUser, Path(id): Path<String>, req: Request| {
                    write::patch(st, show, user, id, req)
                })
                .delete(move |State(st): State<MediaState>, user: AuthUser, Path(id): Path<String>| {
                    write::remove(st, show, user, id)
                }),
        )
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
}

/// Every media-content route.
pub fn router(state: MediaState) -> Router {
    let bulk = Router::new()
        .route(
            &format!("{PREFIX}/bulk/import/"),
            post(|State(st): State<MediaState>, user: AuthUser, req: Request| import::import(st, user, req))
                .layer(DefaultBodyLimit::max(import::BODY_LIMIT)),
        )
        .route(
            &format!("{PREFIX}/bulk/export/{{content_type}}/"),
            get(|State(st): State<MediaState>, user: AuthUser, Path(ct): Path<String>| export::export(st, user, ct)),
        );
    Show::ALL.into_iter().fold(bulk, |r, show| r.merge(show_routes(show))).with_state(state)
}

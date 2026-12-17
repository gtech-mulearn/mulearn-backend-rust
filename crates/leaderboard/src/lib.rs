//! Leaderboard routes (`/api/v1/leaderboard/...`), all public.
//!
//! | Route | Source |
//! |---|---|
//! | `students/`, `students-monthly/` | in-memory ranked snapshot ([`snapshot`]) |
//! | `college/`, `college-monthly/` | in-memory ranked snapshot |
//! | `wadhwani-college/`, `wadhwani-zonal/` | SQL, cached 15 min, single flight ([`wadhwani`]) |
//! | `ig-mentor/{id}/`, `campus-mentor/{id}/`, `company-mentor/{id}/` | SQL, cached 60 s per board, single flight ([`mentor`]) |
//!
//! The default (top 20) responses are serialized once per snapshot and
//! served as bytes.
//!
//! Without `pageIndex`, `perPage` or `search` the student and college routes
//! return the top 20; with any of them, `{data, pagination}` with full-board ranks.
#![forbid(unsafe_code)]

pub mod boards;
pub mod haystack;
pub mod mentor;
pub mod peers;
pub mod refresh;
pub mod repo;
pub mod snapshot;
pub mod wadhwani;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{FromRef, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use bytes::Bytes;
use moka::future::Cache;
use platform::pagination::PageQuery;
use platform::{ApiError, ApiResult, Core, envelope};

use crate::refresh::Boards;

/// A cached mentor board: the serialized response, or the scope was not found.
#[derive(Clone, Debug)]
pub enum MentorBody {
    /// Envelope bytes of the board.
    Board(Bytes),
    /// The IG, campus or company does not exist.
    Missing(&'static str),
}

/// State of the leaderboard routes.
#[derive(Clone)]
pub struct LeaderboardState {
    /// Shared dependencies.
    pub core: Core,
    /// Ranked snapshots.
    pub boards: Arc<Boards>,
    /// Serialized Wadhwani responses (15 min).
    pub wadhwani: Cache<&'static str, Bytes>,
    /// Mentor boards by scope and id (60 s).
    pub mentors: Cache<(mentor::Scope, Box<str>), MentorBody>,
}

impl FromRef<LeaderboardState> for platform::auth::AuthService {
    fn from_ref(s: &LeaderboardState) -> Self {
        s.core.auth.clone()
    }
}

impl LeaderboardState {
    /// Starts the snapshot refresher.
    pub fn new(core: Core) -> Self {
        let boards = Boards::start(core.pool.clone(), core.media.clone(), core.settings.board_refresh);
        Self::with_boards(core, boards)
    }

    /// State around an existing snapshot holder.
    pub fn with_boards(core: Core, boards: Arc<Boards>) -> Self {
        let wadhwani = Cache::builder().max_capacity(4).time_to_live(Duration::from_mins(15)).build();
        let mentors = Cache::builder().max_capacity(4096).time_to_live(Duration::from_mins(1)).build();
        Self { core, boards, wadhwani, mentors }
    }
}

/// `/api/v1/leaderboard` routes.
pub fn router(state: LeaderboardState) -> Router {
    Router::new()
        .route("/api/v1/leaderboard/students/", get(students))
        .route("/api/v1/leaderboard/students-monthly/", get(students_monthly))
        .route("/api/v1/leaderboard/college/", get(colleges))
        .route("/api/v1/leaderboard/college-monthly/", get(colleges_monthly))
        .route("/api/v1/leaderboard/wadhwani-college/", get(wadhwani_colleges))
        .route("/api/v1/leaderboard/wadhwani-zonal/", get(wadhwani_zones))
        .route("/api/v1/leaderboard/ig-mentor/{id}/", get(ig_mentors))
        .route("/api/v1/leaderboard/campus-mentor/{id}/", get(campus_mentors))
        .route("/api/v1/leaderboard/company-mentor/{id}/", get(company_mentors))
        .with_state(state)
}

fn prepared(bytes: &Bytes) -> Response {
    envelope::json_bytes(StatusCode::OK, bytes.clone())
}

async fn students(State(s): State<LeaderboardState>, RawQuery(q): RawQuery) -> ApiResult {
    let snap = s.boards.get().await?;
    let q = PageQuery::parse(q.as_deref());
    Ok(if q.requested {
        envelope::ok(&boards::students_page(&snap, &snap.students, &q, &s.core.media))
    } else {
        prepared(&snap.top.students)
    })
}

async fn students_monthly(State(s): State<LeaderboardState>, RawQuery(q): RawQuery) -> ApiResult {
    let snap = s.boards.get().await?;
    let q = PageQuery::parse(q.as_deref());
    Ok(if q.requested {
        envelope::ok(&boards::students_page(&snap, &snap.students_monthly, &q, &s.core.media))
    } else {
        prepared(&snap.top.students_monthly)
    })
}

async fn colleges(State(s): State<LeaderboardState>, RawQuery(q): RawQuery) -> ApiResult {
    let snap = s.boards.get().await?;
    let q = PageQuery::parse(q.as_deref());
    Ok(if q.requested {
        envelope::ok(&boards::colleges_page(&snap.colleges, &q, false))
    } else {
        prepared(&snap.top.colleges)
    })
}

async fn colleges_monthly(State(s): State<LeaderboardState>, RawQuery(q): RawQuery) -> ApiResult {
    let snap = s.boards.get().await?;
    let q = PageQuery::parse(q.as_deref());
    Ok(if q.requested {
        envelope::ok(&boards::colleges_page(&snap.colleges_monthly, &q, true))
    } else {
        prepared(&snap.top.colleges_monthly)
    })
}

async fn cached_wadhwani(s: &LeaderboardState, key: &'static str) -> ApiResult {
    let pool = s.core.pool.clone();
    let bytes = s
        .wadhwani
        .try_get_with(key, async move {
            let bytes = if key == "college" {
                envelope::success_bytes(&wadhwani::colleges(&pool).await?)
            } else {
                envelope::success_bytes(&wadhwani::zones(&pool).await?)
            };
            bytes.map_err(anyhow::Error::from)
        })
        .await
        .map_err(|e| ApiError::internal(anyhow::anyhow!("wadhwani board: {e}")))?;
    Ok(envelope::json_bytes(StatusCode::OK, bytes))
}

async fn wadhwani_colleges(State(s): State<LeaderboardState>) -> ApiResult {
    cached_wadhwani(&s, "college").await
}

async fn wadhwani_zones(State(s): State<LeaderboardState>) -> ApiResult {
    cached_wadhwani(&s, "zonal").await
}

async fn mentor_board(s: &LeaderboardState, scope: mentor::Scope, id: &str) -> ApiResult<Response> {
    let (pool, media, owned) = (s.core.pool.clone(), s.core.media.clone(), id.to_owned());
    let body = s
        .mentors
        .try_get_with((scope, id.into()), async move {
            Ok::<_, anyhow::Error>(match mentor::board(&pool, &media, scope, &owned).await? {
                Some(rows) => MentorBody::Board(envelope::success_bytes(&rows)?),
                None => MentorBody::Missing(scope.missing()),
            })
        })
        .await
        .map_err(|e| ApiError::internal(anyhow::anyhow!("mentor board: {e}")))?;
    match body {
        MentorBody::Board(bytes) => Ok(prepared(&bytes)),
        MentorBody::Missing(text) => Err(ApiError::bad(text)),
    }
}

async fn ig_mentors(State(s): State<LeaderboardState>, Path(id): Path<String>) -> ApiResult {
    mentor_board(&s, mentor::Scope::Ig, &id).await
}

async fn campus_mentors(State(s): State<LeaderboardState>, Path(id): Path<String>) -> ApiResult {
    mentor_board(&s, mentor::Scope::Campus, &id).await
}

async fn company_mentors(State(s): State<LeaderboardState>, Path(id): Path<String>) -> ApiResult {
    mentor_board(&s, mentor::Scope::Company, &id).await
}

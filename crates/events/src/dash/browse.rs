//! `GET dashboard/events/`, `featured/` and `is-featured/`
//! (`EventListAPI`, `EventFeaturedAPI`, `public_views.py`), and the list
//! page every dashboard list shares ([`Lister`]).
//!
//! The lists show active events the caller may see. Filters: `event_type`,
//! `ig_id`, `campus_id`, `cluster`, `is_featured`, `start_date`, `end_date`
//! (a bad date is ignored: W4-EVT-1, Django answered 500), `tags`, and
//! `eligible_only=true` (events the caller's karma opens). The search box
//! covers title, description and city, and on the main list also the
//! organiser's name (`mulearn` for μLearn's own). Without `sortBy` the main
//! list shows events of the caller's college first (their newest verified
//! College link, W4-EVT-11: Django took any link), then by start time;
//! otherwise by id (Django left them unordered, which MySQL reads by key).
//!
//! A row's online link is shown only to a viewer who can register: a karma
//! gate they meet.

use std::collections::HashSet;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::Utc;
use platform::Core;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult, Message};
use platform::ig_media;
use platform::paged::{List, Page};
use platform::pagination::query_last;
use platform::sql::{Arg, Where};
use serde_json::json;

use super::{interested_in, people};
use crate::EventsState;
use crate::filters;
use crate::public::SORT;
use crate::rows::{ACTIVE, EventRow, FROM, SELECT, list_item_for};
use crate::visibility::{self, Viewer};

/// Who reads a list, for the rows' links and interest marks.
#[derive(Debug, Clone)]
pub struct Lister<'a> {
    /// The caller.
    pub user_id: &'a str,
    /// Their wallet karma.
    pub karma: i64,
    /// Every row's links shown (a manager's or an Admin's list).
    pub all_links: bool,
}

impl Lister<'_> {
    /// Whether this viewer sees the row's online link.
    ///
    /// ```
    /// use events::dash::browse::Lister;
    /// let l = Lister { user_id: "u", karma: 10, all_links: false };
    /// assert!(l.shows_link(None, "published") && l.shows_link(Some(10), "ongoing"));
    /// assert!(!l.shows_link(Some(11), "published") && !l.shows_link(None, "pending_approval"));
    /// assert!(Lister { all_links: true, ..l }.shows_link(Some(99), "draft"));
    /// ```
    pub fn shows_link(&self, min_karma: Option<u64>, status: &str) -> bool {
        let gate = i64::try_from(min_karma.unwrap_or(0)).unwrap_or(i64::MAX);
        self.all_links || (matches!(status, "published" | "ongoing") && self.karma >= gate)
    }

    /// The paged envelope of `page`: list items with interest marks and the
    /// viewer's links, images of the organising IGs loaded at once.
    ///
    /// # Errors
    /// A failed query.
    pub async fn respond(&self, core: &Core, page: &Page<EventRow>, message: Option<&str>) -> ApiResult<Response> {
        let ids: Vec<&str> = page.rows.iter().map(|e| e.id.as_str()).collect();
        let marked: HashSet<String> = interested_in(&core.pool, self.user_id, &ids).await?;
        let igs: Vec<&str> = page.rows.iter().filter_map(EventRow::shown_organiser_ig).collect();
        let images = ig_media::load(&core.pool, &core.media, &igs).await?;
        let data: Vec<_> = page
            .rows
            .iter()
            .map(|e| {
                let mark = if marked.contains(&e.id) { "interested" } else { "none" };
                list_item_for(e, &core.media, &images, self.shows_link(e.min_karma, &e.status), Some(mark))
            })
            .collect();
        let body = json!({ "data": data, "pagination": page.pagination });
        Ok(match message {
            Some(text) => envelope::ok_with(&Message::general(text), &body),
            None => envelope::ok(&body),
        })
    }
}

/// The organiser-name search of the main and manage lists.
pub const ORGANISER_SEARCH: [&str; 6] = [
    "e.title",
    "e.description",
    "e.venue_city",
    "oorg.title",
    "oig.name",
    "IF(e.organiser_type = 'admin', 'mulearn', '')",
];

/// The default order with the caller's college first, when its id is a
/// plain key (it is put in the SQL text).
///
/// ```
/// use events::dash::browse::college_first;
/// assert_eq!(college_first("c-1").as_deref(), Some("(e.organiser_org_id <=> 'c-1') DESC, e.start_datetime, e.id"));
/// assert_eq!(college_first("c'1"), None);
/// ```
pub fn college_first(college: &str) -> Option<String> {
    college
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-')
        .then(|| format!("(e.organiser_org_id <=> '{college}') DESC, e.start_datetime, e.id"))
}

/// The active-list page of a viewer: lifecycle, visibility, the dashboard
/// filters and the caller's karma gate.
async fn page(st: &EventsState, user: &AuthUser, raw: Option<&str>, featured_only: bool) -> ApiResult<Response> {
    let core = &st.core;
    let mut conn = core.pool.acquire().await?;
    let viewer = Viewer::user(&mut *conn, user.id()).await?;
    let karma = people::karma(&mut conn, user.id()).await?;
    let college = if featured_only { None } else { users::org_verify::campus_college(&mut conn, user.id()).await? };
    drop(conn);
    let mut w = Where::default();
    w.and(ACTIVE, [Arg::Time(Utc::now().naive_utc())]);
    visibility::condition(&viewer, &mut w);
    filters::dashboard(raw, featured_only, &mut w);
    if query_last(raw, "eligible_only").as_deref() == Some("true") {
        w.and("(e.min_karma IS NULL OR e.min_karma <= ?)", [Arg::Int(karma)]);
    }
    let search = query_last(raw, "search").filter(|s| !s.is_empty());
    let columns: &[&str] = if featured_only { &ORGANISER_SEARCH[..3] } else { &ORGANISER_SEARCH };
    w.search(columns, search.as_deref());
    let order = college.as_deref().and_then(college_first);
    let select = format!("{SELECT} {FROM}");
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SORT,
        tiebreak: "e.id",
        default_order: order.as_deref().unwrap_or("e.id"),
    };
    let rows = list.fetch::<EventRow>(&core.pool, raw, &w.sql(), w.args()).await?;
    let lister = Lister { user_id: user.id(), karma, all_links: false };
    lister.respond(core, &rows, featured_only.then_some("Featured events retrieved.")).await
}

/// `GET dashboard/events/`.
pub async fn list(State(st): State<EventsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    page(&st, &user, raw.as_deref(), false).await
}

/// `GET dashboard/events/featured/` and `is-featured/`.
pub async fn featured(State(st): State<EventsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    page(&st, &user, raw.as_deref(), true).await
}

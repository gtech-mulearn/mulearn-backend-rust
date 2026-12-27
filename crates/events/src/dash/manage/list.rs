//! `GET dashboard/events/manage/`: the events the caller manages, or a
//! review queue (`ManageEventListCreateAPI.get`).
//!
//! - **`event.view_any`** (Admins) sees every event that is not a draft,
//!   and the drafts it manages (W4-EVT-5).
//! - **Others** see the events they manage.
//! - `status=pending_mentor_approval`, for a mentor: the events of that
//!   status they may approve (campus IG events of their campus-mentor
//!   campuses, global IG events of the IGs they mentor while they hold an
//!   IG grant).
//! - `status=pending_campus_approval`, for a Campus, Zonal or District
//!   Campus Lead: the events of that status scoped to a campus they hold a
//!   verified, non-alumni link to.
//! - Any other `status` narrows the list.
//!
//! Search covers title, city, organiser campus or company, organiser IG and
//! `mulearn` for μLearn's events; `sortBy` takes `created_at` and
//! `start_datetime`, otherwise the rows come by id.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::List;
use platform::pagination::{SortMap, query_last};
use platform::permission::Permission;
use platform::permission::{RoleSet, role};
use platform::sql::{Arg, Where};
use sqlx::MySqlConnection;

use crate::EventsState;
use crate::dash::access::{MANAGES, Scopes, manage_args, mentored_igs};
use crate::dash::browse::Lister;
use crate::dash::organizer::{MENTOR, holds};
use crate::dash::people;
use crate::dash::status::{PENDING_CAMPUS, PENDING_MENTOR};
use crate::rows::{EventRow, FROM, SELECT};

/// `sort_fields`.
const SORT: SortMap = SortMap(&[("created_at", &["e.created_at"]), ("start_datetime", &["e.start_datetime"])]);

/// `search_fields`.
const SEARCH: [&str; 5] =
    ["e.title", "e.venue_city", "oorg.title", "oig.name", "IF(e.organiser_type = 'admin', 'mulearn', '')"];

/// Adds `column IN (ids)` as one alternative of `terms`.
fn any_of(terms: &mut Vec<String>, args: &mut Vec<Arg>, term: &str, column: &str, ids: Vec<String>) {
    if !ids.is_empty() {
        terms.push(format!("({term} AND {column} IN ({}))", platform::sql::marks(ids.len())));
        args.extend(ids.into_iter().map(Arg::Str));
    }
}

/// The mentor queue: pending mentor events the caller may approve.
async fn mentor_queue(conn: &mut MySqlConnection, user_id: &str, w: &mut Where) -> sqlx::Result<()> {
    let scopes = Scopes::of(conn, user_id).await?;
    let (mut terms, mut args) = (Vec::new(), Vec::new());
    let campuses = scopes.ids("CAMPUS_MENTOR").into_iter().map(str::to_owned).collect();
    any_of(&mut terms, &mut args, "e.organiser_type = 'campus_ig'", "e.scope_org_id", campuses);
    if scopes.any("IG_MENTOR") {
        let igs = mentored_igs(conn, user_id).await?;
        any_of(&mut terms, &mut args, "e.organiser_type = 'global_ig'", "e.organiser_ig_id", igs);
    }
    w.and("e.status = ?", [Arg::Str(PENDING_MENTOR.into())]);
    if terms.is_empty() {
        w.and("FALSE", []);
    } else {
        w.and(format!("({})", terms.join(" OR ")), args);
    }
    Ok(())
}

/// The scope of the list for this caller and `status`, and whether it is
/// a review queue (whose rows' links follow the list rule). `any`
/// (`event.view_any`) sees every event but others' drafts.
async fn scope(
    conn: &mut MySqlConnection,
    user_id: &str,
    (roles, any): (&RoleSet, bool),
    status: Option<&str>,
) -> sqlx::Result<(Where, bool)> {
    let mut w = Where::default();
    if any {
        let mut args = vec![Arg::Str("draft".into())];
        args.extend(manage_args(user_id));
        w.and(format!("(e.status <> ? OR {MANAGES})"), args);
        if let Some(s) = status {
            w.and("e.status = ?", [Arg::Str(s.to_owned())]);
        }
        return Ok((w, false));
    }
    let campus_lead =
        [role::CAMPUS_LEAD, role::ZONAL_CAMPUS_LEAD, role::DISTRICT_CAMPUS_LEAD].iter().any(|t| holds(roles, t));
    let queue = match status {
        Some(PENDING_MENTOR) if holds(roles, MENTOR) => {
            mentor_queue(conn, user_id, &mut w).await?;
            true
        }
        Some(PENDING_CAMPUS) if campus_lead => {
            w.and("e.status = ?", [Arg::Str(PENDING_CAMPUS.into())]);
            w.and(
                "e.scope_org_id IN (SELECT l.org_id FROM user_organization_link l WHERE l.user_id = ? AND l.verified = 1
                                    AND (l.is_alumni = 0 OR l.is_alumni IS NULL))",
                [Arg::Str(user_id.to_owned())],
            );
            true
        }
        other => {
            w.and(MANAGES, manage_args(user_id));
            if let Some(s) = other {
                w.and("e.status = ?", [Arg::Str(s.to_owned())]);
            }
            false
        }
    };
    Ok((w, queue))
}

/// `GET dashboard/events/manage/`.
pub async fn list(State(st): State<EventsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let core = &st.core;
    let raw = raw.as_deref();
    let roles = core.permissions.roles(user.id()).await?;
    let status = query_last(raw, "status").filter(|s| !s.is_empty());
    let mut conn = core.pool.acquire().await?;
    let any = core.permissions.everywhere(&user, Permission::EventViewAny).await?;
    let (mut w, queue) = scope(&mut conn, user.id(), (&roles, any), status.as_deref()).await?;
    let karma = people::karma(&mut conn, user.id()).await?;
    drop(conn);
    let search = query_last(raw, "search").filter(|s| !s.is_empty());
    w.search(&SEARCH, search.as_deref());
    let select = format!("{SELECT} {FROM}");
    let list = List { count_from: FROM, select: &select, sort: SORT, tiebreak: "e.id", default_order: "e.id" };
    let page = list.fetch::<EventRow>(&core.pool, raw, &w.sql(), w.args()).await?;
    Lister { user_id: user.id(), karma, all_links: !queue }.respond(core, &page, None).await
}

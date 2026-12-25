//! μLearn interns (wave 4b): the membership service, the intern
//! self-service routes under `/api/v1/dashboard/intern/` (part 1: Django
//! `api/dashboard/intern/` `timesheet`, `monthly_review`, `overview`,
//! `leaderboard`, `tasks`, `leave`, `team` and `minutes`) and the
//! management routes under `/api/v1/dashboard/manage-interns/` (part 2,
//! [`manage`]: interns, teams, tasks, leave, reviews and missing reports).
//!
//! [`membership`] is the one writer of Intern and Intern Lead links; the
//! manage routes and the roles routes call it. Methods a path does not
//! serve answer the platform's 405 envelope. Part 1's ten always failed on
//! Django: seven with a 500 (W4-INT-11) and three with a 400 (W4-INT-12);
//! part 2 adds nine more of the same kinds.

#![forbid(unsafe_code)]

pub mod access;
pub mod board;
pub mod form;
pub mod karma;
pub mod leave;
pub mod manage;
pub mod member;
pub mod membership;
pub mod minutes;
pub mod model;
pub mod overview;
pub mod refs;
pub mod reviews;
pub mod sheet;
pub mod tasks;
pub mod team;
pub mod timesheets;

use axum::Router;
use axum::routing::{get, patch};
use chrono::{NaiveDate, NaiveDateTime};
use platform::Core;

/// State of the intern routes.
#[derive(Clone)]
pub struct InternsState {
    /// Shared dependencies.
    pub core: Core,
    /// A fixed clock for tests; `None` reads the system clock.
    fixed: Option<NaiveDateTime>,
}

platform::auth_from_core!(InternsState);

impl InternsState {
    /// The state over `core`, on the system clock.
    pub fn new(core: Core) -> Self {
        Self { core, fixed: None }
    }

    /// The state over `core` with the clock stopped at `now` (UTC), for tests
    /// of date windows.
    pub fn at(core: Core, now: NaiveDateTime) -> Self {
        Self { core, fixed: Some(now) }
    }

    /// The time now (UTC, to the microsecond).
    pub fn now(&self) -> NaiveDateTime {
        self.fixed.unwrap_or_else(platform::time::now_micros)
    }

    /// Today in India (`DateTimeUtils.get_ist_today`).
    pub fn ist_today(&self) -> NaiveDate {
        platform::time::ist_date(self.now())
    }

    /// Today in UTC (`timezone.now().date()`), where Django uses it (W4-INT-17).
    pub fn utc_today(&self) -> NaiveDate {
        self.now().date()
    }
}

/// Every route of the crate, the manage routes included.
pub fn router(state: InternsState) -> Router {
    const I: &str = "/api/v1/dashboard/intern";
    let p = |path: &str| format!("{I}/{path}");
    Router::new()
        .route(&p("timesheets/"), get(timesheets::list).post(timesheets::write::create))
        .route(&p("timesheets/prefill/"), get(timesheets::prefill))
        .route(&p("timesheets/today/"), get(timesheets::today))
        .route(&p("timesheets/history/"), get(timesheets::list))
        .route(&p("timesheets/{id}/"), get(timesheets::one).patch(timesheets::write::edit))
        .route(&p("monthly-reviews/"), get(reviews::list).post(reviews::write::submit))
        .route(&p("monthly-reviews/prefill/"), get(reviews::prefill))
        .route(&p("monthly-reviews/current/"), get(reviews::current))
        .route(&p("monthly-reviews/history/"), get(reviews::list))
        .route(&p("monthly-reviews/{id}/"), get(reviews::one).patch(reviews::write::edit))
        .route(&p("overview/status/"), get(overview::status))
        .route(&p("overview/activity/"), get(overview::activity))
        .route(&p("overview/leaderboard/top/"), get(overview::top))
        .route(&p("leaderboard/"), get(board::leaderboard))
        .route(&p("leaderboard/me/"), get(board::me))
        .route(&p("tasks/mine/"), get(tasks::mine))
        .route(&p("tasks/{id}/"), patch(tasks::submit))
        .route(&p("tasks/{id}/submit/"), patch(tasks::submit))
        .route(&p("tasks/{id}/detail/"), get(tasks::detail))
        .route(&p("leave/"), get(leave::list).post(leave::write::create))
        .route(&p("leave/history/"), get(leave::list))
        .route(&p("leave/balance/"), get(leave::balance))
        .route(&p("leave/{id}/"), get(leave::one).patch(leave::cancel))
        .route(&p("leave/{id}/cancel/"), get(leave::one).patch(leave::cancel))
        .route(&p("team/members/"), get(team::members))
        .route(&p("teams/"), get(team::teams))
        .route(&p("minutes/"), get(minutes::list).post(minutes::create))
        .route(&p("minutes/{id}/"), get(minutes::one).put(minutes::update).delete(minutes::delete))
        .merge(manage::routes())
        .with_state(state)
}

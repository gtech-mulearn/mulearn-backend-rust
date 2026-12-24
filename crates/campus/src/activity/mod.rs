//! What happens on the caller's campus, for its staff ([`crate::staff::read`]): interest groups and learning circles
//! with their members (`api/dashboard/campus/ig_views.py`, `lc_views.py`), events (`events_views.py`) and two
//! charts (`analytics_views.py`), under `/api/v1/dashboard/campus/`.
//!
//! | Route | Methods | Django view | Module |
//! |---|---|---|---|
//! | `igs/` | GET | `CampusIGsAPI` | [`igs`] |
//! | `igs/<ig_id>/members/` | GET | `CampusIGMembersAPI` | [`igs`] |
//! | `learning-circles/` | GET | `CampusLearningCirclesAPI` | [`circles`] |
//! | `learning-circles/<circle_id>/members/` | GET | `CampusLCMembersAPI` | [`circles`] |
//! | `events/` | GET | `CampusEventsAPI` | [`events`] |
//! | `events/distribution/` | GET | `CampusEventDistributionAPI` | [`events`] |
//! | `analytics/karma-trend/` | GET | `CampusKarmaTrendAPI` | [`analytics`] |
//! | `analytics/growth/` | GET | `CampusGrowthAPI` | [`analytics`] |
//!
//! The lists are Django's pages (`pageIndex`, `perPage`, `search`, `sortBy`) with an id tiebreak; a member
//! list shows each person once ([`people`]), whatever links they hold (W3-CMP-9).

pub mod analytics;
pub mod circles;
pub mod events;
pub mod igs;

use axum::Router;
use axum::response::Response;
use axum::routing::get;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::Where;
use serde::Serialize;
use sqlx::{FromRow, MySqlPool};

use crate::CampusState;
use crate::staff::prefix;

/// `igs/`.
pub const IGS_PATH: &str = concat!(prefix!(), "igs/");
/// `igs/<ig_id>/members/`.
pub const IG_MEMBERS_PATH: &str = concat!(prefix!(), "igs/{ig_id}/members/");
/// `learning-circles/`.
pub const CIRCLES_PATH: &str = concat!(prefix!(), "learning-circles/");
/// `learning-circles/<circle_id>/members/`.
pub const CIRCLE_MEMBERS_PATH: &str = concat!(prefix!(), "learning-circles/{circle_id}/members/");
/// `events/`.
pub const EVENTS_PATH: &str = concat!(prefix!(), "events/");
/// `events/distribution/`.
pub const DISTRIBUTION_PATH: &str = concat!(prefix!(), "events/distribution/");
/// `analytics/karma-trend/`.
pub const KARMA_TREND_PATH: &str = concat!(prefix!(), "analytics/karma-trend/");
/// `analytics/growth/`.
pub const GROWTH_PATH: &str = concat!(prefix!(), "analytics/growth/");

/// The activity routes (GET only).
pub fn router() -> Router<CampusState> {
    Router::new()
        .route(IGS_PATH, get(igs::list))
        .route(IG_MEMBERS_PATH, get(igs::members))
        .route(CIRCLES_PATH, get(circles::list))
        .route(CIRCLE_MEMBERS_PATH, get(circles::members))
        .route(EVENTS_PATH, get(events::list))
        .route(DISTRIBUTION_PATH, get(events::distribution))
        .route(KARMA_TREND_PATH, get(analytics::karma_trend))
        .route(GROWTH_PATH, get(analytics::growth))
}

/// One member of a group or a circle (`CampusIGMemberSerializer`, `CampusLCMemberSerializer`): karma 0
/// without a wallet, the level's name or null.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, FromRow)]
pub struct Person {
    /// `user.id`.
    pub user_id: String,
    /// Full name.
    pub full_name: String,
    /// μID.
    pub muid: String,
    /// Wallet karma.
    pub karma: i64,
    /// Level name.
    pub level: Option<String>,
}

/// The member list over `user u`: Django's sort map, the user id as tiebreak and default order.
pub const PEOPLE: List<'static> = List {
    count_from: "FROM `user` u",
    select:
        "SELECT u.id AS user_id, u.full_name, u.muid, CAST(COALESCE(w.karma, 0) AS SIGNED) AS karma, lv.name AS level
               FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id
               LEFT JOIN user_lvl_link ul ON ul.user_id = u.id LEFT JOIN level lv ON lv.id = ul.level_id",
    sort: SortMap(&[("full_name", &["u.full_name"]), ("karma", &["w.karma"])]),
    tiebreak: "u.id",
    default_order: "u.id",
};

/// The page `raw` asks for of the users matching `w` (a term over `user u`), searched by name and μID.
///
/// # Errors
/// A failed query.
pub async fn people(pool: &MySqlPool, raw: Option<&str>, mut w: Where) -> sqlx::Result<Response> {
    w.search(&["u.full_name", "u.muid"], PageQuery::parse(raw).search.as_deref());
    let page = PEOPLE.fetch::<Person>(pool, raw, &w.sql(), w.args()).await?;
    Ok(paged::respond(&page.rows, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_route_is_under_the_campus_prefix() {
        let paths = [
            IGS_PATH,
            IG_MEMBERS_PATH,
            CIRCLES_PATH,
            CIRCLE_MEMBERS_PATH,
            EVENTS_PATH,
            DISTRIBUTION_PATH,
            KARMA_TREND_PATH,
            GROWTH_PATH,
        ];
        for path in paths {
            assert!(path.starts_with("/api/v1/dashboard/campus/") && path.ends_with('/'), "{path}");
        }
    }

    #[test]
    fn people_sort_by_name_or_karma_then_id() {
        assert_eq!(PEOPLE.order(Some("sortBy=-karma")), "w.karma DESC, u.id ASC");
        assert_eq!(PEOPLE.order(Some("sortBy=full_name")), "u.full_name ASC, u.id ASC");
        assert_eq!(PEOPLE.order(None), "u.id");
    }
}

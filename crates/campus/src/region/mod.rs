//! The zonal and district dashboards (`api/dashboard/zonal/`, `api/dashboard/district/`): one
//! implementation for both, parameterised by [`Kind`], with seven read-only routes mounted under each prefix.
//!
//! | Route (`dashboard/zonal/…` / `dashboard/district/…`) | Module |
//! |---|---|
//! | `zonal-details/` / `district-details/` | [`details`] |
//! | `top-districts/` / `top-campus/` | [`top`] |
//! | `student-level/` | [`levels`] |
//! | `student-details/`, `student-details/csv/` | [`students`] |
//! | `college-details/`, `college-details/csv/` | [`colleges`] |
//!
//! Every route is GET only. Order of checks, as in Django: the token (403, `statusCode` 1000), the role
//! (403, [`Kind::permission`]), then the caller's region (400 [`NO_COLLEGE`]). The region is the zone or
//! district of the caller's newest verified College link ([`crate::scope::home`], W3-ZD-12).

pub mod colleges;
pub mod details;
pub mod levels;
pub mod students;
pub mod top;

use axum::Router;
use axum::extract::{RawQuery, State};
use axum::routing::get;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::permission::Permission;
use platform::throttle::{Limiter, Rate};

use crate::CampusState;
use crate::scope::totals::Group;
use crate::scope::{self, Home, Scope};

/// Django's 400 for a caller without a (verified) college.
pub const NO_COLLEGE: &str = "No college organization linked to this user.";

/// CSV downloads per user, the four export routes together (W3-ZD-13).
pub const EXPORTS: Rate = Rate::per_hour(20);

/// The export limiter at `factor` times [`EXPORTS`].
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("region_export", EXPORTS.times(factor))
}

/// Which dashboard: a zone's or a district's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// `dashboard/zonal/`, for Zonal Campus Leads.
    Zone,
    /// `dashboard/district/`, for District Campus Leads.
    District,
}

impl Kind {
    /// Both dashboards.
    pub const BOTH: [Self; 2] = [Self::Zone, Self::District];

    /// The permission its routes need (`@role_required([ZONAL_CAMPUS_LEAD])` / `[DISTRICT_CAMPUS_LEAD]`).
    pub const fn permission(self) -> Permission {
        match self {
            Self::Zone => Permission::ZonalDashboard,
            Self::District => Permission::DistrictDashboard,
        }
    }

    /// The URL segment after `dashboard/`.
    ///
    /// ```
    /// use campus::region::Kind;
    /// assert_eq!((Kind::Zone.segment(), Kind::District.segment()), ("zonal", "district"));
    /// ```
    pub const fn segment(self) -> &'static str {
        match self {
            Self::Zone => "zonal",
            Self::District => "district",
        }
    }

    /// The details route.
    pub const fn details_path(self) -> &'static str {
        match self {
            Self::Zone => "zonal-details/",
            Self::District => "district-details/",
        }
    }

    /// The top-3 route.
    pub const fn top_path(self) -> &'static str {
        match self {
            Self::Zone => "top-districts/",
            Self::District => "top-campus/",
        }
    }

    /// The colleges the dashboard covers: the caller's zone or district.
    ///
    /// ```
    /// use campus::region::Kind;
    /// use campus::scope::{Home, Scope};
    /// let home = Home { college: "c".into(), district_id: "d".into(), district: "D".into(), zone_id: "z".into(), zone: "Z".into() };
    /// assert_eq!(Kind::Zone.scope(&home), Scope::Zone("z".into()));
    /// assert_eq!(Kind::District.scope(&home), Scope::District("d".into()));
    /// ```
    pub fn scope(self, home: &Home) -> Scope {
        match self {
            Self::Zone => Scope::Zone(home.zone_id.clone()),
            Self::District => Scope::District(home.district_id.clone()),
        }
    }

    /// The caller's region id.
    pub fn region_id(self, home: &Home) -> &str {
        match self {
            Self::Zone => &home.zone_id,
            Self::District => &home.district_id,
        }
    }

    /// What the details rank orders: every zone or every district of the platform.
    pub const fn group(self) -> Group {
        match self {
            Self::Zone => Group::Zone,
            Self::District => Group::District,
        }
    }

    /// What the top-3 chart orders inside the region: its districts or its colleges.
    pub const fn child(self) -> Group {
        match self {
            Self::Zone => Group::District,
            Self::District => Group::College,
        }
    }

    /// The key naming the region in an export's audit row.
    pub const fn region_key(self) -> &'static str {
        match self {
            Self::Zone => "zone",
            Self::District => "district",
        }
    }

    /// The student export's file name (without `.csv`).
    pub const fn students_file(self) -> &'static str {
        match self {
            Self::Zone => "Zonal Student Details",
            Self::District => "District Student Details",
        }
    }

    /// The college export's file name (without `.csv`).
    pub const fn colleges_file(self) -> &'static str {
        match self {
            Self::Zone => "Zonal College Details",
            Self::District => "District College Details",
        }
    }

    /// `<segment>/<path>`, an export's audit `entity_id` (a column of 36 characters, so without the
    /// `dashboard/` every route shares).
    ///
    /// ```
    /// use campus::region::Kind;
    /// assert_eq!(Kind::District.route("college-details/csv/"), "district/college-details/csv/");
    /// ```
    pub fn route(self, path: &str) -> String {
        format!("{}/{path}", self.segment())
    }
}

/// The caller's [`Home`] for a `kind` page: 403 without the kind's permission, then 400 [`NO_COLLEGE`]
/// without a verified College link (or for a college with no district).
///
/// # Errors
/// The refusals above, or a failed query.
pub async fn home_of(st: &CampusState, user: &AuthUser, kind: Kind) -> ApiResult<Home> {
    st.core.permissions.require(user, kind.permission()).await?;
    let mut conn = st.core.pool.acquire().await?;
    scope::home(&mut conn, user.id()).await?.ok_or_else(|| ApiError::bad(NO_COLLEGE))
}

/// The seven routes of `kind` under `/api/v1/dashboard/<segment>/`, GET only.
pub fn router(kind: Kind) -> Router<CampusState> {
    let p = format!("/api/v1/dashboard/{}", kind.segment());
    Router::new()
        .route(
            &format!("{p}/{}", kind.details_path()),
            get(move |State(st): State<CampusState>, user: AuthUser| async move { details::read(kind, &st, &user).await }),
        )
        .route(
            &format!("{p}/{}", kind.top_path()),
            get(move |State(st): State<CampusState>, user: AuthUser| async move { top::read(kind, &st, &user).await }),
        )
        .route(
            &format!("{p}/student-level/"),
            get(move |State(st): State<CampusState>, user: AuthUser| async move { levels::read(kind, &st, &user).await }),
        )
        .route(
            &format!("{p}/student-details/"),
            get(move |State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery| async move {
                students::list(kind, &st, &user, raw.as_deref()).await
            }),
        )
        .route(
            &format!("{p}/student-details/csv/"),
            get(move |State(st): State<CampusState>, user: AuthUser| async move { students::csv(kind, &st, &user).await }),
        )
        .route(
            &format!("{p}/college-details/"),
            get(move |State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery| async move {
                colleges::list(kind, &st, &user, raw.as_deref()).await
            }),
        )
        .route(
            &format!("{p}/college-details/csv/"),
            get(move |State(st): State<CampusState>, user: AuthUser| async move { colleges::csv(kind, &st, &user).await }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_kinds_differ_only_in_their_tables() {
        let zone = (Kind::Zone.permission(), Kind::Zone.group(), Kind::Zone.child(), Kind::Zone.region_key());
        assert_eq!(zone, (Permission::ZonalDashboard, Group::Zone, Group::District, "zone"));
        let district =
            (Kind::District.permission(), Kind::District.group(), Kind::District.child(), Kind::District.region_key());
        assert_eq!(district, (Permission::DistrictDashboard, Group::District, Group::College, "district"));
        assert_eq!((Kind::Zone.details_path(), Kind::Zone.top_path()), ("zonal-details/", "top-districts/"));
        assert_eq!((Kind::District.details_path(), Kind::District.top_path()), ("district-details/", "top-campus/"));
        assert_eq!(
            (Kind::Zone.students_file(), Kind::Zone.colleges_file()),
            ("Zonal Student Details", "Zonal College Details")
        );
        assert_eq!(
            (Kind::District.students_file(), Kind::District.colleges_file()),
            ("District Student Details", "District College Details")
        );
        assert_eq!(Kind::BOTH, [Kind::Zone, Kind::District]);
    }

    #[test]
    fn the_region_is_the_kinds_own() {
        let home = Home {
            college: "c".into(),
            district_id: "d".into(),
            district: "D".into(),
            zone_id: "z".into(),
            zone: "Z".into(),
        };
        assert_eq!((Kind::Zone.region_id(&home), Kind::District.region_id(&home)), ("z", "d"));
        assert_eq!(Kind::Zone.route("student-details/csv/"), "zonal/student-details/csv/");
    }

    #[test]
    fn every_export_route_fits_the_audit_column() {
        for kind in Kind::BOTH {
            for path in ["student-details/csv/", "college-details/csv/"] {
                assert!(kind.route(path).len() <= 36, "{}", kind.route(path));
            }
        }
    }

    #[test]
    fn exports_are_limited_per_hour() {
        assert_eq!(EXPORTS, Rate::per_hour(20));
    }
}

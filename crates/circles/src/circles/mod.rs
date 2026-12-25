//! Circles: the catalogue ([`list`]), one circle ([`detail`]), its public
//! roster ([`roster`]), and creating, editing and deleting one ([`write`],
//! its body in [`form`]). Django's `LearningCircleView` (views:51-250) and
//! `LearningCircleMemberDetailsView` (views:1085-1190).
//!
//! `LearningCircleView` is mounted on five paths. Each serves the methods
//! whose handler can run on it: `list/` and `create/` list and create;
//! `info/`, `edit/` and `delete/` read, edit and delete. Their other
//! methods (PUT and DELETE without an id, POST with one) always failed with
//! a 500 TypeError and answer 405 here (W4-LC-1).

pub mod detail;
pub mod form;
pub mod list;
pub mod roster;
pub mod write;

use axum::Router;
use axum::routing::get;

use crate::{CirclesState, PREFIX};

/// The accepted links of circle `lc`, as a SQL expression: Django's
/// `Count(filter=Q(accepted=True))`, every link, suspended accounts too.
pub const MEMBERS: &str = "(SELECT COUNT(*) FROM user_circle_link c WHERE c.circle_id = lc.id AND c.accepted = 1)";

/// Every circle route.
pub fn router() -> Router<CirclesState> {
    let p = PREFIX;
    let mut r = Router::new()
        .route(&format!("{p}/list/"), get(list::list).post(write::create))
        .route(&format!("{p}/create/"), get(list::list).post(write::create))
        .route(&format!("{p}/members/{{circle_id}}/"), get(roster::roster));
    for path in ["info", "edit", "delete"] {
        r = r.route(&format!("{p}/{path}/{{circle_id}}/"), get(detail::detail).put(write::edit).delete(write::delete));
    }
    r
}

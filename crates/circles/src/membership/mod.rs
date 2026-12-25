//! Membership: the caller's circles ([`mine`]), join requests ([`join`]),
//! invitations sent ([`invite`]) and answered ([`answer`]), the lead,
//! leaving and removal ([`members`]). Django's `UserCircleListAPI`,
//! `CircleJoinAPI`, `CircleMemberAddAPI`, `CircleInviteAPI`,
//! `CircleInviteStatusAPI`, `CircleSentInvitesAPI`, `CircleTransferLeadAPI`,
//! `CircleLeaveAPI` and `CircleMemberRemoveAPI` (views:1228-1900).
//!
//! A user has at most one live link (`user_circle_link` accepted, or not
//! yet answered) to a circle: every write here locks the caller, then the
//! circle row, then reads the pair's links before it adds one, and a new
//! request or invitation replaces the pair's answered-no links (W4-LC-5,
//! W4-LC-6). There is no unique key to lean on (ADR 0007).

pub mod answer;
pub mod invite;
pub mod join;
pub mod links;
pub mod members;
pub mod mine;

use axum::Router;
use axum::routing::{delete, get, post};

use crate::{CirclesState, PREFIX};

/// Every membership route.
pub fn router() -> Router<CirclesState> {
    let p = PREFIX;
    Router::new()
        .route(&format!("{p}/user-circles/"), get(mine::mine))
        .route(&format!("{p}/join/{{circle_id}}/"), post(join::request).get(join::pending).patch(join::answer))
        .route(&format!("{p}/members/add/{{circle_id}}/"), post(invite::add))
        .route(&format!("{p}/members/remove/{{circle_id}}/"), delete(members::remove))
        .route(&format!("{p}/leave/{{circle_id}}/"), delete(members::leave))
        .route(&format!("{p}/invite/status/"), get(answer::mine).post(answer::answer))
        .route(&format!("{p}/invite/status/{{link_id}}/"), get(answer::one).post(answer::answer_link))
        .route(&format!("{p}/invite/sent/{{circle_id}}/"), get(invite::sent))
        .route(&format!("{p}/invite/{{circle_id}}/"), post(invite::invite))
        .route(&format!("{p}/transfer-lead/{{circle_id}}/"), post(members::transfer))
}

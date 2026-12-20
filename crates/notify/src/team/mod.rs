//! The team's announcement tools: list, create, edit and delete
//! announcements, send one to everyone, and read the team activity log.
//!
//! Every route needs [`Permission::TeamNotifyManage`]: verified Admins, or
//! a holder of the Push Notifications capability.
//!
//! Changes from Django, all owner decisions:
//! - Only team announcements can be edited or deleted, and delete-all
//!   deletes only those (W2-NTF-25). A team announcement is one the list
//!   shows with `source` `team`; event, circle and system announcements are
//!   read-only here.
//! - A link must be an `https://` URL (any host) or an app path
//!   ([`crate::links`], W2-NTF-24), at most 100 characters (W2-NTF-3).
//! - An id that is not a uuid is "Broadcast notification not found", not
//!   500 (W2-NTF-1).

pub mod activity;
pub mod audit;
pub mod delete;
mod fields;
pub mod list;
pub mod rows;
pub mod send;
pub mod write;

use platform::Core;
use platform::auth::AuthUser;
use platform::envelope::ApiError;
use platform::permission::Permission;
use sqlx::MySqlConnection;

use self::rows::{BroadcastRow, SELECT};
use crate::ids::NotifId;

/// Django's answer for an id that names no announcement: 400, not 404.
pub fn not_found() -> ApiError {
    ApiError::bad("Broadcast notification not found")
}

/// The answer for an event, circle or system announcement (W2-NTF-25).
pub fn not_team() -> ApiError {
    ApiError::bad("Only team announcements can be edited or deleted")
}

/// SQL true for a team announcement (alias `b`): sent from the team tools,
/// or a legacy global row (`source` `team` in the list).
pub const TEAM_ROW: &str = "(b.notif_type = 'ADMIN_BROADCAST' OR (b.notif_type IS NULL AND b.target_type = 'global'))";

/// `Ok` for a verified Admin or a Push Notifications capability holder.
pub(crate) async fn require(core: &Core, user: &AuthUser) -> Result<(), ApiError> {
    core.permissions.require(user, Permission::TeamNotifyManage).await
}

/// The team announcement `id` names, locked until the transaction ends.
/// Django stores the 32-digit hex form; a hyphenated legacy row is found
/// too (W2-NTF-21).
async fn lock_team_row(conn: &mut MySqlConnection, id: &str) -> Result<BroadcastRow, ApiError> {
    let id = NotifId::from_path(id).ok_or_else(not_found)?;
    let sql = format!("{SELECT} WHERE b.id IN (?, ?) LIMIT 1 FOR UPDATE OF b");
    let row: Option<BroadcastRow> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&id.hex).bind(&id.hyphenated).fetch_optional(conn).await?;
    let row = row.ok_or_else(not_found)?;
    if row.source() == "team" { Ok(row) } else { Err(not_team()) }
}

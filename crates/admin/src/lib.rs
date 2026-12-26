//! μLearn admin tools: the capability grants of the dynamic management page,
//! the error log viewer, task reports and the Discord moderation pages
//! (Django `api/dashboard/dynamic_management/`, `error_log/`, `task_report/`
//! and `discord_moderator/`).
//!
//! | Path (under `/api/v1/dashboard/`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `dynamic-management/dynamic-role/`, `…/create/` | GET, POST | `capability.manage` | [`grants`] (`DynamicRoleAPI`) |
//! | `dynamic-management/dynamic-role/update/{type_id}/`, `…/delete/{type_id}/` | PATCH, DELETE | `capability.manage` | [`grants`] |
//! | `dynamic-management/dynamic-user/…` (the same four paths) | as above | `capability.manage` | [`grants`] (`DynamicUserAPI`) |
//! | `dynamic-management/types/`, `roles/` | GET | `capability.manage` | [`grants::dropdown`] |
//! | `error-log/`, `tab/`, `graph/` | GET | `error_log.manage` | [`error_log`] (`LoggerAPI`, `ErrorTabAPI`, `ErrorGraphAPI`) |
//! | `error-log/patch/{error_id}/` (also without the slash) | PATCH | `error_log.manage` | [`error_log`] |
//! | `error-log/{log_name}/`, `view/{log_name}/` | GET | `error_log.manage` | [`error_log::files`] |
//! | `error-log/clear/{log_name}/` | POST | `error_log.clear` | [`error_log::files`] |
//! | `task-report/` | GET | `task_report.manage` | [`task_report`] (`TaskReportInfoView`) |
//! | `task-report/{report_id}/` | PUT | `task_report.manage` | [`task_report`] |
//! | `discord-moderator/tasklist/`, `pendingcounts/`, `leaderboard/` | GET | `discord.moderate` | [`discord`] |
//!
//! Method and path pairs Django always answered 500 on (a handler called
//! without the path id it needs, or with one it does not take) are not
//! registered and answer 405 (W5-DYN-3, W5-ERR-5, W5-TRP-1, W5-TRP-3).
#![forbid(unsafe_code)]

pub mod discord;
pub mod error_log;
pub mod grants;
pub mod task_report;

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::routing::{get, patch, post, put};
use platform::Core;

/// What the admin routes share.
#[derive(Clone)]
pub struct AdminState {
    /// Shared dependencies.
    pub core: Core,
    /// The log folder and its parsed `error.log`.
    pub logs: Arc<error_log::LogFiles>,
}

platform::auth_from_core!(AdminState);

impl AdminState {
    /// The state, with Django's log folder from the settings
    /// (`LOGGER_DIR_PATH`, [`platform::config::Settings::logger_dir`]).
    pub fn new(core: Core) -> Self {
        let dir = core.settings.logger_dir.clone();
        Self::with_logs(core, dir)
    }

    /// The state with the log folder `dir` (`None`: no log folder, every
    /// file is missing).
    pub fn with_logs(core: Core, dir: Option<PathBuf>) -> Self {
        Self { core, logs: Arc::new(error_log::LogFiles::new(dir)) }
    }
}

/// The dynamic management prefix.
pub const DYNAMIC: &str = "/api/v1/dashboard/dynamic-management";
/// The error log prefix.
pub const ERROR_LOG: &str = "/api/v1/dashboard/error-log";
/// The task report prefix.
pub const TASK_REPORT: &str = "/api/v1/dashboard/task-report";
/// The Discord moderation prefix.
pub const DISCORD: &str = "/api/v1/dashboard/discord-moderator";

/// Every admin route.
pub fn router(state: AdminState) -> Router {
    Router::new().merge(grant_routes()).merge(log_routes()).merge(other_routes()).with_state(state)
}

/// The dynamic management routes: each grant class answers on four paths,
/// as Django mounts it.
fn grant_routes() -> Router<AdminState> {
    use grants::{dropdown, list, write};
    let mut r = Router::new();
    for base in ["", "create/"] {
        r = r
            .route(&format!("{DYNAMIC}/dynamic-role/{base}"), get(list::roles).post(write::grant_role))
            .route(&format!("{DYNAMIC}/dynamic-user/{base}"), get(list::users).post(write::grant_user));
    }
    for verb in ["update", "delete"] {
        r = r
            .route(
                &format!("{DYNAMIC}/dynamic-role/{verb}/{{type_id}}/"),
                patch(write::repoint_role).delete(write::revoke_role),
            )
            .route(
                &format!("{DYNAMIC}/dynamic-user/{verb}/{{type_id}}/"),
                patch(write::repoint_user).delete(write::revoke_user),
            );
    }
    r.route(&format!("{DYNAMIC}/types/"), get(dropdown::types))
        .route(&format!("{DYNAMIC}/roles/"), get(dropdown::roles))
}

/// The error log routes; `graph/` and `tab/` win over `{log_name}/`.
fn log_routes() -> Router<AdminState> {
    use error_log::{files, graph, list, patched};
    Router::new()
        .route(&format!("{ERROR_LOG}/"), get(list))
        .route(&format!("{ERROR_LOG}/tab/"), get(list))
        .route(&format!("{ERROR_LOG}/graph/"), get(graph::graph))
        // The dashboard sends it without the slash (W5-ERR-8).
        .route(&format!("{ERROR_LOG}/patch/{{error_id}}/"), patch(patched))
        .route(&format!("{ERROR_LOG}/patch/{{error_id}}"), patch(patched))
        .route(&format!("{ERROR_LOG}/{{log_name}}/"), get(files::download))
        .route(&format!("{ERROR_LOG}/view/{{log_name}}/"), get(files::view))
        .route(&format!("{ERROR_LOG}/clear/{{log_name}}/"), post(files::clear))
}

/// The task report and Discord moderation routes.
fn other_routes() -> Router<AdminState> {
    Router::new()
        .route(&format!("{TASK_REPORT}/"), get(task_report::list))
        .route(&format!("{TASK_REPORT}/{{report_id}}/"), put(task_report::update))
        .route(&format!("{DISCORD}/tasklist/"), get(discord::tasks))
        .route(&format!("{DISCORD}/pendingcounts/"), get(discord::pending))
        .route(&format!("{DISCORD}/leaderboard/"), get(discord::leaderboard))
}

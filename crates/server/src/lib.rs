//! The μLearn Rust API as a library, so `main` and the integration tests
//! serve the exact same router.
#![forbid(unsafe_code)]

use std::net::SocketAddr;

use axum::Router;
use metrics_exporter_prometheus::PrometheusHandle;
use platform::Core;
use platform::http::{OpsState, method_not_allowed, not_found, ops_router, with_layers};
use tokio::net::TcpListener;

/// Every migrated route behind the standard layers. The operational routes
/// (`/healthz`, `/readyz`, `/metrics`) are added by [`serve`].
pub fn api(core: &Core) -> Router {
    let boards = leaderboard::LeaderboardState::new(core.clone());
    let profile_state = profile::ProfileState::new(core.clone(), boards.boards.clone());
    let site_state = site::SiteState::new(core.clone(), profile_state.catalogue.clone());
    let accounts_state = accounts::AccountsState::new(core.clone());
    let orgs_state = orgs::OrgsState::new(core.clone(), accounts_state.lists.clone());
    let api = Router::new()
        .merge(leaderboard::router(boards))
        .merge(profile::router(profile_state))
        .merge(site::router(site_state))
        .merge(events::router(events::EventsState { core: core.clone() }))
        .merge(calendar::router(calendar::CalendarState::new(core.clone())))
        .merge(identity::router(core.clone()))
        .merge(catalog::router(catalog::CatalogState::new(core.clone())))
        .merge(notify::router(notify::NotifyState::new(core.clone())))
        .merge(tasks::router(tasks::TasksState { core: core.clone() }))
        .merge(groups::router(groups::GroupsState::new(core.clone())))
        .merge(achievements::router(achievements::AchievementsState::new(core.clone())))
        .merge(users::router(users::UsersState::new(core.clone())))
        .merge(accounts::router(accounts_state))
        .merge(email_verification::router(email_verification::EmailState::new(core.clone())))
        .merge(campus::router(campus::CampusState::new(core.clone())))
        .merge(roles::router(roles::RolesState { core: core.clone() }))
        .merge(orgs::router(orgs_state))
        .merge(circles::router(circles::CirclesState::new(core.clone())))
        .merge(projects::router(projects::ProjectsState { core: core.clone() }))
        .merge(companies::router(companies::CompaniesState::new(core.clone())))
        .merge(mentors::router(mentors::MentorsState::new(core.clone())))
        .merge(media_content::router(media_content::MediaState::new(core.clone())))
        .merge(comics::router(comics::ComicsState::new(core.clone())))
        .merge(interns::router(interns::InternsState::new(core.clone())))
        .merge(career_lab::router(career_lab::CareerLabState { core: core.clone() }))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(axum::middleware::from_fn_with_state(core.settings.trusted_proxies, platform::client_ip::middleware));
    with_layers(api, core.settings.request_timeout)
}

/// Serves the API and the operational routes on `listener` until `shutdown`
/// resolves; in-flight requests finish, then the pool closes.
///
/// # Errors
/// The listener fails.
pub async fn serve(
    listener: TcpListener,
    core: Core,
    metrics: PrometheusHandle,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    let pool = core.pool.clone();
    let app = api(&core).merge(ops_router(OpsState { pool: pool.clone(), metrics }));
    tracing::info!(bind = %listener.local_addr()?, "mulearn-api listening");
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown)
        .await?;
    pool.close().await;
    tracing::info!("mulearn-api stopped");
    Ok(())
}

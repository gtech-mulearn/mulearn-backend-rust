//! The μLearn Rust API as a library, so `main` and the integration tests
//! serve the exact same router.
#![forbid(unsafe_code)]

pub mod cli;
pub mod openapi;

use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::serve::{ListenerExt, TapIo};
use metrics_exporter_prometheus::PrometheusHandle;
use platform::Core;
use platform::http::{OpsState, method_not_allowed, not_found, ops_router, with_layers};
use sqlx::MySqlPool;
use tokio::net::{TcpListener, TcpStream};

/// How long shutdown waits for the pool to get every connection back
/// ([`close_pool`]): longer than a connection's own release check
/// ([`platform::db::RELEASE_DEADLINE`]), so normal releases finish first.
pub const CLOSE_DEADLINE: Duration = Duration::from_secs(10);

/// Every migrated route behind the standard layers, and the API description
/// when `MULEARN_RS_OPENAPI` is on ([`openapi::PATH`]). The operational
/// routes (`/healthz`, `/readyz`, `/metrics`) are added by [`serve`].
pub fn api(core: &Core) -> Router {
    let boards = leaderboard::LeaderboardState::new(core.clone());
    let profile_state = profile::ProfileState::new(core.clone(), boards.boards.clone());
    let site_state = site::SiteState::new(core.clone(), profile_state.catalogue.clone());
    let accounts_state = accounts::AccountsState::new(core.clone());
    let orgs_state = orgs::OrgsState::new(core.clone(), accounts_state.lists.clone());
    let identity_state = identity::IdentityState::new(core.clone());
    let integrations_state = integrations::IntegrationsState::new(core.clone(), identity_state.login.clone());
    let api = Router::new()
        .merge(leaderboard::router(boards))
        .merge(profile::router(profile_state))
        .merge(site::router(site_state))
        .merge(events::router(events::EventsState { core: core.clone() }))
        .merge(calendar::router(calendar::CalendarState::new(core.clone())))
        .merge(identity::router(identity_state))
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
        .merge(vouchers::router(vouchers::VouchersState::new(core.clone())))
        .merge(donate::router(donate::DonateState::new(core.clone())))
        .merge(admin::router(admin::AdminState::new(core.clone())))
        .merge(links::router(links::LinksState { core: core.clone() }))
        .merge(integrations::router(integrations_state));
    let api = if core.settings.serve_openapi { api.merge(openapi::router()) } else { api };
    let api = api
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(axum::middleware::from_fn_with_state(core.settings.trusted_proxies, platform::client_ip::middleware));
    with_layers(api, core.settings.request_timeout)
}

/// `listener` with Nagle's algorithm off on every connection it accepts
/// (`TCP_NODELAY`), which axum 0.8 leaves on. With it on, a body written in
/// pieces, such as a streamed CSV export, waits for the client's delayed
/// acknowledgement (40 ms on Linux) before sending its last small piece.
fn without_nagle(listener: TcpListener) -> TapIo<TcpListener, fn(&mut TcpStream)> {
    listener.tap_io(nagle_off)
}

/// Turns Nagle's algorithm off on one accepted connection; a failure is
/// logged and the connection served anyway.
fn nagle_off(tcp: &mut TcpStream) {
    if let Err(err) = tcp.set_nodelay(true) {
        tracing::warn!(%err, "TCP_NODELAY not set on an accepted connection");
    }
}

/// Closes `pool`, waiting at most `deadline` for its connections to come
/// back; `false`, with a warning naming the connections still out, when
/// they do not. sqlx's `close` waits for every connection with no limit, so
/// one connection that never came back kept the stopped server running
/// (the load test of 2026-12-27).
pub async fn close_pool(pool: &MySqlPool, deadline: Duration) -> bool {
    let closed = tokio::time::timeout(deadline, pool.close()).await.is_ok();
    if !closed {
        tracing::warn!(
            size = pool.size(),
            idle = pool.num_idle(),
            ?deadline,
            "the pool did not get every connection back; stopping anyway"
        );
    }
    closed
}

/// Serves the API and the operational routes on `listener` until `shutdown`
/// resolves; in-flight requests finish, then the pool closes, within
/// [`CLOSE_DEADLINE`] ([`close_pool`]). Every
/// connection is served without Nagle's algorithm ([`without_nagle`]).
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
    axum::serve(without_nagle(listener), app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown)
        .await?;
    close_pool(&pool, CLOSE_DEADLINE).await;
    tracing::info!("mulearn-api stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::serve::Listener;

    use super::*;

    #[tokio::test]
    async fn accepted_connections_have_nagle_off() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut listener = without_nagle(listener);
        let client = tokio::spawn(TcpStream::connect(addr));
        let (accepted, peer) = listener.accept().await;
        assert!(accepted.nodelay().unwrap(), "the accepted socket keeps Nagle's algorithm on");
        assert_eq!(peer, client.await.unwrap().unwrap().local_addr().unwrap());
    }
}

//! `GET app/version/`: minimum and latest mobile app version and the store
//! link per platform (`api/mobile_app/views.py::AppVersionAPI`).
//!
//! The six values live in `system_setting` (`app_<platform>_<field>`); an
//! unset one, or a missing row, is `""`. The keys, the shape and the read
//! are [`catalog::settings::versions`]', where the Admin save lives. Rust
//! reads the six rows on every request instead of caching: a save, through
//! Rust or Django, then shows at once, with no cross-system cache to keep
//! in step.

use axum::extract::State;
use axum::response::Response;
use platform::envelope::{self, ApiResult};

pub use catalog::settings::versions::{FIELDS, PLATFORMS, shape};

use crate::SiteState;

/// `GET app/version/`.
pub async fn version(State(st): State<SiteState>) -> ApiResult<Response> {
    Ok(envelope::ok(&catalog::settings::versions::read(&st.core.pool).await?))
}

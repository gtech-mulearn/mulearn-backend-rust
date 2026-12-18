//! Public interest-group reads.
//!
//! `GET public/list-ig/` (`common_views.py::ListIGAPI`): `[{name}]` of the
//! active groups, by name then id (W1-B37: Django's had no order). The full
//! list and one group's page are in [`list`] and [`detail`].

pub mod detail;
pub mod list;
pub mod people;
pub mod projects;

use axum::extract::State;
use axum::response::Response;
use platform::envelope::{self, ApiResult};
use serde_json::{Value, json};

use crate::SiteState;

/// `GET public/list-ig/`.
pub async fn list_names(State(st): State<SiteState>) -> ApiResult<Response> {
    let names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM interest_group WHERE status = 'active' ORDER BY name, id")
            .fetch_all(&st.core.pool)
            .await?;
    let rows: Vec<Value> = names.into_iter().map(|name| json!({ "name": name })).collect();
    Ok(envelope::ok(&rows))
}

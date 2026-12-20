//! `GET public/ig/{pk}/` (`common_views.py::IGDetailAPI`): one active
//! interest group as `InterestGroupSerializer` shows it with emails stripped,
//! under `interestGroup`; 400 "Interest Group Not Found" otherwise.
//!
//! The card is [`groups::card`]'s, shared with the dashboard pages: Django
//! read each group's mentors, socials and companies with a query per mentor
//! (W1-B15); there each kind of row is one query. Mentors, media sessions and
//! partners come in a fixed order (W1-B40).

use axum::extract::{Path, State};
use axum::response::Response;
use groups::card::{self, Emails};
use platform::envelope::{self, ApiError, ApiResult};
use serde_json::{Value, json};

use crate::SiteState;

/// `GET public/ig/{pk}/`.
pub async fn detail(State(st): State<SiteState>, Path(pk): Path<String>) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let ig = card::row(pool, &pk, "ig.status = 'active'").await?;
    let Some(ig) = ig else { return Err(ApiError::bad("Interest Group Not Found")) };
    let mut cards = card::cards(pool, &st.core.media, std::slice::from_ref(&ig), |_| Emails::Hidden).await?;
    Ok(envelope::ok(&json!({ "interestGroup": cards.pop().unwrap_or(Value::Null) })))
}

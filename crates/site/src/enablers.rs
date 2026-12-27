//! `GET public/enablers/` (`common_views.py::PublicEnablerListAPI`): the
//! public list of enablers, paged, as `{data: [{full_name, muid,
//! profile_pic}], pagination}`.
//!
//! - Listed: active accounts with a public profile (a settings row with
//!   `is_public`; no row counts as private, as on the profile pages) and a
//!   verified, active `Enabler` role link, compared in SQL as Django does.
//!   Lead Enablers without an `Enabler` link are not listed, as shipped
//!   (E-Q7). Someone holding the role twice is listed once.
//! - `search` matches the full name or μID; `sortBy` takes `full_name` or
//!   `muid` (a leading `-` for descending), then the user id. Without one:
//!   by name, then id.
//! - Not cached: a profile made private leaves the list at once, as on
//!   Django. The page's pictures are checked in one blocking task.
//! - 60 requests a minute per client, keyed on the address the trusted proxy
//!   recorded (W1-B31). Django had no limit on this anonymous list.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::client_ip::ClientIp;
use platform::envelope::ApiResult;
use platform::media::Picture;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::Where;
use platform::throttle::{Limiter, Rate};
use serde::Serialize;

use crate::SiteState;

/// `sort_fields` of `PublicEnablerListAPI`.
pub const SORT: SortMap = SortMap(&[("full_name", &["u.full_name"]), ("muid", &["u.muid"])]);

const FROM: &str = "FROM `user` u";
const SELECT: &str = "SELECT u.id, u.full_name, u.muid FROM `user` u";
/// Who is listed (`u` is `user`). `EXISTS`, not joins: a user is listed once
/// however many settings rows or Enabler links they have.
const LISTED: &str = concat!(
    platform::active_user!(),
    " AND EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id AND s.is_public = 1)
  AND EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
              WHERE rl.user_id = u.id AND r.title = 'Enabler' AND ",
    platform::held_link!("rl"),
    ")"
);
/// The columns `search` matches.
const SEARCHED: &[&str] = &["u.full_name", "u.muid"];

/// The route's limiter, its rate multiplied by `factor`
/// (`Settings::throttle_factor`): 60 a minute, as the public campus page.
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("public_enablers", Rate::per_minute(60).times(factor))
}

#[derive(sqlx::FromRow)]
struct EnablerRow {
    id: String,
    full_name: String,
    muid: String,
}

/// One listed enabler: these three fields only, as Django's serializer.
#[derive(Serialize)]
struct Enabler {
    full_name: String,
    muid: String,
    profile_pic: Option<String>,
}

/// `GET public/enablers/`.
pub async fn list(State(st): State<SiteState>, ClientIp(ip): ClientIp, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.enablers.check(&ip.to_string())?;
    let mut w = Where::default();
    w.and(LISTED, []);
    w.search(SEARCHED, PageQuery::parse(raw.as_deref()).search.as_deref());
    let list = List {
        count_from: FROM,
        select: SELECT,
        sort: SORT,
        tiebreak: "u.id",
        default_order: "u.full_name ASC, u.id ASC",
    };
    let page = list.fetch::<EnablerRow>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let ids: Vec<String> = page.rows.iter().map(|r| r.id.clone()).collect();
    let pictures = st.core.media.urls(Picture::Profile, ids).await;
    let data: Vec<Enabler> = page
        .rows
        .into_iter()
        .zip(pictures)
        .map(|(r, profile_pic)| Enabler { full_name: r.full_name, muid: r.muid, profile_pic })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

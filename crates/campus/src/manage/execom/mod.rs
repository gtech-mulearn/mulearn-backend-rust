//! The execom of one college (Django's `CampusExecomAPI`, `CampusExecomRoleAPI`, `CampusUserSearchAPI` in
//! `events_views.py`): its office holders ([`list`]), granting ([`assign`]) and removing ([`remove`]) an
//! execom role, the role directory ([`catalog`]) and the member search ([`search`]).
//!
//! The holders are the held Campus Lead, Lead Enabler and execom-flagged links of the college's current
//! members ([`super::members::current`]): Django also listed pending requests (W3-CMP-8). The rows keep
//! Django's keys; `ig_name` is the group code of a chapter seat title. Pictures are looked up in one batch
//! (W3-CMP-13).

pub mod assign;
pub mod catalog;
pub mod remove;
pub mod search;
pub mod titles;

use axum::extract::State;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use platform::media::Picture;
use platform::permission::role;
use serde_json::{Value, json};
use site::campus::parts::execom_ig;
use sqlx::MySqlPool;

use super::{members, staff_campus};
use crate::CampusState;
use crate::college::campus::{OFFICES, Office};

/// One execom row, in Django's keys (`ExecomMemberSerializer`), its holder's picture given.
///
/// ```
/// use campus::college::campus::Office;
/// let o = Office {
///     id: "l".into(), user_id: "u".into(), full_name: "A".into(), muid: "a@mulearn".into(),
///     title: "WEB CampusIGLead".into(), is_lead: false, is_enabler: false, is_execom: true,
/// };
/// assert_eq!(
///     campus::manage::execom::row(&o, None).to_string(),
///     r#"{"id":"l","user_id":"u","full_name":"A","muid":"a@mulearn","profile_pic":null,"role_title":"WEB CampusIGLead","ig_name":"WEB"}"#
/// );
/// ```
pub fn row(o: &Office, picture: Option<&str>) -> Value {
    json!({
        "id": o.id, "user_id": o.user_id, "full_name": o.full_name, "muid": o.muid,
        "profile_pic": picture, "role_title": o.title, "ig_name": execom_ig(&o.title),
    })
}

/// The held offices of `college`'s current members, by link id.
///
/// # Errors
/// A failed query.
pub async fn holders(pool: &MySqlPool, college: &str) -> sqlx::Result<Vec<Office>> {
    let current = members::current(college);
    let sql = format!("{OFFICES}{} ORDER BY rl.id", current.sql());
    let (lead, enabler) = (role::CAMPUS_LEAD, role::LEAD_ENABLER);
    let q = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(lead).bind(enabler).bind(lead).bind(enabler);
    platform::bind_args!(q, current.args().iter().cloned()).fetch_all(pool).await
}

/// `GET execom/`: `{data: [rows]}`.
pub async fn list(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    let college = staff_campus(&st, &user).await?;
    let offices = holders(&st.core.pool, &college).await?;
    let pictures = st.core.media.urls(Picture::Profile, offices.iter().map(|o| o.user_id.clone()).collect()).await;
    let rows: Vec<Value> = offices.iter().zip(pictures).map(|(o, p)| row(o, p.as_deref())).collect();
    Ok(envelope::ok(&json!({ "data": rows })))
}

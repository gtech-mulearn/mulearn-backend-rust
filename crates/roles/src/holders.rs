//! `GET dashboard/roles/user-role/{role_id}/` and `GET
//! dashboard/roles/bulk-assign/{role_id}/` (`UserRoleSearchAPI.get`,
//! `UserRoleLinkManagement.get`): the active users with any link to the
//! role, pending ones included, searched by muid and name and sorted by
//! Django's keys. An unknown role lists nobody, as in Django. `PUT
//! bulk-assign/{role_id}/` (`UserRoleLinkManagement.put`) lists the active
//! users with no link to it, the people a bulk grant may name.
//!
//! Each row also says whether the user holds the role verified (W3-ROL-19:
//! the lists counted pending links the role's `members` leaves out; the
//! key is additive). The flags of a page come from one query.

use std::collections::HashSet;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::media::Picture;
use platform::paged::{self, List, Page};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::{Arg, Where, fetch_in};
use serde_json::{Value, json};

use crate::RolesState;

/// One holder.
#[derive(Debug, sqlx::FromRow)]
struct Holder {
    id: String,
    full_name: String,
    muid: String,
}

/// Both lists: Django's sort map, primary key order by default.
pub const HOLDERS: List = List {
    count_from: "FROM `user` u",
    select: "SELECT u.id, u.full_name, u.muid FROM `user` u",
    sort: SortMap(&[("muid", &["u.muid"]), ("full_name", &["u.full_name"])]),
    tiebreak: "u.id",
    default_order: "u.id ASC",
};

/// Active users linked to `role_id` in any way (`held`), or in none,
/// matching `raw`'s search.
pub fn filter(raw: Option<&str>, role_id: &str, held: bool) -> Where {
    let mut w = Where::default();
    let link = if held {
        "EXISTS (SELECT 1 FROM user_role_link l WHERE l.user_id = u.id AND l.role_id = ?)"
    } else {
        "NOT EXISTS (SELECT 1 FROM user_role_link l WHERE l.user_id = u.id AND l.role_id = ?)"
    };
    w.and(platform::db::ACTIVE, [])
        .and(link, [Arg::Str(role_id.to_owned())])
        .search(&["u.muid", "u.full_name"], PageQuery::parse(raw).search.as_deref());
    w
}

/// Rows with their profile pictures; a failed file check gives no URLs and
/// the rows stay.
async fn pictured(st: &RolesState, rows: &[Holder]) -> Vec<Option<String>> {
    let pictures = st.core.media.urls(Picture::Profile, rows.iter().map(|h| h.id.clone()).collect()).await;
    pictures.into_iter().chain(std::iter::repeat(None)).take(rows.len()).collect()
}

/// The requested page, and for each row whether its link is verified.
async fn page(
    st: &RolesState,
    user: &AuthUser,
    raw: Option<&str>,
    role_id: &str,
) -> ApiResult<(Page<Holder>, Vec<bool>)> {
    st.core.permissions.require(user, Permission::RoleManage).await?;
    let w = filter(raw, role_id, true);
    let page = HOLDERS.fetch::<Holder>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let ids: Vec<&str> = page.rows.iter().map(|h| h.id.as_str()).collect();
    let sql = "SELECT DISTINCT user_id FROM user_role_link WHERE role_id = ? AND verified = 1 AND user_id IN ({ids})";
    let verified: Vec<(String,)> = fetch_in(&st.core.pool, sql, &[Arg::Str(role_id.to_owned())], &ids).await?;
    let verified: HashSet<String> = verified.into_iter().map(|(id,)| id).collect();
    let flags = page.rows.iter().map(|h| verified.contains(&h.id)).collect();
    Ok((page, flags))
}

/// `GET user-role/{role_id}/`: `{id, full_name, muid, verified}`.
pub async fn search(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(role_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let (page, flags) = self::page(&st, &user, raw.as_deref(), &role_id).await?;
    let data: Vec<Value> = page
        .rows
        .iter()
        .zip(flags)
        .map(|(h, verified)| json!({"id": h.id, "full_name": h.full_name, "muid": h.muid, "verified": verified}))
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET bulk-assign/{role_id}/`: `{id, muid, full_name, profile_pic, verified}`.
pub async fn bulk(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(role_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let (page, flags) = self::page(&st, &user, raw.as_deref(), &role_id).await?;
    let pictures = pictured(&st, &page.rows).await;
    let data: Vec<Value> = page
        .rows
        .iter()
        .zip(pictures)
        .zip(flags)
        .map(|((h, pic), verified)| {
            json!({"id": h.id, "muid": h.muid, "full_name": h.full_name, "profile_pic": pic, "verified": verified})
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `PUT bulk-assign/{role_id}/`: `{id, muid, full_name, profile_pic}` of
/// the users without the role.
pub async fn others(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(role_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let w = filter(raw.as_deref(), &role_id, false);
    let page = HOLDERS.fetch::<Holder>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let pictures = pictured(&st, &page.rows).await;
    let data: Vec<Value> = (page.rows.iter().zip(pictures))
        .map(|(h, pic)| json!({"id": h.id, "muid": h.muid, "full_name": h.full_name, "profile_pic": pic}))
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

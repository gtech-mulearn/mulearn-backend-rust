//! Campus IG chapters: `CampusIGChapterAPI` (`api/dashboard/campus/campus_views.py`) and
//! `CampusIGChapterJoinAPI` / `CampusIGChapterLeaveAPI` (`ig_views.py`), under `/api/v1/dashboard/campus/`.
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `ig-chapters/` | GET | staff read of the caller's college ([`staff::read`]) | here |
//! | `ig-chapters/` | POST | `campus.manage` ([`staff::manage`]) | [`mod@write`] |
//! | `ig-chapters/<chapter_id>/` | PATCH, DELETE | `campus.manage` | [`mod@write`] |
//! | `ig-chapters/<chapter_id>/join/` | POST | any login, a member of the chapter's college | [`members`] |
//! | `ig-chapters/<chapter_id>/leave/` | DELETE | same | [`members`] |
//!
//! Django routed GET and POST to the item path and PATCH and DELETE to the list path too, and answered
//! each with a 500; those combinations are not served (405, W3-CMP-1).
//!
//! The list is the college's active chapters, not paged, in IG id order (the `uq_campus_ig` index order
//! Django's unordered query read). Each row's lead and co-lead come from the same query (Django read every
//! co-lead with one query per row, W3-CMP-13), and `campus_ig_member_count` counts the college's members
//! ([`Scope::members`]: verified link, active account, each once; W3-CMP-9) who are active learners of the
//! group.

pub mod form;
pub mod members;
pub mod seats;
pub mod write;

use axum::Router;
use axum::extract::State;
use axum::response::Response;
use axum::routing::{delete, get, patch, post};
use platform::auth::AuthUser;
use platform::bind_args;
use platform::envelope::{self, ApiResult};
use platform::ig_media;
use platform::sql::Arg;
use serde::Serialize;
use sqlx::FromRow;

use crate::CampusState;
use crate::scope::Scope;
use crate::staff::{self, NoCollege, prefix};

/// `ig-chapters/`.
pub const LIST_PATH: &str = concat!(prefix!(), "ig-chapters/");
/// `ig-chapters/<chapter_id>/`.
pub const ITEM_PATH: &str = concat!(prefix!(), "ig-chapters/{chapter_id}/");
/// `ig-chapters/<chapter_id>/join/`.
pub const JOIN_PATH: &str = concat!(prefix!(), "ig-chapters/{chapter_id}/join/");
/// `ig-chapters/<chapter_id>/leave/`.
pub const LEAVE_PATH: &str = concat!(prefix!(), "ig-chapters/{chapter_id}/leave/");

/// The chapter routes; only the combinations Django could answer (any other is 405).
pub fn router() -> Router<CampusState> {
    Router::new()
        .route(LIST_PATH, get(list).post(write::create))
        .route(ITEM_PATH, patch(write::update).delete(write::remove))
        .route(JOIN_PATH, post(members::join))
        .route(LEAVE_PATH, delete(members::leave))
}

/// One chapter as the list reads it.
#[derive(Debug, Clone, FromRow)]
struct Row {
    id: String,
    ig_id: String,
    ig_name: String,
    ig_code: String,
    lead_id: Option<String>,
    lead_name: Option<String>,
    co_lead_id: Option<String>,
    co_lead_name: Option<String>,
    description: Option<String>,
    icon_link: Option<String>,
    is_active: bool,
    members: i64,
}

/// One chapter as the list answers it (`CampusIGChapterListSerializer`): `lead_id` and `co_lead_id` are left
/// out when the seat is empty, as DRF skipped a dotted source through `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    id: String,
    ig_id: String,
    ig_name: String,
    ig_code: String,
    ig_cover_media_id: Option<String>,
    ig_icon_media_id: Option<String>,
    ig_cover_image: Option<String>,
    ig_icon_image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lead_id: Option<String>,
    lead_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    co_lead_id: Option<String>,
    co_lead_name: Option<String>,
    description: Option<String>,
    icon_link: Option<String>,
    is_active: bool,
    campus_ig_member_count: i64,
}

impl Item {
    fn new(row: Row, images: &ig_media::ImageMap) -> Self {
        let img = images.get(&row.ig_id);
        Self {
            id: row.id,
            ig_id: row.ig_id,
            ig_name: row.ig_name,
            ig_code: row.ig_code,
            ig_cover_media_id: img.cover_media_id,
            ig_icon_media_id: img.icon_media_id,
            ig_cover_image: img.cover_image,
            ig_icon_image: img.icon_image,
            lead_id: row.lead_id,
            lead_name: row.lead_name,
            co_lead_id: row.co_lead_id,
            co_lead_name: row.co_lead_name,
            description: row.description,
            icon_link: row.icon_link,
            is_active: row.is_active,
            campus_ig_member_count: row.members,
        }
    }
}

/// The list query over the college's members term (`{members}`, its values first) and the college.
///
/// ```
/// let sql = campus::chapters::list_sql("u.id IN (SELECT 1)");
/// assert!(sql.contains("AND u.id IN (SELECT 1)) AS members"));
/// assert!(sql.ends_with("WHERE c.org_id = ? AND c.is_active = 1 ORDER BY c.ig_id, c.id"));
/// ```
pub fn list_sql(members: &str) -> String {
    format!(
        "SELECT c.id, c.ig_id, ig.name AS ig_name, ig.code AS ig_code, c.lead_id, lu.full_name AS lead_name,
                c.co_lead_id, cu.full_name AS co_lead_name, c.description, c.icon_link, c.is_active,
                (SELECT COUNT(DISTINCT l.user_id) FROM user_ig_link l JOIN `user` u ON u.id = l.user_id
                  WHERE l.ig_id = c.ig_id AND l.is_active = 1 AND l.assignment_type = 'LEARNER' AND {members}) AS members
           FROM campus_ig_chapter c JOIN interest_group ig ON ig.id = c.ig_id
           LEFT JOIN `user` lu ON lu.id = c.lead_id LEFT JOIN `user` cu ON cu.id = c.co_lead_id
          WHERE c.org_id = ? AND c.is_active = 1 ORDER BY c.ig_id, c.id"
    )
}

/// `GET ig-chapters/`: the college's active chapters (three queries: the gate's, the rows, their images).
///
/// # Errors
/// The gate's refusal, or a failed query.
pub async fn list(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    let org = staff::read(&st, &user, NoCollege::Have).await?;
    let members = Scope::College(org.clone()).members();
    let mut args = members.args().to_vec();
    args.push(Arg::Str(org));
    let sql = list_sql(&members.sql());
    let rows: Vec<Row> = bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args).fetch_all(&st.core.pool).await?;
    let ids: Vec<&str> = rows.iter().map(|r| r.ig_id.as_str()).collect();
    let images = ig_media::load(&st.core.pool, &st.core.media, &ids).await?;
    let items: Vec<Item> = rows.into_iter().map(|row| Item::new(row, &images)).collect();
    Ok(envelope::ok(&items))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(lead: Option<&str>) -> Row {
        Row {
            id: "c".into(),
            ig_id: "g".into(),
            ig_name: "Web".into(),
            ig_code: "WEB".into(),
            lead_id: lead.map(str::to_owned),
            lead_name: lead.map(|_| "Lea".to_owned()),
            co_lead_id: None,
            co_lead_name: None,
            description: None,
            icon_link: Some("https://x.org/i.png".into()),
            is_active: true,
            members: 3,
        }
    }

    #[test]
    fn an_empty_seat_leaves_its_id_out() {
        let images = ig_media::ImageMap::default();
        let item = serde_json::to_value(Item::new(row(None), &images)).unwrap();
        assert_eq!(
            item,
            json!({"id": "c", "ig_id": "g", "ig_name": "Web", "ig_code": "WEB", "ig_cover_media_id": null,
                   "ig_icon_media_id": null, "ig_cover_image": null, "ig_icon_image": null, "lead_name": null,
                   "co_lead_name": null, "description": null, "icon_link": "https://x.org/i.png",
                   "is_active": true, "campus_ig_member_count": 3})
        );
        let item = serde_json::to_value(Item::new(row(Some("u1")), &images)).unwrap();
        let keys: Vec<&str> = item.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(&keys[8..10], ["lead_id", "lead_name"]);
        assert_eq!(item["lead_id"], "u1");
    }

    #[test]
    fn every_route_is_under_the_campus_prefix() {
        for path in [LIST_PATH, ITEM_PATH, JOIN_PATH, LEAVE_PATH] {
            assert!(path.starts_with("/api/v1/dashboard/campus/ig-chapters/") && path.ends_with('/'), "{path}");
        }
    }
}

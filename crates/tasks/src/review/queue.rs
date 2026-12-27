//! `GET dashboard/task/pending/`: tasks for review, paged.
//!
//! - Admins see every live task; cluster leads only IG-lead tasks of their
//!   clusters.
//! - `approval_status` defaults to `pending`; empty means any; an unknown
//!   value is 400 (W2-TSK-19: Django filtered on it as given).
//! - `source` (or `role`): `mentor` and `company` keep tasks whose requester
//!   holds that role through a verified, active link (W2-TSK-19: Django took
//!   any link), IG-lead tasks left out; `ig_lead`; `admin` (no requester).
//! - `ig_id`, `cluster`, `level_id`, `type_id`, `requested_by`; Admins also
//!   `company_name` and `mentor_name`.
//! - Search and sort are Django's; the order is oldest first with the id as
//!   tiebreak (W2-TSK-19).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::paged::List;
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::permission::Permission;
use platform::search::like_contains;
use platform::sql::{Arg, Where, marks};
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::json;

use super::NO_REVIEW;
use crate::TasksState;
use crate::access::TaskRoles;
use crate::row::{IG_LEAD_LOG, IG_LEAD_TASK, first_company};
use crate::rules::{APPROVAL_STATUSES, bad_status};

const FROM: &str = concat!(
    "FROM task_list t
    LEFT JOIN interest_group g ON g.id = t.ig_id
    JOIN task_type ty ON ty.id = t.type_id
    LEFT JOIN user ru ON ru.id = t.requested_by
    LEFT JOIN company co ON co.id = ",
    first_company!("id"),
    "
    LEFT JOIN user rv ON rv.id = t.reviewed_by_admin_id
    LEFT JOIN user cu ON cu.id = t.created_by
    LEFT JOIN user uu ON uu.id = t.updated_by"
);

const SELECT: &str = "SELECT t.id, t.title, t.hashtag, t.description, t.karma, t.approval_status, t.rejection_reason,
    t.ig_id, g.name AS ig_name, g.code AS ig_code, g.category AS ig_category, ty.id AS type_id, ty.title AS type_title,
    co.name AS company_name, t.requested_by, ru.full_name AS requester_name, t.requested_at,
    rv.full_name AS reviewed_by, t.reviewed_at, cu.full_name AS created_by, t.created_at,
    uu.full_name AS updated_by, t.updated_at";

const SORT: SortMap =
    SortMap(&[("createdAt", &["t.created_at"]), ("title", &["t.title"]), ("requestedAt", &["t.requested_at"])]);

const SEARCHED: [&str; 5] = ["t.title", "t.hashtag", "co.name", "ru.full_name", "g.name"];

/// The requester holds this role through a verified, active link: one `?`.
const REQUESTER_HAS_ROLE: &str = concat!(
    "EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
    WHERE rl.user_id = t.requested_by AND r.title = ? AND ",
    platform::held_link!("rl"),
    ")"
);

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    title: String,
    hashtag: String,
    description: Option<String>,
    karma: Option<i32>,
    approval_status: String,
    rejection_reason: Option<String>,
    ig_id: Option<String>,
    ig_name: Option<String>,
    ig_code: Option<String>,
    ig_category: Option<String>,
    type_id: String,
    type_title: String,
    company_name: Option<String>,
    requested_by: Option<String>,
    requester_name: Option<String>,
    requested_at: Option<NaiveDateTime>,
    reviewed_by: Option<String>,
    reviewed_at: Option<NaiveDateTime>,
    created_by: Option<String>,
    created_at: NaiveDateTime,
    updated_by: Option<String>,
    updated_at: NaiveDateTime,
}

#[derive(Serialize)]
struct Ig<'a> {
    id: &'a str,
    name: Option<&'a str>,
    code: Option<&'a str>,
    category: Option<&'a str>,
}

#[derive(Serialize)]
struct IdTitle<'a> {
    id: &'a str,
    title: &'a str,
}

#[derive(Serialize)]
struct Person<'a> {
    id: &'a str,
    full_name: Option<&'a str>,
}

/// A row as `TaskAdminApprovalSerializer` writes it.
#[derive(Serialize)]
struct Item<'a> {
    id: &'a str,
    title: &'a str,
    hashtag: &'a str,
    description: Option<&'a str>,
    karma: Option<i32>,
    approval_status: &'a str,
    rejection_reason: Option<&'a str>,
    ig: Option<Ig<'a>>,
    r#type: IdTitle<'a>,
    company_name: Option<&'a str>,
    requested_by: Option<Person<'a>>,
    requested_at: Option<String>,
    reviewed_by: Option<&'a str>,
    reviewed_at: Option<String>,
    created_by: Option<&'a str>,
    created_at: String,
    updated_by: Option<&'a str>,
    updated_at: String,
}

impl<'a> From<&'a Row> for Item<'a> {
    fn from(r: &'a Row) -> Self {
        Self {
            id: &r.id,
            title: &r.title,
            hashtag: &r.hashtag,
            description: r.description.as_deref(),
            karma: r.karma,
            approval_status: &r.approval_status,
            rejection_reason: r.rejection_reason.as_deref(),
            ig: r.ig_id.as_deref().map(|id| Ig {
                id,
                name: r.ig_name.as_deref(),
                code: r.ig_code.as_deref(),
                category: r.ig_category.as_deref(),
            }),
            r#type: IdTitle { id: &r.type_id, title: &r.type_title },
            company_name: r.company_name.as_deref(),
            requested_by: r.requested_by.as_deref().map(|id| Person { id, full_name: r.requester_name.as_deref() }),
            requested_at: r.requested_at.map(drf_datetime),
            reviewed_by: r.reviewed_by.as_deref(),
            reviewed_at: r.reviewed_at.map(drf_datetime),
            created_by: r.created_by.as_deref(),
            created_at: drf_datetime(r.created_at),
            updated_by: r.updated_by.as_deref(),
            updated_at: drf_datetime(r.updated_at),
        }
    }
}

/// The query's filters for a caller with `roles`; `admin` (`task.review`)
/// sees every task.
fn filters(roles: &TaskRoles, admin: bool, raw: Option<&str>) -> Result<Where, ApiError> {
    let param = |key: &str| query_last(raw, key).filter(|v| !v.is_empty());
    let mut w = Where::default();
    w.and("t.is_deleted = 0", []);
    if !admin {
        let clusters: Vec<Arg> = roles.clusters().into_iter().map(Arg::Str).collect();
        w.and(format!("g.category IN ({})", marks(clusters.len())), clusters);
        w.and(IG_LEAD_TASK, []);
    }
    let status = query_last(raw, "approval_status").unwrap_or_else(|| "pending".into());
    if !status.is_empty() {
        if !APPROVAL_STATUSES.contains(&status.as_str()) {
            return Err(ApiError::bad(bad_status()));
        }
        w.and("t.approval_status = ?", [Arg::Str(status)]);
    }
    let not_ig_lead = format!("NOT {IG_LEAD_LOG}");
    match param("source").or_else(|| param("role")).as_deref() {
        Some("mentor") => {
            w.and(REQUESTER_HAS_ROLE, [Arg::Str("Mentor".into())]).and(&not_ig_lead, []);
        }
        Some("company") => {
            w.and(REQUESTER_HAS_ROLE, [Arg::Str("Company".into())]).and(&not_ig_lead, []);
        }
        Some("ig_lead") => {
            w.and(IG_LEAD_TASK, []);
        }
        Some("admin") => {
            w.and("t.requested_by IS NULL", []);
        }
        _ => {}
    }
    for (key, term) in [
        ("ig_id", "t.ig_id = ?"),
        ("level_id", "t.level_id = ?"),
        ("type_id", "t.type_id = ?"),
        ("requested_by", "t.requested_by = ?"),
    ] {
        if let Some(v) = param(key) {
            w.and(term, [Arg::Str(v)]);
        }
    }
    if let Some(cluster) = param("cluster") {
        w.and("g.category = ?", [Arg::Str(platform::py::strip(&cluster).to_owned())]);
    }
    if admin {
        if let Some(name) = param("company_name") {
            w.and("co.name LIKE ?", [Arg::Str(like_contains(&name))]);
        }
        if let Some(name) = param("mentor_name") {
            w.and("ru.full_name LIKE ?", [Arg::Str(like_contains(&name))]);
            w.and(REQUESTER_HAS_ROLE, [Arg::Str("Mentor".into())]);
        }
    }
    w.search(&SEARCHED, PageQuery::parse(raw).search.as_deref());
    Ok(w)
}

/// `GET dashboard/task/pending/`.
pub async fn pending(State(st): State<TasksState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let roles = TaskRoles::load(&st.core.permissions, user.id()).await?;
    let admin = st.core.permissions.everywhere(&user, Permission::TaskReview).await?;
    if !admin && roles.clusters().is_empty() {
        return Err(ApiError::Forbidden(NO_REVIEW.into()));
    }
    let w = filters(&roles, admin, raw.as_deref())?;
    let select = format!("{SELECT} {FROM}");
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SORT,
        tiebreak: "t.id",
        default_order: "t.created_at ASC, t.id ASC",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let tasks: Vec<Item<'_>> = page.rows.iter().map(Item::from).collect();
    Ok(envelope::ok_with(
        &Message::general("Tasks fetched successfully."),
        &json!({"tasks": tasks, "pagination": page.pagination}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(titles: &[&str]) -> TaskRoles {
        TaskRoles::from_titles(titles.iter().map(|t| (*t).to_owned()))
    }

    #[test]
    fn cluster_leads_see_only_ig_lead_tasks_of_their_clusters() {
        let w = filters(&roles(&["Coder ClusterIGLead"]), false, None).unwrap_or_default();
        assert!(w.sql().contains("g.category IN (?)") && w.sql().contains(IG_LEAD_TASK));
        assert_eq!(w.args()[0], Arg::Str("coder".into()));
        let w = filters(&roles(&[]), true, None).unwrap_or_default();
        assert!(!w.sql().contains("g.category IN"));
    }

    #[test]
    fn status_defaults_to_pending_and_is_checked() {
        let admin = roles(&[]);
        let w = filters(&admin, true, None).unwrap_or_default();
        assert!(w.args().contains(&Arg::Str("pending".into())));
        let w = filters(&admin, true, Some("approval_status=")).unwrap_or_default();
        assert!(!w.sql().contains("approval_status"));
        assert!(filters(&admin, true, Some("approval_status=PENDING")).is_err());
    }

    #[test]
    fn name_filters_are_for_admins() {
        let lead =
            filters(&roles(&["Coder ClusterIGLead"]), false, Some("company_name=x&mentor_name=y")).unwrap_or_default();
        assert!(!lead.sql().contains("co.name LIKE"));
        let admin = filters(&roles(&[]), true, Some("company_name=x&mentor_name=y")).unwrap_or_default();
        assert!(admin.sql().contains("co.name LIKE ?") && admin.sql().contains("ru.full_name LIKE ?"));
    }

    #[test]
    fn source_role_is_an_alias() {
        let admin = roles(&[]);
        let a = filters(&admin, true, Some("source=admin")).unwrap_or_default();
        let b = filters(&admin, true, Some("role=admin")).unwrap_or_default();
        assert_eq!(a.sql(), b.sql());
        assert!(a.sql().contains("t.requested_by IS NULL"));
    }
}

//! `GET dashboard/ig/tasks/`: the IG-lead tasks of the groups the caller
//! leads, newest first.
//!
//! Filters: `ig_id` (one of the caller's groups, else 403),
//! `approval_status` (checked), `cluster`, `level_id`, `type_id`,
//! `channel_id`, `created_by`, `active` (`true`/`1`, `false`/`0`).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where, marks};

use super::view::{FROM, Row, SELECT, item};
use crate::TasksState;
use crate::access::{TaskRoles, led_igs};
use crate::row::IG_LEAD_TASK;
use crate::rules::{APPROVAL_STATUSES, bad_status};
use crate::skills;

const SEARCHED: [&str; 7] =
    ["t.hashtag", "t.title", "t.description", "t.karma", "g.name", "ty.title", "t.approval_status"];

const SORT: SortMap = SortMap(&[
    ("hashtag", &["t.hashtag"]),
    ("title", &["t.title"]),
    ("karma", &["t.karma"]),
    ("ig", &["g.name"]),
    ("type", &["ty.title"]),
    ("approval_status", &["t.approval_status"]),
    ("created_at", &["t.created_at"]),
    ("updated_at", &["t.updated_at"]),
]);

/// The `active` filter's value; `Err` for text Django refuses.
fn active(text: &str) -> Result<bool, ApiError> {
    match platform::py::strip(text).to_lowercase().as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(ApiError::bad("Invalid active filter. Use 'true' or 'false'.")),
    }
}

/// The filters for a lead of the groups `led`.
fn filters(led: &[String], raw: Option<&str>) -> Result<Where, ApiError> {
    let param = |key: &str| query_last(raw, key).filter(|v| !v.is_empty());
    let mut w = Where::default();
    w.and("t.is_deleted = 0", []);
    if led.is_empty() {
        w.and("FALSE", []);
    } else {
        w.and(format!("t.ig_id IN ({})", marks(led.len())), led.iter().cloned().map(Arg::Str));
    }
    w.and(IG_LEAD_TASK, []);
    if let Some(ig) = param("ig_id") {
        if !led.contains(&ig) {
            return Err(ApiError::Forbidden(
                "You do not have permission to access tasks for this Interest Group.".into(),
            ));
        }
        w.and("t.ig_id = ?", [Arg::Str(ig)]);
    }
    if let Some(status) = param("approval_status") {
        if !APPROVAL_STATUSES.contains(&status.as_str()) {
            return Err(ApiError::bad(bad_status()));
        }
        w.and("t.approval_status = ?", [Arg::Str(status)]);
    }
    if let Some(cluster) = param("cluster") {
        w.and("g.category = ?", [Arg::Str(platform::py::strip(&cluster).to_owned())]);
    }
    for (key, term) in [
        ("level_id", "t.level_id = ?"),
        ("type_id", "t.type_id = ?"),
        ("channel_id", "t.channel_id = ?"),
        ("created_by", "t.created_by = ?"),
    ] {
        if let Some(v) = param(key) {
            w.and(term, [Arg::Str(v)]);
        }
    }
    if let Some(flag) = param("active") {
        w.and("t.active = ?", [Arg::Bool(active(&flag)?)]);
    }
    w.search(&SEARCHED, PageQuery::parse(raw).search.as_deref());
    Ok(w)
}

/// `GET dashboard/ig/tasks/`.
pub async fn list(State(st): State<TasksState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let roles = TaskRoles::load(&st.core.permissions, user.id()).await?;
    let led = led_igs(&st.core.pool, &roles).await?;
    if led.is_empty() && roles.lead_codes().is_empty() {
        return Err(ApiError::Forbidden("You do not have permission to access IG tasks.".into()));
    }
    let w = filters(&led, raw.as_deref())?;
    let select = format!("{SELECT} {FROM}");
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SORT,
        tiebreak: "t.id",
        default_order: "t.created_at DESC, t.id DESC",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
    let linked = skills::of_tasks(&st.core.pool, &ids).await?;
    let items: Vec<_> = page.rows.iter().map(|r| item(r, &linked)).collect();
    Ok(paged::respond(&items, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_reads_django_s_words() {
        assert!(active(" TRUE ").is_ok_and(|b| b));
        assert!(active("0").is_ok_and(|b| !b));
        assert!(active("yes").is_err());
    }

    #[test]
    fn filters_stay_inside_the_led_groups() {
        let led = vec!["g1".to_owned()];
        let w = filters(&led, Some("approval_status=pending&active=false")).unwrap_or_default();
        assert!(w.sql().contains("t.ig_id IN (?)") && w.sql().contains(IG_LEAD_TASK));
        assert!(w.args().contains(&Arg::Bool(false)));
        assert!(matches!(filters(&led, Some("ig_id=g2")), Err(ApiError::Forbidden(_))));
        assert!(filters(&led, Some("ig_id=g1")).is_ok());
        assert!(filters(&led, Some("approval_status=done")).is_err());
        assert!(filters(&[], None).unwrap_or_default().sql().contains("FALSE"));
    }
}

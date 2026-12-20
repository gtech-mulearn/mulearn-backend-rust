//! `GET dashboard/task/list/`: the live tasks in three sections, with or
//! without a login (a bad token is still refused: W2-TSK-12).
//!
//! - `start_journey`: no IG, no event, not an intern's task (`#intern-`
//!   hashtags, requesters with an active Intern or Intern Lead link).
//! - `become_expert`: company tasks and the tasks of the caller's IGs (or of
//!   the `ig_id` previewed).
//! - `events`: tasks of live events the caller may see.
//!
//! The campus rule holds in every section (W2-TSK-11: Django applied it to
//! `start_journey` only): a task tied to a college or school is listed only
//! to that campus's verified members; one with no organisation or a company
//! is listed to everyone. `completed` marks the tasks the caller has earned
//! approved karma for, read for the listed tasks only.

use std::collections::HashSet;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use events::visibility::{Viewer, condition};
use platform::auth::MaybeUserStrict;
use platform::envelope::{self, ApiResult};
use platform::pagination::query_last;
use platform::sql::{Arg, IDS, Where, fetch_in, marks};
use serde::Serialize;
use serde_json::json;
use sqlx::MySqlPool;

use crate::TasksState;

const FROM: &str = "FROM task_list t
    LEFT JOIN channel c ON c.id = t.channel_id
    JOIN task_type ty ON ty.id = t.type_id
    LEFT JOIN level l ON l.id = t.level_id
    LEFT JOIN interest_group g ON g.id = t.ig_id
    LEFT JOIN organization o ON o.id = t.org_id
    LEFT JOIN events ev ON ev.id = t.event_id";

const SELECT: &str = "SELECT t.id, t.hashtag, t.title, t.description, t.karma, c.name AS channel,
    c.discord_id, ty.title AS type_title, t.variable_karma <> 0 AS variable_karma, l.name AS level, g.name AS ig,
    t.event, t.event_id,
    (SELECT co.name FROM company co WHERE co.company_user_id = t.requested_by ORDER BY co.id LIMIT 1) AS company_name";

/// The requester has a company.
const COMPANY_TASK: &str = "EXISTS (SELECT 1 FROM company co WHERE co.company_user_id = t.requested_by)";

/// The requester holds an active Intern or Intern Lead link.
const INTERN_TASK: &str = "EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
    WHERE rl.user_id = t.requested_by AND rl.is_active = 1 AND r.title IN ('Intern', 'Intern Lead'))";

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    hashtag: String,
    title: String,
    description: Option<String>,
    karma: Option<i32>,
    channel: Option<String>,
    discord_id: Option<String>,
    type_title: String,
    variable_karma: bool,
    level: Option<String>,
    ig: Option<String>,
    event: Option<String>,
    event_id: Option<String>,
    company_name: Option<String>,
}

/// A row as `TaskListPublicSerializer` writes it.
#[derive(Serialize)]
struct Item<'a> {
    id: &'a str,
    hashtag: &'a str,
    title: &'a str,
    description: Option<&'a str>,
    karma: Option<i32>,
    channel: Option<&'a str>,
    discord_id: Option<&'a str>,
    r#type: &'a str,
    variable_karma: bool,
    level: Option<&'a str>,
    ig: Option<&'a str>,
    event: Option<&'a str>,
    event_id: Option<&'a str>,
    company_name: Option<&'a str>,
    completed: bool,
}

fn item<'a>(r: &'a Row, done: &HashSet<String>) -> Item<'a> {
    Item {
        id: &r.id,
        hashtag: &r.hashtag,
        title: &r.title,
        description: r.description.as_deref(),
        karma: r.karma,
        channel: r.channel.as_deref(),
        discord_id: r.discord_id.as_deref(),
        r#type: &r.type_title,
        variable_karma: r.variable_karma,
        level: r.level.as_deref(),
        ig: r.ig.as_deref(),
        event: r.event.as_deref(),
        event_id: r.event_id.as_deref(),
        company_name: r.company_name.as_deref(),
        completed: done.contains(&r.id),
    }
}

fn items<'a>(rows: &'a [Row], done: &HashSet<String>) -> Vec<Item<'a>> {
    rows.iter().map(|r| item(r, done)).collect()
}

/// Live tasks a viewer may see under the campus rule.
fn base(viewer: &Viewer) -> Where {
    let mut w = Where::default();
    w.and("t.active = 1 AND t.is_deleted = 0", []);
    match viewer {
        Viewer::User { orgs, .. } if !orgs.is_empty() => {
            let term = format!(
                "(t.org_id IS NULL OR o.org_type = 'Company'
                  OR (o.org_type IN ('College', 'School') AND t.org_id IN ({})))",
                marks(orgs.len())
            );
            w.and(term, orgs.iter().cloned().map(Arg::Str));
        }
        _ => {
            w.and("(t.org_id IS NULL OR o.org_type = 'Company')", []);
        }
    }
    w
}

/// `start_journey`'s filters.
fn start_journey(viewer: &Viewer) -> Where {
    let mut w = base(viewer);
    w.and("t.event_id IS NULL AND t.ig_id IS NULL", []);
    w.and("t.hashtag NOT LIKE '#intern-%' COLLATE utf8mb4_bin", []);
    w.and(format!("NOT {INTERN_TASK}"), []);
    w
}

/// `become_expert`'s filters: company tasks, or tasks of `user`'s active IGs
/// (`preview` replaces them).
fn become_expert(viewer: &Viewer, user: Option<&str>, preview: Option<String>) -> Where {
    let mut w = base(viewer);
    w.and("t.event_id IS NULL", []);
    match (preview, user) {
        (Some(ig), _) => w.and(format!("({COMPANY_TASK} OR t.ig_id = ?)"), [Arg::Str(ig)]),
        (None, Some(user)) => w.and(
            format!(
                "({COMPANY_TASK} OR t.ig_id IN (SELECT ig_id FROM user_ig_link WHERE user_id = ? AND is_active = 1))"
            ),
            [Arg::Str(user.to_owned())],
        ),
        (None, None) => w.and(COMPANY_TASK, []),
    };
    w
}

/// `events`' filters: tasks of live events the viewer may see.
fn events(viewer: &Viewer) -> Where {
    let mut seen = Where::default();
    seen.and("e.id = t.event_id AND e.deleted_at IS NULL AND e.status IN ('published', 'ongoing')", []);
    condition(viewer, &mut seen);
    let mut w = base(viewer);
    w.and(format!("EXISTS (SELECT 1 FROM events e WHERE {})", seen.sql()), seen.args().iter().cloned());
    w
}

async fn section(pool: &MySqlPool, w: &Where, order: &str) -> sqlx::Result<Vec<Row>> {
    let sql = format!("{SELECT} {FROM} WHERE {} ORDER BY {order}", w.sql());
    platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_all(pool).await
}

/// The listed tasks `user` has earned approved karma for.
async fn completed(pool: &MySqlPool, user: Option<&str>, ids: &[&str]) -> sqlx::Result<HashSet<String>> {
    let Some(user) = user else { return Ok(HashSet::new()) };
    let sql = format!(
        "SELECT DISTINCT task_id FROM karma_activity_log WHERE user_id = ? AND appraiser_approved = 1 AND task_id IN ({IDS})"
    );
    let rows: Vec<(String,)> = fetch_in(pool, &sql, &[Arg::Str(user.to_owned())], ids).await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

/// `GET dashboard/task/list/`.
pub async fn list(
    State(st): State<TasksState>,
    MaybeUserStrict(user): MaybeUserStrict,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let viewer = Viewer::of(pool, user.as_ref()).await?;
    let user_id = user.as_ref().map(platform::auth::AuthUser::id);
    let preview = query_last(raw.as_deref(), "ig_id").filter(|v| !v.is_empty());
    let by_level = "l.level_order, t.title, t.id";
    let start = section(pool, &start_journey(&viewer), by_level).await?;
    let expert = section(pool, &become_expert(&viewer, user_id, preview), by_level).await?;
    let event = section(pool, &events(&viewer), "ev.title, t.title, t.id").await?;
    let ids: Vec<&str> = start.iter().chain(&expert).chain(&event).map(|r| r.id.as_str()).collect();
    let done = completed(pool, user_id, &ids).await?;
    Ok(envelope::ok(&json!({
        "start_journey": items(&start, &done),
        "become_expert": items(&expert, &done),
        "events": items(&event, &done),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member() -> Viewer {
        Viewer::User { orgs: vec!["c1".into()], igs: vec![] }
    }

    #[test]
    fn the_campus_rule_holds_for_every_viewer() {
        let anon = base(&Viewer::Anonymous);
        assert!(anon.sql().contains("(t.org_id IS NULL OR o.org_type = 'Company')") && anon.args().is_empty());
        let w = base(&member());
        assert!(w.sql().contains("t.org_id IN (?)"));
        assert_eq!(w.args(), [Arg::Str("c1".into())]);
        for section in [start_journey(&member()), become_expert(&member(), Some("u"), None), events(&member())] {
            assert!(section.sql().contains("o.org_type IN ('College', 'School')"), "W2-TSK-11");
        }
    }

    #[test]
    fn sections_pick_their_tasks() {
        let s = start_journey(&Viewer::Anonymous).sql();
        assert!(s.contains("t.ig_id IS NULL") && s.contains("#intern-") && s.contains("NOT EXISTS"));
        let e = become_expert(&Viewer::Anonymous, None, Some("g1".into()));
        assert!(e.sql().contains("t.ig_id = ?") && e.args().contains(&Arg::Str("g1".into())));
        let e = become_expert(&member(), Some("u1"), None);
        assert!(e.sql().contains("user_ig_link") && e.args().contains(&Arg::Str("u1".into())));
        assert!(!become_expert(&Viewer::Anonymous, None, None).sql().contains("t.ig_id"));
        assert!(events(&Viewer::Anonymous).sql().contains("e.status IN ('published', 'ongoing')"));
    }

    #[test]
    fn items_keep_the_serializer_s_order() {
        let row = Row {
            id: "t1".into(),
            hashtag: "#h".into(),
            title: "T".into(),
            description: None,
            karma: Some(5),
            channel: None,
            discord_id: None,
            type_title: "Task".into(),
            variable_karma: false,
            level: None,
            ig: None,
            event: None,
            event_id: None,
            company_name: Some("Acme".into()),
        };
        let done: HashSet<String> = ["t1".to_owned()].into();
        let v = serde_json::to_value(item(&row, &done)).unwrap_or_default();
        let keys: Vec<&str> = v.as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
        assert_eq!(keys.first().copied(), Some("id"));
        assert_eq!(keys.last().copied(), Some("completed"));
        assert_eq!((v["completed"].clone(), v["type"].clone()), (json!(true), json!("Task")));
        assert!(!item(&row, &HashSet::new()).completed);
    }
}

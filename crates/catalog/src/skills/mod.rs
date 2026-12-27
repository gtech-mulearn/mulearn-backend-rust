//! Skills (`api/dashboard/skill/skill_views.py`): the tags tasks, projects,
//! job rules and achievements name.
//!
//! | Route (`dashboard/skill/…`) | Methods | Access | Django view |
//! |---|---|---|---|
//! | `` (the prefix) | GET | login | `SkillListAPI` |
//! | `create/` | POST | `catalog.create` | `SkillCreateAPI` |
//! | `dropdown/` | GET | login | `SkillDropdownAPI` |
//! | `{skill_id}/` | GET; PUT, DELETE | login; `catalog.edit`, `catalog.delete` | `SkillDetailAPI` |
//! | `{skill_id}/tasks/` | GET | login | `SkillTasksAPI` |
//!
//! Reads are in [`read`], writes in [`write`]. An unknown id is Django's
//! `get_object_or_404` answer, 404 [`UNKNOWN`]. The dropdown is cached 60 s
//! ([`crate::lists::Dropdowns`]); a write through this instance drops it.

pub mod read;
pub mod write;

use axum::Router;
use axum::routing::{get, post};
use chrono::NaiveDateTime;
use platform::envelope::ApiError;
use platform::in_use::{self, Use};
use platform::time::drf_datetime;
use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};
use sqlx::MySqlConnection;

use crate::CatalogState;

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/dashboard/skill";

/// An unknown skill id: the deployed DRF turns `get_object_or_404`'s
/// `Http404` into `NotFound` with its default text, not the model's message.
pub const UNKNOWN: &str = "Not found.";

/// The audit rows' table.
pub const ENTITY: &str = "skill";

/// The dropdown's rows: the active skills by name, then id (Django ordered
/// by name alone, which is unique, so the order is the same).
pub const DROPDOWN_SQL: &str = "SELECT id, name, code FROM skill WHERE is_active = 1 ORDER BY name, id";

/// The skill columns, in `SkillSerializer`'s order, on `skill s`.
macro_rules! columns {
    () => {
        "s.id, s.name, s.code, s.description, s.icon, s.is_active, s.created_at, s.updated_at"
    };
}
pub(crate) use columns;

/// One `skill` row.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Skill {
    id: String,
    name: String,
    code: String,
    description: Option<String>,
    icon: Option<String>,
    is_active: Option<bool>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

impl Skill {
    /// The fields an edit may change, as JSON: what its audit row compares.
    fn editable(&self) -> serde_json::Value {
        serde_json::json!({
            "name": self.name, "code": self.code, "description": self.description,
            "icon": self.icon, "is_active": self.is_active,
        })
    }
}

/// `SkillSerializer`: `{id, name, code, description, icon, is_active,
/// created_at, updated_at}`, with the detail's `task_count` after them when set.
#[derive(Debug)]
pub struct Item<'a> {
    skill: &'a Skill,
    task_count: Option<i64>,
}

impl Serialize for Item<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let k = self.skill;
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("id", &k.id)?;
        m.serialize_entry("name", &k.name)?;
        m.serialize_entry("code", &k.code)?;
        m.serialize_entry("description", &k.description)?;
        m.serialize_entry("icon", &k.icon)?;
        m.serialize_entry("is_active", &k.is_active)?;
        m.serialize_entry("created_at", &drf_datetime(k.created_at))?;
        m.serialize_entry("updated_at", &drf_datetime(k.updated_at))?;
        if let Some(n) = self.task_count {
            m.serialize_entry("task_count", &n)?;
        }
        m.end()
    }
}

/// `skill` as the list and the writes show it.
pub fn item(skill: &Skill) -> Item<'_> {
    Item { skill, task_count: None }
}

/// A dropdown row: `{id, name, code}`.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Choice {
    id: String,
    name: String,
    code: String,
}

/// The columns that name a skill (each with a foreign key that would
/// cascade a delete into it).
pub const LINKS: [Use; 2] = [
    Use { label: "tasks", table: "task_skill_link", column: "skill_id" },
    Use { label: "projects", table: "project_skill_link", column: "skill_id" },
];

/// The rules that name a skill in a value, without a foreign key: a job
/// rule's `rule_value` and an achievement rule's `conditions.skill_id`.
pub const RULES: [(&str, &str); 2] = [
    ("job rules", "SELECT COUNT(*) FROM company_job_rules WHERE rule_type = 'skill' AND rule_value = ?"),
    (
        "achievement rules",
        "SELECT COUNT(*) FROM achievement_rule WHERE rule_type = 'skill' AND conditions ->> '$.skill_id' = ?",
    ),
];

/// The one query that counts every use of a skill: [`LINKS`], then [`RULES`].
///
/// ```
/// let sql = catalog::skills::uses_sql();
/// assert!(sql.starts_with("SELECT (SELECT COUNT(*) FROM `task_skill_link` WHERE `skill_id` = ?), "));
/// assert!(sql.ends_with("conditions ->> '$.skill_id' = ?)"));
/// assert_eq!(sql.matches('?').count(), 4);
/// ```
pub fn uses_sql() -> String {
    let rules: Vec<String> = RULES.iter().map(|(_, sql)| format!("({sql})")).collect();
    format!("{}, {}", in_use::count_sql(&LINKS), rules.join(", "))
}

/// How many rows of each use name skill `id`, labelled, in [`uses_sql`] order.
async fn uses(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Vec<(&'static str, i64)>> {
    let labels = LINKS.iter().map(|u| u.label).chain(RULES.iter().map(|(label, _)| *label));
    let mut q = sqlx::query(sqlx::AssertSqlSafe(uses_sql()));
    for _ in 0..LINKS.len() + RULES.len() {
        q = q.bind(id.to_owned());
    }
    let row = q.fetch_one(conn).await?;
    labels.enumerate().map(|(i, label)| Ok((label, sqlx::Row::try_get::<i64, _>(&row, i)?))).collect()
}

/// The refusal of a delete while anything uses the skill, or `None`: ADR
/// 0023's sentence, then a pointer to deactivating it.
///
/// ```
/// use catalog::skills::in_use_refusal;
/// assert_eq!(in_use_refusal(&[("tasks", 0), ("projects", 0)]), None);
/// assert_eq!(
///     in_use_refusal(&[("tasks", 2), ("projects", 0), ("job rules", 1)]).as_deref(),
///     Some("This skill is in use (tasks: 2, job rules: 1) and cannot be deleted. Deactivate it instead.")
/// );
/// ```
pub fn in_use_refusal(counts: &[(&str, i64)]) -> Option<String> {
    in_use::refusal("skill", counts).map(|text| format!("{text} Deactivate it instead."))
}

/// Skill `id`, locked until the transaction ends, or [`UNKNOWN`].
async fn lock(conn: &mut MySqlConnection, id: &str) -> Result<Skill, ApiError> {
    let sql = concat!("SELECT ", columns!(), " FROM skill s WHERE s.id = ? FOR UPDATE");
    let found: Option<Skill> = sqlx::query_as(sql).bind(id).fetch_optional(conn).await?;
    found.ok_or_else(|| ApiError::NotFoundText(UNKNOWN.to_owned()))
}

/// The skill routes. `create/` and `dropdown/` are literal paths, matched
/// before `{skill_id}/`, as in Django's URL list.
pub fn router() -> Router<CatalogState> {
    let p = PREFIX;
    Router::new()
        .route(&format!("{p}/"), get(read::list))
        .route(&format!("{p}/create/"), post(write::create))
        .route(&format!("{p}/dropdown/"), get(read::dropdown))
        .route(&format!("{p}/{{skill_id}}/"), get(read::one).put(write::edit).delete(write::remove))
        .route(&format!("{p}/{{skill_id}}/tasks/"), get(read::tasks))
}

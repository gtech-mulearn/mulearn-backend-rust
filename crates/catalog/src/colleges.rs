//! `GET dashboard/college/` and `dashboard/college/{id}/`
//! (`college_view.py::CollegeApi`): colleges, paged, each with its figures.
//!
//! - `search` matches the college name. `sortBy=org` sorts by name, then id;
//!   without a known `sortBy`, by id (W1-B21: Django sorted `org` by the
//!   organisation's id, and left an unknown key unordered).
//! - The `{id}` route is the same paged list holding at most the college
//!   whose row id is `{id}` (W1-B21: Django names it `college_code`).
//! - The figures of the whole page come from four set queries on one
//!   connection ([`Figures::load`]), so a page of up to 1000 colleges holds
//!   one pool connection. "Increased" means the last 30 days.

use std::collections::HashMap;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::{Duration, NaiveDateTime, Utc};
use platform::bind_args;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::search::any_contains;
use platform::sql::{Arg, marks};
use serde::Serialize;
use serde_json::Value;
use sqlx::mysql::MySqlRow;
use sqlx::{FromRow, MySqlConnection, MySqlPool};

use crate::CatalogState;

/// `sort_fields` of `CollegeApi`, by what the value is (W1-B21).
pub const SORT: SortMap = SortMap(&[("org", &["o.title"])]);

const LIST: List<'static> = List {
    count_from: "FROM college c JOIN organization o ON o.id = c.org_id",
    select: "SELECT c.id, c.level, c.org_id, o.title FROM college c JOIN organization o ON o.id = c.org_id",
    sort: SORT,
    tiebreak: "c.id",
    default_order: "c.id ASC",
};

/// How far back the "increased" figures look.
const RECENT_DAYS: i64 = 30;

#[derive(FromRow)]
struct CollegeRow {
    id: String,
    level: i32,
    org_id: String,
    title: String,
}

/// Verified members of each college, and those who joined lately.
const MEMBERS: &str = "SELECT l.org_id, COUNT(DISTINCT l.user_id),
        COUNT(DISTINCT CASE WHEN l.created_at >= ? THEN l.user_id END)
    FROM user_organization_link l
    WHERE l.verified = 1 AND l.org_id IN ({orgs}) GROUP BY l.org_id";

/// Verified alumni memberships of students. Django joined the role links,
/// so a user with two Student links counted twice (W1-B46); each counts once.
const ALUMNI: &str = "SELECT l.org_id, COUNT(*)
    FROM user_organization_link l JOIN organization o ON o.id = l.org_id
    WHERE l.verified = 1 AND l.is_alumni = 1 AND o.org_type = 'College' AND l.org_id IN ({orgs})
      AND EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                  WHERE rl.user_id = l.user_id AND r.title = 'Student')
    GROUP BY l.org_id";

/// Learning circles of each college, and those created lately.
const CIRCLES: &str = "SELECT lc.org_id, COUNT(*), COUNT(CASE WHEN lc.created_at >= ? THEN 1 END)
    FROM learning_circle lc WHERE lc.org_id IN ({orgs}) GROUP BY lc.org_id";

/// Approved karma of each college's verified members, each member once per
/// college, and the part earned lately.
const KARMA: &str = "SELECT m.org_id, CAST(SUM(k.karma) AS SIGNED),
        CAST(SUM(CASE WHEN k.created_at >= ? THEN k.karma END) AS SIGNED)
    FROM (SELECT DISTINCT l.org_id, l.user_id FROM user_organization_link l
          JOIN organization o ON o.id = l.org_id
          WHERE l.verified = 1 AND o.org_type = 'College' AND l.org_id IN ({orgs})) m
    JOIN karma_activity_log k ON k.user_id = m.user_id AND k.appraiser_approved = 1
    GROUP BY m.org_id";

/// One figure and its last-30-days part, per organisation id.
type Pairs = HashMap<String, (i64, i64)>;

/// The figures of one page of colleges.
#[derive(Debug, Default)]
struct Figures {
    members: Pairs,
    alumni: HashMap<String, i64>,
    circles: Pairs,
    karma: Pairs,
}

/// Runs one `GROUP BY` figure query over `orgs`: `since` binds the first `?`
/// when given, the ids fill `{orgs}`.
async fn grouped<R>(
    conn: &mut MySqlConnection,
    sql: &str,
    since: Option<NaiveDateTime>,
    orgs: &[&str],
) -> sqlx::Result<Vec<R>>
where
    R: for<'r> FromRow<'r, MySqlRow> + Send + Unpin,
{
    let sql = sql.replace("{orgs}", &marks(orgs.len()));
    let mut args: Vec<Arg> = since.map(Arg::Time).into_iter().collect();
    args.extend(orgs.iter().map(|id| Arg::Str((*id).to_owned())));
    bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args).fetch_all(conn).await
}

fn pairs(rows: Vec<(String, i64, i64)>) -> Pairs {
    rows.into_iter().map(|(org, all, recent)| (org, (all, recent))).collect()
}

impl Figures {
    /// The figures of the colleges whose organisations are `orgs`.
    async fn load(pool: &MySqlPool, orgs: &[&str], now: NaiveDateTime) -> sqlx::Result<Self> {
        if orgs.is_empty() {
            return Ok(Self::default());
        }
        let since = Some(now - Duration::days(RECENT_DAYS));
        let mut conn = pool.acquire().await?;
        let members = grouped::<(String, i64, i64)>(&mut conn, MEMBERS, since, orgs).await?;
        let alumni = grouped::<(String, i64)>(&mut conn, ALUMNI, None, orgs).await?;
        let circles = grouped::<(String, i64, i64)>(&mut conn, CIRCLES, since, orgs).await?;
        let karma = grouped::<(String, i64, Option<i64>)>(&mut conn, KARMA, since, orgs).await?;
        Ok(Self {
            members: pairs(members),
            alumni: alumni.into_iter().collect(),
            circles: pairs(circles),
            karma: karma.into_iter().map(|(org, all, recent)| (org, (all, recent.unwrap_or(0)))).collect(),
        })
    }

    fn item<'a>(&self, c: &'a CollegeRow) -> Item<'a> {
        let pair = |map: &Pairs| map.get(&c.org_id).copied().unwrap_or_default();
        let (member_count, no_of_members_increased) = pair(&self.members);
        let (lc_count, no_of_lc_increased) = pair(&self.circles);
        let (total_karma_gained, total_karma_increased) = pair(&self.karma);
        Item {
            id: &c.id,
            level: c.level,
            org: &c.title,
            number_of_members: Members { member_count, no_of_members_increased },
            total_karma: Karma {
                total_karma_gained,
                total_karma_increased,
                increased_percentage: percentage(total_karma_increased, total_karma_gained),
            },
            no_of_lc: Circles { lc_count, no_of_lc_increased },
            no_of_alumni: self.alumni.get(&c.org_id).copied().unwrap_or(0),
        }
    }
}

/// Python's `part / whole * 100` (a float), or the integer 0 when `whole`
/// is 0, as `get_total_karma` answers.
fn percentage(part: i64, whole: i64) -> Value {
    if whole == 0 { Value::from(0) } else { Value::from(part as f64 / whole as f64 * 100.0) }
}

#[derive(Serialize)]
struct Members {
    member_count: i64,
    no_of_members_increased: i64,
}

#[derive(Serialize)]
struct Karma {
    total_karma_gained: i64,
    total_karma_increased: i64,
    increased_percentage: Value,
}

#[derive(Serialize)]
struct Circles {
    lc_count: i64,
    no_of_lc_increased: i64,
}

/// One row of `CollegeListSerializer`.
#[derive(Serialize)]
struct Item<'a> {
    id: &'a str,
    level: i32,
    org: &'a str,
    number_of_members: Members,
    total_karma: Karma,
    no_of_lc: Circles,
    no_of_alumni: i64,
}

async fn page(st: &CatalogState, raw: Option<&str>, id: Option<String>) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let mut terms = vec!["TRUE".to_owned()];
    let mut args = Vec::new();
    if let Some(id) = id {
        terms.push("c.id = ?".to_owned());
        args.push(Arg::Str(id));
    }
    if let Some(search) = PageQuery::parse(raw).search {
        let (sql, patterns) = any_contains(&["o.title"], &search);
        terms.push(sql);
        args.extend(patterns);
    }
    let page = LIST.fetch::<CollegeRow>(pool, raw, &terms.join(" AND "), &args).await?;
    let orgs: Vec<&str> = page.rows.iter().map(|c| c.org_id.as_str()).collect();
    let figures = Figures::load(pool, &orgs, Utc::now().naive_utc()).await?;
    let data: Vec<Item<'_>> = page.rows.iter().map(|c| figures.item(c)).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET dashboard/college/`.
pub async fn list(State(st): State<CatalogState>, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    page(&st, raw.as_deref(), None).await
}

/// `GET dashboard/college/{id}/`.
pub async fn one(
    State(st): State<CatalogState>,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    page(&st, raw.as_deref(), Some(id)).await
}

#[cfg(test)]
mod tests {
    use super::percentage;
    use serde_json::json;

    #[test]
    fn percentage_is_python_division() {
        assert_eq!(percentage(1, 4), json!(25.0));
        assert_eq!(percentage(0, 7), json!(0.0));
        assert_eq!(percentage(3, 0), json!(0));
        assert_eq!(percentage(1, 3).to_string(), "33.33333333333333");
        assert_eq!(percentage(-2, 8), json!(-25.0));
    }
}

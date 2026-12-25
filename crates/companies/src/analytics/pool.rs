//! `GET talent-pool/analytics/` and `GET talent-pool/insights/` (Django
//! `_talent_pool_payload`, `CompanyTalentPoolAnalyticsAPIView` and
//! `CompanyTalentPoolInsightsAPIView`), over the pool of
//! [`super::learners`].
//!
//! The analytics are `{total_learners, level_distribution,
//! top_interest_groups}`: every level by order with its share of the pool,
//! and the five groups with the most active learners. The insights are the
//! ten skills and ten colleges with the most learners, or with
//! `export=csv` the same as a plain CSV file. Ties go to the lower id.

use axum::extract::{RawQuery, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use platform::auth::AuthUser;
use platform::csv_export::line;
use platform::envelope::{ApiResult, Message, ok, ok_with};
use platform::pagination::query_last;
use platform::sql::Where;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::{actor, learners};
use crate::CompaniesState;
use crate::impact::round2;

#[derive(sqlx::FromRow)]
struct Band {
    id: String,
    name: String,
    level_order: i32,
    n: i64,
}

#[derive(sqlx::FromRow)]
struct Group {
    ig_id: String,
    name: String,
    learner_count: i64,
    total_karma: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct Ranked {
    id: String,
    name: Option<String>,
    learner_count: i64,
}

async fn count(conn: &mut MySqlConnection, w: &Where) -> sqlx::Result<i64> {
    let sql = format!("SELECT COUNT(*) FROM `user` u WHERE {}", w.sql());
    platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned()).fetch_one(conn).await
}

/// A level's share of `total`: 0 for an empty pool, else a percentage to
/// two places.
///
/// ```
/// use companies::analytics::pool::share;
/// assert_eq!(share(1, 3), serde_json::json!(33.33));
/// assert_eq!(share(0, 0), serde_json::json!(0));
/// ```
pub fn share(count: i64, total: i64) -> Value {
    if total == 0 { json!(0) } else { json!(round2(count as f64 / total as f64 * 100.0)) }
}

/// `_talent_pool_payload` for the pool `w`.
///
/// # Errors
/// A failed query.
pub async fn payload(conn: &mut MySqlConnection, w: &Where) -> sqlx::Result<Value> {
    let total = count(&mut *conn, w).await?;
    let sql = format!(
        "SELECT lv.id, lv.name, lv.level_order, CAST(COUNT(x.uid) AS SIGNED) AS n FROM level lv
           LEFT JOIN (SELECT ul.level_id, ul.user_id AS uid FROM user_lvl_link ul JOIN `user` u ON u.id = ul.user_id
                       WHERE {}) x ON x.level_id = lv.id
          GROUP BY lv.id, lv.name, lv.level_order ORDER BY lv.level_order, lv.id",
        w.sql()
    );
    let levels: Vec<Band> = platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
        .fetch_all(&mut *conn)
        .await?;
    let sql = format!(
        "SELECT g.ig_id, i.name, COUNT(DISTINCT g.user_id) AS learner_count, CAST(SUM(wl.karma) AS SIGNED) AS total_karma
           FROM user_ig_link g JOIN interest_group i ON i.id = g.ig_id JOIN `user` u ON u.id = g.user_id
           LEFT JOIN wallet wl ON wl.user_id = g.user_id
          WHERE g.is_active = 1 AND {}
          GROUP BY g.ig_id, i.name ORDER BY learner_count DESC, g.ig_id LIMIT 5",
        w.sql()
    );
    let groups: Vec<Group> = platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
        .fetch_all(&mut *conn)
        .await?;
    let levels: Vec<Value> = levels
        .iter()
        .map(|l| {
            json!({
                "level_id": l.id, "level_name": l.name, "level_order": l.level_order,
                "count": l.n, "percentage": share(l.n, total),
            })
        })
        .collect();
    let groups: Vec<Value> = groups
        .iter()
        .map(|g| {
            json!({
                "ig_id": g.ig_id, "name": g.name, "learner_count": g.learner_count,
                "total_karma": g.total_karma.unwrap_or(0),
            })
        })
        .collect();
    Ok(json!({"total_learners": total, "level_distribution": levels, "top_interest_groups": groups}))
}

/// `GET talent-pool/analytics/`.
pub async fn analytics(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let raw = raw.as_deref();
    actor(&st.core.pool, user.id(), raw).await?;
    let w = learners(raw)?;
    let mut conn = st.core.pool.acquire().await?;
    let data = payload(&mut conn, &w).await?;
    Ok(ok_with(&Message::general("Talent pool analytics fetched successfully"), &data))
}

async fn ranked(conn: &mut MySqlConnection, w: &Where, skills: bool) -> sqlx::Result<Vec<Ranked>> {
    let sql = if skills {
        "SELECT p.skill_id AS id, s.name, COUNT(DISTINCT p.user_id) AS learner_count
           FROM user_skill_progress p JOIN `user` u ON u.id = p.user_id LEFT JOIN skill s ON s.id = p.skill_id
          WHERE {w} GROUP BY p.skill_id, s.name ORDER BY learner_count DESC, p.skill_id LIMIT 10"
    } else {
        "SELECT l.org_id AS id, o.title AS name, COUNT(DISTINCT l.user_id) AS learner_count
           FROM user_organization_link l JOIN organization o ON o.id = l.org_id JOIN `user` u ON u.id = l.user_id
          WHERE o.org_type = 'College' AND {w} GROUP BY l.org_id, o.title ORDER BY learner_count DESC, l.org_id LIMIT 10"
    };
    let sql = sql.replace("{w}", &w.sql());
    platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned()).fetch_all(conn).await
}

/// The insights file: the pool's size, then the skills, then the colleges,
/// a blank row between, as Django's `csv.writer` wrote it.
///
/// ```
/// use companies::analytics::pool::insights_csv;
/// let text = insights_csv(2, &[("Rust".into(), 2)], &[("MEC, Kochi".into(), 1)]);
/// assert_eq!(text, "Total Learners,2\r\n\r\nTop Skills,Learner Count\r\nRust,2\r\n\r\nTop Colleges,Learner Count\r\n\"MEC, Kochi\",1\r\n");
/// ```
pub fn insights_csv(total: i64, skills: &[(String, i64)], colleges: &[(String, i64)]) -> String {
    let mut out = line(&["Total Learners".into(), total.to_string()]);
    for (title, rows) in [("Top Skills", skills), ("Top Colleges", colleges)] {
        out.push_str(&line(&[]));
        out.push_str(&line(&[title.into(), "Learner Count".into()]));
        for (name, n) in rows {
            out.push_str(&line(&[name.clone(), n.to_string()]));
        }
    }
    out
}

/// `GET talent-pool/insights/`.
pub async fn insights(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let raw = raw.as_deref();
    actor(&st.core.pool, user.id(), raw).await?;
    let w = learners(raw)?;
    let mut conn = st.core.pool.acquire().await?;
    let skills = ranked(&mut conn, &w, true).await?;
    let colleges = ranked(&mut conn, &w, false).await?;
    let total = count(&mut conn, &w).await?;
    let skill_name = |s: &Ranked| s.name.clone().unwrap_or_else(|| s.id.clone());
    if query_last(raw, "export").is_some_and(|e| e.to_lowercase() == "csv") {
        let pairs = |rows: &[Ranked], name: &dyn Fn(&Ranked) -> String| -> Vec<(String, i64)> {
            rows.iter().map(|r| (name(r), r.learner_count)).collect()
        };
        let college_name = |c: &Ranked| c.name.clone().unwrap_or_default();
        let text = insights_csv(total, &pairs(&skills, &skill_name), &pairs(&colleges, &college_name));
        let disposition = "attachment; filename=\"talent_pool_insights.csv\"";
        return Ok(([(CONTENT_TYPE, "text/csv"), (CONTENT_DISPOSITION, disposition)], text).into_response());
    }
    let skills: Vec<Value> = skills
        .iter()
        .map(|s| json!({"skill_id": s.id, "skill_name": skill_name(s), "learner_count": s.learner_count}))
        .collect();
    let colleges: Vec<Value> = colleges
        .iter()
        .map(|c| json!({"college_id": c.id, "college_name": c.name, "learner_count": c.learner_count}))
        .collect();
    Ok(ok(&json!({"total_learners": total, "top_skills": skills, "top_colleges": colleges})))
}

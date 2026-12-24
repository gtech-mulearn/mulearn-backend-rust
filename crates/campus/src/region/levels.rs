//! `GET student-level/`: Django's `ZonalStudentLevelStatusAPI` / `DistrictStudentLevelStatusAPI`.
//!
//! Every level with the number of the region's members at it, ordered by `level_order` (Django sent
//! `Level.objects.all()` in database order: W3-ZD-7) and counted over members ([`Scope::members`]; Django
//! counted every user with any College link there, verified or not: W3-ZD-4). One query.

use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use serde::Serialize;
use sqlx::{FromRow, MySqlPool};

use super::{Kind, home_of};
use crate::CampusState;
use crate::scope::Scope;

/// One level's count, in Django's keys.
#[derive(Debug, Clone, PartialEq, Eq, FromRow, Serialize)]
pub struct LevelCount {
    /// `level.level_order`.
    pub level_order: i32,
    /// Members at that level.
    pub students_count: i64,
}

/// The query: every level, joined to the members' counts per level (`user_lvl_link.user_id` is unique, so a
/// member is at one level at most).
///
/// ```
/// use campus::region::levels::sql;
/// use campus::scope::Scope;
/// let q = sql(&Scope::Zone("z".into()));
/// assert!(q.starts_with("SELECT lv.level_order, CAST(COALESCE(c.n, 0) AS SIGNED) AS students_count FROM level lv LEFT JOIN"));
/// assert!(q.ends_with("GROUP BY ul.level_id) c ON c.level_id = lv.id ORDER BY lv.level_order, lv.id"));
/// ```
pub fn sql(scope: &Scope) -> String {
    format!(
        "SELECT lv.level_order, CAST(COALESCE(c.n, 0) AS SIGNED) AS students_count FROM level lv LEFT JOIN \
         (SELECT ul.level_id, COUNT(*) AS n FROM user_lvl_link ul JOIN `user` u ON u.id = ul.user_id WHERE {} \
         GROUP BY ul.level_id) c ON c.level_id = lv.id ORDER BY lv.level_order, lv.id",
        scope.members().sql()
    )
}

/// Every level's member count in `scope`.
///
/// # Errors
/// A failed query.
pub async fn counts(pool: &MySqlPool, scope: &Scope) -> sqlx::Result<Vec<LevelCount>> {
    let members = scope.members();
    platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql(scope))), members.args().iter().cloned())
        .fetch_all(pool)
        .await
}

/// `GET student-level/`.
pub async fn read(kind: Kind, st: &CampusState, user: &AuthUser) -> ApiResult<Response> {
    let home = home_of(st, user, kind).await?;
    Ok(envelope::ok(&counts(&st.core.pool, &kind.scope(&home)).await?))
}

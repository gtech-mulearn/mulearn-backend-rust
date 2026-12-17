//! Mentor boards for one interest group, campus or company.
//!
//! Mentors with an active, approved scope grant are ranked by completed
//! sessions of that scope, then wallet karma. Two fixes over Django: ties end
//! on the user id (Django's order changed between requests), and suspended
//! mentors are left out.

use platform::media::{MediaStore, Picture};
use serde::Serialize;
use sqlx::MySqlPool;

/// Which mentor board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// `/ig-mentor/<ig_id>/`
    Ig,
    /// `/campus-mentor/<campus_id>/`
    Campus,
    /// `/company-mentor/<company_id>/`
    Company,
}

impl Scope {
    fn grant(self) -> &'static str {
        match self {
            Self::Ig => "IG_MENTOR",
            Self::Campus => "CAMPUS_MENTOR",
            Self::Company => "COMPANY_MENTOR",
        }
    }

    fn session(self) -> &'static str {
        match self {
            Self::Ig => "IG_SESSION",
            Self::Campus => "CAMPUS_SESSION",
            Self::Company => "COMPANY_SESSION",
        }
    }

    /// Django's answer when the IG, campus or company does not exist.
    pub fn missing(self) -> &'static str {
        match self {
            Self::Ig => "Interest Group not found",
            Self::Campus => "Campus not found",
            Self::Company => "Company not found",
        }
    }

    fn name_key(self) -> &'static str {
        match self {
            Self::Ig => "ig_name",
            Self::Campus => "campus_name",
            Self::Company => "company_name",
        }
    }
}

#[derive(sqlx::FromRow)]
struct MentorRow {
    mentor_id: String,
    mentor_name: String,
    total_karma: i64,
    completed_sessions: i64,
}

/// One board row; `scope_key` holds the IG, campus or company name.
#[derive(Debug)]
pub struct MentorOut {
    mentor_id: String,
    mentor_name: String,
    profile_pic: Option<String>,
    scope_key: &'static str,
    scope_name: String,
    total_karma: i64,
    completed_sessions: i64,
    rank: usize,
}

impl Serialize for MentorOut {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(7))?;
        m.serialize_entry("mentor_id", &self.mentor_id)?;
        m.serialize_entry("mentor_name", &self.mentor_name)?;
        m.serialize_entry("profile_pic", &self.profile_pic)?;
        m.serialize_entry(self.scope_key, &self.scope_name)?;
        m.serialize_entry("total_karma", &self.total_karma)?;
        m.serialize_entry("completed_sessions", &self.completed_sessions)?;
        m.serialize_entry("rank", &self.rank)?;
        m.end()
    }
}

/// The scope's entity id for sessions and grants, and its display name;
/// `None` when it does not exist (Django's "... not found" answers).
async fn resolve(pool: &MySqlPool, scope: Scope, id: &str) -> sqlx::Result<Option<(String, String)>> {
    let row: Option<(String, Option<String>)> = match scope {
        Scope::Ig => {
            sqlx::query_as("SELECT id, name FROM interest_group WHERE id = ?").bind(id).fetch_optional(pool).await?
        }
        Scope::Campus => {
            sqlx::query_as("SELECT id, title FROM organization WHERE id = ? AND org_type = 'College'")
                .bind(id)
                .fetch_optional(pool)
                .await?
        }
        Scope::Company => {
            let r: Option<(Option<String>, String)> =
                sqlx::query_as("SELECT org_id, name FROM company WHERE id = ? AND status = 'verified' LIMIT 1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?;
            r.and_then(|(org, name)| org.filter(|o| !o.is_empty()).map(|o| (o, Some(name))))
        }
    };
    Ok(row.map(|(entity, name)| (entity, name.unwrap_or_default())))
}

/// The full board for one scope; `None` when the scope does not exist.
pub async fn board(
    pool: &MySqlPool,
    media: &MediaStore,
    scope: Scope,
    id: &str,
) -> sqlx::Result<Option<Vec<MentorOut>>> {
    let Some((entity, scope_name)) = resolve(pool, scope, id).await? else {
        return Ok(None);
    };
    let ig_member = if scope == Scope::Ig {
        "AND EXISTS (SELECT 1 FROM user_ig_link il WHERE il.user_id = um.user_id AND il.ig_id = ?
                     AND il.assignment_type = 'MENTOR' AND il.is_active = 1)"
    } else {
        "AND ? IS NOT NULL"
    };
    let sql = format!(
        "SELECT um.user_id AS mentor_id, u.full_name AS mentor_name,
                CAST(COALESCE(w.karma, 0) AS SIGNED) AS total_karma,
                CAST((SELECT COUNT(*) FROM mentorship_session_user_link sl
                      JOIN mentorship_session s ON s.id = sl.session_id
                      WHERE sl.user_id = um.user_id AND sl.participant_role = 'MENTOR'
                        AND s.session_type = ? AND s.entity_id = ? AND s.status = 'COMPLETED') AS SIGNED)
                     AS completed_sessions
         FROM user_mentor um
         JOIN `user` u ON u.id = um.user_id
         LEFT JOIN wallet w ON w.user_id = um.user_id
         WHERE um.is_active = 1 AND u.suspended_at IS NULL AND u.suspended_by IS NULL
           AND um.user_id IN (SELECT a.user_id FROM mentor_scope_grant g
                              JOIN mentor_application a ON a.id = g.application_id
                              WHERE g.scope_type = ? AND g.scope_id = ? AND g.is_active = 1
                                AND a.status = 'APPROVED')
           {ig_member}
         ORDER BY completed_sessions DESC, total_karma DESC, um.user_id ASC"
    );
    let rows: Vec<MentorRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(scope.session())
        .bind(&entity)
        .bind(scope.grant())
        .bind(&entity)
        .bind(&entity)
        .fetch_all(pool)
        .await?;
    let pics = media.urls(Picture::Profile, rows.iter().map(|r| r.mentor_id.clone()).collect()).await;
    Ok(Some(
        rows.into_iter()
            .zip(pics)
            .enumerate()
            .map(|(i, (r, pic))| MentorOut {
                mentor_id: r.mentor_id,
                mentor_name: r.mentor_name,
                profile_pic: pic,
                scope_key: scope.name_key(),
                scope_name: scope_name.clone(),
                total_karma: r.total_karma,
                completed_sessions: r.completed_sessions,
                rank: i + 1,
            })
            .collect(),
    ))
}

//! Collaborations: `collaborations/...` (Django collaboration_views.py and
//! `CollaborationSerializer`).
//!
//! | Route | Who |
//! |---|---|
//! | GET, POST `collaborations/` | the owner or a co-admin ([`own`]) |
//! | DELETE `collaborations/{id}/` | the owner or a co-admin of its company ([`own`]) |
//! | GET `collaborations/discover/` | anyone signed in ([`answer`]) |
//! | GET `collaborations/incoming/` | campus and IG leads ([`answer`]) |
//! | POST `collaborations/{id}/respond/` | the lead of the target ([`answer`]) |
//!
//! Who answers for a target, and who is told of a proposal, is one rule
//! (W4-COM-16): a campus is answered by Campus Leads whose college
//! (`users::org_verify::campus_college`) it is; an interest group by the
//! holders of its `{code} IGLead` title
//! (`events::dash::collab::responders`). Django let any Campus Lead with a
//! verified link answer and told every lead of a campus, verified or not.

pub mod answer;
pub mod own;

use chrono::NaiveDateTime;
use events::dash::collab::responders::{Entity, responders};
use platform::permission::{RoleSet, role};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

/// `Collaboration.CollabType`.
pub const COLLAB_TYPES: [&str; 4] = ["EVENT_COHOST", "IG_SPONSORSHIP", "CAMPUS_PARTNERSHIP", "MENTORSHIP_EXCHANGE"];
/// `Collaboration.TargetType`.
pub const TARGET_TYPES: [&str; 2] = ["IG", "CAMPUS"];

/// A collaboration row as the serializer reads it.
pub const SELECT: &str = "SELECT k.id, c.name AS company_name, c.logo AS company_logo, k.collab_type, k.title,
    k.description, k.target_type, k.target_org_id, k.event_id, k.status, ru.full_name AS responded_by_name,
    k.responded_at, k.rejection_reason, k.created_at
  FROM company_collaboration k JOIN company c ON c.id = k.company_id LEFT JOIN `user` ru ON ru.id = k.responded_by";

/// `CollaborationSerializer`'s fields.
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct Row {
    pub id: String,
    pub company_name: String,
    pub company_logo: Option<String>,
    pub collab_type: String,
    pub title: String,
    pub description: Option<String>,
    pub target_type: Option<String>,
    pub target_org_id: Option<String>,
    pub event_id: Option<String>,
    pub status: String,
    pub responded_by_name: Option<String>,
    pub responded_at: Option<NaiveDateTime>,
    pub rejection_reason: Option<String>,
    pub created_at: NaiveDateTime,
}

impl Row {
    /// The serializer's output.
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "company_name": self.company_name,
            "company_logo": self.company_logo,
            "collab_type": self.collab_type,
            "title": self.title,
            "description": self.description,
            "target_type": self.target_type,
            "target_org_id": self.target_org_id,
            "event_id": self.event_id,
            "status": self.status,
            "responded_by_name": self.responded_by_name,
            "responded_at": self.responded_at.map(drf_datetime),
            "rejection_reason": self.rejection_reason,
            "created_at": drf_datetime(self.created_at),
        })
    }
}

/// A campus or an interest group a collaboration names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target<'a> {
    /// `CAMPUS`: a college's organisation id.
    Campus(&'a str),
    /// `IG`: an interest group id.
    Ig(&'a str),
}

impl<'a> Target<'a> {
    /// The target of a type and an id; none unless both are given.
    ///
    /// ```
    /// use companies::collab::Target;
    /// assert_eq!(Target::of(Some("IG"), Some("g")), Some(Target::Ig("g")));
    /// assert_eq!(Target::of(Some("CAMPUS"), None), None);
    /// assert_eq!(Target::of(Some("ORG"), Some("o")), None);
    /// ```
    pub fn of(kind: Option<&str>, id: Option<&'a str>) -> Option<Self> {
        let id = id.filter(|i| !i.is_empty())?;
        match kind? {
            "CAMPUS" => Some(Self::Campus(id)),
            "IG" => Some(Self::Ig(id)),
            _ => None,
        }
    }

    /// The `events_connection.entity_type` an accepted target is wired as.
    pub fn entity_type(self) -> &'static str {
        match self {
            Self::Campus(_) => "collab_campus",
            Self::Ig(_) => "collab_ig",
        }
    }
}

/// Whether the target exists: a College, or an interest group.
///
/// # Errors
/// A failed query.
pub async fn known(conn: &mut MySqlConnection, target: Target<'_>) -> sqlx::Result<bool> {
    let (sql, id) = match target {
        Target::Campus(id) => ("SELECT EXISTS (SELECT 1 FROM organization WHERE id = ? AND org_type = 'College')", id),
        Target::Ig(id) => ("SELECT EXISTS (SELECT 1 FROM interest_group WHERE id = ?)", id),
    };
    let found: i64 = sqlx::query_scalar(sql).bind(id).fetch_one(conn).await?;
    Ok(found == 1)
}

/// Everyone who answers for `target`, and so is told of a proposal to it.
///
/// # Errors
/// A failed query.
pub async fn leads(conn: &mut MySqlConnection, target: Target<'_>) -> sqlx::Result<Vec<String>> {
    match target {
        Target::Ig(ig) => responders(conn, Entity::Ig(ig)).await,
        Target::Campus(org) => {
            let sql = format!(
                "SELECT DISTINCT rl.user_id FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                  WHERE r.title = ? AND {} AND (
                    SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                     WHERE l.user_id = rl.user_id AND o.org_type = 'College' AND l.verified = 1
                     ORDER BY l.created_at DESC, l.id DESC LIMIT 1) = ?
                  ORDER BY rl.user_id",
                platform::held_link!("rl")
            );
            sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(role::CAMPUS_LEAD).bind(org).fetch_all(conn).await
        }
    }
}

/// Whether `user_id`, holding `roles`, answers for `target`.
///
/// # Errors
/// A failed query.
pub async fn answers(
    conn: &mut MySqlConnection,
    user_id: &str,
    roles: &RoleSet,
    target: Target<'_>,
) -> sqlx::Result<bool> {
    match target {
        Target::Campus(org) => Ok(roles.contains(role::CAMPUS_LEAD)
            && users::org_verify::campus_college(conn, user_id).await?.as_deref() == Some(org)),
        Target::Ig(_) => Ok(leads(conn, target).await?.iter().any(|u| u == user_id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_wire_as_event_collaborators() {
        assert_eq!(Target::Campus("c").entity_type(), "collab_campus");
        assert_eq!(Target::Ig("g").entity_type(), "collab_ig");
        assert_eq!(Target::of(Some("IG"), Some("")), None);
        assert_eq!(Target::of(None, Some("g")), None);
    }

    #[test]
    fn rows_render_every_serializer_field() {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, 5).unwrap();
        let r = Row {
            id: "k".into(),
            company_name: "Acme".into(),
            company_logo: None,
            collab_type: "EVENT_COHOST".into(),
            title: "T".into(),
            description: None,
            target_type: None,
            target_org_id: None,
            event_id: None,
            status: "OPEN".into(),
            responded_by_name: None,
            responded_at: None,
            rejection_reason: None,
            created_at: t,
        };
        let v = r.json();
        assert_eq!(v.as_object().unwrap().len(), 14);
        assert_eq!(v["created_at"], "2026-01-02T03:04:05Z");
        assert_eq!(v["responded_at"], Value::Null);
    }
}

//! The talent directory and shortlist: `mulearners/` and
//! `mulearners/shortlist/...` (Django `CompanyMulearnerDirectoryAPI`,
//! `CompanyTalentShortlistAPI`, mulearner_views.py, and
//! `MulearnerDirectorySerializer`).
//!
//! Any company actor may browse and shortlist; an inactive mentor gets
//! nothing (owner ruling Q1). Rows never carry `email`, and search never
//! matches it (owner ruling Q2, W4-COM-25). Only learners with a public
//! profile are listed.
//!
//! A row's `college`, `department` and `graduation_year` come from the
//! learner's first College membership (by link id, the order Django's
//! prefetch read them in); its `level` is the level order, 0 without one.

pub mod directory;
pub mod shortlist;

use platform::sql::{IDS, fetch_in};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

/// A public profile, on `user u`.
pub const PUBLIC: &str = "EXISTS (SELECT 1 FROM user_settings us WHERE us.user_id = u.id AND us.is_public = 1)";

/// The joins a row and its filters need, on `user u` (a literal, for
/// `concat!`).
macro_rules! joins {
    () => {
        "LEFT JOIN wallet w ON w.user_id = u.id
    LEFT JOIN user_lvl_link ul ON ul.user_id = u.id LEFT JOIN level lv ON lv.id = ul.level_id"
    };
}
pub(crate) use joins;

/// A row's own columns (a literal, for `concat!`).
macro_rules! columns {
    () => {
        "u.id, u.full_name, u.muid, CAST(COALESCE(w.karma, 0) AS SIGNED) AS karma,
    CAST(COALESCE(lv.level_order, 0) AS SIGNED) AS level"
    };
}
pub(crate) use columns;

/// A learner as the directory shows them.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Learner {
    /// `user.id`.
    pub id: String,
    /// `user.full_name`.
    pub full_name: String,
    /// `user.muid`.
    pub muid: String,
    /// The wallet's karma, 0 without a wallet.
    pub karma: i64,
    /// The level order, 0 without a level.
    pub level: i64,
}

/// A learner's first College membership.
#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct Membership {
    user_id: String,
    college: String,
    department: Option<String>,
    graduation_year: Option<String>,
}

/// The first College membership of each of `ids`, in one query.
///
/// # Errors
/// A failed query.
pub async fn colleges(conn: &mut MySqlConnection, ids: &[&str]) -> sqlx::Result<Vec<Membership>> {
    let sql = format!(
        "SELECT l.user_id, o.title AS college, d.title AS department, l.graduation_year
           FROM user_organization_link l JOIN organization o ON o.id = l.org_id
           LEFT JOIN department d ON d.id = l.department_id
          WHERE o.org_type = 'College' AND l.user_id IN ({IDS}) ORDER BY l.user_id, l.id"
    );
    fetch_in(conn, &sql, &[], ids).await
}

/// The directory row of `l`, its college the first of `all` for them.
pub fn row(l: &Learner, all: &[Membership]) -> Value {
    let c = all.iter().find(|c| c.user_id == l.id);
    json!({
        "id": l.id,
        "full_name": l.full_name,
        "muid": l.muid,
        "karma": l.karma,
        "level": l.level,
        "college": c.map(|c| c.college.clone()),
        "department": c.and_then(|c| c.department.clone()),
        "graduation_year": c.and_then(|c| c.graduation_year.clone()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn learner(id: &str) -> Learner {
        Learner { id: id.into(), full_name: "A".into(), muid: "a@mulearn".into(), karma: 5, level: 0 }
    }

    #[test]
    fn rows_take_the_first_college_and_no_email() {
        let c = |u: &str, t: &str| Membership {
            user_id: u.into(),
            college: t.into(),
            department: Some("CS".into()),
            graduation_year: None,
        };
        let all = [c("x", "First"), c("x", "Second"), c("y", "Other")];
        let r = row(&learner("x"), &all);
        assert_eq!(r["college"], "First");
        assert_eq!(r["department"], "CS");
        assert!(r.get("email").is_none());
        let keys: Vec<&String> = r.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["id", "full_name", "muid", "karma", "level", "college", "department", "graduation_year"]);
        let none = row(&learner("z"), &all);
        assert_eq!((none["college"].clone(), none["department"].clone()), (Value::Null, Value::Null));
    }
}

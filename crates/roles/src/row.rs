//! One role as Django's `RoleDashboardSerializer` shows it: the list, the
//! CSV and the create and edit answers share it.
//!
//! The keys are DRF's `fields = "__all__"` order: the primary key, the
//! declared fields (`updated_by` and `created_by` as full names, `members`),
//! then the model's columns. `members` counts verified links, inactive and
//! interest-group ones included, as Django counts them.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use platform::csv_export::cell;
use platform::sql::fetch_in;
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySql;

/// The roles with their editors' names (`r`, `uu`, `cu`).
macro_rules! roles_from {
    () => {
        "FROM role r JOIN `user` uu ON uu.id = r.updated_by JOIN `user` cu ON cu.id = r.created_by"
    };
}

/// `FROM` of every role query.
pub const FROM: &str = roles_from!();

/// The columns of [`Row`] over [`FROM`].
pub const SELECT: &str = concat!(
    "SELECT r.id, uu.full_name AS updated_by, cu.full_name AS created_by, r.title, r.description, \
     r.updated_at, r.created_at, r.is_execom_role ",
    roles_from!()
);

/// A role row.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Row {
    /// `id`.
    pub id: String,
    /// The last editor's full name.
    pub updated_by: String,
    /// The creator's full name.
    pub created_by: String,
    /// `title`.
    pub title: String,
    /// `description`.
    pub description: Option<String>,
    /// `updated_at`.
    pub updated_at: NaiveDateTime,
    /// `created_at`.
    pub created_at: NaiveDateTime,
    /// `is_execom_role`.
    pub is_execom_role: bool,
}

impl Row {
    /// The serializer's dict, with `members` verified links.
    pub fn json(&self, members: i64) -> Value {
        json!({
            "id": self.id,
            "updated_by": self.updated_by,
            "created_by": self.created_by,
            "members": members,
            "title": self.title,
            "description": self.description,
            "updated_at": drf_datetime(self.updated_at),
            "created_at": drf_datetime(self.created_at),
            "is_execom_role": self.is_execom_role,
        })
    }

    /// The CSV cells of [`Self::json`], in [`HEADER`] order.
    pub fn cells(&self, members: i64) -> Vec<String> {
        match self.json(members) {
            Value::Object(m) => m.values().map(cell).collect(),
            _ => Vec::new(),
        }
    }
}

/// The CSV header: [`Row::json`]'s keys.
pub const HEADER: &[&str] = &[
    "id",
    "updated_by",
    "created_by",
    "members",
    "title",
    "description",
    "updated_at",
    "created_at",
    "is_execom_role",
];

/// Verified links per role of `ids`, in one grouped query; a role without
/// any is missing.
///
/// # Errors
/// A failed query.
pub async fn members<'c, E>(exec: E, ids: &[impl AsRef<str>]) -> sqlx::Result<HashMap<String, i64>>
where
    E: sqlx::Executor<'c, Database = MySql>,
{
    let sql = "SELECT role_id, COUNT(*) FROM user_role_link WHERE verified = 1 AND role_id IN ({ids}) GROUP BY role_id";
    Ok(fetch_in::<(String, i64), _>(exec, sql, &[], ids).await?.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::*;

    fn row() -> Row {
        let at = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(10, 0, 0).unwrap();
        Row {
            id: "r1".into(),
            updated_by: "Edi Tor".into(),
            created_by: "Cre, Ator".into(),
            title: "Temp".into(),
            description: None,
            updated_at: at,
            created_at: at,
            is_execom_role: false,
        }
    }

    #[test]
    fn json_keeps_the_serializer_order_and_values() {
        let v = row().json(3);
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, HEADER);
        assert_eq!(v["members"], 3);
        assert_eq!(v["updated_by"], "Edi Tor");
        assert_eq!(v["created_by"], "Cre, Ator");
        assert_eq!(v["description"], Value::Null);
        assert_eq!(v["updated_at"], "2026-12-25T10:00:00Z");
        assert_eq!(v["is_execom_role"], false);
    }

    #[test]
    fn cells_write_python_values() {
        let cells = row().cells(0);
        assert_eq!(
            cells,
            ["r1", "Edi Tor", "Cre, Ator", "0", "Temp", "", "2026-12-25T10:00:00Z", "2026-12-25T10:00:00Z", "False"]
        );
    }
}

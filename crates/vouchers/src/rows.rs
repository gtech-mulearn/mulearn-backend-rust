//! The voucher row the list, the export and every write answer with
//! (`VoucherLogSerializer`): `voucher_log` joined to its holder, its task and
//! the staff who made and last changed it.

use chrono::NaiveDateTime;
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

/// `FROM` with every join, as a literal for `concat!`.
macro_rules! from {
    () => {
        "FROM voucher_log v JOIN `user` u ON u.id = v.user_id JOIN task_list t ON t.id = v.task_id \
         JOIN `user` cb ON cb.id = v.created_by LEFT JOIN `user` ub ON ub.id = v.updated_by"
    };
}

/// `voucher_log v` with its holder `u`, task `t`, maker `cb` and last
/// editor `ub` (no foreign key: an editor erased since is `null`).
pub const FROM: &str = from!();

/// `SELECT` of every column of [`Row`], as a literal for `concat!`.
macro_rules! select {
    () => {
        concat!(
            "SELECT v.id, v.code, v.user_id, u.full_name AS holder, t.title AS task_title, t.hashtag, v.karma, v.month, v.week, \
             v.claimed, v.description, v.event, cb.full_name AS maker, ub.full_name AS editor, v.created_at, \
             v.updated_at, u.muid ",
            from!()
        )
    };
}

/// Every column of [`Row`].
pub const SELECT: &str = select!();

/// The serializer's fields, in its order: the list keys and the export's
/// columns.
pub const COLUMNS: [&str; 16] = [
    "id",
    "code",
    "user",
    "task",
    "hashtag",
    "karma",
    "month",
    "week",
    "claimed",
    "description",
    "event",
    "created_by",
    "updated_by",
    "created_at",
    "updated_at",
    "muid",
];

/// One voucher as [`SELECT`] reads it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Row {
    /// `id`.
    pub id: String,
    /// `code`.
    pub code: String,
    /// `user_id`, the holder.
    pub user_id: String,
    /// The holder's full name.
    pub holder: String,
    /// The task's title.
    pub task_title: String,
    /// The task's hashtag.
    pub hashtag: String,
    /// `karma`.
    pub karma: i32,
    /// `month`.
    pub month: String,
    /// `week`.
    pub week: Option<String>,
    /// `claimed`.
    pub claimed: bool,
    /// `description`.
    pub description: Option<String>,
    /// `event`.
    pub event: Option<String>,
    /// The maker's full name.
    pub maker: String,
    /// The last editor's full name.
    pub editor: Option<String>,
    /// `created_at`.
    pub created_at: NaiveDateTime,
    /// `updated_at`.
    pub updated_at: NaiveDateTime,
    /// The holder's muid.
    pub muid: String,
}

impl Row {
    /// The serializer's representation, keys in [`COLUMNS`] order.
    ///
    /// ```
    /// let at = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, 5).unwrap();
    /// let row = vouchers::rows::Row {
    ///     id: "v1".into(), code: "P0201260001".into(), user_id: "u1".into(), holder: "Asha".into(), task_title: "Task".into(),
    ///     hashtag: "#t".into(), karma: 50, month: "January".into(), week: None, claimed: false,
    ///     description: None, event: Some("Fest".into()), maker: "Admin".into(), editor: None,
    ///     created_at: at, updated_at: at, muid: "asha@mulearn".into(),
    /// };
    /// let v = row.to_json();
    /// assert_eq!(v.as_object().unwrap().keys().collect::<Vec<_>>(), vouchers::rows::COLUMNS);
    /// assert_eq!((v["user"].as_str(), v["week"].is_null(), v["created_at"].as_str()), (Some("Asha"), true, Some("2026-01-02T03:04:05Z")));
    /// ```
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "code": self.code,
            "user": self.holder,
            "task": self.task_title,
            "hashtag": self.hashtag,
            "karma": self.karma,
            "month": self.month,
            "week": self.week,
            "claimed": self.claimed,
            "description": self.description,
            "event": self.event,
            "created_by": self.maker,
            "updated_by": self.editor,
            "created_at": drf_datetime(self.created_at),
            "updated_at": drf_datetime(self.updated_at),
            "muid": self.muid,
        })
    }
}

/// The voucher `id`, joined, if it exists.
///
/// # Errors
/// A database error.
pub async fn by_id(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Row>> {
    sqlx::query_as(concat!(select!(), " WHERE v.id = ?")).bind(id).fetch_optional(conn).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_select_reads_every_field_of_the_row_through_every_join() {
        assert!(SELECT.ends_with(FROM));
        for alias in ["u.", "t.", "cb.", "ub."] {
            assert!(SELECT.contains(alias), "{alias}");
        }
        assert!(FROM.contains("LEFT JOIN `user` ub"), "an erased editor keeps the voucher listed");
    }
}

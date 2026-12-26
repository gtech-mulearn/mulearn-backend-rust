//! The voucher row the list, the export and every write answer with
//! (`VoucherLogSerializer`): `voucher_log` joined to its holder, its task and
//! the staff who made and last changed it.

use chrono::NaiveDateTime;
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::MySqlConnection;
use utoipa::ToSchema;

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

/// A voucher as every route shows it (`VoucherLogSerializer`), keys in
/// [`COLUMNS`] order. Every key is always present; a missing value is `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Voucher {
    /// The voucher's id.
    pub id: String,
    /// The claim code, `P<ddmmyy><serial>`.
    pub code: String,
    /// The holder's full name.
    pub user: String,
    /// The task's title.
    pub task: String,
    /// The task's hashtag.
    pub hashtag: String,
    /// The karma the Discord bot pays when the holder claims the voucher.
    pub karma: i32,
    /// The month the karma counts for.
    pub month: String,
    /// The week the karma counts for, `W1` to `W5`.
    #[schema(required = true)]
    pub week: Option<String>,
    /// Whether the holder has claimed it.
    pub claimed: bool,
    /// Set by an import.
    #[schema(required = true)]
    pub description: Option<String>,
    /// Set by an import.
    #[schema(required = true)]
    pub event: Option<String>,
    /// The full name of the staff member who issued it.
    pub created_by: String,
    /// The full name of the staff member who last changed it; `null` when
    /// that account no longer exists.
    #[schema(required = true)]
    pub updated_by: Option<String>,
    /// When it was issued (UTC, DRF's format).
    #[schema(format = DateTime)]
    pub created_at: String,
    /// When it last changed (UTC, DRF's format).
    #[schema(format = DateTime)]
    pub updated_at: String,
    /// The holder's muid.
    pub muid: String,
}

impl From<Row> for Voucher {
    fn from(r: Row) -> Self {
        Self {
            id: r.id,
            code: r.code,
            user: r.holder,
            task: r.task_title,
            hashtag: r.hashtag,
            karma: r.karma,
            month: r.month,
            week: r.week,
            claimed: r.claimed,
            description: r.description,
            event: r.event,
            created_by: r.maker,
            updated_by: r.editor,
            created_at: drf_datetime(r.created_at),
            updated_at: drf_datetime(r.updated_at),
            muid: r.muid,
        }
    }
}

impl Row {
    /// The serializer's representation, keys in [`COLUMNS`] order: the
    /// [`Voucher`] as JSON.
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
        json!(Voucher::from(self.clone()))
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

    #[test]
    fn the_documented_voucher_names_every_column_in_order_and_always_sends_it() {
        let schema = serde_json::to_value(<Voucher as utoipa::PartialSchema>::schema()).unwrap();
        let keys: Vec<&str> = schema["properties"].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, COLUMNS);
        assert_eq!(schema["required"].as_array().unwrap().len(), COLUMNS.len(), "null, never missing");
    }
}

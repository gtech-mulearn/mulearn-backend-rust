//! Role-link verification (`role.verify`, Admins): `GET verification/`, its
//! export `GET verification/csv/`, `PATCH` and `DELETE verification/{link_id}/`.
//!
//! The queue lists every pending role link, newest first, with the user's
//! organisations, interest groups and a profile for Mentor, Company and
//! Enabler requests. Links of suspended or deleted accounts are left out
//! (ADR 0012). The export is streamed and logged, and leaves out a company's
//! registration number, tax id and verification document (W2-USR-27).
//! Writes are in [`write`].

pub mod rows;
pub mod write;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::csv_export::{self, Keyset, Page, Pages};
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::UsersState;
use rows::{Extras, Row, columns, from, linked};

/// The export's columns: the list's keys.
pub const HEADER: &[&str] = &[
    "id",
    "user_id",
    "full_name",
    "muid",
    "discord_id",
    "email",
    "mobile",
    "gender",
    "dob",
    "joined",
    "created_at",
    "district",
    "state",
    "country",
    "verified",
    "role_id",
    "role_title",
    "organizations",
    "interest_groups",
    "role_profile",
];

/// The queue: Django's sort map, newest request first by default. The count
/// leaves out the place, which is one row or none per user.
pub const QUEUE: List = List {
    count_from: linked!(),
    select: concat!(columns!(), " ", from!()),
    sort: SortMap(&[
        ("full_name", &["u.full_name"]),
        ("role_title", &["r.title"]),
        ("muid", &["u.muid"]),
        ("email", &["u.email"]),
        ("mobile", &["u.mobile"]),
        ("created_at", &["l.created_at"]),
    ]),
    tiebreak: "l.id",
    default_order: "l.created_at DESC, l.id",
};

/// Pending links of active users, of the `role` title when one is sent
/// (matched by the database collation, as Django matched it).
pub fn filter(raw: Option<&str>, search: bool) -> Where {
    let mut w = Where::default();
    w.and("l.verified = 0 AND u.suspended_at IS NULL AND u.suspended_by IS NULL", []);
    if let Some(role) = query_last(raw, "role").filter(|r| !r.is_empty()) {
        w.and("r.title = ?", [Arg::Str(role)]);
    }
    if search {
        let text = PageQuery::parse(raw).search;
        w.search(&["u.full_name", "u.mobile", "u.email", "u.muid", "r.title"], text.as_deref());
    }
    w
}

/// `GET verification/`.
pub async fn list(State(st): State<UsersState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleVerify).await?;
    let raw = raw.as_deref();
    let w = filter(raw, true);
    let page = QUEUE.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let extras = Extras::load(&st.core.pool, &page.rows).await?;
    let data: Vec<Value> = page.rows.iter().map(|r| extras.json(r)).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// The export's rows, read by link id after the last one sent.
struct Export {
    pool: MySqlPool,
    keys: Keyset,
}

impl Pages for Export {
    async fn next(&mut self) -> sqlx::Result<Option<Page>> {
        let Some((w, tail)) = self.keys.page() else { return Ok(None) };
        let sql = rows::select(&w.sql()) + &tail;
        let rows: Vec<Row> = platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
            .fetch_all(&self.pool)
            .await?;
        self.keys.advance(rows.last().map(|r| r.id.clone()), rows.len());
        let extras = Extras::load(&self.pool, &rows).await?;
        Ok(Some(rows.iter().map(|r| extras.cells(r)).collect()))
    }
}

/// `GET verification/csv/`.
pub async fn csv(State(st): State<UsersState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleVerify).await?;
    let w = filter(raw.as_deref(), false);
    let role = query_last(raw.as_deref(), "role").filter(|r| !r.is_empty());
    let route = ("user_role_link", "verification/csv/");
    crate::export::record(&st.core.pool, user.id(), route, from!(), &w, json!({"role": role})).await?;
    let pages = Export { pool: st.core.pool.clone(), keys: Keyset::new(w, "l.id") };
    Ok(csv_export::download("User", HEADER, pages))
}

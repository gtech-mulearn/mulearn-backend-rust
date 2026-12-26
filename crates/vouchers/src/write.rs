//! `POST create/` (and `''`), `PATCH update/{id}/` (and `delete/{id}/`),
//! `DELETE delete/{id}/` (and `update/{id}/`): `VoucherLogAPI.post`,
//! `.patch` and `.delete`.
//!
//! - Create: the holder (muid or email), the live task, karma 1 to
//!   2,147,483,647, the month and week; never the caller as holder; one
//!   voucher a year per holder, task, month and week. Issued by
//!   [`crate::store::issue`]; the mail is queued after the commit.
//! - Edit (W5-KV-10): only an unclaimed voucher, read again and locked in
//!   the edit's transaction, so a claim the bot records meanwhile waits and
//!   is never undone; the holder rule and the duplicate rule apply to the
//!   voucher as edited. The mail goes again when what it shows changed
//!   (W5-KV-17).
//! - Delete: only an unclaimed voucher, its row locked first; the audit
//!   row keeps the voucher and its code.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, Errors};
use platform::openapi::{BadRequest, Empty, Envelope, Forbidden, ServerError};
use platform::permission::Permission;
use platform::time::{now_micros, whole_second};
use serde_json::{Value, json};
use sqlx::{Connection, MySqlConnection};

use crate::VouchersState;
use crate::code::Lock;
use crate::form::{self, DUPLICATE, SELF_ISSUE};
use crate::lookup::{self, BAD_USER, Key};
use crate::mail::{self, Kind};
use crate::openapi::{CreateVoucher, EditVoucher};
use crate::rows::{self, Voucher};
use crate::store::{self, Draft, ENTITY};

/// The edit refusal: no such unclaimed voucher.
pub const NOT_AVAILABLE: &str = "Voucher Not available";
/// The delete refusal: no such voucher.
pub const INVALID: &str = "Invalid Voucher";
/// The delete refusal: claimed.
pub const CLAIMED: &str = "Cannot delete a voucher that has already been claimed.";

/// The holder and task the text names, or the field errors (`user_key` and
/// `task_key` name the fields).
async fn resolve(
    conn: &mut MySqlConnection,
    caller: &str,
    user: Option<&str>,
    task: Option<&str>,
    keys: (&str, &str),
) -> ApiResult<(Option<String>, Option<String>)> {
    let mut e = Errors::default();
    let mut holder = None;
    if let Some(given) = user {
        match lookup::user(conn, given).await? {
            None => e.add(keys.0, BAD_USER),
            Some(id) if id == caller => e.add(keys.0, SELF_ISSUE),
            found => holder = found,
        }
    }
    let mut task_id = None;
    if let Some(hashtag) = task {
        match lookup::task(conn, hashtag).await? {
            Ok(id) => task_id = Some(id),
            Err(text) => e.add(keys.1, text),
        }
    }
    if e.is_empty() { Ok((holder, task_id)) } else { Err(e.into_message_error()) }
}

/// `{"non_field_errors": [text]}` in `message`.
fn non_field(text: &str) -> ApiError {
    let mut e = Errors::default();
    e.add("non_field_errors", text);
    e.into_message_error()
}

/// The voucher, joined, as the answer's `response`.
async fn answer(st: &VouchersState, id: &str, text: &str) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let row = rows::by_id(&mut conn, id).await?.ok_or_else(|| ApiError::bad(NOT_AVAILABLE))?;
    Ok(ok_with(&Message::general(text), &Voucher::from(row)))
}

/// `POST create/`: "Voucher created successfully" with the voucher.
///
/// # Errors
/// 403 without `voucher.manage`; 400 with the field errors.
#[utoipa::path(
    post,
    path = "/create/",
    operation_id = "vouchers.create",
    tag = "vouchers",
    summary = "Issue a voucher",
    description = "Issues one voucher with a new code, then queues the voucher mail to the holder. The holder may \
        not be the caller, and a holder has at most one voucher a year for a task, month and week. Also answered \
        at `POST /api/v1/dashboard/karma-voucher/`, as in Django.",
    request_body(content((CreateVoucher = "application/json"), (CreateVoucher = "application/x-www-form-urlencoded"))),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "`Voucher created successfully`, with the voucher.", body = Envelope<Voucher>),
        (status = 400, response = BadRequest),
        (status = 403, response = Forbidden),
        (status = "5XX", response = ServerError),
    )
)]
pub async fn create(
    State(st): State<VouchersState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::VoucherManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    let checked = form::create(&body).map_err(Errors::into_message_error)?;
    let mut conn = st.core.pool.acquire().await?;
    let found = resolve(&mut conn, user.id(), Some(&checked.user), Some(&checked.task), ("user", "task")).await?;
    drop(conn);
    let (Some(user_id), Some(task_id)) = found else { return Err(ApiError::bad(BAD_USER)) };
    let key = Key { user_id, task_id, month: checked.month, week: Some(checked.week) };
    let draft = Draft { key, karma: checked.karma, description: None, event: None };
    let now = whole_second(now_micros());
    let outcome = store::issue(&st.core.pool, user.id(), Action::VoucherCreate, &[draft], now).await?;
    let Some(issued) = outcome.issued.first() else { return Err(non_field(DUPLICATE)) };
    st.core.celery.hand_off(mail::job(&issued.id, Kind::Create), "voucher mail");
    answer(&st, &issued.id, "Voucher created successfully").await
}

/// The columns of a voucher an edit can change, and its code.
#[derive(Debug, Clone, sqlx::FromRow)]
struct Current {
    user_id: String,
    task_id: String,
    karma: i32,
    month: String,
    week: Option<String>,
    code: String,
}

impl Current {
    /// What the mail shows.
    fn shown(&self) -> mail::Shown<'_> {
        (&self.user_id, &self.task_id, self.karma, &self.month, self.week.as_deref())
    }

    /// What the audit row keeps.
    fn data(&self, id: &str) -> Value {
        json!({"id": id, "user_id": self.user_id, "task_id": self.task_id, "karma": self.karma,
               "month": self.month, "week": self.week})
    }
}

/// The unclaimed voucher `id`, its row locked when `lock` is set.
async fn unclaimed(conn: &mut MySqlConnection, id: &str, lock: bool) -> ApiResult<Current> {
    let sql = if lock {
        "SELECT user_id, task_id, karma, month, week, code FROM voucher_log WHERE id = ? AND claimed = 0 FOR UPDATE"
    } else {
        "SELECT user_id, task_id, karma, month, week, code FROM voucher_log WHERE id = ? AND claimed = 0"
    };
    let found: Option<Current> = sqlx::query_as(sql).bind(id).fetch_optional(conn).await?;
    found.ok_or_else(|| ApiError::bad(NOT_AVAILABLE))
}

/// The edit's new values: holder and task ids already resolved.
struct Change {
    edit: form::Edit,
    holder: Option<String>,
    task: Option<String>,
}

/// `PATCH update/{id}/`: "Voucher updated successfully" with the voucher.
///
/// # Errors
/// 403 without `voucher.manage`; 400 "Voucher Not available" for a missing
/// or claimed voucher, else the field errors.
#[utoipa::path(
    patch,
    path = "/update/{id}/",
    operation_id = "vouchers.edit",
    tag = "vouchers",
    summary = "Change an unclaimed voucher",
    description = "Changes the fields sent; a claimed voucher cannot change. The holder and duplicate rules apply \
        to the voucher as changed, and the mail goes again when what it shows changed. Also answered at \
        `PATCH /api/v1/dashboard/karma-voucher/delete/{id}/`, as in Django.",
    params(("id" = String, Path, description = "The voucher's id.")),
    request_body(content((EditVoucher = "application/json"), (EditVoucher = "application/x-www-form-urlencoded"))),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "`Voucher updated successfully`, with the voucher.", body = Envelope<Voucher>),
        (status = 400, response = BadRequest),
        (status = 403, response = Forbidden),
        (status = "5XX", response = ServerError),
    )
)]
pub async fn edit(
    State(st): State<VouchersState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::VoucherManage).await?;
    let mut conn = st.core.pool.acquire().await?;
    unclaimed(&mut conn, &id, false).await?;
    let body = Body::parse(&headers, &bytes)?;
    let edit = form::edit(&body).map_err(Errors::into_message_error)?;
    let keys = ("new_user", "hashtag");
    let (holder, task) = resolve(&mut conn, user.id(), edit.user.as_deref(), edit.task.as_deref(), keys).await?;
    drop(conn);
    let now = whole_second(now_micros());
    let mut lock = Lock::take(&st.core.pool).await?;
    let (before, after) = update(lock.conn(), user.id(), &id, Change { edit, holder, task }, now).await?;
    lock.release().await?;
    if mail::changed(before.shown(), after.shown()) {
        st.core.celery.hand_off(mail::job(&id, Kind::Update), "voucher mail");
    }
    answer(&st, &id, "Voucher updated successfully").await
}

/// The edit's transaction: the voucher read again and locked, the holder
/// rule, the duplicate rule, the `UPDATE`, the audit row. The voucher
/// before and after.
async fn update(
    conn: &mut MySqlConnection,
    actor: &str,
    id: &str,
    change: Change,
    now: chrono::NaiveDateTime,
) -> ApiResult<(Current, Current)> {
    let mut tx = conn.begin().await?;
    let before = unclaimed(&mut tx, id, true).await?;
    if change.holder.is_none() && before.user_id == actor {
        return Err(non_field(SELF_ISSUE));
    }
    let after = Current {
        user_id: change.holder.unwrap_or_else(|| before.user_id.clone()),
        task_id: change.task.unwrap_or_else(|| before.task_id.clone()),
        karma: change.edit.karma.unwrap_or(before.karma),
        month: change.edit.month.unwrap_or_else(|| before.month.clone()),
        week: change.edit.week.or_else(|| before.week.clone()),
        code: before.code.clone(),
    };
    let key = Key {
        user_id: after.user_id.clone(),
        task_id: after.task_id.clone(),
        month: after.month.clone(),
        week: after.week.clone(),
    };
    if lookup::duplicate(&mut tx, &key, now, Some(id)).await? {
        return Err(non_field(DUPLICATE));
    }
    sqlx::query(
        "UPDATE voucher_log SET user_id = ?, task_id = ?, karma = ?, month = ?, week = ?, updated_by = ?, \
         updated_at = ? WHERE id = ?",
    )
    .bind(&after.user_id)
    .bind(&after.task_id)
    .bind(after.karma)
    .bind(&after.month)
    .bind(&after.week)
    .bind(actor)
    .bind(now)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    let entry = Entry {
        action: Action::VoucherUpdate,
        actor_id: actor,
        subject_id: Some(&after.user_id),
        ig_id: None,
        entity_name: ENTITY,
        entity_id: &before.code,
        old_data: Some(before.data(id)),
        new_data: Some(after.data(id)),
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    Ok((before, after))
}

/// `DELETE delete/{id}/`: "Voucher successfully deleted".
///
/// # Errors
/// 403 without `voucher.manage`; 400 "Invalid Voucher" or "Cannot delete a
/// voucher that has already been claimed.".
#[utoipa::path(
    delete,
    path = "/delete/{id}/",
    operation_id = "vouchers.delete",
    tag = "vouchers",
    summary = "Delete an unclaimed voucher",
    description = "Deletes the voucher; a claimed voucher cannot be deleted. The audit log keeps the voucher and its \
        code. Also answered at `DELETE /api/v1/dashboard/karma-voucher/update/{id}/`, as in Django.",
    params(("id" = String, Path, description = "The voucher's id.")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "`Voucher successfully deleted`.", body = Envelope<Empty>),
        (status = 400, response = BadRequest),
        (status = 403, response = Forbidden),
        (status = "5XX", response = ServerError),
    )
)]
pub async fn remove(State(st): State<VouchersState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::VoucherManage).await?;
    let mut conn = st.core.pool.acquire().await?;
    let mut tx = conn.begin().await?;
    // Locked on the primary key: a claim the bot records waits for the delete.
    let claimed: Option<bool> = sqlx::query_scalar("SELECT claimed FROM voucher_log WHERE id = ? FOR UPDATE")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await?;
    match claimed {
        None => return Err(ApiError::bad(INVALID)),
        Some(true) => return Err(ApiError::bad(CLAIMED)),
        Some(false) => {}
    }
    let row = rows::by_id(&mut tx, &id).await?.ok_or_else(|| ApiError::bad(INVALID))?;
    sqlx::query("DELETE FROM voucher_log WHERE id = ?").bind(&id).execute(&mut *tx).await?;
    let entry = Entry {
        action: Action::VoucherDelete,
        actor_id: user.id(),
        subject_id: Some(&row.user_id),
        ig_id: None,
        entity_name: ENTITY,
        entity_id: &row.code,
        old_data: Some(row.to_json()),
        new_data: None,
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    Ok(ok_message("Voucher successfully deleted"))
}

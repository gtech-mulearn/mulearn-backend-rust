//! `DELETE notification/broadcast/delete/id/{id}/` and
//! `DELETE notification/broadcast/delete/all/`.
//!
//! A deleted announcement goes with its read receipts, as Django's cascade
//! deleted them. Delete-all deletes only team announcements (W2-NTF-25),
//! and does it in one transaction: Django counted, listed and deleted in
//! separate statements, so a row written in between was deleted but not
//! counted or logged (W2-NTF-8). The deletes name the locked rows by id:
//! under READ COMMITTED a filter would also reach a row written after the
//! lock, deleting it unlogged (W2-NTF-32).

use axum::extract::{Path, State};
use axum::response::Response;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::sql::query_in;
use serde_json::{Value, json};

use super::audit::{ENTITY, Spec, record};
use super::rows::{BroadcastRow, Names, ORDER, SELECT};
use super::{TEAM_ROW, lock_team_row, require};
use crate::NotifyState;

/// Most deleted rows one delete-all log row lists (`DELETE_ALL_ITEM_CAP`).
pub const ITEM_CAP: usize = 500;

/// Most ids one delete binds.
pub const CHUNK: usize = 1000;

/// Deletes the announcements `ids` name, and their receipts. The caller
/// holds every one of them.
async fn delete_ids(conn: &mut sqlx::MySqlConnection, ids: &[String]) -> sqlx::Result<()> {
    for chunk in ids.chunks(CHUNK) {
        query_in("DELETE FROM broadcast_notification_read WHERE broadcast_id IN ({ids})", &[], chunk)
            .execute(&mut *conn)
            .await?;
        query_in("DELETE FROM broadcast_notification WHERE id IN ({ids})", &[], chunk).execute(&mut *conn).await?;
    }
    Ok(())
}

/// `DELETE notification/broadcast/delete/id/{id}/`.
pub async fn delete_one(State(st): State<NotifyState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let roles = st.core.permissions.roles(user.id()).await?;
    let mut tx = st.core.pool.begin().await?;
    let row = lock_team_row(&mut tx, &id).await?;
    let names = Names::load(&mut tx, std::slice::from_ref(&row)).await?;
    delete_ids(&mut tx, std::slice::from_ref(&row.id)).await?;
    let label = names.label(&row);
    let spec = Spec {
        action: Action::NotifBroadcastDelete,
        actor_id: user.id(),
        roles: &roles,
        new_data: None,
        old_data: Some(Value::Object(row.snapshot())),
        audience_size: None,
        audience_label: label.as_str(),
        title: Some(&row.title),
    };
    record(&mut tx, spec, ENTITY, &row.shown_id()).await?;
    tx.commit().await?;
    Ok(ok_message("Broadcast notification deleted successfully"))
}

/// `DELETE notification/broadcast/delete/all/`: every team announcement.
pub async fn delete_all(State(st): State<NotifyState>, user: AuthUser) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let roles = st.core.permissions.roles(user.id()).await?;
    let mut tx = st.core.pool.begin().await?;
    let sql = format!("{SELECT} WHERE {TEAM_ROW} ORDER BY {ORDER} FOR UPDATE OF b");
    let rows: Vec<BroadcastRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(&mut *tx).await?;
    if rows.is_empty() {
        return Err(ApiError::bad("No broadcast notifications to delete"));
    }
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    delete_ids(&mut tx, &ids).await?;
    let items: Vec<Value> = rows
        .iter()
        .take(ITEM_CAP)
        .map(|r| json!({"id": r.shown_id(), "title": r.title, "target_type": r.target_type}))
        .collect();
    let count = rows.len();
    let spec = Spec {
        action: Action::NotifBroadcastDelAll,
        actor_id: user.id(),
        roles: &roles,
        new_data: None,
        old_data: Some(json!({"count": count, "items": items, "truncated": count > ITEM_CAP})),
        audience_size: None,
        audience_label: None,
        title: None,
    };
    record(&mut tx, spec, ENTITY, "all").await?;
    tx.commit().await?;
    Ok(ok_message(format!("All {count} broadcast notification(s) deleted successfully")))
}

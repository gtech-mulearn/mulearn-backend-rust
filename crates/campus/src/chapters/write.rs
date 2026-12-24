//! `POST ig-chapters/`, `PATCH` and `DELETE ig-chapters/<chapter_id>/`: Django's `CampusIGChapterAPI.post`,
//! `.patch` and `.delete`.
//!
//! Each write is one transaction. It first locks the caller and the named lead, in id order
//! ([`platform::db::lock_user`]; 400 [`NO_USER`] when the caller's account went meanwhile), then the rows it
//! changes, then checks the body in DRF's field order with the lead locked, so the membership it checks
//! holds until the commit.
//!
//! - `POST` locks the college's row, so two creates of one chapter wait on each other. A soft-deleted
//!   chapter of the same group is made active again, keeping its id (owner default B-Q6, W3-CMP-4; Django
//!   answered 500 on the unique key); its co-lead seat is emptied.
//! - `PATCH` changes only the fields sent. `lead: null` empties the lead seat (Django ignored it), and a
//!   chapter that ends the request inactive holds no seats: both are emptied and a `lead` sent with it is
//!   not seated (W3-CMP-5, W3-CMP-4).
//! - `DELETE` empties both seats and marks the chapter inactive (Django left the co-lead seated, W3-CMP-5).
//!
//! A lead must hold a verified, non-alumni College link to this college on an active account (W3-CMP-18).
//! Seats move through [`seats::seat`].

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::db::{self, NO_USER};
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, Errors, no_such_pk};
use platform::sql::{self, Arg};
use platform::time::now_micros;
use sqlx::{FromRow, MySql, MySqlConnection, MySqlPool, Transaction};

use super::form::{self, ACTIVE_EXISTS, CREATE_KEYS, NOT_MEMBER, UPDATE_KEYS, no_such_muid};
use super::seats::{self, Chapter, Moves, Seat};
use crate::CampusState;
use crate::scope::{MEMBER_LINKS, Scope};
use crate::staff::{self, NoCollege};

/// Django's answer to a create.
pub const CREATED: &str = "IG Chapter created successfully";
/// Django's answer to an edit.
pub const UPDATED: &str = "IG Chapter updated successfully";
/// Django's answer to a delete.
pub const DELETED: &str = "IG Chapter deleted successfully";
/// A chapter id that is not one of the college's.
pub const NOT_FOUND: &str = "IG Chapter not found";

/// An interest group a create names.
#[derive(Debug, FromRow)]
struct Group {
    id: String,
    name: String,
    code: String,
}

/// The account a muid names, if any.
async fn account(pool: &MySqlPool, muid: Option<&str>) -> sqlx::Result<Option<String>> {
    let Some(muid) = muid else { return Ok(None) };
    sqlx::query_scalar("SELECT id FROM `user` WHERE muid = ?").bind(muid).fetch_optional(pool).await
}

/// Locks the caller and `lead` in id order (the lead's membership is read after, so it holds until the
/// commit).
async fn lock_people(tx: &mut Transaction<'_, MySql>, caller: &str, lead: Option<&str>) -> ApiResult<()> {
    let mut ids: Vec<&str> = std::iter::once(caller).chain(lead).collect();
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        if !db::lock_user(tx, id).await?.is_active() && id == caller {
            return Err(ApiError::bad(NO_USER));
        }
    }
    Ok(())
}

/// Whether `user` holds a verified, non-alumni link to College `org` on an active account.
async fn member(conn: &mut MySqlConnection, org: &str, user: &str) -> sqlx::Result<bool> {
    let mut w = Scope::College(org.to_owned()).member_links();
    w.and("m.is_alumni = 0", []).and("m.user_id = ?", [Arg::Str(user.to_owned())]);
    let sql = format!("SELECT 1 FROM {MEMBER_LINKS} WHERE {} LIMIT 1", w.sql());
    let found: Option<i32> =
        platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), w.args()).fetch_optional(conn).await?;
    Ok(found.is_some())
}

/// The `lead` field's checks: the muid names an account (`id`) that is a member (`ok`).
fn check_lead(e: &mut Errors, muid: Option<&str>, id: Option<&str>, ok: bool) {
    match (muid, id) {
        (Some(muid), None) => e.add("lead", no_such_muid(muid)),
        (Some(_), Some(_)) if !ok => e.add("lead", NOT_MEMBER),
        _ => {}
    }
}

/// Adds a field's messages.
fn add_all<T>(e: &mut Errors, field: &str, value: &Result<T, Vec<String>>) {
    if let Err(messages) = value {
        for m in messages {
            e.add(field, m.clone());
        }
    }
}

/// The body's shape and key errors (DRF answers those alone).
fn shape(body: &Body, keys: &[&str]) -> ApiResult<()> {
    match body.shape_errors().or_else(|| body.unknown_fields(keys)) {
        Some(e) => Err(e.into_message_error()),
        None => Ok(()),
    }
}

/// `POST ig-chapters/`.
///
/// # Errors
/// The gate's refusal, the body's errors, or a failed query.
pub async fn create(
    State(st): State<CampusState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let org = staff::manage(&st, &user, NoCollege::Have).await?;
    let pool = &st.core.pool;
    let body = Body::parse(&headers, &bytes)?;
    shape(&body, &CREATE_KEYS)?;
    let lead = form::lead(&body).flatten();
    let lead_id = account(pool, lead.as_deref()).await?;
    let mut tx = pool.begin().await?;
    lock_people(&mut tx, user.id(), lead_id.as_deref()).await?;
    sqlx::query("SELECT id FROM organization WHERE id = ? FOR UPDATE").bind(&org).execute(&mut *tx).await?;
    let mut e = Errors::default();
    let mut found = None;
    match form::ig(&body) {
        Err(m) => e.add("ig", m),
        Ok(pk) => {
            let group: Option<Group> = sqlx::query_as("SELECT id, name, code FROM interest_group WHERE id = ?")
                .bind(&pk)
                .fetch_optional(&mut *tx)
                .await?;
            match group {
                None => e.add("ig", no_such_pk(&pk)),
                Some(g) => {
                    let old: Option<(String, bool)> = sqlx::query_as(
                        "SELECT id, is_active FROM campus_ig_chapter WHERE org_id = ? AND ig_id = ? FOR UPDATE",
                    )
                    .bind(&org)
                    .bind(&g.id)
                    .fetch_optional(&mut *tx)
                    .await?;
                    if matches!(old, Some((_, true))) {
                        e.add("ig", ACTIVE_EXISTS);
                    }
                    found = Some((g, old.map(|(id, _)| id)));
                }
            }
        }
    }
    let description = form::description(&body).map_err(|m| vec![m]);
    add_all(&mut e, "description", &description);
    let icon_link = form::icon_link(&body);
    add_all(&mut e, "icon_link", &icon_link);
    let ok = match &lead_id {
        Some(id) => member(&mut tx, &org, id).await?,
        None => false,
    };
    check_lead(&mut e, lead.as_deref(), lead_id.as_deref(), ok);
    let (Some((group, old)), true) = (found, e.is_empty()) else { return Err(e.into_message_error()) };
    let (description, icon_link) = (description.ok().flatten().flatten(), icon_link.ok().flatten().flatten());
    let now = now_micros();
    let id = if let Some(id) = old {
        sqlx::query(
            "UPDATE campus_ig_chapter SET is_active = 1, description = ?, icon_link = ?, updated_by = ?, updated_at = ?
              WHERE id = ?",
        )
        .bind(&description)
        .bind(&icon_link)
        .bind(user.id())
        .bind(now)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
        id
    } else {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO campus_ig_chapter (id, org_id, ig_id, description, icon_link, is_active, created_by, created_at,
                                            updated_by, updated_at)
             VALUES (?, ?, ?, ?, ?, 1, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&org)
        .bind(&group.id)
        .bind(&description)
        .bind(&icon_link)
        .bind(user.id())
        .bind(now)
        .bind(user.id())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        id
    };
    seats::ensure(&mut tx, &group.name, &group.code, user.id()).await?;
    let Some(mut chapter) = Chapter::find(&mut tx, &id, &org).await? else { return Err(ApiError::bad(NOT_FOUND)) };
    let mut moves = Moves::default();
    seats::seat(&mut tx, &mut chapter, Seat::CoLead, None, user.id(), &mut moves).await?;
    seats::seat(&mut tx, &mut chapter, Seat::Lead, lead_id.as_deref(), user.id(), &mut moves).await?;
    tx.commit().await?;
    moves.publish(&st).await;
    Ok(envelope::ok_message(CREATED))
}

/// `PATCH ig-chapters/<chapter_id>/`.
///
/// # Errors
/// The gate's refusal, an unknown chapter, the body's errors, or a failed query.
pub async fn update(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(chapter_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let org = staff::manage(&st, &user, NoCollege::Have).await?;
    let pool = &st.core.pool;
    let parsed = Body::parse(&headers, &bytes);
    let lead = parsed.as_ref().ok().and_then(form::lead);
    let lead_id = account(pool, lead.clone().flatten().as_deref()).await?;
    let mut tx = pool.begin().await?;
    lock_people(&mut tx, user.id(), lead_id.as_deref()).await?;
    let Some(mut chapter) = Chapter::find(&mut tx, &chapter_id, &org).await? else {
        return Err(ApiError::bad(NOT_FOUND));
    };
    let body = parsed?;
    shape(&body, &UPDATE_KEYS)?;
    let mut e = Errors::default();
    let description = form::description(&body).map_err(|m| vec![m]);
    add_all(&mut e, "description", &description);
    let icon_link = form::icon_link(&body);
    add_all(&mut e, "icon_link", &icon_link);
    let ok = match &lead_id {
        Some(id) => member(&mut tx, &org, id).await?,
        None => false,
    };
    check_lead(&mut e, lead.clone().flatten().as_deref(), lead_id.as_deref(), ok);
    let is_active = form::is_active(&body).map_err(|m| vec![m]);
    add_all(&mut e, "is_active", &is_active);
    let (Ok(description), Ok(icon_link), Ok(is_active), true) = (description, icon_link, is_active, e.is_empty())
    else {
        return Err(e.into_message_error());
    };
    let active = is_active.unwrap_or(chapter.is_active);
    let mut sets = vec!["is_active = ?", "updated_by = ?", "updated_at = ?"];
    let mut args = vec![Arg::Bool(active), Arg::Str(user.id().to_owned()), Arg::Time(now_micros())];
    for (column, value) in [("description = ?", description), ("icon_link = ?", icon_link)] {
        if let Some(value) = value {
            sets.push(column);
            args.push(Arg::MaybeStr(value));
        }
    }
    args.push(Arg::Str(chapter.id.clone()));
    let sql_text = format!("UPDATE campus_ig_chapter SET {} WHERE id = ?", sets.join(", "));
    sql::execute(&mut tx, sql_text, args).await?;
    let mut moves = Moves::default();
    if !active {
        seats::seat(&mut tx, &mut chapter, Seat::CoLead, None, user.id(), &mut moves).await?;
        seats::seat(&mut tx, &mut chapter, Seat::Lead, None, user.id(), &mut moves).await?;
    } else if lead.is_some() {
        if lead_id.is_some() {
            seats::ensure(&mut tx, &chapter.ig_name, &chapter.ig_code, user.id()).await?;
        }
        seats::seat(&mut tx, &mut chapter, Seat::Lead, lead_id.as_deref(), user.id(), &mut moves).await?;
    }
    tx.commit().await?;
    moves.publish(&st).await;
    Ok(envelope::ok_message(UPDATED))
}

/// `DELETE ig-chapters/<chapter_id>/`.
///
/// # Errors
/// The gate's refusal, an unknown chapter, or a failed query.
pub async fn remove(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(chapter_id): Path<String>,
) -> ApiResult<Response> {
    let org = staff::manage(&st, &user, NoCollege::Have).await?;
    let mut tx = st.core.pool.begin().await?;
    lock_people(&mut tx, user.id(), None).await?;
    let Some(mut chapter) = Chapter::find(&mut tx, &chapter_id, &org).await? else {
        return Err(ApiError::bad(NOT_FOUND));
    };
    let mut moves = Moves::default();
    seats::seat(&mut tx, &mut chapter, Seat::CoLead, None, user.id(), &mut moves).await?;
    seats::seat(&mut tx, &mut chapter, Seat::Lead, None, user.id(), &mut moves).await?;
    sqlx::query("UPDATE campus_ig_chapter SET is_active = 0, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(user.id())
        .bind(now_micros())
        .bind(&chapter.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    moves.publish(&st).await;
    Ok(envelope::ok_message(DELETED))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn the_lead_checks_follow_the_lookup() {
        let mut e = Errors::default();
        check_lead(&mut e, Some("x@mulearn"), None, false);
        check_lead(&mut e, None, None, false);
        assert_eq!(Value::Object(e.0), json!({"lead": [no_such_muid("x@mulearn")]}));
        let mut e = Errors::default();
        check_lead(&mut e, Some("x@mulearn"), Some("u"), false);
        assert_eq!(Value::Object(e.0), json!({"lead": [NOT_MEMBER]}));
        let mut e = Errors::default();
        check_lead(&mut e, Some("x@mulearn"), Some("u"), true);
        assert!(e.is_empty());
    }

    #[test]
    fn every_message_of_a_field_is_kept() {
        let mut e = Errors::default();
        add_all(&mut e, "a", &Err::<(), _>(vec!["one".to_owned(), "two".to_owned()]));
        add_all(&mut e, "b", &Ok::<_, Vec<String>>(()));
        assert_eq!(Value::Object(e.0), json!({"a": ["one", "two"]}));
    }

    #[test]
    fn a_body_with_other_keys_answers_only_those() {
        let body = Body::from_json(json!({"ig": "g", "x": 1}).as_object().unwrap().clone());
        assert!(shape(&body, &CREATE_KEYS).is_err());
        let body = Body::from_json(json!({"ig": "g"}).as_object().unwrap().clone());
        assert!(shape(&body, &CREATE_KEYS).is_ok());
    }
}

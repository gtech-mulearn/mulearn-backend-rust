//! POST `admin/assign/` and DELETE `admin/assign/{muid}/` (Django
//! `AdminAssignMentorAPI`, mentor_views.py:1269-1405,
//! `AdminAssignMentorSerializer`, serializers.py:1841-2131).
//!
//! The assignment approves one application per user through
//! [`grant::approve`]: the newest open application of the tier and
//! organisation, else a new one (W4-MEN-7; a revoked one stays final, Q3),
//! with the requested groups stored on it. Users are locked in id order and
//! at most [`MAX_USERS`] are taken per request. The revoke goes through
//! [`revoke::revoke_all`].

use std::collections::{BTreeSet, HashMap};

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, CharSpec, Errors, char_field, list_items};
use platform::json_text::JsonText;
use platform::pagination::query_last;
use platform::permission::Permission;
use platform::sql::fetch_in;
use serde_json::json;
use sqlx::MySqlConnection;

use crate::form::{self, safe_text};
use crate::grant::{self, Approve, NewApplication};
use crate::links::{Changed, Profile};
use crate::model::{APPROVED, ENTITY, MAX_PREFERRED_IGS, Tier, distinct_ids};
use crate::{MentorsState, igs, revoke};

/// Users one assignment may name (W4-MEN-34).
pub const MAX_USERS: usize = 1000;

/// A checked assignment.
struct Assignment {
    muids: Vec<String>,
    tier: Tier,
    org: Option<(String, String)>,
    igs: Vec<String>,
    profile: Profile,
}

/// A required list of non-blank strings (`ListField(child=CharField())`).
fn strings(body: &Body, key: &str, e: &mut Errors, min_one: bool) -> Vec<String> {
    let items = match body.list(key) {
        None if min_one => {
            e.add(key, platform::form::REQUIRED);
            return Vec::new();
        }
        None => return Vec::new(),
        Some(Err(m)) => {
            e.add(key, m);
            return Vec::new();
        }
        Some(Ok(items)) => items,
    };
    if min_one && items.is_empty() {
        e.add(key, "Ensure this field has at least 1 elements.");
        return Vec::new();
    }
    let spec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };
    match list_items(&items, |v| char_field(v, &spec).map(Option::unwrap_or_default)) {
        Ok(list) => list,
        Err(errors) => {
            e.set(key, errors);
            Vec::new()
        }
    }
}

/// `safe_text` and `enforce_max_length` on each value; the first failure.
fn each_safe(values: &[String], max: usize) -> Result<(), String> {
    for v in values {
        safe_text(v)?;
        if v.chars().count() > max {
            return Err(format!("Value exceeds maximum allowed length of {max} characters."));
        }
    }
    Ok(())
}

/// The fields of an assignment, checked one by one.
struct Fields {
    muids: Vec<String>,
    tier: Tier,
    org_id: Option<String>,
    igs: Vec<String>,
    profile: Profile,
}

/// The field checks, in the serializer's order.
fn fields(body: &Body) -> Result<Fields, Errors> {
    let mut e = Errors::default();
    let muids = strings(body, "user_muids", &mut e, true);
    if let Err(m) = each_safe(&muids, 100) {
        e.add("user_muids", m);
    } else if muids.len() > MAX_USERS {
        e.add("user_muids", format!("At most {MAX_USERS} users per request."));
    }
    let tier = form::tier(body.get("mentor_tier"), &Tier::ALL).map_err(|m| e.add("mentor_tier", m)).ok();
    let spec = CharSpec { max_length: None, allow_null: true, allow_blank: false, trim: true };
    let org = body.char("org_id", &spec, false).and_then(|o| o.map(|v| safe_text(&v).map(|()| v)).transpose());
    let org = org.map_err(|m| e.add("org_id", m)).ok().flatten();
    let igs = strings(body, "ig_ids", &mut e, false);
    if let Err(m) = each_safe(&igs, 36) {
        e.add("ig_ids", m);
    }
    let text = |e: &mut Errors, key: &str, max: usize| {
        form::text(body, key, max, false).map_err(|m| e.add(key, m)).ok().flatten()
    };
    let profile = Profile {
        about: text(&mut e, "about", 1000),
        expertise: text(&mut e, "expertise", 5000),
        hours: form::hours(body.get("hours")).map_err(|m| e.add("hours", m)).ok().flatten(),
    };
    match tier {
        Some(tier) if e.is_empty() => Ok(Fields { muids, tier, org_id: org, igs, profile }),
        _ => Err(e),
    }
}

/// An approved application of one user (for the cap).
#[derive(sqlx::FromRow)]
struct Held {
    user_id: String,
    id: String,
    mentor_tier: String,
    org_id: Option<String>,
    preferred_ig_ids: Option<JsonText>,
}

/// The serializer's `validate`: the users, the organisation, the groups
/// and the cap of five groups per user.
async fn rules(conn: &mut MySqlConnection, raw: Fields) -> ApiResult<(Assignment, Vec<(String, String, String)>)> {
    let Fields { muids, tier, org_id, igs: ig_ids, profile } = raw;
    let mut e = Errors::default();
    let sql = concat!(
        "SELECT u.id, u.muid, u.full_name FROM `user` u WHERE u.muid IN ({ids}) AND ",
        platform::active_user!()
    );
    let found: Vec<(String, String, String)> = fetch_in(&mut *conn, sql, &[], &muids).await?;
    let by_muid: HashMap<String, &(String, String, String)> = found.iter().map(|r| (r.1.to_lowercase(), r)).collect();
    let mut users = Vec::new();
    let mut bad = Vec::new();
    let mut shown = Vec::new();
    for m in &muids {
        if shown.contains(m) {
            continue;
        }
        shown.push(m.clone());
        match by_muid.get(&m.to_lowercase()) {
            Some(r) => users.push((*r).clone()),
            None => bad.push(m.clone()),
        }
    }
    if !bad.is_empty() {
        e.add(
            "user_muids",
            format!("The following muids are invalid or belong to suspended users: {}", bad.join(", ")),
        );
    }
    let mut org = None;
    if let Some(kind) = tier.org_type() {
        match &org_id {
            None => e.add("org_id", format!("org_id is required for {}.", tier.as_str())),
            Some(id) => {
                let row: Option<(String, String)> =
                    sqlx::query_as("SELECT id, title FROM organization WHERE id = ? AND org_type = ?")
                        .bind(id)
                        .bind(kind)
                        .fetch_optional(&mut *conn)
                        .await?;
                match row {
                    Some(r) => org = Some(r),
                    None => e.add("org_id", format!("org_id must reference a valid {kind} organisation.")),
                }
            }
        }
    }
    if ig_ids.is_empty() {
        if tier == Tier::Ig {
            e.add("ig_ids", "ig_ids (non-empty list) is required for IG_MENTOR.");
        }
    } else {
        let active = igs::known(&mut *conn, &ig_ids, true).await?;
        let invalid: Vec<&str> =
            ig_ids.iter().filter(|i| !active.contains(&i.to_lowercase())).map(String::as_str).collect();
        if invalid.is_empty() {
            let over = over_cap(&mut *conn, &users, tier, org.as_ref().map(|o| o.0.as_str()), &ig_ids).await?;
            if !over.is_empty() {
                e.add(
                    "ig_ids",
                    format!(
                        "Assigning these Interest Groups would exceed the maximum of {MAX_PREFERRED_IGS} active \
                         Interest Groups for: {}",
                        over.join(", ")
                    ),
                );
            }
        } else {
            e.add("ig_ids", format!("The following IG IDs are invalid or not active: {}", invalid.join(", ")));
        }
    }
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    Ok((Assignment { muids: shown, tier, org, igs: ig_ids, profile }, users))
}

/// The muids whose groups would pass five, from one query over every
/// user's approved applications.
async fn over_cap(
    conn: &mut MySqlConnection,
    users: &[(String, String, String)],
    tier: Tier,
    org: Option<&str>,
    ig_ids: &[String],
) -> sqlx::Result<Vec<String>> {
    let ids: Vec<String> = users.iter().map(|u| u.0.clone()).collect();
    let sql = "SELECT user_id, id, mentor_tier, org_id, CAST(preferred_ig_ids AS CHAR) AS preferred_ig_ids FROM mentor_application \
               WHERE status = 'APPROVED' AND user_id IN ({ids}) ORDER BY id";
    let held: Vec<Held> = fetch_in(conn, sql, &[], &ids).await?;
    let mut over = Vec::new();
    for (id, muid, _) in users {
        let mine: Vec<&Held> = held.iter().filter(|h| h.user_id.eq_ignore_ascii_case(id)).collect();
        let same = mine.iter().find(|h| h.mentor_tier == tier.as_str() && h.org_id.as_deref() == org).map(|h| &h.id);
        let mut all: BTreeSet<String> = distinct_ids(ig_ids).into_iter().collect();
        for h in mine.iter().filter(|h| Some(&h.id) != same) {
            all.extend(distinct_ids(igs::stored(h.preferred_ig_ids.as_ref().map(|j| &j.0))));
        }
        if all.len() > MAX_PREFERRED_IGS {
            over.push(muid.clone());
        }
    }
    Ok(over)
}

/// Assigns one user; returns who changed.
async fn assign_one(
    conn: &mut MySqlConnection,
    a: &Assignment,
    user: &(String, String, String),
    admin: (&str, &str),
) -> sqlx::Result<Changed> {
    let (user_id, _, user_name) = user;
    let org_id = a.org.as_ref().map(|o| o.0.as_str());
    let has_profile: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM user_mentor WHERE user_id = ?)")
        .bind(user_id)
        .fetch_one(&mut *conn)
        .await?;
    if !has_profile {
        crate::links::upsert_profile(&mut *conn, user_id, admin.0, &a.profile).await?;
    }
    let open: Option<String> = sqlx::query_scalar(
        "SELECT id FROM mentor_application WHERE user_id = ? AND mentor_tier = ? AND org_id <=> ? \
         AND status <> 'GRANT_REVOKED' ORDER BY created_at DESC, id DESC LIMIT 1 FOR UPDATE",
    )
    .bind(user_id)
    .bind(a.tier.as_str())
    .bind(org_id)
    .fetch_optional(&mut *conn)
    .await?;
    let app_id = if let Some(id) = open {
        id
    } else {
        let n = NewApplication {
            user_id,
            tier: a.tier,
            org_id,
            status: APPROVED,
            reason: None,
            igs: (!a.igs.is_empty()).then_some(a.igs.as_slice()),
            actor: admin.0,
            expires_in_days: None,
        };
        grant::insert(&mut *conn, &n).await?
    };
    let approve =
        Approve { app_id: &app_id, user_id, tier: a.tier, org_id, igs: &a.igs, actor: admin.0, supersede: false };
    let changed = grant::approve(&mut *conn, &approve).await?;
    let entry = Entry {
        action: Action::MentorVerify,
        actor_id: admin.0,
        subject_id: Some(user_id),
        ig_id: None,
        entity_name: ENTITY,
        entity_id: &app_id,
        old_data: None,
        new_data: Some(json!({
            "status": APPROVED,
            "mentor_tier": a.tier.as_str(),
            "org_id": org_id,
            "org_title": a.org.as_ref().map(|o| &o.1),
            "ig_ids": a.igs,
            "admin_assign": true,
        })),
        remarks: Some(format!("Admin {} directly assigned {user_name} as a {}.", admin.1, a.tier.as_str())),
    };
    audit::record(conn, entry).await?;
    Ok(changed)
}

/// POST `admin/assign/`: makes every listed user a mentor of the tier.
///
/// # Errors
/// 403 for non-Admins, Django's 400s, or a failed query.
pub async fn assign(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MentorAssign).await?;
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let raw = fields(&body).map_err(Errors::into_message_error)?;
    let mut tx = st.core.pool.begin().await?;
    let (a, users) = rules(&mut tx, raw).await?;
    let ids: Vec<&str> = users.iter().map(|u| u.0.as_str()).collect();
    platform::db::lock_users(&mut tx, &ids).await?;
    let admin_name = crate::applications::name_of(&mut tx, user.id()).await?;
    let mut changed = Changed::default();
    for u in &users {
        changed.merge(assign_one(&mut tx, &a, u, (user.id(), &admin_name)).await?);
    }
    tx.commit().await?;
    changed.sync(&st.core).await;
    Ok(ok_with(&Message::general("Mentors assigned successfully."), &json!({"assigned_user_muids": a.muids})))
}

/// DELETE `admin/assign/{muid}/`: revokes every approved application of
/// the user (`?mentor_tier` narrows it to one tier).
///
/// # Errors
/// 403 for non-Admins, Django's 404s, or a failed query.
pub async fn revoke(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(muid): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MentorRevoke).await?;
    let mut tx = st.core.pool.begin().await?;
    let sql = concat!("SELECT u.id FROM `user` u WHERE u.muid = ? AND ", platform::active_user!(), " LIMIT 1");
    let found: Option<String> = sqlx::query_scalar(sql).bind(&muid).fetch_optional(&mut *tx).await?;
    let Some(user_id) = found else { return Err(ApiError::coded(404, format!("No user found with muid '{muid}'."))) };
    let _held = platform::db::lock_user(&mut tx, &user_id).await?;
    let profile: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM user_mentor WHERE user_id = ?)")
        .bind(&user_id)
        .fetch_one(&mut *tx)
        .await?;
    if !profile {
        return Err(ApiError::coded(404, "No mentor profile found for this user."));
    }
    let tier = query_last(raw.as_deref(), "mentor_tier").filter(|t| !t.is_empty());
    let apps: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM mentor_application WHERE user_id = ? AND status = 'APPROVED' AND (? IS NULL OR mentor_tier = ?) \
         ORDER BY id FOR UPDATE",
    )
    .bind(&user_id)
    .bind(&tier)
    .bind(&tier)
    .fetch_all(&mut *tx)
    .await?;
    if apps.is_empty() {
        return Err(ApiError::coded(404, "No active mentor grants found to revoke."));
    }
    let changed = revoke::revoke_all(&mut tx, &apps, user.id(), None).await?;
    tx.commit().await?;
    changed.sync(&st.core).await;
    Ok(ok_message("Mentor assignment revoked successfully."))
}

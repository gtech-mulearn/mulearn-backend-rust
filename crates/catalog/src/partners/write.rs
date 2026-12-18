//! `POST dashboard/community-partner/`, `PATCH` and `DELETE {id}/`.
//!
//! - `community_partner.write`, checked before the body is read: Admins,
//!   Associate and "IG Lead" write any partner; a "{code} IGLead" writes a
//!   partner only when every group it is linked to, before and after the
//!   change, is one they lead, and it stays linked to at least one (so no
//!   lead leaves a partner only Admins can reach)
//!   ([ADR 0032](../../../../docs/adr/0032-ig-leads-edit-their-own-igs-partners.md),
//!   W1-B29: Django refused them all).
//! - The body is `CommunityPartnerWriteSerializer`'s, JSON or a form; errors
//!   answer `general: ["Invalid data."]` with the field errors beside it.
//!   `linkedin`, `github`, `website` and `instagram` must be `http` or
//!   `https` links when not blank (W1-B30). A link stored before this rule
//!   may be sent back unchanged: the dashboard sends every field on an edit.
//! - `interest_groups` replaces the partner's links, in one transaction with
//!   the partner (W1-B23: Django deleted the links, then inserted the new
//!   ones outside a transaction, so a repeated id answered 500 after the old
//!   links were gone). A repeated id counts once; links that stay are kept.
//! - After the commit, Django's IG-list version is bumped: Django's
//!   dashboard IG list shows each group's partners (W1-B23).

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors, INVALID_URL, char_field, http_url_ok, list_items};
use platform::permission::{Access, Permission};
use platform::sql::marks;
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::read::{ONE, not_found};
use super::{Partner, groups_of, item};
use crate::CatalogState;

/// Text a body may set, in the serializer's field order.
const FIELDS: [(&str, CharSpec); 7] = [
    ("name", CharSpec::text(150)),
    ("logo_key", CharSpec::optional(255)),
    ("description", CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true }),
    ("linkedin", CharSpec::optional(255)),
    ("github", CharSpec::optional(255)),
    ("website", CharSpec::optional(255)),
    ("instagram", CharSpec::optional(255)),
];

/// The fields the pages turn into links.
const LINKS: [&str; 4] = ["linkedin", "github", "website", "instagram"];

/// One item of `interest_groups` (a default `CharField`).
const GROUP_ID: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };

/// Refusal for a per-IG lead outside their groups (ADR 0032).
const OUTSIDE: &str =
    "You can change only partners linked to interest groups you lead. Ask an Admin to make this change.";

/// Ids per group lookup.
const LOOKUP_CHUNK: usize = 1000;

/// A validated body.
struct Input {
    /// Each text field sent, with its clean value (`None` is null).
    text: Vec<(&'static str, Option<String>)>,
    /// `interest_groups` when sent: the ids once each, in order; null clears.
    groups: Option<Vec<String>>,
}

impl Input {
    fn name(&self) -> Option<&str> {
        self.text.iter().find(|(c, _)| *c == "name").and_then(|(_, v)| v.as_deref())
    }
}

/// The serializer's rules, for a create (`stored` is `None`) or an edit of
/// `stored`. Runs in the write's transaction: the groups found stay locked
/// until the commit, so their delete waits for it.
async fn validate(conn: &mut MySqlConnection, body: &Body, stored: Option<&Partner>) -> ApiResult<Input> {
    let creating = stored.is_none();
    let invalid = |e: Errors| e.into_message_error_with("Invalid data.");
    let unchanged = |column: &str, value: &str| {
        stored.and_then(|p| p.text(column)).is_some_and(|old| old.as_deref() == Some(value))
    };
    if let Some(errors) = body.shape_errors() {
        return Err(invalid(errors));
    }
    let mut errors = Errors::default();
    let mut text = Vec::new();
    for (column, spec) in &FIELDS {
        if body.get(column).is_none() && !(creating && *column == "name") {
            continue;
        }
        match body.char(column, spec, creating) {
            Ok(Some(v)) if LINKS.contains(column) && !v.is_empty() && !http_url_ok(&v) && !unchanged(column, &v) => {
                errors.add(column, INVALID_URL);
            }
            Ok(v) => text.push((*column, v)),
            Err(message) => errors.add(column, message),
        }
    }
    let groups = match (body.get("interest_groups"), body.list("interest_groups")) {
        (Some(Value::Null), _) => Some(Vec::new()),
        (_, None) => None,
        (_, Some(Err(message))) => {
            errors.add("interest_groups", message);
            None
        }
        (_, Some(Ok(items))) => match list_items(&items, |v| char_field(v, &GROUP_ID)) {
            Err(child) => {
                errors.set("interest_groups", child);
                None
            }
            Ok(ids) => {
                let ids: Vec<String> = ids.into_iter().flatten().collect();
                let unknown = unknown_groups(conn, &ids).await?;
                if unknown.is_empty() {
                    let mut once = Vec::with_capacity(ids.len());
                    for id in ids {
                        if !once.contains(&id) {
                            once.push(id);
                        }
                    }
                    Some(once)
                } else {
                    errors.add("interest_groups", format!("Unknown interest group id(s): {}.", unknown.join(", ")));
                    None
                }
            }
        },
    };
    if errors.is_empty() { Ok(Input { text, groups }) } else { Err(invalid(errors)) }
}

/// The ids no group has, in the body's order, repeats included
/// (`validate_interest_groups`). The ids are compared exactly; the groups
/// found are read `FOR SHARE`. Each id is looked up once, in chunks, so a
/// long list stays under MySQL's placeholder limit.
async fn unknown_groups(conn: &mut MySqlConnection, ids: &[String]) -> sqlx::Result<Vec<String>> {
    let unique: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
    let unique: Vec<&str> = unique.into_iter().collect();
    let mut found = BTreeSet::new();
    for chunk in unique.chunks(LOOKUP_CHUNK) {
        let sql = format!("SELECT id FROM interest_group WHERE id IN ({}) FOR SHARE", marks(chunk.len()));
        let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql));
        for id in chunk {
            query = query.bind(*id);
        }
        found.extend(query.fetch_all(&mut *conn).await?);
    }
    Ok(ids.iter().filter(|id| !found.contains(*id)).cloned().collect())
}

/// Whether `access` may write a partner linked to `groups` (ADR 0032).
fn may_write<'a>(access: &Access, groups: impl IntoIterator<Item = &'a str>) -> bool {
    if matches!(access, Access::Everywhere) {
        return true;
    }
    let mut linked = false;
    for group in groups {
        if !access.covers_ig(group) {
            return false;
        }
        linked = true;
    }
    linked
}

/// The partner's linked group ids, locked.
async fn linked(conn: &mut MySqlConnection, partner: &str) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT ig_id FROM ig_community_partner_link WHERE community_partner_id = ? FOR UPDATE")
        .bind(partner)
        .fetch_all(conn)
        .await
}

/// Makes the partner's links exactly `after`: removes the others, adds the
/// missing ones; links that stay keep their row.
async fn set_links(
    conn: &mut MySqlConnection,
    user: &AuthUser,
    partner: &str,
    before: &[String],
    after: &[String],
) -> sqlx::Result<()> {
    let gone: Vec<&String> = before.iter().filter(|g| !after.contains(g)).collect();
    if !gone.is_empty() {
        let sql = format!(
            "DELETE FROM ig_community_partner_link WHERE community_partner_id = ? AND ig_id IN ({})",
            marks(gone.len())
        );
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(partner);
        for g in gone {
            query = query.bind(g);
        }
        query.execute(&mut *conn).await?;
    }
    let new: Vec<&String> = after.iter().filter(|g| !before.contains(g)).collect();
    if !new.is_empty() {
        let rows = vec!["(?, ?, ?, ?, UTC_TIMESTAMP())"; new.len()].join(", ");
        let sql = format!(
            "INSERT INTO ig_community_partner_link (id, community_partner_id, ig_id, created_by, created_at) VALUES {rows}"
        );
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
        for g in new {
            query = query.bind(uuid::Uuid::new_v4().to_string()).bind(partner).bind(g).bind(user.id());
        }
        query.execute(conn).await?;
    }
    Ok(())
}

/// The partner with its groups, read in the write's transaction.
async fn answer(conn: &mut MySqlConnection, partner: &Partner, message: &str) -> ApiResult<Response> {
    let groups = groups_of(conn, &[partner.id.as_str()]).await?;
    Ok(envelope::ok_with(&Message::general(message), &item(partner, &groups)))
}

/// `POST dashboard/community-partner/`.
pub async fn create(
    State(st): State<CatalogState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let access = st.core.permissions.require_somewhere(&user, Permission::CommunityPartnerWrite).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let input = validate(&mut tx, &body, None).await?;
    let groups = input.groups.clone().unwrap_or_default();
    if !may_write(&access, groups.iter().map(String::as_str)) {
        return Err(ApiError::bad(OUTSIDE));
    }
    let now = now_micros();
    let mut partner = Partner {
        id: uuid::Uuid::new_v4().to_string(),
        name: input.name().unwrap_or_default().to_owned(),
        logo_key: None,
        description: None,
        linkedin: None,
        github: None,
        website: None,
        instagram: None,
        created_at: now,
        updated_at: now,
    };
    for (column, value) in input.text {
        if let Some(slot) = partner.text_mut(column) {
            *slot = value;
        }
    }
    sqlx::query(
        "INSERT INTO community_partner (id, name, logo_key, description, linkedin, github, website, instagram,
                                        created_by, created_at, updated_by, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&partner.id)
    .bind(&partner.name)
    .bind(&partner.logo_key)
    .bind(&partner.description)
    .bind(&partner.linkedin)
    .bind(&partner.github)
    .bind(&partner.website)
    .bind(&partner.instagram)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    set_links(&mut tx, &user, &partner.id, &[], &groups).await?;
    let res = answer(&mut tx, &partner, "Community partner created successfully.").await?;
    tx.commit().await?;
    st.core.django_cache.bump_ig_list().await;
    Ok(res)
}

/// The partner `id`, locked, or Django's not-found answer.
async fn locked(conn: &mut MySqlConnection, id: &str) -> ApiResult<Partner> {
    let sql = format!("{ONE} FOR UPDATE");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await?.ok_or_else(not_found)
}

/// `PATCH dashboard/community-partner/{id}/`: only the fields sent change.
pub async fn edit(
    State(st): State<CatalogState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let access = st.core.permissions.require_somewhere(&user, Permission::CommunityPartnerWrite).await?;
    let mut tx = st.core.pool.begin().await?;
    let mut partner = locked(&mut tx, &id).await?;
    let before = linked(&mut tx, &partner.id).await?;
    if !may_write(&access, before.iter().map(String::as_str)) {
        return Err(ApiError::bad(OUTSIDE));
    }
    let body = Body::parse(&headers, &bytes)?;
    let input = validate(&mut tx, &body, Some(&partner)).await?;
    if let Some(after) = &input.groups
        && !may_write(&access, after.iter().map(String::as_str))
    {
        return Err(ApiError::bad(OUTSIDE));
    }
    let mut sets: Vec<String> = Vec::new();
    for (column, value) in &input.text {
        sets.push(format!("{column} = ?"));
        match partner.text_mut(column) {
            Some(slot) => slot.clone_from(value),
            None => partner.name = value.clone().unwrap_or_default(),
        }
    }
    sets.extend(["updated_by = ?".to_owned(), "updated_at = ?".to_owned()]);
    partner.updated_at = now_micros();
    let sql = format!("UPDATE community_partner SET {} WHERE id = ?", sets.join(", "));
    let mut update = sqlx::query(sqlx::AssertSqlSafe(sql));
    for (_, value) in &input.text {
        update = update.bind(value);
    }
    update.bind(user.id()).bind(partner.updated_at).bind(&partner.id).execute(&mut *tx).await?;
    if let Some(after) = &input.groups {
        set_links(&mut tx, &user, &partner.id, &before, after).await?;
    }
    let res = answer(&mut tx, &partner, "Community partner updated.").await?;
    tx.commit().await?;
    st.core.django_cache.bump_ig_list().await;
    Ok(res)
}

/// `DELETE dashboard/community-partner/{id}/`: the partner and its links.
pub async fn remove(State(st): State<CatalogState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let access = st.core.permissions.require_somewhere(&user, Permission::CommunityPartnerWrite).await?;
    let mut tx = st.core.pool.begin().await?;
    let partner = locked(&mut tx, &id).await?;
    let before = linked(&mut tx, &partner.id).await?;
    if !may_write(&access, before.iter().map(String::as_str)) {
        return Err(ApiError::bad(OUTSIDE));
    }
    // The links go with it (`ON DELETE CASCADE`).
    sqlx::query("DELETE FROM community_partner WHERE id = ?").bind(&partner.id).execute(&mut *tx).await?;
    tx.commit().await?;
    st.core.django_cache.bump_ig_list().await;
    Ok(envelope::ok_with(&Message::general("Community partner deleted."), &json!({})))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use platform::permission::Access;

    use super::may_write;

    #[test]
    fn per_ig_leads_write_only_partners_wholly_in_their_groups() {
        let led = Access::InIgs(BTreeSet::from(["ai".to_owned(), "web".to_owned()]));
        assert!(may_write(&led, ["ai"]));
        assert!(may_write(&led, ["ai", "web"]));
        assert!(!may_write(&led, ["ai", "cloud"]), "shared with a group they do not lead");
        assert!(!may_write(&led, []), "linked to no group");
        assert!(!may_write(&led, ["AI"]), "ids compare exactly");
        assert!(may_write(&Access::Everywhere, []));
        assert!(!may_write(&Access::Nowhere, ["ai"]));
    }
}

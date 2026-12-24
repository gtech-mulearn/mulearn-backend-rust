//! Editing a group: one handler behind PUT `ig/{pk}/` and PATCH
//! `ig/get/{pk}/` (owner ruling Q6), for the group's managers.
//!
//! Admins and the platform IG Lead change every field but the status
//! (ruling Q5) and the creator. The group's own `"{code} IGLead"` changes
//! its content: about, prerequisites, career opportunities, resources, top
//! blogs, people to follow, office hours, think tank, mentors and images;
//! sending the name, code, category or leads unchanged is allowed, a change
//! is refused with 403 (ruling Q5; Django's PUT refused per-IG leads and
//! its PATCH let them change everything, W2-IGA-22, -43). Their resent
//! leads compare as μIDs do (case and accents folded) and are not checked
//! again, so a lead who has since been suspended does not block the edit.
//!
//! In one transaction: the row, the role titles of a new name or code
//! ([`super::titles`]; Django renamed them only on PUT, after saving), the
//! images, the leads (Admins and IG Lead) and the mentors
//! ([`super::staff`]; Django synced them only on PATCH). Discord hears
//! "ig edit" when the name or code changed (Django sent it on every PUT and
//! never on PATCH). An unknown group is 400, as Django's PATCH answered
//! (its PUT crashed, W2-IGA-2). The checks read the group before its lock;
//! if it changed by the time the lock is taken, the edit is refused
//! ([`super::CHANGED`], W2-IGA-55). A rename drops the cached roles of
//! everyone holding the group's titles.

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::write::Outbox;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::search::fold;
use platform::time::now_micros;
use serde_json::Value;

use super::fields::{self, Current, Draft, Form, people_items};
use super::mentors;
use super::staff::{self, Actor, Target};
use super::titles;
use crate::GroupsState;
use crate::access::{IgRoles, NO_MANAGE};

/// What PUT answers for an unknown group.
pub const PUT_MISSING: &str = "Interest Group not found";
/// What PATCH answers for an unknown group (Django's text).
pub const PATCH_MISSING: &str = "Interest Group Does Not Exist";

/// The refusal of a per-IG lead's change to a field only Admins and the
/// platform IG Lead change.
pub fn not_content(field: &str) -> String {
    format!("Only Admins and IG Lead can change the {field} of an Interest Group")
}

/// The μIDs a people list names (a list or a JSON text of one), folded as
/// MySQL compares them.
fn named_muids(value: &Value) -> BTreeSet<String> {
    people_items(value)
        .unwrap_or_default()
        .iter()
        .filter_map(|i| match i {
            Value::Object(o) => o.get("muid").and_then(Value::as_str),
            Value::String(s) => Some(s.as_str()),
            _ => None,
        })
        .map(fold)
        .collect()
}

/// Whether `sent` names other leads than the stored `leads` text.
pub fn leads_changed(sent: &Value, stored: Option<&str>) -> bool {
    named_muids(sent) != named_muids(&Value::String(stored.unwrap_or_default().to_owned()))
}

/// The first of name, code and category `draft` changes, or `None`: the
/// fields a per-IG lead may not change.
pub fn lead_refusal(current: &Current, draft: &Draft) -> Option<&'static str> {
    let changed = |new: &Option<String>, old: &str| new.as_deref().is_some_and(|n| n != old);
    if changed(&draft.name, &current.name) {
        return Some("name");
    }
    if changed(&draft.code, &current.code) {
        return Some("code");
    }
    if changed(&draft.category, &current.category) {
        return Some("category");
    }
    None
}

/// The group's row as the checks read it.
const CURRENT: &str =
    "SELECT id, name, code, category, CAST(status AS CHAR) AS status, leads FROM interest_group WHERE id = ?";

/// `PUT ig/{pk}/`.
pub async fn put(
    State(st): State<GroupsState>,
    user: AuthUser,
    Path(pk): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    edit(&st, &user, &pk, &headers, &bytes, PUT_MISSING).await
}

/// `PATCH ig/get/{pk}/`.
pub async fn patch(
    State(st): State<GroupsState>,
    user: AuthUser,
    Path(pk): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    edit(&st, &user, &pk, &headers, &bytes, PATCH_MISSING).await
}

async fn edit(
    st: &GroupsState,
    user: &AuthUser,
    pk: &str,
    headers: &HeaderMap,
    bytes: &[u8],
    missing: &str,
) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let current: Current =
        sqlx::query_as(CURRENT).bind(pk).fetch_optional(pool).await?.ok_or_else(|| ApiError::bad(missing))?;
    let roles = IgRoles::load(&st.core.permissions, user.id()).await?;
    if !roles.manages(&current.code) {
        return Err(ApiError::Forbidden(NO_MANAGE.to_owned()));
    }
    let mut body = Body::parse(headers, bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let everywhere = roles.everywhere();
    if !everywhere
        && let Some(sent) = body.remove("leads")
        && leads_changed(&sent, current.leads.as_deref())
    {
        return Err(ApiError::Forbidden(not_content("leads")));
    }
    let draft = fields::parse(pool, &body, Form::Manage, Some(&current)).await.map_err(|b| b.into_error(false))?;
    if !everywhere && let Some(field) = lead_refusal(&current, &draft) {
        return Err(ApiError::Forbidden(not_content(field)));
    }
    let caller = platform::db::full_name(&st.core.pool, user.id()).await?;
    let actor = Actor { id: user.id(), name: caller.as_deref() };
    let leads = draft.leads.as_deref().filter(|_| everywhere);
    let mut tx = pool.begin().await?;
    super::lock_people(&mut tx, leads, draft.mentors.as_deref()).await?;
    let locked: Option<Current> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{CURRENT} FOR UPDATE"))).bind(pk).fetch_optional(&mut *tx).await?;
    match locked {
        None => return Err(ApiError::bad(missing)),
        Some(locked) if locked != current => return Err(ApiError::bad(super::CHANGED)),
        Some(_) => {}
    }
    let mentors = match &draft.mentors {
        Some(muids) => {
            Some(mentors::approved_mentors(&mut tx, Some(pk), muids).await.map_err(|b| b.into_error(false))?)
        }
        None => None,
    };
    let (old_name, old_code) = (current.name.clone(), current.code.clone());
    let name = draft.name.clone().unwrap_or_else(|| old_name.clone());
    let code = draft.code.clone().unwrap_or_else(|| old_code.clone());
    let renamed = name != old_name || code != old_code;
    let mut changed = if renamed { titles::holders(&mut tx, &old_name, &old_code).await? } else { Vec::new() };
    super::update(&mut tx, pk, &draft, user.id(), now_micros()).await.map_err(super::unique)?;
    if renamed {
        titles::rename(&mut tx, (&old_name, &old_code), (&name, &code), user.id()).await?;
    }
    super::attach(&mut tx, pk, &draft, user.id()).await?;
    let ig = Target { id: pk, name: &name, code: &code };
    let mut outbox = Outbox::new();
    if let Some(leads) = leads {
        changed.extend(staff::sync_leads(&mut tx, &mut outbox, &ig, leads, &actor).await?);
    }
    if let Some(mentors) = &mentors {
        changed.extend(mentors::sync_mentors(&mut tx, &mut outbox, &ig, mentors, &actor).await?);
    }
    outbox.commit(tx, &st.core.django_cache).await?;
    super::settle(st, pk, &draft, &changed).await;
    if renamed {
        st.core.webhooks.general_update("ig", "edit", &[&name, &code, &old_name, &old_code]);
    }
    Ok(envelope::ok(&super::answer(st, pk).await?))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn current() -> Current {
        Current {
            id: "g".into(),
            name: "Web".into(),
            code: "WEB".into(),
            category: "coder".into(),
            status: "active".into(),
            leads: Some(r#"[{"muid": "a@mulearn"}, "b@mulearn"]"#.into()),
        }
    }

    #[test]
    fn a_group_lead_may_resend_but_not_change_governance_fields() {
        let c = current();
        let same = Draft {
            name: Some("Web".into()),
            code: Some("WEB".into()),
            category: Some("coder".into()),
            ..Draft::default()
        };
        assert_eq!(lead_refusal(&c, &same), None);
        assert_eq!(lead_refusal(&c, &Draft::default()), None);
        let with = |f: fn(&mut Draft)| {
            let mut d = Draft::default();
            f(&mut d);
            lead_refusal(&c, &d)
        };
        assert_eq!(with(|d| d.name = Some("Webdev".into())), Some("name"));
        assert_eq!(with(|d| d.code = Some("WD".into())), Some("code"));
        assert_eq!(with(|d| d.category = Some("maker".into())), Some("category"));
    }

    #[test]
    fn resent_leads_compare_as_muids_do() {
        let stored = current().leads;
        let stored = stored.as_deref();
        assert!(!leads_changed(&json!(["B@MULEARN", {"muid": "á@mulearn"}]), stored), "case and accents fold");
        assert!(!leads_changed(&json!(r#"["b@mulearn", "a@mulearn"]"#), stored), "a JSON text of a list");
        assert!(leads_changed(&json!(["a@mulearn"]), stored));
        assert!(leads_changed(&json!([]), stored) && leads_changed(&json!(null), stored));
        assert!(!leads_changed(&json!([]), None) && !leads_changed(&json!(""), Some("not json")));
        assert_eq!(not_content("code"), "Only Admins and IG Lead can change the code of an Interest Group");
    }
}

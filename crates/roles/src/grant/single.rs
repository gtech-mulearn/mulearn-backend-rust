//! `POST` and `DELETE dashboard/roles/user-role/` (Django `UserRole`,
//! `UserRoleCreateSerializer`): one role for one user, through the flow of
//! its title ([`super::flow`]).
//!
//! - The body is read as the serializer reads it: unknown keys, then the
//!   fields, then the title's own checks, each failure in the general
//!   message as Django puts it. An unknown role is "Role not found." and an
//!   unknown or suspended user [`NO_USER`] (W3-ROL-2: Django failed with
//!   500). No one changes their own roles (403 [`OWN`]).
//! - The user row is locked for the whole grant or removal (W3-ROL-13),
//!   then the role row ([`super::Lock`]).
//! - A removal takes every link of the pair (W3-ROL-2: two links were a
//!   500). Removing `Admins` keeps the Admin floor (W3-ROL-21); its role
//!   row is locked exclusively so two removals queue.
//! - After the commit the user's cached roles are cleared. Discord hears
//!   `user-role update` on a grant and `bulk-role delete` on a removal
//!   (W3-ROL-12).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDate;
use companies::lifecycle::roles::{self as company, Granted, Registration};
use interns::membership::{self, ActorRole, By, Outcome};
use mentors::model::Tier;
use notify::dispatch::Outbox;
use platform::audit;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, CharSpec, Errors, char_field, date_field, list_items};
use platform::permission::{Permission, role};
use platform::py::to_str;
use serde_json::{Value, json};
use users::verification::write::OWN;

use super::mentor::{self, Request};
use super::{Flow, Lock, NO_USER, audit_grant, entry, flow, hold, lock_active, team_json};
use crate::RolesState;
use crate::bulk::same_user;
use crate::write::NOT_FOUND;

/// The serializer's fields.
pub const FIELDS: [&str; 10] = [
    "user_id",
    "role_id",
    "team_id",
    "join_date",
    "end_date",
    "mentor_tier",
    "ig_ids",
    "org_id",
    "company_name",
    "company_description",
];
/// A removal of a link that does not exist.
pub const NO_LINK: &str = "Role link not found.";
/// The Intern flow's refusal when no team applies.
pub const MISSING_TEAM: &str = "team_id is required when assigning the Intern or Intern Lead role.";

/// The fields of a grant, checked one by one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fields {
    /// `user_id`, trimmed.
    pub user_id: String,
    /// `role_id`, trimmed.
    pub role_id: String,
    /// `team_id`; blank is none.
    pub team_id: Option<String>,
    /// `join_date` and `end_date`.
    pub dates: (Option<NaiveDate>, Option<NaiveDate>),
    /// `mentor_tier`.
    pub tier: Option<Tier>,
    /// `ig_ids`.
    pub igs: Vec<String>,
    /// `org_id`.
    pub org_id: Option<String>,
    /// `company_name` and `company_description`.
    pub company: (Option<String>, Option<String>),
}

/// A nullable `DateField`; a form's empty value is null.
fn date(body: &Body, key: &str) -> Result<Option<NaiveDate>, String> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() && body.is_form() => Ok(None),
        Some(v) => date_field(v),
    }
}

/// `ig_ids`: a list of non-blank strings, empty when missing.
fn igs(body: &Body) -> Result<Vec<String>, Value> {
    let items = match body.list("ig_ids") {
        None => return Ok(Vec::new()),
        Some(Err(m)) => return Err(json!([m])),
        Some(Ok(items)) => items,
    };
    let spec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };
    list_items(&items, |v| char_field(v, &spec).map(Option::unwrap_or_default))
}

/// The field checks, in the serializer's order, after the unknown keys.
///
/// ```
/// use platform::form::Body;
/// use roles::grant::single::fields;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// let f = fields(&body(json!({"user_id": " u ", "role_id": "r", "team_id": "", "ig_ids": ["a"]}))).unwrap();
/// assert_eq!((f.user_id.as_str(), f.team_id, f.igs), ("u", None, vec!["a".to_string()]));
/// let e = fields(&body(json!({"role_id": "", "mentor_tier": "X", "ig_ids": [""], "x": 1}))).unwrap_err();
/// assert_eq!(serde_json::Value::Object(e.0), json!({"x": ["Unknown field."]}));
/// let e = fields(&body(json!({"role_id": "", "mentor_tier": "X", "ig_ids": [""], "join_date": "x"}))).unwrap_err();
/// assert_eq!(serde_json::Value::Object(e.0), json!({
///     "user_id": ["This field is required."], "role_id": ["This field may not be blank."],
///     "join_date": ["Date has wrong format. Use one of these formats instead: YYYY-MM-DD."],
///     "mentor_tier": ["\"X\" is not a valid choice."], "ig_ids": {"0": ["This field may not be blank."]}
/// }));
/// ```
///
/// # Errors
/// The field errors.
pub fn fields(body: &Body) -> Result<Fields, Errors> {
    if let Some(e) = body.unknown_fields(&FIELDS) {
        return Err(e);
    }
    let mut e = Errors::default();
    let id = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };
    let opt = CharSpec { allow_null: true, ..id };
    let mut char = |key: &str, spec: &CharSpec, required: bool| {
        body.char(key, spec, required).map_err(|m| e.add(key, m)).ok().flatten()
    };
    let user_id = char("user_id", &id, true);
    let role_id = char("role_id", &id, true);
    let team_id = char("team_id", &CharSpec { allow_blank: true, ..opt }, false).filter(|t| !t.is_empty());
    let join = date(body, "join_date").map_err(|m| e.add("join_date", m)).ok().flatten();
    let end = date(body, "end_date").map_err(|m| e.add("end_date", m)).ok().flatten();
    let tier = match body.get("mentor_tier") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() && body.is_form() => None,
        v => mentors::form::tier(v, &Tier::ALL).map_err(|m| e.add("mentor_tier", m)).ok(),
    };
    let igs = igs(body).map_err(|v| e.set("ig_ids", v)).unwrap_or_default();
    let mut char = |key: &str| body.char(key, &opt, false).map_err(|m| e.add(key, m)).ok().flatten();
    let org_id = char("org_id");
    let company = (char("company_name"), char("company_description"));
    match (user_id, role_id) {
        (Some(user_id), Some(role_id)) if e.is_empty() => {
            Ok(Fields { user_id, role_id, team_id, dates: (join, end), tier, igs, org_id, company })
        }
        _ => Err(e),
    }
}

/// What a checked grant does, by flow.
enum Plan {
    Member(Option<String>),
    Mentor(Request),
    Company(String, String),
    Plain,
}

/// The title's own checks (the serializer's `validate`).
async fn plan(conn: &mut sqlx::MySqlConnection, title: &str, f: &Fields) -> ApiResult<Plan> {
    let mut e = Errors::default();
    let plan = match flow(title) {
        Flow::Mentor => {
            let r = mentor::validate(conn, (f.tier, &f.igs, f.org_id.as_deref()), &mut e).await?;
            r.map(Plan::Mentor)
        }
        Flow::Member => {
            if let Some(id) = &f.team_id {
                let team: Option<(String, String, bool)> =
                    sqlx::query_as("SELECT name, code, is_active FROM intern_teams WHERE id = ?")
                        .bind(id)
                        .fetch_optional(&mut *conn)
                        .await?;
                match team {
                    None => e.add("team_id", "No team with this id."),
                    Some((name, code, false)) => {
                        e.add("team_id", format!("{name} ({code}) is inactive. Activate it first."));
                    }
                    Some(_) => {}
                }
            }
            Some(Plan::Member(f.team_id.clone()))
        }
        Flow::Company => {
            let (name, about) =
                (f.company.0.clone().filter(|s| !s.is_empty()), f.company.1.clone().filter(|s| !s.is_empty()));
            if name.is_none() {
                e.add("company_name", "company_name is required when assigning the Company role.");
            }
            if about.is_none() {
                e.add("company_description", "company_description is required when assigning the Company role.");
            }
            name.zip(about).map(|(n, a)| Plan::Company(n, a))
        }
        Flow::Plain => Some(Plan::Plain),
    };
    match plan {
        Some(p) if e.is_empty() => Ok(p),
        _ => Err(e.into_general_error()),
    }
}

/// `POST user-role/`.
pub async fn grant(
    State(st): State<RolesState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let f = fields(&Body::parse_object(&headers, &bytes)?).map_err(Errors::into_general_error)?;
    let mut tx = st.core.pool.begin().await?;
    let (_, title) = super::role(&mut tx, &f.role_id, Lock::Read).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let plan = plan(&mut tx, &title, &f).await?;
    let uid = lock_active(&mut tx, &f.user_id).await?.ok_or_else(|| ApiError::bad(NO_USER))?;
    // The locked row's id, not the one asked for (W3-ROL-27).
    if same_user(&uid, user.id()) {
        return Err(ApiError::Forbidden(OWN.to_owned()));
    }
    let (role_id, _) = super::role(&mut tx, &f.role_id, Lock::Share).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let mut out = Outbox::new(&st.core);
    let mut member = membership::Changed::default();
    let mut answer =
        json!({"message": "Role Added Successfully", "mentor_profile_created": false, "company_created": false});
    let mut synced = mentors::links::Changed::user(&uid);
    match plan {
        Plan::Member(team) => {
            let by = By { actor: user.id(), role: ActorRole::Admin, now: platform::time::now_micros() };
            let (outcome, team, changed) =
                membership::assign_member_role(&mut tx, &by, (&uid, &title), team.as_deref(), MISSING_TEAM, f.dates)
                    .await?;
            member = changed;
            answer = json!({
                "message": "Role Added Successfully",
                "intern_team_created": outcome == Outcome::Onboarded,
                "promoted": outcome == Outcome::Promoted,
                "team": team_json(&mut tx, &team).await?,
            });
        }
        Plan::Mentor(r) => {
            let (created, changed) =
                mentor::provision(&mut tx, &uid, user.id(), &r).await?.map_err(Errors::into_general_error)?;
            synced.merge(changed);
            answer["mentor_profile_created"] = json!(created);
        }
        Plan::Company(name, description) => {
            let reg = Registration { name: &name, description: &description };
            let done = company::grant(&mut tx, &mut out, &uid, user.id(), &reg).await?;
            answer["company_created"] = json!(matches!(done, Granted::Created(_)));
        }
        Plan::Plain => {
            let (link, _) = hold(&mut tx, &uid, &role_id, user.id()).await?;
            audit::record(&mut tx, entry(true, user.id(), &uid, (&role_id, &title), (&link, true))).await?;
        }
    }
    if !matches!(flow(&title), Flow::Plain) {
        audit_grant(&mut tx, user.id(), &uid, (&role_id, &title)).await?;
    }
    out.commit(tx).await?;
    synced.sync(&st.core).await;
    member.sync(&st.core).await;
    Ok(ok_with(&Message::general("Role Added Successfully"), &answer))
}

/// One link to remove.
#[derive(Debug, sqlx::FromRow)]
struct Link {
    id: String,
    verified: bool,
}

/// A body id as Django's `request.data.get` gives it.
fn body_id(body: &Body, key: &str) -> Option<String> {
    body.get(key).filter(|v| !v.is_null()).map(to_str)
}

/// `DELETE user-role/`: `user_id` and `role_id` in the body.
pub async fn remove(
    State(st): State<RolesState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let (Some(user_id), Some(role_id)) = (body_id(&body, "user_id"), body_id(&body, "role_id")) else {
        return Err(ApiError::bad(NO_LINK));
    };
    let mut tx = st.core.pool.begin().await?;
    let (_, title) = super::role(&mut tx, &role_id, Lock::Read).await?.ok_or_else(|| ApiError::bad(NO_LINK))?;
    let uid = lock_active(&mut tx, &user_id).await?.ok_or_else(|| ApiError::bad(NO_LINK))?;
    let lock = if title == role::ADMINS { Lock::Update } else { Lock::Share };
    let (role_id, _) = super::role(&mut tx, &role_id, lock).await?.ok_or_else(|| ApiError::bad(NO_LINK))?;
    let links: Vec<Link> = sqlx::query_as(
        "SELECT id, verified FROM user_role_link WHERE user_id = ? AND role_id = ? ORDER BY id FOR UPDATE",
    )
    .bind(&uid)
    .bind(&role_id)
    .fetch_all(&mut *tx)
    .await?;
    if links.is_empty() {
        return Err(ApiError::bad(NO_LINK));
    }
    if same_user(&uid, user.id()) {
        return Err(ApiError::Forbidden(OWN.to_owned()));
    }
    if title == role::ADMINS
        && let Some(text) = super::admin_floor(&mut tx, &uid, st.core.settings.system_admin_id.as_deref()).await?
    {
        return Err(ApiError::bad(text));
    }
    sqlx::query("DELETE FROM user_role_link WHERE user_id = ? AND role_id = ?")
        .bind(&uid)
        .bind(&role_id)
        .execute(&mut *tx)
        .await?;
    let mut out = Outbox::new(&st.core);
    let mut member = membership::Changed::default();
    let mut synced = mentors::links::Changed::default();
    match flow(&title) {
        Flow::Member => {
            let by = By { actor: user.id(), role: ActorRole::Admin, now: platform::time::now_micros() };
            member = membership::on_roles_lost(&mut tx, &by, &uid, &[title.as_str()]).await?;
        }
        Flow::Mentor => synced = mentor::remove(&mut tx, &uid, user.id()).await?,
        Flow::Company => {
            company::revoke(&mut tx, &mut out, &uid, user.id()).await?;
        }
        Flow::Plain => {}
    }
    let entries = links.iter().map(|l| entry(false, user.id(), &uid, (&role_id, &title), (&l.id, l.verified)));
    audit::record_many(&mut tx, entries.collect()).await?;
    out.commit(tx).await?;
    st.core.permissions.invalidate_many(&[uid.as_str()]).await;
    st.core.webhooks.bulk_role("delete", &title, &[uid.as_str()]);
    synced.sync(&st.core).await;
    member.sync(&st.core).await;
    Ok(ok_message("User Role deleted successfully"))
}

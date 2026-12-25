//! `DetailBase.patch` and `apply_changes`: a partial edit under the row
//! lock, writing only the columns it changes. An Admin may also move the
//! statement to a verified company or a community (setting one clears the
//! other, and `source` follows), or mention a user it is on behalf of.
//! The people concerned get Django's notifications once it commits.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::sql::{Arg, execute};
use platform::time::now_micros;
use sqlx::MySqlConnection;

use super::form::{self, Deadline, Fields, LinkField};
use super::manage::shown;
use super::scope::{self, Company, Scope};
use super::{lock, not_found};
use crate::ProjectsState;
use crate::notices::{self, Notice};

/// A re-link the admin asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Relink {
    /// Not asked: keep the link.
    Keep,
    /// `null`: unlink.
    Unlink,
    /// Link to this id.
    To(String),
}

impl From<&LinkField> for Relink {
    /// Blank means "not provided" on an edit; null unlinks.
    fn from(f: &LinkField) -> Self {
        match f {
            LinkField::Left | LinkField::Blank => Self::Keep,
            LinkField::Null => Self::Unlink,
            LinkField::Id(id) => Self::To(id.clone()),
        }
    }
}

/// `apply_changes`' new `(company_id, community_id)`: a requested company
/// clears the community, else a requested community clears the company.
///
/// ```
/// use projects::statements::{Relink, relinked};
/// let to = |s: &str| Relink::To(s.into());
/// let now = (Some("c"), None);
/// assert_eq!(relinked(now, &Relink::Keep, &to("o")), (None, Some("o".into())));
/// assert_eq!(relinked(now, &Relink::Unlink, &Relink::Keep), (None, None));
/// assert_eq!(relinked((None, Some("o")), &to("c"), &Relink::Keep), (Some("c".into()), None));
/// assert_eq!(relinked(now, &Relink::Keep, &Relink::Unlink), (Some("c".into()), None));
/// ```
pub fn relinked(
    now: (Option<&str>, Option<&str>),
    company: &Relink,
    community: &Relink,
) -> (Option<String>, Option<String>) {
    let pick = |current: Option<&str>, asked: &Relink| match asked {
        Relink::Keep => current.map(str::to_owned),
        Relink::Unlink => None,
        Relink::To(id) => Some(id.clone()),
    };
    let (mut new_company, mut new_community) = (pick(now.0, company), pick(now.1, community));
    if new_company.is_some() && *company != Relink::Keep {
        new_community = None;
    } else if new_community.is_some() && *community != Relink::Keep {
        new_company = None;
    }
    (new_company, new_community)
}

/// The mention an admin's edit sets.
#[derive(Debug, Clone)]
enum Mention {
    /// `muid` left out.
    Keep,
    /// The user it names, or `None` to clear it.
    Set(Option<String>),
}

/// What the edit changed, for the notifications.
struct Outcome {
    previous_mention: Option<String>,
    previous_company: Option<String>,
    /// The company link changed.
    company_changed: bool,
    /// The new company, when it changed to one.
    company: Option<Company>,
}

/// The `SET` list of the edit and its values.
fn content(f: &Fields, set: &mut Vec<&'static str>, args: &mut Vec<Arg>) {
    for (column, value) in [("title = ?", &f.title), ("description = ?", &f.description), ("category = ?", &f.category)]
    {
        if let Some(v) = value {
            set.push(column);
            args.push(Arg::Str(v.clone()));
        }
    }
    if let Some(skills) = &f.skills {
        set.push("skills = ?");
        args.push(Arg::Str(serde_json::Value::from(skills.clone()).to_string()));
    }
    match f.deadline {
        Deadline::Keep => {}
        Deadline::Clear => {
            set.push("deadline = NULL");
        }
        Deadline::At(t) => {
            set.push("deadline = ?");
            args.push(Arg::Time(t));
        }
    }
}

/// `apply_changes` inside `tx`.
async fn apply(
    tx: &mut MySqlConnection,
    id: &str,
    scope: &Scope,
    f: &Fields,
    mention: &Mention,
    user: &str,
) -> ApiResult<Outcome> {
    let held = lock(tx, id, scope.owner()).await?.ok_or_else(not_found)?;
    let mut out = Outcome {
        previous_mention: held.on_behalf_of.clone(),
        previous_company: held.company_id.clone(),
        company_changed: false,
        company: None,
    };
    let (mut set, mut args) = (Vec::new(), Vec::new());
    content(f, &mut set, &mut args);
    if let Mention::Set(m) = mention {
        set.push("on_behalf_of = ?");
        args.push(Arg::MaybeStr(m.clone()));
    }
    let (company, community) = (Relink::from(&f.company_id), Relink::from(&f.community_id));
    if company != Relink::Keep || community != Relink::Keep {
        let now = (held.company_id.as_deref(), held.community_id.as_deref());
        let (new_company, new_community) = relinked(now, &company, &community);
        let company_changed = new_company.as_deref() != now.0;
        let community_changed = new_community.as_deref() != now.1;
        let mut linked = None;
        if let (true, Some(cid)) = (company_changed, &new_company) {
            let found = scope::verified_company(tx, cid, true).await?;
            linked = Some(found.ok_or_else(|| ApiError::NotFoundText("Verified company not found.".into()))?);
        }
        if let (true, Some(oid)) = (community_changed, &new_community)
            && !scope::community(tx, oid, true).await?
        {
            return Err(ApiError::NotFoundText("Community not found.".into()));
        }
        if company_changed {
            set.push("company_id = ?");
            args.push(Arg::MaybeStr(new_company.clone()));
            out.company_changed = true;
            out.company = linked;
        }
        if community_changed {
            set.push("community_id = ?");
            args.push(Arg::MaybeStr(new_community.clone()));
        }
        if company_changed || community_changed {
            let source = match (&new_company, &new_community) {
                (Some(_), _) => "company",
                (None, Some(_)) => "community",
                (None, None) => "mulearn",
            };
            set.push("source = ?");
            args.push(Arg::Str(source.into()));
        }
    }
    set.extend(["updated_by = ?", "updated_at = ?"]);
    args.extend([Arg::Str(user.to_owned()), Arg::Time(now_micros()), Arg::Str(held.id.clone())]);
    let sql = format!("UPDATE problem_statement SET {} WHERE id = ?", set.join(", "));
    match execute(tx, sql, args).await {
        Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => {
            Err(ApiError::NotFoundText("Company, community or user not found.".into()))
        }
        other => other.map(|_| out).map_err(Into::into),
    }
}

/// The company a notice goes to, by id, whatever its status.
async fn company_by_id(st: &ProjectsState, id: &str) -> sqlx::Result<Option<Company>> {
    sqlx::query_as("SELECT id, name, company_user_id FROM company WHERE id = ?")
        .bind(id)
        .fetch_optional(&st.core.pool)
        .await
}

/// `notify_company`'s texts for `event`.
fn company_notice(c: &Company, title: &str, event: &str) -> Notice {
    let (head, text) = match event {
        "assigned" => (
            "A problem statement was assigned to your company",
            format!("The problem statement \"{title}\" was assigned to {}.", c.name),
        ),
        "removed" => (
            "A problem statement was moved from your company",
            format!("The problem statement \"{title}\" is no longer linked to {}.", c.name),
        ),
        _ => (
            "Your company's problem statement was updated",
            format!("An admin updated the problem statement \"{title}\"."),
        ),
    };
    Notice { to: c.company_user_id.clone(), title: head.into(), description: text }
}

/// `notify_company_after_edit`: who of the companies hears of an admin's edit.
async fn company_notices(st: &ProjectsState, f: &Fields, out: &Outcome, title: &str) -> sqlx::Result<Vec<Notice>> {
    let relink_asked = Relink::from(&f.company_id) != Relink::Keep || Relink::from(&f.community_id) != Relink::Keep;
    let mut notes = Vec::new();
    if relink_asked && out.company_changed {
        if let Some(c) = &out.company {
            notes.push(company_notice(c, title, "assigned"));
        }
        if let Some(prev) = &out.previous_company
            && let Some(c) = company_by_id(st, prev).await?
        {
            notes.push(company_notice(&c, title, "removed"));
        }
    } else if let Some(prev) = &out.previous_company
        && f.edits_content()
        && let Some(c) = company_by_id(st, prev).await?
    {
        notes.push(company_notice(&c, title, "updated"));
    }
    Ok(notes)
}

/// `PATCH …/{id}/`: "Problem statement updated." with S.
pub async fn update<const ADMIN: bool>(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user, ADMIN).await?;
    let mut conn = st.core.pool.acquire().await?;
    let before = scope.find(&mut conn, &id).await?;
    let body = Body::parse(&headers, &bytes)?;
    let f = form::read(&body, matches!(scope, Scope::Admin), true, chrono::Utc::now().naive_utc())?;
    let mention = match &f.muid {
        Some(muid) => Mention::Set(scope::mentioned(&mut conn, muid).await?),
        None => Mention::Keep,
    };
    let mut tx = st.core.pool.begin().await?;
    let out = apply(&mut tx, &before.id, &scope, &f, &mention, user.id()).await?;
    tx.commit().await?;
    let mut notes = Vec::new();
    if let Mention::Set(Some(to)) = mention
        && Some(&to) != out.previous_mention.as_ref()
    {
        notes.push(Notice {
            to,
            title: "Added to a problem statement".into(),
            description: format!(
                "You were added to the problem statement \"{}\" as the person it is on behalf of.",
                before.title
            ),
        });
    }
    if matches!(scope, Scope::Admin) {
        match company_notices(&st, &f, &out, &before.title).await {
            Ok(more) => notes.extend(more),
            Err(e) => tracing::warn!(error = %e, "problem statements: could not find the companies to notify"),
        }
    }
    notices::send(&st, user.id(), notes).await;
    let shown = shown(&st, &mut conn, &before.id).await?;
    Ok(envelope::ok_with(&Message::general("Problem statement updated."), &shown))
}

//! The body of a project create or edit: Django's
//! `ImpactProjectCreateUpdateSerializer` (strict: other keys are refused),
//! then the view's team and link checks, in that order.
//!
//! `ig`, `created_by` and `updated_by` are accepted and ignored: the server
//! sets them. The team is a list of `{muid, is_lead}`, the links a list of
//! `{label, url}`. Django crashed (500) on a label or url that was not text
//! and on two spellings of one μID; here the first is refused and the
//! second counts once (W2-IGA-59). Link urls must be http(s) addresses
//! with a host, as group links are.

use std::collections::{HashMap, HashSet};

use platform::envelope::{ApiError, ApiResult};
use platform::form::{Body, CharSpec, Errors, http_url_ok, list_items};
use platform::py;
use platform::search::fold;
use platform::sql::fetch_in;
use serde_json::Value;
use sqlx::MySqlConnection;

/// The keys a body may hold.
pub const FIELDS: [&str; 7] = ["ig", "title", "description", "created_by", "updated_by", "team", "links"];
/// The refusal of a team member without a μID.
pub const NO_MUID: &str = "Each team member requires a 'muid'.";
/// The refusal of a link without a label or a url.
pub const NO_LINK: &str = "Each link requires both a 'label' and a 'url'.";

/// A team member as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// μID as sent.
    pub muid: String,
    /// Leads the project.
    pub is_lead: bool,
}

/// A link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Label (50 characters at most).
    pub label: String,
    /// Address (500 characters at most).
    pub url: String,
}

/// A checked body; `None` where the body did not send the field.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Draft {
    /// Title.
    pub title: Option<String>,
    /// Description.
    pub description: Option<String>,
    /// The team in order, up to the first member without a μID (`None`
    /// there), repeated μIDs once.
    pub team: Option<Vec<Option<Member>>>,
    /// The links as sent (objects), checked by [`check`] after the team.
    pub links: Option<Vec<Value>>,
}

/// `ListField(child=DictField())`: a list of objects, DRF's errors.
fn dicts(body: &Body, key: &str) -> Option<Result<Vec<Value>, Value>> {
    let items = match body.list(key)? {
        Ok(items) => items,
        Err(message) => return Some(Err(Value::Array(vec![Value::String(message)]))),
    };
    Some(list_items(&items, |item| match item {
        Value::Object(_) => Ok(item.clone()),
        other => Err(format!("Expected a dictionary of items but got type \"{}\".", py::type_name(other))),
    }))
}

/// The team as the view reads it: stops at the first member without a
/// truthy μID; repeats of a μID's text are skipped.
fn team(items: &[Value]) -> Vec<Option<Member>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let Some(muid) = item.get("muid").filter(|m| py::truthy(m)) else {
            out.push(None);
            break;
        };
        let muid = py::to_str(muid);
        if seen.insert(muid.clone()) {
            out.push(Some(Member { muid, is_lead: item.get("is_lead").is_some_and(py::truthy) }));
        }
    }
    out
}

/// The view's `_validate_links`: the links, or the first bad link's
/// refusal.
///
/// # Errors
/// The refusal's text.
pub fn links(items: &[Value]) -> Result<Vec<Link>, String> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let text = |key| item.get(key).and_then(Value::as_str).filter(|s| !s.is_empty());
        let (Some(label), Some(url)) = (text("label"), text("url")) else { return Err(NO_LINK.to_owned()) };
        if label.chars().count() > 50 {
            return Err(format!("Link label '{label}' exceeds 50 characters."));
        }
        if url.chars().count() > 500 {
            return Err(format!("Link url for '{label}' exceeds 500 characters."));
        }
        if !http_url_ok(url) {
            return Err(format!("'{url}' is not a valid URL."));
        }
        out.push(Link { label: label.to_owned(), url: url.to_owned() });
    }
    Ok(out)
}

/// Reads `body`; a create needs the title and the description.
///
/// # Errors
/// Unknown keys or field errors (`message`), as Django answered them.
pub fn parse(body: &Body, create: bool) -> ApiResult<Draft> {
    if let Some(unknown) = body.unknown_fields(&FIELDS) {
        return Err(unknown.into_message_error());
    }
    let mut e = Errors::default();
    let mut draft = Draft::default();
    let text = CharSpec { max_length: None, ..CharSpec::text(0) };
    for (key, spec) in [("title", CharSpec::text(200)), ("description", text)] {
        match body.char(key, &spec, create) {
            Ok(value) if key == "title" => draft.title = value,
            Ok(value) => draft.description = value,
            Err(message) => e.add(key, message),
        }
    }
    let mut lists = HashMap::new();
    for key in ["team", "links"] {
        match dicts(body, key) {
            Some(Ok(items)) => {
                lists.insert(key, items);
            }
            Some(Err(errors)) => e.set(key, errors),
            None => {}
        }
    }
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    draft.team = lists.get("team").map(|items| team(items));
    draft.links = lists.remove("links");
    Ok(draft)
}

/// The team's users and the links `draft` sent, checked in the view's
/// order: the team, then the links.
///
/// # Errors
/// 400 for the first bad member or link, or a failed query.
pub async fn check(conn: &mut MySqlConnection, draft: &Draft) -> ApiResult<Checked> {
    let team = match &draft.team {
        Some(team) => Some(resolve(conn, team).await?),
        None => None,
    };
    let links = match &draft.links {
        Some(items) => Some(links(items).map_err(ApiError::bad)?),
        None => None,
    };
    Ok(Checked { team, links })
}

/// The team (user id, leads) and links a write replaces; `None` where the
/// body did not send them.
#[derive(Debug, Default)]
pub struct Checked {
    /// The team's users.
    pub team: Option<Vec<(String, bool)>>,
    /// The links.
    pub links: Option<Vec<Link>>,
}

/// The team's users as `(user id, leads)`, in order, each user once (μIDs
/// compare as MySQL does). Suspended users count, as Django's
/// `User.every`.
///
/// # Errors
/// 400 for the first member without a μID or with an unknown one, or a
/// failed query.
async fn resolve(conn: &mut MySqlConnection, team: &[Option<Member>]) -> ApiResult<Vec<(String, bool)>> {
    let muids: Vec<&str> = team.iter().flatten().map(|m| m.muid.as_str()).collect();
    let found: Vec<(String, String)> =
        fetch_in(&mut *conn, "SELECT id, muid FROM `user` WHERE muid IN ({ids})", &[], &muids).await?;
    let by_muid: HashMap<String, String> = found.into_iter().map(|(id, muid)| (fold(&muid), id)).collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for member in team {
        let Some(member) = member else { return Err(ApiError::bad(NO_MUID)) };
        let Some(id) = by_muid.get(&fold(&member.muid)) else {
            return Err(ApiError::bad(format!("No user found with muid '{}'", member.muid)));
        };
        if seen.insert(id.clone()) {
            out.push((id.clone(), member.is_lead));
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;

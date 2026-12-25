//! `ManageInternTaskSerializer`'s input: field errors first, in the
//! serializer's field order, then `validate()`'s single refusal.

use chrono::{Datelike, NaiveDate};
use platform::form::{
    Body, CharSpec, Errors, NULL, REQUIRED, boolean_field, char_field, date_field, http_url_ok, integer_field,
};
use platform::py;
use serde_json::Value;
use sqlx::MySqlConnection;

use super::Row;
use crate::form::choice;
use crate::manage::Scope;
use crate::member;
use crate::model::TASK_STATUSES;

/// The serializer's fields; any other body key is "Unknown field.".
pub const FIELDS: [&str; 19] = [
    "id",
    "title",
    "description",
    "category",
    "hashtag",
    "complexity",
    "assigned_to",
    "assigned_to_name",
    "assigned_to_muid",
    "status",
    "remark",
    "team",
    "deadline",
    "iso_week",
    "output_link",
    "karma_awarded",
    "is_verified",
    "verified_by_id",
    "created_at",
];
const COMPLEXITIES: [&str; 4] = ["LOW", "MEDIUM", "HIGH", "CRITICAL"];
const LONG_TEXT: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };
const REMARK: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };

/// The fields a request sent, each checked on its own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fields {
    /// `title`.
    pub title: Option<String>,
    /// `description`.
    pub description: Option<String>,
    /// `category`.
    pub category: Option<String>,
    /// `hashtag`, trimmed and lowercased.
    pub hashtag: Option<String>,
    /// `complexity` (`LOW` on a create that sends none).
    pub complexity: Option<String>,
    /// `assigned_to` as sent: a μID or a user id.
    pub assigned_to: Option<String>,
    /// `status`, one of `InternTaskStatus` (W4-INT-14).
    pub status: Option<String>,
    /// `remark` (`Some(None)`: cleared).
    pub remark: Option<Option<String>>,
    /// `deadline`.
    pub deadline: Option<NaiveDate>,
    /// `output_link` (`Some(None)`: cleared).
    pub output_link: Option<Option<String>>,
    /// `is_verified`.
    pub is_verified: Option<bool>,
}

fn take<T>(e: &mut Errors, key: &str, r: Result<Option<T>, String>) -> Option<T> {
    r.unwrap_or_else(|m| {
        e.add(key, m);
        None
    })
}

fn status(v: &Value) -> Result<Option<String>, String> {
    let s = char_field(v, &CharSpec::text(20))?.unwrap_or_default();
    if TASK_STATUSES.contains(&s.as_str()) { Ok(Some(s)) } else { Err(format!("\"{s}\" is not a valid choice.")) }
}

fn link(v: &Value) -> Result<Option<String>, String> {
    match char_field(v, &CharSpec::optional(500))? {
        Some(s) if !s.is_empty() && !http_url_ok(&s) => Err("Enter a valid URL.".into()),
        s => Ok(s),
    }
}

/// The body's fields; `create` makes the model's required ones required.
///
/// ```
/// use interns::manage::tasks::form::fields;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// let e = fields(&body(json!({"status": "DONE", "x": 1})), false).unwrap_err();
/// assert_eq!(serde_json::Value::Object(e.0), json!({"x": ["Unknown field."]}));
/// let e = fields(&body(json!({"status": "DONE", "iso_week": "w"})), false).unwrap_err();
/// assert_eq!(serde_json::Value::Object(e.0), json!({"status": ["\"DONE\" is not a valid choice."], "iso_week": ["A valid integer is required."]}));
/// let f = fields(&body(json!({"title": "T", "description": "D", "category": "C", "assigned_to": "a@mulearn", "deadline": "2030-01-02", "hashtag": " #Intern-BKN-X "})), true).unwrap();
/// assert_eq!((f.complexity.as_deref(), f.hashtag.as_deref()), (Some("LOW"), Some("#intern-bkn-x")));
/// let e = fields(&body(json!({"assigned_to": null, "output_link": "ftp:/x", "is_verified": null})), false).unwrap_err();
/// assert_eq!(serde_json::Value::Object(e.0), json!({"assigned_to": ["This field may not be null."], "output_link": ["Enter a valid URL."], "is_verified": ["This field may not be null."]}));
/// assert!(fields(&body(json!({})), true).unwrap_err().0.contains_key("deadline"));
/// ```
///
/// # Errors
/// The unknown keys alone, else every field error.
pub fn fields(body: &Body, create: bool) -> Result<Fields, Errors> {
    if let Some(e) = body.unknown_fields(&FIELDS) {
        return Err(e);
    }
    let mut e = Errors::default();
    let title = take(&mut e, "title", body.char("title", &CharSpec::text(150), create));
    let description = take(&mut e, "description", body.char("description", &LONG_TEXT, create));
    let category = take(&mut e, "category", body.char("category", &CharSpec::text(50), create));
    let hashtag = take(&mut e, "hashtag", body.char("hashtag", &CharSpec::text(75), false));
    let complexity = match body.get("complexity") {
        Some(v) => take(&mut e, "complexity", choice(v, &COMPLEXITIES).map(Some)),
        None => create.then(|| "LOW".to_owned()),
    };
    let assigned_to = match body.get("assigned_to") {
        None if create => take::<String>(&mut e, "assigned_to", Err(REQUIRED.into())),
        None => None,
        Some(v) if v.is_null() || v.as_str() == Some("") => take::<String>(&mut e, "assigned_to", Err(NULL.into())),
        Some(v) => Some(py::to_str(v)),
    };
    let status = body.get("status").and_then(|v| take(&mut e, "status", status(v)));
    let remark = body.get("remark").and_then(|v| take(&mut e, "remark", char_field(v, &REMARK).map(Some)));
    let deadline = match body.get("deadline") {
        None if create => take(&mut e, "deadline", Err(REQUIRED.into())),
        None => None,
        Some(v) if v.is_null() => take(&mut e, "deadline", Err(NULL.into())),
        Some(v) => take(&mut e, "deadline", date_field(v)),
    };
    if let Some(v) = body.get("iso_week") {
        let r = if v.is_null() { Err(NULL.into()) } else { integer_field(v, None, None).map(Some) };
        take(&mut e, "iso_week", r);
    }
    let output_link = body.get("output_link").and_then(|v| take(&mut e, "output_link", link(v).map(Some)));
    let is_verified = body.get("is_verified").and_then(|v| take(&mut e, "is_verified", boolean_field(v, false)));
    if !e.is_empty() {
        return Err(e);
    }
    let hashtag = hashtag.map(|h| py::strip(&h).to_lowercase());
    Ok(Fields {
        title,
        description,
        category,
        hashtag,
        complexity,
        assigned_to,
        status,
        remark,
        deadline,
        output_link,
        is_verified,
    })
}

/// `intern_hashtag_error`: why `hashtag` is not a task hashtag of the team
/// with `code`, or `None`.
///
/// ```
/// use interns::manage::tasks::form::hashtag_error;
/// assert_eq!(hashtag_error("#intern-bkn-login-page", "BKN"), None);
/// assert!(hashtag_error("#intern-bkn-login--page", "BKN").unwrap().starts_with("Hashtag must start with '#intern-bkn-'"));
/// assert!(hashtag_error("#intern-bkn-", "BKN").is_some());
/// assert!(hashtag_error("#intern-ops-x", "BKN").is_some());
/// assert_eq!(hashtag_error(&format!("#intern-bkn-{}", "a".repeat(64)), "BKN").unwrap(), "Hashtag can be at most 75 characters.");
/// ```
pub fn hashtag_error(hashtag: &str, code: &str) -> Option<String> {
    let prefix = format!("#intern-{}-", code.to_lowercase());
    if hashtag.chars().count() > 75 {
        return Some("Hashtag can be at most 75 characters.".into());
    }
    let slug_ok = hashtag.strip_prefix(prefix.as_str()).is_some_and(|slug| {
        slug.split('-').all(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
    });
    (!slug_ok).then(|| {
        format!(
            "Hashtag must start with '{prefix}' followed by lowercase letters, numbers and single hyphens, for example \
             '{prefix}login-page'."
        )
    })
}

/// What `validate()` adds to the fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// The assignee's user id, when one was sent.
    pub assignee: Option<String>,
    /// The task's team, when the assignee moved it.
    pub team_id: Option<String>,
    /// The deadline's ISO week, when a deadline was sent.
    pub iso_week: Option<u32>,
}

fn refuse(field: &str, text: impl Into<String>) -> Errors {
    let mut e = Errors::default();
    e.add(field, text);
    e
}

/// `(id, muid)` of the active account `text` names: μID first, then id.
async fn person(conn: &mut MySqlConnection, text: &str) -> sqlx::Result<Option<(String, String)>> {
    for column in ["u.muid", "u.id"] {
        let sql = format!(
            "SELECT u.id, u.muid FROM `user` u WHERE {column} = ? AND {} ORDER BY u.id LIMIT 1",
            platform::active_user!()
        );
        let found = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(text).fetch_optional(&mut *conn).await?;
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}

async fn code(conn: &mut MySqlConnection, team: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT code FROM intern_teams WHERE id = ?").bind(team).fetch_optional(conn).await
}

/// The serializer's lookups and `validate()`, against `stored` on an edit.
/// `today` is the IST date (membership), `utc_today` the deadline's.
///
/// # Errors
/// `Ok(Err)`: the refusal as field errors; `Err`: a failed query.
pub async fn validate(
    conn: &mut MySqlConnection,
    scope: &Scope,
    stored: Option<&Row>,
    f: &Fields,
    (today, utc_today): (NaiveDate, NaiveDate),
) -> sqlx::Result<Result<Checked, Errors>> {
    let mut checked = Checked { assignee: None, team_id: None, iso_week: f.deadline.map(|d| d.iso_week().week()) };
    let mut team = stored.and_then(|t| t.team_id.clone());
    let mut team_changed = false;
    if let Some(text) = &f.assigned_to {
        let Some((id, muid)) = person(conn, text).await? else {
            return Ok(Err(refuse("assigned_to", format!("User with muid or user_id '{text}' does not exist."))));
        };
        if stored.is_none_or(|t| t.assigned_to != id) {
            let link = member::current(conn, &id).await?;
            let Some(link) = link.filter(|l| member::working_error(Some(l), today).is_none()) else {
                return Ok(Err(refuse("assigned_to", format!("User '{muid}' is not an active intern."))));
            };
            if !scope.admin && Some(&link.team_id) != scope.team.as_ref() {
                return Ok(Err(refuse("assigned_to", "You can only assign tasks to members of your own team.")));
            }
            team_changed = team.as_ref() != Some(&link.team_id);
            checked.team_id = Some(link.team_id.clone());
            team = Some(link.team_id);
        }
        checked.assignee = Some(id);
    }
    let sent = f.hashtag.is_some();
    let hashtag = f.hashtag.clone().or_else(|| stored.and_then(|t| t.hashtag.clone())).filter(|h| !h.is_empty());
    if stored.is_none() && hashtag.is_none() {
        return Ok(Err(refuse("hashtag", REQUIRED)));
    }
    if let Some(t) = stored
        && t.is_verified == Some(true)
        && sent
        && hashtag != t.hashtag
    {
        return Ok(Err(refuse("hashtag", "A verified task's hashtag can't be changed. Revoke verification first.")));
    }
    if let Some(h) = hashtag.filter(|_| sent || team_changed) {
        let Some(code) = (match &team {
            Some(t) => code(conn, t).await?,
            None => None,
        }) else {
            return Ok(Err(refuse("hashtag", "This task has no team, so it can't take a hashtag.")));
        };
        if let Some(error) = hashtag_error(&h, &code) {
            let error = if team_changed && !sent {
                format!("The task moves to team {code}, so it needs a new hashtag. {error}")
            } else {
                error
            };
            return Ok(Err(refuse("hashtag", error)));
        }
    }
    if stored.is_none() && f.deadline.is_some_and(|d| d < utc_today) {
        return Ok(Err(refuse("deadline", "Task deadline cannot be in the past.")));
    }
    if f.is_verified == Some(true) {
        return Ok(Err(refuse(
            "non_field_errors",
            "Task verification must be done via the dedicated verification endpoint.",
        )));
    }
    Ok(Ok(checked))
}

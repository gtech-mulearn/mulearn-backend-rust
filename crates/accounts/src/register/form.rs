//! The signup body as Django's `RegisterSerializer` read it: a `user`
//! object and an optional `referral` object, each refused whole when it
//! holds a key the serializer does not know (the project's strict
//! serializers, `mulearnbackend/__init__.py`).
//!
//! Fixed on the way (all logged as latent bugs):
//! - the password is checked as typed: never trimmed, at least eight
//!   characters, not blank (ADR 0014; W2-REG-2);
//! - interest groups must be active, at most the new learner's limit,
//!   repeats counted once (W2-REG-9; Django's index refused a repeat with
//!   a 500, W2-REG-40);
//! - an unknown invite code is a field error, not a 500 (W2-REG-6);
//! - a referral with both a μID and an invite code takes the invite, as
//!   Django meant to (it answered 500, W2-REG-39);
//! - the KKEM `integration` object is gone (W2-REG-8): it is now an
//!   unknown key.

use std::collections::HashMap;

use chrono::NaiveDate;
use platform::form::{
    Body, CharSpec, Errors, REQUIRED, boolean_field, char_field, date_field, no_such_pk, pk_text, primary_key_field,
};
use platform::{ig_limits, password, py, user_fields};
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

/// Roles a person may pick at signup (security audit C1).
pub const SIGNUP_ROLES: [&str; 5] = ["Student", "Mulearner", "Mentor", "Enabler", "Company"];
/// Mentor types a person may pick at signup.
pub const MENTOR_TIERS: [&str; 2] = ["IG_MENTOR", "COMPANY_MENTOR"];
/// Refusal of the Campus Mentor type.
pub const CAMPUS_MENTOR: &str = "Campus Mentor is assigned by your Campus Lead and can't be chosen here.";
/// Refusal of a mentor type without the Mentor role.
pub const ONLY_MENTORS: &str = "Only mentors can choose a mentor type.";
/// A referral without a μID or an invite code.
pub const NO_REFERRER: &str = "Please provide either a referral μID or an invite code";
/// A referral μID no active account has.
pub const BAD_REFERRER: &str = "The provided referrer's μID is not valid. Please double-check and try again.";
/// An invite code no invite has.
pub const BAD_INVITE: &str = "Invalid invite code";

const TOP: [&str; 2] = ["user", "referral"];
const USER: [&str; 9] = [
    "full_name",
    "email",
    "password",
    "dob",
    "gender",
    "role",
    "district",
    "area_of_interest",
    "preferred_mentor_tier",
];
const REFERRAL: [&str; 4] = ["muid", "user", "invite_code", "is_coin"];

/// A role picked at signup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    /// `role.id`.
    pub id: String,
    /// `role.title`.
    pub title: String,
}

/// The `user` object, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewUser {
    /// Trimmed name.
    pub full_name: String,
    /// The address, as the caller gave it (normalised before for a
    /// classic signup, Google's for a Google one).
    pub email: String,
    /// The password as typed, when one was sent.
    pub password: Option<String>,
    /// Date of birth.
    pub dob: Option<NaiveDate>,
    /// `gender` (`""` is kept, as Django kept it).
    pub gender: Option<String>,
    /// The picked role; none means Mulearner.
    pub role: Option<Role>,
    /// `district.id`.
    pub district: Option<String>,
    /// Active interest group ids, each once, in the order sent.
    pub groups: Vec<String>,
    /// `IG_MENTOR` or `COMPANY_MENTOR`.
    pub mentor_tier: Option<String>,
}

/// Who referred the new account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Referral {
    /// The referrer's `user.id`.
    pub referrer: String,
    /// Whether an invite code named them (`user_referral_link.is_coin`).
    pub is_coin: bool,
}

/// A checked signup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signup {
    /// The account to create.
    pub user: NewUser,
    /// Its referral.
    pub referral: Option<Referral>,
}

/// DRF's errors of a nested serializer given something else than an object.
///
/// ```
/// use serde_json::json;
/// let e = accounts::register::form::not_an_object(&json!("x"));
/// assert_eq!(e, json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got str."]}));
/// ```
pub fn not_an_object(v: &Value) -> Value {
    json!({"non_field_errors": [format!("Invalid data. Expected a dictionary, but got {}.", py::type_name(v))]})
}

/// Checks the signup `data` (top-level falsy values already dropped).
///
/// # Errors
/// A failed query.
pub async fn read(pool: &MySqlPool, data: &Map<String, Value>) -> sqlx::Result<Result<Signup, Errors>> {
    if let Some(e) = Body::from_json(data.clone()).unknown_fields(&TOP) {
        return Ok(Err(e));
    }
    let mut errors = Errors::default();
    let user = match data.get("user") {
        None => {
            errors.add("user", REQUIRED);
            None
        }
        Some(Value::Object(m)) => user(pool, m).await?.map_err(|e| errors.set("user", Value::Object(e.0))).ok(),
        Some(other) => {
            errors.set("user", not_an_object(other));
            None
        }
    };
    let referral = match data.get("referral") {
        None => Some(None),
        Some(Value::Object(m)) => referral(pool, m).await?.map(Some).map_err(|e| errors.set("referral", e)).ok(),
        Some(other) => {
            errors.set("referral", not_an_object(other));
            None
        }
    };
    Ok(match (user, referral) {
        (Some(user), Some(referral)) if errors.is_empty() => Ok(Signup { user, referral }),
        _ => Err(errors),
    })
}

/// `field`'s value through `check`, or its message added to `e`.
fn check<T>(e: &mut Errors, field: &str, v: Option<&Value>, check: impl Fn(&Value) -> Result<T, String>) -> Option<T> {
    v.and_then(|v| check(v).map_err(|m| e.add(field, m)).ok())
}

/// Django's `UserSerializer`.
async fn user(pool: &MySqlPool, m: &Map<String, Value>) -> sqlx::Result<Result<NewUser, Errors>> {
    let body = Body::from_json(m.clone());
    if let Some(e) = body.unknown_fields(&USER) {
        return Ok(Err(e));
    }
    let mut e = Errors::default();
    if body.get("full_name").is_none() {
        e.add("full_name", REQUIRED);
    }
    let full_name = check(&mut e, "full_name", body.get("full_name"), user_fields::full_name).flatten();
    let email = match body.get("email") {
        None => {
            e.add("email", REQUIRED);
            None
        }
        Some(v) => user_fields::email(pool, "", v, &mut e).await?,
    };
    let password = check(&mut e, "password", body.get("password"), password_field).flatten();
    let dob = check(&mut e, "dob", body.get("dob"), date_field).flatten();
    let gender = check(&mut e, "gender", body.get("gender"), user_fields::gender).flatten();
    let role = match body.get("role") {
        None => None,
        Some(v) => role_field(pool, v).await?.map_err(|m| e.add("role", m)).ok(),
    };
    let district = match body.get("district") {
        None => None,
        Some(v) => primary_key_field(pool, "district", v, true).await?.map_err(|m| e.add("district", m)).ok().flatten(),
    };
    let groups = match body.get("area_of_interest") {
        None => Vec::new(),
        Some(v) => groups_field(pool, v).await?.map_err(|m| e.add("area_of_interest", m)).unwrap_or_default(),
    };
    let mentor_tier = check(&mut e, "preferred_mentor_tier", body.get("preferred_mentor_tier"), tier_field).flatten();
    if !e.is_empty() {
        return Ok(Err(e));
    }
    if mentor_tier.is_some() && role.as_ref().is_none_or(|r| r.title != "Mentor") {
        e.add("preferred_mentor_tier", ONLY_MENTORS);
        return Ok(Err(e));
    }
    let (Some(full_name), Some(email)) = (full_name, email) else { return Ok(Err(e)) };
    Ok(Ok(NewUser { full_name, email, password, dob, gender, role, district, groups, mentor_tier }))
}

/// `password`: at most 200 characters, null allowed, and ADR 0014's rule
/// on the text as typed.
///
/// ```
/// use accounts::register::form::password_field;
/// use serde_json::json;
/// assert_eq!(password_field(&json!(" spaced out ")), Ok(Some(" spaced out ".into())), "never trimmed");
/// assert_eq!(password_field(&json!(null)), Ok(None));
/// assert_eq!(password_field(&json!("short")), Err("Ensure this field has at least 8 characters.".into()));
/// assert_eq!(password_field(&json!("        ")), Err("This field may not be blank.".into()));
/// assert_eq!(password_field(&json!("x".repeat(201))), Err("Ensure this field has no more than 200 characters.".into()));
/// ```
///
/// # Errors
/// DRF's or ADR 0014's message.
pub fn password_field(v: &Value) -> Result<Option<String>, String> {
    let spec = CharSpec { max_length: Some(200), allow_null: true, allow_blank: false, trim: false };
    let Some(p) = char_field(v, &spec)? else { return Ok(None) };
    password::new_password_problem(&p).map_or(Ok(Some(p)), Err)
}

/// `preferred_mentor_tier`: `None` when not chosen (missing, null, `""`).
///
/// ```
/// use accounts::register::form::{CAMPUS_MENTOR, tier_field};
/// use serde_json::json;
/// assert_eq!(tier_field(&json!("IG_MENTOR")), Ok(Some("IG_MENTOR".into())));
/// assert_eq!(tier_field(&json!("")), Ok(None));
/// assert_eq!(tier_field(&json!(null)), Ok(None));
/// assert_eq!(tier_field(&json!("CAMPUS_MENTOR")), Err(CAMPUS_MENTOR.into()));
/// assert_eq!(tier_field(&json!(5)), Err("\"5\" is not a valid choice. Use one of: IG_MENTOR, COMPANY_MENTOR.".into()));
/// ```
///
/// # Errors
/// The Campus Mentor refusal or DRF's choice message.
pub fn tier_field(v: &Value) -> Result<Option<String>, String> {
    let spec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };
    match char_field(v, &spec)? {
        None => Ok(None),
        Some(t) if t.is_empty() => Ok(None),
        Some(t) if t == "CAMPUS_MENTOR" => Err(CAMPUS_MENTOR.to_owned()),
        Some(t) if MENTOR_TIERS.contains(&t.as_str()) => Ok(Some(t)),
        Some(t) => Err(format!("\"{t}\" is not a valid choice. Use one of: {}.", MENTOR_TIERS.join(", "))),
    }
}

/// `role`: a role id among [`SIGNUP_ROLES`].
async fn role_field(pool: &MySqlPool, v: &Value) -> sqlx::Result<Result<Role, String>> {
    let pk = match pk_text(v, false) {
        Ok(Some(pk)) => pk,
        Ok(None) => return Ok(Err(platform::form::NULL.to_owned())),
        Err(m) => return Ok(Err(m)),
    };
    let found: Option<(String, String)> =
        sqlx::query_as("SELECT id, title FROM role WHERE id = ? AND title IN (?, ?, ?, ?, ?)")
            .bind(&pk)
            .bind(SIGNUP_ROLES[0])
            .bind(SIGNUP_ROLES[1])
            .bind(SIGNUP_ROLES[2])
            .bind(SIGNUP_ROLES[3])
            .bind(SIGNUP_ROLES[4])
            .fetch_optional(pool)
            .await?;
    Ok(found.map(|(id, title)| Role { id, title }).ok_or_else(|| no_such_pk(&pk)))
}

/// `area_of_interest`: ids of active groups, each once, at most a new
/// learner's limit, checked in one query.
async fn groups_field(pool: &MySqlPool, v: &Value) -> sqlx::Result<Result<Vec<String>, String>> {
    let items = match v {
        Value::Array(items) => items,
        Value::Null => return Ok(Err(platform::form::NULL.to_owned())),
        other => return Ok(Err(format!("Expected a list of items but got type \"{}\".", py::type_name(other)))),
    };
    let mut wanted: Vec<String> = Vec::new();
    for item in items.iter().map(py::to_str) {
        if !wanted.iter().any(|w| w.to_lowercase() == item.to_lowercase()) {
            wanted.push(item);
        }
    }
    let max = ig_limits::max_interest_groups(Some(1));
    if wanted.len() > usize::from(max) {
        return Ok(Err(format!("Cannot select more than {max} interest groups")));
    }
    if wanted.is_empty() {
        return Ok(Ok(wanted));
    }
    let marks = vec!["?"; wanted.len()].join(", ");
    let sql = format!("SELECT id FROM interest_group WHERE status = 'active' AND id IN ({marks})");
    let mut q = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql));
    for w in &wanted {
        q = q.bind(w);
    }
    let found: HashMap<String, String> =
        q.fetch_all(pool).await?.into_iter().map(|id| (id.to_lowercase(), id)).collect();
    Ok(wanted.iter().map(|w| found.get(&w.to_lowercase()).cloned().ok_or_else(|| no_such_pk(w))).collect())
}

/// Django's `ReferralSerializer`: its field errors, or the referrer.
async fn referral(pool: &MySqlPool, m: &Map<String, Value>) -> sqlx::Result<Result<Referral, Value>> {
    let body = Body::from_json(m.clone());
    if let Some(e) = body.unknown_fields(&REFERRAL) {
        return Ok(Err(Value::Object(e.0)));
    }
    let mut e = Errors::default();
    let text = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };
    let read = |e: &mut Errors, field: &str| body.char(field, &text, false).map_err(|m| e.add(field, m)).ok().flatten();
    let by_muid = match read(&mut e, "muid") {
        None => None,
        Some(muid) => {
            let found = active_by_muid(pool, &muid).await?;
            if found.is_none() {
                e.add("muid", BAD_REFERRER);
            }
            found
        }
    };
    read(&mut e, "user");
    let by_invite = match read(&mut e, "invite_code") {
        None => None,
        Some(code) => {
            let found = inviter(pool, &code).await?;
            if found.is_none() {
                e.add("invite_code", BAD_INVITE);
            }
            found
        }
    };
    check(&mut e, "is_coin", body.get("is_coin"), |v| boolean_field(v, false));
    if !e.is_empty() {
        return Ok(Err(Value::Object(e.0)));
    }
    Ok(match (by_invite, by_muid) {
        (Some(referrer), _) => Ok(Referral { referrer, is_coin: true }),
        (None, Some(referrer)) => Ok(Referral { referrer, is_coin: false }),
        (None, None) => Err(json!({"non_field_errors": [NO_REFERRER]})),
    })
}

/// The account with `muid` that is neither suspended nor deleted.
async fn active_by_muid(pool: &MySqlPool, muid: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT id FROM `user` WHERE muid = ? AND suspended_at IS NULL AND suspended_by IS NULL
           AND deleted_at IS NULL ORDER BY id LIMIT 1",
    )
    .bind(muid)
    .fetch_optional(pool)
    .await
}

/// Who sent the invite with `code` (the first one, as Django's `.first()`).
async fn inviter(pool: &MySqlPool, code: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT user_id FROM mucoin_invite_log WHERE invite_code = ? ORDER BY id LIMIT 1")
        .bind(code)
        .fetch_optional(pool)
        .await
}

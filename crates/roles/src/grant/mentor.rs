//! The Mentor flow of the role routes (Django dash_roles_serializer.py:
//! 181-216, :300-383 and dash_roles_views.py:532-561), through the mentors
//! crate.
//!
//! A grant approves one application of the tier and organisation: the
//! newest open one, else a new one (a revoked one stays final, as the admin
//! assignment does). An existing application keeps its groups and gains the
//! requested ones (Django's additive grant); the five-group cap applies, as
//! everywhere else a mentor gains groups. [`mentors::grant::approve`] writes
//! the profile, the scope grants, the group and organisation links and the
//! Mentor role link. A removal revokes every approved application through
//! [`mentors::revoke::revoke_all`] (Django rejected them and left the
//! persona as it was).

use mentors::grant::{self, Approve, NewApplication};
use mentors::links::Changed;
use mentors::model::{APPROVED, ENTITY, MAX_PREFERRED_IGS, Tier, distinct_ids};
use platform::audit::{self, Action, Entry};
use platform::form::Errors;
use platform::json_text::JsonText;
use serde_json::json;
use sqlx::MySqlConnection;

/// A checked Mentor grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The tier.
    pub tier: Tier,
    /// The organisation `(id, title)` of a Campus or Company tier.
    pub org: Option<(String, String)>,
    /// The requested interest groups.
    pub igs: Vec<String>,
}

impl Request {
    /// The grant the Excel import gives a bare Mentor row: the general
    /// `MENTOR` tier, no organisation, no groups.
    ///
    /// ```
    /// let r = roles::grant::mentor::Request::plain();
    /// assert_eq!((r.tier.as_str(), r.org, r.igs.len()), ("MENTOR", None, 0));
    /// ```
    pub fn plain() -> Self {
        Self { tier: Tier::Mentor, org: None, igs: Vec::new() }
    }
}

/// The serializer's Mentor checks, adding to `e`; the grant when they pass.
///
/// # Errors
/// A failed query.
pub async fn validate(
    conn: &mut MySqlConnection,
    (tier, igs, org_id): (Option<Tier>, &[String], Option<&str>),
    e: &mut Errors,
) -> sqlx::Result<Option<Request>> {
    let Some(tier) = tier else {
        e.add("mentor_tier", "mentor_tier is required when assigning the Mentor role.");
        return Ok(None);
    };
    let before = e.0.len();
    if igs.is_empty() {
        if tier == Tier::Ig {
            e.add("ig_ids", "ig_ids is required for IG_MENTOR tier.");
        }
    } else {
        let active = mentors::igs::known(&mut *conn, igs, true).await?;
        let invalid: Vec<&str> =
            igs.iter().filter(|i| !active.contains(&i.to_lowercase())).map(String::as_str).collect();
        if !invalid.is_empty() {
            e.add("ig_ids", format!("The following IG IDs are invalid or not active: {}", invalid.join(", ")));
        }
    }
    let mut org = None;
    if let Some(kind) = tier.org_type() {
        match org_id.filter(|o| !o.is_empty()) {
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
    Ok((e.0.len() == before).then(|| Request { tier, org, igs: igs.to_vec() }))
}

/// The groups an existing application ends with: its own, then the
/// requested ones it lacks (ids compare without case).
///
/// ```
/// use roles::grant::mentor::merged;
/// let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
/// assert_eq!(merged(&s(&["A", "b"]), &s(&["a", "c"])), s(&["A", "b", "c"]));
/// assert_eq!(merged(&[], &s(&["c"])), s(&["c"]));
/// ```
pub fn merged(stored: &[String], requested: &[String]) -> Vec<String> {
    let mut all = stored.to_vec();
    for id in requested {
        if !all.iter().any(|s| s.eq_ignore_ascii_case(id)) {
            all.push(id.clone());
        }
    }
    all
}

/// Makes `user_id` a mentor of the request's tier, as `actor`, with the
/// user row locked by the caller. Returns whether the application was
/// created (`mentor_profile_created`, as Django names it) and who changed.
///
/// # Errors
/// The cap refusal as `ig_ids`, or a failed query.
pub async fn provision(
    conn: &mut MySqlConnection,
    user_id: &str,
    actor: &str,
    r: &Request,
) -> sqlx::Result<Result<(bool, Changed), Errors>> {
    let org_id = r.org.as_ref().map(|o| o.0.as_str());
    let open: Option<(String, Option<JsonText>)> = sqlx::query_as(
        "SELECT id, CAST(preferred_ig_ids AS CHAR) FROM mentor_application WHERE user_id = ? AND mentor_tier = ? \
         AND org_id <=> ? AND status <> 'GRANT_REVOKED' ORDER BY created_at DESC, id DESC LIMIT 1 FOR UPDATE",
    )
    .bind(user_id)
    .bind(r.tier.as_str())
    .bind(org_id)
    .fetch_optional(&mut *conn)
    .await?;
    let igs = match &open {
        Some((_, stored)) => merged(&mentors::igs::stored(stored.as_ref().map(|j| &j.0)), &r.igs),
        None => r.igs.clone(),
    };
    let effective = mentors::igs::effective(&mut *conn, user_id, &igs, open.as_ref().map(|o| o.0.as_str())).await?;
    if effective.len() > MAX_PREFERRED_IGS {
        let mut e = Errors::default();
        e.add("ig_ids", mentors::model::over_cap("This grant would give the mentor", effective.len()));
        return Ok(Err(e));
    }
    let (app_id, created) = if let Some((id, _)) = open {
        (id, false)
    } else {
        let n = NewApplication {
            user_id,
            tier: r.tier,
            org_id,
            status: APPROVED,
            reason: None,
            igs: (!igs.is_empty()).then_some(igs.as_slice()),
            actor,
            expires_in_days: None,
        };
        (grant::insert(&mut *conn, &n).await?, true)
    };
    let approve = Approve { app_id: &app_id, user_id, tier: r.tier, org_id, igs: &igs, actor, supersede: false };
    let changed = grant::approve(&mut *conn, &approve).await?;
    let entry = Entry {
        action: Action::MentorVerify,
        actor_id: actor,
        subject_id: Some(user_id),
        ig_id: None,
        entity_name: ENTITY,
        entity_id: &app_id,
        old_data: None,
        new_data: Some(json!({
            "status": APPROVED,
            "mentor_tier": r.tier.as_str(),
            "org_id": org_id,
            "ig_ids": distinct_ids(&igs),
            "role_grant": true,
        })),
        remarks: Some(format!("Mentor role granted as {}.", r.tier.as_str())),
    };
    audit::record(conn, entry).await?;
    Ok(Ok((created, changed)))
}

/// The Mentor side of removing the role from `user_id`, as `actor`, after
/// the caller deleted the links: every approved application is revoked.
///
/// # Errors
/// A failed query.
pub async fn remove(conn: &mut MySqlConnection, user_id: &str, actor: &str) -> sqlx::Result<Changed> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM mentor_application WHERE user_id = ? AND status = 'APPROVED' ORDER BY id FOR UPDATE",
    )
    .bind(user_id)
    .fetch_all(&mut *conn)
    .await?;
    let changed = mentors::revoke::revoke_all(&mut *conn, &ids, actor, None).await?;
    mentors::links::settle_persona(conn, user_id).await?;
    Ok(changed)
}

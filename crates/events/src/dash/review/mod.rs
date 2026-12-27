//! The review queue: approve and reject at four tiers, the admin list and
//! featuring ([`admin`], [`tiers`]).
//!
//! Every decision, in one transaction with the event row locked: the new
//! status, an `events_log` row (`EVENT_APPROVED` / `EVENT_REJECTED` with
//! `{Status: {from, to}}`), the tier's audit row as Django writes it
//! ([`Tier::audit`]: `IG_EVENT_*` at the mentor tier, `CAMPUS_EVENT_*`,
//! `COMPANY_EVENT_*`, none at the admin tier), and the notices
//! ([`super::notice`]), written before the commit and sent after it.
//!
//! No one approves an event they created, at any tier, Admins included:
//! [`own_event`], Django's company-tier answer (HTTP 400, `statusCode` 403,
//! "You cannot approve your own event submission.").

pub mod admin;
pub mod tiers;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use notify::dispatch::Outbox;
use platform::Core;
use platform::audit::{self, Action, Entry};
use platform::envelope::{ApiError, ApiResult};
use platform::form::Body;
use platform::permission::{RoleSet, role};
use serde_json::json;
use sqlx::{MySql, MySqlConnection, Transaction};

use super::access::{self, Scopes};
use super::history::{self, action, change};
use super::notice::{self, About};
use super::status::{self, PENDING_ADMIN, PENDING_CAMPUS, PENDING_MENTOR, REJECTED};
use crate::rows::EventRow;

/// The self-approval refusal.
pub const OWN_EVENT: &str = "You cannot approve your own event submission.";

/// The campus tier's titles (`CampusEventApproveAPI`); Admins decide
/// through `event.review`.
pub const CAMPUS_TIER: [&str; 5] =
    [role::CAMPUS_LEAD, role::ZONAL_CAMPUS_LEAD, role::DISTRICT_CAMPUS_LEAD, role::ENABLER, role::LEAD_ENABLER];

/// Who decides, as the notices name them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// `admin/…`.
    Admin,
    /// `mentor/…`.
    Mentor,
    /// `campus/…`.
    Campus,
    /// `company/…`.
    Company,
}

impl Tier {
    /// `approver_role` in the notices.
    ///
    /// ```
    /// use events::dash::review::Tier;
    /// assert_eq!([Tier::Admin, Tier::Mentor, Tier::Campus, Tier::Company].map(Tier::role),
    ///            ["admin", "mentor", "campus lead", "company owner"]);
    /// ```
    pub fn role(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Mentor => "mentor",
            Self::Campus => "campus lead",
            Self::Company => "company owner",
        }
    }

    /// The audit row Django writes for a decision at this tier, `None` at
    /// the admin tier (`AdminEventApproveAPI` writes none).
    ///
    /// ```
    /// use events::dash::review::Tier;
    /// use platform::audit::Action;
    /// assert_eq!(Tier::Admin.audit(true), None);
    /// assert_eq!(Tier::Admin.audit(false), None);
    /// assert_eq!(Tier::Mentor.audit(true), Some(Action::IgEventApprove));
    /// assert_eq!(Tier::Mentor.audit(false), Some(Action::IgEventReject));
    /// assert_eq!(Tier::Campus.audit(true), Some(Action::CampusEventApprove));
    /// assert_eq!(Tier::Campus.audit(false), Some(Action::CampusEventReject));
    /// assert_eq!(Tier::Company.audit(true), Some(Action::CompanyEventApprove));
    /// assert_eq!(Tier::Company.audit(false), Some(Action::CompanyEventReject));
    /// ```
    pub fn audit(self, approved: bool) -> Option<Action> {
        match (self, approved) {
            (Self::Admin, _) => None,
            (Self::Mentor, true) => Some(Action::IgEventApprove),
            (Self::Mentor, false) => Some(Action::IgEventReject),
            (Self::Campus, true) => Some(Action::CampusEventApprove),
            (Self::Campus, false) => Some(Action::CampusEventReject),
            (Self::Company, true) => Some(Action::CompanyEventApprove),
            (Self::Company, false) => Some(Action::CompanyEventReject),
        }
    }
}

/// `request.data.get('reason', '').strip()`.
///
/// ```
/// use events::dash::review::reason;
/// use platform::form::Body;
/// let body = Body::from_json(serde_json::json!({"reason": "  late  "}).as_object().unwrap().clone());
/// assert_eq!(reason(&body), "late");
/// assert_eq!(reason(&Body::from_json(Default::default())), "");
/// ```
pub fn reason(body: &Body) -> String {
    body.get("reason").map_or_else(String::new, |v| platform::py::strip(&platform::py::to_str(v)).to_owned())
}

/// The 400 for an empty reason.
pub fn reason_required(reason: &str) -> ApiResult<()> {
    if reason.is_empty() { Err(ApiError::bad("A rejection reason is required.")) } else { Ok(()) }
}

/// The refusal when `user_id` created the event (`created_by`), else
/// `None`. Django's company tier (`get_failure_response(status_code=403)`)
/// answers HTTP 400 with `statusCode` 403; every tier gives that answer.
pub fn own_event(created_by: &str, user_id: &str) -> Option<Response> {
    let body = json!({"hasError": true, "statusCode": 403, "message": {"general": [OWN_EVENT]}, "response": {}});
    (created_by == user_id).then(|| (StatusCode::BAD_REQUEST, Json(body)).into_response())
}

/// Writes the new status, the history row and the tier's audit row (none
/// at the admin tier); the moment of the change, for the notices'
/// occurrence.
async fn record(
    conn: &mut MySqlConnection,
    ev: &EventRow,
    actor: &str,
    tier: Tier,
    to: &str,
    reason: Option<&str>,
) -> sqlx::Result<chrono::NaiveDateTime> {
    let now = platform::time::now_micros();
    sqlx::query("UPDATE events SET status = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(to)
        .bind(actor)
        .bind(now)
        .bind(&ev.id)
        .execute(&mut *conn)
        .await?;
    let (kind, details) = match reason {
        Some(r) => (action::REJECTED, Some(json!({ "reason": r }))),
        None => (action::APPROVED, None),
    };
    let changes = json!({ "Status": change(json!(ev.status), json!(to)) });
    history::write(conn, &ev.id, actor, kind, Some(changes), details).await?;
    let Some(action) = tier.audit(reason.is_none()) else { return Ok(now) };
    let entry = Entry {
        action,
        actor_id: actor,
        subject_id: Some(&ev.created_by),
        ig_id: None,
        entity_name: "events",
        entity_id: &ev.id,
        old_data: Some(json!({ "status": ev.status })),
        new_data: Some(json!({ "status": to })),
        remarks: reason.map(|r| audit::clip_remarks(r).to_owned()),
    };
    audit::record(conn, entry).await?;
    Ok(now)
}

/// Moves a locked event to `to` and notifies; commits.
///
/// # Errors
/// A failed write.
pub async fn approve(
    core: &Core,
    mut tx: Transaction<'_, MySql>,
    ev: &EventRow,
    actor: &str,
    tier: Tier,
    to: &str,
) -> sqlx::Result<()> {
    let now = record(&mut tx, ev, actor, tier, to, None).await?;
    let occurrence = super::occurrence(&ev.id, now);
    let a = About::of(ev, to, &occurrence);
    let mut out = Outbox::new(core);
    notice::approved(&mut tx, &mut out, actor, tier.role(), &a).await?;
    notice::next_approver(&mut tx, &mut out, actor, &a).await?;
    out.commit(tx).await
}

/// Rejects a locked event and notifies its creator; commits.
///
/// # Errors
/// A failed write.
pub async fn reject(
    core: &Core,
    mut tx: Transaction<'_, MySql>,
    ev: &EventRow,
    actor: &str,
    tier: Tier,
    reason: &str,
) -> sqlx::Result<()> {
    let now = record(&mut tx, ev, actor, tier, REJECTED, Some(reason)).await?;
    let occurrence = super::occurrence(&ev.id, now);
    let a = About::of(ev, REJECTED, &occurrence);
    let mut out = Outbox::new(core);
    notice::rejected(&mut tx, &mut out, actor, tier.role(), reason, &a).await?;
    out.commit(tx).await
}

/// Whether the user may decide the event's current review stage: the
/// check of the matching approve route, without the self-approval rule.
/// The detail shows a pending event to them (W4-EVT-6). `admin` holds
/// `event.review`.
///
/// # Errors
/// A failed query.
pub async fn approves(
    conn: &mut MySqlConnection,
    user_id: &str,
    (roles, admin): (&RoleSet, bool),
    ev: &EventRow,
) -> sqlx::Result<bool> {
    Ok(match ev.status.as_str() {
        PENDING_ADMIN => admin,
        PENDING_CAMPUS => {
            admin
                || (CAMPUS_TIER.iter().any(|t| roles.contains(t))
                    && access::campus_member(conn, user_id, ev.scope_org_id.as_deref()).await?)
        }
        PENDING_MENTOR => match ev.organiser_type.as_str() {
            "company" => admin || access::owns_company(conn, user_id, ev.organiser_org_id.as_deref()).await?,
            "campus_ig" | "global_ig" if roles.contains("Mentor") => mentor_reach(conn, user_id, ev).await?.is_ok(),
            _ => false,
        },
        _ => false,
    })
}

/// The mentor tier's check of an IG event: `Ok` with the next status, or
/// the refusal text's verb-free key (`campus_ig`, `global_ig`, `ig`).
///
/// # Errors
/// A failed query.
pub async fn mentor_reach(
    conn: &mut MySqlConnection,
    user_id: &str,
    ev: &EventRow,
) -> sqlx::Result<Result<&'static str, MentorRefusal>> {
    let scopes = Scopes::of(conn, user_id).await?;
    if scopes.is_empty() {
        return Ok(Err(MentorRefusal::NoProfile));
    }
    Ok(match ev.organiser_type.as_str() {
        "campus_ig" if scopes.has("CAMPUS_MENTOR", ev.scope_org_id.as_deref()) => Ok(status::PENDING_CAMPUS),
        "campus_ig" => Err(MentorRefusal::CampusIg),
        "global_ig" if !scopes.any("IG_MENTOR") => Err(MentorRefusal::GlobalIg),
        "global_ig" if access::mentors_ig(conn, user_id, ev.organiser_ig_id.as_deref()).await? => {
            Ok(status::PENDING_ADMIN)
        }
        "global_ig" => Err(MentorRefusal::NotIgMentor),
        "company" => Err(MentorRefusal::Company),
        _ => Err(MentorRefusal::Unsupported),
    })
}

/// Why the mentor tier refuses an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MentorRefusal {
    /// No active grant (or an inactive mentor profile).
    NoProfile,
    /// Not a campus mentor of the event's campus.
    CampusIg,
    /// No IG mentor grant.
    GlobalIg,
    /// Not assigned to the organising IG.
    NotIgMentor,
    /// A company event.
    Company,
    /// Any other organiser.
    Unsupported,
}

impl MentorRefusal {
    /// Django's text, for `verb` "approve" or "reject". The unsupported
    /// organiser answers the approve text on both routes (W4-EVT-7: the
    /// reject route had no such branch and let a mentor reject them).
    ///
    /// ```
    /// use events::dash::review::MentorRefusal;
    /// assert_eq!(MentorRefusal::CampusIg.text("reject"), "You are not authorized to reject this Campus IG event.");
    /// assert_eq!(MentorRefusal::Unsupported.text("reject"), "Event type not supported for mentor approval.");
    /// assert_eq!(MentorRefusal::Company.text("approve"),
    ///            "Company events are approved by the company owner via the company approval endpoint, not here.");
    /// assert!(MentorRefusal::Company.text("reject").starts_with("Company events are rejected by"));
    /// ```
    pub fn text(self, verb: &str) -> String {
        match self {
            Self::NoProfile => "Active mentor profile not found.".into(),
            Self::CampusIg => format!("You are not authorized to {verb} this Campus IG event."),
            Self::GlobalIg => format!("You are not authorized to {verb} this Global IG event."),
            Self::NotIgMentor => "You are not a mentor for this Interest Group.".into(),
            Self::Company => {
                let past = if verb.ends_with('e') { format!("{verb}d") } else { format!("{verb}ed") };
                format!("Company events are {past} by the company owner via the company approval endpoint, not here.")
            }
            Self::Unsupported => "Event type not supported for mentor approval.".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn own_event_refuses_the_creator_with_django_company_answer() {
        assert!(own_event("creator", "approver").is_none());
        let res = own_event("creator", "creator").expect("the creator is refused");
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.expect("body");
        let body: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        let want = json!({"hasError": true, "statusCode": 403, "message": {"general": [OWN_EVENT]}, "response": {}});
        assert_eq!(body, want);
    }
}

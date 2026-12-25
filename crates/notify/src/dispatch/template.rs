//! Notification text (api/notification/templates.py): one in-app title and
//! body per type, and rotating push versions for seven types.
//!
//! Text is filled in as Python's `str.format(**context)` fills it: `{name}`
//! becomes the context value's `str()`, `{{` and `}}` are braces, and a
//! missing name or a stray brace renders nothing (Django logs it and sends
//! no notification).

use platform::py;
use serde_json::Value;

use super::kind::Kind;

/// A rendered title and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// Headline.
    pub title: String,
    /// Body.
    pub body: String,
    /// `<TYPE>:<key>` of the push version picked, for `push_delivery_log`.
    pub variant: Option<String>,
}

/// Django's in-app `(title, body)` of every type, in [`Kind::ALL`] order.
const IN_APP: [(Kind, &str, &str); 48] = [
    (Kind::LcJoinRequest, "New Join Request", "{requester_name} wants to join {lc_name}."),
    (Kind::LcJoinApproved, "Join Request Approved!", "Your request to join {lc_name} has been approved."),
    (Kind::LcJoinRejected, "Join Request Rejected", "Your request to join {lc_name} was not approved."),
    (
        Kind::LcMeetingScheduled,
        "New Meeting Scheduled",
        "A new meeting for {lc_name} has been scheduled on {meet_time}.",
    ),
    (Kind::LcMemberRemoved, "Removed from Circle", "You have been removed from {lc_name}."),
    (Kind::LcMemberLeft, "Member Left Circle", "{member_name} has left {lc_name}."),
    (Kind::LcInvite, "Circle Invitation", "You have been invited to join {lc_name}."),
    (Kind::EventPublished, "Event Published!", "\"{event_title}\" is now live."),
    (
        Kind::EventApprovalStage,
        "Event Approved",
        "Your event \"{event_title}\" has been approved by the {approver_role} and is progressing through review.",
    ),
    (
        Kind::EventRejected,
        "Event Rejected",
        "Your event \"{event_title}\" was rejected by the {approver_role}. Reason: {reason}",
    ),
    (Kind::EventCoOwnerAdded, "Added as Co-Owner", "You have been added as a co-owner of \"{event_title}\"."),
    (Kind::EventCoOwnerRemoved, "Removed as Co-Owner", "You have been removed as a co-owner of \"{event_title}\"."),
    (
        Kind::AdminEventPending,
        "Event Awaiting Review",
        "\"{event_title}\" by {organiser_name} is pending your approval.",
    ),
    (
        Kind::CampusEventPending,
        "Event Awaiting Review",
        "\"{event_title}\" by {organiser_name} is pending your campus approval.",
    ),
    (
        Kind::MentorEventPending,
        "Event Awaiting Review",
        "\"{event_title}\" by {organiser_name} is pending your approval.",
    ),
    (Kind::EventCancelled, "Event Cancelled", "The event \"{event_title}\" has been cancelled."),
    (
        Kind::EventCollabInvited,
        "Collaboration Invite",
        "{entity_name} has been invited to collaborate on \"{event_title}\".",
    ),
    (
        Kind::EventCollabAccepted,
        "Collaboration Accepted",
        "{entity_name} accepted the collaboration invite for \"{event_title}\".",
    ),
    (
        Kind::EventCollabRejected,
        "Collaboration Rejected",
        "{entity_name} declined the collaboration invite for \"{event_title}\". Reason: {reason}",
    ),
    (
        Kind::EventCollabRemoved,
        "Collaboration Removed",
        "{entity_name}'s collaboration on \"{event_title}\" has been removed.",
    ),
    (
        Kind::AdminCompanyPending,
        "Company Registration Pending",
        "\"{company_name}\" has registered and is awaiting your review.",
    ),
    (Kind::CompanyVerified, "Company Verified", "\"{company_name}\" has been verified."),
    (Kind::CompanyRejected, "Company Registration Rejected", "\"{company_name}\"'s registration was rejected."),
    (Kind::CompanyDeactivated, "Company Deactivated", "\"{company_name}\" has been deactivated."),
    (Kind::CompanyReactivated, "Company Reactivated", "\"{company_name}\" has been reactivated."),
    (
        Kind::CompanyDelegateInvited,
        "Company Delegate Invitation",
        "{inviter_name} has invited you to be an approval delegate for {company_name}.",
    ),
    (
        Kind::CompanyDelegateRevoked,
        "Company Delegate Access Revoked",
        "Your approval delegate access for {company_name} has been revoked.",
    ),
    (
        Kind::CompanyDelegateLeft,
        "Company Delegate Left",
        "{delegate_name} has left as an approval delegate for {company_name}.",
    ),
    (
        Kind::MentorNominated,
        "Company Mentor Approved",
        "You have been approved as a Company Mentor for {company_name}.",
    ),
    (
        Kind::CompanyMentorApplicationSubmitted,
        "New Mentor Application",
        "{applicant_name} has applied to be a mentor for {company_name}.",
    ),
    (
        Kind::CompanyMentorApplicationApproved,
        "Mentor Application Approved",
        "Your application to be a mentor for {company_name} has been approved.",
    ),
    (
        Kind::CompanyMentorApplicationRejected,
        "Mentor Application Rejected",
        "Your application to be a mentor for {company_name} was not approved.",
    ),
    (Kind::JobPendingApproval, "Job Posting Awaiting Approval", "A job \"{job_title}\" is awaiting your approval."),
    (Kind::JobApproved, "Job Posting Approved", "Your job posting \"{job_title}\" has been approved and is now live."),
    (Kind::JobNeedsRevision, "Job Posting Needs Revision", "Your job \"{job_title}\" needs changes: {note}"),
    (Kind::JobRejected, "Job Posting Rejected", "Your job posting \"{job_title}\" was rejected. Reason: {reason}"),
    (Kind::JobApplicationStatus, "Application Status Updated", "Your application for \"{job_title}\" is now {status}."),
    (Kind::KarmaAwarded, "Karma Awarded", "You earned {karma} karma for {reason}."),
    (Kind::KarmaRemoved, "Karma Removed", "{karma} karma was removed for {reason}."),
    (Kind::OfficeHoursAnnounced, "New Office Hours", "New Office Hours: \"{title}\" with {performer}."),
    (
        Kind::SaltMangoTreeAnnounced,
        "New Salt Mango Tree Episode",
        "New Salt Mango Tree episode: \"{title}\", hosted at {campus}.",
    ),
    (
        Kind::InspirationStationAnnounced,
        "New Inspiration Station Radio Episode",
        "New Inspiration Station Radio episode: \"{title}\", hosted at {campus}.",
    ),
    (
        Kind::GrabYourSuperpowersAnnounced,
        "New Grab Your Superpowers Session",
        "New Grab Your Superpowers session: \"{title}\" with {performer} at {campus}.",
    ),
    (Kind::AdminBroadcast, "{title}", "{body}"),
    (
        Kind::InternMonthlyReviewOpen,
        "Monthly review is open",
        "Your {month_name} {year} review is open until {closes_on}. Submit it before the window closes.",
    ),
    (
        Kind::InternMonthlyReviewLastDay,
        "Last day for your monthly review",
        "Today is the last day to submit your {month_name} {year} review.",
    ),
    (
        Kind::InternTenureEnded,
        "Internship ended",
        "{full_name}'s internship in {team_name} ended on {end_date}. Extend the end date or deactivate them.",
    ),
    (Kind::CompanyDetailsChanged, "Company Details Changed", "\"{company_name}\" changed its {fields}."),
];

/// The in-app `(title, body)` template of `kind`.
///
/// ```
/// use notify::dispatch::{Kind, template};
/// assert_eq!(template::in_app_template(Kind::LcInvite).0, "Circle Invitation");
/// ```
pub fn in_app_template(kind: Kind) -> (&'static str, &'static str) {
    let (_, title, body) = IN_APP[kind as usize];
    (title, body)
}

/// The push versions of `kind` as `(key, title, body)`; none for types that
/// push their in-app text.
pub fn push_versions(kind: Kind) -> &'static [(&'static str, &'static str, &'static str)] {
    match kind {
        Kind::KarmaAwarded => &[
            ("yes", "+{karma} karma ✅", "That's for {reason}. Keep going."),
            ("earned", "You earned {karma} karma", "{reason} is done and counted. Nice work."),
            ("landed", "{karma} karma, landed", "For {reason}. On to the next one."),
        ],
        Kind::LcJoinApproved => &[
            ("in", "You're in! Welcome to {lc_name} 🎉", "Say hi in the group before the next meetup."),
            ("yes", "{lc_name} said yes", "You're a member now. Check when the circle meets next."),
            ("seat", "A seat at {lc_name} is yours", "Open the circle to see the next meetup."),
        ],
        Kind::LcJoinRejected => &[
            (
                "about",
                "About your {lc_name} request",
                "It didn't work out this time. Other circles are open, take a look.",
            ),
            (
                "request",
                "Your request to {lc_name}",
                "It wasn't approved this time. You can join another circle or start your own.",
            ),
            ("update", "Update on {lc_name}", "This one didn't work out. Other circles are learning the same thing."),
        ],
        Kind::LcInvite => &[
            ("invite", "You're invited to {lc_name}", "Someone thinks you'd fit right in. Take a look."),
            ("saved", "{lc_name} saved you a seat", "Open the invite to join the circle."),
            ("join", "Join {lc_name}? 👀", "You've got an invite. Learning's better with company."),
        ],
        Kind::LcMeetingScheduled => &[
            ("new", "{lc_name}: new meetup", "Next one is on {meet_time}. Add it to your calendar."),
            ("date", "New date for {lc_name}", "{meet_time}. Bring questions, leave with answers."),
            ("on", "{lc_name} is meeting up 📅", "{meet_time}. See you there."),
        ],
        Kind::EventCancelled => &[
            ("cancelled", "{event_title} is cancelled", "Sorry about this. We'll let you know about the next one."),
            ("change", "Change of plans: {event_title}", "This event won't go ahead. Check Events for what's next."),
            ("update", "Update on {event_title}", "It has been cancelled. Sorry for the change."),
        ],
        Kind::JobApplicationStatus => &[
            ("update", "Update on your application", "{job_title}: your application is now {status}."),
            ("status", "{job_title}: {status}", "Open the app to see the details."),
            ("moved", "News on {job_title}", "Your application moved to {status}. Tap to see what's next."),
        ],
        _ => &[],
    }
}

/// The in-app text of `kind` with `context` filled in.
///
/// ```
/// use notify::dispatch::{Kind, template};
/// let r = template::in_app(Kind::KarmaAwarded, &serde_json::json!({"karma": 5, "reason": "Joining"})).unwrap();
/// assert_eq!((r.title.as_str(), r.body.as_str()), ("Karma Awarded", "You earned 5 karma for Joining."));
/// assert!(template::in_app(Kind::KarmaAwarded, &serde_json::json!({"karma": 5})).is_none());
/// ```
pub fn in_app(kind: Kind, context: &Value) -> Option<Rendered> {
    let (title, body) = in_app_template(kind);
    Some(Rendered { title: format(title, context)?, body: format(body, context)?, variant: None })
}

/// The push text of `kind`: the version `pick(count)` chooses (Django picks
/// at random), or the in-app text when the type has no versions or the
/// chosen one does not render.
///
/// ```
/// use notify::dispatch::{Kind, template};
/// let ctx = serde_json::json!({"karma": 5, "reason": "Joining"});
/// let r = template::push(Kind::KarmaAwarded, &ctx, |_| 1).unwrap();
/// assert_eq!(r.variant.as_deref(), Some("KARMA_AWARDED:earned"));
/// assert_eq!(r.title, "You earned 5 karma");
/// ```
pub fn push(kind: Kind, context: &Value, pick: impl FnOnce(usize) -> usize) -> Option<Rendered> {
    let versions = push_versions(kind);
    if !versions.is_empty()
        && let Some((key, title, body)) = versions.get(pick(versions.len()))
        && let (Some(title), Some(body)) = (format(title, context), format(body, context))
    {
        return Some(Rendered { title, body, variant: Some(format!("{}:{key}", kind.as_str())) });
    }
    in_app(kind, context)
}

/// `template.format(**context)`; `None` when a name is missing or a brace
/// is unmatched.
///
/// ```
/// use notify::dispatch::template::format;
/// use serde_json::json;
/// let ctx = json!({"a": "x", "n": 3, "f": 1.5, "b": true, "z": null});
/// assert_eq!(format("{a}-{n}-{f}-{b}-{z} {{a}}", &ctx).as_deref(), Some("x-3-1.5-True-None {a}"));
/// assert_eq!(format("{missing}", &ctx), None);
/// assert_eq!(format("a } b", &ctx), None);
/// assert_eq!(format("a { b", &ctx), None);
/// ```
pub fn format(template: &str, context: &Value) -> Option<String> {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '}' => return None,
            '{' => {
                let mut name = String::new();
                loop {
                    match chars.next()? {
                        '}' => break,
                        ch => name.push(ch),
                    }
                }
                out.push_str(&py::to_str(context.get(&name)?));
            }
            other => out.push(other),
        }
    }
    Some(out)
}

#[cfg(test)]
#[path = "template_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "template_push_tests.rs"]
mod push_tests;

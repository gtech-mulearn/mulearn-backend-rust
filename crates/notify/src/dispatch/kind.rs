//! Every Django `NotificationType` and the metadata dispatch reads from
//! `TYPE_META` and `_ENTITY_TYPE_MAP` (api/notification/types.py,
//! service.py).

/// The product module a notification belongs to (`Category`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    /// Learning circles.
    Lc,
    /// Events.
    Events,
    /// Companies.
    Company,
    /// Jobs.
    Jobs,
    /// Karma.
    Karma,
    /// Media content (office hours and shows).
    MediaContent,
    /// Admin announcements.
    Admin,
    /// Interns.
    Intern,
}

impl Category {
    /// The stored `category` value.
    ///
    /// ```
    /// assert_eq!(notify::dispatch::Category::MediaContent.as_str(), "MEDIA_CONTENT");
    /// ```
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lc => "LC",
            Self::Events => "EVENTS",
            Self::Company => "COMPANY",
            Self::Jobs => "JOBS",
            Self::Karma => "KARMA",
            Self::MediaContent => "MEDIA_CONTENT",
            Self::Admin => "ADMIN",
            Self::Intern => "INTERN",
        }
    }
}

macro_rules! kinds {
    ($($name:ident, $text:literal, $cat:ident, $push:literal, $entity:expr;)*) => {
        /// A notification type (`NotificationType`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Kind {
            $(#[doc = concat!("`", $text, "`")] $name,)*
        }

        impl Kind {
            /// Every type, in Django's order.
            pub const ALL: &'static [Kind] = &[$(Kind::$name),*];

            /// The stored `type` value.
            ///
            /// ```
            /// assert_eq!(notify::dispatch::Kind::LcJoinApproved.as_str(), "LC_JOIN_APPROVED");
            /// ```
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$name => $text,)* }
            }

            /// The type's category.
            pub fn category(self) -> Category {
                match self { $(Self::$name => Category::$cat,)* }
            }

            /// Whether the type may go out as a push (`"PUSH" in eligible`).
            pub fn pushable(self) -> bool {
                match self { $(Self::$name => $push,)* }
            }

            /// The `entity_type` a row gets when the producer names none.
            pub fn entity_type(self) -> Option<&'static str> {
                match self { $(Self::$name => $entity,)* }
            }
        }
    };
}

const LC: Option<&str> = Some("learning_circle");
const EVENT: Option<&str> = Some("event");
const COMPANY: Option<&str> = Some("company");
const DELEGATE: Option<&str> = Some("company_admin_link");
const MENTOR_APP: Option<&str> = Some("mentor_application");
const JOB: Option<&str> = Some("job");
const KARMA: Option<&str> = Some("karma_activity_log");
const MEDIA: Option<&str> = Some("media_content");
const REVIEW: Option<&str> = Some("intern_monthly_review");

kinds! {
    LcJoinRequest, "LC_JOIN_REQUEST", Lc, true, LC;
    LcJoinApproved, "LC_JOIN_APPROVED", Lc, true, LC;
    LcJoinRejected, "LC_JOIN_REJECTED", Lc, true, LC;
    LcMeetingScheduled, "LC_MEETING_SCHEDULED", Lc, true, LC;
    LcMemberRemoved, "LC_MEMBER_REMOVED", Lc, true, LC;
    LcMemberLeft, "LC_MEMBER_LEFT", Lc, true, LC;
    LcInvite, "LC_INVITE", Lc, true, LC;
    EventPublished, "EVENT_PUBLISHED", Events, true, EVENT;
    EventApprovalStage, "EVENT_APPROVAL_STAGE", Events, true, EVENT;
    EventRejected, "EVENT_REJECTED", Events, true, EVENT;
    EventCoOwnerAdded, "EVENT_CO_OWNER_ADDED", Events, true, EVENT;
    EventCoOwnerRemoved, "EVENT_CO_OWNER_REMOVED", Events, true, EVENT;
    AdminEventPending, "ADMIN_EVENT_PENDING", Events, true, EVENT;
    CampusEventPending, "CAMPUS_EVENT_PENDING", Events, true, EVENT;
    MentorEventPending, "MENTOR_EVENT_PENDING", Events, true, EVENT;
    EventCancelled, "EVENT_CANCELLED", Events, true, EVENT;
    EventCollabInvited, "EVENT_COLLAB_INVITED", Events, true, EVENT;
    EventCollabAccepted, "EVENT_COLLAB_ACCEPTED", Events, true, EVENT;
    EventCollabRejected, "EVENT_COLLAB_REJECTED", Events, true, EVENT;
    EventCollabRemoved, "EVENT_COLLAB_REMOVED", Events, true, EVENT;
    AdminCompanyPending, "ADMIN_COMPANY_PENDING", Company, true, COMPANY;
    CompanyVerified, "COMPANY_VERIFIED", Company, true, COMPANY;
    CompanyRejected, "COMPANY_REJECTED", Company, true, COMPANY;
    CompanyDeactivated, "COMPANY_DEACTIVATED", Company, true, COMPANY;
    CompanyReactivated, "COMPANY_REACTIVATED", Company, true, COMPANY;
    CompanyDelegateInvited, "COMPANY_DELEGATE_INVITED", Company, true, DELEGATE;
    CompanyDelegateRevoked, "COMPANY_DELEGATE_REVOKED", Company, true, DELEGATE;
    CompanyDelegateLeft, "COMPANY_DELEGATE_LEFT", Company, true, DELEGATE;
    MentorNominated, "MENTOR_NOMINATED", Company, true, MENTOR_APP;
    CompanyMentorApplicationSubmitted, "COMPANY_MENTOR_APPLICATION_SUBMITTED", Company, true, MENTOR_APP;
    CompanyMentorApplicationApproved, "COMPANY_MENTOR_APPLICATION_APPROVED", Company, true, MENTOR_APP;
    CompanyMentorApplicationRejected, "COMPANY_MENTOR_APPLICATION_REJECTED", Company, true, MENTOR_APP;
    JobPendingApproval, "JOB_PENDING_APPROVAL", Jobs, true, JOB;
    JobApproved, "JOB_APPROVED", Jobs, true, JOB;
    JobNeedsRevision, "JOB_NEEDS_REVISION", Jobs, true, JOB;
    JobRejected, "JOB_REJECTED", Jobs, true, JOB;
    JobApplicationStatus, "JOB_APPLICATION_STATUS", Jobs, true, Some("job_application");
    KarmaAwarded, "KARMA_AWARDED", Karma, true, KARMA;
    KarmaRemoved, "KARMA_REMOVED", Karma, true, KARMA;
    OfficeHoursAnnounced, "OFFICE_HOURS_ANNOUNCED", MediaContent, true, MEDIA;
    SaltMangoTreeAnnounced, "SALT_MANGO_TREE_ANNOUNCED", MediaContent, true, MEDIA;
    InspirationStationAnnounced, "INSPIRATION_STATION_ANNOUNCED", MediaContent, true, MEDIA;
    GrabYourSuperpowersAnnounced, "GRAB_YOUR_SUPERPOWERS_ANNOUNCED", MediaContent, true, MEDIA;
    AdminBroadcast, "ADMIN_BROADCAST", Admin, false, None;
    InternMonthlyReviewOpen, "INTERN_MONTHLY_REVIEW_OPEN", Intern, false, REVIEW;
    InternMonthlyReviewLastDay, "INTERN_MONTHLY_REVIEW_LAST_DAY", Intern, false, REVIEW;
    InternTenureEnded, "INTERN_TENURE_ENDED", Intern, false, Some("user_intern_team_link");
    CompanyDetailsChanged, "COMPANY_DETAILS_CHANGED", Company, false, COMPANY;
}

impl Kind {
    /// The type named `text`, as stored.
    ///
    /// ```
    /// use notify::dispatch::Kind;
    /// assert_eq!(Kind::parse("KARMA_AWARDED"), Some(Kind::KarmaAwarded));
    /// assert_eq!(Kind::parse("karma_awarded"), None);
    /// ```
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|k| k.as_str() == text)
    }

    /// Days a broadcast of this type stays in feeds when the producer sets
    /// no expiry (`EXPIRY_DAYS[type.lower()]`, else 7).
    ///
    /// ```
    /// use notify::dispatch::Kind;
    /// assert_eq!((Kind::EventCancelled.broadcast_days(), Kind::EventPublished.broadcast_days()), (3, 7));
    /// ```
    pub fn broadcast_days(self) -> i64 {
        if self == Self::EventCancelled { 3 } else { 7 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::push::config::defaults::PUSH_TYPES;

    #[test]
    fn every_type_is_listed_once_and_reads_back() {
        assert_eq!(Kind::ALL.len(), 48);
        for k in Kind::ALL {
            assert_eq!(Kind::parse(k.as_str()), Some(*k));
            assert_eq!(Kind::ALL.iter().filter(|o| *o == k).count(), 1);
        }
        assert_eq!(Kind::parse(""), None);
    }

    #[test]
    fn the_push_settings_list_the_pushable_types() {
        let mut pushable: Vec<&str> = Kind::ALL.iter().filter(|k| k.pushable()).map(|k| k.as_str()).collect();
        let mut listed = PUSH_TYPES.to_vec();
        pushable.sort_unstable();
        listed.sort_unstable();
        assert_eq!(pushable, listed, "the same types (the settings list them in TYPE_META order)");
    }

    #[test]
    fn categories_and_entities_follow_django() {
        let pick = |k: Kind| (k.category().as_str(), k.entity_type());
        assert_eq!(pick(Kind::LcInvite), ("LC", Some("learning_circle")));
        assert_eq!(pick(Kind::EventCollabRemoved), ("EVENTS", Some("event")));
        assert_eq!(pick(Kind::CompanyDelegateLeft), ("COMPANY", Some("company_admin_link")));
        assert_eq!(pick(Kind::MentorNominated), ("COMPANY", Some("mentor_application")));
        assert_eq!(pick(Kind::JobApplicationStatus), ("JOBS", Some("job_application")));
        assert_eq!(pick(Kind::KarmaRemoved), ("KARMA", Some("karma_activity_log")));
        assert_eq!(pick(Kind::OfficeHoursAnnounced), ("MEDIA_CONTENT", Some("media_content")));
        assert_eq!(pick(Kind::AdminBroadcast), ("ADMIN", None));
        assert_eq!(pick(Kind::InternMonthlyReviewLastDay), ("INTERN", Some("intern_monthly_review")));
        assert_eq!(pick(Kind::InternTenureEnded), ("INTERN", Some("user_intern_team_link")));
        assert_eq!(pick(Kind::CompanyDetailsChanged), ("COMPANY", Some("company")));
        let off: Vec<Kind> = Kind::ALL.iter().copied().filter(|k| !k.pushable()).collect();
        assert_eq!(
            off,
            [
                Kind::AdminBroadcast,
                Kind::InternMonthlyReviewOpen,
                Kind::InternMonthlyReviewLastDay,
                Kind::InternTenureEnded,
                Kind::CompanyDetailsChanged
            ]
        );
    }

    #[test]
    fn categories_read_as_stored() {
        let all = [
            Category::Lc,
            Category::Events,
            Category::Company,
            Category::Jobs,
            Category::Karma,
            Category::MediaContent,
            Category::Admin,
            Category::Intern,
        ];
        let names: Vec<&str> = all.iter().map(|c| c.as_str()).collect();
        assert_eq!(names, ["LC", "EVENTS", "COMPANY", "JOBS", "KARMA", "MEDIA_CONTENT", "ADMIN", "INTERN"]);
    }

    #[test]
    fn only_cancellations_expire_early() {
        for k in Kind::ALL {
            assert_eq!(k.broadcast_days(), if *k == Kind::EventCancelled { 3 } else { 7 }, "{k:?}");
        }
    }
}

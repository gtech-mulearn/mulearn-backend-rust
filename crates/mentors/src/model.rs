//! The mentor model's fixed values (Django `db/user.py` `MentorApplication`,
//! `MentorScopeGrant`, `UserMentor` and `UserSettings` choices) and the texts
//! several routes share (api/dashboard/mentor/mentor_views.py, serializers.py).

/// A mentor tier, which is also a grant's `scope_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tier {
    /// Mentors one or more interest groups.
    Ig,
    /// A general mentor, with no scope id.
    Mentor,
    /// Mentors for one verified company (its organisation).
    Company,
    /// Mentors one college; a Campus Lead nominates.
    Campus,
}

impl Tier {
    /// Every tier, in Django's `MentorTier` order.
    pub const ALL: [Self; 4] = [Self::Ig, Self::Mentor, Self::Company, Self::Campus];

    /// The stored spelling.
    ///
    /// ```
    /// use mentors::model::Tier;
    /// assert_eq!(Tier::Company.as_str(), "COMPANY_MENTOR");
    /// ```
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ig => "IG_MENTOR",
            Self::Mentor => "MENTOR",
            Self::Company => "COMPANY_MENTOR",
            Self::Campus => "CAMPUS_MENTOR",
        }
    }

    /// The tier a stored or sent value names, exactly (DRF `ChoiceField`).
    ///
    /// ```
    /// use mentors::model::Tier;
    /// assert_eq!(Tier::parse("IG_MENTOR"), Some(Tier::Ig));
    /// assert_eq!(Tier::parse("ig_mentor"), None);
    /// ```
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == value)
    }

    /// The organisation type the tier's `org` must have, if it needs one.
    ///
    /// ```
    /// use mentors::model::Tier;
    /// assert_eq!(Tier::Campus.org_type(), Some("College"));
    /// assert_eq!(Tier::Ig.org_type(), None);
    /// ```
    pub const fn org_type(self) -> Option<&'static str> {
        match self {
            Self::Company => Some("Company"),
            Self::Campus => Some("College"),
            Self::Ig | Self::Mentor => None,
        }
    }

    /// `str(tier).replace('_', ' ').lower()`, as messages name it.
    ///
    /// ```
    /// use mentors::model::Tier;
    /// assert_eq!(Tier::Company.spoken(), "company mentor");
    /// ```
    pub fn spoken(self) -> String {
        self.as_str().replace('_', " ").to_lowercase()
    }
}

/// `MentorApplication.Status.PENDING`.
pub const PENDING: &str = "PENDING";
/// `MentorApplication.Status.APPROVED`.
pub const APPROVED: &str = "APPROVED";
/// `MentorApplication.Status.REJECTED`.
pub const REJECTED: &str = "REJECTED";
/// `MentorApplication.Status.GRANT_REVOKED`: removed after approval; final.
pub const GRANT_REVOKED: &str = "GRANT_REVOKED";

/// Most interest groups a mentor may hold at once, across every approved
/// application (`MAX_PREFERRED_IGS`).
pub const MAX_PREFERRED_IGS: usize = 5;

/// Days a nomination or a change request waits before it expires.
pub const NOMINATION_EXPIRY_DAYS: i64 = 14;

/// `UserMentor.HoursCommitment` values.
pub const HOURS: [&str; 5] = ["0-1", "1-2", "2-5", "5-10", "10+"];

/// The `entity_name` of audit rows about an application.
pub const ENTITY: &str = "mentor_application";

/// `UserSettings.PersonaType.LEARNER`.
pub const LEARNER: &str = "learner";
/// `UserSettings.PersonaType.MENTOR`.
pub const MENTOR_PERSONA: &str = "mentor";

/// Every lookup of an application by id that finds none.
pub const NO_APPLICATION: &str = "Mentor application not found.";
/// A mentor profile lookup that finds none.
pub const NO_PROFILE: &str = "Mentor profile not found.";
/// `IG_UNAVAILABLE_ERROR`.
pub const IG_UNAVAILABLE: &str =
    "One or more selected Interest Groups are no longer available. Remove them and try again.";
/// `CAMPUS_MENTOR_SELF_SERVICE_ERROR`.
pub const CAMPUS_SELF_SERVICE: &str = "Campus Mentor is assigned by your Campus Lead and can't be applied for.";

/// The cap message of a change that would pass [`MAX_PREFERRED_IGS`].
///
/// ```
/// assert_eq!(
///     mentors::model::over_cap("Approving this application would give the mentor", 6),
///     "Approving this application would give the mentor 6 active Interest Groups, exceeding the maximum of 5."
/// );
/// ```
pub fn over_cap(lead: &str, n: usize) -> String {
    format!("{lead} {n} active Interest Groups, exceeding the maximum of {MAX_PREFERRED_IGS}.")
}

/// Ids lower-cased, blanks dropped, first spelling kept, in order: the id
/// columns compare case-insensitively, so two spellings are one group.
///
/// ```
/// use mentors::model::distinct_ids;
/// assert_eq!(distinct_ids(["A", "a", "", "b"]), vec!["a".to_owned(), "b".to_owned()]);
/// ```
pub fn distinct_ids<S: AsRef<str>>(ids: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut seen = Vec::new();
    for id in ids {
        let id = id.as_ref().trim().to_lowercase();
        if !id.is_empty() && !seen.contains(&id) {
            seen.push(id);
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_round_trip_and_name_their_org_type() {
        for t in Tier::ALL {
            assert_eq!(Tier::parse(t.as_str()), Some(t));
        }
        assert_eq!(Tier::parse(""), None);
        assert_eq!(Tier::Company.org_type(), Some("Company"));
        assert_eq!(Tier::Mentor.org_type(), None);
        assert_eq!(Tier::Ig.spoken(), "ig mentor");
    }

    #[test]
    fn ids_fold_case_and_keep_order() {
        assert_eq!(distinct_ids([" X ", "y", "x"]), ["x", "y"]);
        assert_eq!(distinct_ids(Vec::<String>::new()), Vec::<String>::new());
    }
}

//! Scope kinds (roles-as-data plan 4.4): the dimensions a role's links
//! carry, and so where a grant held through that role applies.
//!
//! Today the kind is encoded in the title: `"{code} IGLead"` is one group,
//! campus staff act on their own campus, zonal and district leads on their
//! zone and district (the handlers narrow it). Step 3 of the plan stores it
//! as `role.scope_kind`; until then [`ScopeKind::of_title`] reads it from the
//! title, and [`crate::permission::Rule::scopes`] lists the kinds a rule's
//! default holders use, which the role editor offers for that permission.

use super::role;

/// The title suffixes that encode an interest group's code, and the kind each
/// gives. The campus ones come first: none of them ends with another.
const CODED: [(&str, ScopeKind); 4] = [
    (role::IG_CAMPUS_LEAD_SUFFIX, ScopeKind::IgCampus),
    (role::IG_CAMPUS_COLEAD_SUFFIX, ScopeKind::IgCampus),
    (role::LEGACY_IG_CAMPUS_LEAD_SUFFIX, ScopeKind::IgCampus),
    (role::PER_IG_LEAD_SUFFIX, ScopeKind::Ig),
];

/// What a role's links carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ScopeKind {
    /// Nothing: the grant applies everywhere (Admins, Fellow, the platform
    /// IG Lead, a capability's holders).
    None,
    /// One interest group (`"{code} IGLead"`).
    Ig,
    /// One interest group on the holder's own campus (`"{code} CampusIGLead"`,
    /// `"{code} CampusIGCoLead"`).
    IgCampus,
    /// One campus: campus staff (Campus Lead, Lead Enabler, Enabler).
    Campus,
    /// One zone: the Zonal Campus Lead.
    Zone,
    /// One district: the District Campus Lead.
    District,
}

impl ScopeKind {
    /// Every kind, in order.
    pub const ALL: [Self; 6] = [Self::None, Self::Ig, Self::IgCampus, Self::Campus, Self::Zone, Self::District];

    /// The scope kind with this stored name, matched exactly.
    ///
    /// ```
    /// use platform::permission::ScopeKind;
    /// assert_eq!(ScopeKind::parse("ig_campus"), Some(ScopeKind::IgCampus));
    /// assert_eq!(ScopeKind::parse("Zone"), None);
    /// ```
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// The stored name (`role.scope_kind`).
    ///
    /// ```
    /// use platform::permission::ScopeKind;
    /// let names: Vec<&str> = ScopeKind::ALL.iter().map(|k| k.name()).collect();
    /// assert_eq!(names, ["none", "ig", "ig_campus", "campus", "zone", "district"]);
    /// ```
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Ig => "ig",
            Self::IgCampus => "ig_campus",
            Self::Campus => "campus",
            Self::Zone => "zone",
            Self::District => "district",
        }
    }

    /// The kind a title encodes today, matched exactly. A title with no
    /// scope, a cluster lead's among them (a title rule kept in the groups
    /// crate), is [`ScopeKind::None`].
    ///
    /// ```
    /// use platform::permission::ScopeKind;
    /// assert_eq!(ScopeKind::of_title("AI IGLead"), ScopeKind::Ig);
    /// assert_eq!(ScopeKind::of_title("AI CampusIGLead"), ScopeKind::IgCampus);
    /// assert_eq!(ScopeKind::of_title("AI CampusIGCoLead"), ScopeKind::IgCampus);
    /// assert_eq!(ScopeKind::of_title("AI CampusLead"), ScopeKind::IgCampus, "the legacy name");
    /// assert_eq!(ScopeKind::of_title("Lead Enabler"), ScopeKind::Campus);
    /// assert_eq!(ScopeKind::of_title("Zonal Campus Lead"), ScopeKind::Zone);
    /// assert_eq!(ScopeKind::of_title("District Campus Lead"), ScopeKind::District);
    /// assert_eq!(ScopeKind::of_title("IG Lead"), ScopeKind::None, "the platform lead");
    /// assert_eq!(ScopeKind::of_title(" IGLead"), ScopeKind::None, "no code");
    /// assert_eq!(ScopeKind::of_title("campus lead"), ScopeKind::None, "case counts");
    /// ```
    pub fn of_title(title: &str) -> Self {
        Self::of_coded(title).unwrap_or_else(|| Self::of_plain(title))
    }

    /// The interest group code a group lead's title encodes: `"AI"` for
    /// `"AI IGLead"` and the campus lead titles; `None` for any other title.
    ///
    /// ```
    /// use platform::permission::ScopeKind;
    /// assert_eq!(ScopeKind::ig_code("AI IGLead"), Some("AI"));
    /// assert_eq!(ScopeKind::ig_code("WEB CampusIGCoLead"), Some("WEB"));
    /// assert_eq!(ScopeKind::ig_code("IG Lead"), None);
    /// assert_eq!(ScopeKind::ig_code(" IGLead"), None);
    /// ```
    pub fn ig_code(title: &str) -> Option<&str> {
        CODED.iter().find_map(|(suffix, _)| title.strip_suffix(suffix).filter(|code| !code.is_empty()))
    }

    fn of_coded(title: &str) -> Option<Self> {
        CODED
            .iter()
            .find(|(suffix, _)| title.strip_suffix(suffix).is_some_and(|code| !code.is_empty()))
            .map(|(_, kind)| *kind)
    }

    fn of_plain(title: &str) -> Self {
        if role::CAMPUS_STAFF.contains(&title) {
            Self::Campus
        } else if title == role::ZONAL_CAMPUS_LEAD {
            Self::Zone
        } else if title == role::DISTRICT_CAMPUS_LEAD {
            Self::District
        } else {
            Self::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ScopeKind::{self, Campus, District, Ig, IgCampus, None, Zone};
    use crate::capability::kind;
    use crate::permission::{Grant, Permission, Rule};

    #[test]
    fn of_title_reads_the_scope_each_title_encodes() {
        let cases = [
            ("AI IGLead", Ig),
            ("AI CampusIGLead", IgCampus),
            ("AI CampusIGCoLead", IgCampus),
            ("AI CampusLead", IgCampus),
            ("Campus Lead", Campus),
            ("Lead Enabler", Campus),
            ("Enabler", Campus),
            ("Zonal Campus Lead", Zone),
            ("District Campus Lead", District),
            ("Admins", None),
            ("IG Lead", None),
            (" IGLead", None),
            (" CampusIGLead", None),
            (" CampusLead", None),
            ("campus lead", None),
        ];
        for (title, expected) in cases {
            assert_eq!(ScopeKind::of_title(title), expected, "{title:?}");
        }
    }

    #[test]
    fn ig_code_reads_the_code_of_each_coded_title() {
        let cases = [
            ("AI IGLead", Some("AI")),
            ("AI CampusIGLead", Some("AI")),
            ("AI CampusIGCoLead", Some("AI")),
            ("AI CampusLead", Some("AI")),
            ("IG Lead", Option::None),
            ("Campus Lead", Option::None),
            (" IGLead", Option::None),
            (" CampusIGCoLead", Option::None),
            ("AI iglead", Option::None),
        ];
        for (title, expected) in cases {
            assert_eq!(ScopeKind::ig_code(title), expected, "{title:?}");
        }
    }

    #[test]
    fn scope_names_are_the_plans_values() {
        let names: Vec<&str> = ScopeKind::ALL.iter().map(|k| k.name()).collect();
        assert_eq!(names, ["none", "ig", "ig_campus", "campus", "zone", "district"]);
    }

    #[test]
    fn scopes_of_a_rule_held_without_titles() {
        let rule = |grant| Rule::new(Permission::VoucherView, "x.view", "X", grant);
        assert_eq!(rule(Grant::to(&[]).or_capability(kind::LC_REPORTS)).scopes(), [None], "a capability is everywhere");
        assert_eq!(rule(Grant::to(&[]).and_ig_leads()).scopes(), [Ig], "per-IG leads only");
        assert!(rule(Grant::to(&[])).scopes().is_empty(), "nobody holds it");
    }
}

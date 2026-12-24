//! The four organisation types (`utils.types.OrganizationType`).
//!
//! Django kept `org_type` as free text and checked it with Python `==`, so
//! `college` was stored, got no `college` row and no affiliation, yet listed
//! as College through the column's collation (W3-ORG-9). A write here takes
//! the four names compared as that collation compares them and stores the
//! canonical spelling; any other text is [`BAD_TYPE`].

pub use accounts::org_request::BAD_TYPE;

/// One organisation type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrgType {
    /// `College`.
    College,
    /// `Company`.
    Company,
    /// `Community`.
    Community,
    /// `School`.
    School,
}

impl OrgType {
    /// Every type, in `accounts::org_request::TYPES` order.
    pub const ALL: [Self; 4] = [Self::College, Self::Company, Self::Community, Self::School];

    /// The canonical spelling.
    ///
    /// ```
    /// assert_eq!(orgs::kind::OrgType::Community.as_str(), "Community");
    /// ```
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::College => "College",
            Self::Company => "Company",
            Self::Community => "Community",
            Self::School => "School",
        }
    }

    /// The type `text` names, compared case- and accent-folded as
    /// `utf8mb4_0900_ai_ci` compares (trailing spaces count, as the
    /// collation is `NO PAD`).
    ///
    /// ```
    /// use orgs::kind::OrgType;
    /// assert_eq!(OrgType::parse("college"), Some(OrgType::College));
    /// assert_eq!(OrgType::parse("SCHOOL"), Some(OrgType::School));
    /// assert_eq!(OrgType::parse("Collège"), Some(OrgType::College));
    /// assert_eq!(OrgType::parse("College "), None);
    /// assert_eq!(OrgType::parse("Foo"), None);
    /// ```
    pub fn parse(text: &str) -> Option<Self> {
        let folded = platform::search::fold(text);
        Self::ALL.into_iter().find(|t| platform::search::fold(t.as_str()) == folded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_the_request_types() {
        assert_eq!(OrgType::ALL.map(OrgType::as_str), accounts::org_request::TYPES);
        for t in OrgType::ALL {
            assert_eq!(OrgType::parse(t.as_str()), Some(t));
            assert_eq!(OrgType::parse(&t.as_str().to_uppercase()), Some(t));
        }
        assert_eq!(OrgType::parse(""), None);
        assert_eq!(OrgType::parse("Colleges"), None);
    }
}

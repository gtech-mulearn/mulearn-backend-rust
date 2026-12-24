//! Execom role titles: which office a title names, compared folded (case and accents, as the role and
//! directory columns' collation compares them, W3-CMP-12), and the spellings Django gave them.
//!
//! The decision whether a title is a system title is [`roles::system::is_reserved`] (in SQL, every
//! `RoleType` title and interest-group role pattern); [`kind`] and [`is_ig`] only pick the refusal's text.

use platform::permission::role;
use platform::search::fold;

/// What a title names, for the execom routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Campus Lead: changed through `transfer-lead-role/` only.
    CampusLead,
    /// Lead Enabler: changed through `transfer-enabler-role/` only (B-Q2).
    LeadEnabler,
    /// Enabler: the one system role the execom may grant and remove (B-Q2).
    Enabler,
    /// Any other title.
    Other,
}

/// Python's `" ".join(raw.strip().split())`: runs of whitespace as one space, none at the ends.
///
/// ```
/// assert_eq!(campus::manage::execom::titles::collapse("  Tech \t  Lead\n"), "Tech Lead");
/// assert_eq!(campus::manage::execom::titles::collapse(" \u{a0} "), "");
/// ```
pub fn collapse(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The [`Kind`] of `title`, its whitespace collapsed and folded.
///
/// ```
/// use campus::manage::execom::titles::{Kind, kind};
/// assert_eq!(kind(" campus   LEAD "), Kind::CampusLead);
/// assert_eq!(kind("lead enabler"), Kind::LeadEnabler);
/// assert_eq!(kind("ÉNABLER"), Kind::Enabler);
/// assert_eq!(kind("Treasurer"), Kind::Other);
/// ```
pub fn kind(title: &str) -> Kind {
    let t = fold(&collapse(title));
    [(role::CAMPUS_LEAD, Kind::CampusLead), (role::LEAD_ENABLER, Kind::LeadEnabler), (role::ENABLER, Kind::Enabler)]
        .into_iter()
        .find(|(name, _)| fold(name) == t)
        .map_or(Kind::Other, |(_, k)| k)
}

/// Whether `title` ends like an interest-group role (`" IGLead"`, `" CampusIGLead"`, ...; folded).
///
/// ```
/// use campus::manage::execom::titles::is_ig;
/// assert!(is_ig("WEB CampusIGLead") && is_ig("web  campusigcolead") && is_ig("AI CampusLead"));
/// assert!(is_ig("Coders clusterIGLead") && is_ig("ai iglead"));
/// assert!(!is_ig("Treasurer") && !is_ig("WEBCampusIGLead") && !is_ig("Campus Lead"));
/// ```
pub fn is_ig(title: &str) -> bool {
    let t = fold(&collapse(title));
    roles::system::SUFFIXES.iter().any(|suffix| t.ends_with(&fold(suffix)))
}

/// A chapter seat: the chapter's lead or co-lead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seat {
    /// `"{code} CampusIGLead"`, the chapter's `lead_id`.
    Lead,
    /// `"{code} CampusIGCoLead"`, the chapter's `co_lead_id`.
    CoLead,
}

impl Seat {
    /// The chapter column of the seat.
    ///
    /// ```
    /// use campus::manage::execom::titles::Seat;
    /// assert_eq!((Seat::Lead.column(), Seat::CoLead.column()), ("lead_id", "co_lead_id"));
    /// ```
    pub const fn column(self) -> &'static str {
        match self {
            Self::Lead => "lead_id",
            Self::CoLead => "co_lead_id",
        }
    }
}

/// The chapter seat a stored title names, with its group code (Django stripped `"CampusIGLead"` or
/// `"CampusIGCoLead"` and the spaces before it; here the ending is compared without case).
///
/// ```
/// use campus::manage::execom::titles::{Seat, seat};
/// assert_eq!(seat("WEB CampusIGLead"), Some(("WEB", Seat::Lead)));
/// assert_eq!(seat("ai campusigcolead"), Some(("ai", Seat::CoLead)));
/// assert_eq!(seat("CampusIGLead"), None);
/// assert_eq!(seat("Treasurer"), None);
/// ```
pub fn seat(title: &str) -> Option<(&str, Seat)> {
    [("CampusIGCoLead", Seat::CoLead), ("CampusIGLead", Seat::Lead)].into_iter().find_map(|(suffix, seat)| {
        let start = title.len().checked_sub(suffix.len())?;
        let end = title.get(start..).filter(|end| end.eq_ignore_ascii_case(suffix))?;
        let code = title[..title.len() - end.len()].trim();
        (!code.is_empty()).then_some((code, seat))
    })
}

/// Python's `str.title()`: each letter after a letter lowercased, every other letter uppercased (Django's
/// `normalize_role_title` spelling of a new directory title).
///
/// ```
/// use campus::manage::execom::titles::python_title;
/// assert_eq!(python_title("tech LEAD"), "Tech Lead");
/// assert_eq!(python_title("3d design-team's"), "3D Design-Team'S");
/// assert_eq!(python_title("ìg lead"), "Ìg Lead");
/// ```
pub fn python_title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut after_letter = false;
    for c in text.chars() {
        if after_letter {
            out.extend(c.to_lowercase());
        } else {
            out.extend(c.to_uppercase());
        }
        after_letter = c.is_alphabetic() && (c.is_lowercase() || c.is_uppercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn collapse_is_idempotent_and_trimmed(s in "\\PC{0,30}") {
            let once = collapse(&s);
            prop_assert_eq!(collapse(&once), once.clone());
            prop_assert_eq!(once.trim(), once.as_str());
            prop_assert!(!once.contains("  "));
        }

        #[test]
        fn python_title_keeps_the_letters(s in "[a-zA-Z ]{0,30}") {
            let t = python_title(&s);
            prop_assert_eq!(t.to_lowercase(), s.to_lowercase());
            prop_assert_eq!(python_title(&t), t);
        }
    }

    #[test]
    fn a_kind_needs_the_whole_title() {
        assert_eq!(kind("Campus Lead Assistant"), Kind::Other);
        assert_eq!(kind("Enablers"), Kind::Other);
        assert!(!is_ig("IGLead Club"));
    }
}

//! Who may write which community partner
//! ([ADR 0032](../../../../docs/adr/0032-ig-leads-edit-their-own-igs-partners.md)).
//!
//! - Admins, Associate and the platform-wide "IG Lead" write any partner.
//! - A "{code} IGLead" creates and edits a partner only when every group it
//!   is linked to, before and after the change, is one they lead, and it
//!   stays linked to at least one (so no lead leaves a partner only Admins
//!   can reach).
//! - A "{code} IGLead" deleting a partner that is also shown on groups they
//!   do not lead takes it off their own groups only: the links to the groups
//!   they lead go, the partner and its other links stay (owner, 2026-12-19).
//!   The dashboard's Manage IG screen offers only "delete", and the lead may
//!   change only their own groups' pages.

use platform::permission::Access;

/// Whether `access` may create or edit a partner linked to `groups`.
pub(super) fn may_write<'a>(access: &Access, groups: impl IntoIterator<Item = &'a str>) -> bool {
    if matches!(access, Access::Everywhere) {
        return true;
    }
    let mut linked = false;
    for group in groups {
        if !access.covers_ig(group) {
            return false;
        }
        linked = true;
    }
    linked
}

/// What a delete by `access` does to a partner linked to `groups`.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Removal {
    /// The partner and all its links.
    Whole,
    /// Only the links to these groups, the ones the caller leads.
    Links(Vec<String>),
    /// Nothing: the partner is on none of the caller's groups.
    Refused,
}

/// The delete `access` may make of a partner linked to `groups`.
pub(super) fn removal(access: &Access, groups: &[String]) -> Removal {
    if may_write(access, groups.iter().map(String::as_str)) {
        return Removal::Whole;
    }
    let mine: Vec<String> = groups.iter().filter(|g| access.covers_ig(g)).cloned().collect();
    if mine.is_empty() { Removal::Refused } else { Removal::Links(mine) }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use platform::permission::Access;

    use super::{Removal, may_write, removal};

    fn led() -> Access {
        Access::InIgs(BTreeSet::from(["ai".to_owned(), "web".to_owned()]))
    }

    fn groups(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|&s| s.to_owned()).collect()
    }

    #[test]
    fn per_ig_leads_write_only_partners_wholly_in_their_groups() {
        assert!(may_write(&led(), ["ai"]));
        assert!(may_write(&led(), ["ai", "web"]));
        assert!(!may_write(&led(), ["ai", "cloud"]), "shared with a group they do not lead");
        assert!(!may_write(&led(), []), "linked to no group");
        assert!(!may_write(&led(), ["AI"]), "ids compare exactly");
        assert!(may_write(&Access::Everywhere, []));
        assert!(!may_write(&Access::Nowhere, ["ai"]));
    }

    #[test]
    fn a_lead_deleting_a_shared_partner_takes_it_off_their_groups_only() {
        assert_eq!(removal(&led(), &groups(&["ai", "web"])), Removal::Whole);
        assert_eq!(removal(&led(), &groups(&["web", "cloud"])), Removal::Links(groups(&["web"])));
        assert_eq!(
            removal(&led(), &groups(&["ai", "cloud", "web", "iot"])),
            Removal::Links(groups(&["ai", "web"])),
            "every group they lead, in link order"
        );
        assert_eq!(removal(&led(), &groups(&["cloud"])), Removal::Refused);
        assert_eq!(removal(&led(), &[]), Removal::Refused, "a partner on no group stays with Admins");
        assert_eq!(removal(&Access::Everywhere, &groups(&["cloud"])), Removal::Whole);
        assert_eq!(removal(&Access::Everywhere, &[]), Removal::Whole);
        assert_eq!(removal(&Access::Nowhere, &groups(&["ai"])), Removal::Refused);
    }
}

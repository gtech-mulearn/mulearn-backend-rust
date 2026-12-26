//! Role titles the rules use (Django's `RoleType`, `utils/types.py`), and
//! how to tell a fixed title and an interest group's member label.

use crate::search::fold;

/// `RoleType.ADMIN`.
pub const ADMINS: &str = "Admins";
/// `RoleType.ASSOCIATE`.
pub const ASSOCIATE: &str = "Associate";
/// `RoleType.FELLOW`.
pub const FELLOW: &str = "Fellow";
/// `RoleType.TECH_TEAM`.
pub const TECH_TEAM: &str = "Tech Team";
/// `RoleType.IG_LEAD`: leads every interest group.
pub const IG_LEAD: &str = "IG Lead";
/// `RoleType.IG_LEAD_ROLE(code)` is `"{code} IGLead"`: leads one group.
pub const PER_IG_LEAD_SUFFIX: &str = " IGLead";
/// Titles issued before release 1.91 ended in `" CampusLead"`; Django
/// reads them as `" CampusIGLead"` (`_with_renamed_role_titles`).
pub const LEGACY_IG_CAMPUS_LEAD_SUFFIX: &str = " CampusLead";
/// The current per-IG campus lead suffix.
pub const IG_CAMPUS_LEAD_SUFFIX: &str = " CampusIGLead";
/// `RoleType.IG_CAMPUS_COLEAD_ROLE(code)` is `"{code} CampusIGCoLead"`.
pub const IG_CAMPUS_COLEAD_SUFFIX: &str = " CampusIGCoLead";
/// `"{cluster} ClusterIGLead"` (alter-1.65), lowercased: reviews one
/// cluster's IG-lead tasks.
pub const CLUSTER_LEAD_SUFFIX: &str = " clusteriglead";
/// `RoleType.CAMPUS_LEAD`.
pub const CAMPUS_LEAD: &str = "Campus Lead";
/// `RoleType.LEAD_ENABLER`.
pub const LEAD_ENABLER: &str = "Lead Enabler";
/// `RoleType.ENABLER`.
pub const ENABLER: &str = "Enabler";
/// The staff of one campus (`campus_staff_required`).
pub const CAMPUS_STAFF: &[&str] = &[CAMPUS_LEAD, LEAD_ENABLER, ENABLER];
/// `RoleType.ZONAL_CAMPUS_LEAD`.
pub const ZONAL_CAMPUS_LEAD: &str = "Zonal Campus Lead";
/// `RoleType.DISTRICT_CAMPUS_LEAD`.
pub const DISTRICT_CAMPUS_LEAD: &str = "District Campus Lead";
/// `RoleType.COMPANY`.
pub const COMPANY: &str = "Company";
/// `RoleType.MENTOR`: held while a mentor application is approved.
pub const MENTOR: &str = "Mentor";
/// `RoleType.COMIC_ADMIN`: muComics comment moderation.
pub const COMIC_ADMIN: &str = "Comic Admin";
/// `RoleType.INTERN`: held while a user is on an intern team.
pub const INTERN: &str = "Intern";
/// `RoleType.INTERN_LEAD`: held with [`INTERN`] by a team's leads.
pub const INTERN_LEAD: &str = "Intern Lead";
/// `RoleType.STUDENT`: given with a college membership.
pub const STUDENT: &str = "Student";
/// The fixed role titles (`RoleType`). None of them is ever an
/// interest-group member label.
pub const FIXED: [&str; 24] = [
    "Admins",
    "Fellow",
    "Associate",
    "Tech Team",
    "Comic Admin",
    "Discord Moderator",
    "Appraiser",
    "Bot Dev",
    "Ex Official",
    "Campus Activation Team",
    "Zonal Campus Lead",
    "District Campus Lead",
    "Campus Lead",
    "Lead Enabler",
    "Enabler",
    "IG Lead",
    "Mentor",
    "Company",
    "Intern",
    "Intern Lead",
    "Mulearner",
    "Student",
    "Pre Member",
    "Suspended",
];

/// Whether `name` folds (case and accents aside) to one of the [`FIXED`]
/// titles.
///
/// ```
/// use platform::permission::role::is_fixed;
/// assert!(is_fixed("admins") && is_fixed("ÄDMINS") && is_fixed("Campus Lead"));
/// assert!(!is_fixed("Artificial Intelligence"));
/// ```
pub fn is_fixed(name: &str) -> bool {
    let name = fold(name);
    FIXED.iter().any(|t| fold(t) == name)
}

/// Whether a role row is an interest group's member label, the role Django
/// creates with the group: not an execom role, not a fixed title, described
/// "… Interest Group Member".
///
/// ```
/// use platform::permission::role::is_member_label;
/// assert!(is_member_label(false, "Web", Some("Web Interest Group Member")));
/// assert!(!is_member_label(true, "Web", Some("Web Interest Group Member")), "execom");
/// assert!(!is_member_label(false, "Web", Some("Web lead")) && !is_member_label(false, "Web", None));
/// assert!(!is_member_label(false, "Mentor", Some("Mentor Interest Group Member")), "a fixed title");
/// ```
pub fn is_member_label(execom: bool, title: &str, description: Option<&str>) -> bool {
    !execom && !is_fixed(title) && description.is_some_and(|d| d.ends_with(" Interest Group Member"))
}

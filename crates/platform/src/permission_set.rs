//! [`RoleSet`]: the role titles a user holds, and what they say.

use std::collections::BTreeSet;

use super::{Rule, role};

/// A user's verified, active, unrevoked role titles, compared exactly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleSet(BTreeSet<String>);

impl RoleSet {
    /// The titles as stored, plus the post-1.91 name of any legacy per-IG
    /// campus lead title.
    ///
    /// ```
    /// use platform::permission::RoleSet;
    /// let roles = RoleSet::from_titles(["Admins", "AI CampusLead"]);
    /// assert!(roles.contains("AI CampusIGLead") && roles.contains("AI CampusLead"));
    /// assert!(!roles.contains("admins"));
    /// ```
    pub fn from_titles<I, T>(titles: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        let mut set: BTreeSet<String> = titles.into_iter().map(Into::into).collect();
        let renamed: Vec<String> = set
            .iter()
            .filter_map(|t| t.strip_suffix(role::LEGACY_IG_CAMPUS_LEAD_SUFFIX))
            .map(|code| format!("{code}{}", role::IG_CAMPUS_LEAD_SUFFIX))
            .collect();
        set.extend(renamed);
        Self(set)
    }

    /// Whether the user holds exactly this title.
    pub fn contains(&self, title: &str) -> bool {
        self.0.contains(title)
    }

    /// The titles, in order.
    ///
    /// ```
    /// use platform::permission::RoleSet;
    /// let roles = RoleSet::from_titles(["Mentor", "Admins"]);
    /// assert_eq!(roles.titles().collect::<Vec<_>>(), ["Admins", "Mentor"]);
    /// ```
    pub fn titles(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    /// The IG codes of the `"{code} IGLead"` titles held.
    ///
    /// ```
    /// use platform::permission::RoleSet;
    /// let roles = RoleSet::from_titles(["AI IGLead", "IG Lead", "AI CampusIGLead", " IGLead"]);
    /// assert_eq!(roles.per_ig_lead_codes().collect::<Vec<_>>(), ["AI"]);
    /// ```
    pub fn per_ig_lead_codes(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|t| t.strip_suffix(role::PER_IG_LEAD_SUFFIX)).filter(|code| !code.is_empty())
    }

    /// The clusters of the `"{cluster} ClusterIGLead"` titles held,
    /// lowercased and trimmed (Django compares them lowercased).
    ///
    /// ```
    /// use platform::permission::RoleSet;
    /// let r = RoleSet::from_titles(["Coder ClusterIGLead", " maker clusterIGLead", "ClusterIGLead", "AI IGLead"]);
    /// assert_eq!(r.clusters().into_iter().collect::<Vec<_>>(), ["coder", "maker"]);
    /// ```
    pub fn clusters(&self) -> BTreeSet<String> {
        self.0
            .iter()
            .filter_map(|t| {
                let lower = t.to_lowercase();
                let cut = lower.len().checked_sub(role::CLUSTER_LEAD_SUFFIX.len())?;
                (cut > 0 && lower.ends_with(role::CLUSTER_LEAD_SUFFIX)).then(|| lower[..cut].trim().to_owned())
            })
            .filter(|c| !c.is_empty())
            .collect()
    }

    /// Whether the user leads the cluster `category` names (any case).
    ///
    /// ```
    /// use platform::permission::RoleSet;
    /// let r = RoleSet::from_titles(["Coder ClusterIGLead"]);
    /// assert!(r.leads_cluster(" CODER "));
    /// assert!(!r.leads_cluster("maker") && !r.leads_cluster(""));
    /// ```
    pub fn leads_cluster(&self, category: &str) -> bool {
        let c = category.trim().to_lowercase();
        !c.is_empty() && self.clusters().contains(&c)
    }

    /// A title that ties the user to their current campus: campus staff, or
    /// a per-IG campus lead or co-lead ([ADR 0028](../../../docs/adr/0028-college-change-waits-for-campus-approval.md)).
    ///
    /// ```
    /// use platform::permission::RoleSet;
    /// assert_eq!(RoleSet::from_titles(["Student", "AI CampusLead"]).campus_role(), Some("AI CampusIGLead"));
    /// assert_eq!(RoleSet::from_titles(["Lead Enabler"]).campus_role(), Some("Lead Enabler"));
    /// assert_eq!(RoleSet::from_titles(["AI CampusIGCoLead"]).campus_role(), Some("AI CampusIGCoLead"));
    /// assert_eq!(RoleSet::from_titles(["Student", "Zonal Campus Lead", " CampusIGLead", "AI IGLead"]).campus_role(), None);
    /// ```
    pub fn campus_role(&self) -> Option<&str> {
        let per_ig = |t: &str| {
            [role::IG_CAMPUS_LEAD_SUFFIX, role::IG_CAMPUS_COLEAD_SUFFIX]
                .iter()
                .any(|suffix| t.strip_suffix(suffix).is_some_and(|code| !code.is_empty()))
        };
        self.0.iter().map(String::as_str).find(|t| role::CAMPUS_STAFF.contains(t) || per_ig(t))
    }

    /// Whether one of the titles grants `rule` everywhere.
    pub fn grants_everywhere(&self, rule: &Rule) -> bool {
        rule.grant.everywhere.iter().any(|t| self.contains(t))
    }
}

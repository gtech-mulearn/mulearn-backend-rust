//! Who may see and manage an interest group, from the caller's verified,
//! active, unrevoked role titles ([`Permissions::roles`], cached).
//!
//! - **Managers** of a group: Admins and the platform "IG Lead" (every
//!   group) and `"{code} IGLead"` of that group, matched exactly (Django
//!   `_can_manage_ig`).
//! - **Viewers** of one group's page (`ig/get/{pk}/`): its managers, the
//!   lead of any group (Django `_can_view_ig`), and the `"{cluster}
//!   ClusterIGLead"` of its category (owner ruling Q3; Django gave cluster
//!   leads nothing).
//! - **Emails** of a group's leads, mentors and think tank go to its
//!   managers only (W2-IGA-49; Django showed them to every logged-in user).
//!
//! Django refused a viewer or manager check with 400; here every refusal is
//! 403 (W2-IGA-4).

use std::sync::Arc;

use platform::envelope::ApiError;
use platform::permission::{Permissions, RoleSet, role};
use platform::sql::{Arg, marks};

use crate::card::{Emails, IgRow};

/// Django's text when `ig/get/{pk}/` is refused.
pub const NO_VIEW: &str = "You do not have permission to view this Interest Group";
/// Django's text when a group edit is refused.
pub const NO_MANAGE: &str = "You do not have permission to update this Interest Group";

/// The caller and their role titles.
#[derive(Debug, Clone)]
pub struct IgRoles {
    user_id: String,
    set: Arc<RoleSet>,
}

impl IgRoles {
    /// The roles of `user_id`.
    pub async fn load(permissions: &Permissions, user_id: &str) -> Result<Self, ApiError> {
        Ok(Self { user_id: user_id.to_owned(), set: permissions.roles(user_id).await? })
    }

    /// Roles from titles (tests).
    pub fn from_titles<I: IntoIterator<Item = String>>(user_id: &str, titles: I) -> Self {
        Self { user_id: user_id.to_owned(), set: Arc::new(RoleSet::from_titles(titles)) }
    }

    /// Whether the caller is an Admin.
    pub fn is_admin(&self) -> bool {
        self.set.contains(role::ADMINS)
    }

    /// Admins or the platform "IG Lead": every group.
    pub fn everywhere(&self) -> bool {
        self.set.contains(role::ADMINS) || self.set.contains(role::IG_LEAD)
    }

    /// Whether the caller manages the group with this code.
    ///
    /// ```
    /// use groups::access::IgRoles;
    /// let lead = IgRoles::from_titles("u", ["AI IGLead".to_owned()]);
    /// assert!(lead.manages("AI") && !lead.manages("ai") && !lead.manages("WEB"));
    /// assert!(IgRoles::from_titles("u", ["IG Lead".to_owned()]).manages("WEB"));
    /// ```
    pub fn manages(&self, code: &str) -> bool {
        self.everywhere() || self.set.contains(&format!("{code}{}", role::PER_IG_LEAD_SUFFIX))
    }

    /// Whether the caller may open this group's page.
    ///
    /// ```
    /// use groups::access::IgRoles;
    /// let other_lead = IgRoles::from_titles("u", ["WEB IGLead".to_owned()]);
    /// assert!(other_lead.views("AI", "coder"));
    /// let cluster = IgRoles::from_titles("u", ["Coder ClusterIGLead".to_owned()]);
    /// assert!(cluster.views("AI", "coder") && !cluster.views("AI", "maker"));
    /// assert!(!IgRoles::from_titles("u", ["Student".to_owned()]).views("AI", "coder"));
    /// ```
    pub fn views(&self, code: &str, category: &str) -> bool {
        self.manages(code) || self.set.per_ig_lead_codes().next().is_some() || self.set.leads_cluster(category)
    }

    /// The codes of the groups the caller leads.
    pub fn lead_codes(&self) -> Vec<&str> {
        self.set.per_ig_lead_codes().collect()
    }

    /// Whether the caller sees the emails of this group's people.
    pub fn emails(&self, ig: &IgRow) -> Emails {
        if self.manages(&ig.code) { Emails::Shown } else { Emails::Hidden }
    }

    /// The groups the caller sees in the admin list, as SQL on
    /// `interest_group ig` and its values: every active group; other
    /// statuses only for its managers and its requester (W2-IGA-49; Django
    /// listed every group to everyone). Codes compare exactly (W2-TSK-22).
    ///
    /// ```
    /// use groups::access::IgRoles;
    /// use platform::sql::Arg;
    /// assert_eq!(IgRoles::from_titles("u", ["Admins".to_owned()]).list_filter().0, "TRUE");
    /// let (sql, args) = IgRoles::from_titles("u", ["AI IGLead".to_owned()]).list_filter();
    /// assert_eq!(sql, "(ig.status = 'active' OR ig.created_by = ? OR ig.code COLLATE utf8mb4_bin IN (?))");
    /// assert_eq!(args, [Arg::Str("u".into()), Arg::Str("AI".into())]);
    /// let (sql, _) = IgRoles::from_titles("u", Vec::new()).list_filter();
    /// assert_eq!(sql, "(ig.status = 'active' OR ig.created_by = ?)");
    /// ```
    pub fn list_filter(&self) -> (String, Vec<Arg>) {
        if self.everywhere() {
            return ("TRUE".to_owned(), Vec::new());
        }
        let codes = self.lead_codes();
        let mut args = vec![Arg::Str(self.user_id.clone())];
        args.extend(codes.iter().map(|c| Arg::Str((*c).to_owned())));
        let led = if codes.is_empty() {
            String::new()
        } else {
            format!(" OR ig.code COLLATE utf8mb4_bin IN ({})", marks(codes.len()))
        };
        (format!("(ig.status = 'active' OR ig.created_by = ?{led})"), args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(titles: &[&str]) -> IgRoles {
        IgRoles::from_titles("me", titles.iter().map(|t| (*t).to_owned()))
    }

    #[test]
    fn admins_and_the_platform_lead_manage_every_group() {
        assert!(roles(&["Admins"]).is_admin() && !roles(&["IG Lead"]).is_admin());
        assert!(roles(&["Admins"]).manages("X") && roles(&["IG Lead"]).manages("X"));
        assert!(!roles(&["admins"]).manages("X") && !roles(&["Fellow"]).manages("X"));
    }

    #[test]
    fn a_campus_lead_title_is_not_a_group_lead() {
        let r = roles(&["AI CampusIGLead"]);
        assert!(!r.manages("AI") && !r.views("AI", "coder"));
        assert_eq!(r.lead_codes(), Vec::<&str>::new());
    }
}

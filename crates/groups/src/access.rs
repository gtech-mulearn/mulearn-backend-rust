//! Who may see and manage an interest group.
//!
//! - **Managers** of a group hold `ig.edit` there ([`Permissions::access`]):
//!   by default Admins and the platform "IG Lead" (every group) and
//!   `"{code} IGLead"` of that group, matched exactly (Django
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

use platform::auth::AuthUser;
use platform::envelope::ApiError;
use platform::permission::{Access, Permission, Permissions, RoleSet};
use platform::sql::{Arg, marks};

use crate::card::{Emails, IgRow};

/// Django's text when `ig/get/{pk}/` is refused.
pub const NO_VIEW: &str = "You do not have permission to view this Interest Group";
/// Django's text when a group edit is refused.
pub const NO_MANAGE: &str = "You do not have permission to update this Interest Group";

/// The caller, their role titles and where they hold `ig.edit`.
#[derive(Debug, Clone)]
pub struct IgRoles {
    user_id: String,
    set: Arc<RoleSet>,
    edit: Access,
}

impl IgRoles {
    /// The caller's roles and `ig.edit` reach.
    ///
    /// # Errors
    /// A failed role or capability read.
    pub async fn load(permissions: &Permissions, user: &AuthUser) -> Result<Self, ApiError> {
        let set = permissions.roles(user.id()).await?;
        let edit = permissions.access(user, Permission::IgEdit).await?;
        Ok(Self { user_id: user.id().to_owned(), set, edit })
    }

    /// From titles and an `ig.edit` reach (tests).
    pub fn new<I: IntoIterator<Item = String>>(user_id: &str, titles: I, edit: Access) -> Self {
        Self { user_id: user_id.to_owned(), set: Arc::new(RoleSet::from_titles(titles)), edit }
    }

    /// Whether the caller manages every group (`ig.edit` everywhere).
    pub fn everywhere(&self) -> bool {
        self.edit == Access::Everywhere
    }

    /// Whether the caller manages group `ig_id` (`ig.edit` there).
    ///
    /// ```
    /// use groups::access::IgRoles;
    /// use platform::permission::Access;
    /// let lead = IgRoles::new("u", ["AI IGLead".to_owned()], Access::InIgs(["ai".to_owned()].into()));
    /// assert!(lead.manages("ai") && !lead.manages("web"));
    /// assert!(IgRoles::new("u", Vec::new(), Access::Everywhere).manages("web"));
    /// assert!(!IgRoles::new("u", ["Admins".to_owned()], Access::Nowhere).manages("web"));
    /// ```
    pub fn manages(&self, ig_id: &str) -> bool {
        self.edit.covers_ig(ig_id)
    }

    /// Whether the caller may open the page of group `ig_id` of `category`.
    ///
    /// ```
    /// use groups::access::IgRoles;
    /// use platform::permission::Access;
    /// let other_lead = IgRoles::new("u", ["WEB IGLead".to_owned()], Access::InIgs(["web".to_owned()].into()));
    /// assert!(other_lead.views("ai", "coder"));
    /// let cluster = IgRoles::new("u", ["Coder ClusterIGLead".to_owned()], Access::Nowhere);
    /// assert!(cluster.views("ai", "coder") && !cluster.views("ai", "maker"));
    /// assert!(!IgRoles::new("u", ["Student".to_owned()], Access::Nowhere).views("ai", "coder"));
    /// assert!(IgRoles::new("u", Vec::new(), Access::Everywhere).views("ai", "maker"));
    /// ```
    pub fn views(&self, ig_id: &str, category: &str) -> bool {
        self.manages(ig_id) || self.set.per_ig_lead_codes().next().is_some() || self.set.leads_cluster(category)
    }

    /// The codes of the groups the caller leads.
    pub fn lead_codes(&self) -> Vec<&str> {
        self.set.per_ig_lead_codes().collect()
    }

    /// Whether the caller sees the emails of this group's people.
    pub fn emails(&self, ig: &IgRow) -> Emails {
        if self.manages(&ig.id) { Emails::Shown } else { Emails::Hidden }
    }

    /// The groups the caller sees in the admin list, as SQL on
    /// `interest_group ig` and its values: every active group; other
    /// statuses only for its managers and its requester (W2-IGA-49; Django
    /// listed every group to everyone).
    ///
    /// ```
    /// use groups::access::IgRoles;
    /// use platform::permission::Access;
    /// use platform::sql::Arg;
    /// assert_eq!(IgRoles::new("u", Vec::new(), Access::Everywhere).list_filter().0, "TRUE");
    /// let (sql, args) = IgRoles::new("u", Vec::new(), Access::InIgs(["ai".to_owned()].into())).list_filter();
    /// assert_eq!(sql, "(ig.status = 'active' OR ig.created_by = ? OR ig.id IN (?))");
    /// assert_eq!(args, [Arg::Str("u".into()), Arg::Str("ai".into())]);
    /// let (sql, _) = IgRoles::new("u", Vec::new(), Access::Nowhere).list_filter();
    /// assert_eq!(sql, "(ig.status = 'active' OR ig.created_by = ?)");
    /// ```
    pub fn list_filter(&self) -> (String, Vec<Arg>) {
        let mut args = vec![Arg::Str(self.user_id.clone())];
        let managed = match &self.edit {
            Access::Everywhere => return ("TRUE".to_owned(), Vec::new()),
            Access::InIgs(ids) => {
                args.extend(ids.iter().map(|id| Arg::Str(id.clone())));
                format!(" OR ig.id IN ({})", marks(ids.len()))
            }
            Access::Nowhere => String::new(),
        };
        (format!("(ig.status = 'active' OR ig.created_by = ?{managed})"), args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(titles: &[&str], edit: Access) -> IgRoles {
        IgRoles::new("me", titles.iter().map(|t| (*t).to_owned()), edit)
    }

    #[test]
    fn managers_are_where_ig_edit_reaches() {
        assert!(with(&[], Access::Everywhere).everywhere() && with(&[], Access::Everywhere).manages("x"));
        let lead = with(&["AI IGLead"], Access::InIgs(["ai".to_owned()].into()));
        assert!(!lead.everywhere() && lead.manages("ai") && !lead.manages("x"));
        assert!(!with(&["Admins"], Access::Nowhere).manages("x"), "titles alone manage nothing");
    }

    #[test]
    fn a_campus_lead_title_is_not_a_group_lead() {
        let r = with(&["AI CampusIGLead"], Access::Nowhere);
        assert!(!r.manages("ai") && !r.views("ai", "coder"));
        assert_eq!(r.lead_codes(), Vec::<&str>::new());
    }

    #[test]
    fn any_lead_views_every_page_but_manages_only_its_own() {
        let lead = with(&["AI IGLead"], Access::InIgs(["ai".to_owned()].into()));
        assert!(lead.manages("ai") && lead.views("web", "maker"), "any lead views every page");
        assert!(!lead.manages("web"));
    }
}

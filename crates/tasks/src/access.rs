//! Who may act on a task beyond the staff permissions.
//!
//! Staff routes ask `platform::permission` for `task.manage` or
//! `task.admin`. Review, IG-lead submissions and task history also depend on
//! two scoped roles, read here from the caller's role links:
//!
//! - `"{code} IGLead"`: leads one interest group (matched exactly, case and
//!   accents included; Django matched in SQL in some checks, W2-TSK-22);
//! - `"{cluster} ClusterIGLead"`: reviews IG-lead tasks of interest groups
//!   whose `category` is that cluster (compared lowercased, as Django does).
//!
//! Django's task helpers count a link only when it is verified, active and
//! not revoked. Its Admin check for review and history ignored `revoked_at`
//! (W2-TSK-23); here one rule holds for all three.

use std::collections::BTreeSet;

use platform::envelope::ApiError;
use platform::permission::role;
use sqlx::MySqlPool;

/// The suffix of a cluster lead's title.
const CLUSTER_SUFFIX: &str = " clusteriglead";

/// The caller's verified, active, unrevoked role titles.
#[derive(Debug, Clone, Default)]
pub struct TaskRoles {
    titles: BTreeSet<String>,
}

impl TaskRoles {
    /// The roles of `user_id`.
    pub async fn load(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Self> {
        let titles: Vec<String> = sqlx::query_scalar(
            "SELECT r.title FROM user_role_link l JOIN role r ON r.id = l.role_id
             WHERE l.user_id = ? AND l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL",
        )
        .bind(user_id)
        .fetch_all(pool)
        .await?;
        Ok(Self::from_titles(titles))
    }

    /// Roles from titles (tests).
    pub fn from_titles<I: IntoIterator<Item = String>>(titles: I) -> Self {
        Self { titles: titles.into_iter().collect() }
    }

    /// Whether the caller is an Admin.
    pub fn admin(&self) -> bool {
        self.titles.contains(role::ADMINS)
    }

    /// The interest group codes the caller leads.
    ///
    /// ```
    /// use tasks::access::TaskRoles;
    /// let r = TaskRoles::from_titles(["AI IGLead", "AI CampusIGLead", " IGLead", "coder ClusterIGLead"].map(String::from));
    /// assert_eq!(r.lead_codes().into_iter().collect::<Vec<_>>(), ["AI"]);
    /// ```
    pub fn lead_codes(&self) -> BTreeSet<&str> {
        self.titles
            .iter()
            .filter_map(|t| t.strip_suffix(role::PER_IG_LEAD_SUFFIX))
            .filter(|code| !code.is_empty())
            .collect()
    }

    /// The clusters the caller reviews, lowercased.
    ///
    /// ```
    /// use tasks::access::TaskRoles;
    /// let r = TaskRoles::from_titles(["Coder ClusterIGLead", " maker clusterIGLead", "ClusterIGLead"].map(String::from));
    /// assert_eq!(r.clusters().into_iter().collect::<Vec<_>>(), ["coder", "maker"]);
    /// ```
    pub fn clusters(&self) -> BTreeSet<String> {
        self.titles
            .iter()
            .filter_map(|t| {
                let lower = t.to_lowercase();
                let cut = lower.len().checked_sub(CLUSTER_SUFFIX.len())?;
                (cut > 0 && lower.ends_with(CLUSTER_SUFFIX)).then(|| lower[..cut].trim().to_owned())
            })
            .filter(|c| !c.is_empty())
            .collect()
    }

    /// Whether the caller leads the interest group with this code.
    pub fn leads(&self, ig_code: Option<&str>) -> bool {
        ig_code.is_some_and(|code| self.lead_codes().contains(code))
    }

    /// Whether the caller reviews IG-lead tasks of this category.
    pub fn reviews_cluster(&self, category: Option<&str>) -> bool {
        category.map(|c| c.trim().to_lowercase()).is_some_and(|c| !c.is_empty() && self.clusters().contains(&c))
    }
}

/// Django's `get_unauthorized_response`: 403 with the view's own text.
pub fn refuse(text: &str) -> ApiError {
    ApiError::Forbidden(text.to_owned())
}

/// The active interest groups the caller leads: `(id, code)`, matched
/// exactly on the code.
pub async fn led_igs(pool: &MySqlPool, roles: &TaskRoles) -> sqlx::Result<Vec<String>> {
    let codes: Vec<&str> = roles.lead_codes().into_iter().collect();
    if codes.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(String, String)> = platform::sql::fetch_in(
        pool,
        "SELECT id, code FROM interest_group WHERE status = 'active' AND code IN ({ids})",
        &[],
        &codes,
    )
    .await?;
    Ok(rows.into_iter().filter(|(_, code)| codes.contains(&code.as_str())).map(|(id, _)| id).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(titles: &[&str]) -> TaskRoles {
        TaskRoles::from_titles(titles.iter().map(|t| (*t).to_owned()))
    }

    #[test]
    fn leads_match_the_code_exactly() {
        let r = roles(&["AI IGLead"]);
        assert!(r.leads(Some("AI")));
        assert!(!r.leads(Some("ai")) && !r.leads(None));
    }

    #[test]
    fn clusters_match_the_category_case_insensitively() {
        let r = roles(&["Coder ClusterIGLead"]);
        assert!(r.reviews_cluster(Some(" CODER ")));
        assert!(!r.reviews_cluster(Some("maker")) && !r.reviews_cluster(None) && !r.reviews_cluster(Some("")));
    }

    #[test]
    fn admin_needs_the_exact_title() {
        assert!(roles(&["Admins"]).admin());
        assert!(!roles(&["admins"]).admin());
    }
}

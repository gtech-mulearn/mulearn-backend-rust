//! Which events a viewer may see ([ADR 0030](../../../docs/adr/0030-one-event-visibility-rule.md)).
//!
//! | Scope | Anonymous | Logged in |
//! |---|---|---|
//! | `global` | shown | shown |
//! | `campus` | hidden | a verified link to the event's organisation |
//! | `ig` | hidden | a member of the event's IG |
//! | `campus_ig` | hidden | both of the above |
//! | `company` | hidden | a verified link to the event's organisation |
//!
//! This is Django's `_build_scope_filter` (`api/dashboard/events/public_views.py`).
//! [`condition`] is the SQL form every read uses; [`can_see`] is the same
//! rule over known memberships, for tests and documentation.

use platform::auth::AuthUser;

use platform::sql::Arg;

/// Who is asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Viewer {
    /// No login.
    Anonymous,
    /// A logged-in user, by id.
    User(String),
}

impl Viewer {
    /// The viewer behind an optional login.
    pub fn of(user: Option<&AuthUser>) -> Self {
        user.map_or(Self::Anonymous, |u| Self::User(u.id().to_owned()))
    }
}

/// A verified link from the viewer to the event's scope organisation.
const ORG: &str = "EXISTS (SELECT 1 FROM user_organization_link vo
                   WHERE vo.user_id = ? AND vo.verified = 1 AND vo.org_id = e.scope_org_id)";
/// The viewer's membership of the event's scope IG.
const IG: &str = "EXISTS (SELECT 1 FROM user_ig_link vi WHERE vi.user_id = ? AND vi.ig_id = e.scope_ig_id)";

/// The SQL condition on events aliased `e`, with its values appended to `args`.
///
/// ```
/// use events::visibility::{Viewer, condition};
/// let mut args = Vec::new();
/// assert_eq!(condition(&Viewer::Anonymous, &mut args), "e.scope = 'global'");
/// assert!(args.is_empty());
/// let sql = condition(&Viewer::User("u1".into()), &mut args);
/// assert!(sql.starts_with("(e.scope = 'global'") && sql.contains("user_ig_link"));
/// assert_eq!(args.len(), 4);
/// ```
pub fn condition(viewer: &Viewer, args: &mut Vec<Arg>) -> String {
    let Viewer::User(id) = viewer else { return "e.scope = 'global'".to_owned() };
    args.extend(std::iter::repeat_n(Arg::Str(id.clone()), 4));
    format!(
        "(e.scope = 'global'
          OR (e.scope IN ('campus', 'company') AND {ORG})
          OR (e.scope = 'ig' AND {IG})
          OR (e.scope = 'campus_ig' AND {ORG} AND {IG}))"
    )
}

/// What a logged-in viewer belongs to.
#[derive(Debug, Clone, Default)]
pub struct Memberships<'a> {
    /// Organisations with a verified link.
    pub orgs: &'a [&'a str],
    /// Interest groups.
    pub igs: &'a [&'a str],
}

/// The rule over known memberships (`None`: anonymous).
///
/// ```
/// use events::visibility::{Memberships, can_see};
/// let m = Memberships { orgs: &["c1"], igs: &["ig1"] };
/// assert!(can_see("campus_ig", Some("c1"), Some("ig1"), Some(&m)));
/// assert!(!can_see("campus_ig", Some("c1"), Some("ig2"), Some(&m)));
/// assert!(!can_see("ig", None, Some("ig1"), None));
/// ```
pub fn can_see(scope: &str, scope_org: Option<&str>, scope_ig: Option<&str>, viewer: Option<&Memberships<'_>>) -> bool {
    if scope == "global" {
        return true;
    }
    let Some(m) = viewer else { return false };
    let in_org = scope_org.is_some_and(|o| m.orgs.contains(&o));
    let in_ig = scope_ig.is_some_and(|g| m.igs.contains(&g));
    match scope {
        "campus" | "company" => in_org,
        "ig" => in_ig,
        "campus_ig" => in_org && in_ig,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const SCOPES: [&str; 6] = ["global", "campus", "ig", "campus_ig", "company", "other"];

    proptest! {
        /// Anonymous viewers see global events only; a viewer never loses an
        /// event by joining more groups or organisations.
        #[test]
        fn rule_is_monotonic(scope in 0..SCOPES.len(), org in 0..3usize, ig in 0..3usize, extra in any::<bool>()) {
            let ids = ["a", "b", "c"];
            let scope = SCOPES[scope];
            let (org, ig) = (Some(ids[org]), Some(ids[ig]));
            prop_assert_eq!(can_see(scope, org, ig, None), scope == "global");
            let small = Memberships { orgs: &["a"], igs: &["a"] };
            let big = Memberships { orgs: &["a", "b"], igs: if extra { &["a", "b", "c"] } else { &["a", "b"] } };
            if can_see(scope, org, ig, Some(&small)) {
                prop_assert!(can_see(scope, org, ig, Some(&big)));
            }
        }
    }

    #[test]
    fn missing_scope_targets_hide_the_event() {
        let m = Memberships { orgs: &["c1"], igs: &["ig1"] };
        for scope in ["campus", "company", "ig", "campus_ig"] {
            assert!(!can_see(scope, None, None, Some(&m)), "{scope}");
        }
        assert!(can_see("company", Some("c1"), None, Some(&m)));
    }
}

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
//! [`condition`] is the SQL form every read uses. The integration tests
//! compare its results with an independently written query of the same rule,
//! for an anonymous viewer and a campus member.

use platform::auth::AuthUser;

use platform::sql::{Arg, Where};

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

/// Adds the condition on events aliased `e` for what `viewer` may see.
///
/// ```
/// use events::visibility::{Viewer, condition};
/// use platform::sql::Where;
/// let mut w = Where::default();
/// condition(&Viewer::Anonymous, &mut w);
/// assert_eq!(w.sql(), "e.scope = 'global'");
/// assert!(w.args().is_empty());
/// let mut w = Where::default();
/// condition(&Viewer::User("u1".into()), &mut w);
/// assert!(w.sql().starts_with("(e.scope = 'global'") && w.sql().contains("user_ig_link"));
/// assert_eq!(w.args().len(), 4);
/// ```
pub fn condition(viewer: &Viewer, w: &mut Where) {
    let Viewer::User(id) = viewer else {
        w.and("e.scope = 'global'", []);
        return;
    };
    w.and(
        format!(
            "(e.scope = 'global'
              OR (e.scope IN ('campus', 'company') AND {ORG})
              OR (e.scope = 'ig' AND {IG})
              OR (e.scope = 'campus_ig' AND {ORG} AND {IG}))"
        ),
        std::iter::repeat_n(Arg::Str(id.clone()), 4),
    );
}

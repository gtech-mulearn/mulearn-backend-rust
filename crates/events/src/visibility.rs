//! Which events a viewer may see ([ADR 0030](../../../docs/adr/0030-one-event-visibility-rule.md)).
//!
//! | Scope | Anonymous | Logged in |
//! |---|---|---|
//! | `global` | shown | shown |
//! | `campus` | hidden | a verified link to the event's organisation |
//! | `ig` | hidden | an active member of the event's IG |
//! | `campus_ig` | hidden | both of the above |
//! | `company` | hidden | a verified link to the event's organisation |
//!
//! This is Django's `_build_scope_filter` (`api/dashboard/events/public_views.py`),
//! except that only active IG memberships count (W4-EVT-15, owner default
//! B-Q9: Django counted a membership the user had left). As there, a logged-in viewer's organisations and IGs are read once
//! ([`Viewer::of`]) and the events are filtered with `IN` lists. A
//! correlated `EXISTS` per event row made the logged-in list slower than
//! Django's (two subqueries for each of 5,000 events, in the count and
//! again in the page). [`condition`] is the SQL form every read uses. The integration tests
//! compare its results with an independently written query of the same rule,
//! for an anonymous viewer and a campus member.

use platform::auth::AuthUser;
use platform::sql::{Arg, Where, marks};
use sqlx::MySqlPool;

/// Who is asking.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Viewer {
    /// No login.
    #[default]
    Anonymous,
    /// A logged-in user: the organisations they have a verified link to and
    /// the IGs they belong to.
    User {
        /// `user_organization_link.org_id` where `verified = 1`.
        orgs: Vec<String>,
        /// `user_ig_link.ig_id` where `is_active = 1`.
        igs: Vec<String>,
    },
}

impl Viewer {
    /// The viewer behind an optional login, with their organisations and
    /// IGs read in one round trip.
    pub async fn of(pool: &MySqlPool, user: Option<&AuthUser>) -> sqlx::Result<Self> {
        match user {
            Some(user) => Self::user(pool, user.id()).await,
            None => Ok(Self::Anonymous),
        }
    }

    /// The logged-in viewer with this user id.
    pub async fn user<'c, E>(exec: E, user_id: &str) -> sqlx::Result<Self>
    where
        E: sqlx::Executor<'c, Database = sqlx::MySql>,
    {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT 'org', org_id FROM user_organization_link WHERE user_id = ? AND verified = 1
             UNION ALL
             SELECT 'ig', ig_id FROM user_ig_link WHERE user_id = ? AND is_active = 1",
        )
        .bind(user_id)
        .bind(user_id)
        .fetch_all(exec)
        .await?;
        let (mut orgs, mut igs) = (Vec::new(), Vec::new());
        for (kind, id) in rows {
            if kind == "org" { orgs.push(id) } else { igs.push(id) }
        }
        Ok(Self::User { orgs, igs })
    }
}

/// Adds the condition on events aliased `e` for what `viewer` may see.
/// A scope whose list is empty is left out, as in Django.
///
/// ```
/// use events::visibility::{Viewer, condition};
/// use platform::sql::Where;
/// let mut w = Where::default();
/// condition(&Viewer::Anonymous, &mut w);
/// assert_eq!(w.sql(), "e.scope = 'global'");
/// assert!(w.args().is_empty());
///
/// let viewer = Viewer::User { orgs: vec!["o1".into()], igs: vec!["i1".into(), "i2".into()] };
/// let mut w = Where::default();
/// condition(&viewer, &mut w);
/// assert!(w.sql().contains("e.scope_org_id IN (?)") && w.sql().contains("e.scope_ig_id IN (?, ?)"));
/// // campus and company (1 org), ig (2 igs), campus_ig (1 org + 2 igs)
/// assert_eq!(w.args().len(), 6);
///
/// let mut w = Where::default();
/// condition(&Viewer::User { orgs: vec![], igs: vec![] }, &mut w);
/// assert_eq!(w.sql(), "(e.scope = 'global')");
/// ```
pub fn condition(viewer: &Viewer, w: &mut Where) {
    let Viewer::User { orgs, igs } = viewer else {
        w.and("e.scope = 'global'", []);
        return;
    };
    let ids = |list: &[String]| list.iter().cloned().map(Arg::Str).collect::<Vec<_>>();
    let mut terms = vec![String::from("e.scope = 'global'")];
    let mut args = Vec::new();
    if !orgs.is_empty() {
        terms.push(format!("(e.scope IN ('campus', 'company') AND e.scope_org_id IN ({}))", marks(orgs.len())));
        args.extend(ids(orgs));
    }
    if !igs.is_empty() {
        terms.push(format!("(e.scope = 'ig' AND e.scope_ig_id IN ({}))", marks(igs.len())));
        args.extend(ids(igs));
    }
    if !orgs.is_empty() && !igs.is_empty() {
        terms.push(format!(
            "(e.scope = 'campus_ig' AND e.scope_org_id IN ({}) AND e.scope_ig_id IN ({}))",
            marks(orgs.len()),
            marks(igs.len())
        ));
        args.extend(ids(orgs));
        args.extend(ids(igs));
    }
    w.and(format!("({})", terms.join(" OR ")), args);
}

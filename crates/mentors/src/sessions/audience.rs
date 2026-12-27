//! Who may see and join a session (Django `AvailableSessionListAPI`,
//! session_views.py:343-408, and `_user_can_join_session`,
//! serializers.py:1598-1618), as one rule for the list, the join and the
//! mentor's add (W4-MEN-15):
//!
//! - an IG session: an active membership of the interest group;
//! - a campus session: the user's college (`campus_college`);
//! - a company session: a verified Company link to its organisation, or
//!   acting for the company as owner, co-admin or active company mentor
//!   (owner decision Q6).
//!
//! Only open sessions are offered: SCHEDULED, not deleted, not ended, and
//! not created by a deactivated mentor (W4-MEN-10, owner decision Q5).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::{Arg, Where, marks};
use sqlx::MySqlConnection;

use super::{FROM, Row, SELECT, items, items_for, shown_links};
use crate::MentorsState;

/// A session that is offered: scheduled, live, not over, and not of a
/// deactivated mentor. Its one `?` is now.
pub const OPEN: &str = concat!(
    "s.status = 'SCHEDULED' AND s.is_deleted = 0 AND s.ends_at > ? AND ",
    crate::author_active!("s.created_by")
);

/// The sort keys of the session lists.
pub const SORT: SortMap = SortMap(&[("created_at", &["s.created_at"]), ("starts_at", &["s.starts_at"])]);

/// What decides whether a user is in a session's audience.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewer {
    /// The user.
    pub user_id: String,
    /// Their college (`campus_college`).
    pub college: Option<String>,
    /// The organisations of the companies they belong to.
    pub companies: Vec<String>,
}

impl Viewer {
    /// The audience facts of `user_id`: two reads.
    ///
    /// # Errors
    /// A failed query.
    pub async fn of(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Self> {
        let college = users::org_verify::campus_college(conn, user_id).await?;
        let mut companies = companies::actor::orgs(conn, user_id).await?;
        let linked: Vec<(String,)> = sqlx::query_as(
            "SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id \
             WHERE l.user_id = ? AND l.verified = 1 AND o.org_type = 'Company'",
        )
        .bind(user_id)
        .fetch_all(&mut *conn)
        .await?;
        companies.extend(linked.into_iter().map(|(id,)| id));
        companies.sort_by_key(|c| c.to_lowercase());
        companies.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        Ok(Self { user_id: user_id.to_owned(), college, companies })
    }

    /// The condition on `s` that this viewer is in its audience, with its
    /// values.
    ///
    /// ```
    /// use mentors::sessions::audience::Viewer;
    /// let v = Viewer { user_id: "u".into(), college: None, companies: vec!["o1".into(), "o2".into()] };
    /// let (sql, args) = v.reach();
    /// assert!(sql.contains("s.entity_id IN (?, ?)"));
    /// assert_eq!(args.len(), 4);
    /// let none = Viewer { companies: vec![], ..v };
    /// assert!(none.reach().0.contains("FALSE"));
    /// ```
    pub fn reach(&self) -> (String, Vec<Arg>) {
        let company = if self.companies.is_empty() {
            "FALSE".to_owned()
        } else {
            format!("s.entity_id IN ({})", marks(self.companies.len()))
        };
        let sql = format!(
            "((s.session_type = 'IG_SESSION' AND EXISTS (SELECT 1 FROM user_ig_link il \
               WHERE il.user_id = ? AND il.ig_id = s.entity_id AND il.is_active = 1)) \
             OR (s.session_type = 'CAMPUS_SESSION' AND s.entity_id = ?) \
             OR (s.session_type = 'COMPANY_SESSION' AND {company}))"
        );
        let mut args = vec![Arg::Str(self.user_id.clone()), Arg::MaybeStr(self.college.clone())];
        args.extend(self.companies.iter().cloned().map(Arg::Str));
        (sql, args)
    }

    /// Whether this viewer is in the audience of session `id` and its
    /// creator is an active mentor (the status and end are the caller's).
    ///
    /// # Errors
    /// A failed query.
    pub async fn admits(&self, conn: &mut MySqlConnection, id: &str) -> sqlx::Result<bool> {
        let (reach, args) = self.reach();
        let active = crate::author_active!("s.created_by");
        let sql = format!("SELECT EXISTS (SELECT 1 FROM mentorship_session s WHERE s.id = ? AND {reach} AND {active})");
        let mut all = vec![Arg::Str(id.to_owned())];
        all.extend(args);
        platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), all).fetch_one(conn).await
    }
}

/// The available list's filter for `viewer` at `now`, with the search box.
pub fn filter(viewer: &Viewer, now: NaiveDateTime, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and(OPEN, [Arg::Time(now)]);
    let (reach, args) = viewer.reach();
    w.and(reach, args);
    w.search(&["s.title", "s.description"], PageQuery::parse(raw).search.as_deref());
    w
}

/// The session list query.
pub const LIST: List<'static> =
    List { count_from: FROM, select: SELECT, sort: SORT, tiebreak: "s.id", default_order: "s.id ASC" };

/// GET `session/available/`: the open sessions of the caller's audience;
/// meeting links for holders of `mentor.view_session_links`, else only on the sessions the caller created,
/// requested or joined.
///
/// # Errors
/// A failed query.
pub async fn available(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let viewer = Viewer::of(&mut conn, user.id()).await?;
    let w = filter(&viewer, platform::time::now_micros(), raw.as_deref());
    let page = LIST.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data = if st.core.permissions.everywhere(&user, Permission::MentorViewSessionLinks).await? {
        items(&page.rows)
    } else {
        let shown = shown_links(&mut conn, user.id(), &page.rows).await?;
        items_for(&page.rows, &shown)
    };
    Ok(paged::respond(&data, &page.pagination))
}

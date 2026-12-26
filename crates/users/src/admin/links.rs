//! The link writes of `PATCH {user_id}/`: roles, organisations and
//! interest groups are written as a diff (W2-USR-6). A link that stays is
//! left as it is, so a pending request is not verified as a side effect
//! and a link keeps its creator, date, `ig_id`, `is_primary` and
//! revocation. Only removed links are deleted, only added ones inserted.
//! Django deleted every link and wrote them all again, verified.
//!
//! Department and graduation year go on College and School links only
//! (W2-USR-7); Django gave them to every new link when the first
//! organisation by type was a College.
//!
//! The diff is two set lookups, and each kind of link is inserted in one
//! statement (W2-USR-38).

use std::collections::HashSet;

use chrono::NaiveDateTime;
use platform::sql::{Arg, IDS, execute, query_in, repeat_row};
use sqlx::MySqlConnection;

use super::form::Named;
use interns::membership::{ActorRole, By, Changed};

use platform::alumni;

/// The links to remove (their key is not wanted) and the wanted keys no
/// link has yet, both in their given order.
///
/// ```
/// use users::admin::links::diff;
/// let links = [("l1", "a"), ("l2", "b"), ("l3", "b")];
/// let wanted = ["b".to_owned(), "c".to_owned()];
/// let (gone, added) = diff(&links, |l| l.1, &wanted);
/// assert_eq!(gone, [&("l1", "a")]);
/// assert_eq!(added, [&"c".to_owned()]);
/// ```
pub fn diff<'a, L>(links: &'a [L], key: impl Fn(&L) -> &str, wanted: &'a [String]) -> (Vec<&'a L>, Vec<&'a String>) {
    let want: HashSet<&str> = wanted.iter().map(String::as_str).collect();
    let have: HashSet<&str> = links.iter().map(&key).collect();
    let gone = links.iter().filter(|l| !want.contains(key(l))).collect();
    let added = wanted.iter().filter(|w| !have.contains(w.as_str())).collect();
    (gone, added)
}

/// Whether an organisation of `org_type` carries a department and year.
///
/// ```
/// assert!(users::admin::links::is_campus("College") && users::admin::links::is_campus("School"));
/// assert!(!users::admin::links::is_campus("Community") && !users::admin::links::is_campus("college"));
/// ```
pub fn is_campus(org_type: &str) -> bool {
    matches!(org_type, "College" | "School")
}

async fn delete(conn: &mut MySqlConnection, table: &str, ids: &[&str]) -> sqlx::Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    query_in(&format!("DELETE FROM {table} WHERE id IN ({IDS})"), &[], ids).execute(conn).await.map(|_| ())
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Inserts one `row` per item of `rows` (its values, in the row's order)
/// in one statement; nothing for none.
async fn insert(conn: &mut MySqlConnection, head: &str, row: &str, rows: Vec<Vec<Arg>>) -> sqlx::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let sql = format!("{head} VALUES {}", repeat_row(row, rows.len()));
    execute(conn, sql, rows.into_iter().flatten().collect()).await.map(|_| ())
}

/// One role link of the user: `(link id, role id, title)`.
pub type RoleLink = (String, String, String);

/// A role change: the links to remove and the roles to add.
#[derive(Debug, Default)]
pub struct RolePlan {
    /// Every role link the user had, oldest first.
    pub before: Vec<RoleLink>,
    /// Links whose role is no longer wanted.
    pub gone: Vec<RoleLink>,
    /// Wanted roles the user has no link to.
    pub added: Vec<Named>,
}

impl RolePlan {
    /// Whether the change touches no link.
    pub fn is_empty(&self) -> bool {
        self.gone.is_empty() && self.added.is_empty()
    }

    /// The role titles before and after, sorted, each once.
    ///
    /// ```
    /// use users::admin::{form::Named, links::RolePlan};
    /// let link = |id: &str, title: &str| (id.to_owned(), format!("r-{title}"), title.to_owned());
    /// let before = vec![link("l1", "Mentor"), link("l2", "Enabler"), link("l3", "Enabler")];
    /// let gone = vec![before[0].clone()];
    /// let added = vec![Named { id: "r-Intern".into(), kind: "Intern".into() }];
    /// let (was, now) = RolePlan { before, gone, added }.titles();
    /// assert_eq!(was, ["Enabler", "Mentor"]);
    /// assert_eq!(now, ["Enabler", "Intern"]);
    /// ```
    pub fn titles(&self) -> (Vec<String>, Vec<String>) {
        let mut before: Vec<String> = self.before.iter().map(|l| l.2.clone()).collect();
        let mut after: Vec<String> =
            self.before.iter().filter(|l| !self.gone.contains(l)).map(|l| l.2.clone()).collect();
        after.extend(self.added.iter().map(|r| r.kind.clone()));
        for list in [&mut before, &mut after] {
            list.sort();
            list.dedup();
        }
        (before, after)
    }
}

/// What setting the user's roles to `wanted` changes.
///
/// # Errors
/// A failed query.
pub async fn plan_roles(conn: &mut MySqlConnection, user: &str, wanted: &[Named]) -> sqlx::Result<RolePlan> {
    let before: Vec<RoleLink> = sqlx::query_as(
        "SELECT l.id, l.role_id, r.title FROM user_role_link l JOIN role r ON r.id = l.role_id
          WHERE l.user_id = ? ORDER BY l.id",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<String> = wanted.iter().map(|r| r.id.clone()).collect();
    let (gone, added) = diff(&before, |l| l.1.as_str(), &ids);
    let gone: Vec<RoleLink> = gone.into_iter().cloned().collect();
    let added: Vec<Named> = added.into_iter().filter_map(|id| wanted.iter().find(|r| r.id == *id).cloned()).collect();
    Ok(RolePlan { before, gone, added })
}

/// Writes `plan`: removed links go, added roles come verified, and an
/// intern who lost Intern or Intern Lead has their membership moved.
///
/// # Errors
/// A failed query.
pub async fn write_roles(
    conn: &mut MySqlConnection,
    (user, actor): (&str, &str),
    plan: &RolePlan,
    now: NaiveDateTime,
) -> sqlx::Result<Changed> {
    let ids: Vec<&str> = plan.gone.iter().map(|l| l.0.as_str()).collect();
    delete(conn, "user_role_link", &ids).await?;
    let rows = (plan.added.iter())
        .map(|role| {
            vec![
                Arg::Str(new_id()),
                Arg::Str(user.into()),
                Arg::Str(role.id.clone()),
                Arg::Str(actor.into()),
                Arg::Time(now),
            ]
        })
        .collect();
    insert(
        conn,
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary)",
        "(?, ?, ?, 1, ?, ?, 1, 0)",
        rows,
    )
    .await?;
    let removed: Vec<&str> = plan.gone.iter().map(|l| l.2.as_str()).collect();
    let by = By { actor, role: ActorRole::Admin, now };
    interns::membership::on_roles_lost(conn, &by, user, &removed).await
}

/// The department and year an edit sets; `None` = not sent.
#[derive(Debug, Clone, Copy, Default)]
pub struct Campus<'a> {
    /// `department`.
    pub department: Option<&'a Option<String>>,
    /// `graduation_year`.
    pub year: Option<&'a Option<String>>,
}

/// Sets the user's organisations to `wanted`. New links are verified (an
/// Admin adds them); College and School links, new or kept, take the
/// department and year that were sent.
///
/// # Errors
/// A failed query.
pub async fn write_orgs(
    conn: &mut MySqlConnection,
    (user, actor): (&str, &str),
    wanted: &[Named],
    campus: Campus<'_>,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    let before: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT l.id, l.org_id, o.org_type FROM user_organization_link l JOIN organization o ON o.id = l.org_id
          WHERE l.user_id = ? ORDER BY l.id",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<String> = wanted.iter().map(|o| o.id.clone()).collect();
    let (gone, added) = diff(&before, |l| l.1.as_str(), &ids);
    let gone: Vec<&str> = gone.into_iter().map(|l| l.0.as_str()).collect();
    delete(conn, "user_organization_link", &gone).await?;
    let department = campus.department.cloned().flatten();
    let year = campus.year.cloned().flatten();
    let rows = (added.into_iter().filter_map(|id| wanted.iter().find(|o| o.id == *id)))
        .map(|org| {
            let on = is_campus(&org.kind);
            vec![
                Arg::Str(new_id()),
                Arg::Str(user.into()),
                Arg::Str(org.id.clone()),
                Arg::MaybeStr(department.clone().filter(|_| on)),
                Arg::MaybeStr(year.clone().filter(|_| on)),
                Arg::Bool(on && alumni::is_alumni(year.as_deref())),
                Arg::Str(actor.into()),
                Arg::Time(now),
            ]
        })
        .collect();
    insert(
        conn,
        "INSERT INTO user_organization_link (id, user_id, org_id, department_id, graduation_year, verified,
                                             is_alumni, created_by, created_at)",
        "(?, ?, ?, ?, ?, 1, ?, ?, ?)",
        rows,
    )
    .await?;
    let kept: Vec<&str> =
        before.iter().filter(|l| !gone.contains(&l.0.as_str()) && is_campus(&l.2)).map(|l| l.0.as_str()).collect();
    if kept.is_empty() {
        return Ok(());
    }
    if let Some(d) = campus.department {
        let sql = format!("UPDATE user_organization_link SET department_id = ? WHERE id IN ({IDS})");
        query_in(&sql, &[Arg::MaybeStr(d.clone())], &kept).execute(&mut *conn).await?;
    }
    if let Some(y) = campus.year {
        let sql = format!("UPDATE user_organization_link SET graduation_year = ?, is_alumni = ? WHERE id IN ({IDS})");
        let args = [Arg::MaybeStr(y.clone()), Arg::Bool(alumni::is_alumni(y.as_deref()))];
        query_in(&sql, &args, &kept).execute(&mut *conn).await?;
    }
    Ok(())
}

/// Sets the user's interest groups to `wanted`: links to other groups go
/// (whatever their kind), groups the user has no link to get a learner
/// link. Whether anything changed.
///
/// # Errors
/// A failed query.
pub async fn write_igs(
    conn: &mut MySqlConnection,
    (user, actor): (&str, &str),
    wanted: &[String],
    now: NaiveDateTime,
) -> sqlx::Result<bool> {
    let before: Vec<(String, String)> =
        sqlx::query_as("SELECT id, ig_id FROM user_ig_link WHERE user_id = ? ORDER BY id")
            .bind(user)
            .fetch_all(&mut *conn)
            .await?;
    let (gone, added) = diff(&before, |l| l.1.as_str(), wanted);
    let changed = !gone.is_empty() || !added.is_empty();
    let gone: Vec<&str> = gone.into_iter().map(|l| l.0.as_str()).collect();
    delete(conn, "user_ig_link", &gone).await?;
    let rows = (added.into_iter())
        .map(|ig| {
            vec![
                Arg::Str(new_id()),
                Arg::Str(user.into()),
                Arg::Str(ig.clone()),
                Arg::Str(actor.into()),
                Arg::Time(now),
            ]
        })
        .collect();
    let head = "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at)";
    insert(conn, head, "(?, ?, ?, ?, ?)", rows).await?;
    Ok(changed)
}

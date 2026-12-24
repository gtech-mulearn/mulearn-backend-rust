//! A chapter's two seats, the lead (`"{code} CampusIGLead"`) and the co-lead (`"{code} CampusIGCoLead"`),
//! and the role links that go with them (`assign_ig_campus_lead` and the chapter delete in
//! `api/dashboard/campus/dash_campus_helper.py` and `campus_views.py`).
//!
//! A seat moves inside the chapter's transaction ([`seat`]): the chapter column, the old holder's role link,
//! the new holder's verified link and one audit row ([`platform::audit`]; owner default B-Q7, W3-CMP-7)
//! commit together. Only the holder of *this* seat loses the link, and only when they hold the same seat in
//! no other active chapter of the group (W3-CMP-22). After the commit, [`Moves::publish`] drops the
//! changed users' cached roles and sends the Discord role updates (W3-CMP-7).
//!
//! The group's role titles are the `groups` crate's ([`groups::roles::of`]); [`ensure`] makes the four
//! titles and the two catalog rows a chapter needs, as Django did on every create and lead assignment.

use groups::roles::{self, GroupRole};
use platform::audit::{self, Action, Entry};
use platform::permission::role;
use platform::time::now_micros;
use serde_json::json;
use sqlx::{FromRow, MySql, MySqlConnection, Transaction};

use crate::CampusState;

/// A chapter as its writes read it, locked.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Chapter {
    /// `campus_ig_chapter.id`.
    pub id: String,
    /// The interest group.
    pub ig_id: String,
    /// The group's name.
    pub ig_name: String,
    /// The group's code.
    pub ig_code: String,
    /// The lead seat's holder.
    pub lead_id: Option<String>,
    /// The co-lead seat's holder.
    pub co_lead_id: Option<String>,
    /// Whether the chapter is active.
    pub is_active: bool,
}

impl Chapter {
    /// The college's chapter `id` (active or not), locked for the transaction.
    ///
    /// # Errors
    /// A failed query.
    pub async fn find(conn: &mut MySqlConnection, id: &str, org: &str) -> sqlx::Result<Option<Self>> {
        sqlx::query_as(
            "SELECT c.id, c.ig_id, ig.name AS ig_name, ig.code AS ig_code, c.lead_id, c.co_lead_id, c.is_active
               FROM campus_ig_chapter c JOIN interest_group ig ON ig.id = c.ig_id
              WHERE c.id = ? AND c.org_id = ? FOR UPDATE OF c",
        )
        .bind(id)
        .bind(org)
        .fetch_optional(conn)
        .await
    }
}

/// One of a chapter's two seats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seat {
    /// `lead_id`, `"{code} CampusIGLead"`.
    Lead,
    /// `co_lead_id`, `"{code} CampusIGCoLead"`.
    CoLead,
}

impl Seat {
    /// The seat's role title for group code `code`.
    ///
    /// ```
    /// use campus::chapters::seats::Seat;
    /// assert_eq!(Seat::Lead.title("WEB"), "WEB CampusIGLead");
    /// assert_eq!(Seat::CoLead.title("WEB"), "WEB CampusIGCoLead");
    /// ```
    pub fn title(self, code: &str) -> String {
        let suffix = match self {
            Self::Lead => role::IG_CAMPUS_LEAD_SUFFIX,
            Self::CoLead => role::IG_CAMPUS_COLEAD_SUFFIX,
        };
        format!("{code}{suffix}")
    }

    /// The seat's role as Django created it (an execom role).
    ///
    /// ```
    /// use campus::chapters::seats::Seat;
    /// let r = Seat::CoLead.role("Web", "WEB");
    /// assert_eq!((r.title.as_str(), r.description.as_str(), r.execom), ("WEB CampusIGCoLead", "Web Interest Group Campus Co-Lead", true));
    /// assert_eq!(Seat::Lead.role("Web", "WEB").description, "Web Interest Group Campus Lead");
    /// ```
    pub fn role(self, name: &str, code: &str) -> GroupRole {
        match self {
            Self::Lead => {
                let [_, lead, _] = roles::of(name, code);
                lead
            }
            Self::CoLead => GroupRole {
                title: self.title(code),
                description: format!("{name} Interest Group Campus Co-Lead"),
                execom: true,
            },
        }
    }

    fn column(self) -> &'static str {
        match self {
            Self::Lead => "lead_id",
            Self::CoLead => "co_lead_id",
        }
    }

    fn holder(self, chapter: &mut Chapter) -> &mut Option<String> {
        match self {
            Self::Lead => &mut chapter.lead_id,
            Self::CoLead => &mut chapter.co_lead_id,
        }
    }
}

/// The role links a request changed, for after the commit.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Moves {
    /// `(title, user)` links created.
    pub granted: Vec<(String, String)>,
    /// `(title, user)` links deleted.
    pub removed: Vec<(String, String)>,
}

impl Moves {
    /// Drops the changed users' cached roles and sends one Discord role update per change (`update` for a
    /// grant, `delete` for a removal, as the roles module sends them).
    pub async fn publish(self, st: &CampusState) {
        let users: Vec<&str> = self.granted.iter().chain(&self.removed).map(|(_, u)| u.as_str()).collect();
        st.core.permissions.invalidate_many(&users).await;
        for (title, user) in &self.granted {
            st.core.webhooks.bulk_role("update", title, &[user]);
        }
        for (title, user) in &self.removed {
            st.core.webhooks.bulk_role("delete", title, &[user]);
        }
    }
}

/// Makes the group's four role titles (member label, campus lead, campus co-lead, IG lead) and the campus
/// role catalog's rows for the two seat titles, when missing.
///
/// # Errors
/// A failed query.
pub async fn ensure(conn: &mut MySqlConnection, name: &str, code: &str, actor: &str) -> sqlx::Result<()> {
    let [label, lead, ig_lead] = roles::of(name, code);
    for r in [label, lead, Seat::CoLead.role(name, code), ig_lead] {
        roles::find_or_create(conn, &r, actor).await?;
    }
    let now = now_micros();
    for seat in [Seat::Lead, Seat::CoLead] {
        sqlx::query(
            "INSERT INTO campus_execom_role (id, title, description, created_by, created_at, updated_by, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE id = id",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(seat.title(code))
        .bind(format!("{name} Interest Group role"))
        .bind(actor)
        .bind(now)
        .bind(actor)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Moves `seat` of `chapter` to `to` (`None` empties it), as described in the module docs, and records
/// what changed in `moves`. Nothing happens when `to` already holds it.
///
/// # Errors
/// A failed query.
pub async fn seat(
    tx: &mut Transaction<'_, MySql>,
    chapter: &mut Chapter,
    seat: Seat,
    to: Option<&str>,
    actor: &str,
    moves: &mut Moves,
) -> sqlx::Result<()> {
    let from = seat.holder(chapter).clone();
    if from.as_deref() == to {
        return Ok(());
    }
    let title = seat.title(&chapter.ig_code);
    if let Some(old) = &from
        && !seated_elsewhere(tx, chapter, seat, old).await?
    {
        let done = sqlx::query(
            "DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = ?",
        )
        .bind(old)
        .bind(&title)
        .execute(&mut **tx)
        .await?;
        if done.rows_affected() > 0 {
            moves.removed.push((title.clone(), old.clone()));
        }
    }
    if let Some(new) = to
        && !holds(tx, new, &title).await?
    {
        let (role_id, _) = roles::find_or_create(tx, &seat.role(&chapter.ig_name, &chapter.ig_code), actor).await?;
        sqlx::query(
            "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary)
             VALUES (?, ?, ?, 1, ?, ?, 1, 0)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(new)
        .bind(role_id)
        .bind(actor)
        .bind(now_micros())
        .execute(&mut **tx)
        .await?;
        moves.granted.push((title.clone(), new.to_owned()));
    }
    let sql = format!("UPDATE campus_ig_chapter SET {} = ? WHERE id = ?", seat.column());
    sqlx::query(sqlx::AssertSqlSafe(sql)).bind(to).bind(&chapter.id).execute(&mut **tx).await?;
    let action = match (&from, to) {
        (Some(_), Some(_)) => Action::CampusLeadTransfer,
        (None, _) => Action::CampusRoleGrant,
        (Some(_), None) => Action::CampusRoleRemove,
    };
    let entry = Entry {
        action,
        actor_id: actor,
        subject_id: to.or(from.as_deref()),
        ig_id: Some(&chapter.ig_id),
        entity_name: "campus_ig_chapter",
        entity_id: &chapter.id,
        old_data: from.as_ref().map(|u| json!({"role": title, "user_id": u})),
        new_data: to.map(|u| json!({"role": title, "user_id": u})),
        remarks: None,
    };
    audit::record(tx, entry).await?;
    *seat.holder(chapter) = to.map(str::to_owned);
    Ok(())
}

/// Whether `user` holds `seat` in another active chapter of the same group (they keep the title then).
async fn seated_elsewhere(conn: &mut MySqlConnection, chapter: &Chapter, seat: Seat, user: &str) -> sqlx::Result<bool> {
    let sql = format!(
        "SELECT 1 FROM campus_ig_chapter WHERE ig_id = ? AND id <> ? AND is_active = 1 AND {} = ? LIMIT 1",
        seat.column()
    );
    let found: Option<i32> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(&chapter.ig_id)
        .bind(&chapter.id)
        .bind(user)
        .fetch_optional(conn)
        .await?;
    Ok(found.is_some())
}

/// Whether `user` holds a role titled `title` (verified, active, not revoked).
async fn holds(conn: &mut MySqlConnection, user: &str, title: &str) -> sqlx::Result<bool> {
    let found: Option<i32> = sqlx::query_scalar(concat!(
        "SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = ? AND ",
        platform::held_link!("l"),
        " LIMIT 1"
    ))
    .bind(user)
    .bind(title)
    .fetch_optional(conn)
    .await?;
    Ok(found.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter() -> Chapter {
        Chapter {
            id: "c".into(),
            ig_id: "g".into(),
            ig_name: "Web".into(),
            ig_code: "WEB".into(),
            lead_id: Some("a".into()),
            co_lead_id: None,
            is_active: true,
        }
    }

    #[test]
    fn each_seat_names_its_own_column() {
        let mut c = chapter();
        assert_eq!((Seat::Lead.column(), Seat::CoLead.column()), ("lead_id", "co_lead_id"));
        assert_eq!(Seat::Lead.holder(&mut c).as_deref(), Some("a"));
        *Seat::CoLead.holder(&mut c) = Some("b".into());
        assert_eq!(c.co_lead_id.as_deref(), Some("b"));
        assert_eq!(c.lead_id.as_deref(), Some("a"));
    }

    #[test]
    fn the_lead_role_is_the_groups_crate_campus_lead() {
        let r = Seat::Lead.role("Web", "WEB");
        assert_eq!((r.title.as_str(), r.execom), ("WEB CampusIGLead", true));
        assert_eq!(r, roles::of("Web", "WEB")[1]);
    }
}

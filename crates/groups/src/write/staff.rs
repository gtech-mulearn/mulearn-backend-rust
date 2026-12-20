//! The leads a group write appoints, and the notices of appointments (owner
//! ruling Q2; Django's side effects of PATCH `ig/get/{pk}/`). Mentors are in
//! [`super::mentors`].
//!
//! **Leads** (Admins and the platform IG Lead only): the `leads` list is the
//! whole set of `"{code} IGLead"` holders. Holders left out lose the link,
//! as Django deleted them; listed users get a verified, active link (Django
//! left an existing unverified or revoked link as it was), and each new lead
//! a notification. Django synced leads only on that PATCH, so groups created
//! or edited through PUT listed leads without rights (W2-IGA-6); here every
//! write that sends `leads` syncs them.
//!
//! Everything runs in the write's transaction; the returned users' cached
//! roles are dropped after the commit.

use std::collections::HashSet;

use notify::write::{Note, Outbox};
use platform::bind_args;
use platform::permission::role;
use platform::sql::{Arg, query_in};
use platform::time::now_micros;
use sqlx::MySqlConnection;

/// The group being written.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    /// Id.
    pub id: &'a str,
    /// Name.
    pub name: &'a str,
    /// Code.
    pub code: &'a str,
}

/// The acting user.
#[derive(Debug, Clone, Copy)]
pub struct Actor<'a> {
    /// Id.
    pub id: &'a str,
    /// Full name, for notifications.
    pub name: Option<&'a str>,
}

/// The link shown in appointment notifications.
pub(crate) fn page(ig: &Target<'_>) -> String {
    format!("/interest-groups/{}/", ig.id)
}

/// A notice's title and text, cut to the columns' 50 and 200 characters as
/// Django cut them (a long group name would not fit otherwise).
fn fitted(title: &str, text: &str) -> (String, String) {
    (title.chars().take(50).collect(), text.chars().take(200).collect())
}

/// The notification for a new lead.
pub fn lead_note(ig: &Target<'_>, actor: &Actor<'_>) -> (String, String) {
    let who = actor.name.unwrap_or("An admin");
    fitted(
        &format!("IG Lead: {}", ig.name),
        &format!("{who} has assigned you as a Lead for {}. You can now edit this interest group.", ig.name),
    )
}

/// The notification for a new mentor.
pub fn mentor_note(ig: &Target<'_>, actor: &Actor<'_>) -> (String, String) {
    let who = actor.name.unwrap_or("An IG Lead");
    fitted(
        &format!("IG Mentor: {}", ig.name),
        &format!(
            "{who} has assigned you as an IG Mentor for {}. You can now create sessions and manage tasks within this \
             interest group.",
            ig.name
        ),
    )
}

pub(crate) async fn notify(
    conn: &mut MySqlConnection,
    outbox: &mut Outbox,
    users: &[&str],
    (title, description): (String, String),
    url: &str,
    actor: &Actor<'_>,
) -> sqlx::Result<()> {
    if users.is_empty() {
        return Ok(());
    }
    let note =
        Note { title: &title, description: &description, button: Some("View"), url: Some(url), created_by: actor.id };
    outbox.personal(conn, users, &note).await.map(|_| ())
}

/// The id of the group's lead role, created when missing.
async fn lead_role(conn: &mut MySqlConnection, ig: &Target<'_>, actor: &Actor<'_>) -> sqlx::Result<String> {
    let title = format!("{}{}", ig.code, role::PER_IG_LEAD_SUFFIX);
    let found: Option<String> = sqlx::query_scalar("SELECT id FROM role WHERE title = ? ORDER BY id LIMIT 1")
        .bind(&title)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(id) = found {
        return Ok(id);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at, is_execom_role)
         VALUES (?, ?, ?, ?, ?, ?, ?, 0)",
    )
    .bind(&id)
    .bind(&title)
    .bind(format!("{} Interest Group Lead", ig.name))
    .bind(actor.id)
    .bind(now)
    .bind(actor.id)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(id)
}

/// Active users by μID, among `muids`.
async fn users(conn: &mut MySqlConnection, muids: &[String]) -> sqlx::Result<Vec<(String, String)>> {
    if muids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = "SELECT id, muid FROM `user` WHERE muid IN ({ids}) AND suspended_at IS NULL AND suspended_by IS NULL";
    platform::sql::query_as_in(sql, &[], muids).fetch_all(conn).await
}

/// Makes the users of `muids` the group's leads. Returns the users whose
/// links changed.
///
/// # Errors
/// A failed query.
pub async fn sync_leads(
    conn: &mut MySqlConnection,
    outbox: &mut Outbox,
    ig: &Target<'_>,
    muids: &[String],
    actor: &Actor<'_>,
) -> sqlx::Result<Vec<String>> {
    let role_id = lead_role(conn, ig, actor).await?;
    let wanted: Vec<String> = users(conn, muids).await?.into_iter().map(|(id, _)| id).collect();
    let held: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT id, user_id, (verified = 1 AND is_active = 1 AND revoked_at IS NULL) FROM user_role_link
         WHERE role_id = ? FOR UPDATE",
    )
    .bind(&role_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut changed: Vec<String> = Vec::new();
    let gone: Vec<&(String, String, bool)> = held.iter().filter(|(_, user, _)| !wanted.contains(user)).collect();
    if !gone.is_empty() {
        let ids: Vec<&str> = gone.iter().map(|(id, ..)| id.as_str()).collect();
        query_in("DELETE FROM user_role_link WHERE id IN ({ids})", &[], &ids).execute(&mut *conn).await?;
        changed.extend(gone.iter().map(|(_, user, _)| user.clone()));
    }
    let lapsed: Vec<&str> =
        held.iter().filter(|(_, user, ok)| !ok && wanted.contains(user)).map(|(id, ..)| id.as_str()).collect();
    if !lapsed.is_empty() {
        let sql = "UPDATE user_role_link SET verified = 1, is_active = 1, revoked_at = NULL, revoked_by = NULL
                   WHERE id IN ({ids})";
        query_in(sql, &[], &lapsed).execute(&mut *conn).await?;
    }
    let holders: HashSet<&str> = held.iter().map(|(_, user, _)| user.as_str()).collect();
    let new: Vec<&str> = wanted.iter().map(String::as_str).filter(|u| !holders.contains(u)).collect();
    if !new.is_empty() {
        let now = now_micros();
        let mut args = Vec::with_capacity(new.len() * 5);
        for user in &new {
            let id = uuid::Uuid::new_v4().to_string();
            args.extend([id, (*user).to_owned(), role_id.clone(), actor.id.to_owned()].map(Arg::Str));
            args.push(Arg::Time(now));
        }
        let sql = format!(
            "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary)
             VALUES {}",
            vec!["(?, ?, ?, 1, ?, ?, 1, 0)"; new.len()].join(", ")
        );
        bind_args!(sqlx::query(sqlx::AssertSqlSafe(sql)), args).execute(&mut *conn).await?;
    }
    notify(conn, outbox, &new, lead_note(ig, actor), &page(ig), actor).await?;
    changed.extend(new.iter().map(|u| (*u).to_owned()));
    changed.extend(held.iter().filter(|(_, u, ok)| !ok && wanted.contains(u)).map(|(_, u, _)| u.clone()));
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appointment_notes_name_the_group_and_the_actor() {
        let ig = Target { id: "g-1", name: "Web", code: "WEB" };
        let named = Actor { id: "a", name: Some("Asha") };
        let unnamed = Actor { id: "a", name: None };
        assert_eq!(
            lead_note(&ig, &named),
            (
                "IG Lead: Web".to_owned(),
                "Asha has assigned you as a Lead for Web. You can now edit this interest group.".to_owned()
            )
        );
        assert!(lead_note(&ig, &unnamed).1.starts_with("An admin has assigned"));
        let (title, text) = mentor_note(&ig, &unnamed);
        assert_eq!(title, "IG Mentor: Web");
        assert_eq!(
            text,
            "An IG Lead has assigned you as an IG Mentor for Web. You can now create sessions and manage tasks within this \
             interest group."
        );
        assert_eq!(page(&ig), "/interest-groups/g-1/");
    }

    #[test]
    fn long_names_are_cut_to_the_columns() {
        let name = "é".repeat(75);
        let ig = Target { id: "g-1", name: &name, code: "LONG" };
        let (title, text) = lead_note(&ig, &Actor { id: "a", name: Some("Asha") });
        assert_eq!((title.chars().count(), text.chars().count()), (50, 150));
        assert_eq!(title, format!("IG Lead: {}", "é".repeat(41)));
        let (title, text) = mentor_note(&ig, &Actor { id: "a", name: Some(&"x".repeat(150)) });
        assert_eq!((title.chars().count(), text.chars().count()), (50, 200));
    }
}

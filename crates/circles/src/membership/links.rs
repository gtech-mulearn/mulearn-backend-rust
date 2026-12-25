//! A user's links to one circle, read under the locks the membership
//! writes take ([`crate::access::begin`], [`crate::access::locked_circle`]),
//! and the two writes that add a link.

use sqlx::{MySql, Transaction};

use crate::access::now;

/// One `user_circle_link` row of the pair.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Link {
    /// Its id.
    pub id: String,
    /// A lead's invitation (else the user's own request, or a membership
    /// made some other way).
    pub is_invited: bool,
    /// Accepted (`Some(true)`), refused (`Some(false)`), or not answered.
    pub accepted: Option<bool>,
    /// A lead.
    pub lead: bool,
}

/// Where a user stands with a circle, from its links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pair {
    /// An accepted link.
    Member(Link),
    /// An invitation not yet answered.
    Invited(Link),
    /// A join request not yet answered.
    Requested(Link),
    /// No live link (none, or only refused ones).
    Outside,
}

impl Pair {
    /// The pair's standing: membership first, then an invitation, then a
    /// request (Django read one unordered row, W4-LC-5).
    ///
    /// ```
    /// use circles::membership::links::{Link, Pair};
    /// let l = |is_invited, accepted| Link { id: "x".into(), is_invited, accepted, lead: false };
    /// assert_eq!(Pair::of(&[]), Pair::Outside);
    /// assert_eq!(Pair::of(&[l(false, Some(false))]), Pair::Outside);
    /// assert!(matches!(Pair::of(&[l(false, None), l(true, None)]), Pair::Invited(_)));
    /// assert!(matches!(Pair::of(&[l(true, None), l(false, Some(true))]), Pair::Member(_)));
    /// assert!(matches!(Pair::of(&[l(false, None)]), Pair::Requested(_)));
    /// ```
    pub fn of(links: &[Link]) -> Self {
        if let Some(l) = links.iter().find(|l| l.accepted == Some(true)) {
            return Self::Member(l.clone());
        }
        if let Some(l) = links.iter().find(|l| l.accepted.is_none() && l.is_invited) {
            return Self::Invited(l.clone());
        }
        match links.iter().find(|l| l.accepted.is_none()) {
            Some(l) => Self::Requested(l.clone()),
            None => Self::Outside,
        }
    }
}

/// `user`'s links to `circle`, locked, oldest first.
///
/// # Errors
/// The query fails.
pub async fn of_pair(tx: &mut Transaction<'_, MySql>, circle: &str, user: &str) -> sqlx::Result<Vec<Link>> {
    sqlx::query_as(
        "SELECT id, COALESCE(is_invited, 0) = 1 AS is_invited, accepted, COALESCE(`lead`, 0) = 1 AS `lead` \
         FROM user_circle_link WHERE circle_id = ? AND user_id = ? ORDER BY created_at, id FOR UPDATE",
    )
    .bind(circle)
    .bind(user)
    .fetch_all(&mut **tx)
    .await
}

/// Adds a link not yet answered: `user`'s own request, or an invitation by
/// `invited_by`. The pair's refused links go first, so a refused user may
/// ask again (W4-LC-6, A-Q6) and the pair keeps one row. Never a lead:
/// the lead changes only through `transfer-lead/` (W4-LC-19, A-Q4).
/// Returns the new link's id.
///
/// # Errors
/// A write fails.
pub async fn add_pending(
    tx: &mut Transaction<'_, MySql>,
    circle: &str,
    user: &str,
    invited_by: Option<&str>,
) -> sqlx::Result<String> {
    sqlx::query("DELETE FROM user_circle_link WHERE circle_id = ? AND user_id = ? AND accepted = 0")
        .bind(circle)
        .bind(user)
        .execute(&mut **tx)
        .await?;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_circle_link (id, user_id, circle_id, `lead`, is_invited, invited_by, accepted, created_at) \
         VALUES (?, ?, ?, 0, ?, ?, NULL, ?)",
    )
    .bind(&id)
    .bind(user)
    .bind(circle)
    .bind(invited_by.is_some())
    .bind(invited_by)
    .bind(now())
    .execute(&mut **tx)
    .await?;
    Ok(id)
}

/// Answers the link `id`: accepted (now, never as a lead) or refused.
/// `created_at` stays (W4-LC-7: Django's `auto_now` moved it on every
/// save).
///
/// # Errors
/// The write fails.
pub async fn answer(tx: &mut Transaction<'_, MySql>, id: &str, accept: bool) -> sqlx::Result<()> {
    let q = if accept {
        sqlx::query("UPDATE user_circle_link SET accepted = 1, accepted_at = ?, `lead` = 0 WHERE id = ?").bind(now())
    } else {
        sqlx::query("UPDATE user_circle_link SET accepted = 0 WHERE id = ?")
    };
    q.bind(id).execute(&mut **tx).await.map(drop)
}

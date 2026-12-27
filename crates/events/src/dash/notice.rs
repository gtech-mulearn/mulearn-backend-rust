//! The event notifications, with Django's texts and audiences
//! (`NotificationService.dispatch` calls in `admin_views.py` and
//! `manage_views.py`; the texts live in `notify::dispatch::template`).
//!
//! `_notify_next_approver` tells whoever acts next once an event lands in a
//! review state:
//!
//! | Status | Type | Audience |
//! |---|---|---|
//! | `pending_approval` | `ADMIN_EVENT_PENDING` | the Admins |
//! | `pending_campus_approval` | `CAMPUS_EVENT_PENDING` | the campus reviewers of the event's campus ([`CAMPUS_REVIEWERS`]) |
//! | `pending_mentor_approval`, company | `MENTOR_EVENT_PENDING` | the owner and accepted co-admins of the verified company |
//! | `pending_mentor_approval`, campus IG | `MENTOR_EVENT_PENDING` | the active campus mentors of the event's campus |
//! | `pending_mentor_approval`, global IG | `MENTOR_EVENT_PENDING` | the IG's active mentors |
//!
//! The campus audience is the set allowed to approve: a verified campus
//! role and a verified, non-alumni link to the campus.

use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use serde_json::json;
use sqlx::MySqlConnection;

use super::status::{PENDING_ADMIN, PENDING_CAMPUS, PENDING_MENTOR};
use crate::rows::EventRow;

/// The campus reviewers of organisation `?`.
pub const CAMPUS_REVIEWERS: &str = concat!(
    "SELECT DISTINCT l.user_id FROM user_organization_link l
    JOIN user_role_link rl ON rl.user_id = l.user_id AND ",
    platform::held_link!("rl"),
    "
    JOIN role r ON r.id = rl.role_id
    WHERE l.org_id = ? AND l.verified = 1 AND (l.is_alumni = 0 OR l.is_alumni IS NULL)
      AND r.title IN ('Campus Lead', 'Zonal Campus Lead', 'District Campus Lead', 'Enabler', 'Lead Enabler')
    ORDER BY l.user_id"
);

/// The event facts a notification reads.
#[derive(Debug, Clone, Copy)]
pub struct About<'a> {
    /// Event id.
    pub id: &'a str,
    /// Title.
    pub title: &'a str,
    /// Status after the change.
    pub status: &'a str,
    /// `organiser_type`.
    pub organiser_type: &'a str,
    /// `organiser_ig_id`.
    pub organiser_ig: Option<&'a str>,
    /// `organiser_org_id`.
    pub organiser_org: Option<&'a str>,
    /// `scope_org_id`.
    pub scope_org: Option<&'a str>,
    /// `created_by`.
    pub creator: &'a str,
    /// The dedupe occurrence ([`super::occurrence`]).
    pub occurrence: &'a str,
}

impl<'a> About<'a> {
    /// The facts of `ev` after it moved to `status`.
    pub fn of(ev: &'a EventRow, status: &'a str, occurrence: &'a str) -> Self {
        Self {
            id: &ev.id,
            title: &ev.title,
            status,
            organiser_type: &ev.organiser_type,
            organiser_ig: ev.organiser_ig_id.as_deref(),
            organiser_org: ev.organiser_org_id.as_deref(),
            scope_org: ev.scope_org_id.as_deref(),
            creator: &ev.created_by,
            occurrence,
        }
    }
}

async fn ids(conn: &mut MySqlConnection, sql: &str, arg: Option<&str>) -> sqlx::Result<Vec<String>> {
    let Some(arg) = arg else { return Ok(Vec::new()) };
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).bind(arg).fetch_all(conn).await
}

/// The owner and accepted co-admins of the verified company of `org`.
pub(crate) async fn company_people(conn: &mut MySqlConnection, org: Option<&str>) -> sqlx::Result<Vec<String>> {
    let Some(org) = org else { return Ok(Vec::new()) };
    let company: Option<(String, String)> = sqlx::query_as(
        "SELECT id, company_user_id FROM company WHERE org_id = ? AND status = 'verified' ORDER BY id LIMIT 1",
    )
    .bind(org)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((company, owner)) = company else { return Ok(Vec::new()) };
    let mut people = vec![owner];
    people.extend(
        ids(
            conn,
            "SELECT user_id FROM company_admin_link WHERE company_id = ? AND status = 'Accepted' ORDER BY user_id",
            Some(&company),
        )
        .await?,
    );
    people.dedup();
    Ok(people)
}

/// The next approvers' notification type and recipients, for an event in a
/// review state (`None` otherwise; `Some((kind, None))` for the Admins).
async fn next_audience(conn: &mut MySqlConnection, a: &About<'_>) -> sqlx::Result<Option<(Kind, Option<Vec<String>>)>> {
    Ok(match a.status {
        PENDING_ADMIN => Some((Kind::AdminEventPending, None)),
        PENDING_CAMPUS => Some((Kind::CampusEventPending, Some(ids(conn, CAMPUS_REVIEWERS, a.scope_org).await?))),
        PENDING_MENTOR => {
            let users = match a.organiser_type {
                "company" => company_people(conn, a.organiser_org).await?,
                "campus_ig" => {
                    ids(
                        conn,
                        "SELECT DISTINCT a.user_id FROM mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id
                         JOIN user_mentor um ON um.user_id = a.user_id AND um.is_active = 1
                         WHERE g.scope_type = 'CAMPUS_MENTOR' AND g.scope_id = ? AND g.is_active = 1 AND a.status = 'APPROVED'",
                        a.scope_org,
                    )
                    .await?
                }
                "global_ig" => {
                    ids(
                        conn,
                        "SELECT DISTINCT user_id FROM user_ig_link WHERE ig_id = ? AND assignment_type = 'MENTOR' AND is_active = 1",
                        a.organiser_ig,
                    )
                    .await?
                }
                _ => Vec::new(),
            };
            Some((Kind::MentorEventPending, Some(users)))
        }
        _ => None,
    })
}

/// `_notify_next_approver`.
///
/// # Errors
/// A failed query or write.
pub async fn next_approver(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    actor: &str,
    a: &About<'_>,
) -> sqlx::Result<()> {
    let Some((kind, users)) = next_audience(conn, a).await? else { return Ok(()) };
    let name: Option<String> = sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?")
        .bind(a.creator)
        .fetch_optional(&mut *conn)
        .await?;
    let context = json!({ "event_title": a.title, "organiser_name": name.unwrap_or_else(|| "Someone".into()) });
    let audience = match &users {
        None => Audience::Admins,
        Some(list) => Audience::Users(list.iter().map(String::as_str).collect()),
    };
    let d = Dispatch::new(kind, audience, context).about(a.id).occurrence(a.occurrence).by(actor);
    out.dispatch(conn, &d).await?;
    Ok(())
}

/// The creator's (or the audience's) notice after an approval: published
/// or ongoing is announced to the event's audience, a further review stage
/// is told to the creator, a completed event is not announced.
///
/// # Errors
/// A failed write.
pub async fn approved(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    actor: &str,
    approver_role: &str,
    a: &About<'_>,
) -> sqlx::Result<()> {
    let d = if super::status::should_announce(a.status) {
        Dispatch::new(Kind::EventPublished, Audience::EventScope(a.id), json!({ "event_title": a.title }))
    } else if a.status == super::status::COMPLETED {
        return Ok(());
    } else {
        let context = json!({ "event_title": a.title, "approver_role": approver_role });
        Dispatch::new(Kind::EventApprovalStage, Audience::User(a.creator), context)
    };
    out.dispatch(conn, &d.about(a.id).occurrence(a.occurrence).by(actor)).await?;
    Ok(())
}

/// The creator's notice of a rejection.
///
/// # Errors
/// A failed write.
pub async fn rejected(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    actor: &str,
    approver_role: &str,
    reason: &str,
    a: &About<'_>,
) -> sqlx::Result<()> {
    let context = json!({ "event_title": a.title, "approver_role": approver_role, "reason": reason });
    let d = Dispatch::new(Kind::EventRejected, Audience::User(a.creator), context);
    out.dispatch(conn, &d.about(a.id).occurrence(a.occurrence).by(actor)).await?;
    Ok(())
}

/// After a publish (`ManageEventPublishAPI`): a live event is announced to
/// its audience, a pending one is told to its next approvers, a completed
/// one to no one.
///
/// # Errors
/// A failed query or write.
pub async fn published(conn: &mut MySqlConnection, out: &mut Outbox, actor: &str, a: &About<'_>) -> sqlx::Result<()> {
    if !super::status::should_announce(a.status) {
        return next_approver(conn, out, actor, a).await;
    }
    let d = Dispatch::new(Kind::EventPublished, Audience::EventScope(a.id), json!({ "event_title": a.title }));
    out.dispatch(conn, &d.about(a.id).occurrence(a.occurrence).by(actor)).await?;
    Ok(())
}

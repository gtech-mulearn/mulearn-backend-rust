//! The two campaign actions of `POST push/admin/campaigns/{id}/{action}/`
//! (Django's `AdminCampaignActionAPI`): their guarded status change, audit
//! action and answer, and the queueing of a started campaign.

use platform::audit::Action;
use platform::celery::Task;
use platform::envelope::{ApiError, ApiResult};
use platform::permission::RoleSet;
use platform::time::now_micros;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use crate::NotifyState;
use crate::team::audit::Spec;

/// Django's answer when FCM has no credentials.
pub const NOT_CONFIGURED: &str = "Push is not configured on this server (FIREBASE_CREDENTIALS).";
/// The Celery task that sends a campaign, one chunk at a time.
pub const CHUNK_TASK: &str = "mu_celery.push_tasks.send_campaign_chunk";

/// A campaign action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// `send`.
    Send,
    /// `cancel`.
    Cancel,
}

impl Step {
    /// The action named in the path.
    ///
    /// ```
    /// use notify::push::campaigns::step::Step;
    /// assert_eq!(Step::of("send"), Some(Step::Send));
    /// assert_eq!(Step::of("cancel"), Some(Step::Cancel));
    /// assert_eq!(Step::of("Send"), None);
    /// ```
    #[must_use]
    pub fn of(name: &str) -> Option<Self> {
        match name {
            "send" => Some(Self::Send),
            "cancel" => Some(Self::Cancel),
            _ => None,
        }
    }

    /// Moves the campaign on, from the statuses this step leaves, and says
    /// whether it moved. `send` also stamps `updated_at` (Django's
    /// `start_campaign`); `cancel` does not (its `.update()`).
    ///
    /// # Errors
    /// The database fails.
    pub async fn apply(self, conn: &mut MySqlConnection, id: &str) -> ApiResult<bool> {
        let done = match self {
            Self::Send => {
                sqlx::query(
                    "UPDATE push_campaign SET status = 'sending', updated_at = ? \
                     WHERE id = ? AND status IN ('draft', 'scheduled')",
                )
                .bind(now_micros())
                .bind(id)
                .execute(conn)
                .await?
            }
            Self::Cancel => {
                sqlx::query(
                    "UPDATE push_campaign SET status = 'cancelled' \
                     WHERE id = ? AND status IN ('draft', 'scheduled', 'sending')",
                )
                .bind(id)
                .execute(conn)
                .await?
            }
        };
        Ok(done.rows_affected() > 0)
    }

    /// The audit action.
    ///
    /// ```
    /// use notify::push::campaigns::step::Step;
    /// use platform::audit::Action;
    /// assert_eq!(Step::Send.logged(), Action::PushCampaignSend);
    /// assert_eq!(Step::Cancel.logged(), Action::PushCampaignCancel);
    /// ```
    #[must_use]
    pub fn logged(self) -> Action {
        match self {
            Self::Send => Action::PushCampaignSend,
            Self::Cancel => Action::PushCampaignCancel,
        }
    }

    /// The audit entry of this step by `actor` (holding `roles`) on a
    /// campaign of `target` people titled `title`, with `new_data` (the
    /// `AuditSpec` of Django's campaign actions and scheduled starts).
    ///
    /// ```
    /// use notify::push::campaigns::step::Step;
    /// use platform::audit::Action;
    /// use platform::permission::RoleSet;
    /// let roles = RoleSet::default();
    /// let spec = Step::Send.spec("u1", &roles, 42, "Hackathon", None);
    /// assert_eq!((spec.action, spec.actor_id, spec.audience_size, spec.title), (Action::PushCampaignSend, "u1", Some(42), Some("Hackathon")));
    /// assert!(spec.new_data.is_none() && spec.old_data.is_none() && spec.audience_label.is_none());
    /// ```
    #[must_use]
    pub fn spec<'a>(
        self,
        actor: &'a str,
        roles: &'a RoleSet,
        target: i32,
        title: &'a str,
        new_data: Option<Map<String, Value>>,
    ) -> Spec<'a> {
        Spec {
            action: self.logged(),
            actor_id: actor,
            roles,
            new_data,
            old_data: None,
            audience_size: Some(i64::from(target)),
            audience_label: None,
            title: Some(title),
        }
    }

    /// The success text and the new status.
    ///
    /// ```
    /// use notify::push::campaigns::step::Step;
    /// assert_eq!(Step::Send.done(), ("Sending started.", "sending"));
    /// assert_eq!(Step::Cancel.done(), ("Campaign cancelled.", "cancelled"));
    /// ```
    #[must_use]
    pub fn done(self) -> (&'static str, &'static str) {
        match self {
            Self::Send => ("Sending started.", "sending"),
            Self::Cancel => ("Campaign cancelled.", "cancelled"),
        }
    }
}

/// The first chunk of campaign `id`: `send_campaign_chunk.delay(id, None)`.
///
/// ```
/// let t = notify::push::campaigns::step::first_chunk("c-1");
/// assert_eq!((t.name, t.args), ("mu_celery.push_tasks.send_campaign_chunk", vec![serde_json::json!("c-1"), serde_json::Value::Null]));
/// ```
#[must_use]
pub fn first_chunk(id: &str) -> Task {
    Task::new(CHUNK_TASK, vec![json!(id), Value::Null])
}

/// Queues the campaign's first chunk once `sending` is committed (a worker
/// that ran earlier would see the old status and stop). When the queue
/// fails, the campaign goes back to `before`, so it can be sent again
/// (W2-NTF-39).
///
/// # Errors
/// 500 when the queue fails; the database fails.
pub async fn queue_first_chunk(st: &NotifyState, id: &str, before: &str) -> ApiResult<()> {
    let Err(err) = st.core.celery.send(&first_chunk(id)).await else { return Ok(()) };
    sqlx::query("UPDATE push_campaign SET status = ? WHERE id = ? AND status = 'sending'")
        .bind(before)
        .bind(id)
        .execute(&st.core.pool)
        .await?;
    Err(ApiError::internal(err))
}

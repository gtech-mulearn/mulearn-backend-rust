//! `POST achievement/claim/{achievement_id}/`: the caller claims an
//! achievement whose newest active rule they meet, or one an admin granted
//! them when no rule is active (`claim_achievement`).
//!
//! The check and the issue share one transaction under the caller's row
//! lock ([`crate::issue`]). No VC is queued: Django's `vc_pending` only
//! echoes the achievement's `has_vc` (W2-IGA-33).

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use serde_json::{Value, json};

use crate::AchievementsState;
use crate::engine::evaluate;
use crate::facts::{Needs, load, rule_of};
use crate::issue::{Issue, grant_status, holds, issue, named, set_grant};
use platform::db::lock_user;

/// A refused claim: Django's text, with the rule's progress when it had one.
fn refused(text: &str, progress: Value) -> ApiError {
    let response = Value::Object([("progress".to_owned(), progress)].into_iter().collect());
    ApiError::BadRequest { message: Box::new(Message::general(text)), response: Box::new(response) }
}

/// `POST achievement/claim/{achievement_id}/`.
pub async fn claim(
    State(st): State<AchievementsState>,
    user: AuthUser,
    Path(achievement): Path<String>,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    if !lock_user(&mut tx, user.id()).await?.is_active() {
        return Err(ApiError::bad(crate::board::NO_USER));
    }
    if holds(&mut tx, user.id(), &achievement).await? {
        return Err(refused("Achievement already claimed", Value::Null));
    }
    let (rule_version, source) = match rule_of(&mut tx, &achievement).await? {
        Some(rule) => {
            let facts = load(&mut tx, user.id(), &Needs::of([rule.rule_type.as_str()])).await?;
            let outcome = evaluate(&rule, &facts);
            if !outcome.eligible {
                return Err(refused(&format!("Not eligible: {}", outcome.reason), outcome.progress));
            }
            (outcome.rule_version, "user_claim")
        }
        None if grant_status(&mut tx, user.id(), &achievement).await?.as_deref() == Some("pending") => {
            set_grant(&mut tx, user.id(), &achievement, "claimed").await?;
            (0, "manual_grant_claim")
        }
        None => return Err(refused("No active rule for this achievement", Value::Null)),
    };
    issue(&mut tx, Issue { user: user.id(), achievement: &achievement, rule_version, source, by: None }).await?;
    let Some((name, has_vc)) = named(&mut tx, &achievement).await? else {
        return Err(refused("No active rule for this achievement", Value::Null));
    };
    tx.commit().await?;
    Ok(envelope::ok_with(
        &Message::general("Achievement claimed successfully!"),
        &json!({"achievement_name": name, "vc_pending": has_vc}),
    ))
}

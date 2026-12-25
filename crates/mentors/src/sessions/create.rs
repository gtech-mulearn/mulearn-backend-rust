//! POST `session/create/` (Django `MentorSessionCreateAPI`,
//! session_views.py:13-48, and `SessionCreateSerializer`,
//! serializers.py:1091-1296).
//!
//! A mentor with the global scope, or the grant of the session's kind on its
//! entity, creates a SCHEDULED session approved by themselves, with their
//! MENTOR row; a recurring one adds up to [`super::recur::MAX`] occurrences, each
//! with its MENTOR row. The checks run under the mentor's user row lock, so
//! a double submit makes one session.
//!
//! Beyond Django (W4-MEN-30): the entity must exist for its kind, the start
//! must be ahead, and the cap is at least 1.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::db::lock_user;
use platform::envelope::{ApiResult, Message, ok_with};
use platform::form::{Body, CharSpec, Errors, boolean_field, date_field, integer_field, no_such_pk};
use platform::time::{drf_datetime, now_micros};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::form::{self, INT_MAX, START_BEFORE_END, START_IN_FUTURE, field, general, keep, mode_errors, present};
use super::recur::{Rule, TYPES};
use super::store::{self, Draft, new_id};
use super::{Kind, SCHEDULED};
use crate::model::Tier;
use crate::{MentorsState, access, scopes};

/// The note added when the cap cut a series short.
pub const CAPPED: &str = " Note: the recurrence series was capped at 50 occurrences — \
     not all sessions through your requested end date were created.";

/// `SessionType`'s values.
pub const KINDS: [&str; 3] = ["IG_SESSION", "CAMPUS_SESSION", "COMPANY_SESSION"];

/// The recurrence fields as sent.
#[derive(Debug, Default)]
struct Recurrence {
    on: bool,
    kind: Option<&'static str>,
    interval: Option<i64>,
    end: Option<chrono::NaiveDate>,
}

fn recurrence(body: &Body, e: &mut Errors) -> Recurrence {
    let on = keep(e, "is_recurring", present(body, "is_recurring", |v| boolean_field(v, false))).flatten().flatten();
    let kind = keep(
        e,
        "recurrence_type",
        match body.get("recurrence_type") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if s.is_empty() => Ok(None),
            Some(v) => crate::form::choice(v, &TYPES).map(Some),
        },
    )
    .flatten();
    let interval = keep(
        e,
        "recurrence_interval",
        match body.get("recurrence_interval") {
            None | Some(Value::Null) => Ok(None),
            Some(v) => integer_field(v, Some(-INT_MAX - 1), Some(INT_MAX)).map(Some),
        },
    )
    .flatten();
    let end = keep(e, "recurrence_end_date", body.get("recurrence_end_date").map_or(Ok(None), date_field)).flatten();
    Recurrence { on: on.unwrap_or(false), kind, interval, end }
}

/// The series rule, or the recurrence errors (`validate`'s last block).
///
/// ```
/// use chrono::NaiveDate;
/// let start = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(9, 0, 0).unwrap();
/// let end = NaiveDate::from_ymd_opt(2026, 1, 5);
/// let e = mentors::sessions::create::rule(Some("DAILY"), Some(0), end, start).unwrap_err();
/// assert_eq!(e.iter().map(|(k, _)| *k).collect::<Vec<_>>(), ["recurrence_interval", "recurrence_end_date"]);
/// ```
///
/// # Errors
/// Each failed field with Django's text.
pub fn rule(
    kind: Option<&'static str>,
    interval: Option<i64>,
    end: Option<chrono::NaiveDate>,
    starts_at: NaiveDateTime,
) -> Result<Rule, Vec<(&'static str, &'static str)>> {
    let mut errors = Vec::new();
    if kind.is_none() {
        errors.push(("recurrence_type", "recurrence_type is required when is_recurring is true."));
    }
    let step = interval.and_then(|n| u32::try_from(n).ok()).filter(|n| *n >= 1);
    if step.is_none() {
        errors
            .push(("recurrence_interval", "recurrence_interval must be a positive integer when is_recurring is true."));
    }
    match end {
        None => errors.push(("recurrence_end_date", "recurrence_end_date is required when is_recurring is true.")),
        Some(d) if d <= starts_at.date() => {
            errors.push(("recurrence_end_date", "recurrence_end_date must be after the session starts_at date."));
        }
        Some(_) => {}
    }
    match (kind, step, end) {
        (Some(kind), Some(interval), Some(end)) if errors.is_empty() => Ok(Rule { kind, interval, end }),
        _ => Err(errors),
    }
}

/// Whether the entity exists for the kind: an active interest group, a
/// College or a Company organisation (W4-MEN-30).
///
/// # Errors
/// A failed query.
pub async fn entity_exists(conn: &mut MySqlConnection, kind: Kind, id: &str) -> sqlx::Result<bool> {
    let org_type = match kind {
        Kind::Ig => return Ok(!crate::igs::known(conn, &[id.to_owned()], true).await?.is_empty()),
        Kind::Campus => "College",
        Kind::Company => "Company",
    };
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM organization WHERE id = ? AND org_type = ?)")
        .bind(id)
        .bind(org_type)
        .fetch_one(conn)
        .await
}

/// The keys of `SessionCreateSerializer`.
pub const CREATE_KEYS: &[&str] = &[
    "id",
    "entity_id",
    "session_type",
    "title",
    "description",
    "mode",
    "starts_at",
    "ends_at",
    "meeting_link",
    "venue",
    "max_participants",
    "is_recurring",
    "recurrence_type",
    "recurrence_interval",
    "recurrence_end_date",
    "child_session_ids",
    "recurrence_truncated",
];

/// POST `session/create/`.
///
/// # Errors
/// The gates' 403s, DRF's field errors, Django's refusals, or a failed write.
pub async fn create(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    crate::form::strict(&body, CREATE_KEYS)?;
    let mut e = Errors::default();
    let entity = keep(&mut e, "entity_id", body.char("entity_id", &CharSpec::optional(36), false)).flatten();
    let kind = keep(&mut e, "session_type", present(&body, "session_type", |v| crate::form::choice(v, &KINDS)))
        .flatten()
        .and_then(Kind::parse);
    let f = form::fields(&body, false, &mut e);
    let rec = recurrence(&body, &mut e);
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    let (Some(kind), Some(entity)) = (kind, entity.filter(|v| !v.is_empty())) else {
        return Err(field("detail", "session_type and entity_id are required."));
    };
    let (Some(title), Some(starts_at), Some(ends_at)) = (f.title.clone(), f.starts_at, f.ends_at) else {
        return Err(general(START_BEFORE_END));
    };
    let me = user.id();
    let now = now_micros();
    let mut tx = st.core.pool.begin().await?;
    let _held = lock_user(&mut tx, me).await?;
    if !scopes::holds(&mut tx, me, Tier::Mentor, None).await?
        && !scopes::holds(&mut tx, me, kind.tier(), Some(&entity)).await?
    {
        return Err(general(&format!("You do not have an active mentor grant for this {}.", kind.word())));
    }
    if !entity_exists(&mut tx, kind, &entity).await? {
        return Err(field("entity_id", &no_such_pk(&entity)));
    }
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM mentorship_session WHERE title = ? AND starts_at = ? AND entity_id = ? \
         AND created_by = ? AND is_deleted = 0)",
    )
    .bind(&title)
    .bind(starts_at)
    .bind(&entity)
    .bind(me)
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Err(general("A session with this exact title and start time already exists."));
    }
    if starts_at >= ends_at {
        return Err(general(START_BEFORE_END));
    }
    if starts_at <= now {
        return Err(field("starts_at", START_IN_FUTURE));
    }
    let venue = f.venue.clone().flatten();
    let link = f.meeting_link.clone().flatten();
    if let Some(e) = mode_errors(f.mode, venue.as_deref(), link.as_deref()) {
        return Err(e.into_message_error());
    }
    let rule = if rec.on {
        Some(rule(rec.kind, rec.interval, rec.end, starts_at).map_err(|errors| {
            let mut e = Errors::default();
            for (k, t) in errors {
                e.add(k, t);
            }
            e.into_message_error()
        })?)
    } else {
        None
    };
    let parent = Draft {
        id: new_id(),
        kind,
        entity_id: Some(entity),
        title,
        description: f.description.clone().flatten(),
        mode: f.mode.unwrap_or("ONLINE"),
        starts_at,
        ends_at,
        meeting_link: link,
        venue,
        status: SCHEDULED,
        max_participants: f.max_participants.flatten(),
        rule,
        parent: None,
        created_by: me.to_owned(),
        approved: true,
        requested_by: None,
    };
    let (starts, cut) = rule.map_or((Vec::new(), false), |r| r.starts(starts_at));
    let children: Vec<Draft> = starts.into_iter().map(|t| parent.child(t)).collect();
    store::insert(&mut tx, std::slice::from_ref(&parent), now).await?;
    store::insert(&mut tx, &children, now).await?;
    let mut ids: Vec<&str> = vec![parent.id.as_str()];
    ids.extend(children.iter().map(|c| c.id.as_str()));
    store::add_links(&mut tx, &ids, me, "MENTOR", now).await?;
    tx.commit().await?;
    let text =
        if cut { format!("Session created successfully.{CAPPED}") } else { "Session created successfully.".into() };
    Ok(ok_with(&Message::general(text), &created_json(&parent, &children, cut)))
}

/// `SessionCreateSerializer`'s answer.
fn created_json(p: &Draft, children: &[Draft], cut: bool) -> Value {
    json!({
        "id": p.id,
        "entity_id": p.entity_id,
        "session_type": p.kind.as_str(),
        "title": p.title,
        "description": p.description,
        "mode": p.mode,
        "starts_at": drf_datetime(p.starts_at),
        "ends_at": drf_datetime(p.ends_at),
        "meeting_link": p.meeting_link,
        "venue": p.venue,
        "max_participants": p.max_participants,
        "is_recurring": p.rule.is_some(),
        "recurrence_type": p.rule.map(|r| r.kind),
        "recurrence_interval": p.rule.map(|r| r.interval),
        "recurrence_end_date": super::day(p.rule.map(|r| r.end)),
        "child_session_ids": children.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        "recurrence_truncated": cut,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn a_full_rule_passes_and_each_gap_is_named() {
        let start = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(9, 0, 0).unwrap();
        let end = NaiveDate::from_ymd_opt(2026, 1, 6);
        assert_eq!(
            rule(Some("WEEKLY"), Some(2), end, start),
            Ok(Rule { kind: "WEEKLY", interval: 2, end: end.unwrap() })
        );
        let all = rule(None, None, None, start).unwrap_err();
        assert_eq!(all.len(), 3);
        assert_eq!(rule(Some("DAILY"), Some(-1), end, start).unwrap_err()[0].0, "recurrence_interval");
        let body = crate::test_body(json!({"is_recurring": null, "recurrence_type": "", "recurrence_interval": "x"}));
        let mut e = Errors::default();
        let r = recurrence(&body, &mut e);
        assert!(!r.on && r.kind.is_none());
        assert_eq!(e.0.keys().collect::<Vec<_>>(), ["is_recurring", "recurrence_interval"]);
        assert_eq!(crate::sessions::recur::MAX, 50);
    }
}

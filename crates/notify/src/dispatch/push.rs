//! The push a typed notification queues once its rows are committed
//! (`_enqueue_push`, service.py:299-353): Django's Celery task
//! `send_activity_push`, with the arguments Django passes it.
//!
//! A type pushes when it is push-eligible ([`Kind::pushable`]), FCM is set
//! up (`FIREBASE_CREDENTIALS` and `PUSH_ENABLED`), and its switch in the
//! push settings is on ([`store::type_on`]). Broadcast rows are never
//! pushed. The task itself honours each user's preferences, quiet hours and
//! its own dedupe log.

use platform::celery::Task;
use serde_json::{Map, Value, json};

use super::kind::Kind;
use super::template::Rendered;
use crate::push::config::store::{self, Rows};

/// The task's registered name.
pub const TASK: &str = "mu_celery.push_tasks.send_activity_push";

/// One push to queue after the commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Push {
    pub(crate) kind: Kind,
    pub(crate) users: Vec<String>,
    pub(crate) text: Rendered,
    /// The dispatch's dedupe key, or `<TYPE>:<uuid4>` when it has none.
    pub(crate) dedupe_key: String,
    pub(crate) entity_type: Option<String>,
    pub(crate) entity_id: Option<String>,
    pub(crate) redirect_url: Option<String>,
}

impl Push {
    /// `send_activity_push.delay(type, category, users, title, body, None,
    /// dedupe_key, data, variant=…)`.
    pub(crate) fn task(&self) -> Task {
        let kind = self.kind.as_str();
        let or_blank = |v: &Option<String>| v.clone().unwrap_or_default();
        let data = json!({
            "type": kind,
            "entity_type": or_blank(&self.entity_type),
            "entity_id": or_blank(&self.entity_id),
            "redirect_url": or_blank(&self.redirect_url),
        });
        let args = vec![
            json!(kind),
            json!(self.kind.category().as_str()),
            json!(self.users),
            json!(self.text.title),
            json!(self.text.body),
            Value::Null,
            json!(self.dedupe_key),
            data,
        ];
        let mut kwargs = Map::new();
        kwargs.insert("variant".into(), self.text.variant.clone().map_or(Value::Null, Value::String));
        Task { kwargs, ..Task::new(TASK, args) }
    }
}

/// The tasks of the `pushes` whose type is switched on in `settings`.
pub(crate) fn tasks(pushes: &[Push], settings: &Rows) -> Vec<Task> {
    pushes.iter().filter(|p| store::type_on(settings, p.kind.as_str())).map(Push::task).collect()
}

/// The push dedupe key: the dispatch's, or a fresh `<TYPE>:<uuid4>`.
pub(crate) fn dedupe_key(kind: Kind, key: Option<&str>) -> String {
    key.map_or_else(|| format!("{}:{}", kind.as_str(), uuid::Uuid::new_v4()), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(kind: Kind, variant: Option<&str>) -> Push {
        Push {
            kind,
            users: vec!["u1".into(), "u2".into()],
            text: Rendered { title: "T".into(), body: "B".into(), variant: variant.map(str::to_owned) },
            dedupe_key: "K".into(),
            entity_type: Some("learning_circle".into()),
            entity_id: None,
            redirect_url: Some("/r".into()),
        }
    }

    #[test]
    fn the_task_carries_djangos_arguments() {
        let t = push(Kind::LcInvite, Some("LC_INVITE:join")).task();
        assert_eq!(t.name, "mu_celery.push_tasks.send_activity_push");
        let want = json!(["LC_INVITE", "LC", ["u1", "u2"], "T", "B", null, "K",
            {"type": "LC_INVITE", "entity_type": "learning_circle", "entity_id": "", "redirect_url": "/r"}]);
        assert_eq!(Value::Array(t.args), want);
        assert_eq!(Value::Object(t.kwargs), json!({"variant": "LC_INVITE:join"}));
        assert!(!t.hide_args);
        let plain = push(Kind::EventPublished, None).task();
        assert_eq!(Value::Object(plain.kwargs), json!({"variant": null}));
        assert_eq!(plain.args[1], "EVENTS");
    }

    #[test]
    fn only_switched_on_types_are_queued() {
        let pushes = [push(Kind::LcInvite, None), push(Kind::EventPublished, None), push(Kind::KarmaAwarded, None)];
        let names = |rows: &Rows| tasks(&pushes, rows).iter().map(|t| t.args[0].clone()).collect::<Vec<_>>();
        assert_eq!(
            names(&Rows::new()),
            [json!("LC_INVITE"), json!("KARMA_AWARDED")],
            "EVENT_PUBLISHED is off by default"
        );
        let rows: Rows = serde_json::from_value(json!({"types": {"LC_INVITE": false, "EVENT_PUBLISHED": 1}})).unwrap();
        assert_eq!(names(&rows), [json!("EVENT_PUBLISHED"), json!("KARMA_AWARDED")]);
    }

    #[test]
    fn a_dispatch_without_a_key_pushes_under_a_fresh_one() {
        assert_eq!(dedupe_key(Kind::LcInvite, Some("LC_INVITE:c:1")), "LC_INVITE:c:1");
        let (a, b) = (dedupe_key(Kind::LcInvite, None), dedupe_key(Kind::LcInvite, None));
        assert!(a.starts_with("LC_INVITE:") && a.len() == "LC_INVITE:".len() + 36, "{a}");
        assert_ne!(a, b);
    }
}

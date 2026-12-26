//! Celery protocol 2 messages, as kombu 5.x's Redis transport and
//! [`platform::celery`] store them (discovery D §6.1).
//!
//! A message is one JSON object: `{body, content-encoding: "utf-8",
//! content-type: "application/json", headers, properties}`. `body` is the
//! base64 of `[args, kwargs, {callbacks, errbacks, chain, chord}]`; the
//! headers carry the task name, its id, `eta`, `expires` and `retries`.
//! [`decode`] reads exactly that and refuses everything else, so a message
//! is either a task call this worker understands or a [`Refused`] one that
//! is dropped and counted (W5-CEL-2):
//! - kombu's typed values (`{"__type__": "datetime", ...}`): no producer
//!   writes them;
//! - a priority above 0 (kombu keeps those on other lists anyway);
//! - callbacks, error callbacks, chains and chords, which this worker does
//!   not run;
//! - compressed or non-JSON bodies, and messages over [`MAX_BYTES`].
//!
//! [`Message::retried`] writes the message of the next attempt, as Celery's
//! `Task.retry` does: the same message with `retries` + 1 and an `eta`.

use base64::Engine as _;
use chrono::{DateTime, NaiveDateTime, SecondsFormat, Utc};
use serde_json::{Map, Value};

/// The largest message read (1 MiB); a bigger one is refused unread. The
/// largest a producer writes today is a push chunk of 1,000 user ids.
pub const MAX_BYTES: usize = 1 << 20;

/// One task call, decoded.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// The message as it was read. The processing list holds this text,
    /// and the acknowledgement removes it by value.
    pub raw: String,
    /// The task id (`headers.id`), also the id of its log lines.
    pub id: String,
    /// The task name (`headers.task`).
    pub task: String,
    /// Positional arguments.
    pub args: Vec<Value>,
    /// Keyword arguments.
    pub kwargs: Map<String, Value>,
    /// Not to run before this time (`countdown`, `eta` or a retry).
    pub eta: Option<DateTime<Utc>>,
    /// Not to run after this time.
    pub expires: Option<DateTime<Utc>>,
    /// Earlier attempts (Celery's `request.retries`).
    pub retries: u32,
}

/// Why a message was refused. Never carries an argument value (W5-CEL-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// Over [`MAX_BYTES`].
    #[error("message too large")]
    TooLarge,
    /// Not UTF-8 text holding a JSON object.
    #[error("not a JSON object")]
    NotJson,
    /// No `headers` with a task name and an id (protocol 1, or no Celery message).
    #[error("not a Celery protocol 2 message")]
    NotProtocol2,
    /// Not base64 of UTF-8 JSON, or compressed.
    #[error("unsupported encoding")]
    Encoding,
    /// The body is not `[args, kwargs, embed]`.
    #[error("body is not [args, kwargs, embed]")]
    Body,
    /// A priority above 0.
    #[error("priority above 0")]
    Priority,
    /// A kombu-typed value (`__type__`) in the arguments.
    #[error("kombu-typed value in the arguments")]
    KombuType,
    /// Callbacks, error callbacks, a chain or a chord.
    #[error("callbacks, chains and chords are not run")]
    Workflow,
    /// A header of the wrong type (its name).
    #[error("bad header {0}")]
    Header(&'static str),
}

impl Refusal {
    /// The `reason` label of the dropped-messages metric.
    pub fn reason(self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::NotJson | Self::NotProtocol2 | Self::Encoding | Self::Body | Self::Header(_) => "undecodable",
            Self::Priority => "priority",
            Self::KombuType => "kombu_type",
            Self::Workflow => "workflow",
        }
    }
}

/// A refused message: why, its id and task name when they could be read
/// (for the log line), and the bytes to acknowledge.
#[derive(Debug)]
pub struct Refused {
    /// Why.
    pub why: Refusal,
    /// `headers.id`, when readable.
    pub id: Option<String>,
    /// `headers.task`, when readable.
    pub task: Option<String>,
    /// The message as read.
    pub raw: Vec<u8>,
}

/// Decodes one message as read from the list.
///
/// ```
/// use platform::celery::{Task, message};
/// let raw = message(&Task::new("worker_test.echo", vec![serde_json::json!("hi")]), "id-1", "o").to_string();
/// let m = worker::message::decode(raw.into_bytes()).unwrap();
/// assert_eq!((m.task.as_str(), m.id.as_str(), m.args.len(), m.eta, m.retries), ("worker_test.echo", "id-1", 1, None, 0));
/// ```
pub fn decode(raw: Vec<u8>) -> Result<Message, Refused> {
    let bare = |why, raw| Refused { why, id: None, task: None, raw };
    if raw.len() > MAX_BYTES {
        return Err(bare(Refusal::TooLarge, raw));
    }
    let raw = String::from_utf8(raw).map_err(|e| bare(Refusal::NotJson, e.into_bytes()))?;
    let Ok(Value::Object(top)) = serde_json::from_str::<Value>(&raw) else {
        return Err(bare(Refusal::NotJson, raw.into_bytes()));
    };
    let headers = top.get("headers").and_then(Value::as_object);
    let text = |name| headers.and_then(|h| h.get(name)).and_then(Value::as_str).map(str::to_owned);
    let (id, task) = (text("id"), text("task"));
    let parsed = parse(&top, headers);
    match (parsed, id, task) {
        (Ok(p), Some(id), Some(task)) => Ok(Message {
            raw,
            id,
            task,
            args: p.args,
            kwargs: p.kwargs,
            eta: p.eta,
            expires: p.expires,
            retries: p.retries,
        }),
        (Err(why), id, task) => Err(Refused { why, id, task, raw: raw.into_bytes() }),
        (Ok(_), id, task) => Err(Refused { why: Refusal::NotProtocol2, id, task, raw: raw.into_bytes() }),
    }
}

/// The parts of a message [`decode`] keeps besides its id and name.
struct Parsed {
    args: Vec<Value>,
    kwargs: Map<String, Value>,
    eta: Option<DateTime<Utc>>,
    expires: Option<DateTime<Utc>>,
    retries: u32,
}

fn parse(top: &Map<String, Value>, headers: Option<&Map<String, Value>>) -> Result<Parsed, Refusal> {
    let headers = headers.ok_or(Refusal::NotProtocol2)?;
    let text = |name| top.get(name).and_then(Value::as_str);
    if text("content-type") != Some("application/json") || text("content-encoding") != Some("utf-8") {
        return Err(Refusal::Encoding);
    }
    if headers.get("compression").is_some_and(|c| !c.is_null()) {
        return Err(Refusal::Encoding);
    }
    let properties = top.get("properties").and_then(Value::as_object).ok_or(Refusal::Header("properties"))?;
    if properties.get("body_encoding").and_then(Value::as_str) != Some("base64") {
        return Err(Refusal::Encoding);
    }
    match properties.get("priority") {
        None | Some(Value::Null) => {}
        Some(p) if p.as_u64() == Some(0) => {}
        Some(_) => return Err(Refusal::Priority),
    }
    let (args, kwargs) = body(top.get("body").and_then(Value::as_str).ok_or(Refusal::Body)?)?;
    let retries = match headers.get("retries") {
        None | Some(Value::Null) => 0,
        Some(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or(Refusal::Header("retries"))?,
    };
    Ok(Parsed { args, kwargs, eta: time(headers, "eta")?, expires: time(headers, "expires")?, retries })
}

/// `[args, kwargs, embed]` from the base64 body; refuses workflows and
/// kombu-typed values.
fn body(b64: &str) -> Result<(Vec<Value>, Map<String, Value>), Refusal> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|_| Refusal::Encoding)?;
    let Ok(Value::Array(parts)) = serde_json::from_slice::<Value>(&bytes) else { return Err(Refusal::Body) };
    let Ok([Value::Array(args), Value::Object(kwargs), Value::Object(embed)]) = <[Value; 3]>::try_from(parts) else {
        return Err(Refusal::Body);
    };
    if embed.values().any(|v| !v.is_null() && v.as_array().is_none_or(|a| !a.is_empty())) {
        return Err(Refusal::Workflow);
    }
    if args.iter().chain(kwargs.values()).any(typed) {
        return Err(Refusal::KombuType);
    }
    Ok((args, kwargs))
}

/// Whether `value` holds a kombu-typed object anywhere.
fn typed(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.contains_key("__type__") || map.values().any(typed),
        Value::Array(items) => items.iter().any(typed),
        _ => false,
    }
}

/// A datetime header: ISO-8601 with an offset, as Celery writes it, or
/// without one (Celery's timezone is UTC, discovery D §2.1); absent or null
/// is none.
fn time(headers: &Map<String, Value>, name: &'static str) -> Result<Option<DateTime<Utc>>, Refusal> {
    match headers.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => parse_time(text).map(Some).ok_or(Refusal::Header(name)),
        Some(_) => Err(Refusal::Header(name)),
    }
}

/// Parses Python's `datetime.isoformat()`, aware or naive (read as UTC).
///
/// ```
/// use worker::message::parse_time;
/// let t = parse_time("2026-12-26T10:02:42.981706+00:00").unwrap();
/// assert_eq!(parse_time("2026-12-26T15:32:42.981706+05:30"), Some(t));
/// assert_eq!(parse_time("2026-12-26T10:02:42.981706"), Some(t));
/// assert_eq!(parse_time("tomorrow"), None);
/// ```
pub fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .map(|t| t.with_timezone(&Utc))
        .ok()
        .or_else(|| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").ok().map(|t| t.and_utc()))
}

/// `t` as Celery writes an `eta`: `2026-12-26T10:02:42.981706+00:00`.
///
/// ```
/// let t = worker::message::parse_time("2026-12-26T10:02:42.981706+00:00").unwrap();
/// assert_eq!(worker::message::isoformat(t), "2026-12-26T10:02:42.981706+00:00");
/// ```
pub fn isoformat(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Micros, false)
}

impl Message {
    /// Whether the message may run at `now`.
    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        self.eta.is_none_or(|eta| eta <= now)
    }

    /// Whether the message expired by `now`.
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.expires.is_some_and(|expires| expires <= now)
    }

    /// The message of the next attempt: the same message with `retries` + 1
    /// and `eta` (Celery's `Task.retry` keeps the task id too).
    pub fn retried(&self, eta: DateTime<Utc>) -> String {
        let mut top: Value = serde_json::from_str(&self.raw).unwrap_or(Value::Null);
        if let Some(headers) = top.get_mut("headers").and_then(Value::as_object_mut) {
            headers.insert("retries".to_owned(), Value::from(self.retries.saturating_add(1)));
            headers.insert("eta".to_owned(), Value::String(isoformat(eta)));
        }
        top.to_string()
    }
}

/// `text` for a log line when it looks like a task name or id (1 to 200
/// characters from `A-Z a-z 0-9 _ . : @ -`), else `<unprintable>`: names
/// and ids come from the broker, so they could hold anything.
///
/// ```
/// use worker::message::printable;
/// assert_eq!(printable("mu_celery.task.send_email"), "mu_celery.task.send_email");
/// assert_eq!(printable("a\nforged line"), "<unprintable>");
/// assert_eq!(printable(""), "<unprintable>");
/// ```
pub fn printable(text: &str) -> &str {
    let ok = (1..=200).contains(&text.len())
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'@' | b'-'));
    if ok { text } else { "<unprintable>" }
}

#[cfg(test)]
#[path = "message_tests.rs"]
mod tests;

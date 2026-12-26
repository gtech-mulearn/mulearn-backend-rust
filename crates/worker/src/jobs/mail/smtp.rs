//! One mail out through Django's SMTP server (`EMAIL_*`, `FROM_MAIL`), as
//! `django.core.mail` sends it from `utils/utils.py:send_template_mail` and
//! the karma voucher views.
//!
//! - A template mail without an attachment is `send_mail(message=html,
//!   html_message=html)`: the rendered HTML as both the plain text and the
//!   HTML alternative.
//! - With an attachment it is an `EmailMessage` whose one body is the HTML
//!   (`content_subtype = "html"`), the file beside it.
//! - The voucher mail is plain text with the card beside it.
//!
//! One recipient per mail. The connection uses STARTTLS (`EMAIL_USE_TLS`)
//! or TLS from the start (`EMAIL_USE_SSL`) through rustls, logs in when
//! `EMAIL_HOST_USER` is set, and gives up after [`TIMEOUT`] (W5-CEL-11:
//! Django had no timeout). A refused connection, a timeout or a 4xx answer
//! is worth another attempt; a 5xx answer is not. Errors never quote the
//! address or the mail.

use std::time::Duration;

use lettre::message::header::ContentType;
use lettre::message::{Attachment as Part, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use platform::config::Smtp;
use serde_json::{Map, Value};

use crate::registry::JobError;

/// How long one SMTP conversation may take (discovery D W5-CEL-11).
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// A file sent beside the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// The name the recipient sees.
    pub filename: String,
    /// Its MIME type.
    pub content_type: &'static str,
    /// Its bytes.
    pub bytes: Vec<u8>,
}

/// What a mail carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// HTML, sent as both the text and the HTML alternative (`send_mail`).
    Html(String),
    /// HTML as the only body, with a file (`EmailMessage`, `content_subtype = "html"`).
    HtmlWith(String, Attachment),
    /// Plain text with a file (the voucher mail).
    TextWith(String, Attachment),
}

/// One mail to one address.
#[derive(Debug, Clone)]
pub struct Outgoing {
    /// The recipient.
    pub to: Address,
    /// The subject.
    pub subject: String,
    /// The body.
    pub body: Body,
}

/// The recipient of a template mail: `context["email"]`, a single address
/// (Django's `recipient_list=[context["email"]]`).
///
/// ```
/// use serde_json::json;
/// use worker::jobs::mail::smtp::recipient;
/// let ctx = |v: serde_json::Value| v.as_object().unwrap().clone();
/// assert_eq!(recipient(&ctx(json!({"email": "a@x.org"}))).unwrap().to_string(), "a@x.org");
/// for bad in [json!({}), json!({"email": 5}), json!({"email": "a@x.org, b@x.org"}), json!({"email": "A <a@x.org>"})] {
///     assert!(recipient(&ctx(bad)).is_err());
/// }
/// ```
///
/// # Errors
/// No `email`, or one that is not exactly one address.
pub fn recipient(context: &Map<String, Value>) -> Result<Address, JobError> {
    let email =
        context.get("email").and_then(Value::as_str).ok_or_else(|| JobError::fail(anyhow::anyhow!("no email")))?;
    address(email)
}

/// `text` as one bare address.
///
/// # Errors
/// Not one address.
pub fn address(text: &str) -> Result<Address, JobError> {
    text.parse().map_err(|_| JobError::fail(anyhow::anyhow!("not an email address")))
}

/// The message from `from` (Django's `FROM_MAIL`).
///
/// # Errors
/// `from` is not a mailbox (a setting error), or the parts do not build.
pub fn message(from: &str, out: Outgoing) -> Result<Message, JobError> {
    let from: Mailbox = from.parse().map_err(|_| JobError::fail(anyhow::anyhow!("FROM_MAIL is not a mailbox")))?;
    let builder = Message::builder().from(from).to(Mailbox::new(None, out.to)).subject(out.subject);
    let file = |a: Attachment| {
        let kind = ContentType::parse(a.content_type).unwrap_or(ContentType::TEXT_PLAIN);
        Part::new(a.filename).body(a.bytes, kind)
    };
    let built = match out.body {
        Body::Html(html) => builder.multipart(MultiPart::alternative_plain_html(html.clone(), html)),
        Body::HtmlWith(html, a) => {
            builder.multipart(MultiPart::mixed().singlepart(SinglePart::html(html)).singlepart(file(a)))
        }
        Body::TextWith(text, a) => {
            builder.multipart(MultiPart::mixed().singlepart(SinglePart::plain(text)).singlepart(file(a)))
        }
    };
    built.map_err(|e| JobError::fail(anyhow::anyhow!("mail not built: {e}")))
}

/// The transport for `smtp`.
///
/// # Errors
/// The TLS settings do not build.
pub fn transport(smtp: &Smtp) -> Result<AsyncSmtpTransport<Tokio1Executor>, JobError> {
    let tls = if smtp.starttls || smtp.ssl {
        let params = TlsParameters::new(smtp.host.clone())
            .map_err(|e| JobError::fail(anyhow::anyhow!("SMTP TLS settings: {e}")))?;
        if smtp.ssl { Tls::Wrapper(params) } else { Tls::Required(params) }
    } else {
        Tls::None
    };
    let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(smtp.host.clone())
        .port(smtp.port)
        .tls(tls)
        .timeout(Some(TIMEOUT));
    if let Some((user, password)) = &smtp.login {
        builder = builder.credentials(Credentials::new(user.clone(), password.expose().to_owned()));
    }
    Ok(builder.build())
}

/// Sends `out` through the configured server.
///
/// # Errors
/// No server configured, a bad setting, or the server refused: a 5xx answer
/// fails for good, anything else may be retried.
pub async fn send(smtp: Option<&Smtp>, out: Outgoing) -> Result<(), JobError> {
    let smtp = smtp.ok_or_else(|| JobError::fail(anyhow::anyhow!("no mail server: set EMAIL_HOST and FROM_MAIL")))?;
    let mail = message(&smtp.from, out)?;
    match transport(smtp)?.send(mail).await {
        Ok(_) => Ok(()),
        Err(e) if e.is_permanent() => Err(JobError::fail(anyhow::anyhow!("SMTP refused the mail: {}", status(&e)))),
        Err(e) => Err(JobError::retry(anyhow::anyhow!("SMTP failed: {}", status(&e)))),
    }
}

/// What an SMTP error says, without the server's text (which may quote
/// the address).
fn status(e: &lettre::transport::smtp::Error) -> String {
    match e.status() {
        Some(code) => format!("reply {code}"),
        None if e.is_timeout() => "timed out".to_owned(),
        None => "connection or protocol error".to_owned(),
    }
}

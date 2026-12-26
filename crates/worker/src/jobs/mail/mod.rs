//! The mail jobs: Django's `mu_celery.task.send_email` (job #1) and the two
//! mails Rust moved out of requests in wave 5a, the donation receipt
//! ([`receipt`]) and the karma voucher ([`voucher`]).
//!
//! `send_email(context, subject, address, attachment=None)` renders a mail
//! template with `{"user": context, "base_url": FR_DOMAIN_NAME}`
//! (`utils/utils.py:send_template_mail`). Here only a template on
//! [`templates::SEND_EMAIL`] renders and the recipient is one address
//! (W5-CEL-2); the attachment must be absent, as no JSON message could carry
//! one that Django's `EmailMessage.attach` took. SMTP has a timeout and a
//! transient failure is retried (W5-CEL-11, -16).

pub mod card;
pub mod receipt;
pub mod render;
pub mod smtp;
pub mod templates;
pub mod voucher;

#[cfg(test)]
pub(crate) mod fake_smtp;

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value};

use self::smtp::{Body, Outgoing};
use crate::registry::{Ctx, Job, JobError, Registry, Retry};

/// Retries of a mail whose server failed for a while: three, a minute
/// apart. A refused mail (5xx) is not retried.
pub const RETRY: Retry = Retry::times(3, Duration::from_secs(60));

/// How long one mail job may take: the SMTP conversation's [`smtp::TIMEOUT`]
/// with room for the query and the rendering.
pub const DEADLINE: Duration = Duration::from_secs(90);

/// Adds the mail jobs.
///
/// # Errors
/// A name is already taken.
pub fn add(registry: &mut Registry) -> anyhow::Result<()> {
    registry.add(SendEmail)?.add(receipt::SendReceipt)?.add(voucher::SendVoucher)?;
    Ok(())
}

/// `mu_celery.task.send_email`.
pub struct SendEmail;

/// Its arguments, as Python binds `send_email(context, subject, address,
/// attachment=None)`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendEmailArgs {
    /// The template's `user`; `email` is the recipient.
    pub context: Map<String, Value>,
    /// The subject.
    pub subject: String,
    /// The template's path under `mails/`, in parts.
    pub address: Vec<String>,
    /// Always absent (`None`): any other value refuses the message.
    #[serde(default)]
    pub attachment: Option<()>,
}

impl Job for SendEmail {
    const NAME: &'static str = "mu_celery.task.send_email";
    const PARAMS: &'static [&'static str] = &["context", "subject", "address", "attachment"];
    const DEADLINE: Duration = DEADLINE;
    const RETRY: Retry = RETRY;
    type Args = SendEmailArgs;

    async fn run(&self, ctx: &Ctx, args: SendEmailArgs) -> Result<(), JobError> {
        let out = outgoing(&args, &ctx.core.settings.fr_domain_name)?;
        smtp::send(ctx.core.settings.smtp.as_ref(), out).await
    }
}

/// The mail `args` asks for, refused unless its template is allowed and
/// its context names one recipient.
///
/// # Errors
/// A template off the list, a bad recipient, or a template that does not
/// render; none is worth a retry.
pub fn outgoing(args: &SendEmailArgs, base_url: &str) -> Result<Outgoing, JobError> {
    let name = args.address.join("/");
    if !templates::SEND_EMAIL.contains(&name.as_str()) {
        return Err(JobError::fail(anyhow::anyhow!("template not allowed")));
    }
    let to = smtp::recipient(&args.context)?;
    let html = templates::render(&name, &args.context, base_url)
        .map_err(|e| JobError::fail(anyhow::anyhow!("template {name}: {e}")))?;
    Ok(Outgoing { to, subject: args.subject.clone(), body: Body::Html(html) })
}

#[cfg(test)]
#[path = "mail_tests.rs"]
mod tests;

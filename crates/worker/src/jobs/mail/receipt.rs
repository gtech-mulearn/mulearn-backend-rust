//! `mulearn_rs.donate.send_receipt_mail`: the donation receipt mail Django
//! sent inside `RazorPayVerification` (`api/donate/views.py`), queued by
//! `donate::verify` after the commit (W5-DON-4).
//!
//! Django mailed `mails/donation_confirmation.html` with the subject of the
//! donation kind and the receipt as "Mulearn_Donation_Receipt.pdf"
//! (`send_template_mail` with an attachment: the HTML as the one body).
//! Here the job also checks its arguments against the database: the
//! donation must exist and `email` must be its donor's, case aside
//! (W5-CEL-2).

use std::time::Duration;

use base64::Engine as _;
use donate::mail::Kind;
use serde::Deserialize;
use serde_json::{Map, json};

use super::smtp::{self, Attachment, Body, Outgoing};
use super::templates;
use crate::registry::{Ctx, Job, JobError, Retry};

/// The attachment's name, Django's.
pub const FILENAME: &str = "Mulearn_Donation_Receipt.pdf";

/// The largest receipt accepted: Django's one-page receipt is a few KiB.
pub const MAX_PDF: usize = 1 << 20;

/// The receipt job.
pub struct SendReceipt;

/// Its arguments (`donate::mail::job`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptArgs {
    /// `donation.id`.
    pub donation_id: String,
    /// `one-time` or `recurring`.
    pub kind: String,
    /// The donor's address.
    pub email: String,
    /// `MUL<YYYYmmddHHMMSS>`, for the log.
    pub invoice_number: String,
    /// The receipt, base64.
    pub invoice_pdf: String,
}

impl Job for SendReceipt {
    const NAME: &'static str = donate::mail::TASK;
    const PARAMS: &'static [&'static str] = &["donation_id", "kind", "email", "invoice_number", "invoice_pdf"];
    const DEADLINE: Duration = super::DEADLINE;
    const RETRY: Retry = super::RETRY;
    type Args = ReceiptArgs;

    async fn run(&self, ctx: &Ctx, args: ReceiptArgs) -> Result<(), JobError> {
        let (kind, pdf) = parse(&args)?;
        let donor: Option<Option<String>> =
            sqlx::query_scalar("SELECT o.email FROM donation d JOIN donor o ON o.id = d.donor_id WHERE d.id = ?")
                .bind(&args.donation_id)
                .fetch_optional(&ctx.core.pool)
                .await?;
        let Some(donor) = donor else { return Err(JobError::fail(anyhow::anyhow!("no such donation"))) };
        if !same_address(donor.as_deref().unwrap_or(""), &args.email) {
            return Err(JobError::fail(anyhow::anyhow!("the address is not the donor's")));
        }
        let out = outgoing(kind, &args.email, pdf)?;
        smtp::send(ctx.core.settings.smtp.as_ref(), out).await?;
        tracing::info!(invoice = %args.invoice_number, "receipt mailed");
        Ok(())
    }
}

/// The kind and the PDF bytes of `args`.
///
/// # Errors
/// An unknown kind, an invoice number not `MUL` and 14 digits, or a PDF
/// that is not base64 of a `%PDF-` file of at most [`MAX_PDF`] bytes.
pub fn parse(args: &ReceiptArgs) -> Result<(Kind, Vec<u8>), JobError> {
    let bad = |what: &str| JobError::fail(anyhow::anyhow!("bad {what}"));
    let kind =
        [Kind::OneTime, Kind::Recurring].into_iter().find(|k| k.as_str() == args.kind).ok_or_else(|| bad("kind"))?;
    let digits = args.invoice_number.strip_prefix("MUL").unwrap_or("");
    if digits.len() != 14 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad("invoice number"));
    }
    if args.invoice_pdf.len() > MAX_PDF.div_ceil(3) * 4 {
        return Err(bad("receipt"));
    }
    let pdf = base64::engine::general_purpose::STANDARD.decode(&args.invoice_pdf).map_err(|_| bad("receipt"))?;
    if !pdf.starts_with(b"%PDF-") || pdf.len() > MAX_PDF {
        return Err(bad("receipt"));
    }
    Ok((kind, pdf))
}

/// Whether `a` and `b` are the same address, case aside (compared here,
/// never through the column's accent-folding collation).
pub fn same_address(a: &str, b: &str) -> bool {
    !a.is_empty() && a.to_lowercase() == b.to_lowercase()
}

/// The receipt mail of `kind` to `email`.
///
/// # Errors
/// `email` is not one address, or the template does not render.
pub fn outgoing(kind: Kind, email: &str, pdf: Vec<u8>) -> Result<Outgoing, JobError> {
    let to = smtp::address(email)?;
    let mut user = Map::new();
    user.insert("email".into(), json!(email));
    let html = templates::render(templates::RECEIPT, &user, "")
        .map_err(|e| JobError::fail(anyhow::anyhow!("receipt template: {e}")))?;
    let file = Attachment { filename: FILENAME.into(), content_type: "application/pdf", bytes: pdf };
    Ok(Outgoing { to, subject: kind.subject().into(), body: Body::HtmlWith(html, file) })
}

#[cfg(test)]
#[path = "receipt_tests.rs"]
mod tests;
